//! `telar acp`: Telar as an Agent Client Protocol agent, for editors such as Zed. The
//! other direction, Telar hosting another agent, is `acp.rs`; both speak protocol v1,
//! JSON-RPC 2.0 with one message per line. stdout carries nothing else.
//!
//! Each session runs on its own thread with a current-thread runtime, like the app's: a
//! permission question blocks only its own session. The connection's thread reads stdin,
//! so it can cancel a session that is busy or waiting for an answer.
//!
//! The editor's session id is not a Telar session id: Telar's session starts with the
//! first prompt, and one loaded again goes on in a new linked session, as `--resume`
//! does. The file `acp` in the session's folder holds the editor's id, so the next load
//! finds the latest part.
// ponytail: files are read from disk, not through the client's fs methods, so unsaved
// editor buffers aren't seen; questions use the permission dialog, as the
// protocol has no stable request for them.

use anyhow::{Context, Result, bail};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc as std_mpsc};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

use crate::agent::{Agent, Answer, End, PlanAnswer};
use crate::image::{self, Input};
use crate::perm::{self, Class, Mode, Perm};
use crate::profile::Profile;
use crate::providers::Call;
use crate::session::{self, Ev, Session, State};
use crate::start::Setup;
use crate::tools;
use crate::workspace::Workspace;

pub struct Opts {
    /// Default: settings.toml's `model`.
    pub model: Option<String>,
    pub mode: Mode,
    pub profile: Profile,
    pub max_cost: Option<f64>,
}

/// A prompt waiting for its turn, and whether it was cancelled.
struct Prompt {
    id: Value,
    text: String,
    /// Checked, and saved once there is a session to keep them.
    images: Vec<Vec<u8>>,
    cancelled: watch::Receiver<bool>,
}

struct Live {
    prompts: mpsc::UnboundedSender<Prompt>,
    cancels: Vec<watch::Sender<bool>>,
    mode: watch::Sender<Mode>,
    root: PathBuf,
    thread: std::thread::JoinHandle<()>,
}

/// The editor's side: what goes to stdout, and the answers Telar waits for.
#[derive(Default)]
struct Client {
    next: AtomicU64,
    waiting: Mutex<HashMap<u64, (String, std_mpsc::Sender<Value>)>>,
}

impl Client {
    fn send(&self, v: Value) {
        let mut out = std::io::stdout().lock();
        // A closed pipe also closes stdin, which ends the server.
        let _ = writeln!(out, "{}", session::redact(&v.to_string())).and_then(|_| out.flush());
    }

    fn result(&self, id: &Value, result: Value) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    fn error(&self, id: &Value, code: i32, message: &str) {
        self.send(json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}));
    }

    fn update(&self, session: &str, update: Value) {
        self.send(json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": session, "update": update}}));
    }

    fn say(&self, session: &str, kind: &str, text: &str) {
        self.update(session, json!({"sessionUpdate": kind, "content": {"type": "text", "text": text}}));
    }

    /// Asks the user to pick an option and blocks until they do. None: cancelled.
    fn pick(&self, session: &str, tool_call: Value, options: Value, cancelled: &watch::Receiver<bool>) -> Option<String> {
        let (tx, rx) = std_mpsc::channel();
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        self.waiting.lock().unwrap().insert(id, (session.into(), tx));
        // `cancel` sets the flag before it looks at `waiting`, so one of the two sees the other.
        if *cancelled.borrow() {
            self.waiting.lock().unwrap().remove(&id);
            return None;
        }
        self.send(json!({"jsonrpc": "2.0", "id": id, "method": "session/request_permission", "params": {"sessionId": session, "toolCall": tool_call, "options": options}}));
        rx.recv().ok()?["outcome"]["optionId"].as_str().map(String::from)
    }

    /// Ends every running and queued prompt of a session, and the question it waits on.
    fn cancel(&self, session: &str, live: &mut Live) {
        for c in live.cancels.drain(..) {
            c.send_replace(true);
        }
        self.waiting.lock().unwrap().retain(|_, (s, _)| s != session);
    }
}

