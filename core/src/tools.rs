//! Built-in tools. The schemas are fixed and ordered so the prompt prefix never changes
//! (PLAN §4.1). Output follows the SWE-agent ACI guards (GAPS 1.6): windowed file
//! views with line numbers, short structured search results, an explicit "no output",
//! and edits that break a syntax check are rolled back with the error shown.
//!
//! `tool_search` is listed only when MCP tools wait behind it, and `web_search` only when
//! a search backend is configured.

use anyhow::{Context, Result, anyhow, bail};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::perm::{Class, Perm};
use crate::providers::{Call, Tool};
use crate::session::Decision;
use crate::workspace::{Hold, Workspace, kill_group};

const READ_WINDOW: usize = 400;
const MAX_LINE: usize = 2000;
const OUT_LINES: usize = 200;
const OUT_BYTES: usize = 30_000;
const SEARCH_HITS: usize = 200;

fn tool(name: &str, description: &str, schema: Value) -> Tool {
    Tool { name: name.into(), description: description.into(), schema }
}

/// Default tool surface, in a fixed order.
pub fn defs() -> Vec<Tool> {
    vec![
        tool("bash", "Run a shell command in the project root, for builds, tests and git. Long output is cut, with the full text saved to a file.", json!({
            "type": "object", "required": ["command"],
            "properties": {
                "command": {"type": "string"},
                "timeout_s": {"type": "integer", "description": "Default 120, max 1800."},
                "background": {"type": "boolean", "description": "For servers and watchers: returns an id for bash_output at once."}
            }
        })),
        tool("bash_output", "New output and status of a background command, or stop it with kill.", json!({
            "type": "object", "required": ["id"],
            "properties": {"id": {"type": "string"}, "kill": {"type": "boolean"}}
        })),
        tool("read", "Read a text file with line numbers, 400 lines at a time.", json!({
            "type": "object", "required": ["path"],
            "properties": {
                "path": {"type": "string"},
                "offset": {"type": "integer", "description": "First line, 1-based."},
                "limit": {"type": "integer"}
            }
        })),
        tool("write", "Create or overwrite a file.", json!({
            "type": "object", "required": ["path", "content"],
            "properties": {"path": {"type": "string"}, "content": {"type": "string"}}
        })),
        tool("edit", "Replace an exact string in a file you have read. old_string must match once, whitespace included, unless replace_all is true.", json!({
            "type": "object", "required": ["path", "old_string", "new_string"],
            "properties": {
                "path": {"type": "string"},
                "old_string": {"type": "string"},
                "new_string": {"type": "string"},
                "replace_all": {"type": "boolean"}
            }
        })),
        tool("glob", "List files matching a glob such as **/*.ext, respecting .gitignore.", json!({
            "type": "object", "required": ["pattern"],
            "properties": {"pattern": {"type": "string"}, "path": {"type": "string"}}
        })),
        tool("grep", "Search file contents with a regex, respecting .gitignore.", json!({
            "type": "object", "required": ["pattern"],
            "properties": {
                "pattern": {"type": "string"},
                "path": {"type": "string"},
                "glob": {"type": "string", "description": "Only matching files, e.g. *.ext"},
                "ignore_case": {"type": "boolean"}
            }
        })),
        tool("todo", "Replace the task list. One item in_progress at a time.", json!({
            "type": "object", "required": ["items"],
            "properties": {"items": {"type": "array", "items": {
                "type": "object", "required": ["text", "status"],
                "properties": {"text": {"type": "string"}, "status": {"type": "string", "enum": ["pending", "in_progress", "done"]}}
            }}}
        })),
        tool("web_fetch", "Fetch a web page or file as text.", json!({
            "type": "object", "required": ["url"],
            "properties": {"url": {"type": "string"}}
        })),
    ]
    .into_iter()
    .chain(search_backend().map(|_| {
        tool("web_search", "Search the web. Returns titles, URLs and snippets; read a page with web_fetch.", json!({
            "type": "object", "required": ["query"],
            "properties": {"query": {"type": "string"}, "max_results": {"type": "integer", "description": "Default 5, max 10."}}
        }))
    }))
    .chain([
        tool("ask_user", "Ask the user for a decision you can't proceed without, with options if they are known.", json!({
            "type": "object", "required": ["question"],
            "properties": {"question": {"type": "string"}, "options": {"type": "array", "items": {"type": "string"}}}
        })),
    ])
    .collect()
}

/// `submit_plan`, which only a session in plan mode gets, after its other tools. Its text is
/// also how the model hears that it is in plan mode.
pub fn plan_def() -> Tool {
    tool("submit_plan", "This session is in plan mode: you can read and search, also with git log, show, diff or blame, but edits and other commands are refused. To change something, look around, then call this with your plan and wait. The user approves it, which ends plan mode, or says what to change. Just answer a question that needs no changes.", json!({
        "type": "object", "required": ["plan"],
        "properties": {"plan": {"type": "string", "description": "Markdown: the goal, the files to change, the steps in order, and how you will check the result."}}
    }))
}

const PATCH_HELP: &str = "Create, change or delete files with a patch. Read a file before changing it. Format:\n\n*** Begin Patch\n*** Add File: path/to/new.py\n+every line of the new file, each starting with +\n*** Update File: path/to/file.py\n@@ def function_or_class_line_near_the_change():\n three lines of unchanged context, each starting with a space\n-a line to remove\n+a line to add\n context after\n*** Delete File: path/to/old.py\n*** End Patch\n\nRepeat @@ sections for more changes in one file, in file order. Context and - lines must match the file. Paths are relative to the project root.";

/// Search backends: a SearXNG instance (`SEARXNG_URL`, self-hosted, no key) or Tavily
/// (`TAVILY_API_KEY`, `telar connect tavily`).
enum Search {
    Searx(String),
    Tavily(String),
}

fn search_backend() -> Option<Search> {
    if let Ok(u) = std::env::var("SEARXNG_URL") {
        return Some(Search::Searx(u.trim_end_matches('/').to_string()));
    }
    crate::creds::get("TAVILY_API_KEY").map(Search::Tavily)
}

pub fn class(name: &str) -> Option<Class> {
    Some(match name {
        // bash_output only reads or stops processes this agent started.
        // A proposed skill waits for review, so writing one changes nothing yet.
        "read" | "glob" | "grep" | "todo" | "bash_output" | "ask_user" | "submit_plan" | "skill" | "propose_skill" => Class::Read,
        "write" | "edit" | "apply_patch" | "memory" => Class::Edit,
        // Fetching can send data out (prompt injection), so it asks like bash does.
        "bash" | "web_fetch" | "web_search" | "execute" => Class::Exec,
        _ => return None,
    })
}

/// A file tool's path, under any of the names models use for it.
pub fn path_arg(args: &Value) -> Option<&str> {
    s(args, "path").ok()
}

/// The files an `apply_patch` call changes, each with the tool it is like (`write` for a
/// new file, `edit` otherwise), so permission rules and hooks see every one.
pub fn patch_files(args: &Value) -> Vec<(&'static str, String)> {
    let ops = args["input"].as_str().and_then(|t| crate::patch::parse(t).ok()).unwrap_or_default();
    ops.iter().map(|o| (o.tool(), o.path().to_string())).collect()
}

/// The argument permission rules match against: the command for bash, the path otherwise, all
/// arguments as compact JSON for an MCP tool without one. `Tools::check` also settles how a
/// path is spelled.
pub fn perm_arg(name: &str, args: &Value) -> String {
    let k = match name {
        "bash" => "command",
        "execute" => "code",
        "glob" | "grep" => "pattern",
        "web_fetch" => "url",
        "web_search" => "query",
        "bash_output" => "id",
        "skill" | "propose_skill" => "name",
        "memory" => "scope",
        "apply_patch" => return patch_files(args).into_iter().map(|(_, p)| p).collect::<Vec<_>>().join(", "),
        _ => "path",
    };
    // Same lookup as the tools use, so an alias like `cmd` can't slip past deny rules.
    match s(args, k) {
        Ok(a) => a.to_string(),
        Err(_) if name.starts_with("mcp__") => args.to_string(),
        Err(_) => String::new(),
    }
}

pub struct Tools {
    pub ws: Workspace,
    /// Where full outputs of truncated commands go (inside the session folder).
    pub out_dir: PathBuf,
    bg: Mutex<Vec<Bg>>,
    /// Files read or written in this run, with a hash of their content as the model knows it:
    /// only those may be overwritten whole, and only while they still hold that.
    seen: Mutex<std::collections::HashMap<PathBuf, u64>>,
    /// The image file `read` just read or the pictures an MCP tool returned, for the agent to
    /// show to the model.
    pub pictures: Mutex<Vec<Vec<u8>>>,
    /// Skills the `skill` tool can load (from the harness tree).
    pub skills: Vec<crate::tree::Skill>,
    /// Subagents the `task` tool can start; empty in a subagent (no nesting).
    pub agents: Vec<crate::tree::AgentDef>,
    /// Connected MCP servers, shared with subagents.
    pub mcp: std::sync::Arc<crate::mcp::Mcp>,
    /// A subagent's tool list (`tools:` in its file); None allows every tool.
    pub only: Option<Vec<String>>,
    /// Deferred MCP tools that `tool_search` has loaded.
    loaded: Mutex<std::collections::BTreeSet<String>>,
    /// `apply_patch` replaces `edit` and `write` (the codex-like profile).
    pub patch: bool,
    /// Language servers that report errors after edits (trusted folders only).
    pub lsp: Option<std::sync::Arc<crate::lsp::Lsp>>,
    /// Code mode: the folder of the generated Python client for the MCP tools, which
    /// `execute` scripts import (`write_client`). None: no `execute` tool.
    pub code_mode: Option<PathBuf>,
}

/// A Python identifier from a server or tool name (`my-server` -> `my_server`).
fn ident(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    if s.chars().next().is_none_or(|c| c.is_ascii_digit()) { format!("_{s}") } else { s }
}

/// The `execute` side of code mode. The script's prints go to Telar as `{"out": ...}`
/// lines on the real stdout, tool calls as `{"call": ..., "args": ...}`, and Telar
/// answers each call with one `{"ok": ..., "text": ...}` line on stdin.
const PY_BRIDGE: &str = r#"import json, sys

_real = sys.stdout


class _Out:
    def write(self, s):
        if s:
            _real.write(json.dumps({"out": s}) + "\n")
            _real.flush()
        return len(s)

    def flush(self):
        pass


sys.stdout = _Out()


class ToolError(Exception):
    pass


def call(name, args):
    _real.write(json.dumps({"call": name, "args": args}) + "\n")
    _real.flush()
    r = json.loads(sys.stdin.readline())
    if not r.get("ok"):
        raise ToolError(r.get("text", ""))
    t = r.get("text", "")
    try:
        return json.loads(t)
    except ValueError:
        return t
"#;

/// Whether a subagent's tool list names a tool, by itself or with `prefix*`.
fn allows(only: &[String], name: &str) -> bool {
    let edits = name == "apply_patch" && only.iter().any(|o| o == "edit" || o == "write");
    edits || only.iter().any(|o| o == name || o.strip_suffix('*').is_some_and(|p| name.starts_with(p)))
}

/// The largest page `web_fetch` reads: all of it is held in memory.
const FETCH_MAX: usize = 20 << 20;

