//! ACP client mode: another coding agent (Claude Code, Codex, Goose, pi, or any Agent
//! Client Protocol agent) runs the session, and Telar hosts it. The model spec is
//! `acp/<agent>`. The agent keeps its own tools and history; Telar answers its
//! permission requests with the session's rules and approvals, snapshots files at the
//! start of each turn, and turns its updates into Telar events, so the log, the app,
//! `telar undo` and evals work as with Telar's own loop.
//!
//! Protocol v1: JSON-RPC 2.0, one message per line on the agent's stdin and stdout.
//! Telar offers no files and no terminal: the agent uses its own. The one capability it names
//! is that it can run the agent in a terminal to sign in (`agents.rs`).

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::{mpsc as std_mpsc, Arc, Mutex};
use tokio::sync::mpsc;

use crate::agent::{Agent, Answer, End};
use crate::image::{Image, Input};
use crate::perm::{Class, Mode};
use crate::providers::{Call, Kind};
use crate::session::{Decision, Ev, State};
use crate::tools;

/// The agents Telar knows how to start, with the binary that shows each is installed.
/// `npx -y` fetches the adapter on first use.
pub const KNOWN: &[(&str, &str, &str, &[&str])] = &[
    // (name, label, installed when this is on PATH, command)
    ("claude", "Claude Code", "claude", &["npx", "-y", "@agentclientprotocol/claude-agent-acp"]),
    ("codex", "Codex", "codex", &["npx", "-y", "@agentclientprotocol/codex-acp"]),
    ("goose", "Goose", "goose", &["goose", "acp"]),
    ("pi", "pi", "pi", &["npx", "-y", "pi-acp"]),
];

pub(crate) fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// What starts an agent.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Launch {
    pub command: Vec<String>,
    /// Added to Telar's own environment.
    pub env: BTreeMap<String, String>,
}

/// An entry of `~/.config/telar/acp.toml`: `name = "command line"`, written by hand for an
/// agent or a local adapter, or the table that connecting one writes (`agents.rs`).
#[derive(Clone, Debug, PartialEq)]
pub struct Configured {
    pub name: String,
    pub label: String,
    /// The registry's version it was connected with; none for a hand-written one.
    pub version: Option<String>,
    pub launch: Launch,
}

fn file() -> std::path::PathBuf {
    crate::perm::config_home().join("acp.toml")
}

pub fn configured() -> Vec<Configured> {
    parse(&std::fs::read_to_string(file()).unwrap_or_default())
}

fn parse(text: &str) -> Vec<Configured> {
    let t: toml::Table = toml::from_str(text).unwrap_or_default();
    t.into_iter().filter_map(|(name, v)| {
        // ponytail: whitespace split, no shell quoting; the table form takes a list.
        let words = |v: &toml::Value| match v {
            toml::Value::String(s) => s.split_whitespace().map(String::from).collect(),
            v => v.as_array().into_iter().flatten().filter_map(|w| w.as_str().map(String::from)).collect::<Vec<_>>(),
        };
        let get = |k: &str| v.get(k).and_then(|s| s.as_str()).map(String::from);
        let command = words(v.get("command").unwrap_or(&v));
        let env = v.get("env").and_then(|e| e.as_table()).into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect();
        (!command.is_empty()).then(|| Configured { label: get("label").unwrap_or_else(|| name.clone()), version: get("version"), name, launch: Launch { command, env } })
    }).collect()
}

/// `text` with the entry of `name` replaced by this one, or taken out. The rest stays as it is.
fn with(text: &str, name: &str, new: Option<&Configured>) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = text.parse().map_err(|e: toml_edit::TomlError| anyhow!("{} can't be read: {}", file().display(), e.message()))?;
    doc.remove(name);
    if let Some(c) = new {
        let mut t = toml_edit::Table::new();
        t["label"] = toml_edit::value(&c.label);
        if let Some(v) = &c.version {
            t["version"] = toml_edit::value(v);
        }
        t["command"] = toml_edit::value(c.launch.command.iter().collect::<toml_edit::Array>());
        if !c.launch.env.is_empty() {
            t["env"] = toml_edit::value(c.launch.env.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect::<toml_edit::InlineTable>());
        }
        doc.insert(name, toml_edit::Item::Table(t));
    }
    Ok(doc.to_string())
}