/// Serves one client on stdin and stdout until it closes stdin.
pub fn serve(opts: Opts) -> Result<()> {
    let client = Arc::new(Client::default());
    let opts = Arc::new(opts);
    let mut live: HashMap<String, Live> = HashMap::new();
    let mut ending = vec![];
    // Closing stdin is one way for an editor to end this, a signal the other.
    let (tx, lines) = std_mpsc::channel();
    let stop = tx.clone();
    tokio::spawn(async move {
        crate::workspace::interrupted().await;
        let _ = stop.send(None);
    });
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines().map_while(Result::ok) {
            let _ = tx.send(Some(line));
        }
        let _ = tx.send(None);
    });
    while let Ok(Some(line)) = lines.recv() {
        if line.trim().is_empty() {
            continue;
        }
        let Ok(m) = serde_json::from_str::<Value>(&line) else {
            client.error(&Value::Null, -32700, "not JSON");
            continue;
        };
        let (id, p) = (&m["id"], &m["params"]);
        let Some(method) = m["method"].as_str() else {
            if let Some((_, tx)) = id.as_u64().and_then(|n| client.waiting.lock().unwrap().remove(&n)) {
                let _ = tx.send(m["result"].clone());
            }
            continue;
        };
        let sid = p["sessionId"].as_str().unwrap_or_default().to_string();
        match method {
            "initialize" => client.result(id, json!({
                "protocolVersion": 1,
                "agentInfo": {"name": "telar", "title": "Telar", "version": env!("CARGO_PKG_VERSION")},
                "agentCapabilities": {
                    "loadSession": true,
                    "promptCapabilities": {"image": true, "audio": false, "embeddedContext": true},
                    "mcpCapabilities": {"http": true, "sse": false},
                    "sessionCapabilities": {"close": {}},
                },
                "authMethods": [],
            })),
            "session/new" | "session/load" => {
                let prior = match (method == "session/load").then(|| latest(&sid)).transpose() {
                    Ok(p) => p,
                    Err(e) => {
                        client.error(id, -32602, &format!("{e:#}"));
                        continue;
                    }
                };
                let sid = if prior.is_some() { sid } else { format!("acp-{}", session::new_id()) };
                if let Some(mut old) = live.remove(&sid) {
                    client.cancel(&sid, &mut old);
                    ending.push(old.thread);
                }
                let root = PathBuf::from(p["cwd"].as_str().unwrap_or_default());
                let (prompts, rx) = mpsc::unbounded_channel();
                let mode = watch::Sender::new(opts.mode);
                let start = Start { client: client.clone(), opts: opts.clone(), id: id.clone(), sid: sid.clone(), cwd: root.clone(), prior, servers: servers(&p["mcpServers"]), mode: mode.clone() };
                let thread = std::thread::Builder::new().name(sid.clone()).spawn(move || start.run(rx))?;
                live.insert(sid, Live { prompts, cancels: vec![], mode, root, thread });
            }
            "session/prompt" => {
                let images = match prompt_images(&p["prompt"]) {
                    Ok(i) => i,
                    Err(e) => {
                        client.error(id, -32602, &format!("{e:#}"));
                        continue;
                    }
                };
                if images.is_empty() && prompt_text(&p["prompt"], Path::new("/")).trim().is_empty() {
                    client.error(id, -32602, "the prompt is empty");
                    continue;
                }
                let sent = live.get_mut(&sid).is_some_and(|l| {
                    let (tx, cancelled) = watch::channel(false);
                    l.cancels.retain(|c| !c.is_closed());
                    l.cancels.push(tx);
                    l.prompts.send(Prompt { id: id.clone(), text: prompt_text(&p["prompt"], &l.root), images, cancelled }).is_ok()
                });
                if !sent {
                    client.error(id, -32602, "no such session; start one with session/new or session/load");
                }
            }
            "session/cancel" => {
                if let Some(l) = live.get_mut(&sid) {
                    client.cancel(&sid, l);
                }
            }
            "session/set_mode" => {
                let mode = p["modeId"].as_str().and_then(Mode::from_name);
                match (live.get(&sid), mode) {
                    (Some(l), Some(m)) => match perm::load_settings(&mut Perm::new(m), Path::new("/"), false) {
                        Ok(_) => {
                            l.mode.send_replace(m);
                            client.result(id, json!({}));
                        }
                        Err(e) => client.error(id, -32602, &format!("{e:#}")),
                    },
                    _ => client.error(id, -32602, "no such session or mode"),
                }
            }
            "session/close" => {
                if let Some(mut l) = live.remove(&sid) {
                    client.cancel(&sid, &mut l);
                    ending.push(l.thread);
                }
                client.result(id, json!({}));
            }
            _ if id.is_null() => {} // a notification Telar has no use for
            _ => client.error(id, -32601, &format!("{method} is not supported")),
        }
    }
    // The editor is gone: stop what runs, and let sessions end their commands and servers.
    for (sid, mut l) in live {
        client.cancel(&sid, &mut l);
        ending.push(l.thread);
    }
    let until = Instant::now() + Duration::from_secs(5);
    while ending.iter().any(|t| !t.is_finished()) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

