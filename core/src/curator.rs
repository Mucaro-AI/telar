//! What the curator notices about skills: a proposed one that repeats an installed one,
//! installed ones that no session has loaded for a while, and pairs that say nearly the same.
//! A skill's description is in every request, so one that isn't used still costs tokens.
//!
//! These are suggestions. Only `archive` moves anything, on the user's word, and `restore`
//! brings it back. Both touch Telar's own skill folders and nothing else: what is in
//! `.claude` or in a plugin belongs to another program.

use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::session::{data_home, Ev};
use crate::tree::{Skill, Tree};

/// How long a skill goes without use before `check` names it.
pub const DAYS: u32 = 60;

/// From this overlap on, two skills count as alike. Tried on short skills an agent wrote (the
/// same one worded twice: 0.59 to 0.70, two about the same tool: up to 0.46) and on 63 installed
/// ones, where 1 of 1953 pairs reaches it: two versions of the same guide.
// ponytail: counts shared words, so a copy in other words or another language gets by, and
// long skills filled in from one template look alike. Embeddings if that turns out to matter.
const ALIKE: f64 = 0.55;

/// The words that say what a text is about, each once.
fn words(text: &str) -> HashSet<String> {
    const COMMON: &str = " the and for with that this from when use uses used using you your are not can its into any all but have has how what which will then them they than only also one make should ";
    text.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 2 && !COMMON.contains(&format!(" {w} "))).map(String::from).collect()
}

/// The share of their words that two texts have in common, from 0 to 1.
fn overlap(a: &HashSet<String>, b: &HashSet<String>) -> f64 {
    2.0 * a.intersection(b).count() as f64 / (a.len() + b.len()).max(1) as f64
}

fn words_of(s: &Skill) -> HashSet<String> {
    let text = crate::tree::skill_text(s, None).unwrap_or_default();
    // Its first line names the folder.
    words(&format!("{} {}", s.description, text.split_once('\n').map_or("", |t| t.1)))
}

/// An installed skill that a proposed one repeats.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Like {
    pub name: String,
    pub path: PathBuf,
    /// It has the same name, whatever it says.
    pub same_name: bool,
    /// It is in a folder of Telar's, where accepting a proposal of its name replaces it.
    pub own: bool,
}

/// The skill in `tree` that one called `name` repeats: the one of that name, else the most
/// similar one that the agent can load.
pub fn like(tree: &Tree, project: &Path, name: &str, text: &str) -> Option<Like> {
    let found = |s: &Skill, same_name| Like { name: s.name.clone(), path: s.dir.clone(), same_name, own: base(&s.dir, project).is_some() };
    if let Some(s) = tree.skill(name) {
        return Some(found(s, true));
    }
    let new = words(text);
    let scored = tree.skills.iter().filter(|s| !s.description.is_empty()).map(|s| (overlap(&new, &words_of(s)), s));
    scored.filter(|(n, _)| *n >= ALIKE).max_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, s)| found(s, false))
}

/// The folder of Telar's (`~/.config/telar`, or the project's `.telar`) whose `skills` holds `dir`.
fn base(dir: &Path, project: &Path) -> Option<PathBuf> {
    [crate::perm::config_home(), project.join(".telar")].into_iter().find(|b| dir.parent() == Some(&b.join("skills")))
}

fn is_link(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_symlink())
}