fn write(name: &str, new: Option<&Configured>) -> Result<()> {
    let f = file();
    let old = match std::fs::read_to_string(&f) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        r => r.with_context(|| format!("reading {}", f.display()))?,
    };
    let text = with(&old, name, new)?;
    std::fs::create_dir_all(f.parent().unwrap())?;
    // Whole or not at all: it can hold entries written by hand.
    let tmp = f.with_extension(format!("toml.{}", crate::session::new_id()));
    std::fs::write(&tmp, text).and_then(|_| std::fs::rename(&tmp, std::fs::canonicalize(&f).unwrap_or(f.clone()))).with_context(|| format!("writing {}", f.display()))
}

pub(crate) fn save(c: &Configured) -> Result<()> {
    write(&c.name, Some(c))
}

/// False: there was no such entry.
pub(crate) fn forget(name: &str) -> Result<bool> {
    let had = configured().iter().any(|c| c.name == name);
    if had {
        write(name, None)?;
    }
    Ok(had)
}

/// How agent `name` starts. An installed adapter binary beats `npx`.
pub fn command(name: &str) -> Result<Launch> {
    if let Some(c) = configured().into_iter().find(|c| c.name == name) {
        return Ok(c.launch);
    }
    let of = |command: Vec<String>| Launch { command, env: BTreeMap::new() };
    let (_, label, bin, cmd) = KNOWN.iter().find(|k| k.0 == name).ok_or_else(|| anyhow!("unknown agent {name:?}. Connect it under Settings, Providers, or with `telar agents add {name}`"))?;
    let adapter = cmd.last().unwrap().rsplit('/').next().unwrap();
    if cmd[0] == "npx" && on_path(adapter) {
        return Ok(of(vec![adapter.to_string()]));
    }
    if !on_path(cmd[0]) {
        bail!("{label} over ACP needs {} on PATH", cmd[0]);
    }
    if !on_path(bin) {
        bail!("{label} isn't connected. Connect it under Settings, Providers, or with `telar agents add {name}`");
    }
    Ok(of(cmd.iter().map(|s| s.to_string()).collect()))
}

/// Agents that look usable here, for model lists: (spec, label, command line).
pub fn available() -> Vec<(String, String, String)> {
    let mine = configured();
    let known = KNOWN.iter().filter(|k| on_path(k.2) && !mine.iter().any(|m| m.name == k.0)).filter_map(|k| Some((format!("acp/{}", k.0), k.1.to_string(), command(k.0).ok()?.command.join(" "))));
    let mut out: Vec<_> = known.collect();
    out.extend(mine.into_iter().map(|m| (format!("acp/{}", m.name), m.label, m.launch.command.join(" "))));
    out
}

/// ACP's "auth required" error.
pub(crate) const AUTH_REQUIRED: &str = "(-32000)";
const SIGN_IN: &str = "It needs a sign-in: connect it under Settings, Providers, or with `telar agents add`";

/// A running agent process and its ACP session.
pub struct Client {
    /// Its answer to `initialize`: what it can do, and how to sign in to it.
    pub(crate) init: Value,
    tx: std_mpsc::Sender<String>,
    rx: mpsc::UnboundedReceiver<Value>,
    next: u64,
    pub session: String,
    /// Mode ids the agent offers (`session/new`'s `modes`).
    pub modes: Vec<String>,
    /// The mode it started in, and the one it is in.
    own_mode: String,
    mode: String,
    /// Takes pictures in a prompt.
    images: bool,
    stderr: Arc<Mutex<String>>,
    child: Child,
}

impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Client {
    /// Starts the agent in `cwd`, initializes ACP v1 and opens a session.
    pub async fn start(launch: &Launch, cwd: &Path) -> Result<Self> {
        let mut c = Self::launch(launch, cwd).await?;
        match c.open(cwd).await {
            Err(e) if e.to_string().contains(AUTH_REQUIRED) => bail!("{e:#}. {SIGN_IN}"),
            r => r.map(|_| c),
        }
    }

    /// Starts the agent and initializes ACP v1.
    pub(crate) async fn launch(Launch { command, env }: &Launch, cwd: &Path) -> Result<Self> {
        let mut child = crate::workspace::own_program(&command[0], &command[1..], cwd).envs(env).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().with_context(|| format!("starting {}", command.join(" ")))?;
        let (mut stdin, stdout, mut err) = (child.stdin.take().unwrap(), child.stdout.take().unwrap(), child.stderr.take().unwrap());
        // Plain threads: a writer that outlives a dropped turn (so a cancel still goes out),
        // a reader, and the last few KB of stderr for error messages.
        let (tx, wrx) = std_mpsc::channel::<String>();
        std::thread::spawn(move || {
            for line in wrx {
                if writeln!(stdin, "{line}").and_then(|_| stdin.flush()).is_err() {
                    break;
                }
            }
        });
        let (rtx, rx) = mpsc::unbounded_channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if rtx.send(v).is_err() {
                        break;
                    }
                }
            }
        });
        let stderr = Arc::new(Mutex::new(String::new()));
        let tail = stderr.clone();
        std::thread::spawn(move || {
            let mut buf = [0u8; 4096];
            while let Ok(n @ 1..) = err.read(&mut buf) {
                let mut t = tail.lock().unwrap();
                t.push_str(&String::from_utf8_lossy(&buf[..n]));
                if t.len() > 4000 {
                    let cut = t.ceil_char_boundary(t.len() - 4000);
                    t.drain(..cut);
                }
            }
        });
        let mut c = Self { init: Value::Null, tx, rx, next: 0, session: String::new(), modes: vec![], images: false, own_mode: String::new(), mode: String::new(), stderr, child };
        let init = c.call("initialize", json!({"protocolVersion": 1, "clientCapabilities": {"auth": {"terminal": true}}, "clientInfo": {"name": "telar", "version": env!("CARGO_PKG_VERSION")}})).await?;
        if init["protocolVersion"].as_u64() != Some(1) {
            bail!("the agent speaks ACP version {}, Telar speaks 1", init["protocolVersion"]);
        }
        c.images = init["agentCapabilities"]["promptCapabilities"]["image"] == true;
        c.init = init;
        Ok(c)
    }

    pub(crate) async fn open(&mut self, cwd: &Path) -> Result<()> {
        let new = self.call("session/new", json!({"cwd": cwd.display().to_string(), "mcpServers": []})).await?;
        self.session = new["sessionId"].as_str().context("session/new returned no sessionId")?.into();
        self.modes = new["modes"]["availableModes"].as_array().into_iter().flatten().filter_map(|m| m["id"].as_str().map(String::from)).collect();
        self.own_mode = new["modes"]["currentModeId"].as_str().unwrap_or_default().into();
        self.mode = self.own_mode.clone();
        Ok(())
    }

    fn send(&self, v: Value) {
        let _ = self.tx.send(v.to_string());
    }

    fn request(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        self.send(json!({"jsonrpc": "2.0", "id": self.next, "method": method, "params": params}));
        self.next
    }

    fn respond(&self, id: &Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    async fn recv(&mut self) -> Result<Value> {
        match self.rx.recv().await {
            Some(v) => Ok(v),
            None => {
                let err = self.stderr.lock().unwrap().trim().to_string();
                let last: Vec<_> = err.lines().rev().take(8).collect::<Vec<_>>().into_iter().rev().collect();
                bail!("the agent exited{}", if last.is_empty() { String::new() } else { format!(": {}", last.join("\n")) })
            }
        }
    }

    /// A request outside a turn. Requests from the agent meanwhile get "not supported".
    pub(crate) async fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        let id = self.request(method, params);
        loop {
            let m = self.recv().await?;
            if m["id"].as_u64() == Some(id) && m.get("method").is_none() {
                if let Some(e) = m.get("error") {
                    bail!("{method} failed: {} ({})", e["message"].as_str().unwrap_or("error"), e["code"]);
                }
                return Ok(m["result"].clone());
            }
            if m.get("method").is_some() && m.get("id").is_some() {
                self.unsupported(&m);
            }
        }
    }

    fn unsupported(&self, m: &Value) {
        self.send(json!({"jsonrpc": "2.0", "id": m["id"], "error": {"code": -32601, "message": format!("{} is not supported by this client", m["method"].as_str().unwrap_or("?"))}}));
    }
}

/// Sends `session/cancel` if a turn is dropped before it ends (Stop in the app).
struct CancelOnDrop {
    tx: std_mpsc::Sender<String>,
    session: String,
    armed: bool,
}

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        if self.armed {
            let _ = self.tx.send(json!({"jsonrpc": "2.0", "method": "session/cancel", "params": {"sessionId": self.session}}).to_string());
        }
    }
}