/// The folder of the newest Telar session that is part of the editor's session `sid`, or
/// the Telar session with that id.
fn latest(sid: &str) -> Result<PathBuf> {
    let root = session::data_home().join("sessions");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root).map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).collect()).unwrap_or_default();
    dirs.sort();
    let hit = dirs.iter().rev().find(|d| std::fs::read_to_string(d.join("acp")).is_ok_and(|s| s == sid));
    hit.or_else(|| dirs.iter().find(|d| d.file_name().is_some_and(|n| n == sid))).cloned().with_context(|| format!("no session {sid:?}"))
}

/// The MCP servers the editor hands over, in the format of Telar's own configs.
fn servers(list: &Value) -> Vec<crate::mcp::Config> {
    let pairs = |v: &Value| -> Value { v.as_array().into_iter().flatten().filter_map(|e| Some((e["name"].as_str()?.to_string(), e["value"].clone()))).collect::<serde_json::Map<_, _>>().into() };
    list.as_array().into_iter().flatten().filter_map(|s| {
        let spec = match s["url"].as_str() {
            Some(url) => json!({"type": s["type"].as_str().unwrap_or("http"), "url": url, "headers": pairs(&s["headers"])}),
            None => json!({"command": s["command"], "args": s["args"], "env": pairs(&s["env"])}),
        };
        Some(crate::mcp::Config { name: s["name"].as_str()?.into(), spec, source: "the editor".into() })
    }).collect()
}

/// A prompt's blocks as text. Files are named by their path in the project.
fn prompt_text(blocks: &Value, root: &Path) -> String {
    let name = |uri: &str| {
        let Some(url) = reqwest::Url::parse(uri).ok().filter(|u| u.scheme() == "file") else { return uri.to_string() };
        let Ok(path) = url.to_file_path() else { return uri.to_string() };
        let at = url.fragment().map(|f| format!("#{f}")).unwrap_or_default(); // a selection's lines
        format!("{}{at}", path.strip_prefix(root).unwrap_or(&path).display())
    };
    blocks.as_array().into_iter().flatten().map(|b| match b["type"].as_str().unwrap_or_default() {
        "text" => b["text"].as_str().unwrap_or_default().to_string(),
        "resource_link" => name(b["uri"].as_str().unwrap_or_default()),
        "resource" => {
            let r = &b["resource"];
            format!("\n<file path=\"{}\">\n{}\n</file>\n", name(r["uri"].as_str().unwrap_or_default()), r["text"].as_str().unwrap_or("(not text)"))
        }
        "image" => String::new(), // `prompt_images`
        k => format!("[{k} not shown: Telar takes text and images]"),
    }).collect()
}

fn prompt_images(blocks: &Value) -> Result<Vec<Vec<u8>>> {
    let data = |b: &Value| (b["type"] == "image").then(|| b["data"].as_str().unwrap_or_default().to_string());
    image::decode(&blocks.as_array().into_iter().flatten().filter_map(data).collect::<Vec<_>>())
}

/// What a session's thread needs to start.
struct Start {
    client: Arc<Client>,
    opts: Arc<Opts>,
    /// The `session/new` or `session/load` request to answer.
    id: Value,
    sid: String,
    cwd: PathBuf,
    prior: Option<PathBuf>,
    servers: Vec<crate::mcp::Config>,
    mode: watch::Sender<Mode>,
}

