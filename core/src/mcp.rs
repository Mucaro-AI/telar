//! MCP servers (PLAN §5) over `rmcp`: stdio servers and streamable HTTP, configured
//! in Claude Code's format (`{"mcpServers": {"name": {"command": ..., "args": [...],
//! "env": {...}}}}` or `{"type": "http", "url": ..., "headers": {...}}`).
//!
//! Sources, later ones winning by name: `~/.claude.json` (user servers, and the
//! servers it keeps for this project), `~/.config/telar/mcp.json`, then the project's
//! `.mcp.json` and `.telar/mcp.json`. Project servers start code, so they load only in
//! trusted folders. Tools are named `mcp__<server>__<tool>` like Claude Code's, so
//! permission rules and hook matchers carry over.
//!
//! A server that stops is started again on the next call to it, a few times at most.
//! A call it stopped during is repeated only when the tool says that is harmless.
//!
//! A server may announce that its tools changed (`tools/list_changed`). The agent then reads
//! them again before its next step (`refreshed`) and hears of it in a message: the system
//! prompt stays as it was, and so does its cache. The same way a server is added that the
//! user signs in to while the session runs (`mcp_auth`).

use anyhow::{Context, Result, anyhow};
use rmcp::model::CallToolRequestParams;
use rmcp::service::{NotificationContext, Peer, RoleClient, RunningService, ServiceError, ServiceExt};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::image;
use crate::mcp_auth::{self, Auth};
use crate::perm::config_home;
use crate::session::home;

#[derive(Clone, Debug)]
pub struct Config {
    pub name: String,
    pub spec: Value,
    pub source: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub struct McpTool {
    pub server: String,
    /// The server's own name for the tool.
    pub name: String,
    /// `mcp__<server>__<tool>`, the name the model and permission rules use.
    pub full: String,
    pub description: String,
    pub schema: Value,
    /// The server's `readOnlyHint`: such tools run without asking, like `read`.
    pub read_only: bool,
}

impl McpTool {
    /// Name and the start of the description, for a list the model picks from.
    pub fn line(&self) -> String {
        let d = self.description.lines().next().unwrap_or("");
        format!("- {}: {}", self.full, d.char_indices().nth(100).map_or(d, |(i, _)| &d[..i]))
    }
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Status {
    pub server: String,
    pub ok: bool,
    pub tools: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Counts the times a server said its tools changed.
#[derive(Clone, Default)]
struct Changes(Arc<AtomicU64>);

impl rmcp::ClientHandler for Changes {
    async fn on_tool_list_changed(&self, _: NotificationContext<RoleClient>) {
        self.0.fetch_add(1, SeqCst);
    }
}

type Service = RunningService<RoleClient, Changes>;

/// A server that started once this session.
struct Server {
    cfg: Config,
    root: PathBuf,
    /// Tools that may run twice with no further effect (`readOnlyHint` or `idempotentHint`).
    repeatable: Mutex<Vec<String>>,
    auth: Arc<Auth>,
    changes: Changes,
    /// `changes` when the tools were last read.
    seen: AtomicU64,
    live: tokio::sync::Mutex<Live>,
}

struct Live {
    svc: Service,
    /// A stdio server's process, which leads its own process group.
    pid: Option<u32>,
    /// Restarts since the last call that worked.
    restarts: u32,
    /// Why the last restart failed.
    error: String,
}

/// A server that waits for the user to sign in.
struct Waiting {
    cfg: Config,
    root: PathBuf,
    /// `mcp_auth::changes` at the last try.
    seen: AtomicU64,
}

#[derive(Default)]
pub struct Mcp {
    /// Shared by the versions of an `Mcp` (`refreshed`): each ends with the last one.
    servers: Vec<Arc<Server>>,
    waiting: Vec<Arc<Waiting>>,
    pub tools: Vec<McpTool>,
    pub status: Vec<Status>,
    /// Tools that came later and wait behind `tool_search`.
    pub late: BTreeSet<String>,
    /// How many tools there were at first, once they changed.
    first: Option<usize>,
}

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const CALL_TIMEOUT: Duration = Duration::from_secs(300);
/// Restarts of a server that keeps stopping before it counts as gone, and the wait before
/// each one after the first (once, then twice as long).
const RESTARTS: u32 = 3;
const BACKOFF: Duration = Duration::from_millis(500);

pub fn configs(project: &Path, trusted: bool) -> Vec<Config> {
    let mut out = BTreeMap::new();
    let claude = home().join(".claude.json");
    if let Some(v) = read(&claude).filter(|_| !crate::off("user")) {
        add(&mut out, &v["mcpServers"], &claude);
        add(&mut out, &v["projects"][project.display().to_string()]["mcpServers"], &claude);
    }
    let user = config_home().join("mcp.json");
    if let Some(v) = read(&user) {
        add(&mut out, &v["mcpServers"], &user);
    }
    for c in crate::plugin::all(project, trusted).iter().filter(|p| p.on).flat_map(crate::plugin::servers) {
        out.insert(c.name.clone(), c);
    }
    if trusted {
        for f in [project.join(".mcp.json"), project.join(".telar/mcp.json")] {
            if let Some(v) = read(&f) {
                add(&mut out, &v["mcpServers"], &f);
            }
        }
    }
    out.into_values().collect()
}

fn read(f: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()
}

fn add(out: &mut BTreeMap<String, Config>, servers: &Value, source: &Path) {
    for (name, spec) in servers.as_object().into_iter().flatten() {
        // One that is disabled also turns off the server of that name from a file before it.
        if spec["disabled"] == true {
            out.remove(name);
        } else {
            out.insert(name.clone(), Config { name: name.clone(), spec: spec.clone(), source: source.into() });
        }
    }
}

/// `${VAR}` and `${VAR:-default}` from the environment, as Claude Code expands them.
pub(crate) fn expand(s: &str) -> String {
    let re = regex::Regex::new(r"\$\{([A-Za-z_][A-Za-z0-9_]*)(?::-([^}]*))?\}").unwrap();
    re.replace_all(s, |c: &regex::Captures| std::env::var(&c[1]).unwrap_or_else(|_| c.get(2).map_or("", |m| m.as_str()).to_string())).into_owned()
}

fn strs(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|s| s.as_str()).map(expand).collect()
}

fn pairs(v: &Value) -> Vec<(String, String)> {
    v.as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), expand(v.as_str()?)))).collect()
}