/// The agent's mode for one of Telar's (Claude Code's ids; others are skipped). It is the one
/// that asks about everything, also in full access: Telar answers by its own mode and rules, and
/// never sees a call the agent doesn't ask about.
fn mode_id(m: Mode) -> &'static str {
    if m == Mode::Plan { "plan" } else { "default" }
}

/// One agent tool call as Telar shows it.
struct Pending {
    /// Its id in Telar's log.
    id: String,
    name: String,
    args: Value,
    kind: String,
    shown: bool,
    done: bool,
}

/// Telar's name for an ACP tool kind, so rules like `bash(...)` and the app's views apply.
fn name_of(kind: &str, args: &Value) -> String {
    match kind {
        "read" => "read",
        "edit" | "delete" | "move" if args.get("content").is_some() && args.get("old_string").is_none() => "write",
        "edit" | "delete" | "move" => "edit",
        "execute" => "bash",
        "search" => "grep",
        "fetch" => "web_fetch",
        "think" => "think",
        k if !k.is_empty() => k,
        _ => "tool",
    }
    .into()
}

fn text_of(content: &Value) -> String {
    content.as_array().into_iter().flatten().filter_map(|c| match c["type"].as_str() {
        Some("content") => c["content"]["text"].as_str().map(String::from),
        Some("diff") => Some(format!("Changed {}", c["path"].as_str().unwrap_or("a file"))),
        _ => None,
    }).collect::<Vec<_>>().join("\n")
}

impl Agent {
    /// One user turn handed to the ACP agent; follow-ups typed meanwhile go next.
    pub(crate) async fn acp_turns(&mut self, task: Input, sink: &mut dyn FnMut(&Ev)) -> Result<End> {
        let Kind::Acp(launch) = self.provider.kind.clone() else { unreachable!() };
        if self.acp.is_none() {
            self.emit(Ev::Status { state: State::Working }, sink)?;
            self.acp = Some(Client::start(&launch, &self.tools.ws.root).await?);
        }
        let mut next = Some(task);
        let mut end = End::Done;
        while let Some(input) = next.take() {
            end = self.acp_prompt(input, sink).await?;
            let mut queued: Vec<Input> = vec![];
            while let Some(input) = self.steered(sink).await? {
                self.emit(Ev::User { text: input.text.clone(), images: input.images.clone(), note: false }, sink)?;
                queued.push(input);
            }
            if !queued.is_empty() {
                let text = queued.iter().map(|q| q.text.as_str()).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n");
                let images: Vec<Image> = queued.into_iter().flat_map(|q| q.images).collect();
                next = Some(Input { text, images });
            }
        }
        Ok(end)
    }

    /// Takes in a mode picked in the app; the agent's mode to switch to when that isn't the one
    /// it is in.
    fn acp_mode(&mut self) -> Option<String> {
        self.sync_mode();
        let c = self.acp.as_ref()?;
        // A broken managed policy leaves only reads, and calls it isn't asked about can't be stopped.
        let want = if self.perm.locked.is_some() { "plan" } else { mode_id(self.perm.mode) };
        let want = if c.modes.iter().any(|m| m == want) { want } else { c.own_mode.as_str() };
        (want != c.mode).then(|| want.to_string())
    }

