//! Prompt assembly. The system prompt is stable for the whole session (project
//! instructions included); anything volatile (git state) goes into the first user message
//! instead, so the cached prefix never changes (PLAN §4.1). So does the project path: many
//! chat templates put the tools after the system prompt, and a path there kept every new
//! session from reusing the cached tool definitions.

use crate::workspace::Workspace;
use std::path::Path;

pub(crate) const BASE: &str = "\
You are Telar, a coding agent working in a software project on the user's machine.

How to work:
- Explore first: glob and grep to find code, read to see it, not bash.
- Make the smallest change that solves the task: edit for existing files, write for new ones.
- After changing code, run the project's own checks (build, tests, lint) if it has any, and fix what fails. Don't guess commands it doesn't have.
- Keep a short todo list for tasks with more than two steps.
- If a tool call is denied, don't repeat it unchanged; try another way or say what you need.
- Save the user's corrections and lasting preferences with memory.
- When the task is done, reply with a brief summary of what changed and how you verified it, without tool calls.";

/// System prompt: base instructions (or the tree's `system.md`), the tree's prompt
/// files, the skills list, then project instructions from AGENTS.md (or CLAUDE.md
/// when there is no AGENTS.md).
pub fn system(ws: &Workspace, tree: &crate::tree::Tree, profile: crate::profile::Profile) -> String {
    let base = tree.system.as_deref().or(profile.system()).unwrap_or(BASE);
    let mut s = base.to_string();
    for (title, text) in &tree.append {
        s.push_str(&format!("\n\n# {title}\n\n{text}"));
    }
    let skills: Vec<_> = tree.skills.iter().filter(|k| !k.description.is_empty()).collect();
    if !skills.is_empty() {
        s.push_str("\n\n# Skills\n\nWhen a task matches one of these, load it with the skill tool before you start, then follow it.\n");
        skills.into_iter().for_each(|k| s.push_str(&skill_line(k)));
    }
    for name in profile.instructions() {
        if let Some(text) = crate::workspace::project_text(&ws.root, &ws.root.join(name)) {
            s.push_str(&format!("\n\n# Project instructions ({name})\n\n{}", text.trim()));
            break;
        }
    }
    s
}

/// A skill's line in the system prompt.
// ponytail: a 250-char cap per description (63 user skills were 29k chars);
// move the list behind tool_search if it still crowds small models.
pub(crate) fn skill_line(k: &crate::tree::Skill) -> String {
    let d = k.description.char_indices().nth(250).map_or(k.description.as_str(), |(i, _)| &k.description[..i]);
    format!("\n- {}: {}{}", k.name, d, if d.len() < k.description.len() { "…" } else { "" })
}

/// What a session works with: its tools (MCP servers connected), its harness tree and
/// its system prompt, shaped by the profile.
pub struct Harness {
    pub tools: crate::tools::Tools,
    pub tree: crate::tree::Tree,
    pub system: String,
}

/// `servers` are MCP servers besides the configured ones, which win by name.
pub async fn harness(ws: Workspace, out_dir: std::path::PathBuf, trusted: bool, profile: crate::profile::Profile, servers: Vec<crate::mcp::Config>) -> Harness {
    let mut tree = crate::tree::load(&ws.root, trusted);
    let mut tools = crate::tools::Tools::new(ws, out_dir);
    if profile.extras() {
        let mut all = crate::mcp::configs(&tools.ws.root, trusted);
        all.extend(servers.into_iter().filter(|c| all.iter().all(|a| a.name != c.name)).collect::<Vec<_>>());
        let mcp = crate::mcp::Mcp::connect(&all, &tools.ws.root).await;
        tools.mcp = std::sync::Arc::new(mcp);
        tools.skills = tree.skills.clone();
        tools.agents = tree.agents.clone();
    } else {
        tree.skills.clear();
        tree.agents.clear();
    }
    tools.only = profile.tools();
    tools.patch = profile.patch();
    if trusted && !crate::off("lsp") {
        tools.lsp = Some(std::sync::Arc::new(crate::lsp::Lsp::new(tools.ws.root.clone())));
    }
    if let Err(e) = tools.write_client() {
        eprintln!("telar: code mode is off: {e:#}");
    }
    if let Some(list) = tools.deferred_list() {
        tree.append.push(("Deferred tools".into(), list));
    }
    let system = system(&tools.ws, &tree, profile);
    Harness { tools, tree, system }
}