impl Start {
    fn run(mut self, mut prompts: mpsc::UnboundedReceiver<Prompt>) {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        rt.block_on(async {
            // Problems such as a missing key show now, not after the first message.
            let setup = match self.setup().await {
                Ok(s) => s,
                Err(e) => return self.client.error(&self.id, -32603, &format!("{e:#}")),
            };
            let (history, bad) = match self.prior.as_deref().map(Session::load).transpose() {
                Ok(h) => h.unwrap_or_default(),
                Err(e) => return self.client.error(&self.id, -32603, &format!("{e:#}")),
            };
            let view = Arc::new(Mutex::new(View { client: self.client.clone(), sid: self.sid.clone(), root: setup.ws.root.clone(), n: 0, open: Default::default(), asking: String::new(), live: false }));
            for ev in history.into_iter().chain(session::skipped(bad)) {
                view.lock().unwrap().on(&ev);
            }
            view.lock().unwrap().live = true;
            self.opened(&setup);
            let mut agent: Option<(Agent, crate::tree::Tree)> = None;
            // The running prompt's flag, for the closures that ask the user.
            let cancelled = Arc::new(Mutex::new(watch::channel(false).1));
            while let Some(mut p) = prompts.recv().await {
                *cancelled.lock().unwrap() = p.cancelled.clone();
                let end = tokio::select! {
                    biased; // a cancel is seen before the agent gets to its next step
                    _ = p.cancelled.wait_for(|c| *c) => None,
                    r = async {
                        let text = match &mut agent {
                            Some((a, tree)) => {
                                let (text, shell) = tree.expand(&p.text);
                                a.shell = shell;
                                text
                            }
                            None => {
                                let (a, tree, first) = self.agent(setup.clone(), &p.text, &view, &cancelled).await?;
                                agent = Some((a, tree));
                                first
                            }
                        };
                        let a = &mut agent.as_mut().unwrap().0;
                        let images = image::save_all(&a.session.dir, &p.images)?;
                        a.run(Input { text, images }, &mut |ev| view.lock().unwrap().on(ev)).await
                    } => Some(r),
                };
                // A run can also end by itself on the refusal that a cancelled question gives.
                let end = end.filter(|_| !*p.cancelled.borrow());
                if let (None, Some((a, _))) = (&end, &mut agent) {
                    let _ = a.stopped(&mut |ev| view.lock().unwrap().on(ev));
                }
                let mut v = view.lock().unwrap();
                match end {
                    None => {
                        v.stop();
                        self.client.result(&p.id, json!({"stopReason": "cancelled"}));
                    }
                    Some(Ok(end)) => {
                        let (reason, note) = match end {
                            End::Done => ("end_turn", ""),
                            End::MaxTurns => ("max_turn_requests", ""),
                            End::Budget => ("end_turn", "Stopped: the spend limit is reached."),
                            End::Stuck => ("end_turn", "Stopped: the agent kept repeating a call that can't succeed."),
                            End::VerifyFailed => ("end_turn", "Finished, but its own check still fails."),
                        };
                        if !note.is_empty() {
                            v.note(note);
                        }
                        self.client.result(&p.id, json!({"stopReason": reason}));
                    }
                    Some(Err(e)) => {
                        v.stop();
                        self.client.error(&p.id, -32603, &format!("{e:#}"));
                    }
                }
            }
        });
    }

    /// What is checked when the session opens and used by its first prompt.
    async fn setup(&mut self) -> Result<Setup> {
        if !self.cwd.is_absolute() {
            bail!("cwd must be an absolute path, not {:?}", self.cwd);
        }
        let ws = Workspace::new(&self.cwd).with_context(|| format!("opening {}", self.cwd.display()))?;
        let mut s = Setup::open(ws, self.opts.mode, false)?;
        s.profile = self.opts.profile;
        s.settings.model = self.opts.model.clone().or(s.settings.model);
        s.settings.max_cost = self.opts.max_cost.or(s.settings.max_cost);
        s.prior = self.prior.clone();
        s.servers = std::mem::take(&mut self.servers);
        s.connect().await?;
        Ok(s)
    }

    /// Answers the request that opened the session, then lists the slash commands.
    fn opened(&self, s: &Setup) {
        let modes = [
            (Mode::Ask, "Ask first", "Asks before edits and commands"),
            (Mode::AcceptEdits, "Accept edits", "Edits run; commands still ask"),
            (Mode::Plan, "Plan", "Read-only, until you approve its plan"),
            (Mode::Auto, "Auto", "Edits run; a reviewer model approves each command"),
            (Mode::Full, "Full access", "Everything runs, except what deny and ask rules hold back"),
        ];
        let allowed = modes.iter().filter(|m| s.perm.clone().set_mode(m.0)).map(|(m, name, d)| json!({"id": m.name(), "name": name, "description": d}));
        let mut r = json!({"modes": {"currentModeId": s.perm.mode.name(), "availableModes": allowed.collect::<Vec<_>>()}});
        if self.prior.is_none() {
            r["sessionId"] = self.sid.clone().into();
        }
        self.client.result(&self.id, r);
        let tree = crate::tree::load(&s.ws.root, s.trusted);
        let own = tree.commands.iter().map(|c| json!({"name": c.name, "description": c.description, "input": {"hint": "arguments"}}));
        let compact = json!({"name": "compact", "description": "Summarize the conversation so far to free up context", "input": {"hint": "what to keep"}});
        self.client.update(&self.sid, json!({"sessionUpdate": "available_commands_update", "availableCommands": std::iter::once(compact).chain(own).collect::<Vec<_>>()}));
    }

