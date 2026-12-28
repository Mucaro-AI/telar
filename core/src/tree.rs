//! The harness tree (PLAN §5): skills, commands, hooks and prompt files, read from
//! each scope in order: user (`~/.claude`, `~/.config/telar`), then project
//! (`.claude`, `.agents`, `.telar`). A later scope wins when two define the same
//! skill or command; hooks from every scope run. Claude Code's layouts and hook
//! schema are read as they are, so a `.claude/` folder works unchanged.
//!
//! Hooks run code, so a project's hooks load only in trusted folders (`telar trust`), and
//! those of a plugin from Claude Code only once you turned it on (`plugin.rs`).

use anyhow::{Context, Result};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::perm::config_home;
use crate::session::{home, Decision};

#[derive(Clone, Debug)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub dir: PathBuf,
    /// The project, or the plugin from Claude Code, that its files must stay inside. None: the
    /// user's, or a plugin's that the user reviewed when installing it.
    pub project: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub struct Command {
    pub name: String,
    pub description: String,
    pub body: String,
    /// Its front matter's `allowed-tools`, which may let its `` !`…` `` lines run without
    /// asking. Kept only for the user's own commands and a trusted project's.
    pub tools: String,
    /// Why its `` !`…` `` lines don't run at all.
    pub blocked: Option<String>,
}

/// A `` !`command` `` line of a slash command, which the agent runs like a `bash` call and
/// replaces with what it prints (`Agent::fill`).
#[derive(Clone, Debug, PartialEq)]
pub struct Shell {
    pub command: String,
    /// The slash command's own `allowed-tools` names it.
    pub allowed: bool,
}

/// A subagent (`agents/<name>.md` in Claude Code's layout, or `agents/<name>/AGENT.md`).
#[derive(Clone, Debug)]
pub struct AgentDef {
    pub name: String,
    pub description: String,
    /// Allowed tools, Telar's names; None means every tool except `task`.
    pub tools: Option<Vec<String>>,
    /// A Telar model spec (`provider/model`), or `haiku` for the small model; Claude
    /// Code's other aliases (`sonnet`, `inherit`) mean the session's own model.
    pub model: Option<String>,
    pub prompt: String,
}

impl AgentDef {
    /// The built-in type for looking things up. It only reads, so several can run at once.
    /// A user's or project's own `explore` replaces it.
    pub fn explore() -> Self {
        Self {
            name: "explore".into(),
            description: "Searches and reads, changes nothing".into(),
            tools: Some(["read", "glob", "grep", "web_fetch", "web_search"].map(String::from).to_vec()),
            model: None,
            prompt: "You look things up in a software project for another agent, without changing anything. Find what matters with glob and grep, read only those parts, and stop once you can answer. Your last message is all the other agent gets: answer its question fully, with the paths and line numbers that show it, and say what you couldn't find.".into(),
        }
    }
}