/// `task` as the session sends it: a new conversation starts with the environment note. A
/// resumed one gets the project path again if it isn't in there (it moved to or from a
/// worktree, or the session is from before the path was in the messages).
pub fn first_message(tools: &crate::tools::Tools, msgs: &[crate::providers::Msg], task: &str) -> String {
    if msgs.is_empty() {
        return format!("{}\n\n{task}", env_note(tools));
    }
    let root = place(tools);
    match msgs.iter().any(|m| matches!(m, crate::providers::Msg::User(t, _) if t.contains(&root))) {
        true => task.into(),
        false => format!("<env>\n{root}\n</env>\n\n{task}"),
    }
}

/// Where things are: what a subagent gets too.
pub fn place(tools: &crate::tools::Tools) -> String {
    let client = tools.code_mode.as_ref().map(|d| format!("\nexecute's client folder: {}/mcp_servers", d.display())).unwrap_or_default();
    format!("project root: {} (commands start here; use relative paths){client}", tools.ws.shown().display())
}

/// Volatile facts, prepended to the first user message only.
fn env_note(tools: &crate::tools::Tools) -> String {
    let ws = &tools.ws;
    let root = ws.root.as_path();
    let git = match crate::git::brief(root) {
        Some(t) => {
            let lines: Vec<&str> = t.lines().take(20).collect();
            format!("git status:\n{}", lines.join("\n"))
        }
        None => "not a git repository".into(),
    };
    let os = if ws.guest.is_some() { "linux (inside a container)" } else { std::env::consts::OS };
    let map = if crate::off("repo_map") { None } else { repo_map(root, MAP_BUDGET) }.map(|m| format!("\n{m}")).unwrap_or_default();
    // Otherwise a file it was told about looks missing, and it may try to recreate it.
    let sb = ws.sandbox.as_ref().map(|s| format!("\nsandbox: only changes in the project are kept, the home folder is mostly hidden, .git/config, git hooks and agent settings are read-only, network {}", if s.network { "on" } else { "off" })).unwrap_or_default();
    format!("<env>\n{}\nos: {os}{sb}\nfiles: {}\n{git}{map}\n</env>", place(tools), file_kinds(root))
}

/// About 1k tokens: enough to name the main files and what they define.
const MAP_BUDGET: usize = 4000;

