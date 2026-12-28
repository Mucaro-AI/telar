//! Permission modes, allow/ask/deny rules, settings scopes and workspace trust.
//!
//! Precedence: deny rules > ask rules > allow rules > mode default. Deny wins in
//! every mode, including `full`. Project settings (`.telar/settings.toml`) load only
//! when the folder is trusted, because a cloned repo must not be able to allow-list
//! its own commands (GAPS 1.1).

use anyhow::{Context, Result, bail};
use globset::{GlobBuilder, GlobMatcher};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::session::{Decision, home};
use crate::shell::{self, Part, Script};
use crate::tree::{self, Own};

#[derive(Clone, Copy, Debug, PartialEq, clap::ValueEnum)]
pub enum Mode {
    /// Ask before edits and commands (default in the app).
    Ask,
    /// Edits are allowed; commands still ask (default for `telar run`).
    AcceptEdits,
    /// Read-only: no edits, no commands but reading git ones. Ends in a plan to approve.
    Plan,
    /// Edits are allowed; a critic model approves each command that would otherwise ask.
    Auto,
    /// Everything runs, except what deny rules block and ask rules ask about.
    Full,
}

impl Mode {
    /// The inverse of `name`: "ask", "accept-edits", "plan", "full".
    pub fn from_name(s: &str) -> Option<Self> {
        use clap::ValueEnum;
        Self::value_variants().iter().copied().find(|m| m.name() == s)
    }