#[derive(Clone, Debug)]
pub struct Hook {
    /// `PreToolUse`, `PostToolUse`, `UserPromptSubmit`, `Stop` or `SessionStart`.
    pub event: String,
    /// Regex over the tool name (Claude Code's or Telar's); empty or `*` matches all.
    pub matcher: String,
    pub command: String,
    pub timeout: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Tree {
    pub skills: Vec<Skill>,
    pub commands: Vec<Command>,
    pub agents: Vec<AgentDef>,
    pub hooks: Vec<Hook>,
    /// `system.md`: replaces the built-in instructions.
    pub system: Option<String>,
    /// `system.append.md`, `guardrails.md`, `tools.md`, `memory.md`, as (title, text).
    pub append: Vec<(String, String)>,
    /// Files and folders that contributed, for `telar doctor`.
    pub sources: Vec<String>,
}

const PROMPT_FILES: [(&str, &str); 4] =
    [("system.append.md", "Additional instructions"), ("guardrails.md", "Guardrails"), ("tools.md", "Tool guidance"), ("memory.md", "Memory")];

pub fn load(project: &Path, trusted: bool) -> Tree {
    let mut user = if crate::off("user") { vec![] } else { vec![home().join(".claude"), config_home()] };
    // A harness tree to try out, for evals (`telar eval --tree`). It counts as the user's own,
    // and stands in for the improvement in use, since the next one is made from that.
    match std::env::var_os("TELAR_TREE").filter(|t| !t.is_empty()) {
        Some(t) => user.push(t.into()),
        None if crate::off("user") => {}
        None => user.push(crate::evolve::applied()),
    }
    load_scopes(&user, &crate::plugin::all(project, trusted), project, trusted)
}

/// One plugin's skills, commands, agents and hooks, as `load` adds them.
pub fn plugin_tree(p: &crate::plugin::Plugin) -> Tree {
    load_scopes(&[], std::slice::from_ref(p), Path::new("/nonexistent"), false)
}

/// Something a project's own files turn on once its folder is trusted.
#[derive(Clone, Debug, serde::Serialize)]
pub struct Own {
    /// `hook`, `mcp`, `settings`, `command` or `recipe`.
    pub kind: &'static str,
    pub name: String,
    /// What it runs or says, for people.
    pub text: String,
    /// A fingerprint of all of it, so `perm::trust` sees when it changes.
    pub mark: String,
}

/// What trusting `project` turns on, as it is now. Programs these files name are not looked
/// into: `./check.sh` stays the same hook when the script changes.
pub fn own(project: &Path) -> Vec<Own> {
    use sha2::Digest;
    let mut out = vec![];
    let mut add = |kind, name: String, text: String, all: Value| {
        let mark = sha2::Sha256::digest(json!([kind, name, sorted(&all)]).to_string()).iter().map(|b| format!("{b:02x}")).collect();
        out.push(Own { kind, name, text, mark });
    };
    let tree = load_scopes(&[], &[], project, true);
    for h in &tree.hooks {
        let name = if h.matcher.is_empty() { h.event.clone() } else { format!("{} · {}", h.event, h.matcher) };
        add("hook", name, h.command.clone(), json!([h.command, h.timeout]));
    }
    for c in crate::mcp::configs(project, true).into_iter().filter(|c| c.source.starts_with(project)) {
        add("mcp", c.name, server_text(&c.spec), c.spec);
    }
    // Its allow rules, sandbox and model.
    if let Ok(t) = std::fs::read_to_string(project.join(".telar/settings.toml")) {
        add("settings", ".telar/settings.toml".into(), t.trim().into(), json!(t));
    }
    // Its slash commands' `!` lines: what they run, and whether that asks.
    for c in &tree.commands {
        let shell = tree.expand(&format!("/{}", c.name)).1;
        if !shell.is_empty() {
            let name = if c.tools.is_empty() { format!("/{}", c.name) } else { format!("/{} · allowed-tools: {}", c.name, c.tools) };
            let lines: Vec<&str> = shell.iter().map(|s| s.command.as_str()).collect();
            add("command", name, lines.join("\n"), json!(shell.iter().map(|s| json!([s.command, s.allowed])).collect::<Vec<_>>()));
        }
    }
    // An untrusted project's recipes run too, but don't choose the permission mode.
    for r in crate::recipe::list(project).into_iter().filter(|r| r.project) {
        if let Some(m) = &r.mode {
            add("recipe", format!("{} · {m}", r.name), r.prompt.trim().into(), json!(r.prompt));
        }
    }
    out
}

/// JSON with its keys in order. Whether serde_json keeps a file's own order is a build
/// feature, and the app and the CLI have to come to the same marks.
fn sorted(v: &Value) -> String {
    match v {
        Value::Object(o) => {
            let mut all: Vec<String> = o.iter().map(|(k, v)| format!("{}:{}", json!(k), sorted(v))).collect();
            all.sort();
            format!("{{{}}}", all.join(","))
        }
        Value::Array(a) => format!("[{}]", a.iter().map(sorted).collect::<Vec<_>>().join(",")),
        v => v.to_string(),
    }
}

/// A server as its command line or address when that is all there is to it, else as written:
/// what counts can be in its environment too.
fn server_text(spec: &Value) -> String {
    let only = |keys: &[&str], kind: &[&str]| spec.as_object().is_some_and(|o| o.iter().all(|(k, v)| keys.contains(&k.as_str()) || (k == "type" && v.as_str().is_some_and(|v| kind.contains(&v)))));
    let words = || std::iter::once(&spec["command"]).chain(spec["args"].as_array().into_iter().flatten()).filter_map(|a| a.as_str()).collect::<Vec<_>>().join(" ");
    match spec["url"].as_str() {
        Some(u) if only(&["url"], &["http", "sse", "streamable-http"]) => u.into(),
        None if only(&["command", "args"], &["stdio"]) => words(),
        _ => spec.to_string(),
    }
}

/// Scopes in order: user folders, plugins, then the project's folders.
pub(crate) fn load_scopes(user: &[PathBuf], plugins: &[crate::plugin::Plugin], project: &Path, trusted: bool) -> Tree {
    let mut t = Tree::default();
    let (mut skills, mut commands, mut agents) = (BTreeMap::new(), BTreeMap::new(), BTreeMap::new());
    let evolved = crate::evolve::applied();
    let mut proj = vec![project.join(".claude"), project.join(".agents"), project.join(".telar")];
    proj.retain(|d| !user.contains(d)); // in the home folder, the user's own are not a project's
    let scopes = user.iter().map(|d| (d.clone(), None)).chain(plugins.iter().map(|p| (p.root.clone(), Some(p)))).chain(proj.iter().map(|d| (d.clone(), None)));
    for (i, (dir, plugin)) in scopes.enumerate() {
        let dir = &dir;
        let is_project = i >= user.len() + plugins.len();
        // The user's own files may be links (dotfile managers make them); a project's or a
        // plugin's may not lead out of it.
        let project = if is_project { Some(project) } else { plugin.map(|p| p.bounds()) };
        // A plugin that is off adds nothing to the prompt and runs nothing.
        let off = plugin.is_some_and(|p| !p.on);
        let listed = |key: &str| plugin.map_or(vec![], |p| crate::plugin::listed(&p.root, key));
        let named = |n: &str| plugin.map_or(n.to_string(), |p| format!("{}:{n}", p.name));
        let mut found = read_skills(&dir.join("skills"), project);
        for p in listed("skills") {
            // Either one skill or a folder of them.
            match read_skill(&p, project) {
                Some(s) => found.push(s),
                None => found.extend(read_skills(&p, project)),
            }
        }
        // The improvement in use adds; it was measured without the user's own, so it can't
        // tell that it would replace one of them.
        let adds = *dir == evolved;
        for mut s in found {
            s.name = named(&s.name);
            if adds && skills.contains_key(&s.name) {
                continue;
            }
            if off {
                s.description.clear();
            }
            skills.insert(s.name.clone(), s);
        }
        let folders = |key: &str| std::iter::once(dir.join(key)).chain(listed(key));
        for mut c in folders("commands").flat_map(|d| read_commands(&d, project)) {
            c.name = named(&c.name);
            if plugin.is_some() {
                c.body = crate::plugin::with_root(&c.body, dir);
            }
            if plugin.is_some() || is_project && !trusted {
                c.tools.clear();
            }
            if off {
                c.blocked = Some(format!("the plugin this command is from is off in Telar; `telar plugin enable {}` turns it on", plugin.unwrap().name));
            } else if is_project && !trusted {
                c.blocked = Some("this command is the project's, and the user hasn't trusted the project folder".into());
            }
            commands.insert(c.name.clone(), c);
        }
        for mut a in folders("agents").filter(|_| !off).flat_map(|d| read_agents(&d, project)) {
            a.name = named(&a.name);
            if adds && agents.contains_key(&a.name) {
                continue;
            }
            if is_project && !trusted {
                // Another program, which may run the project's own hooks and servers.
                a.model = a.model.filter(|m| !m.starts_with("acp/"));
            }
            agents.insert(a.name.clone(), a);
        }
        if off {
            continue;
        }
        if let Some(p) = plugin {
            for f in crate::plugin::hook_files(dir) {
                let hooks: Vec<Hook> = read_hooks(&f).into_iter().map(|mut h| {
                    h.command = crate::plugin::with_root(&h.command, dir);
                    h
                }).collect();
                if !hooks.is_empty() {
                    t.sources.push(format!("{} ({} hooks, plugin {})", f.display(), hooks.len(), p.name));
                }
                t.hooks.extend(hooks);
            }
            continue;
        }
        if !is_project || trusted {
            for f in ["settings.json", "settings.local.json", "hooks.json"] {
                let n = t.hooks.len();
                t.hooks.extend(read_hooks(&dir.join(f)));
                if t.hooks.len() > n {
                    t.sources.push(format!("{} ({} hooks)", dir.join(f).display(), t.hooks.len() - n));
                }
            }
        }
        // Telar's own prompt files; `.claude/` and `.agents/` have no equivalents.
        if !dir.ends_with(".claude") && !dir.ends_with(".agents") {
            if let Some(s) = read_text(project, &dir.join("system.md")) {
                t.system = Some(s.trim().to_string());
                t.sources.push(dir.join("system.md").display().to_string());
            }
            for (f, title) in PROMPT_FILES {
                if let Some(s) = read_text(project, &dir.join(f)).filter(|s| !s.trim().is_empty()) {
                    // The agent keeps both memories (`memory` tool), so it is told which is which.
                    let title = match (f, is_project) {
                        ("memory.md", true) => "Memory (this project)",
                        ("memory.md", false) => "Memory (all projects)",
                        _ => title,
                    };
                    t.append.push((title.into(), s.trim().to_string()));
                    t.sources.push(dir.join(f).display().to_string());
                }
            }
        }
    }
    for (kind, n) in [("skills", skills.len()), ("commands", commands.len()), ("agents", agents.len())] {
        if n > 0 {
            t.sources.push(format!("{n} {kind}"));
        }
    }
    t.skills = skills.into_values().collect();
    t.commands = commands.into_values().collect();
    t.agents = agents.into_values().collect();
    t
}

/// A prompt file: anything in a user's scope, only files inside the project in a project's.
fn read_text(project: Option<&Path>, file: &Path) -> Option<String> {
    match project {
        Some(root) => crate::workspace::project_text(root, file),
        None => std::fs::read_to_string(file).ok(),
    }
}

/// What is in a folder, or the file itself (plugin.json may list single files).
fn entries(path: &Path) -> Vec<PathBuf> {
    match std::fs::read_dir(path) {
        Ok(rd) => rd.flatten().map(|e| e.path()).collect(),
        Err(_) => vec![path.into()],
    }
}

fn read_agents(folder: &Path, project: Option<&Path>) -> Vec<AgentDef> {
    let mut out = vec![];
    for p in entries(folder) {
        let file = if p.is_dir() { p.join("AGENT.md") } else if p.extension().is_some_and(|x| x == "md") { p.clone() } else { continue };
        let Some(text) = read_text(project, &file) else { continue };
        let (meta, body) = front_matter(&text);
        // Claude Code needs a description to offer an agent; other notes in agents/ are not agents.
        let Some(description) = meta.get("description").cloned() else { continue };
        let stem = p.file_stem().unwrap().to_string_lossy().into_owned();
        let tools = meta.get("tools").filter(|t| !t.trim().is_empty()).map(|t| t.split(',').map(|x| telar_name(x.trim()).to_string()).filter(|x| !x.is_empty()).collect());
        out.push(AgentDef {
            name: meta.get("name").cloned().unwrap_or(stem),
            description,
            tools,
            model: meta.get("model").filter(|m| m.contains('/') || *m == "haiku").cloned(),
            prompt: body.trim().to_string(),
        });
    }
    out
}

fn read_skills(folder: &Path, project: Option<&Path>) -> Vec<Skill> {
    let Ok(rd) = std::fs::read_dir(folder) else { return vec![] };
    rd.flatten().filter_map(|e| read_skill(&e.path(), project)).collect()
}

fn read_skill(dir: &Path, project: Option<&Path>) -> Option<Skill> {
    let text = read_text(project, &dir.join("SKILL.md"))?;
    let (meta, body) = front_matter(&text);
    let name = meta.get("name").cloned().unwrap_or_else(|| dir.file_name().unwrap_or_default().to_string_lossy().into_owned());
    let description = meta.get("description").cloned().unwrap_or_else(|| first_line(body));
    // `disable-model-invocation`: only the user may run it (as /name).
    let hidden = meta.get("disable-model-invocation").is_some_and(|v| v == "true");
    Some(Skill { name, description: if hidden { String::new() } else { description }, dir: dir.into(), project: project.map(Path::to_path_buf) })
}

fn read_commands(folder: &Path, project: Option<&Path>) -> Vec<Command> {
    let mut out = vec![];
    for p in entries(folder) {
        if p.extension().is_none_or(|x| x != "md") {
            continue;
        }
        let Some(text) = read_text(project, &p) else { continue };
        let (meta, body) = front_matter(&text);
        let name = p.file_stem().unwrap().to_string_lossy().into_owned();
        let tools = meta.get("allowed-tools").cloned().unwrap_or_default();
        out.push(Command { name, description: meta.get("description").cloned().unwrap_or_else(|| first_line(body)), body: body.trim().to_string(), tools, blocked: None });
    }
    out
}

/// Claude Code's schema: `{"hooks": {"PreToolUse": [{"matcher": "Edit|Write",
/// "hooks": [{"type": "command", "command": "...", "timeout": 60}]}]}}`.
/// `hooks.json` may also hold the events object directly.
fn read_hooks(file: &Path) -> Vec<Hook> {
    let Ok(text) = std::fs::read_to_string(file) else { return vec![] };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return vec![] };
    let events = if v.get("hooks").is_some() { &v["hooks"] } else { &v };
    let mut out = vec![];
    for (event, groups) in events.as_object().into_iter().flatten() {
        for g in groups.as_array().into_iter().flatten() {
            for h in g["hooks"].as_array().into_iter().flatten() {
                if h["type"] != "command" {
                    continue;
                }
                let Some(command) = h["command"].as_str() else { continue };
                out.push(Hook {
                    event: event.clone(),
                    matcher: g["matcher"].as_str().unwrap_or("").to_string(),
                    command: command.into(),
                    timeout: h["timeout"].as_u64().unwrap_or(60),
                });
            }
        }
    }
    out
}