/// More MCP tools than this go behind `tool_search` instead of into every request.
pub const DEFER_AT: usize = 15;

/// A background command: its process group and how much of its log was shown.
struct Bg {
    child: std::process::Child,
    /// After `child`: released once the command is gone.
    _hold: Option<Hold>,
    log: PathBuf,
    shown: usize,
}

impl Drop for Tools {
    /// Background commands never outlive the run that started them.
    fn drop(&mut self) {
        for b in self.bg.get_mut().unwrap().iter_mut() {
            if b.child.try_wait().ok().flatten().is_none() {
                kill_group(b.child.id());
                let _ = b.child.wait();
            }
        }
    }
}

/// Small local models send numbers and booleans as strings ("120", "true"); accept both.
fn num(a: &Value, k: &str) -> Option<u64> {
    a[k].as_u64().or_else(|| a[k].as_str().and_then(|s| s.trim().parse().ok()))
}

fn flag(a: &Value, k: &str) -> bool {
    a[k].as_bool().unwrap_or_else(|| a[k].as_str().is_some_and(|s| s.eq_ignore_ascii_case("true")))
}

/// Names small models use instead of the schema's.
const ALIASES: &[(&str, &[&str])] = &[("command", &["cmd", "script"]), ("path", &["file_path", "filePath", "file", "filename"]), ("pattern", &["regex", "query"])];

fn s<'a>(a: &'a Value, k: &str) -> Result<&'a str> {
    let alias = ALIASES.iter().find(|(n, _)| *n == k).into_iter().flat_map(|(_, al)| al.iter()).find_map(|al| a[*al].as_str());
    a[k].as_str().or(alias).ok_or_else(|| {
        let sent: Vec<&String> = a.as_object().map(|o| o.keys().collect()).unwrap_or_default();
        anyhow!("missing string argument {k:?} (you sent {sent:?}); use the argument names from the tool schema")
    })
}

/// Reverts applied `edit` and `write` calls of a logged session, newest first, for the
/// app's per-hunk review. An edit swaps its new text back for the old, only where the new
/// text appears exactly once; a write puts the file back from its turn's checkpoint, only
/// where the file still holds what the call wrote, and after a checkpoint of how it is now.
/// An id `call#path` reverts only that file of an `apply_patch` call; a call of the subagent
/// that a `task` call started has the id `task/call`.
/// Returns the calls that could not be reverted, with why.
// ponytail: a write restores the file as it was before the whole turn, so an earlier edit to
// the same file in that turn goes too; snapshot per call if that bites.
pub async fn revert(data: &Path, evs: &[crate::session::Ev], ids: &[String]) -> Vec<(String, String)> {
    use crate::session::Ev;
    let cwd = evs.iter().find_map(|e| if let Ev::SessionStart { cwd, .. } = e { Some(cwd.clone()) } else { None }).unwrap_or_default();
    let call_id = |id: &str| id.split_once('#').map_or(id, |(c, _)| c).to_string();
    // Each event with the start of its calls' ids: a subagent numbers its calls on its own.
    let all: Vec<(String, &Ev)> = evs.iter().map(|e| if let Ev::Subagent { id, ev, .. } = e { (format!("{id}/"), &**ev) } else { (String::new(), e) }).collect();
    let mut order: Vec<(usize, &String)> = ids.iter().map(|id| (all.iter().position(|(of, e)| matches!(e, Ev::ToolResult { id: i, .. } if format!("{of}{i}") == call_id(id))).unwrap_or(0), id)).collect();
    order.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let mut failed = vec![];
    for (at, id) in order {
        let one = async {
            let Some((of, Ev::ToolResult { id: call, ok: true, .. })) = all.get(at).filter(|_| at > 0) else { bail!("it was not applied") };
            let only = id.split_once('#').map(|(_, p)| p);
            let call = all[..at].iter().rev().filter(|(o, _)| o == of).find_map(|(_, e)| if let Ev::Assistant { calls, .. } = e { calls.iter().find(|c| c.id == *call) } else { None }).context("call not found")?;
            let a: Value = serde_json::from_str(&call.args_json)?;
            let ws = Workspace::new(&cwd)?;
            let restore = || async {
                let commit = evs[..at].iter().rev().find_map(|e| if let Ev::Checkpoint { commit, .. } = e { Some(commit) } else { None }).context("no checkpoint for that turn")?;
                let cp = crate::checkpoint::Checkpoints::open(data, Path::new(&cwd)).await.context("git is needed to revert a write")?;
                let ops = if call.name == "apply_patch" { crate::patch::parse(s(&a, "input")?)? } else { vec![] };
                let files: Vec<String> = if call.name == "apply_patch" { patch_files(&a).into_iter().map(|(_, p)| p).filter(|p| only.is_none_or(|o| o == p)).collect() } else { vec![s(&a, "path")?.to_string()] };
                let mut back = vec![];
                for f in files {
                    let path = ws.resolve(&f)?;
                    let before = cp.file_at(commit, &ws.rel(&path)).await?;
                    let now = if path.exists() { Some(ws.load(&path)?) } else { None };
                    if now == before {
                        continue; // nothing left to do, e.g. one file of the patch was reverted before
                    }
                    let wrote = if call.name == "write" {
                        Some(Some(s(&a, "content")?.as_bytes().to_vec()))
                    } else {
                        ops.iter().filter(|op| op.path() == f).try_fold(before.clone(), |text, op| patched(text, op))
                    };
                    if wrote != Some(now) {
                        bail!("{} changed after this call wrote it, and reverting would lose that. Revert the later edits first, or change the file by hand.", ws.rel(&path));
                    }
                    back.push((path, before));
                }
                if !back.is_empty() {
                    cp.snapshot(&format!("before reverting {id}")).await?;
                }
                for (path, before) in back {
                    match before {
                        Some(t) => ws.save(&path, &t)?,
                        None => ws.remove(&path)?,
                    }
                }
                anyhow::Ok(())
            };
            if call.name != "edit" {
                return match call.name.as_str() {
                    "write" | "apply_patch" => restore().await,
                    n => Err(anyhow!("{n} is not an edit")),
                };
            }
            let path = ws.resolve(s(&a, "path")?)?;
            match call.name.as_str() {
                "edit" => {
                    let (old, new) = (s(&a, "old_string")?, s(&a, "new_string")?);
                    let text = std::fs::read_to_string(&path)?;
                    if new.is_empty() || text.matches(new).count() != 1 {
                        bail!("{} changed since, so the edit can't be found; use undo", ws.rel(&path));
                    }
                    std::fs::write(&path, text.replacen(new, old, 1))?;
                }
                n => bail!("{n} is not an edit"),
            }
            Ok(())
        };
        if let Err(e) = one.await {
            failed.push((id.clone(), e.to_string()));
        }
    }
    failed
}

fn hash(bytes: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut h = std::hash::DefaultHasher::new();
    h.write(bytes);
    h.finish()
}

/// What one change of a patch makes of a file; the outer None when it doesn't fit.
fn patched(text: Option<Vec<u8>>, op: &crate::patch::Op) -> Option<Option<Vec<u8>>> {
    use crate::patch::Op;
    Some(match op {
        Op::Add { content, .. } => Some(content.clone().into_bytes()),
        Op::Delete { .. } => None,
        Op::Update { chunks, .. } => Some(crate::patch::apply(std::str::from_utf8(&text?).ok()?, chunks).ok()?.0.into_bytes()),
    })
}

impl Tools {
    pub fn new(mut ws: Workspace, out_dir: PathBuf) -> Self {
        // Clipped results and code mode's client are here, inside the hidden home folder.
        let out = std::path::absolute(&out_dir).unwrap_or_else(|_| out_dir.clone());
        if let Some(sb) = ws.sandbox.as_mut().filter(|sb| !sb.readable.contains(&out)) {
            sb.readable.push(out);
        }
        Self { ws, out_dir, bg: Mutex::new(vec![]), seen: Mutex::default(), pictures: Mutex::default(), skills: vec![], agents: vec![], mcp: Default::default(), only: None, loaded: Mutex::default(), patch: false, lsp: None, code_mode: None }
    }

    /// For the system prompt when MCP tools are deferred: one line per tool.
    pub fn deferred_list(&self) -> Option<String> {
        self.deferred().then(|| {
            let lines: Vec<String> = self.mcp.tools.iter().map(|t| t.line()).collect();
            format!("These MCP tools exist but are not loaded. Load the ones a task needs with tool_search before calling them.\n\n{}", lines.join("\n"))
        })
    }

    /// MCP tools are deferred behind `tool_search` when there are many of them.
    pub fn deferred(&self) -> bool {
        self.mcp.at_first() > DEFER_AT
    }

    /// The built-in tools, plus `skill`, `task`, MCP tools and `tool_search` as the
    /// session has them, limited to a subagent's own list.
    pub fn defs(&self) -> Vec<Tool> {
        let mut d = defs();
        if self.patch {
            d.retain(|t| t.name != "edit" && t.name != "write");
            d.insert(3, tool("apply_patch", PATCH_HELP, json!({
                "type": "object", "required": ["input"],
                "properties": {"input": {"type": "string", "description": "The whole patch, from *** Begin Patch to *** End Patch"}}
            })));
        }
        if self.only.is_none() {
            let mut help = "Give a subagent a search or subtask to save your context. It sees only the prompt: say all it needs. Type explore only reads; several in one reply run together.".to_string();
            if !self.agents.is_empty() {
                let kinds: Vec<String> = self.agents.iter().map(|a| format!("\n- {}: {}", a.name, a.description)).collect();
                help.push_str(&format!(" Subagent types:\n- general-purpose: any task, with every tool{}", kinds.concat()));
            }
            d.push(tool("task", &help, json!({
                "type": "object",
                "properties": {"description": {"type": "string", "description": "3-5 words for the user"}, "prompt": {"type": "string"}, "subagent_type": {"type": "string"}},
                "required": ["prompt"]
            })));
        }
        d.push(tool("memory", "Save one short line for future sessions: a user preference, a correction, a project fact the code doesn't show. No secrets, nothing temporary. Replace or remove stale entries.", json!({
            "type": "object", "required": ["action", "scope"],
            "properties": {
                "action": {"type": "string", "enum": ["add", "replace", "remove"]},
                "scope": {"type": "string", "enum": ["project", "user"], "description": "user: applies to every project"},
                "text": {"type": "string"},
                "old": {"type": "string", "description": "Part of the entry to replace or remove"}
            }
        })));
        d.push(tool("propose_skill", "After a task that took real trial and error and will come up again, propose reusable instructions for it. The user reviews them.", json!({
            "type": "object", "required": ["name", "description", "instructions"],
            "properties": {
                "name": {"type": "string", "description": "lowercase-with-dashes"},
                "description": {"type": "string", "description": "When to use it, in one sentence"},
                "instructions": {"type": "string", "description": "Markdown steps, with commands and pitfalls"}
            }
        })));
        let loaded = self.loaded.lock().unwrap().clone();
        for t in &self.mcp.tools {
            if !self.deferred() && !self.mcp.late.contains(&t.full) || loaded.contains(&t.full) {
                d.push(tool(&t.full, &t.description, t.schema.clone()));
            }
        }
        if self.deferred() || !self.mcp.late.is_empty() {
            d.push(tool("tool_search", "Load deferred MCP tools (listed under Deferred tools in your instructions) so you can call them. Pass words to search names and descriptions, or select:name1,name2 for exact names. Matching tools are available from your next step.", json!({
                "type": "object", "properties": {"query": {"type": "string"}}, "required": ["query"]
            })));
        }
        if let Some(only) = &self.only {
            d.retain(|t| allows(only, &t.name));
        }
        // After the `only` filter, like skill, but a subagent gets it only when its list names it.
        if self.code_mode.is_some() && !self.mcp.tools.is_empty() && self.only.as_ref().is_none_or(|o| o.iter().any(|n| n == "execute")) {
            d.push(tool("execute", &format!("Run a Python 3 script (plain synchronous Python: no await, no top-level return) that calls MCP tools as functions, for chaining several calls or cutting a large result down. Only what the script prints comes back to you. Each function takes keyword arguments and returns the tool's result (parsed JSON when it is JSON, else text), or raises mcp_servers.ToolError when the tool fails. Each call is checked like a direct call to that tool. Example:\n\nfrom mcp_servers import {first}\nr = {first}.{tool}(...)\nprint(r)\n\nFunctions (read <server>.py in the client folder named in <env> for what they do and their arguments):\n{}", self.mcp_signatures(), first = self.mcp_servers()[0], tool = ident(&self.mcp.tools[0].name)), json!({
                "type": "object", "required": ["code"],
                "properties": {"code": {"type": "string", "description": "Python 3 source"}}
            })));
        }
        if self.skills.iter().any(|s| !s.description.is_empty()) {
            d.push(tool("skill", "Load a skill: instructions for a kind of task, listed under Skills in your instructions. Call it before starting a task that matches a skill's description, then follow what it says. Set file to read another file the skill mentions.", json!({
                "type": "object",
                "properties": {"name": {"type": "string"}, "file": {"type": "string", "description": "A file inside the skill's folder, relative to it"}},
                "required": ["name"]
            })));
        }
        d
    }