    pub fn name(self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::AcceptEdits => "accept-edits",
            Mode::Plan => "plan",
            Mode::Auto => "auto",
            Mode::Full => "full",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Class {
    Read,
    Edit,
    Exec,
}

#[derive(Clone)]
pub struct Rule {
    pub text: String,
    /// From the managed policy: a hook can't settle its ask.
    pub managed: bool,
    tool: String,
    glob: Option<GlobMatcher>,
}

impl Rule {
    /// `bash(git push*)`, `write(.env*)`, `edit`, `bash`.
    pub fn parse(s: &str) -> Result<Self> {
        let s = s.trim();
        let (tool, pat) = match s.split_once('(') {
            Some((t, rest)) => (t, Some(rest.strip_suffix(')').with_context(|| format!("rule {s:?} is missing ')'"))?)),
            None => (s, None),
        };
        let glob = pat.map(|p| GlobBuilder::new(p).literal_separator(false).build().map(|g| g.compile_matcher())).transpose()?;
        Ok(Self { text: s.into(), managed: false, tool: tool.into(), glob })
    }

    fn names(&self, tool: &str) -> bool {
        match self.tool.strip_suffix('*') {
            Some(prefix) => tool.starts_with(prefix),
            None => self.tool == tool,
        }
    }

    fn matches(&self, tool: &str, arg: &str) -> bool {
        self.names(tool) && self.glob.as_ref().is_none_or(|g| g.is_match(arg))
    }

    /// What is between the parentheses.
    fn pattern(&self) -> &str {
        self.text.split_once('(').map_or("*", |(_, p)| p.strip_suffix(')').unwrap_or(p))
    }

    /// For an allow rule: covers a whole command line, whatever is in it. That takes a rule
    /// for every command, or one that is this very text (escaped, from `Agent::fill`).
    fn covers(&self, tool: &str, line: &str) -> bool {
        let p = self.pattern().trim();
        self.names(tool) && (p.trim_matches('*').is_empty() || p == line.trim() || p == globset::escape(line.trim()))
    }

    /// For an allow rule: covers one command of a line. `ls *` covers a plain `ls` too, and a
    /// command that writes its output to a file needs a rule written with a redirection.
    fn covers_part(&self, tool: &str, p: &Part) -> bool {
        [&p.text, &p.bare].iter().any(|t| self.matches(tool, t) || self.matches(tool, &format!("{t} ")))
            && (!p.writes || shell::read(self.pattern().trim_end_matches('*')).parts.iter().any(|p| p.writes))
    }

    /// `matches` for another name of the same file. An absolute name counts only for a rule
    /// written with one: `write(*/build/*)` is about folders in the project, not above it.
    fn matches_also(&self, tool: &str, also: &[String]) -> bool {
        also.iter().any(|a| (!a.starts_with('/') || self.text.contains("(/")) && self.matches(tool, a))
    }
}

/// One settings.toml (or managed.toml) as it is written.
#[derive(Default, Deserialize, Serialize)]
pub struct SettingsFile {
    pub model: Option<String>,
    pub small_model: Option<String>,
    pub fallback: Option<Vec<String>>,
    pub effort: Option<String>,
    /// Dollars after which a session stops, when the run doesn't say.
    pub max_cost: Option<f64>,
    #[serde(default)]
    pub permissions: RulesFile,
    #[serde(default)]
    pub sandbox: SandboxFile,
    #[serde(default)]
    pub plugins: PluginsFile,
    /// Managed policy only: the permission modes sessions may use.
    pub modes: Option<Vec<String>>,
    /// Rules for one project folder and what is in it: `[projects."/path".permissions]`.
    /// They are the user's own, so unlike the project's file they need no trust.
    #[serde(default)]
    pub projects: BTreeMap<String, ProjectFile>,
}

#[derive(Default, Deserialize, Serialize)]
pub struct ProjectFile {
    #[serde(default)]
    pub permissions: RulesFile,
}

#[derive(Default, Deserialize, Serialize)]
pub struct PluginsFile {
    /// Claude Code's plugins that are on in Telar, by id (`plugin.rs`). Read from the user's
    /// file only.
    #[serde(default)]
    pub enabled: Vec<String>,
}

#[derive(Default, Deserialize, Serialize)]
pub struct SandboxFile {
    pub enabled: Option<bool>,
    pub network: Option<bool>,
    pub writable: Option<Vec<String>>,
    pub readable: Option<Vec<String>>,
}

impl SettingsFile {
    /// Parses settings.toml and checks the values a session would refuse.
    pub fn parse(text: &str) -> Result<Self> {
        let s: Self = toml::from_str(text)?;
        if let Some(e) = &s.effort {
            check_effort(e)?;
        }
        if let Some(c) = s.max_cost.filter(|c| !c.is_finite() || *c < 0.0) {
            bail!("max_cost must be a positive number of dollars, got {c}");
        }
        for r in std::iter::once(&s.permissions).chain(s.projects.values().map(|p| &p.permissions)) {
            r.allow.iter().chain(&r.ask).chain(&r.deny).try_for_each(|r| Rule::parse(r).map(|_| ()))?;
        }
        Ok(s)
    }

    /// A project's settings, next to the user's: takes out the limits that would be wider than
    /// what the user has, and names them. Models are a choice, not a limit, and allow rules
    /// don't settle what the user's own ask and deny rules say.
    pub fn narrow(&mut self, user: &Self) -> Vec<&'static str> {
        let mut wider = vec![];
        let limit = |c: Option<f64>| c.filter(|c| *c > 0.0);
        if self.max_cost.is_some() && limit(self.max_cost) != stricter(limit(user.max_cost), self.max_cost) {
            self.max_cost = None;
            wider.push("max_cost");
        }
        let (mine, theirs) = (&mut self.sandbox, &user.sandbox);
        if mine.enabled == Some(false) && theirs.enabled == Some(true) {
            mine.enabled = None;
            wider.push("sandbox.enabled");
        }
        if mine.network == Some(true) && theirs.network != Some(true) {
            mine.network = None;
            wider.push("sandbox.network");
        }
        for (key, mine, theirs) in [("sandbox.writable", &mut mine.writable, &theirs.writable), ("sandbox.readable", &mut mine.readable, &theirs.readable)] {
            let has = folders(theirs.as_deref().unwrap_or_default());
            let within = |p: &PathBuf| has.iter().any(|h| p.starts_with(h)) && !p.components().any(|c| c == std::path::Component::ParentDir);
            if mine.as_ref().is_some_and(|m| !folders(m).iter().all(within)) {
                *mine = None;
                wider.push(key);
            }
        }
        wider
    }
}

/// The spend limit when a project (its settings or a recipe) names one as well: the lower.
pub fn stricter(user: Option<f64>, project: Option<f64>) -> Option<f64> {
    project.filter(|p| *p > 0.0 && user.is_none_or(|u| *p <= u)).or(user)
}

/// The sandbox's folders as it compares them with the real home and project paths.
fn folders(v: &[String]) -> Vec<PathBuf> {
    let path = |p: &String| match p.strip_prefix('~') {
        Some(r) if r.is_empty() || r.starts_with('/') => home().join(r.trim_start_matches('/')),
        _ => PathBuf::from(p),
    };
    v.iter().map(path).map(|p| std::fs::canonicalize(&p).unwrap_or(p)).collect()
}

/// The text of a settings file; None when there is none. One that can't be read is an error:
/// its deny rules would be gone without a word.
fn settings_text(f: &Path) -> Result<Option<String>> {
    use std::io::ErrorKind::{NotADirectory, NotFound};
    match std::fs::read_to_string(f) {
        Ok(t) => Ok(Some(t)),
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", f.display())),
    }
}

/// What settings.toml says beyond permission rules (a project scope overrides the user's,
/// except that it can't widen a limit: `SettingsFile::narrow`).
#[derive(Default, Clone, Debug)]
pub struct Settings {
    /// The main model.
    pub model: Option<String>,
    /// Context summaries, the goal reviewer and `model: haiku` subagents.
    pub small: Option<String>,
    /// Tried in order when the main model fails before answering.
    pub fallback: Vec<String>,
    /// Reasoning effort for the main conversation: low, medium or high.
    pub effort: Option<String>,
    /// Dollars after which a session stops. None: no limit.
    pub max_cost: Option<f64>,
    /// Run `bash` inside bubblewrap (`workspace::Sandbox`). None: no sandbox.
    pub sandbox: Option<crate::workspace::Sandbox>,
    /// Keys of the project's file that were ignored because they would widen the user's limits.
    pub ignored: Vec<&'static str>,
}

impl Settings {
    /// What to tell the user about `ignored`, in one line.
    pub fn note(&self) -> Option<String> {
        (!self.ignored.is_empty()).then(|| format!("This project's .telar/settings.toml may only make your limits stricter, so these of its settings were ignored: {}.", self.ignored.join(", ")))
    }
}

pub fn check_effort(e: &str) -> Result<()> {
    match e {
        "low" | "medium" | "high" => Ok(()),
        _ => anyhow::bail!("effort must be low, medium or high, got {e:?}"),
    }
}

#[derive(Default, Deserialize, Serialize)]
pub struct RulesFile {
    #[serde(default)]
    pub allow: Vec<String>,
    #[serde(default)]
    pub ask: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
}

#[derive(Clone)]
pub struct Perm {
    pub mode: Mode,
    allow: Vec<Rule>,
    ask: Vec<Rule>,
    deny: Vec<Rule>,
    /// `bash` runs in the sandbox: accept-edits and auto run it without asking.
    pub sandboxed: bool,
    /// The managed policy didn't parse: only reads run, with this reason.
    pub locked: Option<String>,
    /// The modes the managed policy allows; None: all.
    pub modes: Option<Vec<Mode>>,
}

/// Built-in rules every scope starts from.
const DEFAULT_DENY: &[&str] = &[
    "write(.git/*)", "edit(.git/*)", "write(.git)", "edit(.git)", "write(*/.git/*)", "edit(*/.git/*)", "write(*/.git)", "edit(*/.git)", "bash(*rm -rf /*)", "bash(*rm -rf ~*)",
];
/// The settings files name hooks, servers and rules that later run outside the sandbox.
const DEFAULT_ASK: &[&str] = &[
    "read(.env*)", "read(*/.env*)", "bash(git push*)", "write({.claude,.agents,.telar}/{settings,settings.local,hooks,mcp}.json)", "edit({.claude,.agents,.telar}/{settings,settings.local,hooks,mcp}.json)",
    "write(.telar/settings.toml)", "edit(.telar/settings.toml)", "write(.mcp.json)", "edit(.mcp.json)",
];

/// The rule an "Always allow" answer adds: the command's program for `bash`, the
/// host for `web_fetch`, the whole tool otherwise. Empty when no rule is narrow
/// enough: then "Always" only allows this once. For `bash` that is a line that runs
/// different programs, writes to a file or isn't understood, and a program that runs others.
pub fn suggest(tool: &str, arg: &str) -> String {
    match tool {
        "bash" => {
            let s = shell::read(arg);
            let mut programs: Vec<&str> = s.parts.iter().filter_map(|p| p.bare.split_whitespace().next()).collect();
            programs.dedup();
            match programs[..] {
                [p] if s.clear && !s.parts.iter().any(|p| p.writes) && !shell::runs_others(p) && p.chars().all(|c| c.is_alphanumeric() || "_-+./@:".contains(c)) => format!("bash({p} *)"),
                _ => String::new(),
            }
        }
        "web_fetch" => match arg.split('/').nth(2) {
            Some(h) if arg.starts_with("http") && !h.contains(['(', ')', '*']) => format!("web_fetch({}//{h}/*)", arg.split('/').next().unwrap_or("https:")),
            _ => "web_fetch".into(),
        },
        t => t.into(),
    }
}

impl Perm {
    pub fn new(mode: Mode) -> Self {
        let p = |v: &[&str]| v.iter().map(|s| Rule::parse(s).unwrap()).collect();
        Self { mode, allow: vec![], ask: p(DEFAULT_ASK), deny: p(DEFAULT_DENY), sandboxed: false, locked: None, modes: None }
    }