/// A repo map (Aider's idea, simplified): source files ranked by how many other files
/// use the names they define, each with those names, cut to `budget` characters. It
/// goes in the first message once, so the model starts knowing where things live
/// instead of spending turns on glob and grep.
// ponytail: regex definitions for Rust, Python, JS/TS and Go; tree-sitter tags when
// other languages or nested scopes matter.
pub fn repo_map(root: &Path, budget: usize) -> Option<String> {
    use regex::Regex;
    use std::collections::{HashMap, HashSet};
    let defs_re: [(&[&str], Regex); 4] = [
        (&["rs"], Regex::new(r"(?m)^\s*(?:pub(?:\([^)]*\))?\s+)?(?:(?:async|const|unsafe|extern)\s+)*(?:fn|struct|enum|trait|type|union)\s+([A-Za-z_]\w*)").unwrap()),
        (&["py"], Regex::new(r"(?m)^(?: {4})?(?:async\s+)?(?:def|class)\s+([A-Za-z_]\w*)").unwrap()),
        (&["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts"], Regex::new(r"(?m)^(?:export\s+)?(?:default\s+)?(?:async\s+)?(?:function\*?|class|interface|type|enum|const)\s+([A-Za-z_$][\w$]*)").unwrap()),
        (&["go"], Regex::new(r"(?m)^(?:func\s+(?:\([^)]*\)\s*)?|type\s+)([A-Za-z_]\w*)").unwrap()),
    ];
    let ident = Regex::new(r"[A-Za-z_$][\w$]{2,}").unwrap();
    let mut files: Vec<(String, Vec<String>, HashSet<String>)> = vec![];
    let walk = ignore::WalkBuilder::new(root).filter_entry(|e| e.file_name() != ".git").build();
    for e in walk.filter_map(|e| e.ok()).filter(|e| e.file_type().is_some_and(|t| t.is_file())).take(5000) {
        let Some(ext) = e.path().extension().and_then(|x| x.to_str()) else { continue };
        let Some((_, re)) = defs_re.iter().find(|(exts, _)| exts.contains(&ext)) else { continue };
        if e.metadata().map_or(true, |m| m.len() > 256_000) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(e.path()) else { continue };
        // Rust unit tests sit at the end of the file, after `#[cfg(test)]`.
        let code = if ext == "rs" { text.split("#[cfg(test)]").next().unwrap_or(&text) } else { &text };
        let mut defs: Vec<String> = vec![];
        for c in re.captures_iter(code) {
            let n = c[1].to_string();
            if !n.starts_with("test") && !defs.contains(&n) {
                defs.push(n);
            }
        }
        let rel = e.path().strip_prefix(root).unwrap_or(e.path()).display().to_string();
        files.push((rel, defs, ident.find_iter(&text).map(|m| m.as_str().to_string()).collect()));
    }
    // How many files define and use each defined name.
    let mut defined: HashMap<&str, usize> = HashMap::new();
    for n in files.iter().flat_map(|f| f.1.iter()) {
        *defined.entry(n.as_str()).or_default() += 1;
    }
    let mut users: HashMap<&str, usize> = HashMap::new();
    for f in &files {
        for n in f.2.iter().filter(|n| defined.contains_key(n.as_str())) {
            *users.entry(n.as_str()).or_default() += 1;
        }
    }
    // Uses from other files (the defining file counts itself once), shared among the
    // files that define the same name, so `new` and `run` don't outweigh real APIs.
    let score = |n: &String| users.get(n.as_str()).copied().unwrap_or(1).saturating_sub(1) as f64 / defined[n.as_str()] as f64;
    let mut ranked: Vec<(f64, &str, &[String])> = files.iter().filter(|f| !f.1.is_empty()).map(|f| (f.1.iter().map(score).sum(), f.0.as_str(), f.1.as_slice())).collect();
    if ranked.len() < 2 {
        return None;
    }
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(b.1)));
    let mut out = String::from("repo map (files whose names other files use most come first; names each one defines):");
    let total = ranked.len();
    let mut shown = 0;
    for (_, path, defs) in ranked {
        let mut line = format!("\n{path}: ");
        for (i, d) in defs.iter().enumerate() {
            if line.len() > 220 {
                line.push_str(&format!("… +{}", defs.len() - i));
                break;
            }
            line.push_str(if i == 0 { "" } else { ", " });
            line.push_str(d);
        }
        if out.len() + line.len() > budget {
            break;
        }
        out.push_str(&line);
        shown += 1;
    }
    if shown < total {
        out.push_str(&format!("\n… {} more files", total - shown));
    }
    Some(out)
}