    async fn acp_prompt(&mut self, Input { text: task, images }: Input, sink: &mut dyn FnMut(&Ev)) -> Result<End> {
        self.turn += 1;
        self.checkpoint(sink).await?;
        self.emit(Ev::Status { state: State::Working }, sink)?;
        let mut mode = self.mode.as_ref().map(|m| m.subscribe());
        let want = self.acp_mode();
        let c = self.acp.as_mut().unwrap();
        // Leftovers of a cancelled turn: refuse its pending permission requests.
        while let Ok(m) = c.rx.try_recv() {
            if m["method"] == "session/request_permission" {
                c.respond(&m["id"], json!({"outcome": {"outcome": "cancelled"}}));
            }
        }
        if !images.is_empty() && !c.images {
            bail!("{} doesn't take images. Pick a model that does, or send the message without them.", self.provider.spec);
        }
        let mut prompt: Vec<Value> = images.iter().filter_map(|i| Some(json!({"type": "image", "mimeType": i.mime(), "data": i.data()?}))).collect();
        if prompt.is_empty() || !task.trim().is_empty() {
            prompt.insert(0, json!({"type": "text", "text": task}));
        }
        let sid = c.session.clone();
        if let Some(mode) = want {
            c.call("session/set_mode", json!({"sessionId": sid, "modeId": mode})).await?;
            c.mode = mode;
        }
        let id = c.request("session/prompt", json!({"sessionId": sid, "prompt": prompt}));
        let mut guard = CancelOnDrop { tx: c.tx.clone(), session: sid, armed: true };
        let mut switching: Option<(u64, String)> = None;
        self.partial = Default::default();
        let (mut calls, mut order) = (HashMap::<String, Pending>::new(), Vec::<String>::new());
        let stop = loop {
            let picked = async {
                let changed = match &mut mode {
                    Some(m) => m.changed().await.is_ok(),
                    None => false,
                };
                if !changed {
                    std::future::pending::<()>().await; // nobody can change it
                }
            };
            let m = tokio::select! {
                biased; // a stricter mode goes out before the agent's next step is looked at
                _ = picked => {
                    // Without waiting for the answer: the agent may be waiting for one of ours.
                    if let Some(mode) = self.acp_mode() {
                        let c = self.acp.as_mut().unwrap();
                        let params = json!({"sessionId": c.session, "modeId": mode});
                        switching = Some((c.request("session/set_mode", params), mode.clone()));
                        c.mode = mode;
                    }
                    continue;
                }
                m = self.acp.as_mut().unwrap().recv() => m?,
            };
            match m["method"].as_str() {
                None if switching.as_ref().is_some_and(|(n, _)| m["id"].as_u64() == Some(*n)) => {
                    let (_, mode) = switching.take().unwrap();
                    if let Some(e) = m.get("error") {
                        self.acp.as_mut().unwrap().mode.clear(); // unknown: the next prompt sets it again
                        bail!("stopped, because the agent didn't switch to its mode {mode}: {}", e["message"].as_str().unwrap_or("error"));
                    }
                }
                None if m["id"].as_u64() == Some(id) => {
                    if let Some(e) = m.get("error") {
                        let hint = if e["code"] == -32000 { format!(". {SIGN_IN}") } else { String::new() };
                        bail!("the agent failed: {}{hint}", e["message"].as_str().unwrap_or("error"));
                    }
                    break m["result"]["stopReason"].as_str().unwrap_or("end_turn").to_string();
                }
                Some("session/update") => self.acp_update(&m["params"]["update"], &mut calls, &mut order, sink)?,
                Some("session/request_permission") => {
                    let r = self.acp_permit(&m["params"], &mut calls, &mut order, sink)?;
                    self.acp.as_ref().unwrap().respond(&m["id"], r);
                }
                Some(_) if m.get("id").is_some() => self.acp.as_ref().unwrap().unsupported(&m),
                _ => {}
            }
        };
        guard.armed = false;
        for cid in order.clone() {
            self.acp_show(&cid, &mut calls, sink)?;
        }
        let text = std::mem::take(&mut self.partial.text);
        if !text.is_empty() {
            self.emit(Ev::Assistant { text, calls: vec![], stopped: false }, sink)?;
        }
        Ok(match stop.as_str() {
            "max_tokens" | "max_turn_requests" => End::MaxTurns,
            _ => End::Done,
        })
    }

    /// Logs a tool call once it has its input (agents often send it in a later update).
    fn acp_show(&mut self, id: &str, calls: &mut HashMap<String, Pending>, sink: &mut dyn FnMut(&Ev)) -> Result<()> {
        let Some(p) = calls.get_mut(id).filter(|p| !p.shown) else { return Ok(()) };
        p.shown = true;
        p.id = self.own_id(id);
        let call = Call { id: p.id.clone(), name: p.name.clone(), args_json: p.args.to_string() };
        let text = std::mem::take(&mut self.partial.text);
        self.emit(Ev::Assistant { text, calls: vec![call], stopped: false }, sink)
    }