    /// Starts Telar's session for the first prompt: the agent, its harness tree, and the
    /// prompt as the model gets it.
    async fn agent(&self, mut setup: Setup, prompt: &str, view: &Arc<Mutex<View>>, cancelled: &Arc<Mutex<watch::Receiver<bool>>>) -> Result<(Agent, crate::tree::Tree, String)> {
        setup.perm.set_mode(*self.mode.borrow()); // the editor may have switched it since
        let started = setup.begin(None)?;
        std::fs::write(started.session.dir.join("acp"), &self.sid)?;
        let changed = started.setup.note.clone();
        let mut on = |ev: &Ev| match ev {
            Ev::Notice { message } if changed.as_ref() == Some(message) => view.lock().unwrap().note(message),
            Ev::SessionStart { trusted: false, .. } if changed.is_none() => view.lock().unwrap().note(&format!("This folder isn't trusted, so its own settings, hooks and MCP servers are off. To turn them on, run `telar trust {}` and start a new thread.", self.cwd.display())),
            Ev::Mcp { server, error: Some(e), .. } if e == crate::mcp_auth::NEEDED => view.lock().unwrap().note(&format!("The MCP server {server} needs sign-in: run `telar mcp login {server}` in the project folder. The next thread uses it.")),
            Ev::Mcp { server, error: Some(e), .. } => view.lock().unwrap().note(&format!("The MCP server {server} didn't start: {e}")),
            _ => {}
        };
        let (mut a, tree, first) = started.agent(prompt, &mut on).await?;
        view.lock().unwrap().root = a.tools.ws.root.clone();
        a.mode = Some(self.mode.clone());
        let (v, c) = (view.clone(), cancelled.clone());
        a.asker = Some(Arc::new(move |tool, arg, reason, rule| {
            let (client, sid, call, temporary) = v.lock().unwrap().asked(tool, arg, reason);
            let mut options = vec![json!({"optionId": "allow", "name": "Allow", "kind": "allow_once"})];
            if !rule.is_empty() {
                options.push(json!({"optionId": "always", "name": format!("Always allow {rule}"), "kind": "allow_always"}));
            }
            options.push(json!({"optionId": "reject", "name": "Reject", "kind": "reject_once"}));
            let flag = c.lock().unwrap().clone();
            let answer = match client.pick(&sid, call.clone(), options.into(), &flag).as_deref() {
                Some("allow") => Answer::Allow,
                Some("always") => Answer::Always,
                _ => Answer::Deny,
            };
            let status = if answer == Answer::Deny { "failed" } else if temporary { "completed" } else { "in_progress" };
            client.update(&sid, json!({"sessionUpdate": "tool_call_update", "toolCallId": call["toolCallId"], "status": status}));
            answer
        }));
        let (v, c) = (view.clone(), cancelled.clone());
        a.questioner = Some(Arc::new(move |question, options| {
            // Only a choice fits the permission dialog; any other answer is a message.
            const LATER: &str = "(in their next message. Stop here: ask the question in your reply and end your turn)";
            if options.is_empty() {
                return Some(LATER.into());
            }
            let (client, sid, call, _) = v.lock().unwrap().asked("ask_user", question, "");
            let mut picks: Vec<Value> = options.iter().enumerate().map(|(i, o)| json!({"optionId": i.to_string(), "name": o, "kind": "allow_once"})).collect();
            picks.push(json!({"optionId": "other", "name": "Answer in a message", "kind": "reject_once"}));
            let flag = c.lock().unwrap().clone();
            let pick = client.pick(&sid, call, picks.into(), &flag)?;
            Some(pick.parse::<usize>().ok().and_then(|i| options.get(i).cloned()).unwrap_or_else(|| LATER.into()))
        }));
        let (v, c) = (view.clone(), cancelled.clone());
        a.planner = Some(Arc::new(move |_, modes| {
            // The dialog has no room for a comment or an edited plan: those come as a message.
            let (client, sid, call, _) = v.lock().unwrap().asked("submit_plan", "", "");
            let mut picks: Vec<Value> = modes.iter().map(|m| match m {
                Mode::AcceptEdits => json!({"optionId": m.name(), "name": "Approve and accept edits", "kind": "allow_always"}),
                _ => json!({"optionId": m.name(), "name": "Approve, ask before each step", "kind": "allow_once"}),
            }).collect();
            picks.push(json!({"optionId": "revise", "name": "Change something", "kind": "reject_once"}));
            let flag = c.lock().unwrap().clone();
            let pick = client.pick(&sid, call, picks.into(), &flag)?;
            Some(match modes.iter().find(|m| m.name() == pick) {
                Some(m) => PlanAnswer::Approve { mode: *m, edited: None },
                None => PlanAnswer::Revise(String::new()),
            })
        }));
        Ok((a, tree, first))
    }
}

/// A tool call the client was shown and that has no result yet.
struct Open {
    /// The model's id. Some models use the same ones every turn, so the client gets `shown`.
    id: String,
    shown: String,
    name: String,
    args: Value,
    /// The client was told that it runs.
    started: bool,
    /// The files an edit is about to change, as they are before it.
    before: Vec<(PathBuf, Option<String>)>,
}