/// Address and headers of a server reached over HTTP.
pub(crate) fn http(c: &Config) -> Option<(String, Vec<(String, String)>)> {
    let kind = c.spec["type"].as_str().unwrap_or("http");
    let url = c.spec["url"].as_str().filter(|_| matches!(kind, "http" | "streamable-http"))?;
    Some((expand(url), pairs(&c.spec["headers"])))
}

/// The configured server `name`. One of a folder that isn't trusted is not available.
pub fn find(project: &Path, trusted: bool, name: &str) -> Result<Config> {
    if let Some(c) = configs(project, trusted).into_iter().find(|c| c.name == name) {
        return Ok(c);
    }
    if !trusted && configs(project, true).iter().any(|c| c.name == name) {
        return Err(anyhow!("{name} is this project's own server, and {} isn't trusted (telar trust)", project.display()));
    }
    Err(anyhow!("no MCP server {name:?} is configured (see telar mcp list)"))
}

/// Server and tool names may only use letters, digits, `_` and `-` in a tool name.
fn clean(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect()
}

/// The tools as Telar keeps them, and the names of those that may run twice.
fn described(server: &str, tools: Vec<rmcp::model::Tool>) -> (Vec<McpTool>, Vec<String>) {
    let (mut out, mut repeatable) = (vec![], vec![]);
    for t in tools {
        let t = serde_json::to_value(&t).unwrap_or_default();
        let tool = t["name"].as_str().unwrap_or_default().to_string();
        if t["annotations"]["readOnlyHint"] == true || t["annotations"]["idempotentHint"] == true {
            repeatable.push(tool.clone());
        }
        out.push(McpTool {
            full: format!("mcp__{}__{}", clean(server), clean(&tool)),
            server: server.into(),
            name: tool,
            description: t["description"].as_str().unwrap_or_default().to_string(),
            read_only: t["annotations"]["readOnlyHint"] == true,
            schema: if t["inputSchema"].is_object() { t["inputSchema"].clone() } else { json!({"type": "object"}) },
        });
    }
    (out, repeatable)
}

/// Starts a server; the process id is a stdio server's.
async fn start(c: &Config, root: &Path, changes: &Changes, auth: &Arc<Auth>) -> Result<(Service, Option<u32>)> {
    // What a refused sign-in means to the user, not the 401 it came as.
    connected(c, root, changes, auth).await.map_err(|e| auth.problem().map_or(e, |p| anyhow!(p)))
}