/// Whether `dir` is a real folder in a real folder of Telar's. Behind a link are files that
/// something else looks after, such as a dotfile manager.
fn movable(dir: &Path, project: &Path) -> bool {
    base(dir, project).is_some_and(|b| ![&b, &b.join("skills"), dir].iter().any(|p| is_link(p)))
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Installed {
    pub name: String,
    pub path: PathBuf,
    /// `archive` can move it.
    pub movable: bool,
}

#[derive(Serialize, Debug)]
pub struct Stale {
    #[serde(flatten)]
    pub skill: Installed,
    /// About what its line in the system prompt takes, in every request.
    pub tokens: u64,
    /// In milliseconds since 1970; None when no log shows a use.
    pub last: Option<u64>,
}

#[derive(Serialize, Debug)]
pub struct Report {
    pub days: u32,
    /// Sessions of the last `days` days.
    pub sessions: usize,
    /// When the oldest session in the logs started, in milliseconds since 1970.
    pub since: Option<u64>,
    /// The logs cover the period. When they don't, `stale` is empty, since a skill that wasn't
    /// used in them may still have been used.
    pub covered: bool,
    /// Most expensive first.
    pub stale: Vec<Stale>,
    /// Pairs that say nearly the same, the most alike first.
    pub alike: Vec<(Installed, Installed)>,
}

/// Looks through the skills that sessions in `project` get, and the logs of every session.
pub fn check(project: &Path, trusted: bool, days: u32) -> Report {
    check_at(&data_home(), &crate::tree::load(project, trusted), project, days, millis(SystemTime::now()))
}

fn check_at(data: &Path, tree: &Tree, project: &Path, days: u32, now: u64) -> Report {
    let from = now.saturating_sub(days as u64 * 86_400_000);
    // Without a description it isn't in the prompt: only the user starts it, or its plugin is off.
    let skills: Vec<&Skill> = tree.skills.iter().filter(|s| !s.description.is_empty()).collect();
    let installed = |s: &Skill| Installed { name: s.name.clone(), path: s.dir.clone(), movable: movable(&s.dir, project) };
    let logs = Logs::read(data, from);
    let covered = logs.sessions > 0 && logs.since.is_some_and(|t| t <= from);
    let mut stale = vec![];
    for s in skills.iter().filter(|_| covered) {
        // Another project can have a skill of the same name, so a project's own counts only there.
        let here = s.project.as_deref() == Some(project);
        let last = logs.used.iter().filter(|((name, at), _)| *name == s.name && (!here || project.starts_with(at))).map(|(_, t)| *t).max();
        if last.is_none_or(|t| t < from) && since(&s.dir) < from {
            stale.push(Stale { skill: installed(s), tokens: crate::compact::estimate(&crate::context::skill_line(s), &[]), last });
        }
    }
    stale.sort_by_key(|s| std::cmp::Reverse(s.tokens));
    let said: Vec<_> = skills.iter().map(|s| words_of(s)).collect();
    let mut alike = vec![];
    for (i, a) in skills.iter().enumerate() {
        for (j, b) in skills.iter().enumerate().skip(i + 1) {
            // The skills of one plugin come together, so there is nothing to choose.
            let plugin = a.name.split_once(':').map(|n| n.0);
            let score = overlap(&said[i], &said[j]);
            if score >= ALIKE && (plugin.is_none() || plugin != b.name.split_once(':').map(|n| n.0)) {
                alike.push((score, (installed(a), installed(b))));
            }
        }
    }
    alike.sort_by(|a, b| b.0.total_cmp(&a.0));
    Report { days, sessions: logs.sessions, since: logs.since, covered, stale, alike: alike.into_iter().map(|a| a.1).collect() }
}

fn millis(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// When the skill in `dir` got here or last changed, whichever is later: copying and unpacking
/// can keep a file's old date.
fn since(dir: &Path) -> u64 {
    let of = |m: std::io::Result<std::fs::Metadata>| m.map_or(0, |m| [m.modified(), m.created()].into_iter().flatten().map(millis).max().unwrap_or(0));
    of(dir.symlink_metadata()).max(of(std::fs::metadata(dir.join("SKILL.md"))))
}

/// What the session logs say about skills.
#[derive(Default)]
struct Logs {
    sessions: usize,
    since: Option<u64>,
    /// When a skill was last loaded, by its name and the session's project.
    // ponytail: events carry no time, so a use counts as late as the log's last change. That
    // errs toward "used"; a time on each event would make it exact.
    used: BTreeMap<(String, String), u64>,
}

impl Logs {
    /// Reads every log, deleted sessions' too, on several threads: most are searched as bytes for
    /// the few marks a use leaves, and nothing in them is parsed.
    fn read(data: &Path, from: u64) -> Self {
        let dirs = ["sessions", "trash"].iter().filter_map(|d| std::fs::read_dir(data.join(d)).ok()).flatten().flatten();
        let logs: Vec<(PathBuf, u64)> = dirs.filter_map(|e| Some((e.path().join("events.jsonl"), crate::session::made(&e.file_name().to_string_lossy())? as u64))).collect();
        let (next, all) = (std::sync::atomic::AtomicUsize::new(0), std::sync::Mutex::new(Self::default()));
        std::thread::scope(|s| {
            for _ in 0..std::thread::available_parallelism().map_or(1, |n| n.get().min(8)) {
                s.spawn(|| {
                    while let Some((log, start)) = logs.get(next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)) {
                        let Ok(at) = std::fs::metadata(log).and_then(|m| m.modified()).map(millis) else { continue };
                        let used = used(log);
                        let mut all = all.lock().unwrap();
                        all.sessions += (at >= from) as usize;
                        all.since = Some(all.since.map_or(*start, |t| t.min(*start)));
                        for key in used {
                            let last = all.used.entry(key).or_default();
                            *last = at.max(*last);
                        }
                    }
                });
            }
        });
        all.into_inner().unwrap()
    }
}

/// The skills one session loaded, by the `skill` tool or as `/name`, each with its project.
fn used(log: &Path) -> BTreeSet<(String, String)> {
    use regex::bytes::Regex;
    use std::sync::LazyLock;
    // A quote inside a string is escaped, so what a tool printed can't look like a call.
    static MARK: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#""name":"skill","args_json"|<command-name>/"#).unwrap());
    static STATUS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"(?m)^\{"type":"status""#).unwrap());
    let mut out = BTreeSet::new();
    let Ok(text) = std::fs::read(log) else { return out };
    let line = |at: usize| {
        let start = text[..at].iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
        start..text[at..].iter().position(|b| *b == b'\n').map_or(text.len(), |i| at + i)
    };
    let mut marks = MARK.find_iter(&text).map(|m| m.start()).peekable();
    if marks.peek().is_none() {
        return out;
    }
    let events = |at: std::ops::Range<usize>| serde_json::Deserializer::from_slice(&text[at]).into_iter::<Ev>().filter_map(|e| e.ok());
    let Some((project, copied)) = events(line(0)).find_map(|e| match e {
        Ev::SessionStart { cwd, repo, from, .. } => Some((repo.unwrap_or(cwd), from.is_some())),
        _ => None,
    }) else { return out };
    // One that goes on from another begins with a copy of it, which ends at the first status.
    let mut done = if copied { STATUS.find(&text).map_or(text.len(), |m| m.start()) } else { 0 };
    for at in marks {
        if at < done {
            continue;
        }
        let at = line(at);
        done = at.end;
        for ev in events(at) {
            let ev = if let Ev::Subagent { ev, .. } = ev { *ev } else { ev };
            match ev {
                Ev::Assistant { calls, .. } => {
                    let name = |c: &crate::providers::Call| Some(serde_json::from_str::<serde_json::Value>(&c.args_json).ok()?["name"].as_str()?.to_string());
                    out.extend(calls.iter().filter(|c| c.name == "skill").filter_map(name).map(|n| (n, project.clone())));
                }
                Ev::User { text, note: false, .. } => out.extend(typed(&text).map(|n| (n.into(), project.clone()))),
                _ => {}
            }
        }
    }
    out
}

/// The `name` of a message that was typed as `/name …`, as `Tree::expand` writes it.
fn typed(text: &str) -> Option<&str> {
    let text = text.strip_prefix("<env>").and_then(|t| t.split_once("</env>")).map_or(text, |t| t.1);
    text.trim_start().strip_prefix("<command-name>/")?.split(|c: char| c == '<' || c.is_whitespace()).next()
}

fn day(ms: u64) -> String {
    let t = jiff::Timestamp::from_millisecond(ms as i64).unwrap_or_default();
    jiff::tz::TimeZone::system().to_datetime(t).date().to_string()
}

/// What `telar curator check` prints.
impl std::fmt::Display for Report {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let days = self.days;
        match self.since {
            None => writeln!(f, "There are no session logs yet, so what isn't used can't be told.")?,
            Some(t) if !self.covered && self.sessions > 0 => writeln!(f, "The session logs only go back to {}, so what wasn't used in {days} days can't be told yet. Ask about fewer days with --days.", day(t))?,
            Some(_) if !self.covered => writeln!(f, "There was no session in the last {days} days, so what isn't used can't be told.")?,
            Some(_) if self.stale.is_empty() => writeln!(f, "Every skill was used in the last {days} days, or is newer than that.")?,
            Some(t) => {
                let all: u64 = self.stale.iter().map(|s| s.tokens).sum();
                writeln!(f, "Not used by Telar in the last {days} days (together about {all} tokens in every request):")?;
                for s in &self.stale {
                    let last = s.last.map_or(format!("no use since {}, where the logs begin", day(t)), |t| format!("last used {}", day(t)));
                    writeln!(f, "  {:<28} {last}, about {} tokens\n  {:<28} {}", s.skill.name, s.tokens, "", s.skill.path.display())?;
                }
            }
        }
        if !self.alike.is_empty() {
            writeln!(f, "\nNearly the same:")?;
        }
        for (i, (a, b)) in self.alike.iter().enumerate() {
            let gap = if i > 0 { "\n" } else { "" };
            writeln!(f, "{gap}  {:<28} {}\n  {:<28} {}", a.name, a.path.display(), b.name, b.path.display())?;
        }
        let both = self.alike.iter().flat_map(|(a, b)| [a, b]);
        let all: Vec<&Installed> = self.stale.iter().map(|s| &s.skill).chain(both).collect();
        if all.iter().any(|s| s.movable) {
            writeln!(f, "\nPut one away with: telar curator archive <name>")?;
        }
        if all.iter().any(|s| !s.movable) {
            writeln!(f, "\nTelar only moves skills in its own folders. The others belong to another program, which may use them, or are links.")?;
        }
        Ok(())
    }
}