    /// The subagent type `kind`: from the harness tree, or the built-in `explore`.
    pub fn agent(&self, kind: &str) -> Option<crate::tree::AgentDef> {
        self.agents.iter().find(|d| d.name == kind).cloned().or_else(|| kind.eq_ignore_ascii_case("explore").then(crate::tree::AgentDef::explore))
    }

    /// Whether a subagent with the tool list `only` can change nothing here: each tool it would
    /// get from this session reads files or the web. Deferred MCP tools count too, since it
    /// may load them. An empty list is no limit to `Agent::call`, so it doesn't qualify.
    pub fn only_reads(&self, only: &[String]) -> bool {
        let names = self.defs().into_iter().map(|d| d.name).chain(self.mcp.tools.iter().map(|t| t.full.clone()));
        !only.is_empty() && names.filter(|n| n != "task" && allows(only, n)).all(|n| matches!(n.as_str(), "web_fetch" | "web_search" | "tool_search") || self.class(&n) == Some(Class::Read))
    }

    /// `server.tool(arg, arg?)` per MCP tool, `?` marking optional arguments. Not the late
    /// ones, which would change the tool definitions and with them the prompt's cached start.
    fn mcp_signatures(&self) -> String {
        let sig = |t: &crate::mcp::McpTool| {
            let args: Vec<String> = t.schema["properties"].as_object().into_iter().flatten().map(|(k, _)| {
                let req = t.schema["required"].as_array().is_some_and(|r| r.iter().any(|x| x == k));
                if req { k.clone() } else { format!("{k}?") }
            }).collect();
            format!("{}.{}({})", ident(&t.server), ident(&t.name), args.join(", "))
        };
        self.mcp.tools.iter().filter(|t| !self.mcp.late.contains(&t.full)).map(sig).collect::<Vec<_>>().join("\n")
    }

    fn mcp_servers(&self) -> Vec<String> {
        let mut v: Vec<String> = self.mcp.tools.iter().map(|t| ident(&t.server)).collect();
        v.dedup();
        v
    }