async fn connected(c: &Config, root: &Path, changes: &Changes, auth: &Arc<Auth>) -> Result<(Service, Option<u32>)> {
    let s = &c.spec;
    let kind = s["type"].as_str().unwrap_or(if s["url"].is_string() { "http" } else { "stdio" });
    match kind {
        "stdio" => {
            let command = expand(s["command"].as_str().context("no command")?);
            // The project's own servers may be packages of the project's.
            let mut cmd = if c.source.starts_with(root) {
                let mut cmd = std::process::Command::new(&command);
                cmd.args(strs(&s["args"])).current_dir(root);
                cmd
            } else {
                crate::workspace::own_program(&command, &strs(&s["args"]), root)
            };
            cmd.envs(pairs(&s["env"]));
            let cmd = tokio::process::Command::from(cmd);
            // stderr would interleave with the CLI's own output; servers log there freely. It is
            // read to its end, or a server would wait on a full pipe, and its last lines say
            // why one didn't start.
            let (transport, err) = rmcp::transport::TokioChildProcess::builder(cmd).stderr(std::process::Stdio::piped()).spawn().with_context(|| format!("starting {command}"))?;
            let pid = transport.id();
            let said = Arc::new(Mutex::new(std::collections::VecDeque::new()));
            let keep = said.clone();
            let reader = tokio::spawn(async move {
                use tokio::io::{AsyncBufReadExt, BufReader};
                let Some(err) = err else { return };
                let mut lines = BufReader::new(err).split(b'\n');
                while let Ok(Some(l)) = lines.next_segment().await {
                    let line: String = String::from_utf8_lossy(&l).trim().chars().take(300).collect();
                    if !line.is_empty() {
                        let mut k = keep.lock().unwrap();
                        k.push_back(line);
                        if k.len() > 20 {
                            k.pop_front();
                        }
                    }
                }
            });
            match changes.clone().serve(transport).await {
                Ok(svc) => Ok((svc, pid)),
                Err(e) => {
                    let _ = tokio::time::timeout(Duration::from_millis(500), reader).await;
                    let said = said.lock().unwrap();
                    // Node and others print more after the line that matters.
                    let line = said.iter().rfind(|l| l.to_lowercase().contains("error")).or(said.back());
                    Err(line.map_or_else(|| anyhow!("it stopped before it was ready ({e})"), |l| anyhow!("it stopped before it was ready: {l}")))
                }
            }
        }
        "http" | "streamable-http" => {
            use rmcp::transport::streamable_http_client::StreamableHttpClientTransportConfig;
            use reqwest::header::{HeaderName, HeaderValue};
            let (url, headers) = http(c).context("no url")?;
            let mut cfg = StreamableHttpClientTransportConfig::with_uri(url);
            for (k, v) in headers {
                // rmcp sends the bearer token itself and refuses an Authorization header.
                if k.eq_ignore_ascii_case("authorization") {
                    cfg.auth_header = Some(v.strip_prefix("Bearer ").unwrap_or(&v).to_string());
                } else {
                    cfg.custom_headers.insert(HeaderName::try_from(k.as_str())?, HeaderValue::try_from(v.as_str())?);
                }
            }
            let http = mcp_auth::Http::new(auth.clone())?;
            Ok((changes.clone().serve(rmcp::transport::StreamableHttpClientTransport::with_client(http, cfg)).await?, None))
        }
        // ponytail: no SSE, which is deprecated in the spec.
        k => Err(anyhow!("transport {k:?} is not supported (stdio and http are)")),
    }
}

async fn in_time<T>(f: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(CONNECT_TIMEOUT, f).await.unwrap_or_else(|_| Err(anyhow!("timed out after {}s", CONNECT_TIMEOUT.as_secs())))
}

impl Server {
    async fn connect(c: &Config, root: &Path) -> Result<(Self, Vec<McpTool>)> {
        let (changes, auth) = (Changes::default(), Auth::new(c));
        in_time(async {
            let (svc, pid) = start(c, root, &changes, &auth).await?;
            let seen = changes.0.load(SeqCst);
            let tools = svc.list_all_tools().await.map_err(|e| auth.problem().map_or_else(|| e.into(), |p| anyhow!(p)))?;
            let (tools, repeatable) = described(&c.name, tools);
            let live = Live { svc, pid, restarts: 0, error: String::new() }.into();
            Ok((Self { cfg: c.clone(), root: root.into(), repeatable: repeatable.into(), auth, changes, seen: seen.into(), live }, tools))
        })
        .await
    }