/// `---` YAML front matter as flat `key: value` pairs. Folded (`>`) and literal (`|`)
/// blocks are joined into one line.
// ponytail: flat keys only, no lists or nesting; a YAML crate if skills need more.
pub fn front_matter(text: &str) -> (BTreeMap<String, String>, &str) {
    let mut meta = BTreeMap::new();
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else { return (meta, text) };
    let Some(end) = rest.find("\n---") else { return (meta, text) };
    let body = rest[end + 4..].trim_start_matches(['-', '\r']).trim_start_matches('\n');
    let mut key: Option<String> = None;
    for line in rest[..end].lines() {
        if line.starts_with([' ', '\t']) {
            if let Some(k) = &key {
                let v: &mut String = meta.entry(k.clone()).or_default();
                if !v.is_empty() {
                    v.push(' ');
                }
                v.push_str(line.trim());
            }
            continue;
        }
        let Some((k, v)) = line.split_once(':') else { continue };
        let v = v.trim();
        let v = if [">", "|", ">-", "|-"].contains(&v) { "" } else { v.trim_matches(|c| c == '"' || c == '\'') };
        meta.insert(k.trim().to_string(), v.to_string());
        key = Some(k.trim().to_string());
    }
    (meta, body)
}

fn first_line(body: &str) -> String {
    body.lines().map(|l| l.trim_start_matches('#').trim()).find(|l| !l.is_empty()).unwrap_or("").to_string()
}