/// Every line of two texts, marked `+` or `-` where only one has it.
pub fn diff(old: &str, new: &str) -> String {
    let (a, b): (Vec<&str>, Vec<&str>) = (old.lines().collect(), new.lines().collect());
    // The longest run of common lines from line i of `a` and j of `b` on.
    // ponytail: the table is quadratic, so past 4M cells it is all of one, then all of the other.
    let w = b.len() + 1;
    let mut common = vec![0u32; if a.len() * b.len() <= 4_000_000 { (a.len() + 1) * w } else { 0 }];
    if !common.is_empty() {
        for (i, j) in (0..a.len()).rev().flat_map(|i| (0..b.len()).rev().map(move |j| (i, j))) {
            common[i * w + j] = if a[i] == b[j] { common[(i + 1) * w + j + 1] + 1 } else { common[(i + 1) * w + j].max(common[i * w + j + 1]) };
        }
    }
    let (mut i, mut j, mut out) = (0, 0, String::new());
    while i < a.len() || j < b.len() {
        let (mark, line) = if i < a.len() && j < b.len() && !common.is_empty() && a[i] == b[j] {
            (i, j) = (i + 1, j + 1);
            (' ', a[i - 1])
        } else if i < a.len() && (j == b.len() || common.is_empty() || common[(i + 1) * w + j] >= common[i * w + j + 1]) {
            i += 1;
            ('-', a[i - 1])
        } else {
            j += 1;
            ('+', b[j - 1])
        };
        out.push_str(&format!("{mark} {line}\n"));
    }
    out
}