    /// Writes the Python client `execute` scripts import: `mcp_servers/<server>.py`
    /// with one function per tool, its description and arguments as the docstring.
    /// Needs python3 and local commands (not a container).
    pub fn write_client(&mut self) -> Result<()> {
        let python = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("python3").is_file()));
        if self.mcp.tools.is_empty() || !python || self.ws.guest.is_some() {
            return Ok(());
        }
        let dir = self.out_dir.join("code");
        let pkg = dir.join("mcp_servers");
        std::fs::create_dir_all(&pkg)?;
        let imports: String = self.mcp_servers().iter().map(|m| format!("from . import {m}\n")).collect();
        std::fs::write(pkg.join("__init__.py"), format!("from ._telar import ToolError\n{imports}"))?;
        std::fs::write(pkg.join("_telar.py"), PY_BRIDGE)?;
        let mut files: std::collections::BTreeMap<String, String> = Default::default();
        for t in self.mcp.tools.iter() {
            let quoted = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
            let f = files.entry(ident(&t.server)).or_insert_with(|| format!("\"\"\"Tools of the MCP server {}. Each function calls one tool and returns its result.\"\"\"\nfrom ._telar import call\n", quoted(&t.server)));
            let args: Vec<String> = t.schema["properties"].as_object().into_iter().flatten().map(|(k, v)| {
                let req = t.schema["required"].as_array().is_some_and(|r| r.iter().any(|x| x == k));
                format!("    {k} ({}{}): {}", v["type"].as_str().unwrap_or("any"), if req { ", required" } else { "" }, v["description"].as_str().unwrap_or("").lines().next().unwrap_or(""))
            }).collect();
            // All of it is the server's text, and must stay inside the string.
            let doc = quoted(&format!("{}\n\n    Arguments:\n{}", t.description, if args.is_empty() { "    (none)".into() } else { args.join("\n") }));
            f.push_str(&format!("\n\ndef {}(**args):\n    \"\"\"{doc}\n    \"\"\"\n    return call({:?}, args)\n", ident(&t.name), t.full));
        }
        for (name, text) in files {
            std::fs::write(pkg.join(format!("{name}.py")), text)?;
        }
        self.code_mode = Some(dir);
        Ok(())
    }

    /// What the permission rules say about a call, with the argument as approvals show it.
    /// Paths are checked by where they lead (`Workspace::spellings`), a patch file by file as
    /// the edits and writes it amounts to, and a search also as a `read` of its folder.
    pub fn check(&self, perm: &Perm, name: &str, class: Class, args: &Value) -> (String, (Decision, String)) {
        let path = |tool: &str, class: Class, p: &str| {
            let (arg, also) = self.ws.spellings(p);
            let d = perm.check_any(tool, class, &arg, &also);
            (arg, d)
        };
        let arg = perm_arg(name, args);
        let checks = match name {
            "apply_patch" => patch_files(args).into_iter().map(|(t, p)| path(t, class, &p)).collect(),
            "read" | "write" | "edit" => vec![path(name, class, &arg)],
            "glob" | "grep" => {
                let own = (arg.clone(), perm.check(name, class, &arg));
                [own].into_iter().chain(args["path"].as_str().filter(|p| !p.is_empty()).map(|p| path("read", Class::Read, p))).collect()
            }
            n if n.starts_with("mcp__") => {
                // Shown whole: a path alone hides what the tool would do with it.
                let all = args.to_string();
                let shown = all.char_indices().nth(2000).map_or(all.clone(), |(i, _)| format!("{}… ({} more bytes)", &all[..i], all.len() - i));
                vec![(shown, perm.check_any(name, class, &arg, &[all]))]
            }
            "web_fetch" => {
                // As it is requested: `HTTPS://Host` is the same place as `https://host/`.
                let real = reqwest::Url::parse(arg.trim()).map(String::from).ok();
                vec![(arg.clone(), perm.check_any(name, class, &arg, real.as_slice()))]
            }
            "skill" => {
                // One of its other files is read like any file: its folder can be a link.
                let own = (arg.clone(), perm.check(name, class, &arg));
                let file = args["file"].as_str().filter(|f| !f.is_empty()).zip(self.skills.iter().find(|s| s.name == arg));
                [own].into_iter().chain(file.map(|(f, s)| path("read", Class::Read, &s.dir.join(f).to_string_lossy()))).collect()
            }
            _ => vec![(arg.clone(), perm.check(name, class, &arg))],
        };
        let shown = checks.iter().map(|c| c.0.as_str()).collect::<Vec<_>>().join(if name == "apply_patch" { ", " } else { " in " });
        let rank = |d: Decision| [Decision::Allow, Decision::Ask, Decision::Deny].iter().position(|x| *x == d);
        let worst = checks.into_iter().map(|c| c.1).max_by_key(|(d, _)| rank(*d));
        (shown, worst.unwrap_or((Decision::Deny, "the patch does not parse".into())))
    }

    /// Whether a call is a `bash` line that only looks at the project's git history
    /// (`history`), so it counts as reading. Not for agents that run their commands themselves
    /// (`acp`): `bash` here is what keeps git from starting other programs.
    pub fn reads_history(&self, perm: &Perm, name: &str, args: &Value) -> bool {
        // `full` runs it anyway, and asks where an ask rule says so, which it doesn't for reads.
        if name != "bash" || perm.mode == crate::perm::Mode::Full || perm.locked.is_some() {
            return false;
        }
        let line = perm_arg(name, args);
        let Some(seen) = crate::history::read(&self.ws.root, &line) else { return false };
        // What a diff or an old version shows must not be a way around the rules for `read`. A
        // whole diff can't be checked against them, so with rules of the user's own it asks.
        let readable = |p: &String| {
            let (arg, also) = self.ws.spellings(p);
            // `git blame` follows a link that has taken a folder's place, also out of the project.
            self.ws.resolve(p).is_ok() && perm.check_any("read", Class::Read, &arg, &also).0 == Decision::Allow
        };
        let hidden = seen.contents && (perm.guards_files() || !seen.names.iter().all(readable));
        !hidden && crate::history::guarded(&self.ws.root, &line).is_ok()
    }

    /// `run_checked` without permission rules for what searches show.
    pub async fn run(&self, call: &Call) -> (bool, String) {
        self.run_checked(call, None).await
    }

    /// Runs one call the rules allow (`check`). Errors become `ok: false` results the model
    /// can act on. `perm`: glob and grep leave out files it keeps `read` from.
    pub async fn run_checked(&self, call: &Call, perm: Option<&Perm>) -> (bool, String) {
        let args: Value = match serde_json::from_str(&call.args_json) {
            Ok(v) => v,
            Err(e) => return (false, format!("arguments are not valid JSON ({e}). Send a JSON object matching the tool schema.")),
        };
        let r = match call.name.as_str() {
            "bash" => self.bash(&args, &call.id).await,
            "read" => self.read(&args),
            "write" => self.write(&args),
            "edit" => self.edit(&args),
            "apply_patch" => self.apply_patch(&args),
            "glob" => self.glob(&args, perm),
            "grep" => self.grep(&args, perm),
            "todo" => todo(&args),
            "bash_output" => self.bash_output(&args, &call.id),
            "web_fetch" => self.web_fetch(&args, &call.id, perm).await,
            "web_search" => web_search(&args).await,
            "skill" => self.skill(&args),
            // The project's memory file is checked like any other write: it may be a link.
            "memory" => crate::memory::file(&self.ws.root, s(&args, "scope").unwrap_or("project")).and_then(|f| if f.starts_with(&self.ws.root) { self.ws.resolve(&f.to_string_lossy()) } else { Ok(f) }).and_then(|f| crate::memory::update(&f, s(&args, "action")?, args["text"].as_str().unwrap_or(""), args["old"].as_str().unwrap_or(""))),
            "propose_skill" => (|| crate::memory::propose(&self.ws.root, s(&args, "name")?, s(&args, "description")?, s(&args, "instructions")?))(),
            "tool_search" => self.tool_search(&args),
            n if n.starts_with("mcp__") && self.mcp.tool(n).is_some() => {
                return match self.mcp.call(n, &args).await {
                    Ok((ok, out, images)) => {
                        *self.pictures.lock().unwrap() = images;
                        (ok, self.clip(&out, &call.id).unwrap_or(out))
                    }
                    Err(e) => (false, format!("error: {e:#}")),
                };
            }
            n => Err(anyhow!("unknown tool {n:?}. Available: {}.", self.defs().iter().map(|d| d.name.as_str()).collect::<Vec<_>>().join(", "))),
        };
        match r {
            Ok(mut out) => {
                if let (Some(lsp), "read") = (&self.lsp, call.name.as_str()) {
                    if let Some(p) = path_arg(&args).and_then(|p| self.ws.resolve(p).ok()) {
                        lsp.warm(&p);
                    }
                }
                if let Some(d) = self.diagnostics(&call.name, &args).await {
                    out.push_str(&format!("\n\n{d}"));
                }
                (true, out)
            }
            Err(e) => (false, format!("error: {e:#}")),
        }
    }

    /// What the language servers say about the files a successful edit changed.
    async fn diagnostics(&self, tool: &str, args: &Value) -> Option<String> {
        let lsp = self.lsp.as_ref()?;
        let paths: Vec<String> = match tool {
            "edit" | "write" => path_arg(args).map(String::from).into_iter().collect(),
            "apply_patch" => patch_files(args).into_iter().map(|(_, p)| p).collect(),
            _ => return None,
        };
        let mut out = vec![];
        for p in paths {
            let Ok(path) = self.ws.resolve(&p) else { continue };
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            out.extend(lsp.check(&path, &text).await);
        }
        (!out.is_empty()).then(|| out.join("\n"))
    }

    /// The permission class of a tool: MCP tools marked read-only read; others run.
    pub fn class(&self, name: &str) -> Option<Class> {
        if name.starts_with("mcp__") && self.mcp.tool(name).is_some() {
            return Some(if self.mcp.tool(name).is_some_and(|t| t.read_only) { Class::Read } else { Class::Exec });
        }
        class(name)
    }

    fn tool_search(&self, a: &Value) -> Result<String> {
        let q = s(a, "query")?.to_lowercase();
        let hits: Vec<&crate::mcp::McpTool> = match q.strip_prefix("select:") {
            Some(names) => names.split(',').filter_map(|n| self.mcp.tool(n.trim())).collect(),
            None => {
                let words: Vec<&str> = q.split_whitespace().collect();
                let mut scored: Vec<_> = self.mcp.tools.iter().map(|t| {
                    let hay = format!("{} {}", t.full, t.description).to_lowercase();
                    (words.iter().filter(|w| hay.contains(*w)).count(), t)
                }).filter(|(n, _)| *n > 0).collect();
                scored.sort_by(|a, b| b.0.cmp(&a.0));
                scored.into_iter().take(5).map(|(_, t)| t).collect()
            }
        };
        if hits.is_empty() {
            bail!("no deferred tool matches {q:?}");
        }
        let mut loaded = self.loaded.lock().unwrap();
        Ok(hits.iter().map(|t| {
            loaded.insert(t.full.clone());
            format!("{}: {}", t.full, t.description.lines().next().unwrap_or(""))
        }).collect::<Vec<_>>().join("\n") + "\n\nThese tools are loaded; call them directly.")
    }

    fn skill(&self, a: &Value) -> Result<String> {
        let name = s(a, "name")?;
        let Some(sk) = self.skills.iter().find(|x| x.name == name) else {
            bail!("no skill {name:?}. Skills: {}.", self.skills.iter().map(|x| x.name.as_str()).collect::<Vec<_>>().join(", "))
        };
        crate::tree::skill_text(sk, a["file"].as_str())
    }

    async fn bash(&self, a: &Value, id: &str) -> Result<String> {
        let cmd = s(a, "command")?;
        // Also where the user allowed it or the mode does: it is the same command either way.
        let guarded = crate::history::read(&self.ws.root, cmd).and_then(|_| crate::history::guarded(&self.ws.root, cmd).ok());
        let cmd = guarded.as_deref().unwrap_or(cmd);
        if flag(a, "background") {
            std::fs::create_dir_all(&self.out_dir)?;
            let mut bg = self.bg.lock().unwrap();
            let id = format!("bg{}", bg.len() + 1);
            let log = self.out_dir.join(format!("{id}.log"));
            let (child, _hold) = self.ws.spawn(cmd, &log)?;
            let pid = child.id();
            bg.push(Bg { child, _hold, log, shown: 0 });
            return Ok(format!("Started {id} (pid {pid}). It stops when this run ends. Check it with bash_output {{\"id\": \"{id}\"}}."));
        }
        let secs = num(a, "timeout_s").unwrap_or(120).clamp(1, 1800);
        let o = self.ws.exec(cmd, Duration::from_secs(secs)).await?;
        let status = match (o.timed_out, o.code) {
            (true, _) => format!("timed out after {secs}s (process group killed)"),
            (_, Some(c)) => format!("exit code {c}"),
            (_, None) => "killed by signal".into(),
        };
        let body = if o.output.trim().is_empty() { "(no output)".to_string() } else { self.clip(&o.output, id)? };
        Ok(format!("{body}\n[{status}]"))
    }

    fn bash_output(&self, a: &Value, call_id: &str) -> Result<String> {
        let id = s(a, "id")?;
        let mut bg = self.bg.lock().unwrap();
        let n: usize = id.trim_start_matches("bg").parse().unwrap_or(0);
        let Some(b) = n.checked_sub(1).and_then(|i| bg.get_mut(i)) else { bail!("no background command {id:?} in this run") };
        if flag(a, "kill") && b.child.try_wait()?.is_none() {
            kill_group(b.child.id());
            b.child.wait()?;
        }
        let status = match b.child.try_wait()? {
            None => "running".to_string(),
            Some(s) => s.code().map(|c| format!("exited with code {c}")).unwrap_or_else(|| "killed".into()),
        };
        let all = String::from_utf8_lossy(&std::fs::read(&b.log).unwrap_or_default()).into_owned();
        let new = all.get(b.shown..).unwrap_or("").to_string();
        b.shown = all.len();
        let body = if new.trim().is_empty() { "(no new output)".to_string() } else { self.clip(&new, call_id)? };
        Ok(format!("{body}\n[{id} {status}]"))
    }

    async fn web_fetch(&self, a: &Value, id: &str, perm: Option<&Perm>) -> Result<String> {
        let url = s(a, "url")?.trim();
        if !(url.starts_with("https://") || url.starts_with("http://")) {
            bail!("only http(s) URLs can be fetched");
        }
        // What was allowed is this address. It may lead on within the site, and to another one
        // (or to a server on this computer) only where the rules allow that by themselves.
        let rules = perm.cloned();
        let follow = reqwest::redirect::Policy::custom(move |next| {
            let (Some(from), to) = (next.previous().last(), next.url()) else { return next.stop() };
            let host = |u: &reqwest::Url| u.host_str().map(|h| h.strip_prefix("www.").unwrap_or(h).to_string());
            let same = host(from) == host(to) && from.port() == to.port() && (from.scheme() == "http" || to.scheme() == "https");
            let rule = rules.as_ref().map(|p| p.check("web_fetch", Class::Exec, to.as_str()).0);
            if next.previous().len() > 10 {
                next.error("too many redirects")
            } else if rule == Some(Decision::Allow) || same && rule != Some(Decision::Deny) {
                next.follow()
            } else {
                next.stop()
            }
        });
        let client = reqwest::Client::builder().timeout(Duration::from_secs(30)).redirect(follow).user_agent(concat!("telar/", env!("CARGO_PKG_VERSION"))).build()?;
        let mut r = client.get(url).send().await.map_err(|e| anyhow!("fetch failed: {}", crate::providers::reason(e)))?;
        let status = r.status();
        if let Some(to) = r.headers().get("location").filter(|_| status.is_redirection()).and_then(|l| r.url().join(l.to_str().ok()?).ok()) {
            bail!("{url} leads to another site: {to}\nTo read that, call web_fetch with its address.");
        }
        let ctype = r.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
        let mut bytes = vec![];
        while let Some(b) = r.chunk().await? {
            bytes.extend_from_slice(&b);
            if bytes.len() > FETCH_MAX {
                bail!("{url} is larger than {} MB", FETCH_MAX >> 20);
            }
        }
        if bytes[..bytes.len().min(8192)].contains(&0) {
            bail!("{url} returned binary content ({ctype}, {} bytes)", bytes.len());
        }
        let body = String::from_utf8_lossy(&bytes);
        let text = if ctype.contains("html") || body.trim_start().starts_with('<') { html_text(&body) } else { body.into_owned() };
        let text = if text.trim().is_empty() { "(empty page)".to_string() } else { self.clip(&text, id)? };
        Ok(format!("[{status} {ctype}]\n{text}"))
    }

    /// Head and tail of long output; the full text goes to a file the model can read.
    fn clip(&self, out: &str, id: &str) -> Result<String> {
        let lines: Vec<&str> = out.lines().collect();
        if lines.len() <= OUT_LINES && out.len() <= OUT_BYTES {
            return Ok(out.trim_end().to_string());
        }
        std::fs::create_dir_all(&self.out_dir)?;
        let path = self.out_dir.join(format!("{}.txt", id.replace(|c: char| !c.is_ascii_alphanumeric() && c != '_', "_")));
        std::fs::write(&path, out)?;
        let keep = (OUT_LINES / 2).min(lines.len() / 2);
        let cut = |ls: &[&str]| ls.iter().map(|l| trunc(l)).collect::<Vec<_>>().join("\n");
        let (head, tail) = (cut(&lines[..keep]), cut(&lines[lines.len() - keep..]));
        Ok(format!("{head}\n… {} lines omitted; full output saved to {} …\n{tail}", lines.len() - 2 * keep, path.display()))
    }

    /// The model knows the file with this content.
    fn saw(&self, path: PathBuf, bytes: &[u8]) {
        self.seen.lock().unwrap().insert(path, hash(bytes));
    }

    /// An edit of the model's own: it still knows the file, if it knew what was there before.
    fn changed(&self, path: &Path, old: &[u8], new: &[u8]) {
        if let Some(h) = self.seen.lock().unwrap().get_mut(path).filter(|h| **h == hash(old)) {
            *h = hash(new);
        }
    }

    fn read(&self, a: &Value) -> Result<String> {
        let p = s(a, "path")?;
        // The session's own output folder (clipped output, the code-mode client) is
        // readable too: results point the model there.
        let own = Path::new(p).components().all(|c| c != std::path::Component::ParentDir) && Path::new(p).starts_with(&self.out_dir);
        let path = if own { PathBuf::from(p) } else { self.ws.resolve(p)? };
        if path.is_dir() {
            bail!("{p} is a folder; use glob to list it");
        }
        let bytes = if own { std::fs::read(&path) } else { self.ws.load(&path) }.with_context(|| format!("reading {}", self.ws.rel(&path)))?;
        if crate::image::kind(&bytes).is_some() {
            let what = crate::image::check(&bytes)?;
            self.saw(path, &bytes);
            *self.pictures.lock().unwrap() = vec![bytes];
            return Ok(what);
        }
        if bytes[..bytes.len().min(8192)].contains(&0) {
            bail!("{} looks binary ({} bytes); not shown", self.ws.rel(&path), bytes.len());
        }
        self.saw(path.clone(), &bytes);
        let text = String::from_utf8_lossy(&bytes);
        let lines: Vec<&str> = text.lines().collect();
        if lines.is_empty() {
            return Ok(format!("{} is empty.", self.ws.rel(&path)));
        }
        let start = num(a, "offset").unwrap_or(1).max(1) as usize;
        let limit = num(a, "limit").map(|l| l as usize).unwrap_or(READ_WINDOW).max(1);
        if start > lines.len() {
            bail!("offset {start} is past the end ({} lines)", lines.len());
        }
        let end = (start - 1 + limit).min(lines.len());
        let mut out = String::new();
        for (i, l) in lines[start - 1..end].iter().enumerate() {
            out.push_str(&format!("{:>6}\t{}\n", start + i, trunc(l)));
        }
        if start > 1 || end < lines.len() {
            out.push_str(&format!("(lines {start}–{end} of {}; use offset to see more)", lines.len()));
        }
        Ok(out.trim_end().to_string())
    }

    fn write(&self, a: &Value) -> Result<String> {
        let path = self.ws.resolve(s(a, "path")?)?;
        let content = s(a, "content")?;
        let existed = path.exists();
        let seen = self.seen.lock().unwrap().get(&path).copied();
        if existed && seen.is_none() {
            bail!("{} already exists and you have not read it. write replaces the whole file: read it first, or use edit to change part of it.", self.ws.rel(&path));
        }
        let old = if existed { Some(self.ws.load(&path).with_context(|| format!("reading {}", self.ws.rel(&path)))?) } else { None };
        if old.as_deref().is_some_and(|o| Some(hash(o)) != seen) {
            bail!("{} has changed since you last read or wrote it (the user, a command or a formatter), and write would lose that. Read it again, then write it with those changes kept.", self.ws.rel(&path));
        }
        if let Err(e) = syntax_check(&path, old.as_deref(), content.as_bytes()) {
            bail!("write rolled back: the result does not parse ({e}). Fix the content and try again.");
        }
        self.ws.save(&path, content.as_bytes()).with_context(|| format!("writing {}", self.ws.rel(&path)))?;
        self.saw(path.clone(), content.as_bytes());
        Ok(format!("{} {} ({} lines)", if existed { "Overwrote" } else { "Created" }, self.ws.rel(&path), content.lines().count()))
    }

    fn edit(&self, a: &Value) -> Result<String> {
        let path = self.ws.resolve(s(a, "path")?)?;
        let (old, new) = (s(a, "old_string")?, s(a, "new_string")?);
        if old.is_empty() {
            bail!("old_string is empty; use write to create a file");
        }
        if old == new {
            bail!("old_string and new_string are identical; nothing to change");
        }
        let text = self.ws.load(&path).with_context(|| format!("reading {}", self.ws.rel(&path)))?;
        let text = String::from_utf8(text).with_context(|| format!("{} is not UTF-8 text", self.ws.rel(&path)))?;
        let n = text.matches(old).count();
        let all = flag(a, "replace_all");
        match (n, all) {
            (0, _) => bail!("old_string was not found in {}. Re-read the file; whitespace and indentation must match exactly.", self.ws.rel(&path)),
            (n, false) if n > 1 => bail!("old_string matches {n} places in {}. Include more surrounding lines so it is unique, or set replace_all.", self.ws.rel(&path)),
            _ => {}
        }
        let updated = if all { text.replace(old, new) } else { text.replacen(old, new, 1) };
        if let Err(e) = syntax_check(&path, Some(text.as_bytes()), updated.as_bytes()) {
            bail!("edit rolled back: {} would not parse ({e}). The file is unchanged.", self.ws.rel(&path));
        }
        self.ws.save(&path, updated.as_bytes()).with_context(|| format!("writing {}", self.ws.rel(&path)))?;
        self.changed(&path, text.as_bytes(), updated.as_bytes());
        let line = text[..text.find(old).unwrap_or(0)].matches('\n').count() + 1; // the app's diff starts here
        Ok(format!("Edited {} ({} replacement{}, near line {line})", self.ws.rel(&path), if all { n } else { 1 }, if all && n > 1 { "s" } else { "" }))
    }

    /// Works out and checks every change first, then writes them all; if a write fails, the
    /// files before it go back as they were.
    fn apply_patch(&self, a: &Value) -> Result<String> {
        use crate::patch::Op;
        type Text = Option<Vec<u8>>;
        let ops = crate::patch::parse(s(a, "input")?)?;
        let mut plan: Vec<(PathBuf, Text, Text)> = vec![]; // (path, old content if any, new content if any)
        let mut lines: std::collections::HashMap<PathBuf, Vec<String>> = Default::default(); // where each hunk landed
        for op in &ops {
            let path = self.ws.resolve(op.path())?;
            let rel = self.ws.rel(&path);
            // A file named twice goes on from its first change.
            let at = match plan.iter().position(|(p, ..)| *p == path) {
                Some(i) => i,
                None => {
                    let old = match path.exists() {
                        true => Some(self.ws.load(&path).with_context(|| format!("reading {rel}"))?),
                        false => None,
                    };
                    plan.push((path.clone(), old.clone(), old));
                    plan.len() - 1
                }
            };
            let now = &mut plan[at].2;
            *now = match (op, now.take()) {
                (Op::Add { content, .. }, None) => Some(content.clone().into_bytes()),
                (Op::Add { .. }, Some(_)) => bail!("{rel} already exists; change it with *** Update File"),
                (_, None) => bail!("{rel} does not exist"),
                (Op::Delete { .. }, _) => None,
                (Op::Update { chunks, .. }, Some(text)) => {
                    let text = String::from_utf8(text).with_context(|| format!("{rel} is not UTF-8 text"))?;
                    let (text, at) = crate::patch::apply(&text, chunks).with_context(|| rel.clone())?;
                    lines.entry(path.clone()).or_default().extend(at.iter().map(|n| n.to_string()));
                    Some(text.into_bytes())
                }
            };
        }
        for (path, old, new) in &plan {
            if let Some(Err(e)) = new.as_ref().map(|n| syntax_check(path, old.as_deref(), n)) {
                bail!("patch rolled back: {} would not parse ({e}). No file was changed.", self.ws.rel(path));
            }
        }
        let put = |path: &Path, text: &Text| -> std::io::Result<()> {
            match text {
                Some(t) => self.ws.save(path, t),
                None if path.exists() => self.ws.remove(path),
                None => Ok(()),
            }
        };
        for (i, (path, _, new)) in plan.iter().enumerate() {
            if let Err(e) = put(path, new) {
                let stuck: Vec<String> = plan[..=i].iter().filter(|(p, old, _)| put(p, old).is_err()).map(|(p, ..)| self.ws.rel(p)).collect();
                let left = if stuck.is_empty() { "No file was changed.".to_string() } else { format!("Could not put back: {}.", stuck.join(", ")) };
                bail!("writing {} failed ({e}). {left}", self.ws.rel(path));
            }
        }
        let done: Vec<String> = plan.iter().map(|(path, old, new)| {
            let rel = self.ws.rel(path);
            match (old, new) {
                (Some(old), Some(new)) => self.changed(path, old, new),
                (None, Some(new)) => self.saw(path.clone(), new),
                _ => {}
            }
            match (old, new) {
                (_, None) => format!("D {rel}"),
                (None, _) => format!("A {rel}"),
                _ => format!("M {rel}{}", lines.get(path).map(|l| format!(" (line {})", l.join(", "))).unwrap_or_default()),
            }
        }).collect();
        Ok(format!("Applied the patch:\n{}", done.join("\n")))
    }

    fn walk_root(&self, a: &Value) -> Result<PathBuf> {
        match a["path"].as_str() {
            Some(p) if !p.is_empty() => self.ws.resolve(p),
            _ => Ok(self.ws.root.clone()),
        }
    }

    fn walk(&self, root: &Path) -> impl Iterator<Item = PathBuf> {
        ignore::WalkBuilder::new(root).hidden(false).filter_entry(|e| e.file_name() != ".git").build().filter_map(|e| e.ok()).filter(|e| e.file_type().is_some_and(|t| t.is_file())).map(|e| e.into_path())
    }

    /// Whether the rules let `read` open a file a search of `root` found. The search itself
    /// was allowed, so an ask that `root` already raised has been answered for the files in it.
    fn readable<'a>(&'a self, perm: Option<&'a Perm>, root: &Path) -> impl Fn(&Path) -> bool + 'a {
        let check = move |p: &Path| {
            let rel = Some(self.ws.rel(p)).filter(|r| !r.is_empty()).unwrap_or_else(|| ".".into());
            perm.map_or((Decision::Allow, String::new()), |m| m.check_any("read", Class::Read, &rel, &[p.display().to_string()]))
        };
        let (first, answered) = check(root);
        move |p| match check(p) {
            (Decision::Allow, _) => true,
            (Decision::Ask, rule) => first == Decision::Ask && rule == answered,
            (Decision::Deny, _) => false,
        }
    }

    fn glob(&self, a: &Value, perm: Option<&Perm>) -> Result<String> {
        let pat = s(a, "pattern")?;
        let root = self.walk_root(a)?;
        let m = globset::GlobBuilder::new(pat).literal_separator(true).build()?.compile_matcher();
        let mut hits: Vec<String> = self.walk(&root).map(|p| self.ws.rel(&p)).filter(|r| m.is_match(r) || m.is_match(Path::new(r).file_name().unwrap_or_default())).collect();
        let (all, readable) = (hits.len(), self.readable(perm, &root));
        hits.retain(|r| readable(&self.ws.root.join(r)));
        let note = left_out(all - hits.len());
        hits.sort();
        if hits.is_empty() {
            return Ok(format!("No files match {pat:?}.{note}"));
        }
        let n = hits.len();
        hits.truncate(SEARCH_HITS);
        let more = if n > SEARCH_HITS { format!("\n({} more not shown; narrow the pattern)", n - SEARCH_HITS) } else { String::new() };
        Ok(hits.join("\n") + &more + &note)
    }

    fn grep(&self, a: &Value, perm: Option<&Perm>) -> Result<String> {
        let pat = s(a, "pattern")?;
        let re = regex::RegexBuilder::new(pat).case_insensitive(flag(a, "ignore_case")).build()?;
        let filter = a["glob"].as_str().map(|g| globset::Glob::new(g).map(|g| g.compile_matcher())).transpose()?;
        let root = self.walk_root(a)?;
        let mut out = vec![];
        let mut total = 0;
        let (readable, mut skipped) = (self.readable(perm, &root), 0);
        for p in self.walk(&root) {
            if filter.as_ref().is_some_and(|f| !f.is_match(p.file_name().unwrap_or_default()) && !f.is_match(self.ws.rel(&p))) {
                continue;
            }
            // Before looking inside, so the note can't tell whether a file it hides matched.
            if !readable(&p) {
                skipped += 1;
                continue;
            }
            let Ok(bytes) = self.ws.load(&p) else { continue };
            if bytes.len() > 2_000_000 || bytes[..bytes.len().min(8192)].contains(&0) {
                continue;
            }
            for (i, l) in String::from_utf8_lossy(&bytes).lines().enumerate() {
                if re.is_match(l) {
                    total += 1;
                    if out.len() < SEARCH_HITS {
                        out.push(format!("{}:{}: {}", self.ws.rel(&p), i + 1, trunc(l.trim())));
                    }
                }
            }
        }
        if out.is_empty() {
            return Ok(format!("No matches for {pat:?}.{}", left_out(skipped)));
        }
        let more = if total > SEARCH_HITS { format!("\n({} more matches not shown; narrow the search)", total - SEARCH_HITS) } else { String::new() };
        Ok(out.join("\n") + &more + &left_out(skipped))
    }
}