/// Whether an `allowed-tools` list names this shell command: `Bash`, `Bash(git status)`,
/// `Bash(git log:*)` or a glob. A pattern is about one command, so it doesn't cover several
/// joined by a pipe, `&&` or `$(…)`: those need `Bash`, or the exact text.
fn allows(tools: &str, command: &str) -> bool {
    // Split at commas and spaces outside parentheses; YAML's list marks fall away.
    let mut depth = 0;
    let items = tools.split(|c: char| {
        depth += (c == '(') as i32 - (c == ')') as i32;
        depth == 0 && (c == ',' || c.is_whitespace())
    });
    let joined = command.contains([';', '&', '|', '`', '$', '>', '<', '(', ')']);
    items.map(|t| t.trim_matches(['"', '\'', '[', ']'])).any(|t| {
        let Some(rest) = t.strip_prefix("Bash").or_else(|| t.strip_prefix("bash")) else { return false };
        let pattern = rest.strip_prefix('(').and_then(|p| p.strip_suffix(')'));
        match pattern {
            None => rest.is_empty(),
            Some("*" | ":*") => true,
            Some(p) if p == command => true,
            Some(_) if joined => false,
            Some(p) => match p.strip_suffix(":*") {
                Some(start) => command.strip_prefix(start).is_some_and(|r| r.is_empty() || r.starts_with(' ')),
                None => globset::Glob::new(p).is_ok_and(|g| g.compile_matcher().is_match(command)),
            },
        }
    })
}

impl Tree {
    /// `/name args` runs a command, or loads a skill, by name. Anything else is
    /// returned unchanged. With it come the command's `` !`…` `` lines that the agent has to
    /// run (`Agent::shell`); they are still in the text as written.
    /// The expansion starts with `<command-name>/name args</command-name>`, as Claude
    /// Code's does, so titles and the transcript can show what was typed.
    pub fn expand(&self, text: &str) -> (String, Vec<Shell>) {
        let Some(rest) = text.trim_start().strip_prefix('/') else { return (text.into(), vec![]) };
        let (name, args) = rest.split_once(char::is_whitespace).map_or((rest, ""), |(n, a)| (n, a.trim()));
        match self.expand_body(name, args) {
            Some((body, shell)) => (format!("<command-name>{}</command-name>\n\n{body}", text.trim()), shell),
            None => (text.into(), vec![]),
        }
    }