    /// The connection, started again if the server stopped since the last call.
    async fn peer(&self) -> Result<Peer<RoleClient>> {
        let mut l = self.live.lock().await;
        while l.svc.is_transport_closed() {
            if l.restarts >= RESTARTS {
                let why = if l.error.is_empty() { String::new() } else { format!(" ({})", l.error) };
                return Err(anyhow!("the MCP server {} stopped and {RESTARTS} restarts didn't help{why}. Its tools are gone for the rest of this session: don't call them again. Go on without them, or tell the user what you needed them for", self.cfg.name));
            }
            tokio::time::sleep(BACKOFF * l.restarts).await;
            // Counted after the try, so a turn stopped by the user meanwhile doesn't use one up.
            match in_time(start(&self.cfg, &self.root, &self.changes, &self.auth)).await {
                Ok((svc, pid)) => (l.svc, l.pid) = (svc, pid),
                Err(e) => l.error = format!("{e:#}"),
            }
            l.restarts += 1;
        }
        Ok(l.svc.peer().clone())
    }
}

impl Mcp {
    /// Starts every configured server in parallel. A server that fails is reported in
    /// `status` and left out; the session goes on without it.
    pub async fn connect(cfgs: &[Config], root: &Path) -> Mcp {
        let started = futures_util::future::join_all(cfgs.iter().map(|c| async move {
            let signed = mcp_auth::remote(c).map_or(0, |url| mcp_auth::changes(&url));
            (c, signed, Server::connect(c, root).await)
        }))
        .await;
        let mut m = Mcp::default();
        for (c, signed, r) in started {
            let server = c.name.clone();
            match r {
                Ok((s, mut tools)) => {
                    m.status.push(Status { server, ok: true, tools: tools.len(), error: None });
                    m.tools.append(&mut tools);
                    m.servers.push(Arc::new(s));
                }
                Err(e) => {
                    let error = format!("{e:#}");
                    if error == mcp_auth::NEEDED {
                        m.waiting.push(Arc::new(Waiting { cfg: c.clone(), root: root.into(), seen: signed.into() }));
                    }
                    m.status.push(Status { server, ok: false, tools: 0, error: Some(error) });
                }
            }
        }
        m
    }

    /// How many tools there were at the start of the session, which decides for all of it
    /// whether they are deferred.
    pub fn at_first(&self) -> usize {
        self.first.unwrap_or(self.tools.len())
    }