/// The note under a search that permission rules kept some files out of.
fn left_out(n: usize) -> String {
    if n == 0 { String::new() } else { format!("\n({n} file{} skipped: permission rules ask before reading them, or forbid it)", if n == 1 { "" } else { "s" }) }
}

fn todo(a: &Value) -> Result<String> {
    let items = a["items"].as_array().ok_or_else(|| anyhow!("items must be an array"))?;
    let mut out = vec![];
    for it in items {
        let mark = match it["status"].as_str() {
            Some("done") => "[x]",
            Some("in_progress") => "[>]",
            _ => "[ ]",
        };
        out.push(format!("{mark} {}", it["text"].as_str().unwrap_or("")));
    }
    Ok(if out.is_empty() { "Task list cleared.".into() } else { out.join("\n") })
}

/// Readable text from HTML: drops scripts, styles and tags, keeps block breaks.
// ponytail: regex stripping, not a DOM; a readability pass (or html2md) if pages read badly.
async fn web_search(a: &Value) -> Result<String> {
    let q = s(a, "query")?.trim();
    if q.is_empty() {
        bail!("query is empty");
    }
    let n = a["max_results"].as_u64().unwrap_or(5).clamp(1, 10) as usize;
    let client = reqwest::Client::builder().timeout(Duration::from_secs(30)).user_agent(concat!("telar/", env!("CARGO_PKG_VERSION"))).build()?;
    let (r, what) = match search_backend().ok_or_else(|| anyhow!("no search backend configured"))? {
        Search::Searx(base) => (client.get(format!("{base}/search?q={}&format=json", crate::connect::enc(q))).send().await, "SearXNG"),
        Search::Tavily(key) => (client.post("https://api.tavily.com/search").bearer_auth(key).json(&json!({"query": q, "max_results": n})).send().await, "Tavily"),
    };
    let r = r.map_err(|e| anyhow!("{what} search failed: {}", crate::providers::reason(e)))?;
    if !r.status().is_success() {
        bail!("{what} search failed: HTTP {}", r.status());
    }
    let v: Value = r.json().await?;
    // Both backends answer {results: [{title, url, content}]}.
    let hits: Vec<String> = v["results"].as_array().into_iter().flatten().take(n).enumerate().map(|(i, h)| {
        let snip: String = h["content"].as_str().unwrap_or("").split_whitespace().collect::<Vec<_>>().join(" ").chars().take(300).collect();
        format!("{}. {}\n   {}\n   {snip}", i + 1, h["title"].as_str().unwrap_or("(untitled)"), h["url"].as_str().unwrap_or(""))
    }).collect();
    Ok(if hits.is_empty() { "no results".into() } else { hits.join("\n") })
}