/// Turns Telar's events into session updates.
struct View {
    client: Arc<Client>,
    sid: String,
    root: PathBuf,
    /// Tool calls shown so far.
    n: u64,
    /// Open calls by lane, each list in the order it runs: the session's own under "", a
    /// subagent's under its `task` call's id.
    open: BTreeMap<String, Vec<Open>>,
    /// The lane that asked the user last.
    asking: String,
    /// False while an earlier conversation is replayed: files are not what they were then.
    live: bool,
}

impl View {
    fn on(&mut self, ev: &Ev) {
        match ev {
            // Streamed already, except in a replay.
            Ev::TextDelta { text } => self.client.say(&self.sid, "agent_message_chunk", text),
            // An empty one only says that it thinks.
            Ev::ReasoningDelta { text } if !text.is_empty() => self.client.say(&self.sid, "agent_thought_chunk", text),
            Ev::Assistant { text, .. } if !self.live && !text.is_empty() => {
                self.client.say(&self.sid, "agent_message_chunk", text);
                self.call(ev, "", "");
            }
            Ev::User { text, images, note: false } if !self.live => {
                // Without the environment note and a command's expanded text.
                let t = text.rsplit("</env>").next().unwrap_or(text).trim();
                let t = t.strip_prefix("<command-name>").and_then(|r| r.split_once("</command-name>")).map_or(t, |(c, _)| c);
                self.client.say(&self.sid, "user_message_chunk", t);
                for (i, data) in images.iter().filter_map(|i| Some((i, i.data()?))) {
                    self.client.update(&self.sid, json!({"sessionUpdate": "user_message_chunk", "content": {"type": "image", "mimeType": i.mime(), "data": data}}));
                }
            }
            Ev::Retry { error, wait: Some(s) } if self.live => self.note(&format!("No complete reply yet ({}). Trying again in {s} s.", error.lines().next().unwrap_or_default())),
            Ev::Retry { error, .. } if self.live => self.note(&format!("The answer above broke off ({}); it goes on below.", error.lines().next().unwrap_or_default())),
            Ev::Fallback { to, error, .. } if self.live => self.note(&format!("The model failed ({}); going on with {to}.", error.lines().next().unwrap_or_default())),
            Ev::Notice { message } => self.note(message),
            Ev::Plan { mode: Some(m), .. } if self.live => self.client.update(&self.sid, json!({"sessionUpdate": "current_mode_update", "currentModeId": m})),
            Ev::Subagent { id, agent, ev } => {
                self.start("", Some(id)); // several run together, not only the first
                self.call(ev, id, &format!("{agent}: "));
            }
            ev => self.call(ev, "", ""),
        }
    }

    /// Telar's own words, set apart from the model's.
    fn note(&self, text: &str) {
        self.client.say(&self.sid, "agent_message_chunk", &format!("\n\n*{text}*\n\n"));
    }

    /// Tool calls and their results; `lane` says whose they are.
    fn call(&mut self, ev: &Ev, lane: &str, by: &str) {
        match ev {
            Ev::Assistant { calls, .. } => {
                for c in calls {
                    let args: Value = serde_json::from_str(&c.args_json).unwrap_or_default();
                    if c.name == "todo" {
                        if lane.is_empty() {
                            self.plan(&args);
                        }
                        continue;
                    }
                    self.show(c, args, lane, by);
                }
                self.start(lane, None);
            }
            Ev::ToolResult { id, ok, content, .. } => {
                let Some(calls) = self.open.get_mut(lane) else { return };
                let Some(i) = calls.iter().position(|o| o.id == *id) else { return };
                let o = calls.remove(i);
                let mut shown: Vec<Value> = if *ok { changes(&o.before) } else { vec![] };
                if shown.is_empty() {
                    if o.name == "submit_plan" || matches!(tools::class(&o.name), Some(Class::Edit)) {
                        shown = self.preview(&o.name, &o.args);
                    }
                    // Prose reads as Markdown; anything else is shown as it is.
                    let prose = matches!(o.name.as_str(), "task" | "ask_user" | "submit_plan");
                    shown.push(text_block(&if prose { content.clone() } else { fence(content, "") }));
                }
                self.client.update(&self.sid, json!({"sessionUpdate": "tool_call_update", "toolCallId": o.shown, "status": if *ok { "completed" } else { "failed" }, "content": shown}));
                if lane.is_empty() {
                    // Of a subagent that was stopped: no result came for them.
                    let left = self.open.remove(id).unwrap_or_default();
                    self.fail(left);
                }
                self.start(lane, None);
            }
            Ev::Status { state: State::BlockedPermission | State::BlockedQuestion } => self.asking = lane.into(),
            _ => {}
        }
    }