    fn acp_merge(&self, u: &Value, calls: &mut HashMap<String, Pending>, order: &mut Vec<String>) -> String {
        let id = u["toolCallId"].as_str().unwrap_or_default().to_string();
        let p = calls.entry(id.clone()).or_insert_with(|| {
            order.push(id.clone());
            Pending { id: String::new(), name: String::new(), args: json!({}), kind: String::new(), shown: false, done: false }
        });
        if let Some(k) = u["kind"].as_str() {
            p.kind = k.into();
        }
        if u["rawInput"].as_object().is_some_and(|o| !o.is_empty()) {
            p.args = u["rawInput"].clone();
        }
        // A diff says exactly what changes, in the shape the app's review reads.
        if let Some(d) = u["content"].as_array().into_iter().flatten().find(|c| c["type"] == "diff") {
            p.args = match d["oldText"].as_str() {
                Some(old) => json!({"path": d["path"], "old_string": old, "new_string": d["newText"]}),
                None => json!({"path": d["path"], "content": d["newText"]}),
            };
        }
        if let Some(t) = u["title"].as_str() {
            p.args["title"] = t.into();
        }
        // Paths inside the project are shown and matched against rules relative to it.
        let root = format!("{}/", self.tools.ws.root.display());
        for k in ["path", "file_path"] {
            if let Some(rel) = p.args[k].as_str().and_then(|v| v.strip_prefix(&root)).map(String::from) {
                p.args[k] = rel.into();
            }
        }
        p.name = name_of(&p.kind, &p.args);
        id
    }