    /// Switches mode unless the managed policy forbids it; says whether it did.
    pub fn set_mode(&mut self, m: Mode) -> bool {
        let ok = self.allows(m);
        if ok {
            self.mode = m;
        }
        ok
    }

    /// Whether the managed policy lets a session use mode `m`.
    pub fn allows(&self, m: Mode) -> bool {
        self.modes.as_ref().is_none_or(|ms| ms.contains(&m))
    }

    /// Whether rules other than the built-in ones keep the agent from reading some files.
    pub fn guards_files(&self) -> bool {
        // A deny rule may say word for word what a built-in ask rule does.
        self.deny.iter().any(|r| r.names("read")) || self.ask.iter().any(|r| r.names("read") && !DEFAULT_ASK.contains(&r.text.as_str()))
    }

    pub fn add(&mut self, decision: Decision, rule: &str) -> Result<()> {
        let r = Rule::parse(rule)?;
        match decision {
            Decision::Allow => self.allow.push(r),
            Decision::Ask => self.ask.push(r),
            Decision::Deny => self.deny.push(r),
        }
        Ok(())
    }

    /// Decision plus the reason shown to the user and the model.
    pub fn check(&self, tool: &str, class: Class, arg: &str) -> (Decision, String) {
        self.check_any(tool, class, arg, &[])
    }

    /// `check` for an argument with other names (`Workspace::spellings`): a deny or ask rule
    /// for any of them holds, an allow rule has to match `arg` itself. The commands in a
    /// `bash` line count the same way: a deny or ask rule holds for any of them, also behind
    /// `sudo` and the like, and allow rules have to cover each one.
    pub fn check_any(&self, tool: &str, class: Class, arg: &str, also: &[String]) -> (Decision, String) {
        let from = |r: &Rule| if r.managed { "managed " } else { "" };
        if let (Some(why), false) = (&self.locked, class == Class::Read) {
            return (Decision::Deny, why.clone());
        }
        let line = (tool == "bash").then(|| shell::read(arg));
        let runs = |r: &Rule| line.iter().flat_map(|l| &l.parts).any(|p| [&p.text, &p.bare].into_iter().chain(&p.runs).any(|c| r.matches(tool, c)));
        let hit = |r: &&Rule| r.matches(tool, arg) || r.matches_also(tool, also) || runs(r);
        if let Some(r) = self.deny.iter().find(hit) {
            return (Decision::Deny, format!("{}deny rule {}", from(r), r.text));
        }
        // Before the ask rules: an approval, or a hook that settles asks, must not change
        // anything in plan mode either.
        if self.mode == Mode::Plan && class != Class::Read {
            return (Decision::Deny, "plan mode".into());
        }
        // Ask rules hold in every mode, except that `full` may read anything.
        if let Some(r) = self.ask.iter().find(hit) {
            if self.mode != Mode::Full || class != Class::Read {
                return (Decision::Ask, format!("{}ask rule {}", from(r), r.text));
            }
        }
        if let Some(rules) = self.allowed(tool, arg, line.as_ref()) {
            return (Decision::Allow, format!("allow rule {rules}"));
        }
        let d = match (self.mode, class) {
            (_, Class::Read) => Decision::Allow,
            (Mode::Full, _) => Decision::Allow,
            (Mode::AcceptEdits | Mode::Auto, Class::Edit) => Decision::Allow,
            // Only bash runs in the sandbox; web and MCP tools reach out from Telar itself.
            // `execute` scripts run there too; the MCP calls they make are checked one by one.
            (Mode::AcceptEdits | Mode::Auto, Class::Exec) if matches!(tool, "bash" | "execute") && self.sandboxed => return (Decision::Allow, "sandboxed".into()),
            _ => Decision::Ask,
        };
        (d, format!("{} mode", self.mode.name()))
    }