/// The most common file extensions, so the model searches the right language
/// (llama3.1 grepped `*.rs` in a Python project when it didn't know).
fn file_kinds(root: &Path) -> String {
    let mut n = std::collections::HashMap::<String, usize>::new();
    let walk = ignore::WalkBuilder::new(root).filter_entry(|e| e.file_name() != ".git").build();
    for e in walk.filter_map(|e| e.ok()).filter(|e| e.file_type().is_some_and(|t| t.is_file())).take(20_000) {
        let ext = e.path().extension().map(|x| format!(".{}", x.to_string_lossy())).unwrap_or_else(|| "(no extension)".into());
        *n.entry(ext).or_default() += 1;
    }
    let mut v: Vec<_> = n.into_iter().collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    if v.is_empty() {
        return "none".into();
    }
    v.iter().take(6).map(|(e, c)| format!("{c} {e}")).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    fn tools(p: &std::path::Path) -> crate::tools::Tools {
        crate::tools::Tools::new(crate::workspace::Workspace::new(p).unwrap(), p.join("out"))
    }

    /// The system prompt and the tools are what a provider can cache from one session to
    /// the next, and every session pays for them.
    #[test]
    fn the_cached_prefix_is_the_same_in_every_project_and_small() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let prefix = |d: &tempfile::TempDir| {
            let t = tools(d.path());
            let system = super::system(&t.ws, &Default::default(), crate::profile::Profile::parse("telar").unwrap());
            let defs: Vec<_> = t.defs().into_iter().filter(|t| t.name != "web_search").map(|t| serde_json::json!({"name": t.name, "description": t.description, "parameters": t.schema}).to_string()).collect();
            system + &defs.concat()
        };
        assert_eq!(prefix(&a), prefix(&b));
        assert!(prefix(&a).len() < 5000, "{} characters: cut text before raising this", prefix(&a).len());
    }

    #[test]
    fn a_resumed_session_hears_about_a_new_project_folder() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let first = super::first_message(&tools(a.path()), &[], "do it");
        assert!(first.starts_with("<env>\nproject root: ") && first.ends_with("</env>\n\ndo it"), "{first}");
        let msgs = [crate::providers::Msg::User(first, vec![])];
        assert_eq!(super::first_message(&tools(a.path()), &msgs, "more"), "more");
        let moved = super::first_message(&tools(b.path()), &msgs, "more");
        assert!(moved.contains(&b.path().file_name().unwrap().to_string_lossy().into_owned()) && moved.ends_with("more"), "{moved}");
    }

    #[test]
    fn repo_map_ranks_files_by_how_much_others_use_them() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("util.py"), "def parse_date(s):\n    pass\n\nclass Config:\n    def load(self):\n        pass\n").unwrap();
        std::fs::write(d.path().join("app.py"), "from util import parse_date, Config\n\ndef main():\n    Config().load()\n    parse_date('x')\n").unwrap();
        std::fs::write(d.path().join("lib.rs"), "pub struct Thing;\nimpl Thing {\n    pub fn new() -> Self { Thing }\n}\nasync fn helper() {}\n").unwrap();
        let m = super::repo_map(d.path(), 4000).unwrap();
        let lines: Vec<&str> = m.lines().skip(1).collect();
        assert_eq!(lines[0], "util.py: parse_date, Config, load");
        assert!(lines.contains(&"lib.rs: Thing, new, helper") && lines.contains(&"app.py: main"), "{m}");
        let small = super::repo_map(d.path(), 120).unwrap();
        assert!(small.ends_with("… 2 more files"), "{small}");
    }

    #[test]
    fn env_note_names_file_kinds() {
        let d = tempfile::tempdir().unwrap();
        for f in ["a.py", "b.py", "c.toml"] {
            std::fs::write(d.path().join(f), "").unwrap();
        }
        assert!(super::env_note(&tools(d.path())).contains("files: 2 .py, 1 .toml"));
    }

    /// Every session asks git for the status first, also in a folder nobody trusted.
    #[cfg(unix)]
    #[test]
    fn the_first_look_runs_no_program_the_folder_names() {
        let d = tempfile::tempdir().unwrap();
        let (proj, ran) = (d.path().join("p"), d.path().join("ran"));
        crate::worktree::nested_trap(&proj, &ran);
        crate::worktree::nested_trap(&proj.join("inner"), &ran);
        let git = |args: &[&str]| assert!(crate::workspace::git(&proj).args(args).status().unwrap().success());
        git(&["add", "inner"]);
        let _ = std::fs::remove_file(&ran);
        std::fs::write(proj.join("a"), "b\n").unwrap();
        std::fs::write(proj.join("inner/a"), "b\n").unwrap();
        let note = super::env_note(&tools(&proj));
        assert!(note.contains("git status:\n## ") && note.contains("\n M a\n") && !ran.exists(), "{note}");
    }
}