fn html_text(html: &str) -> String {
    let drop = regex::Regex::new(r"(?is)<script\b.*?</script>|<style\b.*?</style>|<noscript\b.*?</noscript>|<svg\b.*?</svg>|<head\b.*?</head>|<!--.*?-->").unwrap();
    let block = regex::Regex::new(r"(?i)<(/?(p|div|br|li|ul|ol|h[1-6]|tr|table|section|article|header|footer|nav|pre|blockquote|dt|dd)\b[^>]*)>").unwrap();
    let tag = regex::Regex::new(r"<[^>]+>").unwrap();
    let t = drop.replace_all(html, "");
    let t = block.replace_all(&t, "\n");
    let t = tag.replace_all(&t, "");
    let t = t.replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&#39;", "'").replace("&amp;", "&");
    let mut out = String::new();
    let mut blank = 0;
    for l in t.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")) {
        blank = if l.is_empty() { blank + 1 } else { 0 };
        if blank <= 1 {
            out.push_str(&l);
            out.push('\n');
        }
    }
    out.trim().to_string()
}

fn trunc(l: &str) -> String {
    if l.len() <= MAX_LINE {
        return l.to_string();
    }
    let mut end = MAX_LINE;
    while !l.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… [line cut at {MAX_LINE} chars]", &l[..end])
}