    fn show(&mut self, c: &Call, args: Value, lane: &str, by: &str) {
        self.n += 1;
        let shown = format!("call-{}", self.n);
        let paths = self.paths(&c.name, &args);
        let line = args["offset"].as_u64().filter(|_| c.name == "read");
        let locations: Vec<Value> = paths.iter().map(|p| if let Some(l) = line { json!({"path": p, "line": l}) } else { json!({"path": p}) }).collect();
        self.client.update(&self.sid, json!({
            "sessionUpdate": "tool_call", "toolCallId": shown, "title": format!("{by}{}", title(&c.name, &args)), "kind": kind(&c.name), "status": "pending",
            "rawInput": args, "locations": locations, "content": self.preview(&c.name, &args),
        }));
        self.open.entry(lane.into()).or_default().push(Open { id: c.id.clone(), shown, name: c.name.clone(), args, started: false, before: vec![] });
    }

    /// Marks a call as running: the one with `id`, or the lane's next. Calls of one turn run
    /// one after another, except subagents that run together.
    fn start(&mut self, lane: &str, id: Option<&str>) {
        let at = |v: &Vec<Open>| v.iter().position(|o| id.is_none_or(|id| o.id == id));
        let Some((o, i)) = self.open.get(lane).and_then(|v| at(v).map(|i| (&v[i], i))).filter(|(o, _)| !o.started) else { return };
        let before = if self.live && matches!(o.name.as_str(), "write" | "edit" | "apply_patch") {
            self.paths(&o.name, &o.args).into_iter().map(|p| (p.clone(), small_text(&p))).collect()
        } else {
            vec![]
        };
        let o = &mut self.open.get_mut(lane).unwrap()[i];
        (o.started, o.before) = (true, before);
        self.client.update(&self.sid, json!({"sessionUpdate": "tool_call_update", "toolCallId": o.shown, "status": "in_progress"}));
    }

    /// The call a question is about, as the request shows it. One made inside another (a
    /// script's MCP call) has no entry of its own, so it gets one: the last value says so.
    fn asked(&mut self, tool: &str, arg: &str, reason: &str) -> (Arc<Client>, String, Value, bool) {
        let running = self.open.get(&self.asking).and_then(|v| v.first()).filter(|o| o.name == tool);
        let why = (!reason.is_empty()).then(|| text_block(&format!("Asks because: {reason}")));
        let (call, temporary) = match running {
            Some(o) => {
                let content: Vec<Value> = self.preview(tool, &o.args).into_iter().chain(why).collect();
                (json!({"toolCallId": o.shown, "title": title(tool, &o.args), "kind": kind(tool), "status": "pending", "rawInput": o.args, "content": content}), false)
            }
            None => {
                self.n += 1;
                // A long argument (a call from an `execute` script) is no title: whole in the content.
                let long = arg.chars().nth(200).is_some();
                let content: Vec<Value> = long.then(|| text_block(arg)).into_iter().chain(why).collect();
                let title = if long { tool.to_string() } else { format!("{tool} {arg}") };
                let mut call = json!({"toolCallId": format!("call-{}", self.n), "title": title.trim(), "kind": kind(tool), "status": "pending", "content": content});
                call["sessionUpdate"] = "tool_call".into();
                self.client.update(&self.sid, call.clone());
                call.as_object_mut().unwrap().remove("sessionUpdate");
                (call, true)
            }
        };
        (self.client.clone(), self.sid.clone(), call, temporary)
    }

    fn plan(&self, args: &Value) {
        let entries: Vec<Value> = args["items"].as_array().into_iter().flatten().map(|i| {
            let status = match i["status"].as_str() {
                Some("done") => "completed",
                Some("in_progress") => "in_progress",
                _ => "pending",
            };
            json!({"content": i["text"].as_str().unwrap_or_default(), "priority": "medium", "status": status})
        }).collect();
        self.client.update(&self.sid, json!({"sessionUpdate": "plan", "entries": entries}));
    }

    /// Ends what a stopped or failed run left open.
    fn stop(&mut self) {
        let left = std::mem::take(&mut self.open).into_values().flatten().collect();
        self.fail(left);
    }

    fn fail(&self, calls: Vec<Open>) {
        for o in calls {
            self.client.update(&self.sid, json!({"sessionUpdate": "tool_call_update", "toolCallId": o.shown, "status": "failed"}));
        }
    }

    fn paths(&self, name: &str, args: &Value) -> Vec<PathBuf> {
        match name {
            "apply_patch" => tools::patch_files(args).into_iter().map(|(_, p)| self.root.join(p)).collect(),
            "read" | "write" | "edit" => tools::path_arg(args).map(|p| self.root.join(p)).into_iter().collect(),
            _ => vec![],
        }
    }