    fn acp_update(&mut self, u: &Value, calls: &mut HashMap<String, Pending>, order: &mut Vec<String>, sink: &mut dyn FnMut(&Ev)) -> Result<()> {
        match u["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => {
                if let Some(t) = u["content"]["text"].as_str() {
                    sink(&Ev::TextDelta { text: t.into() });
                    self.partial.text.push_str(t);
                }
            }
            // For watching only, like a model's own: not in the log.
            "agent_thought_chunk" => {
                if let Some(t) = u["content"]["text"].as_str() {
                    sink(&Ev::ReasoningDelta { text: t.into() });
                }
            }
            "tool_call" | "tool_call_update" => {
                let id = self.acp_merge(u, calls, order);
                let status = u["status"].as_str().unwrap_or_default();
                if matches!(status, "in_progress" | "completed" | "failed") {
                    self.acp_show(&id, calls, sink)?;
                }
                let p = calls.get_mut(&id).unwrap();
                if matches!(status, "completed" | "failed") && !p.done {
                    p.done = true;
                    let mut content = text_of(&u["content"]);
                    if content.is_empty() && !u["rawOutput"].is_null() {
                        content = u["rawOutput"].as_str().map(String::from).unwrap_or_else(|| u["rawOutput"].to_string());
                    }
                    let content = if content.len() > 4000 { format!("{}…", &content[..content.floor_char_boundary(4000)]) } else { content };
                    let (id, name) = (p.id.clone(), p.name.clone());
                    self.emit(Ev::ToolResult { id, name, ok: status == "completed", content, images: vec![] }, sink)?;
                }
            }
            // The plan shows like Telar's own todo list.
            "plan" => {
                let items: Vec<Value> = u["entries"].as_array().into_iter().flatten().map(|e| json!({"text": e["content"], "status": if e["status"] == "completed" { "done".into() } else { e["status"].clone() }})).collect();
                self.turn_plans += 1;
                let id = self.own_id(&format!("plan-{}", self.turn_plans));
                let text = std::mem::take(&mut self.partial.text);
                self.emit(Ev::Assistant { text, calls: vec![Call { id: id.clone(), name: "todo".into(), args_json: json!({"items": items}).to_string() }], stopped: false }, sink)?;
                self.emit(Ev::ToolResult { id, name: "todo".into(), ok: true, content: "Plan updated.".into(), images: vec![] }, sink)?;
            }
            // Context used, and the session's cost so far: Telar logs the increase.
            "usage_update" => {
                let total = u["cost"]["amount"].as_f64();
                let cost = total.map(|t| (t - self.acp_cost).max(0.0));
                self.acp_cost = total.unwrap_or(self.acp_cost);
                let used = u["used"].as_u64().unwrap_or(0);
                // `used` is the context's current size, not new tokens: keep the largest.
                let grown = used.saturating_sub(self.totals.lock().unwrap().0);
                self.spend((grown, 0, 0, cost));
                self.emit(Ev::Usage { input: used, cached: 0, output: 0, cost }, sink)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Answers the agent's permission request with the session's rules, asking the user
    /// when they say ask. Deny rules win, as for Telar's own tools.
    fn acp_permit(&mut self, p: &Value, calls: &mut HashMap<String, Pending>, order: &mut Vec<String>, sink: &mut dyn FnMut(&Ev)) -> Result<Value> {
        let id = self.acp_merge(&p["toolCall"], calls, order);
        self.acp_show(&id, calls, sink)?;
        let call = &calls[&id];
        let (name, args) = (call.name.clone(), call.args.clone());
        let class = tools::class(&name).unwrap_or(if call.kind == "read" || call.kind == "search" { Class::Read } else { Class::Exec });
        self.sync_mode();
        // Agents send absolute paths; `check` sees through every spelling of one.
        let (mut arg, (mut decision, mut reason)) = self.tools.check(&self.perm, &name, class, &args);
        if arg.is_empty() {
            arg = args["title"].as_str().unwrap_or_default().into();
            (decision, reason) = self.perm.check(&name, class, &arg);
        }
        let mut answer = if decision == Decision::Allow { Answer::Allow } else { Answer::Deny };
        if decision == Decision::Ask {
            self.emit(Ev::Status { state: State::BlockedPermission }, sink)?;
            let rule = crate::perm::suggest(&name, &arg);
            answer = self.asker.as_mut().map_or(Answer::Deny, |ask| ask(&name, &arg, &reason, &rule));
            if answer == Answer::Always && !rule.is_empty() {
                self.perm.add(Decision::Allow, &rule)?;
            }
            decision = if answer == Answer::Deny { Decision::Deny } else { Decision::Allow };
            self.emit(Ev::Status { state: State::Working }, sink)?;
        }
        if decision != Decision::Allow || class != Class::Read {
            self.emit(Ev::Permission { tool: name, arg, decision, reason }, sink)?;
        }
        let prefer: &[&str] = match answer {
            Answer::Allow => &["allow_once", "allow_always"],
            Answer::Always => &["allow_always", "allow_once"],
            Answer::Deny => &["reject_once", "reject_always"],
        };
        let options = p["options"].as_array().cloned().unwrap_or_default();
        let pick = prefer.iter().find_map(|k| options.iter().find(|o| o["kind"] == *k)).and_then(|o| o["optionId"].as_str());
        Ok(match pick {
            Some(o) => json!({"outcome": {"outcome": "selected", "optionId": o}}),
            None => json!({"outcome": {"outcome": "cancelled"}}),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The project may be a stranger's, with a package of the adapter's name in it.
    #[cfg(unix)]
    #[tokio::test]
    async fn npx_does_not_look_in_the_project() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let (npx, proj, at) = (d.path().join("npx"), d.path().join("p"), d.path().join("at"));
        std::fs::create_dir(&proj).unwrap();
        std::fs::write(&npx, format!("#!/bin/sh\necho \"$@\" > {}\n", at.display())).unwrap();
        std::fs::set_permissions(&npx, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(Client::start(&Launch { command: vec![npx.display().to_string(), "-y".into(), "x".into()], env: BTreeMap::new() }, &proj).await.is_err());
        assert_eq!(std::fs::read_to_string(at).unwrap(), format!("--prefix {} -y x\n", crate::session::home().display()));
    }

    #[test]
    fn hand_written_entries_and_connected_ones_share_the_file() {
        let old = "# mine\nexample = \"example-agent --acp\" # keep\n";
        let c = Configured { name: "gemini".into(), label: "Gemini CLI".into(), version: Some("1.2".into()), launch: Launch { command: vec!["npx".into(), "a b".into()], env: BTreeMap::from([("K".into(), "v \"x\"".into())]) } };
        let both = with(old, "gemini", Some(&c)).unwrap();
        assert!(both.starts_with(old), "{both}");
        assert_eq!(parse(&both), [Configured { name: "example".into(), label: "example".into(), version: None, launch: Launch { command: vec!["example-agent".into(), "--acp".into()], env: BTreeMap::new() } }, c.clone()]);
        assert_eq!(with(&both, "gemini", Some(&c)).unwrap(), both, "again changes nothing");
        assert_eq!(with(&both, "gemini", None).unwrap(), old);
        assert!(with("broken", "gemini", Some(&c)).is_err());
    }
}
