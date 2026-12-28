//! Plugins (PLAN §5): git repositories holding a harness tree fragment in Claude Code's
//! plugin layout: `skills/`, `commands/`, `agents/`, `hooks/hooks.json` and `.mcp.json`,
//! named by `.claude-plugin/plugin.json`. `telar plugin add <git-url>` clones one into
//! `~/.config/telar/plugins/<name>`, shows what it holds, and keeps it after you confirm.
//! Nothing is copied elsewhere: removing a plugin deletes its folder, nothing more.
//!
//! A plugin's skills, commands and agents are named `<plugin>:<name>`, its MCP servers
//! `plugin_<plugin>_<server>`, and `${CLAUDE_PLUGIN_ROOT}` in its hooks and servers is its
//! folder. Its hooks and servers run in every project, since you reviewed them.
//!
//! Plugins that Claude Code has installed and enabled are read where they are. Until you turn
//! one on (`telar plugin enable`, kept in settings.toml) it only offers its commands and
//! skills under `/`: its hooks and servers would run programs, and its skill and subagent
//! lists would make every prompt longer.
// ponytail: a marketplace entry can hold a plugin's lists itself instead of a plugin.json;
// those are not read. Read `entryDeclarations` when such a plugin turns up.

use anyhow::{bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::perm::{SettingsFile, config_home};

const RECORD: &str = ".telar-plugin.json";

#[derive(Clone, Debug)]
pub struct Plugin {
    pub name: String,
    /// The plugin's own folder (a subfolder of the clone for a marketplace repository).
    pub root: PathBuf,
    pub version: String,
    pub description: String,
    pub source: String,
    /// Folder inside the repository, for a repository that holds several plugins.
    pub path: Option<String>,
    pub commit: String,
    /// Claude Code's id (`name@marketplace`) for a plugin it installed. None: Telar did.
    pub claude: Option<String>,
    /// False for one of Claude Code's that you haven't turned on in Telar.
    pub on: bool,
}

pub fn dir() -> PathBuf {
    config_home().join("plugins")
}

/// Plugins Telar installed (folders with its record), by name.
pub fn installed() -> Vec<Plugin> {
    let Ok(rd) = std::fs::read_dir(dir()) else { return vec![] };
    let mut out: Vec<Plugin> = rd.flatten().filter_map(|e| read_record(&e.path())).collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// Every plugin a session in `project` sees: Telar's own, then Claude Code's.
pub fn all(project: &Path, trusted: bool) -> Vec<Plugin> {
    let mut out = installed();
    if !crate::off("user") {
        for p in claude_plugins(&crate::session::home().join(".claude"), &switched_on(), project, trusted) {
            if !out.iter().any(|o| o.name == p.name) {
                out.push(p);
            }
        }
    }
    out
}

/// The plugins Claude Code has installed and enabled, those in `on` (ids) first, so they win
/// a name that two marketplaces share. A project's own settings count once it is trusted.
fn claude_plugins(claude: &Path, on: &[String], project: &Path, trusted: bool) -> Vec<Plugin> {
    let mut enabled = std::collections::BTreeMap::new();
    let own = project.join(".claude");
    for dir in std::iter::once(claude).chain(trusted.then_some(own.as_path())) {
        for f in ["settings.json", "settings.local.json"] {
            let v = json(&dir.join(f)).unwrap_or_default();
            enabled.extend(v["enabledPlugins"].as_object().into_iter().flatten().map(|(id, e)| (id.clone(), e == true)));
        }
    }
    let list = json(&claude.join("plugins/installed_plugins.json")).unwrap_or_default();
    let mut out = vec![];
    for (id, entries) in list["plugins"].as_object().into_iter().flatten().filter(|(id, _)| enabled.get(*id) == Some(&true)) {
        // One entry per scope: an install for this project first, then the one for all of them.
        let entries: Vec<&Value> = entries.as_array().map_or(vec![entries], |a| a.iter().collect());
        let here = entries.iter().find(|e| e["projectPath"].as_str().is_some_and(|p| project.starts_with(p)));
        let Some(e) = here.or(entries.iter().find(|e| e["projectPath"].is_null())) else { continue };
        let root = PathBuf::from(e["installPath"].as_str().unwrap_or_default());
        let name = id.split('@').next().unwrap_or_default();
        if !usable(name) || !root.is_absolute() || !root.is_dir() {
            continue;
        }
        let (version, description) = manifest(&root);
        let commit = e["gitCommitSha"].as_str().unwrap_or_default().chars().take(7).collect();
        out.push(Plugin { name: name.into(), root, version, description, source: "Claude Code".into(), path: None, commit, claude: Some(id.clone()), on: on.contains(id) });
    }
    out.sort_by_key(|p| !p.on);
    out
}

/// The ids of Claude Code's plugins that are on in Telar.
pub fn switched_on() -> Vec<String> {
    let text = std::fs::read_to_string(settings_file()).unwrap_or_default();
    SettingsFile::parse(&text).unwrap_or_default().plugins.enabled
}

/// Plugin names become part of command and tool names.
fn usable(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn settings_file() -> PathBuf {
    config_home().join("settings.toml")
}

/// Turns one of Claude Code's plugins on or off: its id in `[plugins] enabled` of the
/// user's settings.toml. A project's settings can't do this.
pub fn switch(id: &str, on: bool) -> Result<()> {
    let f = settings_file();
    let text = match std::fs::read_to_string(&f) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        t => t.with_context(|| format!("reading {}", f.display()))?,
    };
    let new = switched(&text, id, on).with_context(|| format!("nothing was changed in {}", f.display()))?;
    if new != text {
        std::fs::create_dir_all(config_home())?;
        if !text.is_empty() {
            std::fs::copy(&f, f.with_extension("toml.bak")).context("keeping a backup")?;
        }
        std::fs::write(&f, new).with_context(|| format!("writing {}", f.display()))?;
    }
    Ok(())
}

fn switched(text: &str, id: &str, on: bool) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = text.parse()?;
    if doc.get("plugins").is_none() {
        // Added as text: toml_edit would put it above a comment that ends the file.
        let gap = if text.is_empty() || text.ends_with('\n') { "" } else { "\n" };
        return Ok(if on { format!("{text}{gap}[plugins]\nenabled = [{}]\n", toml_edit::Value::from(id)) } else { text.into() });
    }
    let table = doc["plugins"].as_table_like_mut().context("plugins is not a table")?;
    let list = table.entry("enabled").or_insert(toml_edit::value(toml_edit::Array::new())).as_array_mut().context("plugins.enabled is not a list")?;
    let has = list.iter().any(|v| v.as_str() == Some(id));
    if on && !has {
        list.push(id);
    } else if !on && has {
        list.retain(|v| v.as_str() != Some(id));
    }
    let new = doc.to_string();
    SettingsFile::parse(&new)?;
    Ok(new)
}

fn read_record(folder: &Path) -> Option<Plugin> {
    let r: Value = serde_json::from_str(&std::fs::read_to_string(folder.join(RECORD)).ok()?).ok()?;
    let path = r["path"].as_str().map(String::from);
    let root = path.as_deref().map_or(folder.to_path_buf(), |p| folder.join(p));
    let (version, description) = manifest(&root);
    Some(Plugin { name: r["name"].as_str()?.into(), root, version, description, source: r["source"].as_str()?.into(), path, commit: r["commit"].as_str().unwrap_or("").into(), claude: None, on: true })
}

/// Version and description from `.claude-plugin/plugin.json`.
fn manifest(root: &Path) -> (String, String) {
    let m = json(&root.join(".claude-plugin/plugin.json")).unwrap_or_default();
    (m["version"].as_str().unwrap_or("").into(), m["description"].as_str().unwrap_or("").into())
}

/// `${CLAUDE_PLUGIN_ROOT}` (and `$CLAUDE_PLUGIN_ROOT`) in a hook command or server spec.
pub fn with_root(s: &str, root: &Path) -> String {
    let r = root.display().to_string();
    s.replace("${CLAUDE_PLUGIN_ROOT}", &r).replace("$CLAUDE_PLUGIN_ROOT", &r)
}

fn json(f: &Path) -> Option<Value> {
    serde_json::from_str(&std::fs::read_to_string(f).ok()?).ok()
}

/// The files and folders plugin.json lists under `key` (`commands`, `agents` or `skills`: one
/// path or several), which add to the default folder. Any outside the plugin are left out.
pub fn listed(root: &Path, key: &str) -> Vec<PathBuf> {
    let v = json(&root.join(".claude-plugin/plugin.json")).unwrap_or_default()[key].clone();
    let paths = v.as_array().map_or(vec![&v], |a| a.iter().collect());
    let Ok(real) = std::fs::canonicalize(root) else { return vec![] };
    paths.iter().filter_map(|p| std::fs::canonicalize(real.join(p.as_str()?)).ok()).filter(|p| p.starts_with(&real)).collect()
}

/// Files holding the plugin's hooks: `hooks/hooks.json`, and plugin.json's `hooks`
/// (inline, or a path to another file).
pub fn hook_files(root: &Path) -> Vec<PathBuf> {
    let manifest = root.join(".claude-plugin/plugin.json");
    let default = root.join("hooks/hooks.json");
    let extra = match json(&manifest).map(|m| m["hooks"].clone()) {
        Some(Value::String(p)) => root.join(p),
        Some(Value::Object(_)) => manifest,
        _ => return vec![default],
    };
    let same = std::fs::canonicalize(&extra).ok().is_some_and(|e| std::fs::canonicalize(&default).ok() == Some(e));
    if same { vec![default] } else { vec![default, extra] }
}

/// The plugin's MCP servers: `.mcp.json` (with or without an `mcpServers` key), and
/// plugin.json's `mcpServers` (inline, or a path to another file).
pub fn servers(p: &Plugin) -> Vec<crate::mcp::Config> {
    let manifest = p.root.join(".claude-plugin/plugin.json");
    let mut found: Vec<(PathBuf, Value)> = vec![];
    if let Some(v) = json(&p.root.join(".mcp.json")) {
        found.push((p.root.join(".mcp.json"), if v["mcpServers"].is_object() { v["mcpServers"].clone() } else { v }));
    }
    match json(&manifest).map(|m| m["mcpServers"].clone()) {
        Some(Value::String(f)) => {
            if let Some(v) = json(&p.root.join(&f)) {
                found.push((p.root.join(f), if v["mcpServers"].is_object() { v["mcpServers"].clone() } else { v }));
            }
        }
        Some(v @ Value::Object(_)) => found.push((manifest, v)),
        _ => {}
    }
    let mut out = std::collections::BTreeMap::new();
    for (file, map) in found {
        for (name, spec) in map.as_object().into_iter().flatten().filter(|(_, s)| s["disabled"] != true) {
            if let Ok(spec) = serde_json::from_str(&with_root(&spec.to_string(), &p.root)) {
                let name = format!("plugin_{}_{name}", p.name);
                out.insert(name.clone(), crate::mcp::Config { name, spec, source: file.clone() });
            }
        }
    }
    out.into_values().collect()
}

/// A plugin cloned into a staging folder, not installed yet. Dropping it deletes the clone.
pub struct Staged {
    pub plugin: Plugin,
    clone: PathBuf,
}

impl Drop for Staged {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.clone);
    }
}