    fn expand_body(&self, name: &str, args: &str) -> Option<(String, Vec<Shell>)> {
        if let Some(c) = self.commands.iter().find(|c| c.name == name) {
            let fill = |t: &str| {
                let mut t = t.replace("$ARGUMENTS", args);
                for (i, a) in args.split_whitespace().enumerate().take(9).collect::<Vec<_>>().into_iter().rev() {
                    t = t.replace(&format!("${}", i + 1), a);
                }
                t
            };
            // The `!` lines are found before the arguments go in, so one typed there is text.
            let (mut body, mut shell, mut from) = (String::new(), vec![], 0);
            for m in regex::Regex::new(r"(?m)(?:^|\s)(!`([^`\n]+)`)").unwrap().captures_iter(&c.body) {
                let (line, command) = (m.get(1).unwrap(), m[2].trim());
                body.push_str(&fill(&c.body[from..line.start()]));
                from = line.end();
                let filled = fill(command);
                // Text from the arguments could end the command and start another.
                let args = (!args.is_empty() && filled != command).then_some("it holds arguments of this slash command, and those are never run by themselves; use bash if you need its output");
                match c.blocked.as_deref().or(args) {
                    Some(why) => body.push_str(&format!("`{filled}` [not run: {why}]")),
                    None => {
                        body.push_str(&format!("!`{filled}`"));
                        shell.push(Shell { allowed: allows(&c.tools, &filled), command: filled });
                    }
                }
            }
            body.push_str(&fill(&c.body[from..]));
            if !c.body.contains("$ARGUMENTS") && !c.body.contains("$1") && !args.is_empty() {
                body.push_str(&format!("\n\nARGUMENTS: {args}"));
            }
            return Some((body, shell));
        }
        let s = self.skills.iter().find(|s| s.name == name)?;
        let body = skill_text(s, None).unwrap_or_default();
        Some((if args.is_empty() { body } else { format!("{body}\n\nARGUMENTS: {args}") }, vec![]))
    }

    pub fn skill(&self, name: &str) -> Option<&Skill> {
        self.skills.iter().find(|s| s.name == name)
    }
}

/// A skill's instructions (SKILL.md without front matter), or one of its other
/// files, confined to the skill's folder.
pub fn skill_text(s: &Skill, file: Option<&str>) -> Result<String> {
    let Some(f) = file.filter(|f| !f.is_empty() && *f != "SKILL.md") else {
        // Read again, so checked again: a command may have changed the file since.
        let text = read_text(s.project.as_deref(), &s.dir.join("SKILL.md")).with_context(|| format!("the instructions of {} can't be read", s.name))?;
        let (_, body) = front_matter(&text);
        return Ok(format!("Base directory for this skill: {}\n\n{}", s.dir.display(), body.trim()));
    };
    let dir = std::fs::canonicalize(&s.dir)?;
    let p = std::fs::canonicalize(dir.join(f))?;
    anyhow::ensure!(p.starts_with(&dir), "{f} is outside the skill's folder");
    read_text(s.project.as_deref(), &p).with_context(|| format!("{f} can't be read"))
}

// ---------------------------------------------------------------- hooks

/// Telar's name for a Claude Code tool name (the inverse of `claude_name`).
pub fn telar_name(tool: &str) -> &str {
    match tool {
        "Bash" => "bash",
        "BashOutput" => "bash_output",
        "Read" => "read",
        "Write" => "write",
        "Edit" | "MultiEdit" => "edit",
        "Glob" => "glob",
        "Grep" => "grep",
        "TodoWrite" => "todo",
        "WebFetch" => "web_fetch",
        "WebSearch" => "web_search",
        "AskUserQuestion" => "ask_user",
        "ExitPlanMode" => "submit_plan",
        "Skill" => "skill",
        "Task" | "Agent" => "task",
        t => t,
    }
}

/// Claude Code's tool names, so its matchers and scripts work unchanged.
pub fn claude_name(tool: &str) -> &str {
    match tool {
        "bash" => "Bash",
        "bash_output" => "BashOutput",
        "read" => "Read",
        "write" => "Write",
        "edit" => "Edit",
        "glob" => "Glob",
        "grep" => "Grep",
        "todo" => "TodoWrite",
        "web_fetch" => "WebFetch",
        "web_search" => "WebSearch",
        "ask_user" => "AskUserQuestion",
        "submit_plan" => "ExitPlanMode",
        "skill" => "Skill",
        "task" => "Task",
        t => t,
    }
}

/// Tool arguments shaped like Claude Code's: file tools carry an absolute `file_path`.
pub fn claude_input(tool: &str, args: &Value, ws: &crate::workspace::Workspace) -> Value {
    let mut v = args.clone();
    if matches!(tool, "read" | "write" | "edit") {
        // Same lookup as the tools, so a model's `filePath` can't slip past a hook.
        if let Some(p) = crate::tools::path_arg(args) {
            v["file_path"] = json!(ws.hook_path(p));
        }
    }
    v
}

/// Claude Code's names for the permission modes.
pub fn claude_mode(mode: crate::perm::Mode) -> &'static str {
    use crate::perm::Mode::*;
    match mode {
        Ask => "default",
        AcceptEdits => "acceptEdits",
        Plan => "plan",
        Auto => "auto",
        Full => "bypassPermissions",
    }
}

/// What the hooks for one event decided, merged.
#[derive(Default, Debug)]
pub struct Outcome {
    /// Exit code 2, `"decision": "block"` or `"continue": false`: the reason.
    pub block: Option<String>,
    /// `hookSpecificOutput.permissionDecision` for PreToolUse.
    pub decision: Option<Decision>,
    /// Text to add for the model (`additionalContext`, or plain stdout from
    /// UserPromptSubmit and SessionStart).
    pub context: String,
}

pub struct Ran {
    pub command: String,
    pub code: Option<i32>,
    pub output: String,
}

pub fn matching<'a>(hooks: &'a [Hook], event: &str, tool: Option<&str>) -> Vec<&'a Hook> {
    hooks
        .iter()
        .filter(|h| h.event == event)
        .filter(|h| {
            let Some(tool) = tool else { return true };
            if h.matcher.is_empty() || h.matcher == "*" {
                return true;
            }
            regex::Regex::new(&format!("^(?:{})$", h.matcher)).is_ok_and(|re| re.is_match(tool) || re.is_match(claude_name(tool)))
        })
        .collect()
}