    /// The allow rules that cover a call; None when some of it isn't covered.
    fn allowed(&self, tool: &str, arg: &str, line: Option<&Script>) -> Option<String> {
        let Some(line) = line else { return self.allow.iter().find(|r| r.matches(tool, arg)).map(|r| r.text.clone()) };
        if let Some(r) = self.allow.iter().find(|r| r.covers(tool, arg)) {
            return Some(r.text.clone());
        }
        let parts = line.parts.iter().filter(|p| !p.shown);
        let mut rules = parts.map(|p| self.allow.iter().find(|r| r.covers_part(tool, p)).map(|r| r.text.as_str())).collect::<Option<Vec<_>>>()?;
        rules.dedup();
        (line.clear && !rules.is_empty()).then(|| rules.join(", "))
    }
}

pub fn config_home() -> PathBuf {
    if crate::off("user") {
        return crate::session::data_home().join("no-user-config"); // never created by a read
    }
    std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")).join("telar")
}

/// The managed policy: `TELAR_MANAGED`, else `/etc/telar/managed.toml`.
pub fn managed_file() -> PathBuf {
    std::env::var_os("TELAR_MANAGED").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/etc/telar/managed.toml"))
}

/// Applies the managed policy file, if there is one, to `perm`. Returns whether it forces
/// the sandbox on and its network off.
fn apply_managed(perm: &mut Perm, file: &Path) -> (bool, bool) {
    let text = match settings_text(file) {
        Ok(Some(t)) => t,
        Ok(None) => return (false, false),
        Err(e) => {
            perm.locked = Some(format!("the managed policy can't be read ({e:#}), so only reads are allowed"));
            return (false, false);
        }
    };
    let parsed = toml::from_str::<SettingsFile>(&text).map_err(anyhow::Error::from).and_then(|s| {
        let modes = s.modes.iter().flatten().map(|n| Mode::from_name(n).with_context(|| format!("unknown mode {n:?}"))).collect::<Result<Vec<_>>>()?;
        let rules = |v: &[String]| v.iter().map(|r| Rule::parse(r).map(|r| Rule { managed: true, ..r })).collect::<Result<Vec<_>>>();
        Ok((s.modes.is_some().then_some(modes), rules(&s.permissions.deny)?, rules(&s.permissions.ask)?, s.sandbox))
    });
    match parsed {
        Ok((modes, deny, ask, sb)) => {
            perm.deny.extend(deny);
            perm.ask.extend(ask);
            perm.modes = modes;
            (sb.enabled == Some(true), sb.network == Some(false))
        }
        Err(e) => {
            perm.locked = Some(format!("the managed policy {} is invalid ({e:#}), so only reads are allowed", file.display()));
            (false, false)
        }
    }
}

/// Loads the managed policy, user settings, then project settings if the folder is
/// trusted. The managed policy (PLAN §5) can only tighten: its deny and ask rules hold
/// in every mode and no hook can settle them, its allow rules are ignored, it can limit
/// the modes and force the sandbox on and its network off. If it can't be read or doesn't
/// parse, only reads run.
pub fn load_settings(perm: &mut Perm, project: &Path, trusted: bool) -> Result<Settings> {
    let mut m = Settings::default();
    let (mut sandbox, mut network, mut writable, mut readable) = (false, false, vec![], vec![]);
    let managed = managed_file();
    let (force_sandbox, force_offline) = apply_managed(perm, &managed);
    let mut files = vec![config_home().join("settings.toml")];
    if trusted {
        files.push(project.join(".telar/settings.toml"));
    }
    let mut user = None;
    for f in files {
        let text = settings_text(&f)?;
        let mut s = SettingsFile::parse(text.as_deref().unwrap_or_default()).with_context(|| format!("reading {}", f.display()))?;
        // The user's file comes first, so what is left in the project's can win over it.
        if let Some(user) = &user {
            m.ignored = s.narrow(user);
        }
        let here = s.projects.iter().filter(|(dir, _)| project.starts_with(dir)).map(|(_, p)| &p.permissions);
        for rules in std::iter::once(&s.permissions).chain(here) {
            for (decision, list) in [(Decision::Allow, &rules.allow), (Decision::Ask, &rules.ask), (Decision::Deny, &rules.deny)] {
                for r in list {
                    perm.add(decision, r)?;
                }
            }
        }
        m.model = s.model.clone().or(m.model);
        m.small = s.small_model.clone().or(m.small);
        m.fallback = s.fallback.clone().unwrap_or(m.fallback);
        m.effort = s.effort.clone().or(m.effort);
        m.max_cost = s.max_cost.or(m.max_cost).filter(|c| *c > 0.0); // 0 is no limit
        sandbox = s.sandbox.enabled.unwrap_or(sandbox);
        network = s.sandbox.network.unwrap_or(network);
        writable = s.sandbox.writable.clone().unwrap_or(writable);
        readable = s.sandbox.readable.clone().unwrap_or(readable);
        user.get_or_insert(s);
    }
    if sandbox || force_sandbox {
        m.sandbox = Some(crate::workspace::Sandbox { network: network && !force_offline, writable: folders(&writable), readable: folders(&readable), hidden: vec![] });
    }
    if !perm.set_mode(perm.mode) {
        bail!("{} mode is not allowed by the managed policy ({})", perm.mode.name(), managed.display());
    }
    Ok(m)
}

/// What is wrong with the settings, hook and MCP files a session in `project` reads, one line
/// each. None of it stops a session, but a guard hook that is off over a missing comma, or a
/// spend limit that is off over a typo, must not go unnoticed.
pub fn problems(project: &Path, trusted: bool) -> Vec<String> {
    let config = config_home();
    let mut json = vec![config.join("mcp.json")];
    let mut toml = vec![(config.join("settings.toml"), true)];
    let mut dirs = vec![config];
    if !crate::off("user") {
        dirs.push(home().join(".claude"));
    }
    if trusted {
        dirs.extend([".claude", ".agents", ".telar"].map(|d| project.join(d)));
        json.extend([".mcp.json", ".telar/mcp.json"].map(|f| project.join(f)));
        toml.push((project.join(".telar/settings.toml"), false));
    }
    json.extend(dirs.iter().flat_map(|d| ["settings.json", "settings.local.json", "hooks.json"].map(|f| d.join(f))));
    // In the home folder, the user's files are the project's too.
    let mut seen = std::collections::BTreeSet::new();
    let mut read = |f: PathBuf| seen.insert(f.clone()).then(|| std::fs::read_to_string(&f).ok().filter(|t| !t.trim().is_empty())).flatten().map(|t| (f, t));
    let mut out = vec![];
    for (f, text) in json.into_iter().filter_map(&mut read) {
        if let Err(e) = serde_json::from_str::<serde::de::IgnoredAny>(&text) {
            out.push(format!("{} is not valid JSON, so nothing in it is used: {e}", f.display()));
        }
    }
    // An unset key serializes as null, so all there are is in this.
    let all = serde_json::to_value(SettingsFile::default()).unwrap_or_default();
    let all = all.as_object().cloned().unwrap_or_default();
    for (f, users) in toml {
        let Some((f, text)) = read(f) else { continue };
        // One that doesn't parse is an error of its own (`load_settings`).
        let Ok(t) = text.parse::<toml::Table>() else { continue };
        let mut check = |at: &str, t: Option<&toml::Table>, known: Vec<&String>| {
            for k in t.into_iter().flat_map(|t| t.keys()).filter(|k| !known.contains(k)) {
                let known: Vec<&str> = known.iter().map(|k| k.as_str()).collect();
                out.push(format!("{}: the setting {at}{k} does nothing here (those that do: {})", f.display(), known.join(", ")));
            }
        };
        // `modes` counts only in the managed policy, `plugins` only in the user's file.
        check("", Some(&t), all.keys().filter(|k| *k != "modes" && (users || *k != "plugins")).collect());
        for part in ["permissions", "sandbox", "plugins"].into_iter().filter(|p| users || *p != "plugins") {
            check(&format!("{part}."), t.get(part).and_then(|v| v.as_table()), all[part].as_object().into_iter().flat_map(|o| o.keys()).collect());
        }
        let part = "permissions".to_string();
        for (dir, t) in t.get("projects").and_then(|v| v.as_table()).into_iter().flatten() {
            check(&format!("projects.{dir:?}."), t.as_table(), vec![&part]);
            check(&format!("projects.{dir:?}.{part}."), t.get(&part).and_then(|v| v.as_table()), all[&part].as_object().into_iter().flat_map(|o| o.keys()).collect());
        }
    }
    out
}

/// The managed policy as written, for showing what it fixes: None without one, an error
/// when it can't be used (and so only reads run).
pub fn managed() -> Option<Result<SettingsFile>> {
    let file = managed_file();
    let text = match settings_text(&file) {
        Ok(None) => return None,
        t => t.ok().flatten().unwrap_or_default(), // `apply_managed` says why it can't be read
    };
    let mut p = Perm::new(Mode::Plan);
    apply_managed(&mut p, &file);
    Some(match p.locked {
        Some(why) => Err(anyhow::anyhow!(why)),
        None => toml::from_str(&text).map_err(Into::into),
    })
}

// ---------------------------------------------------------------- trust

fn trust_file() -> PathBuf {
    config_home().join("trusted.txt")
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Trust {
    No,
    /// The folder is trusted, but what its own files turn on isn't what was reviewed, or
    /// nobody was ever shown it: a new project in a trusted folder.
    Changed,
    Yes,
}

/// Trusted if the folder or any parent is listed in `~/.config/telar/trusted.txt`, as long
/// as what the project's own files turn on (`tree::own`) is still what was reviewed. A folder
/// without a record gets it now if it is listed itself (trusted before there were records) or
/// turns nothing on. Otherwise the user trusted a parent, and has not seen what this one runs.
pub fn trust(dir: &Path) -> Trust {
    let by = trusted_by(dir);
    if by.is_empty() {
        return Trust::No;
    }
    let own = tree::own(dir);
    match reviewed(dir) {
        Some(seen) if seen == marks(&own) => Trust::Yes,
        Some(_) => Trust::Changed,
        None if !own.is_empty() && by.iter().all(|t| t != dir) => Trust::Changed,
        None => {
            // A config folder that can't be written to is no reason to turn everything off.
            let _ = record(dir, &own);
            Trust::Yes
        }
    }
}

pub fn is_trusted(dir: &Path) -> bool {
    trust(dir) == Trust::Yes
}

/// Whether what a trusted project's worktree `copy` turns on was all reviewed in `dir`. Files
/// git doesn't track are missing there, so less is fine.
pub fn trusts_copy(dir: &Path, copy: &Path) -> bool {
    let seen = reviewed(dir).unwrap_or_else(|| marks(&tree::own(dir)));
    dir == copy || marks(&tree::own(copy)).keys().all(|m| seen.contains_key(m)) || is_trusted(copy)
}

/// For a folder that is trusted but not reviewed as it is: what to tell the user, in one line.
pub fn changed_note(dir: &Path) -> Option<String> {
    let d = dir.display();
    (trust(dir) == Trust::Changed).then(|| format!("You haven't reviewed the hooks, MCP servers and settings of {d} as they are now, so they are off. Check them, then run `telar trust {d}` to turn them on."))
}

/// What was reviewed in a folder: the marks of `tree::own`, with what each one was.
pub type Marks = BTreeMap<String, String>;

fn marks(own: &[Own]) -> Marks {
    own.iter().map(|o| (o.mark.clone(), format!("{} {}", o.kind, o.name))).collect()
}

/// One file for each project, beside `trusted.txt`: that one lists parents too, and versions
/// of Telar without records read it.
fn record_file(dir: &Path) -> PathBuf {
    use sha2::Digest;
    let name: String = sha2::Sha256::digest(dir.as_os_str().as_encoded_bytes()).iter().take(16).map(|b| format!("{b:02x}")).collect();
    config_home().join("reviewed").join(name + ".json")
}

/// None when the folder has no record. One that can't be read counts as nothing reviewed.
pub fn reviewed(dir: &Path) -> Option<Marks> {
    match std::fs::read(record_file(dir)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        t => Some(t.ok().and_then(|t| serde_json::from_slice(&t).ok()).unwrap_or_default()),
    }
}

fn record(dir: &Path, own: &[Own]) -> Result<()> {
    let f = record_file(dir);
    std::fs::create_dir_all(f.parent().unwrap())?;
    // Whole or not at all: half a record would ask again for nothing.
    let tmp = f.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&tmp, serde_json::to_string_pretty(&marks(own))?)?;
    std::fs::rename(&tmp, &f).with_context(|| format!("writing {}", f.display()))
}

/// The trusted folders that cover `dir`: itself, or parents.
pub fn trusted_by(dir: &Path) -> Vec<PathBuf> {
    let Ok(text) = std::fs::read_to_string(trust_file()) else { return vec![] };
    text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).map(PathBuf::from).filter(|t| dir.starts_with(t)).collect()
}