/// An archived skill's record, beside its folder.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Archived {
    pub name: String,
    /// Where its folder was.
    pub path: PathBuf,
    #[serde(skip)]
    entry: PathBuf,
}

fn archive_root() -> PathBuf {
    data_home().join("archive")
}

/// The archived skills of the user and of `project`, newest first.
pub fn archived(project: &Path) -> Vec<Archived> {
    let mut all: Vec<Archived> = std::fs::read_dir(archive_root()).into_iter().flatten().flatten().filter_map(|e| {
        let a: Archived = serde_json::from_str(&std::fs::read_to_string(e.path().join("skill.json")).ok()?).ok()?;
        Some(Archived { entry: e.path(), ..a })
    }).filter(|a| base(&a.path, project).is_some()).collect();
    all.sort_by(|a, b| b.entry.cmp(&a.entry));
    all
}

/// Moves the skill `name`, as sessions in `project` get it, to the archive in the data folder.
/// Returns where it was.
pub fn archive(project: &Path, name: &str) -> Result<PathBuf> {
    let tree = crate::tree::load(project, crate::perm::is_trusted(project));
    let dir = &tree.skill(name).with_context(|| format!("no skill {name:?} here (see telar curator check)"))?.dir;
    ensure!(base(dir, project).is_some(), "{name} is in {}, which isn't one of Telar's own folders. Telar leaves it alone: remove it with the program it belongs to", dir.display());
    ensure!(movable(dir, project), "{} is a link or behind one, and Telar moves only real folders. Remove it where you manage it", dir.display());
    crate::session::private(&archive_root())?;
    let entry = archive_root().join(crate::session::new_id());
    std::fs::create_dir(&entry)?;
    let record = Archived { name: name.into(), path: dir.clone(), entry: entry.clone() };
    let moved = std::fs::write(entry.join("skill.json"), serde_json::to_string_pretty(&record)?).map_err(Into::into).and_then(|_| move_dir(dir, &entry.join("skill")));
    if moved.is_err() && !entry.join("skill").exists() {
        let _ = std::fs::remove_dir_all(&entry);
    }
    moved?;
    Ok(dir.clone())
}