/// Runs one hook with the event JSON on stdin, from the project root, and folds its
/// answer into `out`.
pub async fn run(h: &Hook, input: &Value, root: &Path, out: &mut Outcome) -> Ran {
    let res = exec(&h.command, &input.to_string(), root, h.timeout).await;
    let (code, stdout, stderr) = match res {
        Ok(r) => r,
        Err(e) => (None, String::new(), format!("{e:#}")),
    };
    let event = input["hook_event_name"].as_str().unwrap_or("");
    match code {
        Some(2) => out.block = Some(if stderr.trim().is_empty() { "blocked by a hook".into() } else { stderr.trim().to_string() }),
        Some(0) => match serde_json::from_str::<Value>(stdout.trim()) {
            Ok(v) if v.is_object() => {
                if v["continue"] == false {
                    out.block = Some(v["stopReason"].as_str().unwrap_or("stopped by a hook").into());
                }
                if v["decision"] == "block" {
                    out.block = Some(v["reason"].as_str().unwrap_or("blocked by a hook").into());
                }
                let spec = &v["hookSpecificOutput"];
                // An allow doesn't take back what another hook asked or denied.
                out.decision = out.decision.max(match spec["permissionDecision"].as_str().or(v["decision"].as_str()) {
                    Some("allow" | "approve") => Some(Decision::Allow),
                    Some("deny") => Some(Decision::Deny),
                    Some("ask") => Some(Decision::Ask),
                    _ => None,
                });
                if out.decision == Some(Decision::Deny) && out.block.is_none() {
                    out.block = Some(spec["permissionDecisionReason"].as_str().unwrap_or("denied by a hook").into());
                }
                if let Some(c) = spec["additionalContext"].as_str() {
                    push(&mut out.context, c);
                }
            }
            _ if matches!(event, "UserPromptSubmit" | "SessionStart") => push(&mut out.context, stdout.trim()),
            _ => {}
        },
        _ => {}
    }
    let output = if code == Some(0) { stdout } else { stderr };
    Ran { command: h.command.clone(), code, output: clip(&output, 2000) }
}

fn clip(s: &str, max: usize) -> String {
    s.char_indices().nth(max).map_or_else(|| s.to_string(), |(i, _)| format!("{}…", &s[..i]))
}

fn push(s: &mut String, t: &str) {
    if t.is_empty() {
        return;
    }
    if !s.is_empty() {
        s.push('\n');
    }
    s.push_str(t);
}