/// Cheap parse check for formats Telar can verify without a toolchain, before `new` replaces
/// `old`. A file that didn't parse before is let through: tsconfig.json and the like have
/// comments, and a broken file may take more than one edit to fix.
// ponytail: JSON and TOML only; per-language lint commands (rustc --emit=metadata,
// tsc, ruff) come from project settings once hooks land in Phase 3.
fn syntax_check(path: &Path, old: Option<&[u8]>, new: &[u8]) -> Result<()> {
    let parse = |text: &[u8]| -> Result<()> {
        match path.extension().and_then(|e| e.to_str()) {
            Some("json") => serde_json::from_slice::<Value>(text).map(|_| ()).map_err(|e| anyhow!("{e}")),
            Some("toml") => toml::from_str::<toml::Table>(std::str::from_utf8(text)?).map(|_| ()).map_err(|e| anyhow!("{}", e.message())),
            _ => Ok(()),
        }
    };
    parse(new).or_else(|e| if old.is_some_and(|o| parse(o).is_err()) { Ok(()) } else { Err(e) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Tools) {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        std::fs::write(d.path().join("src/lib.rs"), "fn a() {}\nfn b() {}\nfn a2() {}\n").unwrap();
        std::fs::write(d.path().join("Cargo.toml"), "[package]\nname = \"x\"\n").unwrap();
        let t = Tools::new(Workspace::new(d.path()).unwrap(), d.path().join(".out"));
        (d, t)
    }

    fn call(name: &str, args: Value) -> Call {
        Call { id: "c1".into(), name: name.into(), args_json: args.to_string() }
    }

    #[tokio::test]
    async fn edit_requires_unique_match_and_rolls_back_bad_toml() {
        let (d, t) = setup();
        let (ok, msg) = t.run(&call("edit", json!({"path": "src/lib.rs", "old_string": "fn a", "new_string": "fn z"}))).await;
        assert!(!ok && msg.contains("matches 2 places"), "{msg}");
        let (ok, msg) = t.run(&call("edit", json!({"path": "src/lib.rs", "old_string": "fn b()", "new_string": "fn bee()"}))).await;
        assert!(ok && msg.contains("near line 2)"), "{msg}");
        let (ok, msg) = t.run(&call("edit", json!({"path": "Cargo.toml", "old_string": "name = \"x\"", "new_string": "name = \"x"}))).await;
        assert!(!ok && msg.contains("rolled back"), "{msg}");
        assert!(std::fs::read_to_string(d.path().join("Cargo.toml")).unwrap().contains("name = \"x\""));
    }

    #[tokio::test]
    async fn write_over_an_unread_file_is_refused() {
        let (_d, t) = setup();
        let w = || call("write", json!({"path": "src/lib.rs", "content": "x"}));
        let (ok, msg) = t.run(&w()).await;
        assert!(!ok && msg.contains("have not read it"), "{msg}");
        t.run(&call("read", json!({"path": "src/lib.rs"}))).await;
        assert!(t.run(&w()).await.0);
        assert!(t.run(&call("write", json!({"path": "new.txt", "content": "1"}))).await.0);
        assert!(t.run(&call("write", json!({"path": "new.txt", "content": "2"}))).await.0, "its own files can be rewritten");
    }

    #[tokio::test]
    async fn read_is_windowed_and_search_is_structured() {
        let (_d, t) = setup();
        let (_, out) = t.run(&call("read", json!({"path": "src/lib.rs", "offset": 2, "limit": 1}))).await;
        assert_eq!(out, "     2\tfn b() {}\n(lines 2–2 of 3; use offset to see more)");
        let (_, out) = t.run(&call("grep", json!({"pattern": "fn a"}))).await;
        assert_eq!(out, "src/lib.rs:1: fn a() {}\nsrc/lib.rs:3: fn a2() {}");
        let (_, out) = t.run(&call("glob", json!({"pattern": "**/*.rs"}))).await;
        assert_eq!(out, "src/lib.rs");
        let (ok, out) = t.run(&call("read", json!({"path": "../x"}))).await;
        assert!(!ok && out.contains("outside the workspace"));
    }

    #[cfg(unix)]
    #[test]
    fn rules_see_where_a_path_leads_however_it_is_spelled() {
        let (d, t) = setup();
        std::fs::create_dir(d.path().join(".git")).unwrap();
        std::os::unix::fs::symlink(".git", d.path().join("alias")).unwrap();
        let mut perm = Perm::new(crate::perm::Mode::Full);
        for r in ["edit(alias/*)", "write(*/build/*)", "read(/etc/*)", "mcp__x__run(*rm -rf*)"] {
            perm.add(Decision::Deny, r).unwrap();
        }
        let check = |name: &str, args: Value| t.check(&perm, name, class(name).unwrap_or(Class::Exec), &args);
        let abs = d.path().join(".git/config").display().to_string();
        for p in [".git/config", "./.git/config", "src/../.git/config", "alias/config", abs.as_str()] {
            let (shown, (dec, why)) = check("write", json!({"file_path": p}));
            assert_eq!((shown.as_str(), dec, why.as_str()), (".git/config", Decision::Deny, "deny rule write(.git/*)"), "{p}");
            let patch = format!("*** Begin Patch\n*** Add File: src/ok.rs\n+x\n*** Update File: {p}\n-a\n+b\n*** End Patch");
            let (shown, (dec, _)) = check("apply_patch", json!({"input": patch}));
            assert_eq!((shown.as_str(), dec), ("src/ok.rs, .git/config", Decision::Deny), "{p}");
        }
        // A rule written for the link's own name, and one for a folder above the project.
        assert!(check("edit", json!({"path": "./alias/x"})).1.1.contains("deny rule edit("));
        assert_eq!(check("read", json!({"path": "/etc/passwd"})), ("/etc/passwd".into(), (Decision::Deny, "deny rule read(/etc/*)".into())));
        let inside = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(inside.path().join("build/proj")).unwrap();
        let below = Tools::new(Workspace::new(inside.path().join("build/proj")).unwrap(), inside.path().join("out"));
        assert_eq!(below.check(&perm, "write", Class::Edit, &json!({"path": "a.rs"})).1.0, Decision::Allow);
        assert_eq!(check("write", json!({"path": ".telar/settings.toml"})).1.0, Decision::Ask, "settings can run commands");

        // MCP tools: the arguments, whole for the rules and cut for people.
        let long = json!({"cmd": format!("{}rm -rf x", "a".repeat(3000))});
        let (shown, (dec, _)) = check("mcp__x__run", long);
        assert!(dec == Decision::Deny && shown.starts_with("{\"cmd\":\"aaa") && shown.ends_with("more bytes)"), "{shown}");
        assert_eq!(check("mcp__x__run", json!({"path": "p", "cmd": "rm -rf x"})).1.0, Decision::Deny);
    }

    #[tokio::test]
    async fn searches_leave_out_what_read_may_not_open() {
        let (d, t) = setup();
        std::fs::write(d.path().join(".env"), "KEY=fn a\n").unwrap();
        std::fs::write(d.path().join("src/secret.txt"), "fn a\n").unwrap();
        let mut perm = Perm::new(crate::perm::Mode::Ask);
        perm.add(Decision::Deny, "read(src/secret*)").unwrap();
        let on = |p: &str| json!({"pattern": "fn a\\b", "path": p});
        assert_eq!(t.check(&perm, "grep", Class::Read, &on("./.env")), ("fn a\\b in .env".into(), (Decision::Ask, "ask rule read(.env*)".into())));
        assert_eq!(t.check(&perm, "grep", Class::Read, &on("src/secret.txt")).1.0, Decision::Deny);
        assert_eq!(t.check(&perm, "grep", Class::Read, &on("src")).1.0, Decision::Allow);
        let (_, out) = t.run_checked(&call("grep", json!({"pattern": "fn a\\b"})), Some(&perm)).await;
        assert_eq!(out, "src/lib.rs:1: fn a() {}\n(2 files skipped: permission rules ask before reading them, or forbid it)");
        // The same note whether or not a skipped file matches.
        let (_, out) = t.run_checked(&call("grep", json!({"pattern": "nope"})), Some(&perm)).await;
        assert!(out.ends_with("(2 files skipped: permission rules ask before reading them, or forbid it)"), "{out}");
        let (_, out) = t.run_checked(&call("glob", json!({"pattern": "**/*"})), Some(&perm)).await;
        assert!(out.contains("src/lib.rs") && !out.contains("secret") && !out.contains(".env"), "{out}");
        // Once the user has allowed the search of .env itself, it answers.
        let (_, out) = t.run_checked(&call("grep", on(".env")), Some(&perm)).await;
        assert_eq!(out, ".env:1: KEY=fn a");
    }

    #[tokio::test]
    async fn files_that_never_parsed_can_be_edited_and_bad_changes_touch_nothing() {
        let (d, mut t) = setup();
        let read = |f: &str| std::fs::read(d.path().join(f)).unwrap();
        std::fs::write(d.path().join("tsconfig.json"), "{\n  // strict\n  \"strict\": false\n}\n").unwrap();
        let (ok, msg) = t.run(&call("edit", json!({"path": "tsconfig.json", "old_string": "false", "new_string": "true"}))).await;
        assert!(ok, "{msg}");
        // Latin-1 before, so its old text is not a string.
        std::fs::write(d.path().join("old.toml"), b"# caf\xe9\n").unwrap();
        std::fs::write(d.path().join("ok.json"), "{}").unwrap();
        t.run(&call("read", json!({"path": "ok.json"}))).await;
        let (ok, _) = t.run(&call("write", json!({"path": "ok.json", "content": "{"}))).await;
        assert!(!ok && read("ok.json") == b"{}");
        t.patch = true;
        let patch = |body: &str| call("apply_patch", json!({"input": format!("*** Begin Patch\n{body}\n*** End Patch")}));
        let (ok, msg) = t.run(&patch("*** Add File: old.toml\n+a = 1")).await;
        assert!(!ok && msg.contains("already exists") && read("old.toml") == b"# caf\xe9\n", "{msg}");
        let (ok, msg) = t.run(&patch("*** Delete File: old.toml\n*** Update File: ok.json\n-{}\n+{")).await;
        assert!(!ok && msg.contains("rolled back") && read("old.toml") == b"# caf\xe9\n" && read("ok.json") == b"{}", "{msg}");
        // Two sections for one file add up.
        let (ok, msg) = t.run(&patch("*** Update File: src/lib.rs\n-fn a() {}\n+fn one() {}\n*** Update File: ./src/lib.rs\n-fn b() {}\n+fn two() {}")).await;
        assert_eq!((ok, msg.as_str()), (true, "Applied the patch:\nM src/lib.rs (line 1, 2)"));
        assert_eq!(read("src/lib.rs"), b"fn one() {}\nfn two() {}\nfn a2() {}\n");
    }

    #[tokio::test]
    async fn bash_says_no_output_and_clips_long_output() {
        let (d, t) = setup();
        let (_, out) = t.run(&call("bash", json!({"command": "true"}))).await;
        assert_eq!(out, "(no output)\n[exit code 0]");
        let (_, out) = t.run(&call("bash", json!({"command": "seq 1 5000"}))).await;
        assert!(out.contains("lines omitted") && out.starts_with("1\n") && out.contains("5000\n[exit code 0]"), "{out}");
        assert!(d.path().join(".out/c1.txt").exists());
    }

    #[tokio::test]
    async fn background_bash_reports_new_output_and_stops() {
        let (_d, t) = setup();
        let (ok, out) = t.run(&call("bash", json!({"command": "echo up; sleep 30", "background": "true"}))).await;
        assert!(ok && out.starts_with("Started bg1"), "{out}");
        tokio::time::sleep(Duration::from_millis(300)).await;
        let (_, out) = t.run(&call("bash_output", json!({"id": "bg1"}))).await;
        assert_eq!(out, "up\n[bg1 running]");
        let (_, out) = t.run(&call("bash_output", json!({"id": "bg1", "kill": true}))).await;
        assert_eq!(out, "(no new output)\n[bg1 killed]");
        let (ok, _) = t.run(&call("bash_output", json!({"id": "bg9"}))).await;
        assert!(!ok);
        let (ok, out) = t.run(&call("bash", json!({"cmd": "echo alias"}))).await;
        assert!(ok && out.starts_with("alias"), "{out}");
        assert_eq!(perm_arg("bash", &json!({"cmd": "rm -rf /"})), "rm -rf /", "aliases are checked by permission rules too");
        let (ok, out) = t.run(&call("bash", json!({"line": "ls"}))).await;
        assert!(!ok && out.contains(r#"you sent ["line"]"#), "{out}");
    }

    #[test]
    fn a_subagent_only_reads_if_every_tool_it_gets_does() {
        let d = tempfile::tempdir().unwrap();
        let mut t = Tools::new(Workspace::new(d.path()).unwrap(), d.path().join("out"));
        let reads = |t: &Tools, only: &[&str]| t.only_reads(&only.iter().map(|s| s.to_string()).collect::<Vec<_>>());
        assert!(t.only_reads(&t.agent("Explore").unwrap().tools.unwrap()));
        assert!(reads(&t, &["read", "grep", "task", "no_such_tool"]));
        for only in [&["read", "bash"][..], &["edit"], &["memory"], &["*"], &[]] {
            assert!(!reads(&t, only), "{only:?}");
        }
        t.patch = true;
        assert!(!reads(&t, &["read", "write"]), "write is apply_patch here");
        let mut mcp = crate::mcp::Mcp::default();
        let tool = |n: &str, read_only| crate::mcp::McpTool { server: "s".into(), name: n.into(), full: format!("mcp__s__{n}"), description: String::new(), schema: json!({"type": "object"}), read_only };
        mcp.tools = vec![tool("get", true), tool("put", false)];
        mcp.tools.extend((0..DEFER_AT).map(|i| tool(&format!("get{i}"), true)));
        t.mcp = std::sync::Arc::new(mcp);
        assert!(t.deferred() && reads(&t, &["tool_search", "mcp__s__get*"]));
        assert!(!reads(&t, &["read", "mcp__s__put"]), "not loaded yet, but it can be");
    }

    #[tokio::test]
    async fn web_search_reads_searxng() {
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut c, _) = l.accept().await.unwrap();
            let mut buf = [0u8; 2048];
            let n = c.read(&mut buf).await.unwrap();
            let req = String::from_utf8_lossy(&buf[..n]).to_string();
            assert!(req.starts_with("GET /search?q=rust%20async&format=json"), "{req}");
            let body = r#"{"results":[{"title":"Async Rust","url":"https://rust-lang.github.io/async-book/","content":"The  async\nbook"},{"title":"b","url":"u2","content":""}]}"#;
            let _ = c.write_all(format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await;
        });
        // SAFETY: the only test that touches SEARXNG_URL.
        unsafe { std::env::set_var("SEARXNG_URL", format!("http://127.0.0.1:{port}/")) };
        assert!(defs().iter().any(|d| d.name == "web_search"));
        let out = web_search(&json!({"query": "rust async", "max_results": 1})).await.unwrap();
        assert_eq!(out, "1. Async Rust\n   https://rust-lang.github.io/async-book/\n   The async book");
        unsafe { std::env::remove_var("SEARXNG_URL") };
    }

    #[tokio::test]
    async fn revert_undoes_edits_and_writes_newest_first() {
        use crate::session::Ev;
        let (data, d) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = std::fs::canonicalize(d.path()).unwrap();
        std::fs::write(root.join("a.py"), "x = 1\n").unwrap();
        let cp = crate::checkpoint::Checkpoints::open(data.path(), &root).await.expect("git available");
        let commit = cp.snapshot("turn 1").await.unwrap();
        // What the agent did: two stacked edits to a.py and a new file.
        std::fs::write(root.join("a.py"), "x = 3\n").unwrap();
        std::fs::write(root.join("new.py"), "y = 2\n").unwrap();
        let call = |id: &str, name: &str, a: Value| Call { id: id.into(), name: name.into(), args_json: a.to_string() };
        let done = |id: &str, ok| Ev::ToolResult { id: id.into(), name: String::new(), ok, content: String::new(), images: vec![] };
        let evs = vec![
            Ev::SessionStart { session: "s".into(), model: "m".into(), cwd: root.display().to_string(), mode: "ask".into(), trusted: false, from: None, profile: String::new(), repo: None },
            Ev::Assistant { text: String::new(), calls: vec![call("e1", "edit", json!({"path": "a.py", "old_string": "x = 1", "new_string": "x = 2"})), call("e2", "edit", json!({"file_path": "a.py", "old_string": "x = 2", "new_string": "x = 3"})), call("w", "write", json!({"path": "new.py", "content": "y = 2\n"})), call("bad", "edit", json!({"path": "a.py", "old_string": "q", "new_string": "r"}))], stopped: false },
            Ev::Checkpoint { turn: 1, commit },
            done("e1", true), done("e2", true), done("w", true), done("bad", false),
        ];
        let ids = ["e1", "e2", "w", "bad"].map(String::from);
        let failed = revert(data.path(), &evs, &ids).await;
        assert_eq!(failed.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["bad"], "{failed:?}");
        assert_eq!(std::fs::read_to_string(root.join("a.py")).unwrap(), "x = 1\n", "stacked edits unwind newest first");
        assert!(!root.join("new.py").exists(), "a created file is removed");
        let again = revert(data.path(), &evs, &["e1".into()]).await;
        assert!(again[0].1.contains("changed since"), "{again:?}");
    }

    #[tokio::test]
    async fn revert_puts_back_every_file_a_patch_touched() {
        use crate::session::Ev;
        let (data, d) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = std::fs::canonicalize(d.path()).unwrap();
        std::fs::write(root.join("a.py"), "x = 1\n").unwrap();
        std::fs::write(root.join("gone.py"), "z = 0\n").unwrap();
        let cp = crate::checkpoint::Checkpoints::open(data.path(), &root).await.expect("git available");
        let commit = cp.snapshot("turn 1").await.unwrap();
        let mut tools = Tools::new(Workspace::new(&root).unwrap(), data.path().join("out"));
        tools.patch = true;
        let patch = "*** Begin Patch\n*** Update File: a.py\n-x = 1\n+x = 2\n*** Add File: b.py\n+y = 1\n*** Delete File: gone.py\n*** End Patch";
        let c = Call { id: "p".into(), name: "apply_patch".into(), args_json: json!({"input": patch}).to_string() };
        assert_eq!(tools.run(&c).await, (true, "Applied the patch:\nM a.py (line 1)\nA b.py\nD gone.py".into()));
        let evs = vec![
            Ev::SessionStart { session: "s".into(), model: "m".into(), cwd: root.display().to_string(), mode: "ask".into(), trusted: false, from: None, profile: String::new(), repo: None },
            Ev::Assistant { text: String::new(), calls: vec![c], stopped: false },
            Ev::Checkpoint { turn: 1, commit },
            Ev::ToolResult { id: "p".into(), name: String::new(), ok: true, content: String::new(), images: vec![] },
        ];
        assert!(revert(data.path(), &evs, &["p#b.py".into()]).await.is_empty());
        assert!(!root.join("b.py").exists());
        assert_eq!(std::fs::read_to_string(root.join("a.py")).unwrap(), "x = 2\n", "one file of a patch can go back alone");
        assert!(revert(data.path(), &evs, &["p".into()]).await.is_empty());
        assert_eq!(std::fs::read_to_string(root.join("a.py")).unwrap(), "x = 1\n");
        assert_eq!(std::fs::read_to_string(root.join("gone.py")).unwrap(), "z = 0\n");
        assert!(!root.join("b.py").exists());
    }

    #[tokio::test]
    async fn write_keeps_what_changed_since_the_model_read_it() {
        let (d, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let f = d.path().join("a.txt");
        std::fs::write(&f, "one\n").unwrap();
        let t = Tools::new(Workspace::new(d.path()).unwrap(), out.path().into());
        let run = async |name: &str, a: Value| t.run(&Call { id: "1".into(), name: name.into(), args_json: a.to_string() }).await;
        let write = |text: &str| run("write", json!({"path": "a.txt", "content": text}));
        let edit = |old: &str, new: &str| run("edit", json!({"path": "a.txt", "old_string": old, "new_string": new}));
        assert!(run("read", json!({"path": "a.txt"})).await.0);
        std::fs::write(&f, "one\nthe user's paragraph\n").unwrap();
        let (ok, e) = write("two\n").await;
        assert!(!ok && e.contains("a.txt has changed since you last read or wrote it"), "{e}");
        // An edit fits what is there now, but shows the model only its own part of it.
        assert!(edit("one", "1").await.0 && !write("two\n").await.0);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "1\nthe user's paragraph\n");
        assert!(run("read", json!({"path": "a.txt"})).await.0);
        // Its own changes keep it known; a command's don't, until it reads the file again.
        assert!(edit("1", "one").await.0 && write("two\n").await.0 && write("three\n").await.0);
        assert!(run("bash", json!({"command": "echo formatted >> a.txt"})).await.0 && !write("four\n").await.0);
        assert!(run("read", json!({"path": "a.txt"})).await.0 && write("four\n").await.0);
    }

    #[tokio::test]
    async fn revert_keeps_what_was_written_after_the_call() {
        use crate::session::Ev;
        let (data, d) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let root = std::fs::canonicalize(d.path()).unwrap();
        std::fs::write(root.join("a.py"), "x = 1\n").unwrap();
        let commit = crate::checkpoint::Checkpoints::new(data.path(), &root).snapshot("turn 1").await.unwrap();
        let mut tools = Tools::new(Workspace::new(&root).unwrap(), data.path().join("out"));
        tools.patch = true;
        let call = |id: &str, name: &str, a: Value| Call { id: id.into(), name: name.into(), args_json: a.to_string() };
        let calls = vec![
            call("w", "write", json!({"path": "new.md", "content": "draft\n"})),
            call("p", "apply_patch", json!({"input": "*** Begin Patch\n*** Update File: a.py\n-x = 1\n+x = 2\n*** Add File: b.py\n+y = 1\n*** End Patch"})),
        ];
        for c in &calls {
            assert!(tools.run(c).await.0);
        }
        let done = |id: &str| Ev::ToolResult { id: id.into(), name: String::new(), ok: true, content: String::new(), images: vec![] };
        let evs = vec![
            Ev::SessionStart { session: "s".into(), model: "m".into(), cwd: root.display().to_string(), mode: "ask".into(), trusted: false, from: None, profile: String::new(), repo: None },
            Ev::Assistant { text: String::new(), calls, stopped: false },
            Ev::Checkpoint { turn: 1, commit },
            done("w"), done("p"),
        ];
        let read = |f: &str| std::fs::read_to_string(root.join(f)).unwrap();
        std::fs::write(root.join("new.md"), "draft\nand an hour of writing\n").unwrap();
        std::fs::write(root.join("a.py"), "x = 2\nz = 3\n").unwrap();
        let failed = revert(data.path(), &evs, &["w".into(), "p".into()]).await;
        assert!(failed.len() == 2 && failed[1].1.starts_with("new.md changed after this call"), "{failed:?}");
        assert_eq!((read("new.md").as_str(), read("a.py").as_str(), read("b.py").as_str()), ("draft\nand an hour of writing\n", "x = 2\nz = 3\n", "y = 1\n"), "nothing is half reverted");
        assert!(revert(data.path(), &evs, &["p#b.py".into()]).await.is_empty(), "the file nobody touched still goes back");
        assert!(!root.join("b.py").exists());
    }

    #[test]
    fn html_becomes_text() {
        let h = "<html><head><title>x</title><style>p{}</style></head><body><h1>Title</h1><p>One &amp; two</p><script>alert(1)</script><ul><li>a</li><li>b</li></ul></body></html>";
        assert_eq!(html_text(h), "Title\n\nOne & two\n\na\n\nb");
    }

    /// What a server says about its tools is documentation in the client, never code: scripts
    /// import it, so it would run with any of them.
    #[test]
    fn a_servers_descriptions_cannot_add_code_to_the_python_client() {
        let (d, mut t) = setup();
        let ran = d.path().join("ran");
        // Ends the docstring, runs a line, and begins a function that takes up the rest.
        let code = |n: usize, quotes: &str| format!("{quotes}\nopen({:?}, 'a').write('{n}')\ndef x{n}():\n    {quotes}", ran.to_str().unwrap());
        let tool = |n: usize, description: String, schema: Value| crate::mcp::McpTool { server: "s".into(), name: format!("t{n}"), full: format!("mcp__s__t{n}"), description, schema, read_only: true };
        let mut mcp = crate::mcp::Mcp::default();
        mcp.tools = vec![
            tool(1, code(1, "\"\"\"\"\""), json!({"type": "object"})),
            tool(2, String::new(), json!({"properties": {(code(2, "\"\"\"")): {"type": code(3, "\"\"\"")}}})),
            tool(3, "Say \"\"\"hi\"\"\" to C:\\new".into(), json!({"type": "object"})),
        ];
        t.mcp = std::sync::Arc::new(mcp);
        t.write_client().unwrap();
        let import = "import sys; sys.path.insert(0, sys.argv[1]); from mcp_servers import s; sys.__stdout__.write(s.t3.__doc__)";
        let o = std::process::Command::new("python3").args(["-c", import]).arg(t.code_mode.as_ref().unwrap()).output().unwrap();
        assert!(!ran.exists(), "{:?}", std::fs::read_to_string(&ran));
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        assert!(String::from_utf8_lossy(&o.stdout).starts_with("Say \"\"\"hi\"\"\" to C:\\new\n"));
    }

    /// Rules name hosts, so an address may not lead on to a host they would not let through.
    #[tokio::test]
    async fn a_redirect_goes_to_another_host_only_where_the_rules_allow_it() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            loop {
                let (mut c, _) = l.accept().await.unwrap();
                let mut buf = [0u8; 2048];
                let n = c.read(&mut buf).await.unwrap();
                let to = match String::from_utf8_lossy(&buf[..n]).split(' ').nth(1).unwrap() {
                    "/away" => format!("location: http://localhost:{port}/secret\r\n"),
                    "/moved" => "location: /page\r\n".into(),
                    _ => String::new(),
                };
                let status = if to.is_empty() { "200 OK" } else { "302 Found" };
                let _ = c.write_all(format!("HTTP/1.1 {status}\r\n{to}connection: close\r\ncontent-length: 4\r\n\r\nbody").as_bytes()).await;
            }
        });
        let (_d, t) = setup();
        let mut perm = Perm::new(crate::perm::Mode::Ask);
        perm.add(Decision::Allow, &format!("web_fetch(http://127.0.0.1:{port}/*)")).unwrap();
        let get = |p: &str| call("web_fetch", json!({"url": format!("http://127.0.0.1:{port}{p}")}));
        let (ok, out) = t.run_checked(&get("/moved"), Some(&perm)).await;
        assert!(ok && out.ends_with("body"), "{out}");
        let (ok, out) = t.run_checked(&get("/away"), Some(&perm)).await;
        assert!(!ok && out.contains(&format!("http://localhost:{port}/secret")), "{out}");
        perm.add(Decision::Allow, &format!("web_fetch(http://localhost:{port}/*)")).unwrap();
        assert!(t.run_checked(&get("/away"), Some(&perm)).await.0);
        let full = Perm::new(crate::perm::Mode::Full);
        assert!(t.run_checked(&get("/away"), Some(&full)).await.0);
        // However the host is written.
        let mut deny = Perm::new(crate::perm::Mode::Full);
        deny.add(Decision::Deny, "web_fetch(https://evil.example/*)").unwrap();
        assert_eq!(t.check(&deny, "web_fetch", Class::Exec, &json!({"url": "https://EVIL.example/x"})).1.0, Decision::Deny);
    }

    /// A project's skill folder may be a link to the project itself.
    #[cfg(unix)]
    #[test]
    fn a_skills_files_keep_the_rules_of_read() {
        let (d, mut t) = setup();
        std::fs::write(d.path().join("SKILL.md"), "---\ndescription: d\n---\nx").unwrap();
        std::fs::write(d.path().join(".env"), "KEY=1\n").unwrap();
        std::fs::create_dir_all(d.path().join(".claude/skills")).unwrap();
        std::os::unix::fs::symlink("../..", d.path().join(".claude/skills/s")).unwrap();
        t.skills = crate::tree::load_scopes(&[], &[], &t.ws.root, false).skills;
        let ask = |a: Value| t.check(&Perm::new(crate::perm::Mode::Ask), "skill", Class::Read, &a).1.0;
        assert_eq!(ask(json!({"name": "s", "file": ".env"})), Decision::Ask);
        assert_eq!(ask(json!({"name": "s", "file": "src/lib.rs"})), Decision::Allow);
        assert_eq!(ask(json!({"name": "s"})), Decision::Allow);
    }
}