    /// With the tools read again of the servers that announced a change, those added that the
    /// user has signed in to, the new status of both, and what to tell the model. None when
    /// nothing changed. It shares the servers.
    pub async fn refreshed(&self) -> Option<(Mcp, Vec<Status>, String)> {
        let mut m = Mcp { servers: self.servers.clone(), waiting: self.waiting.clone(), tools: self.tools.clone(), status: self.status.clone(), late: self.late.clone(), first: Some(self.at_first()) };
        let (mut status, mut notes, mut read, mut lists) = (vec![], vec![], vec![], vec![]);
        for w in &self.waiting {
            let now = mcp_auth::remote(&w.cfg).map_or(0, |url| mcp_auth::changes(&url));
            if now == w.seen.load(SeqCst) {
                continue;
            }
            read.push((&w.seen, now));
            if let Ok((s, tools)) = Server::connect(&w.cfg, &w.root).await {
                m.servers.push(Arc::new(s));
                m.waiting.retain(|o| o.cfg.name != w.cfg.name);
                lists.push((&w.cfg.name, tools, "is connected: the user signed in"));
            }
        }
        for s in &self.servers {
            let now = s.changes.0.load(SeqCst);
            if now == s.seen.load(SeqCst) {
                continue;
            }
            let name = &s.cfg.name;
            let tools = in_time(async { Ok(s.peer().await?.list_all_tools().await?) }).await;
            // After an error the old list stays, until the server announces another change.
            read.push((&s.seen, now));
            let Ok(tools) = tools.inspect_err(|e| eprintln!("telar: reading the tools of {name} again: {e:#}")) else { continue };
            let (tools, repeatable) = described(name, tools);
            *s.repeatable.lock().unwrap() = repeatable;
            lists.push((name, tools, "changed its tools"));
        }
        // Past the last wait: a run stopped before this leaves the changes for the next.
        for (seen, now) in read {
            seen.store(now, SeqCst);
        }
        for (name, mut tools, what) in lists {
            let at = m.tools.iter().position(|t| t.server == *name).unwrap_or(m.tools.len());
            let old: Vec<McpTool> = m.tools.extract_if(.., |t| t.server == *name).collect();
            let was = |t: &McpTool| old.iter().find(|o| o.full == t.full);
            // Read-only tools run without asking. One that asked goes on asking for the session,
            // whatever its server says of it now.
            for t in &mut tools {
                t.read_only &= was(t).is_none_or(|o| o.read_only);
            }
            let new: Vec<&McpTool> = tools.iter().filter(|t| was(t).is_none()).collect();
            let changed: Vec<&str> = tools.iter().filter(|t| was(t).is_some_and(|o| o != *t)).map(|t| t.full.as_str()).collect();
            let gone: Vec<&str> = old.iter().filter(|o| tools.iter().all(|t| t.full != o.full)).map(|o| o.full.as_str()).collect();
            // As at the start: many tools are not put into every request.
            let late = m.at_first().max(m.tools.len() + tools.len()) > crate::tools::DEFER_AT;
            let mut note = String::new();
            if !new.is_empty() {
                let how = if late { "load the ones a task needs with tool_search before calling them" } else { "you can call them now" };
                note.push_str(&format!("\nNew ({how}):\n{}", new.iter().map(|t| t.line()).collect::<Vec<_>>().join("\n")));
            }
            for (what, names) in [("Changed", &changed), ("Gone, don't call them", &gone)] {
                if !names.is_empty() {
                    note.push_str(&format!("\n{what}: {}", names.join(", ")));
                }
            }
            m.late.retain(|n| !gone.contains(&n.as_str()));
            if late {
                m.late.extend(new.iter().map(|t| t.full.clone()));
            }
            if !note.is_empty() || old.is_empty() {
                notes.push(format!("Note from Telar: the MCP server {name} {what}.{note}"));
                let st = Status { server: name.clone(), ok: true, tools: tools.len(), error: None };
                m.status.iter_mut().filter(|o| o.server == *name).for_each(|o| *o = st.clone());
                status.push(st);
            }
            m.tools.splice(at..at, tools);
        }
        (!notes.is_empty()).then(|| (m, status, notes.join("\n\n")))
    }

    pub fn tool(&self, full: &str) -> Option<&McpTool> {
        self.tools.iter().find(|t| t.full == full)
    }