    /// What a call is about to do, as far as its arguments say.
    fn preview(&self, name: &str, args: &Value) -> Vec<Value> {
        let path = self.paths(name, args).into_iter().next();
        let s = |k: &str| args[k].as_str().unwrap_or_default();
        match (name, path) {
            ("edit", Some(p)) => vec![json!({"type": "diff", "path": p, "oldText": s("old_string"), "newText": s("new_string")})],
            ("write", Some(p)) => vec![json!({"type": "diff", "path": p, "oldText": if self.live { small_text(&p) } else { None }, "newText": s("content")})],
            ("apply_patch", _) => vec![text_block(&fence(s("input"), "diff"))],
            ("execute", _) => vec![text_block(&fence(s("code"), "python"))],
            ("submit_plan", _) => vec![text_block(s("plan"))],
            _ => vec![],
        }
    }
}

/// The diffs of files that are not what they were.
fn changes(before: &[(PathBuf, Option<String>)]) -> Vec<Value> {
    before.iter().filter_map(|(p, old)| {
        let new = small_text(p);
        (new != *old).then(|| json!({"type": "diff", "path": p, "oldText": old, "newText": new.unwrap_or_default()}))
    }).collect()
}

/// A text file whole, unless it is too large to send twice with every edit.
fn small_text(p: &Path) -> Option<String> {
    std::fs::metadata(p).ok().filter(|m| m.is_file() && m.len() < 500_000)?;
    std::fs::read_to_string(p).ok()
}

fn text_block(text: &str) -> Value {
    json!({"type": "content", "content": {"type": "text", "text": text}})
}

/// A Markdown code block that `text` can't close early.
fn fence(text: &str, lang: &str) -> String {
    let mut marks = "```".to_string();
    while text.contains(&marks) {
        marks.push('`');
    }
    format!("{marks}{lang}\n{}\n{marks}", text.trim_end())
}

/// ACP's tool kinds, for the client's icons.
fn kind(name: &str) -> &'static str {
    match name {
        "read" | "skill" => "read",
        "write" | "edit" | "apply_patch" => "edit",
        "glob" | "grep" | "tool_search" => "search",
        "bash" | "bash_output" | "execute" => "execute",
        "web_fetch" | "web_search" => "fetch",
        "submit_plan" => "switch_mode",
        _ => "other",
    }
}

fn title(name: &str, args: &Value) -> String {
    let arg = tools::perm_arg(name, args);
    let code = |t: &str| format!("`{}`", t.replace('`', "'"));
    match name {
        "bash" => code(&arg),
        "read" => format!("Read {arg}"),
        "write" => format!("Write {arg}"),
        "edit" | "apply_patch" => format!("Edit {arg}"),
        "glob" => format!("Find {}", code(&arg)),
        "grep" => format!("Search for {}", code(&arg)),
        "web_fetch" => format!("Fetch {arg}"),
        "web_search" => format!("Search the web for {arg}"),
        "skill" => format!("Load the skill {arg}"),
        "execute" => "Run a script".into(),
        "submit_plan" => "Plan to approve".into(),
        "ask_user" => args["question"].as_str().unwrap_or("Question").into(),
        "task" => format!("Subagent: {}", args["description"].as_str().unwrap_or("task")),
        n => n.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_blocks_become_text_with_project_paths() {
        let blocks = json!([
            {"type": "text", "text": "Look at "},
            {"type": "resource_link", "uri": "file:///w/src/a%20b.rs#L3:9", "name": "a b.rs"},
            {"type": "text", "text": " and "},
            {"type": "resource_link", "uri": "https://example.com/x", "name": "x"},
            {"type": "resource", "resource": {"uri": "file:///other/c.txt", "text": "hi"}},
        ]);
        assert_eq!(prompt_text(&blocks, Path::new("/w")), "Look at src/a b.rs#L3:9 and https://example.com/x\n<file path=\"/other/c.txt\">\nhi\n</file>\n");
        assert_eq!(fence("a\n```\nb", ""), "````\na\n```\nb\n````");
    }

    #[test]
    fn the_editors_servers_use_telars_format() {
        let s = servers(&json!([{"name": "db", "command": "/bin/db", "args": ["-x"], "env": [{"name": "A", "value": "1"}]}, {"type": "http", "name": "web", "url": "http://localhost:1", "headers": [{"name": "X", "value": "2"}]}]));
        assert_eq!(s[0].spec, json!({"command": "/bin/db", "args": ["-x"], "env": {"A": "1"}}));
        assert_eq!(s[1].spec, json!({"type": "http", "url": "http://localhost:1", "headers": {"X": "2"}}));
    }
}