/// Puts the archived skill `name` back where it was, unless something is there now.
pub fn restore(project: &Path, name: &str) -> Result<PathBuf> {
    let Some(a) = archived(project).into_iter().find(|a| a.name == name) else {
        bail!("no archived skill {name:?} of yours or of {}. One of another project is restored from there", project.display());
    };
    ensure!(a.path.symlink_metadata().is_err(), "{} exists. Move it away first; the archived one stays in {}", a.path.display(), a.entry.join("skill").display());
    let skills = a.path.parent().context("no folder")?;
    ensure!(!is_link(skills) && !skills.parent().is_some_and(is_link), "{} is behind a link now. The archived skill stays in {}", a.path.display(), a.entry.join("skill").display());
    std::fs::create_dir_all(skills)?;
    move_dir(&a.entry.join("skill"), &a.path)?;
    std::fs::remove_dir_all(&a.entry)?;
    Ok(a.path)
}

/// Moves a folder, by copying it when it goes to another disk.
fn move_dir(from: &Path, to: &Path) -> Result<()> {
    match std::fs::rename(from, to) {
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => copy_then_remove(from, to),
        r => r.with_context(|| format!("moving {} to {}", from.display(), to.display())),
    }
}

fn copy_then_remove(from: &Path, to: &Path) -> Result<()> {
    if let Err(e) = copy(from, to) {
        let _ = std::fs::remove_dir_all(to); // the original is still whole
        return Err(e).with_context(|| format!("copying {} to {}", from.display(), to.display()));
    }
    std::fs::remove_dir_all(from).with_context(|| format!("all of it was copied to {}, but {} couldn't be removed", to.display(), from.display()))
}