/// Trusts a folder with what was seen in it (`tree::own`), or with None withdraws the trust.
pub fn set_trust(dir: &Path, seen: Option<&[Own]>) -> Result<()> {
    let dir = std::fs::canonicalize(dir)?;
    let f = trust_file();
    let mut lines: Vec<String> = std::fs::read_to_string(&f).unwrap_or_default().lines().map(String::from).collect();
    lines.retain(|l| Path::new(l.trim()) != dir);
    if let Some(own) = seen {
        if dir == home() || dir == Path::new("/") {
            bail!("refusing to trust {} as a whole; trust a project folder instead", dir.display());
        }
        record(&dir, own)?;
        lines.push(dir.display().to_string());
    }
    std::fs::create_dir_all(f.parent().unwrap())?;
    std::fs::write(&f, lines.join("\n") + "\n")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_managed_policy_only_tightens_and_locks_when_broken() {
        let d = tempfile::tempdir().unwrap();
        let f = d.path().join("managed.toml");
        std::fs::write(&f, "modes = [\"ask\", \"plan\"]\n[permissions]\nallow = [\"bash\"]\ndeny = [\"bash(curl *)\"]\nask = [\"write(*.lock)\"]\n[sandbox]\nenabled = true\nnetwork = false\n").unwrap();
        let mut p = Perm::new(Mode::Ask);
        assert_eq!(apply_managed(&mut p, &f), (true, true));
        p.add(Decision::Allow, "bash(curl *)").unwrap();
        assert_eq!(p.check("bash", Class::Exec, "curl x").1, "managed deny rule bash(curl *)");
        // Its allow rules are ignored: bash still asks.
        assert_eq!(p.check("bash", Class::Exec, "ls").0, Decision::Ask);
        assert_eq!(p.check("write", Class::Edit, "Cargo.lock").1, "managed ask rule write(*.lock)");
        assert!(!p.set_mode(Mode::Full) && p.mode == Mode::Ask);
        assert!(p.set_mode(Mode::Plan));

        std::fs::write(&f, "modes = [\"sideways\"]").unwrap();
        let mut p = Perm::new(Mode::Full);
        apply_managed(&mut p, &f);
        assert_eq!(p.check("read", Class::Read, "a.rs").0, Decision::Allow);
        let (d, why) = p.check("bash", Class::Exec, "ls");
        assert!(d == Decision::Deny && why.contains("invalid") && why.contains("sideways"), "{why}");
        // Nor may one that is there but can't be read count as no policy.
        std::fs::write(&f, b"deny = [\"caf\xe9\"]").unwrap();
        for file in [f.as_path(), f.parent().unwrap()] {
            let mut p = Perm::new(Mode::Full);
            apply_managed(&mut p, file);
            assert!(p.check("bash", Class::Exec, "ls").1.contains("can't be read"), "{}", file.display());
        }
        let mut p = Perm::new(Mode::Full);
        apply_managed(&mut p, &f.with_file_name("none.toml"));
        assert_eq!(p.check("bash", Class::Exec, "ls").0, Decision::Allow);
    }

    #[test]
    fn settings_values_a_session_would_refuse_are_named() {
        let s = SettingsFile::parse("max_cost = 2\n[projects.\"/p/app\".permissions]\nallow = [\"bash(cargo *)\"]\n").unwrap();
        assert_eq!((s.max_cost, s.projects["/p/app"].permissions.allow[0].as_str()), (Some(2.0), "bash(cargo *)"));
        for (bad, says) in [("effort = \"max\"", "effort"), ("max_cost = -1.0", "max_cost"), ("[permissions]\ndeny = [\"bash(x\"]", "missing ')'"), ("model = 3", "string")] {
            let e = format!("{:#}", SettingsFile::parse(bad).err().unwrap());
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn sandboxed_bash_runs_without_asking_in_accept_edits_and_auto_only() {
        let mut p = Perm::new(Mode::AcceptEdits);
        p.sandboxed = true;
        assert_eq!(p.check("bash", Class::Exec, "cargo test"), (Decision::Allow, "sandboxed".into()));
        assert_eq!(p.check("web_fetch", Class::Exec, "https://x.dev").0, Decision::Ask);
        assert_eq!(p.check("bash", Class::Exec, "git push origin").0, Decision::Ask, "ask rules still hold");
        p.mode = Mode::Auto;
        assert_eq!(p.check("bash", Class::Exec, "ls").0, Decision::Allow);
        assert_eq!(p.check("edit", Class::Edit, "a.rs").0, Decision::Allow);
        p.mode = Mode::Ask;
        assert_eq!(p.check("bash", Class::Exec, "ls").0, Decision::Ask);
        p.sandboxed = false;
        p.mode = Mode::Auto;
        assert_eq!(p.check("bash", Class::Exec, "ls"), (Decision::Ask, "auto mode".into()));
    }

    /// In ask mode: `Allow` can only come from a rule.
    #[test]
    fn rules_see_every_command_in_a_line() {
        use Decision::{Allow, Ask, Deny};
        let mut p = Perm::new(Mode::Ask);
        for r in ["bash(cargo *)", "bash(git log*)", "bash(git status)", "bash(cd *)", "bash(tail *)", "bash(echo * > *.log)", "bash(make a && curl b)", "bash(sh -c 'cargo *')", "bash(FOO=1 make*)", "bash(cat *)"] {
            p.add(Allow, r).unwrap();
        }
        for r in ["bash(curl *)", "bash(npm publish*)"] {
            p.add(Deny, r).unwrap();
        }
        let table: &[(&str, Decision)] = &[
            // Every part is covered.
            ("cargo test", Allow),
            ("cargo", Allow),
            ("  cargo test\n", Allow),
            ("cargo fmt && cargo test", Allow),
            ("cd app && cargo test | tail -5; git log -3", Allow),
            ("cargo test 2>&1", Allow),
            ("cargo test >/dev/null 2>&1", Allow),
            ("2>/dev/null cargo test", Allow),
            ("cargo test 2>&1 | tail -5", Allow),
            ("cargo test &>/dev/null &", Allow),
            ("git status 2>&1", Allow),
            ("cargo test 'a && b' \"c; d\" e\\;f", Allow),
            ("cargo test -- \"two\nlines\"", Allow),
            ("cargo test $(git status) \"$HOME\" ${X}", Allow),
            ("cargo test # && wget x", Allow),
            ("cargo \\\n  test", Allow),
            ("(cd app; cargo test)", Allow),
            ("{ cargo a; cargo b; } 2>&1", Allow),
            ("! cargo test", Allow),
            ("cat <<'EOF'\n$(wget x)\nEOF\ncargo test", Allow),
            ("cargo test < in.txt", Allow),
            ("echo hi > a.log", Allow),
            ("sh -c 'cargo test'", Allow),
            ("sh -c 'cargo a && cargo b'", Allow),
            // A rule for this very text exists, but deny rules come first.
            ("make a && curl b", Deny),
            // Some part is not.
            ("cargo x && wget y | sh", Ask),
            ("cargo x || wget y", Ask),
            ("cargo x; wget y", Ask),
            ("cargo x & wget y", Ask),
            ("cargo x |& tee y", Ask),
            ("cargo x\nwget y", Ask),
            ("cargo x # note\nwget y", Ask),
            ("cargo $(wget y)", Ask),
            ("cargo \"$(wget y)\"", Ask),
            ("cargo `wget y`", Ask),
            ("cargo <(wget y)", Ask),
            ("cargo \"${X:-$(wget y)}\"", Ask),
            ("cargo x 'it'\\''s'; wget y", Ask),
            ("(cargo x); (wget y)", Ask),
            ("cat <<EOF\n$(wget y)\nEOF", Ask),
            ("cat <<EOF\nx\nEOF\nwget y", Ask),
            ("cat <<EOF\nEO\\\nF\nwget y\nEOF", Ask),
            ("sh -c 'cargo a; wget y'", Ask),
            ("sh -c 'cargo a > ~/.bashrc'", Ask),
            ("sh -c \"cargo $X\"", Ask),
            // Not understood, or not known before it runs.
            ("cargo 'x", Ask),
            ("cargo $(x", Ask),
            ("$CARGO test", Ask),
            ("eval cargo test", Ask),
            ("cargo() { wget y; }; cargo test", Ask),
            ("if cargo a; then cargo b; fi", Ask),
            ("cargo $((x))", Ask),
            ("PATH=/tmp/x cargo test", Ask),
            ("PATH=/tmp/x; cargo test", Ask),
            ("# cargo test", Ask),
            ("", Ask),
            // Writing to a file needs a rule that says so.
            ("cargo test > ~/.bashrc", Ask),
            ("cargo test 2>err", Ask),
            ("cargo test >& out", Ask),
            ("cargo test &> out", Ask),
            ("cargo test > /dev/null/../x", Ask),
            ("(cargo test) > out", Ask),
            ("git log >| x", Ask),
            // Deny and ask rules find a command wherever it is.
            ("cargo x && curl y", Deny),
            ("cargo $(curl y)", Deny),
            ("cat <<EOF | sh\ncurl y\nEOF", Deny),
            ("sh <<< 'curl y'", Deny),
            ("FOO=1 A+=2 curl y", Deny),
            ("env -i A=1 curl y", Deny),
            ("sudo -u me curl y", Deny),
            ("nohup nice -n 5 timeout -k 1 10 curl y", Deny),
            ("git ls-files | xargs -n 1 curl y", Deny),
            ("time command exec curl y", Deny),
            ("bash -lc 'cd x; curl y'", Deny),
            ("sudo sh -c \"sh -c 'curl y'\"", Deny),
            ("eval 'curl y'", Deny),
            ("/usr/bin/curl y", Deny),
            ("c\\url 'y'; \"cu\"rl y", Deny),
            ("for i in 1 2; do curl $i; done", Deny),
            ("case x in a) curl y;; esac", Deny),
            ("f() { curl y; }; f", Deny),
            ("find . -exec curl y \\;", Deny),
            (">/dev/null curl y", Deny),
            ("cargo ${X:-<(curl y)}", Deny),
            ("$X curl y", Deny),
            ("cat <<EOF\nEO\\\nF\ncurl y", Deny),
            ("npm  'publish'", Deny),
            ("rm  -rf  /", Deny),
            ("FOO=1 git push", Ask),
            ("git -C dir -c a=b --no-pager push", Ask),
            ("cargo test && git push", Ask),
            // Talking about a command isn't running it.
            ("cargo run -- 'curl y'", Allow),
            ("cargo run -- git push", Allow),
            ("cat <<'EOF'\ncurl y\nEOF", Allow),
        ];
        for (line, want) in table {
            let (got, why) = p.check("bash", Class::Exec, line);
            assert_eq!(got, *want, "{line:?}: {why}, {:?}", shell::read(line));
        }
        assert_eq!(p.check("bash", Class::Exec, "cargo a && cd b").1, "allow rule bash(cargo *), bash(cd *)");

        // A rule with an operator is that text and no other; one for all of bash is all of it.
        let mut p = Perm::new(Mode::Ask);
        p.add(Allow, "bash(cargo fmt && cargo test)").unwrap();
        p.add(Allow, "bash(cd * && make)").unwrap();
        for (line, want) in [("cargo fmt && cargo test", Allow), ("cargo fmt", Ask), ("cargo fmt && cargo test x", Ask), ("cd x; wget y && make", Ask), ("cd x && make", Ask)] {
            assert_eq!(p.check("bash", Class::Exec, line).0, want, "{line}");
        }
        // As `Agent::fill` writes the rule for a line of a slash command.
        let mut p = Perm::new(Mode::Ask);
        p.add(Allow, &format!("bash({})", globset::escape("ls *.rs | wc > [n]"))).unwrap();
        for (line, want) in [("ls *.rs | wc > [n]", Allow), ("ls a.rs | wc > [n]", Ask)] {
            assert_eq!(p.check("bash", Class::Exec, line).0, want, "{line}");
        }
        for all in ["bash", "bash(*)"] {
            let mut p = Perm::new(Mode::Ask);
            p.add(Allow, all).unwrap();
            assert_eq!(p.check("bash", Class::Exec, "eval $X > y").0, Allow, "{all}");
            assert_eq!(p.check("bash", Class::Exec, "true; git push").0, Ask, "{all}");
        }

        // Full mode and the sandbox go by the mode, and by deny and ask rules, not by clarity.
        for mode in [Mode::Full, Mode::AcceptEdits] {
            let mut p = Perm { sandboxed: true, ..Perm::new(mode) };
            p.add(Deny, "bash(curl *)").unwrap();
            for (line, want) in [("$X y > z", Allow), ("make && git push", Ask), ("make; env curl y", Deny)] {
                assert_eq!(p.check("bash", Class::Exec, line).0, want, "{line}");
            }
        }
    }

    #[test]
    fn precedence_and_modes() {
        let mut p = Perm::new(Mode::AcceptEdits);
        p.add(Decision::Allow, "bash(cargo test*)").unwrap();
        p.add(Decision::Deny, "bash(cargo test --release*)").unwrap();
        assert_eq!(p.check("read", Class::Read, "src/a.rs").0, Decision::Allow);
        assert_eq!(p.check("edit", Class::Edit, "src/a.rs").0, Decision::Allow);
        assert_eq!(p.check("bash", Class::Exec, "cargo test -q").0, Decision::Allow);
        assert_eq!(p.check("bash", Class::Exec, "cargo test --release").0, Decision::Deny);
        assert_eq!(p.check("bash", Class::Exec, "ls").0, Decision::Ask);
        assert_eq!(p.check("write", Class::Edit, ".git/config").0, Decision::Deny);
        assert_eq!(p.check("read", Class::Read, ".env.local").0, Decision::Ask);

        p.mode = Mode::Plan;
        assert_eq!(p.check("edit", Class::Edit, "src/a.rs").0, Decision::Deny);
        assert_eq!(p.check("bash", Class::Exec, "cargo test -q").0, Decision::Deny, "plan mode is read-only even with allow rules");
        assert_eq!(p.check("bash", Class::Exec, "git push origin").0, Decision::Deny, "and an ask rule doesn't open it up");
        assert_eq!(p.check("read", Class::Read, ".env").0, Decision::Ask);

        p.mode = Mode::Full;
        assert_eq!(p.check("bash", Class::Exec, "ls").0, Decision::Allow);
        assert_eq!(p.check("bash", Class::Exec, "git push origin").0, Decision::Ask);
        assert_eq!(p.check("bash", Class::Exec, "cargo test --release").0, Decision::Deny, "deny wins in full mode");
    }
}

#[cfg(test)]
mod suggest_tests {
    #[test]
    fn always_rules_are_narrow() {
        assert_eq!(super::suggest("bash", "cargo test --release"), "bash(cargo *)");
        assert_eq!(super::suggest("bash", "*weird"), "");
        for once in ["cargo test && curl x", "cargo test > log", "cargo test $(curl x)", "FOO=1 cargo test", "env cargo test", "timeout 5 cargo test", "sh -c 'cargo test'", "find . -name x", "$X test", "eval cargo test", "# cargo", ""] {
            assert_eq!(super::suggest("bash", once), "", "{once}");
        }
        for same in ["cargo fmt && cargo test 2>&1", "cargo test -p 'a b' \"$X\"", "cargo"] {
            let (rule, mut p) = (super::suggest("bash", same), super::Perm::new(super::Mode::Ask));
            assert_eq!(rule, "bash(cargo *)", "{same}");
            p.add(super::Decision::Allow, &rule).unwrap();
            assert_eq!(p.check("bash", super::Class::Exec, same).0, super::Decision::Allow, "{same}: the rule covers what it was made for");
        }
        assert_eq!(super::suggest("web_fetch", "https://docs.rs/tokio/latest"), "web_fetch(https://docs.rs/*)");
        assert_eq!(super::suggest("edit", "src/a.rs"), "edit");
    }

    #[test]
    fn a_project_only_narrows_what_the_user_set() {
        use super::{SettingsFile, stricter};
        let d = tempfile::tempdir().unwrap();
        let base = d.path().canonicalize().unwrap();
        std::fs::create_dir_all(base.join("mine/part")).unwrap();
        let b = base.display();
        let sandbox = |s: &str| format!("[sandbox]\n{s}\n");
        let user = SettingsFile::parse(&format!("max_cost = 2\n{}", sandbox(&format!("enabled = true\nwritable = [\"{b}/mine\"]")))).unwrap();
        let none = SettingsFile::default();
        for (user, text, wider) in [
            (&user, "max_cost = 1\n".to_string(), &[][..]),
            (&user, "max_cost = 3\n".into(), &["max_cost"]),
            (&user, "max_cost = 0\n".into(), &["max_cost"]),
            (&none, "max_cost = 3\n".into(), &[]),
            (&none, "max_cost = 0\n".into(), &[]),
            (&user, sandbox("enabled = false\nnetwork = true"), &["sandbox.enabled", "sandbox.network"]),
            (&none, sandbox("enabled = true\nnetwork = false"), &[]),
            (&user, sandbox(&format!("writable = [\"{b}/mine/part\"]\nreadable = []")), &[]),
            (&user, sandbox(&format!("writable = [\"{b}/mine/part\", \"{b}\"]")), &["sandbox.writable"]),
            (&user, sandbox(&format!("writable = [\"{b}/mine/new/../../x\"]\nreadable = [\"~\"]")), &["sandbox.writable", "sandbox.readable"]),
        ] {
            let mut p = SettingsFile::parse(&text).unwrap();
            assert_eq!(p.narrow(user), wider, "{text}");
            assert!(p.narrow(user).is_empty(), "{text}");
        }
        assert_eq!([(Some(2.0), Some(5.0)), (Some(2.0), Some(1.0)), (None, Some(5.0)), (Some(2.0), None)].map(|(u, p)| stricter(u, p)), [Some(2.0), Some(1.0), Some(5.0), Some(2.0)]);
    }
}