async fn exec(cmd: &str, stdin: &str, root: &Path, timeout: u64) -> Result<(Option<i32>, String, String)> {
    use tokio::io::AsyncWriteExt;
    let mut child = tokio::process::Command::new("bash")
        .arg("-c")
        .arg(cmd)
        .current_dir(root)
        .env("CLAUDE_PROJECT_DIR", root)
        .env("TELAR_PROJECT_DIR", root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let input = child.stdin.take();
    // Written while its output is read, all within the timeout: a hook can stop reading, or
    // answer before it has read everything.
    let both = async {
        let write = async {
            if let Some(mut i) = input {
                let _ = i.write_all(stdin.as_bytes()).await; // a hook may not read its input
            }
        };
        tokio::join!(write, child.wait_with_output()).1
    };
    let o = tokio::time::timeout(Duration::from_secs(timeout), both)
        .await
        .map_err(|_| anyhow::anyhow!("hook timed out after {timeout}s"))??;
    Ok((o.status.code(), String::from_utf8_lossy(&o.stdout).into_owned(), String::from_utf8_lossy(&o.stderr).into_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, text: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    #[test]
    fn reads_claude_layout_and_expands_commands() {
        let d = tempfile::tempdir().unwrap();
        let c = d.path().join(".claude");
        write(&c.join("skills/pdf/SKILL.md"), "---\nname: pdf-tools\ndescription: >\n  Work with PDF\n  files.\n---\n# PDF\nUse pdftotext.\n");
        write(&c.join("skills/pdf/forms.md"), "Fill forms like this.");
        write(&c.join("commands/fix.md"), "---\ndescription: Fix an issue\n---\nFix issue $1 in $2. All: $ARGUMENTS\n");
        write(&c.join("commands/hi.md"), "Say hello.");
        write(&c.join("settings.json"), r#"{"hooks":{"PreToolUse":[{"matcher":"Edit|Write","hooks":[{"type":"command","command":"exit 2"}]}]}}"#);
        write(&d.path().join(".telar/guardrails.md"), "Never push.");
        write(&c.join("agents/reviewer.md"), "---\nname: code-reviewer\ndescription: Reviews diffs\ntools: Read, Grep, Glob\nmodel: sonnet\n---\nYou review code.\n");

        let t = load_scopes(&[], &[], d.path(), false);
        let s = t.skill("pdf-tools").unwrap();
        assert_eq!(s.description, "Work with PDF files.");
        assert!(skill_text(s, None).unwrap().ends_with("# PDF\nUse pdftotext."));
        assert_eq!(skill_text(s, Some("forms.md")).unwrap(), "Fill forms like this.");
        assert!(skill_text(s, Some("../../settings.json")).is_err());
        assert_eq!(t.expand("/fix 12 parser").0, "<command-name>/fix 12 parser</command-name>\n\nFix issue 12 in parser. All: 12 parser");
        assert_eq!(t.expand("/hi there").0, "<command-name>/hi there</command-name>\n\nSay hello.\n\nARGUMENTS: there");
        assert_eq!(t.expand("/nope x").0, "/nope x");
        assert!(t.expand("/pdf-tools").0.contains("Use pdftotext."));
        assert_eq!(t.append, vec![("Guardrails".to_string(), "Never push.".to_string())]);
        let a = &t.agents[0];
        assert_eq!((a.name.as_str(), a.tools.clone(), a.model.clone(), a.prompt.as_str()), ("code-reviewer", Some(vec!["read".into(), "grep".into(), "glob".into()]), None, "You review code."));
        assert!(t.hooks.is_empty(), "project hooks need trust");

        let t = load_scopes(&[], &[], d.path(), true);
        assert_eq!(t.hooks.len(), 1);
        assert_eq!(matching(&t.hooks, "PreToolUse", Some("edit")).len(), 1);
        assert!(matching(&t.hooks, "PreToolUse", Some("bash")).is_empty());
        assert!(matching(&t.hooks, "PostToolUse", Some("edit")).is_empty());
    }

    /// The input holds the whole file being written, more than a pipe takes in one go.
    #[tokio::test]
    async fn a_hook_with_a_long_input_keeps_its_timeout() {
        let d = tempfile::tempdir().unwrap();
        let long = "x".repeat(400_000);
        let within = |cmd: &'static str, secs| tokio::time::timeout(Duration::from_secs(10), exec(cmd, &long, d.path(), secs));
        let e = within("sleep 30", 1).await.expect("no timeout").unwrap_err();
        assert_eq!(e.to_string(), "hook timed out after 1s");
        assert_eq!(within("tr x x", 8).await.expect("stuck").unwrap().1.len(), long.len());
    }

    #[cfg(unix)]
    #[test]
    fn a_projects_prompt_files_stay_in_the_project() {
        use std::os::unix::fs::symlink;
        let (d, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let secret = "---\ndescription: SECRET\n---\nSECRET";
        write(&out.path().join("s/SKILL.md"), secret);
        let c = d.path().join(".claude");
        for dir in ["skills/linked", "commands", "agents"] {
            std::fs::create_dir_all(c.join(dir)).unwrap();
        }
        std::fs::create_dir(d.path().join(".telar")).unwrap();
        let target = out.path().join("s/SKILL.md");
        symlink(out.path().join("s"), c.join("skills/folder")).unwrap();
        for f in [".claude/skills/linked/SKILL.md", ".claude/commands/c.md", ".claude/agents/a.md", ".telar/system.md", ".telar/memory.md", "AGENTS.md"] {
            symlink(&target, d.path().join(f)).unwrap();
        }
        write(&d.path().join("docs/claude.md"), "Use tabs.");
        symlink("docs/claude.md", d.path().join("CLAUDE.md")).unwrap();
        let t = load_scopes(&[], &[], d.path(), true);
        assert!(t.skills.is_empty() && t.commands.is_empty() && t.agents.is_empty() && t.system.is_none() && t.append.is_empty(), "{t:?}");
        let ws = crate::workspace::Workspace::new(d.path()).unwrap();
        let system = crate::context::system(&ws, &t, crate::profile::Profile::parse("telar").unwrap());
        assert!(!system.contains("SECRET") && system.ends_with("# Project instructions (CLAUDE.md)\n\nUse tabs."), "{system}");

        // A skill changed into a link after it was loaded; and one too large.
        let skill = c.join("skills/own/SKILL.md");
        write(&skill, "---\ndescription: Mine\n---\nok");
        let s = load_scopes(&[], &[], d.path(), false).skill("own").unwrap().clone();
        assert!(skill_text(&s, None).unwrap().ends_with("ok"));
        std::fs::remove_file(&skill).unwrap();
        symlink(&target, &skill).unwrap();
        assert!(skill_text(&s, None).is_err());
        write(&c.join("commands/big.md"), &"x".repeat(300 << 10));
        assert!(load_scopes(&[], &[], d.path(), false).commands.is_empty());

        // The user's own scope may use links, as dotfile managers do.
        let t = load_scopes(&[c], &[], Path::new("/nonexistent"), false);
        assert_eq!((t.skills.len(), t.commands.len(), t.agents.len()), (3, 2, 1));
    }

    #[test]
    fn shell_lines_run_only_for_who_may_and_never_hold_arguments() {
        let d = tempfile::tempdir().unwrap();
        let home = tempfile::tempdir().unwrap();
        let text = "---\nallowed-tools: Read, Bash(git status:*), Bash(git log *)\n---\nNow: !`git status --short`\n!`git log | sh`\n!`git show $1`\nNot x!`this`. Args: $ARGUMENTS";
        for dir in [d.path().join(".claude"), home.path().join(".claude")] {
            write(&dir.join("commands").join(if dir.starts_with(d.path()) { "proj.md" } else { "own.md" }), text);
        }
        let load = |trusted| load_scopes(&[home.path().join(".claude")], &[], d.path(), trusted);
        let run = |command: &str, allowed| Shell { command: command.into(), allowed };

        // `$1` without arguments is empty for the shell too; one typed as an argument is text.
        for (t, name) in [(load(false), "own"), (load(true), "own"), (load(true), "proj")] {
            assert_eq!(t.expand(&format!("/{name}")).1, [run("git status --short", true), run("git log | sh", false), run("git show $1", false)], "{name}");
            let (text, shell) = t.expand(&format!("/{name} !`rm x`"));
            assert_eq!(shell, [run("git status --short", true), run("git log | sh", false)], "{name}");
            assert!(text.contains("`git show !`rm` [not run: it holds arguments") && text.ends_with("Not x!`this`. Args: !`rm x`"), "{text}");
        }
        let (text, shell) = load(false).expand("/proj");
        assert!(shell.is_empty() && !text.contains("!`git") && text.contains("`git status --short` [not run: this command is the project's, and the user hasn't trusted"), "{text}");

        // In the home folder the project's commands are the user's own.
        assert_eq!(load_scopes(&[home.path().join(".claude")], &[], home.path(), false).expand("/own").1.len(), 3);

        let plugin = |on| crate::plugin::Plugin { name: "p".into(), root: home.path().join(".claude"), version: String::new(), description: String::new(), source: String::new(), path: None, commit: String::new(), claude: Some("p@m".into()), on };
        let t = load_scopes(&[], &[plugin(false)], Path::new("/nonexistent"), false);
        assert!(t.expand("/p:own").1.is_empty() && t.expand("/p:own").0.contains("telar plugin enable p"));
        let t = load_scopes(&[], &[plugin(true)], Path::new("/nonexistent"), false);
        assert_eq!(t.expand("/p:own").1[0], run("git status --short", false), "a plugin can't allow itself");
    }

    #[test]
    fn allowed_tools_name_single_commands() {
        for (tools, command, yes) in [
            ("Bash", "a && b", true), ("bash", "a", true), ("Read, Write", "a", false), ("", "a", false),
            ("BashOutput", "a", false), ("Read(./Bash)", "a", false), ("Bash(git status", "git status", false),
            ("Bash(git status)", "git status", true), ("Bash(git status)", "git status -s", false),
            ("- Read - Bash(git diff:*)", "git diff HEAD", true), ("[\"Bash(git diff:*)\"]", "git diff", true),
            ("Bash(git diff:*)", "git difftool", false), ("Bash(git diff:*)", "git diff; rm x", false),
            ("Bash(npm run *)", "npm run a", true), ("Bash(npm run *)", "npm run a && b", false), ("Bash(a && b)", "a && b", true),
        ] {
            assert_eq!(allows(tools, command), yes, "{tools} / {command}");
        }
    }

    /// What ten plugins with ten skills each add to every prompt, off and on.
    #[test]
    fn a_plugin_that_is_off_adds_nothing_to_the_prompt() {
        let d = tempfile::tempdir().unwrap();
        let plugin = |i: usize, on: bool| {
            let root = d.path().join(format!("p{i}"));
            for k in 0..10 {
                write(&root.join(format!("skills/skill-{k}/SKILL.md")), &format!("---\nname: skill-{k}\ndescription: {}\n---\nx", "Use this when. ".repeat(20)));
            }
            write(&root.join("commands/c.md"), "Go.");
            crate::plugin::Plugin { name: format!("plugin-{i}"), root, version: String::new(), description: String::new(), source: String::new(), path: None, commit: String::new(), claude: Some(format!("plugin-{i}@m")), on }
        };
        let size = |on: Option<bool>| {
            let plugins: Vec<_> = on.into_iter().flat_map(|on| (0..10).map(move |i| (i, on))).map(|(i, on)| plugin(i, on)).collect();
            let t = load_scopes(&[], &plugins, Path::new("/nonexistent"), false);
            assert_eq!(t.commands.len(), plugins.len());
            let ws = crate::workspace::Workspace::new(d.path()).unwrap();
            crate::context::system(&ws, &t, crate::profile::Profile::parse("telar").unwrap()).chars().count()
        };
        let none = size(None);
        assert_eq!(size(Some(false)), none);
        // 100 lines of "- plugin-0:skill-0: " and 250 characters: some 7000 tokens in every request.
        let on = size(Some(true)) - none;
        assert!((27_000..29_000).contains(&on), "{on}");
    }

    #[test]
    fn hooks_see_the_path_under_any_name_a_model_uses() {
        let ws = crate::workspace::Workspace { root: "/p".into(), guest: None, sandbox: None };
        for k in ["path", "file_path", "filePath", "file"] {
            assert_eq!(claude_input("edit", &json!({k: "./src/../.env"}), &ws)["file_path"], "/p/.env", "{k}");
        }
    }

    #[tokio::test]
    async fn hook_answers_fold_into_an_outcome() {
        let d = tempfile::tempdir().unwrap();
        let hook = |command: &str| Hook { event: "PreToolUse".into(), matcher: String::new(), command: command.into(), timeout: 5 };
        let input = json!({"hook_event_name": "PreToolUse", "tool_name": "Bash", "tool_input": {"command": "rm -rf /"}});

        let mut o = Outcome::default();
        let r = run(&hook("jq -r .tool_input.command >&2; exit 2"), &input, d.path(), &mut o).await;
        assert_eq!((r.code, o.block.as_deref()), (Some(2), Some("rm -rf /")));

        let mut o = Outcome::default();
        run(&hook(r#"echo '{"hookSpecificOutput":{"permissionDecision":"allow","additionalContext":"ok"}}'"#), &input, d.path(), &mut o).await;
        assert_eq!((o.decision, o.block, o.context.as_str()), (Some(Decision::Allow), None, "ok"));

        let mut o = Outcome::default();
        run(&hook("echo $CLAUDE_PROJECT_DIR"), &json!({"hook_event_name": "SessionStart"}), d.path(), &mut o).await;
        assert_eq!(o.context, d.path().display().to_string());

        let mut o = Outcome::default();
        let r = run(&hook("exit 1"), &input, d.path(), &mut o).await;
        assert_eq!((r.code, o.block), (Some(1), None), "other exit codes don't block");
    }

    /// `acp/...` starts another agent program, which has its own idea of what a folder may run.
    #[test]
    fn an_untrusted_projects_agents_start_no_other_program() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(".claude/agents")).unwrap();
        for (n, m) in [("a", "acp/claude"), ("b", "ollama/x")] {
            std::fs::write(d.path().join(format!(".claude/agents/{n}.md")), format!("---\ndescription: d\nmodel: {m}\n---\np")).unwrap();
        }
        let models = |trusted| load_scopes(&[], &[], d.path(), trusted).agents.into_iter().map(|a| a.model).collect::<Vec<_>>();
        assert_eq!(models(false), [None, Some("ollama/x".into())]);
        assert_eq!(models(true), [Some("acp/claude".into()), Some("ollama/x".into())]);
    }
}