fn copy(from: &Path, to: &Path) -> Result<()> {
    let kind = from.symlink_metadata()?.file_type();
    if kind.is_dir() {
        std::fs::create_dir(to)?;
        return std::fs::read_dir(from)?.try_for_each(|e| e.map_err(Into::into).and_then(|e| copy(&e.path(), &to.join(e.file_name()))));
    }
    #[cfg(unix)]
    if kind.is_symlink() {
        return Ok(std::os::unix::fs::symlink(std::fs::read_link(from)?, to)?);
    }
    ensure!(kind.is_file(), "{} is not a file or a folder", from.display());
    std::fs::copy(from, to)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// What agents wrote about the same thing twice, and about something near it.
    const MIGRATION: (&str, &str) = ("Add a database migration", "1. Create the file with `sqlx migrate add <name>`.\n2. Write the up and down SQL.\n3. Run `sqlx migrate run` against the local database.\n4. Regenerate the offline data with `cargo sqlx prepare` and commit `.sqlx`. Without it CI fails.");
    const AGAIN: (&str, &str) = ("Change the database schema with sqlx migrations", "1. `sqlx migrate add <name>` creates the migration file.\n2. Fill in the SQL, both directions.\n3. `sqlx migrate run`, then `cargo sqlx prepare`.\n4. Commit the `.sqlx` folder with it: CI fails when it is missing.");
    const QUERY: (&str, &str) = ("Add a database query to the server", "1. Write it with `sqlx::query_as!` in `db.rs`.\n2. Run `cargo sqlx prepare` and commit `.sqlx`.\n3. Add a test that uses the `pool` fixture.");

    fn skill(root: &Path, name: &str, (description, body): (&str, &str)) {
        let dir = root.join("skills").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SKILL.md"), format!("---\nname: {name}\ndescription: {description}\n---\n\n{body}\n")).unwrap();
    }

    fn tree(user: &Path, project: &Path) -> Tree {
        crate::tree::load_scopes(&[user.into()], &[], project, false)
    }

    #[test]
    fn a_proposal_resembles_the_skill_it_repeats_and_not_one_about_the_same_tool() {
        let d = tempfile::tempdir().unwrap();
        let (user, proj) = (d.path().join("user"), d.path().join("proj"));
        skill(&proj.join(".telar"), "add-migration", MIGRATION);
        skill(&user, "add-query", QUERY);
        let t = tree(&user, &proj);
        let ask = |name: &str, (d, b): (&str, &str)| like(&t, &proj, name, &format!("{d} {b}")).map(|l| (l.name, l.same_name, l.own));
        assert_eq!(ask("schema-change", AGAIN), Some(("add-migration".into(), false, true)));
        assert_eq!(ask("add-query", AGAIN), Some(("add-query".into(), true, false)), "the name counts first");
        assert_eq!(ask("flaky", ("Fix a test that fails now and then", "Repeat it in a loop and look for shared files.")), None);
        std::fs::remove_dir_all(proj.join(".telar")).unwrap();
        let t = tree(&user, &proj);
        assert_eq!(like(&t, &proj, "x", &format!("{} {}", MIGRATION.0, MIGRATION.1)), None, "both use sqlx, for different tasks");
    }

    const DAY: u64 = 86_400_000;

    /// A session's log: started `start` days before `now`, last written `end` days before it.
    fn log(data: &Path, now: u64, (start, end): (u64, u64), events: &[Ev]) {
        static N: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let f = data.join("sessions").join(format!("{:x}{n:04x}", now - start * DAY)).join("events.jsonl");
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(&f, events.iter().map(|e| serde_json::to_string(e).unwrap() + "\n").collect::<String>()).unwrap();
        std::fs::File::options().append(true).open(&f).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_millis(now - end * DAY)).unwrap();
    }

    fn begin(cwd: &Path, from: Option<&str>) -> Ev {
        Ev::SessionStart { session: "s".into(), model: "m".into(), cwd: cwd.display().to_string(), mode: "ask".into(), trusted: false, from: from.map(Into::into), profile: String::new(), repo: None }
    }
    fn load(name: &str) -> Ev {
        Ev::Assistant { text: "Loading it.".into(), calls: vec![crate::providers::Call { id: "1".into(), name: "skill".into(), args_json: json!({"name": name}).to_string() }], stopped: false }
    }
    fn said(text: &str) -> Ev {
        Ev::User { text: text.into(), images: vec![], note: false }
    }

    #[test]
    fn stale_skills_are_those_no_log_shows_in_use() {
        let d = tempfile::tempdir().unwrap();
        let (user, proj, other, data) = (d.path().join("user"), d.path().join("proj"), d.path().join("other"), d.path().join("data"));
        for name in ["called", "typed", "by-a-subagent", "long-ago", "only-copied", "only-quoted", "never"] {
            skill(&user, name, (name, "Do it."));
        }
        skill(&proj.join(".telar"), "elsewhere", ("Used in another project under this name", "Do it."));
        // The files are from today, so today is far enough back to call them old.
        let now = millis(SystemTime::now()) + 100 * DAY;
        let check = |days| check_at(&data, &tree(&user, &proj), &proj, days, now);
        let names = |r: &Report| r.stale.iter().map(|s| (s.skill.name.clone(), s.last.map(|t| (now - t) / DAY))).collect::<BTreeSet<_>>();

        let r = check(60);
        assert!(!r.covered && r.stale.is_empty() && r.to_string().contains("no session logs"), "{r}");
        log(&data, now, (30, 30), &[begin(&proj, None), load("called")]);
        let r = check(60);
        assert!(!r.covered && r.stale.is_empty() && r.to_string().contains("only go back to"), "{r}");

        let sub = Ev::Subagent { id: "1".into(), agent: "explore".into(), ev: Box::new(load("by-a-subagent")) };
        log(&data, now, (90, 10), &[begin(&proj, None), said("<env>\nos: linux\n</env>\n\n<command-name>/typed now</command-name>\n\nDo it."), sub]);
        log(&data, now, (120, 80), &[begin(&proj, None), load("long-ago"), load("called")]);
        log(&data, now, (20, 20), &[begin(&other, None), load("elsewhere"), Ev::ToolResult { id: "1".into(), name: "bash".into(), ok: true, content: serde_json::to_string(&load("only-quoted")).unwrap(), images: vec![] }]);
        // Goes on from another session: its log begins with a copy of that one.
        log(&data, now, (5, 5), &[begin(&proj, Some("s")), load("only-copied"), Ev::Status { state: crate::session::State::Idle }, said("go on"), load("called")]);
        let r = check(60);
        assert_eq!(names(&r), [("elsewhere".into(), None), ("long-ago".into(), Some(80)), ("never".into(), None), ("only-copied".into(), None), ("only-quoted".into(), None)].into());
        assert_eq!((r.covered, r.sessions), (true, 4));
        // `- elsewhere: Used in another project under this name` and its line break, by 4.
        assert_eq!((r.stale[0].skill.name.as_str(), r.stale[0].tokens), ("elsewhere", 13));
        assert!(!r.stale.iter().any(|s| s.skill.movable && s.skill.name != "elsewhere"), "only Telar's own folders");

        assert!(check(3).to_string().contains("no session in the last 3 days"));
        // Skills newer than the period say nothing yet.
        let r = check(101);
        assert!(r.covered && r.stale.is_empty(), "{r}");
    }

    #[test]
    fn near_copies_are_paired_but_not_within_a_plugin() {
        let d = tempfile::tempdir().unwrap();
        let (user, proj) = (d.path().join("user"), d.path().join("proj"));
        skill(&user, "a", MIGRATION);
        skill(&proj.join(".telar"), "b", AGAIN);
        skill(&user, "c", QUERY);
        let mut t = tree(&user, &proj);
        let pairs = |t: &Tree| check_at(d.path(), t, &proj, 60, 0).alike.into_iter().map(|(a, b)| (a.name, a.movable, b.name, b.movable)).collect::<Vec<_>>();
        assert_eq!(pairs(&t), [("a".into(), false, "b".into(), true)]);
        t.skills.iter_mut().for_each(|s| s.name = format!("plug:{}", s.name));
        assert_eq!(pairs(&t), []);
    }

    #[cfg(unix)]
    #[test]
    fn a_move_to_another_disk_keeps_links_and_leaves_the_original_when_it_fails() {
        let d = tempfile::tempdir().unwrap();
        let at = |p: &str| d.path().join(p);
        std::fs::create_dir_all(at("a/sub")).unwrap();
        std::fs::write(at("a/sub/run.sh"), "x").unwrap();
        std::os::unix::fs::symlink("sub/run.sh", at("a/link")).unwrap();
        copy_then_remove(&at("a"), &at("b")).unwrap();
        assert!(!at("a").exists() && is_link(&at("b/link")) && std::fs::read_to_string(at("b/link")).unwrap() == "x");
        let _socket = std::os::unix::net::UnixListener::bind(at("b/sock")).unwrap();
        assert!(copy_then_remove(&at("b"), &at("c")).is_err());
        assert!(!at("c").exists() && at("b/sub/run.sh").exists());
    }

    #[test]
    fn a_diff_has_every_line_once() {
        assert_eq!(diff("a\nb\nc\n", "a\nx\nc\nd\n"), "  a\n- b\n+ x\n  c\n+ d\n");
        assert_eq!(diff("", "n"), "+ n\n");
    }
}