fn git(args: &[&str]) -> Result<String> {
    let o = Command::new("git").args(args).output().context("git is needed to install plugins")?;
    if !o.status.success() {
        bail!("git {}: {}", args[0], String::from_utf8_lossy(&o.stderr).trim());
    }
    Ok(String::from_utf8_lossy(&o.stdout).trim().to_string())
}

/// Clones `source` (any URL or path git accepts) and reads the plugin in it.
pub fn fetch(source: &str, path: Option<&str>) -> Result<Staged> {
    if path.is_some_and(|p| p.split('/').any(|c| c == "..")) {
        bail!("--path must stay inside the repository");
    }
    std::fs::create_dir_all(dir())?;
    let clone = dir().join(format!(".staging-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos()));
    let staged = |plugin| Staged { plugin, clone: clone.clone() };
    let at = Path::new(source);
    if at.is_dir() && !at.join(".git").exists() && !at.join("HEAD").exists() {
        bail!("{source} is not a git repository: run `git init` there and commit the plugin first");
    }
    git(&["clone", "--depth", "1", "--quiet", "--", source, &clone.display().to_string()])?;
    let commit = git(&["-C", &clone.display().to_string(), "rev-parse", "--short", "HEAD"])?;
    let root = path.map_or(clone.clone(), |p| clone.join(p));
    let m: Value = std::fs::read_to_string(root.join(".claude-plugin/plugin.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    let fallback = path.unwrap_or(source).trim_end_matches('/').trim_end_matches(".git").rsplit(['/', ':']).next().unwrap_or("").to_string();
    let name = m["name"].as_str().map(String::from).unwrap_or(fallback);
    let (version, description) = manifest(&root);
    let s = staged(Plugin { name: name.clone(), root: root.clone(), version, description, source: source.into(), path: path.map(String::from), commit, claude: None, on: true });
    if !usable(&name) {
        bail!("{name:?} is not a usable plugin name");
    }
    let t = s.plugin.tree();
    if t.skills.is_empty() && t.commands.is_empty() && t.agents.is_empty() && t.hooks.is_empty() && servers(&s.plugin).is_empty() {
        // A marketplace repository lists its plugins instead of being one.
        let market: Value = std::fs::read_to_string(clone.join(".claude-plugin/marketplace.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let offered: Vec<String> = market["plugins"].as_array().into_iter().flatten().filter_map(|p| Some(format!("{} (--path {})", p["name"].as_str()?, p["source"].as_str()?.trim_start_matches("./")))).collect();
        if !offered.is_empty() {
            bail!("this repository is a marketplace; pick a plugin with --path:\n  {}", offered.join("\n  "));
        }
        bail!("no skills, commands, agents, hooks or MCP servers found{}", path.map(|p| format!(" in {p}")).unwrap_or_default());
    }
    Ok(s)
}

impl Plugin {
    /// What its files may link to: its own folder, and for one Telar installed the repository
    /// that is in.
    pub(crate) fn bounds(&self) -> &Path {
        let up = self.path.as_ref().filter(|_| self.claude.is_none()).map_or(0, |p| Path::new(p).components().filter(|c| matches!(c, std::path::Component::Normal(_))).count());
        self.root.ancestors().nth(up).unwrap_or(&self.root)
    }

    /// Everything the plugin holds, as if it were on.
    pub fn tree(&self) -> crate::tree::Tree {
        crate::tree::plugin_tree(&Plugin { on: true, ..self.clone() })
    }

    /// What its hooks and servers run, as the plugin wrote it.
    pub fn runs(&self) -> (Vec<String>, Vec<String>) {
        // Not with this folder in it, which may be a staging one.
        let raw = |c: &str| c.replace(&self.root.display().to_string(), "${CLAUDE_PLUGIN_ROOT}");
        let hooks = self.tree().hooks.iter().map(|h| format!("{}{}: {}", h.event, if h.matcher.is_empty() { String::new() } else { format!(" {}", h.matcher) }, raw(&h.command))).collect();
        let servers = servers(self).iter().map(|c| {
            let s = &c.spec;
            let what = s["url"].as_str().map(String::from).unwrap_or_else(|| {
                std::iter::once(s["command"].as_str().unwrap_or("")).chain(s["args"].as_array().into_iter().flatten().filter_map(|a| a.as_str())).collect::<Vec<_>>().join(" ")
            });
            format!("{}: {}", c.name, raw(&what))
        }).collect();
        (hooks, servers)
    }

    /// What the plugin adds, for the review before installing it or turning it on.
    pub fn review(&self) -> String {
        let p = self;
        let t = self.tree();
        let mut out = format!("Plugin {}{}{}\nfrom {} (commit {})\n", p.name, if p.version.is_empty() { String::new() } else { format!(" {}", p.version) }, if p.description.is_empty() { String::new() } else { format!(": {}", p.description) }, p.source, p.commit);
        let line = |d: &str| d.lines().next().unwrap_or("").chars().take(90).collect::<String>();
        let mut list = |title: &str, rows: Vec<String>| {
            if !rows.is_empty() {
                out.push_str(&format!("\n{title} ({}):\n  {}\n", rows.len(), rows.join("\n  ")));
            }
        };
        list("Skills", t.skills.iter().map(|s| format!("{}: {}", s.name, line(&s.description))).collect());
        list("Commands", t.commands.iter().map(|c| format!("/{}: {}", c.name, line(&c.description))).collect());
        list("Subagents", t.agents.iter().map(|a| format!("{}: {}", a.name, line(&a.description))).collect());
        let (hooks, servers) = self.runs();
        list("Hooks, which run these commands on your machine", hooks);
        list("MCP servers, which run on your machine or connect out", servers);
        out
    }
}

impl Staged {
    /// Moves the clone to `plugins/<name>`. An existing folder is replaced only with `force`.
    pub fn install(self, force: bool) -> Result<PathBuf> {
        let target = dir().join(&self.plugin.name);
        if target.exists() {
            if !force {
                bail!("{} exists; pass --force to replace it", target.display());
            }
            std::fs::remove_dir_all(&target)?;
        }
        std::fs::rename(&self.clone, &target)?;
        let p = &self.plugin;
        std::fs::write(target.join(RECORD), serde_json::to_string_pretty(&json!({"name": p.name, "source": p.source, "path": p.path, "commit": p.commit}))?)?;
        Ok(target)
    }
}

/// Deletes a plugin's folder, only if Telar installed it.
pub fn remove(name: &str) -> Result<()> {
    let folder = dir().join(name);
    if name.contains('/') || name.starts_with('.') || read_record(&folder).is_none() {
        bail!("no plugin {name:?} installed by Telar (see telar plugin status)");
    }
    std::fs::remove_dir_all(&folder)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_claude_code_plugin() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for (f, text) in [
            (".claude-plugin/plugin.json", r#"{"name": "demo", "version": "1.0.0", "description": "A demo"}"#),
            ("skills/greet/SKILL.md", "---\nname: greet\ndescription: Say hello\n---\nSay hello."),
            ("commands/hi.md", "---\ndescription: Hi\n---\nSay hi to $ARGUMENTS"),
            ("hooks/hooks.json", r#"{"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "bash ${CLAUDE_PLUGIN_ROOT}/start.sh"}]}]}}"#),
            (".mcp.json", r#"{"mcpServers": {"api": {"command": "${CLAUDE_PLUGIN_ROOT}/server", "args": ["--port", "1"]}}}"#),
            ("agents/README.md", "# Notes about agents, not an agent"),
            ("agents/helper.md", "---\nname: helper\ndescription: Helps\n---\nHelp."),
        ] {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), text).unwrap();
        }
        let p = Plugin { name: "demo".into(), root: root.into(), version: "1.0.0".into(), description: "A demo".into(), source: "x".into(), path: None, commit: "abc".into(), claude: None, on: true };
        let t = crate::tree::plugin_tree(&p);
        assert_eq!(t.skills[0].name, "demo:greet");
        assert_eq!(t.agents.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["demo:helper"]);
        assert_eq!(t.commands[0].name, "demo:hi");
        assert_eq!(t.hooks[0].command, format!("bash {}/start.sh", root.display()));
        let s = servers(&p);
        assert_eq!((s[0].name.as_str(), s[0].spec["command"].as_str().unwrap()), ("plugin_demo_api", format!("{}/server", root.display()).as_str()));

        // plugin.json may hold hooks and servers itself, as caveman's does.
        std::fs::write(root.join(".claude-plugin/plugin.json"), r#"{"name": "demo", "hooks": {"UserPromptSubmit": [{"hooks": [{"type": "command", "command": "node ${CLAUDE_PLUGIN_ROOT}/t.js"}]}]}, "mcpServers": {"db": {"url": "http://localhost:1/mcp"}}}"#).unwrap();
        let t = crate::tree::plugin_tree(&p);
        assert_eq!(t.hooks.iter().map(|h| h.event.as_str()).collect::<Vec<_>>(), ["SessionStart", "UserPromptSubmit"]);
        assert_eq!(servers(&p).iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["plugin_demo_api", "plugin_demo_db"]);
    }

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (f, text) in files {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), text).unwrap();
        }
    }

    #[test]
    fn claude_codes_plugins_load_as_it_enables_them_and_run_only_once_on() {
        let tmp = tempfile::tempdir().unwrap();
        let (claude, proj, cache) = (tmp.path().join("home/.claude"), tmp.path().join("proj"), tmp.path().join("cache"));
        for name in ["user", "here", "elsewhere", "disabled"] {
            write(&cache.join(name), &[
                (".claude-plugin/plugin.json", r#"{"version": "2.0"}"#),
                ("commands/go.md", "Go."),
                ("skills/s/SKILL.md", "---\ndescription: Does s\n---\nS."),
                ("agents/a.md", "---\ndescription: An agent\n---\nA."),
                ("hooks/hooks.json", r#"{"hooks": {"Stop": [{"hooks": [{"type": "command", "command": "true"}]}]}}"#),
                (".mcp.json", r#"{"mcpServers": {"m": {"command": "true"}}}"#),
            ]);
        }
        let at = |name: &str, project: Option<&Path>| json!([{"scope": if project.is_some() { "project" } else { "user" }, "projectPath": project, "installPath": cache.join(name), "gitCommitSha": "0123456789"}]);
        write(&claude, &[
            ("plugins/installed_plugins.json", &json!({"version": 2, "plugins": {"user@m": at("user", None), "here@m": at("here", Some(&proj)), "elsewhere@m": at("elsewhere", Some(&cache)), "disabled@m": at("disabled", None), "gone@m": at("gone", None)}}).to_string()),
            ("settings.json", r#"{"enabledPlugins": {"user@m": true, "elsewhere@m": true, "disabled@m": false, "gone@m": true}}"#),
        ]);
        write(&proj, &[(".claude/settings.json", r#"{"enabledPlugins": {"here@m": true}}"#)]);
        let names = |on: &[String], trusted| claude_plugins(&claude, on, &proj, trusted).iter().map(|p| format!("{} {}", p.name, p.on)).collect::<Vec<_>>();
        assert_eq!(names(&[], false), ["user false"], "a project's settings need trust");
        assert_eq!(names(&["user@m".into(), "disabled@m".into()], true), ["user true", "here false"]);

        let off = &claude_plugins(&claude, &[], &proj, false)[0];
        assert_eq!((off.version.as_str(), off.commit.as_str(), off.claude.as_deref()), ("2.0", "0123456", Some("user@m")));
        let t = crate::tree::plugin_tree(off);
        assert_eq!((t.commands[0].name.as_str(), t.skills[0].name.as_str(), t.skills[0].description.as_str()), ("user:go", "user:s", ""));
        assert!(t.agents.is_empty() && t.hooks.is_empty());
        let on = off.tree();
        assert_eq!((on.skills[0].description.as_str(), on.agents.len(), on.hooks.len()), ("Does s", 1, 1));
        let review = off.review();
        assert!(review.contains("from Claude Code (commit 0123456)") && review.contains("Stop: true") && review.contains("plugin_user_m: true"), "{review}");
    }

    #[cfg(unix)]
    #[test]
    fn plugin_json_lists_more_files_but_none_outside() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("p");
        let skill = |d: &str| format!("---\ndescription: {d}\n---\nx");
        write(tmp.path(), &[("outside/SKILL.md", &skill("no")), ("outside/c.md", "no")]);
        write(&root, &[
            (".claude-plugin/plugin.json", r#"{"commands": ["./extra/one.md", "more", "../outside/c.md", "leak.md"], "agents": "./people/ann.md", "skills": ["./", "packs", "../outside", "/etc"]}"#),
            ("SKILL.md", "---\nname: whole\ndescription: W\n---\nx"),
            ("packs/a/SKILL.md", &skill("A")),
            ("skills/b/SKILL.md", &skill("B")),
            ("commands/zero.md", "0"),
            ("extra/one.md", "1"),
            ("more/two.md", "${CLAUDE_PLUGIN_ROOT}/2"),
            ("people/ann.md", &skill("Ann")),
        ]);
        std::os::unix::fs::symlink(tmp.path().join("outside/c.md"), root.join("leak.md")).unwrap();
        // Also one inside a folder of a plugin that nobody reviewed in Telar.
        std::os::unix::fs::symlink(tmp.path().join("outside/c.md"), root.join("commands/leak.md")).unwrap();
        let p = Plugin { name: "p".into(), root: root.clone(), version: String::new(), description: String::new(), source: String::new(), path: None, commit: String::new(), claude: Some("p@m".into()), on: true };
        let t = crate::tree::plugin_tree(&p);
        assert_eq!(t.commands.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["p:one", "p:two", "p:zero"]);
        assert_eq!(t.commands[1].body, format!("{}/2", root.display()));
        assert_eq!(t.agents.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["p:ann"]);
        assert_eq!(t.skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["p:a", "p:b", "p:whole"]);
        // One Telar installed may link to the rest of its repository, not out of that.
        std::os::unix::fs::symlink("../../outside/c.md", root.join("commands/shared.md")).unwrap();
        for (path, more) in [(None, false), (Some("p".to_string()), true)] {
            let t = crate::tree::plugin_tree(&Plugin { claude: None, path, ..p.clone() });
            assert_eq!(t.commands.iter().any(|c| c.name == "p:shared"), more);
        }
    }

    #[test]
    fn the_switch_keeps_the_rest_of_the_settings() {
        let hand = "# mine\nmodel = \"a/b\" # good\n\n[plugins]\n# checked\nenabled = [\"x@m\"]\n";
        let on = switched(hand, "y@m", true).unwrap();
        assert_eq!(on, hand.replace("[\"x@m\"]", "[\"x@m\", \"y@m\"]"));
        assert_eq!(switched(&on, "y@m", true).unwrap(), on);
        assert_eq!(switched(&on, "y@m", false).unwrap(), hand);
        assert_eq!(switched("", "x@m", true).unwrap(), "[plugins]\nenabled = [\"x@m\"]\n");
        assert_eq!(switched("model = 1", "x@m", false).unwrap(), "model = 1");
        assert!(switched("model = ", "x@m", true).is_err());
    }
}