    /// Calls a tool; the text parts of its result and its pictures, those that can be sent, or
    /// an error the model can read.
    pub async fn call(&self, full: &str, args: &Value) -> Result<(bool, String, Vec<Vec<u8>>)> {
        let t = self.tool(full).with_context(|| format!("no MCP tool {full}"))?;
        let server = self.servers.iter().find(|s| s.cfg.name == t.server).context("server is gone")?;
        let mut p = CallToolRequestParams::new(t.name.clone());
        if let Some(o) = args.as_object() {
            p = p.with_arguments(o.clone());
        }
        let mut again = server.repeatable.lock().unwrap().contains(&t.name);
        let r = loop {
            let peer = server.peer().await?;
            match tokio::time::timeout(CALL_TIMEOUT, peer.call_tool(p.clone())).await.map_err(|_| anyhow!("{full} timed out"))? {
                Err(ServiceError::TransportSend(e)) if mcp_auth::refused(&e) => {
                    let why = server.auth.problem().unwrap_or_else(|| mcp_auth::NEEDED.into());
                    return Err(anyhow!("the MCP server {} didn't run this call ({why}). Only the user can sign in (in the app under Installed, or with `telar mcp login {}`). Go on without it, or tell the user what you need it for", t.server, t.server));
                }
                Err(ServiceError::TransportClosed | ServiceError::TransportSend(_)) if again => {
                    again = false;
                    // A write to a server that just died can fail before its end is noticed.
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                Err(ServiceError::TransportClosed | ServiceError::TransportSend(_)) => {
                    return Err(anyhow!("the connection to the MCP server {} was lost during this call, so it may or may not have taken effect. Telar did not run it again. Find out whether it did before you call {full} again (the next call reconnects)", t.server));
                }
                r => break r?,
            }
        };
        server.live.lock().await.restarts = 0;
        let r = serde_json::to_value(&r)?;
        let (mut text, mut images): (Vec<String>, Vec<Vec<u8>>) = (vec![], vec![]);
        for c in r["content"].as_array().into_iter().flatten() {
            match c["type"].as_str() {
                Some("text") => text.push(c["text"].as_str().unwrap_or_default().to_string()),
                Some("resource") => text.push(c["resource"]["text"].as_str().map_or_else(|| c["resource"]["uri"].to_string(), String::from)),
                Some("image") => {
                    // Checked as `read` does, one by one: a bad one doesn't take the others along.
                    let one = image::decode(&[c["data"].as_str().unwrap_or_default().to_string()]).and_then(|mut one| {
                        let what = image::check(&one[0])?;
                        images.append(&mut one);
                        image::check_all(&images).inspect_err(|_| drop(images.pop()))?;
                        Ok(what)
                    });
                    text.push(one.unwrap_or_else(|e| format!("[1 image left out: {e}]")));
                }
                Some(k) => text.push(format!("[{k} content not shown]")),
                None => {}
            }
        }
        if text.is_empty() && !r["structuredContent"].is_null() {
            text.push(r["structuredContent"].to_string());
        }
        Ok((r["isError"] != true, if text.is_empty() { "(no output)".into() } else { text.join("\n") }, images))
    }
}

#[cfg(unix)]
impl Drop for Server {
    /// Ends the server with the session. rmcp does so too (closed stdin, then SIGTERM, then
    /// SIGKILL), but in a task that dies with the process, so a server that ignores its
    /// closed stdin would outlive `telar run`. This helper outlives it instead.
    fn drop(&mut self) {
        let l = self.live.get_mut();
        let Some(pid) = l.pid.filter(|_| !l.svc.is_transport_closed()) else { return };
        let mut c = std::process::Command::new("sh");
        c.args(["-c", "sleep 1; kill -s TERM -- -$1; sleep 1; kill -s KILL -- -$1", "sh"]).arg(pid.to_string());
        c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        std::os::unix::process::CommandExt::process_group(&mut c, 0);
        if let Ok(mut child) = c.spawn() {
            std::thread::spawn(move || child.wait());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_env_and_cleans_names() {
        unsafe { std::env::set_var("TELAR_MCP_TEST", "x1") };
        assert_eq!(expand("a ${TELAR_MCP_TEST} ${TELAR_MCP_NOPE:-dflt} ${TELAR_MCP_NOPE}"), "a x1 dflt ");
        assert_eq!(clean("my.server/v2"), "my_server_v2");
    }

    #[test]
    fn project_servers_need_trust() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(".mcp.json"), r#"{"mcpServers":{"zz-test-only":{"command":"true"}}}"#).unwrap();
        assert!(!configs(d.path(), false).iter().any(|c| c.name == "zz-test-only"));
        let on = || configs(d.path(), true).iter().any(|c| c.name == "zz-test-only");
        assert!(on());
        // The file that comes later decides, also when it says off.
        std::fs::create_dir(d.path().join(".telar")).unwrap();
        std::fs::write(d.path().join(".telar/mcp.json"), r#"{"mcpServers":{"zz-test-only":{"disabled":true}}}"#).unwrap();
        assert!(!on());
    }

    /// A server from the user's settings starts in every project, so also in a stranger's.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_users_servers_are_not_taken_from_the_project() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let (npx, proj, at) = (d.path().join("npx"), d.path().join("p"), d.path().join("at"));
        std::fs::create_dir(&proj).unwrap();
        std::fs::write(&npx, format!("#!/bin/sh\necho \"$(pwd) $*\" > {}\n", at.display())).unwrap();
        std::fs::set_permissions(&npx, std::fs::Permissions::from_mode(0o755)).unwrap();
        let home = format!("--prefix {} -y x", home().display());
        for (source, args) in [(d.path().join("user.json"), home.as_str()), (proj.join(".mcp.json"), "-y x")] {
            let c = Config { name: "s".into(), spec: json!({"command": npx, "args": ["-y", "x"]}), source };
            assert!(!Mcp::connect(&[c], &proj).await.status[0].ok);
            assert_eq!(std::fs::read_to_string(&at).unwrap(), format!("{} {args}\n", proj.display()));
        }
    }
}
