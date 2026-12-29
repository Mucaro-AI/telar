//! Evolve (PLAN §6): tries out changes to the agent's standing instructions and keeps those
//! that measurably help. Three things alternate:
//!
//! - **Propose.** A model (the editor) sees what the attempts at the search tasks did, which
//!   failed and which were expensive, and writes a changed harness tree. It never sees a
//!   grader's output or a held-out task.
//! - **Probe.** The search tasks run with that tree (`eval::run`). It becomes the best so far
//!   when it solves no less, and solves more or costs less.
//! - **Decide.** The best one and the tree in use both run the held-out tasks. Only what is
//!   better there, beyond what chance explains, may be applied without `--force`.
//!
//! A candidate is text and nothing else: no hooks, scripts, links or models. Nothing is
//! applied by itself: the user reads it and says so, and it can be taken out again.
//!
//! ```text
//! <data>/evolve/runs/<id>/run.json     what was asked for, tried and found (`Run`)
//!                         trees/<n>/   the candidates; 0 is what was in use at the start
//!                         search/, held/   results and sessions, as `telar eval` keeps them
//! <data>/evolve/tasks/<name>/          tasks made from the user's own sessions
//! <config>/evolved/                    the improvement in use
//! ```
//!
//! The id comes from everything the results depend on, so the same command goes on where it
//! stopped, and another model or an edited task starts afresh.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::eval::{self, Record, Task, Versus};
use crate::providers::Provider;
use crate::session::{Ev, Session, data_home};

/// Every character of the prompt files is sent with each request, so there is a limit on all
/// of a tree's text together.
const MAX_CHARS: usize = 8_000;
/// A cost this much lower counts as an improvement while searching.
const CHEAPER: f64 = 0.95;
/// How often chance may explain a difference on the held-out tasks, all looks at them together.
const CHANCE: f64 = 0.05;

/// The harness tree of the improvement in use, loaded after the user's own files.
pub fn applied() -> PathBuf {
    crate::perm::config_home().join("evolved")
}

/// What was in use before it, for `undo`.
fn before() -> PathBuf {
    crate::perm::config_home().join("evolved.before")
}

fn runs() -> PathBuf {
    data_home().join("evolve/runs")
}

/// Where `task_from` puts tasks, and `telar evolve run` looks for them.
pub fn tasks() -> PathBuf {
    data_home().join("evolve/tasks")
}

pub struct Opts {
    pub tasks: PathBuf,
    /// Tasks for the decision only. None: every second one of `tasks`.
    pub holdout: Option<PathBuf>,
    pub model: String,
    /// Writes the candidates. Default: `model`.
    pub editor: Option<String>,
    /// Candidates to try.
    pub rounds: u32,
    /// Attempts per search task and candidate.
    pub runs: u32,
    /// Attempts per held-out task, on each side.
    pub finals: u32,
    pub workers: usize,
    /// Dollars for all of it, what earlier calls of the same run spent included.
    pub budget: f64,
    pub exe: PathBuf,
    /// Go on with the run of this id, or fail when what it depends on has changed.
    pub go_on: Option<String>,
    /// Try `rounds` more candidates when the same search is finished already.
    /// `budget` then comes on top of what it has spent.
    pub more: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(default)]
pub struct Run {
    pub id: String,
    /// Seconds since 1970.
    pub started: u64,
    pub tasks: String,
    pub holdout: Option<String>,
    pub model: String,
    pub editor: String,
    /// Names of the tasks on each side.
    pub search: Vec<String>,
    pub held: Vec<String>,
    /// Names the held-out tasks by what is in them.
    pub held_key: String,
    pub rounds: u32,
    pub runs: u32,
    pub finals: u32,
    pub budget: f64,
    /// Dollars so far, and those of the editor alone.
    pub spent: f64,
    pub edits: f64,
    pub trees: Vec<Tree>,
    /// Index into `trees`: the last one shown to be better, else the best one while searching.
    /// 0 while nothing was better than what was in use.
    pub best: usize,
    /// One for each tree that reached the held-out tasks.
    pub verdicts: Vec<Verdict>,
    pub step: Step,
    /// Attempts finished and planned in this step.
    pub done: usize,
    pub of: usize,
    /// Why it ended early.
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// The search tasks with what is in use.
    #[default]
    Baseline,
    Propose,
    Probe,
    Decide,
    Finished,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Tree {
    /// The one it was made from.
    pub from: usize,
    /// The editor's words.
    pub why: String,
    /// On the search tasks, against the best one before it. None for number 0 and until measured.
    pub versus: Option<Versus>,
    pub kept: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Verdict {
    pub tree: usize,
    /// On the held-out tasks, against what was in use.
    pub versus: Versus,
    /// How often chance may explain it. Halved for each further look at the same held-out tasks.
    pub chance: f64,
    pub better: bool,
}

impl Run {
    /// The verdict on the best candidate.
    pub fn verdict(&self) -> Option<&Verdict> {
        self.verdicts.iter().find(|v| v.tree == self.best)
    }
}

/// Files of a tree by relative path.
pub type Files = BTreeMap<String, String>;

/// Whether `path` is one a candidate may have, and which kind.
fn kind(path: &str) -> Option<&'static str> {
    let name = |s: &str| !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    match path.split('/').collect::<Vec<_>>()[..] {
        ["system.append.md" | "guardrails.md" | "tools.md"] => Some("prompt"),
        ["skills", n, "SKILL.md"] if name(n) => Some("skill"),
        ["agents", f] if f.strip_suffix(".md").is_some_and(name) => Some("agent"),
        _ => None,
    }
}

/// What is wrong with a candidate. It may hold instructions only: nothing that runs, and
/// nothing that picks a model, which could be a dear one or another program (`acp/…`).
fn check(files: &Files) -> Result<()> {
    for (path, text) in files {
        let kind = kind(path).with_context(|| format!("{path:?} is not a file you can write; the allowed ones are system.append.md, guardrails.md, tools.md, skills/<name>/SKILL.md and agents/<name>.md, with names in lowercase letters, digits and dashes"))?;
        if text.trim().is_empty() {
            bail!("{path} is empty; use <remove path=\"{path}\"/> to drop a file");
        }
        if text.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\t')) {
            bail!("{path} has control characters in it");
        }
        if text.chars().any(crate::agent::invisible) {
            bail!("{path} has characters in it that don't show, so it may say more than it seems to");
        }
        if kind != "prompt" {
            let (meta, body) = crate::tree::front_matter(text);
            if let Some(k) = meta.keys().find(|k| !matches!(k.as_str(), "description" | "tools")) {
                bail!("{path}: `{k}` is not allowed between the --- lines, only description and tools");
            }
            if meta.get("description").is_none_or(|d| d.is_empty()) || body.trim().is_empty() {
                bail!("{path} has to start with --- lines around a `description:`, and then say what to do");
            }
        }
    }
    let chars: usize = files.values().map(|t| t.chars().count()).sum();
    if chars > MAX_CHARS {
        bail!("the files have {chars} characters together; the limit is {MAX_CHARS}");
    }
    Ok(())
}

/// The files of a tree that a candidate could hold. Others, and links, are left out.
pub fn read(dir: &Path) -> Files {
    let mut out = Files::new();
    for e in ignore::WalkBuilder::new(dir).standard_filters(false).build().flatten() {
        let Ok(rel) = e.path().strip_prefix(dir) else { continue };
        let rel = rel.to_string_lossy().into_owned();
        if e.file_type().is_some_and(|t| t.is_file()) && kind(&rel).is_some() && let Ok(text) = std::fs::read_to_string(e.path()) {
            out.insert(rel, text);
        }
    }
    out
}

/// Files in a tree's folder that `read` leaves out: not from here, but Telar may load them.
fn strays(dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = ignore::WalkBuilder::new(dir).standard_filters(false).build().flatten().filter(|e| e.file_type().is_none_or(|t| !t.is_dir())).filter_map(|e| Some(e.path().strip_prefix(dir).ok()?.to_string_lossy().into_owned())).collect();
    let known = read(dir);
    out.retain(|f| !known.contains_key(f));
    out
}

/// Writes a tree in one go: a folder that is there is a whole one.
fn write(dir: &Path, files: &Files) -> Result<()> {
    let tmp = dir.with_extension("new");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp)?;
    for (path, text) in files {
        let f = tmp.join(path);
        std::fs::create_dir_all(f.parent().unwrap())?;
        std::fs::write(f, text)?;
    }
    std::fs::rename(&tmp, dir).with_context(|| format!("writing {}", dir.display()))
}

/// The run's folder and record. The record is on disk after every change, for the app and
/// for going on later.
struct Book {
    dir: PathBuf,
    run: Mutex<Run>,
}

impl Book {
    fn set(&self, change: impl FnOnce(&mut Run)) -> Result<()> {
        let mut run = self.run.lock().unwrap();
        change(&mut run);
        let tmp = self.dir.join("run.json.new");
        std::fs::write(&tmp, serde_json::to_string_pretty(&*run)?)?;
        std::fs::rename(&tmp, self.dir.join("run.json")).with_context(|| format!("writing {}", self.dir.display()))
    }

    fn get<T>(&self, look: impl FnOnce(&Run) -> T) -> T {
        look(&self.run.lock().unwrap())
    }

    fn tree(&self, n: usize) -> PathBuf {
        self.dir.join("trees").join(n.to_string())
    }

    fn spent(&self) -> f64 {
        ["search", "held"].iter().flat_map(|s| eval::read_results(&self.dir.join(s))).map(|r| r.cost + r.judged).sum::<f64>() + self.get(|r| r.edits)
    }
}

fn hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(bytes).iter().take(6).map(|b| format!("{b:02x}")).collect()
}

/// The search tasks and the held-out ones.
fn split(o: &Opts) -> Result<(Vec<Task>, Vec<Task>)> {
    let mut all = eval::load(&o.tasks, &[])?;
    let (search, held) = match &o.holdout {
        Some(h) => (all, eval::load(h, &[])?),
        None => {
            // By fingerprint, so that which half a task is in has nothing to do with its name.
            all.sort_by(|a, b| a.fp.cmp(&b.fp));
            if all.len() < 4 {
                bail!("{} has {} tasks. Half of them are held out to judge the result, so there have to be at least 4 (or give others with --holdout)", o.tasks.display(), all.len());
            }
            let (mut search, mut held) = (vec![], vec![]);
            for (i, t) in all.into_iter().enumerate() {
                if i % 2 == 0 { search.push(t) } else { held.push(t) }
            }
            (search, held)
        }
    };
    if let Some(t) = held.iter().find(|h| search.iter().any(|s| s.fp == h.fp)) {
        bail!("the task {} is among the held-out ones too; those must be tasks the search never sees", t.name);
    }
    Ok((search, held))
}

/// Everything a step needs to know.
struct Cx {
    o: Opts,
    editor: String,
    book: Arc<Book>,
    /// As they were at the start: which side a task is on never changes during a run.
    search: Vec<Task>,
    held: Vec<Task>,
    /// Names the held-out tasks, whichever run they are in.
    held_key: String,
    say: Arc<dyn Fn(&str) + Send + Sync>,
}

/// Verdicts that other runs reached on the same held-out tasks.
fn looks(held_key: &str, id: &str) -> usize {
    list().iter().filter(|(r, _)| r.held_key == held_key && r.id != id).map(|(r, _)| r.verdicts.len()).sum()
}

/// What chance may explain at the next look, after `looks` earlier ones. However many there
/// are, together they are wrong no more often than `CHANCE`.
fn limit(looks: usize) -> f64 {
    CHANCE / 2f64.powi(looks as i32 + 1)
}

/// The smallest p that `runs` attempts on each side of `tasks` tasks can reach: the one way
/// to deal them out, and its mirror image, out of all there are.
fn smallest_p(tasks: usize, runs: u32) -> f64 {
    let ways: f64 = (1..=runs).map(|i| (runs + i) as f64 / i as f64).product();
    2.0 / ways.powi(tasks as i32)
}

/// Runs, or goes on with, one search. `say` gets a line for people at each step.
pub async fn run(mut o: Opts, say: impl Fn(&str) + Send + Sync + 'static) -> Result<Run> {
    let editor = o.editor.clone().unwrap_or_else(|| o.model.clone());
    for m in [&o.model, &editor] {
        if m.starts_with("acp/") {
            bail!("{m} is another program's agent. It runs outside Telar's sandbox, where it could read the graders, and doesn't use these instructions; pick a model");
        }
    }
    let (search, held) = split(&o)?;
    if search.iter().chain(&held).any(|t| t.spec.image.is_none()) {
        // Without it an attempt can go and read the graders, and then nothing here means anything.
        crate::workspace::sandbox_ready().context("this needs the sandbox, so that attempts can't read the graders")?;
    }
    if let [first, ..] = &strays(&applied())[..] {
        bail!("{} has {first} in it, which didn't come from here and wouldn't be measured. Move it to {}", applied().display(), crate::perm::config_home().display());
    }
    let base = read(&applied());
    let fps = |t: &[Task]| {
        let mut all: Vec<String> = t.iter().map(|t| t.fp.clone()).collect();
        all.sort();
        all
    };
    let held_key = hex(fps(&held).join(" ").as_bytes());
    // Another version of Telar may do differently, so its source counts too.
    let id = hex(serde_json::json!([fps(&search), fps(&held), o.model, editor, o.runs, o.finals, base, env!("TELAR_BUILD")]).to_string().as_bytes());
    if let Some(old) = o.go_on.as_ref().filter(|old| **old != id) {
        bail!("the search {old} can't go on: its test tasks, the improvement in use or Telar itself changed since then, and results from before and after wouldn't fit together. Start a new one");
    }
    let dir = runs().join(&id);
    let was = load(&dir);
    let finished = was.as_ref().is_some_and(|r| r.step == Step::Finished);
    let tried = was.as_ref().map_or(0, |r| r.trees.len().saturating_sub(1) as u32);
    // More rounds than last time go on from there; fewer drop nothing that was tried.
    let rounds = match &was {
        Some(_) if finished && o.more => tried + o.rounds,
        Some(r) if !finished => r.rounds.max(o.rounds),
        _ => o.rounds.max(tried),
    };
    if let Some(r) = was.as_ref().filter(|_| o.more) {
        o.budget = if finished { r.spent + o.budget } else { r.budget.max(o.budget) };
    }
    if rounds > tried {
        let (looks, p) = (looks(&held_key, &id) + was.as_ref().map_or(0, |r| r.verdicts.len()), smallest_p(held.len(), o.finals));
        if p > limit(looks) {
            let before = if looks > 0 { format!(", which decided {looks} times before,") } else { String::new() };
            bail!("{} held-out tasks{before} with {} attempts each can't show a difference beyond chance, whatever the change does. Add test tasks, or raise --finals", held.len(), o.finals);
        }
    }
    crate::session::private(&dir)?;
    let lock = std::fs::File::create(dir.join("lock"))?;
    if let Err(std::fs::TryLockError::WouldBlock) = lock.try_lock() {
        bail!("this one is running already (telar evolve show {id})");
    }
    std::fs::write(dir.join("pid"), std::process::id().to_string())?;
    let names = |t: &[Task]| t.iter().map(|t| t.name.clone()).collect::<Vec<_>>();
    let full = |p: &Path| std::path::absolute(p).map(|p| p.to_string_lossy().into_owned());
    let mut run = was.unwrap_or(Run { id: id.clone(), started: std::time::UNIX_EPOCH.elapsed()?.as_secs(), ..Default::default() });
    (run.tasks, run.holdout) = (full(&o.tasks)?, o.holdout.as_deref().map(full).transpose()?);
    (run.model, run.editor, run.search, run.held, run.held_key) = (o.model.clone(), editor.clone(), names(&search), names(&held), held_key.clone());
    run.rounds = rounds;
    (run.runs, run.finals, run.budget, run.error) = (o.runs, o.finals, o.budget, None);
    let book = Arc::new(Book { dir, run: Mutex::new(run) });
    if !book.tree(0).is_dir() {
        std::fs::create_dir_all(book.dir.join("trees"))?;
        write(&book.tree(0), &base)?;
    }
    book.set(|r| {
        if r.trees.is_empty() {
            r.trees.push(Tree { from: 0, why: String::new(), versus: None, kept: true });
        }
    })?;
    let cx = Cx { o, editor, book, search, held, held_key, say: Arc::new(say) };
    let res = cx.steps().await;
    let spent = cx.book.spent();
    cx.book.set(|r| {
        r.spent = spent;
        r.error = res.as_ref().err().map(|e| format!("{e:#}"));
    })?;
    res?;
    Ok(cx.book.get(Run::clone))
}

impl Cx {
    async fn steps(&self) -> Result<()> {
        let (o, book, say) = (&self.o, &self.book, &self.say);
        let rounds = book.get(|r| r.rounds) as usize;
        say(&format!("run {}: {} tasks to search with, {} held out; up to {} attempts for ${:.2} at most", book.get(|r| r.id.clone()), self.search.len(), self.held.len(), self.search.len() * o.runs as usize * (rounds + 1) + self.held.len() * o.finals as usize * 2, o.budget));
        // What is there already costs nothing to go through again: `eval::run` keeps the results.
        let mut best = (0, self.measure(0, None, Step::Baseline).await?);
        for n in 1..=rounds {
            if book.get(|r| r.trees.len()) <= n {
                book.set(|r| (r.step, r.done, r.of) = (Step::Propose, 0, 0))?;
                say(&format!("{} writes candidate {n}, from {}", self.editor, if best.0 == 0 { "what is in use".into() } else { format!("candidate {}", best.0) }));
                match self.propose(best.0, &best.1).await? {
                    Ok((files, why)) => {
                        // One may be there that the record doesn't know, from a crash.
                        let _ = std::fs::remove_dir_all(book.tree(n));
                        write(&book.tree(n), &files)?;
                        say(&format!("  {}", first_line(&why)));
                        book.set(|r| r.trees.push(Tree { from: best.0, why, versus: None, kept: false }))?;
                    }
                    Err(e) => {
                        // What was found so far still counts.
                        say(&format!("  no usable candidate: {e:#}"));
                        break;
                    }
                }
            }
            let recs = self.measure(n, None, Step::Probe).await?;
            let v = eval::compare(&best.1, &recs).context("no attempt could be compared")?;
            // Costing less counts only for work that gets done: giving up early is cheap too.
            let kept = v.success >= 0.0 && (v.success > 0.0 || (v.after.0 > 0 && v.cost <= CHEAPER));
            say(&format!("  candidate {n}: solved {}/{} (before {}/{}), an attempt costs x{:.2}: {}", v.after.0, v.after.1, v.before.0, v.before.1, v.cost, if kept { "kept" } else { "dropped" }));
            book.set(|r| (r.trees[n].versus, r.trees[n].kept) = (Some(v), kept))?;
            if kept {
                best = (n, recs);
            }
        }
        let best = best.0;
        if best > 0 && book.get(|r| !r.verdicts.iter().any(|v| v.tree == best)) {
            // Turn by turn, so that a provider having a bad hour has it with both.
            let (mut old, mut new) = (vec![], vec![]);
            for runs in 1..=o.finals {
                old = self.measure(0, Some((best, runs)), Step::Decide).await?;
                new = self.measure(best, Some((best, runs)), Step::Decide).await?;
            }
            let versus = eval::compare(&old, &new).context("no held-out attempt could be compared")?;
            let others = looks(&self.held_key, &book.get(|r| r.id.clone()));
            book.set(|r| {
                let chance = limit(others + r.verdicts.len());
                r.verdicts.push(Verdict { tree: best, better: better(&versus, chance), versus, chance });
            })?;
        }
        book.set(|r| {
            // A later candidate that didn't hold up takes nothing away from one that did.
            let proven = r.verdicts.iter().rfind(|v| v.better).map(|v| v.tree);
            r.best = proven.unwrap_or(best);
            r.step = Step::Finished;
        })
    }

    /// All attempts at the search tasks with tree `n`; or, for a decision about tree `best`,
    /// the first `runs` at each held-out task. An error when some are missing: the budget or
    /// the provider's quota ran out, and the same command goes on from there.
    async fn measure(&self, n: usize, decide: Option<(usize, u32)>, step: Step) -> Result<Vec<Record>> {
        let (o, book) = (&self.o, &self.book);
        let (tasks, runs, out) = match decide {
            Some((_, runs)) => (&self.held, runs, "held"),
            None => (&self.search, o.runs, "search"),
        };
        // How far the whole step is, which for a decision is both sides and every turn.
        let (trees, of) = match decide {
            Some((best, _)) => (vec![0, best], tasks.len() * o.finals as usize * 2),
            None => (vec![n], tasks.len() * runs as usize),
        };
        same(tasks)?;
        let spent = book.spent();
        let opts = eval::Opts {
            model: o.model.clone(),
            judge: None,
            runs,
            workers: o.workers,
            out: book.dir.join(out),
            keep: false,
            exe: o.exe.clone(),
            // Never this user's own skills, hooks or memory: they would be measured along.
            env: vec![("TELAR_OFF".into(), "user".into())],
            tree: Some(book.tree(n)),
            max_cost: Some((o.budget - spent).max(0.0)),
            // A task made from someone's repository is as little trusted as that repository.
            trust: false,
            hide: [Some(&o.tasks), o.holdout.as_ref()].into_iter().flatten().cloned().collect(),
        };
        let label = if n == 0 { "in use".to_string() } else { format!("candidate {n}") };
        let fps = trees.iter().map(|n| eval::fingerprint(&book.tree(*n))).collect::<Result<Vec<_>>>()?;
        let had = eval::read_results(&opts.out).iter().filter(|r| fps.contains(&r.tree) && !eval::infra_error(r)).count().min(of);
        book.set(|r| (r.step, r.done, r.of, r.spent) = (step, had, of, spent))?;
        let (b, s) = (book.clone(), self.say.clone());
        let recs = eval::run(tasks.clone(), opts, move |r| {
            let _ = b.set(|run| (run.done, run.spent) = (run.done + 1, run.spent + r.cost + r.judged));
            s(&format!("  [{}/{of}] {label} · {} {} · {} · {:.0}s", b.get(|r| r.done), r.task, r.run, if r.pass { "solved" } else { "not solved" }, r.secs));
        })
        .await?;
        same(tasks)?;
        if let Some(r) = recs.iter().find(|r| eval::infra_error(r)) {
            bail!("{} attempts couldn't be carried out: {}. It can go on from here", recs.iter().filter(|r| eval::infra_error(r)).count(), first_line(&r.note));
        }
        if recs.len() < tasks.len() * runs as usize {
            return Err(self.broke());
        }
        Ok(recs)
    }

    fn broke(&self) -> anyhow::Error {
        anyhow::anyhow!("the budget of ${:.2} is spent. It can go on from here with a higher one", self.o.budget)
    }

    /// Asks the editor for the next candidate. The inner error: it gave nothing usable.
    async fn propose(&self, from: usize, recs: &[Record]) -> Result<Result<(Files, String)>> {
        let book = &self.book;
        let provider = Provider::resolve(&self.editor).await?;
        let old = read(&book.tree(from));
        let tried: Vec<Files> = (0..book.get(|r| r.trees.len())).map(|n| read(&book.tree(n))).collect();
        // About three characters to a token, and half of the window for the evidence.
        let room = (provider.context as usize * 3 / 2).clamp(12_000, 90_000);
        let prompt = book.get(|r| evidence(r, &book.dir.join("search"), &old, recs, room));
        let mut last = None;
        for _ in 0..3 {
            if book.spent() >= self.o.budget {
                return Err(self.broke());
            }
            let ask = match &last {
                Some(e) => format!("{prompt}\n\nYour last answer couldn't be used: {e:#}. Answer again, in the form described."),
                None => prompt.clone(),
            };
            let (reply, used) = provider.complete(&format!("evolve-{}", book.get(|r| r.id.clone())), EDITOR, ask, None).await.context("asking the editor")?;
            let cost = provider.paid(used);
            book.set(|r| (r.edits, r.spent) = (r.edits + cost, r.spent + cost))?;
            match candidate(&reply, &old).and_then(|c| if tried.contains(&c.0) { bail!("these are the same files as one that was tried already") } else { Ok(c) }) {
                Ok(c) => return Ok(Ok(c)),
                Err(e) => last = Some(e),
            }
        }
        Ok(Err(last.unwrap()))
    }
}

/// Whether the tasks are still what they were when the run started.
fn same(tasks: &[Task]) -> Result<()> {
    match tasks.iter().find(|t| eval::fingerprint(&t.dir).ok().as_ref() != Some(&t.fp)) {
        Some(t) => bail!("the test task {} was changed or deleted during the search. Start a new one, which uses the tasks as they are now", t.name),
        None => Ok(()),
    }
}

/// No fewer solved, and more solved or a lower cost beyond what chance explains.
fn better(v: &Versus, chance: f64) -> bool {
    v.after.0 > 0 && v.success >= 0.0 && ((v.success > 0.0 && v.success_p <= chance) || (v.cost < 1.0 && v.cost_p <= chance))
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or("")
}

const EDITOR: &str = "\
You improve the standing instructions of a coding agent. They are added to its system prompt and it follows them in every session, on any kind of software project. You see how it did on some sample tasks and write one better version of its instruction files.

What makes a good change:
- Look for one habit that made attempts fail or wasted requests and tokens, in more than one place if you can, and write the few words that would have prevented it.
- It has to help on projects you haven't seen. Never mention a sample task, its files, its names or its answers.
- Concrete beats general: say when to do what. \"Be careful\" and \"be efficient\" change nothing.
- Every character is sent with every request, so it costs money each time. Taking out words that don't help is a good change too. Don't repeat what the built-in instructions say.
- Leave alone what works, and don't try again what was tried before and didn't help.

The files, all optional:
- system.append.md: how to work. guardrails.md: what not to do. tools.md: how to use the tools. These three are always in the prompt.
- skills/<name>/SKILL.md: a procedure the agent loads when it needs it; only its description is always in the prompt. agents/<name>.md: a helper it can hand work to. Both start with a line ---, then `description: <when to use it>`, then a line ---, then the text.

Answer in this form, with whole files, and only those you change:
<why>One or two sentences: what you saw, and what should be different now.</why>
<file path=\"guardrails.md\">
the whole new text of the file
</file>

To drop a file that is there now, write <remove path=\"its path\"/>.";

/// The editor's answer as a whole tree, and its reason.
fn candidate(reply: &str, old: &Files) -> Result<(Files, String)> {
    let re = |s: &str| regex::Regex::new(s).expect("a fixed pattern");
    // An emoji brings some along that mean no harm, so they go and the rest stays.
    let reply = &reply.chars().filter(|c| !crate::agent::invisible(*c)).collect::<String>();
    let mut files = old.clone();
    let mut changes = 0;
    for c in re(r#"(?s)<file path="([^"]*)">\n?(.*?)</file>"#).captures_iter(reply) {
        files.insert(c[1].to_string(), format!("{}\n", c[2].trim()));
        changes += 1;
    }
    for c in re(r#"<remove path="([^"]*)"\s*/?>"#).captures_iter(reply) {
        // One that isn't there is no reason to lose the rest: small models copy the example.
        changes += files.remove(&c[1]).is_some() as usize;
    }
    if changes == 0 {
        bail!("it changes nothing: there is no <file path=\"…\">…</file> in it, and no <remove> of a file that is there");
    }
    check(&files)?;
    let why = re(r"(?s)<why>(.*?)</why>").captures(reply).map(|c| c[1].split_whitespace().collect::<Vec<_>>().join(" ")).unwrap_or_default();
    // It is printed right before the change, where a terminal code could hide that.
    Ok((files, why.chars().filter(|c| !c.is_control()).take(600).collect()))
}

/// What the editor gets to see, in about `room` characters: the instructions as they are, what
/// was tried, how each task went, and the attempts that say the most. A grader's output isn't
/// in it: that would be the answers.
fn evidence(run: &Run, search: &Path, files: &Files, recs: &[Record], room: usize) -> String {
    let mut s = format!("# The built-in instructions (you can't change these)\n\n{}\n\n# The files as they are now\n", crate::context::BASE);
    if files.is_empty() {
        s += "\n(none yet)\n";
    }
    for (path, text) in files {
        s += &format!("\n<file path=\"{path}\">\n{}\n</file>\n", text.trim());
    }
    let tried: Vec<String> = run.trees.iter().enumerate().skip(1).filter_map(|(n, t)| {
        let v = t.versus.as_ref()?;
        Some(format!("- Candidate {n}, made from {}: {} Solved {}/{} where it was {}/{}; an attempt cost x{:.2}. {}", t.from, t.why.replace('\n', " "), v.after.0, v.after.1, v.before.0, v.before.1, v.cost, if t.kept { "Kept." } else { "Dropped." }))
    }).collect();
    if !tried.is_empty() {
        s += &format!("\n# What was tried before\n\n{}\n", tried.join("\n"));
    }
    let mut by: BTreeMap<&str, Vec<&Record>> = BTreeMap::new();
    for r in recs {
        by.entry(&r.task).or_default().push(r);
    }
    let mean = |rs: &[&Record], f: fn(&Record) -> f64| rs.iter().map(|r| f(r)).sum::<f64>() / rs.len() as f64;
    s += "\n# How the sample tasks went\n\nCost is in weighted tokens: new input 1, cached input 0.1, output 5.\n\n";
    for (n, rs) in by.values().enumerate() {
        s += &format!("- Task {}: solved {} of {}, {:.0} requests, cost {:.0}\n", n + 1, rs.iter().filter(|r| r.pass).count(), rs.len(), mean(rs, |r| r.turns as f64), mean(rs, Record::weighted));
    }
    // Failures first, then the dearest; one attempt per task, so that they differ.
    let mut pick: Vec<(usize, &Record)> = by.values().enumerate().filter_map(|(n, rs)| Some((n + 1, *rs.iter().max_by(|a, b| (!a.pass, a.weighted()).partial_cmp(&(!b.pass, b.weighted())).unwrap())?))).collect();
    pick.sort_by(|(_, a), (_, b)| (!b.pass, b.weighted()).partial_cmp(&(!a.pass, a.weighted())).unwrap());
    pick.truncate(5);
    let each = room.saturating_sub(s.len()) / pick.len().max(1);
    for (n, r) in pick {
        let evs = Session::read(&search.join("home/sessions").join(&r.session)).unwrap_or_default();
        let end = match (r.pass, r.reason.as_str()) {
            (true, _) => "solved".into(),
            (_, "done") => "it said it was done, but the result was wrong or incomplete".into(),
            (_, why) => format!("not solved, ended with: {why}"),
        };
        s += &format!("\n# An attempt at task {n} ({end}, {} requests, cost {:.0})\n\n{}\n", r.turns, r.weighted(), digest(&evs, each));
    }
    s
}

/// A session as short text: every message and call, long ones cut, and the middle left out
/// when it is still more than `room` characters.
fn digest(evs: &[Ev], room: usize) -> String {
    let clip = |t: &str, n: usize| {
        let t = t.trim();
        match t.char_indices().nth(n) {
            Some((i, _)) => format!("{}… ({} characters)", &t[..i], t.chars().count()),
            None => t.to_string(),
        }
    };
    let mut lines = vec![];
    for ev in evs {
        match ev {
            Ev::User { text, note, .. } => lines.push(format!("{}: {}", if *note { "TELAR" } else { "USER" }, clip(text, 1500))),
            Ev::Assistant { text, calls, .. } => {
                if !text.trim().is_empty() {
                    lines.push(format!("AGENT: {}", clip(text, 500)));
                }
                lines.extend(calls.iter().map(|c| format!("CALL {} {}", c.name, clip(&c.args_json, 300))));
            }
            Ev::ToolResult { ok, content, .. } => lines.push(format!("{} {}", if *ok { "RESULT" } else { "FAILED" }, clip(content, if *ok { 200 } else { 500 }))),
            Ev::Usage { input, cached, output, .. } => lines.push(format!("({} new and {cached} cached tokens in, {output} out)", input.saturating_sub(*cached))),
            Ev::Compact { .. } => lines.push("TELAR shortened the conversation".into()),
            _ => {}
        }
    }
    let all: usize = lines.iter().map(|l| l.len() + 1).sum();
    if all <= room {
        return lines.join("\n");
    }
    // Two thirds from the start, one from the end.
    let fit = |mut left: usize, l: &mut dyn Iterator<Item = &String>| {
        l.take_while(|l| {
            let ok = l.len() < left;
            left = left.saturating_sub(l.len() + 1);
            ok
        }).count()
    };
    let a = fit(room * 2 / 3, &mut lines.iter());
    let b = lines.len() - fit(room / 3, &mut lines[a..].iter().rev());
    format!("{}\n[… {} lines left out …]\n{}", lines[..a].join("\n"), b - a, lines[b..].join("\n"))
}

fn load(dir: &Path) -> Option<Run> {
    serde_json::from_str(&std::fs::read_to_string(dir.join("run.json")).ok()?).ok()
}

/// Every run, newest first, and whether it is running now.
pub fn list() -> Vec<(Run, bool)> {
    let mut all: Vec<(Run, bool)> = std::fs::read_dir(runs()).into_iter().flatten().flatten().filter_map(|e| Some((load(&e.path())?, running(&e.path())))).collect();
    all.sort_by_key(|(r, _)| std::cmp::Reverse(r.started));
    all
}

fn running(dir: &Path) -> bool {
    std::fs::File::open(dir.join("lock")).is_ok_and(|f| matches!(f.try_lock_shared(), Err(std::fs::TryLockError::WouldBlock)))
}

/// The run an id or the start of one names, or the newest.
pub fn find(id: Option<&str>) -> Result<Run> {
    let mut hits = list().into_iter().map(|(r, _)| r).filter(|r| id.is_none_or(|id| r.id.starts_with(id)));
    match (hits.next(), id) {
        (Some(_), Some(id)) if hits.next().is_some() => bail!("{id:?} fits several runs; use more characters"),
        (Some(r), _) => Ok(r),
        (None, Some(id)) => bail!("no run {id:?} (see telar evolve list)"),
        (None, None) => bail!("no runs yet. Start one with: telar evolve run <tasks>"),
    }
}

/// The files of tree `n` of a run.
pub fn files(run: &Run, n: usize) -> Files {
    read(&runs().join(&run.id).join("trees").join(n.to_string()))
}

/// What differs between two trees, as a diff for people: path, old text, new text.
pub fn changes(old: &Files, new: &Files) -> Vec<(String, String, String)> {
    let mut paths: Vec<&String> = old.keys().chain(new.keys()).collect();
    paths.sort();
    paths.dedup();
    let text = |f: &Files, p: &String| f.get(p).cloned().unwrap_or_default();
    paths.into_iter().filter(|p| old.get(*p) != new.get(*p)).map(|p| (p.clone(), text(old, p), text(new, p))).collect()
}

/// Where the improvement in use is and the one before it, put right first if `apply` was cut
/// off between moving the old one away and the new one in; whether it was.
fn places() -> Result<(PathBuf, PathBuf, bool)> {
    let (now, old) = (applied(), before());
    let cut_off = !now.exists() && old.exists();
    if cut_off {
        std::fs::rename(&old, &now)?;
    }
    if let [first, ..] = &strays(&now)[..] {
        bail!("{} has {first} in it, which didn't come from here and would be lost. Move it to {}", now.display(), crate::perm::config_home().display());
    }
    Ok((now, old, cut_off))
}

/// Puts a run's best candidate in use for new sessions. `anyway` skips the questions whether
/// it was found to be better, and whether it was measured against what is in use now.
pub fn apply(run: &Run, anyway: bool) -> Result<()> {
    if run.best == 0 {
        bail!("{}", if run.step == Step::Finished { "this run found nothing better than what was in use" } else { "this run isn't finished, and has shown nothing to be better yet" });
    }
    let new = files(run, run.best);
    check(&new).context("the candidate was changed since")?;
    let (now, old, _) = places()?;
    if now.exists() && read(&now) == new {
        return Ok(()); // once more would lose the one before it
    }
    if !anyway {
        match run.verdict() {
            Some(v) if v.better => {}
            Some(_) => bail!("on the held-out tasks it was not better beyond what chance explains"),
            None => bail!("it hasn't been tried on the held-out tasks yet"),
        }
        if read(&applied()) != files(run, 0) {
            bail!("what is in use changed since this was measured, and applying it would replace that");
        }
    }
    std::fs::create_dir_all(now.parent().unwrap())?;
    let next = now.with_extension("next");
    let _ = std::fs::remove_dir_all(&next);
    write(&next, &new)?;
    if old.exists() {
        std::fs::remove_dir_all(&old)?;
    }
    if now.exists() {
        std::fs::rename(&now, &old)?;
    }
    std::fs::rename(&next, &now).with_context(|| format!("writing {}", now.display()))
}

/// Takes the improvement in use out again: back to the one before it, or to none.
pub fn undo() -> Result<bool> {
    let (now, old, back) = places()?;
    if back {
        return Ok(true);
    }
    if !now.exists() {
        bail!("no improvement is in use");
    }
    std::fs::remove_dir_all(&now)?;
    let back = old.exists();
    if back {
        std::fs::rename(&old, &now)?;
    }
    Ok(back)
}

/// Ends a run started elsewhere; it can go on later.
#[cfg(unix)]
pub fn stop(run: &Run) -> Result<()> {
    let dir = runs().join(&run.id);
    if !running(&dir) {
        return Ok(()); // the number may belong to another program by now
    }
    let pid = std::fs::read_to_string(dir.join("pid"))?;
    let ok = std::process::Command::new("kill").arg(pid.trim().parse::<u32>()?.to_string()).status()?.success();
    if ok { Ok(()) } else { bail!("couldn't stop it") }
}

/// The tasks made from sessions: name, message and check. One that can't be read has the
/// reason for its message, so that it can be put right or deleted.
pub fn own_tasks() -> Vec<(String, String, String)> {
    let mut all: Vec<_> = std::fs::read_dir(tasks()).into_iter().flatten().flatten().filter_map(|e| {
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || !e.path().join("task.toml").exists() {
            return None;
        }
        Some(match eval::load_spec(&e.path(), &name) {
            Ok(s) => (name, s.prompt, s.check.unwrap_or_default()),
            Err(e) => (name, format!("{e:#}"), String::new()),
        })
    }).collect();
    all.sort();
    all
}

/// Deletes one of them, with its copy of the project.
pub fn remove_task(name: &str) -> Result<()> {
    if !own_tasks().iter().any(|(n, ..)| n == name) {
        bail!("no task {name:?}"); // which also keeps a path from being one
    }
    Ok(std::fs::remove_dir_all(tasks().join(name))?)
}

/// The user's part of a session's first message: without the note about the machine in front,
/// and without what hooks added behind.
fn own_words(text: &str) -> String {
    let mut t = text.strip_prefix("<env>").and_then(|t| t.split_once("</env>")).map_or(text, |t| t.1).trim();
    while let Some(i) = t.rfind("\n\n<hook_context>\n").filter(|_| t.ends_with("</hook_context>")) {
        t = t[..i].trim_end();
    }
    t.to_string()
}

/// Makes a task from a session: its first message, the project as it was then, and `check`, a
/// command that succeeds when the work is done. Returns its folder.
pub async fn task_from(session: &Path, check: &str, name: Option<&str>) -> Result<PathBuf> {
    let evs = Session::read(session)?;
    let cwd = evs.iter().find_map(|e| if let Ev::SessionStart { cwd, .. } = e { Some(cwd.clone()) } else { None }).context("the session has no start")?;
    let prompt = evs.iter().find_map(|e| if let Ev::User { text, note: false, .. } = e { Some(text.clone()) } else { None }).context("the session has no message")?;
    let crate::checkpoint::Then::At(commit) = crate::checkpoint::at_message(&evs, 0).context("the session has no message")? else {
        bail!("there is no snapshot from before that session's changes, so the project can't be put back to how it was");
    };
    let prompt = own_words(&prompt);
    let words: Vec<String> = prompt.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).take(5).map(str::to_lowercase).collect();
    let name = name.map(String::from).unwrap_or_else(|| {
        // Not every language has letters for a plain folder name.
        let name = if words.is_empty() { "task".into() } else { words.join("-") };
        (1..).map(|n| if n == 1 { name.clone() } else { format!("{name}-{n}") }).find(|n| !tasks().join(n).exists()).unwrap()
    });
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
        bail!("give the task a name (--name)");
    }
    let dir = tasks().join(&name);
    if dir.exists() {
        bail!("there is a task {name:?} already (--name gives this one another)");
    }
    let tmp = tasks().join(format!(".{name}.new"));
    let _ = std::fs::remove_dir_all(&tmp);
    crate::session::private(&tasks())?;
    std::fs::create_dir_all(tmp.join("repo"))?;
    crate::checkpoint::Checkpoints::new(&data_home(), Path::new(&cwd)).copy_to(&commit, &tmp.join("repo")).await.context("the snapshot from before the session is gone")?;
    let mut t = toml::Table::new();
    t.insert("prompt".into(), prompt.into());
    t.insert("check".into(), check.into());
    std::fs::write(tmp.join("task.toml"), toml::to_string_pretty(&t)?)?;
    std::fs::rename(&tmp, &dir)?;
    Ok(dir)
}

impl std::fmt::Display for Run {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        writeln!(f, "Run {} · {} · {} tasks, {} held out · ${:.2} of ${:.2} spent", self.id, self.model, self.search.len(), self.held.len(), self.spent, self.budget)?;
        for (n, t) in self.trees.iter().enumerate().skip(1) {
            let how = t.versus.as_ref().map_or("not measured yet".into(), |v| format!("solved {}/{} (before {}/{}), an attempt costs x{:.2}, {}", v.after.0, v.after.1, v.before.0, v.before.1, v.cost, if t.kept { "kept" } else { "dropped" }));
            writeln!(f, "  {n}. {}\n     {how}", first_line(&t.why))?;
        }
        if let Some(e) = &self.error {
            write!(f, "\nIt stopped: {e}")?;
        } else if let Some(v) = self.verdict() {
            let end = if v.better { "Better on the held-out tasks. Read it with `telar evolve show`, use it with `telar evolve apply`." } else { "Not shown to be better on the held-out tasks, so it isn't worth applying." };
            write!(f, "\nCandidate {} on the held-out tasks:\n{}\n\n{end}", v.tree, v.versus)?;
        } else if self.step == Step::Finished {
            write!(f, "\nNo candidate was better than what is in use.")?;
        } else {
            write!(f, "\nNot finished: {} of {} attempts of this step are done.", self.done, self.of)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chance_gets_no_more_room_with_every_look() {
        assert!((0..50).map(limit).sum::<f64>() <= CHANCE);
        // Two tasks with two attempts a side can be dealt out in 36 ways, 2 of them this far apart.
        assert!((smallest_p(2, 2) - 2.0 / 36.0).abs() < 1e-12 && (smallest_p(1, 3) - 0.1).abs() < 1e-12);
        assert!(smallest_p(1, 3) > limit(0) && smallest_p(2, 3) <= limit(0));
        let v = |after, cost| Versus { tasks: 2, before: (0, 6), after: (after, 6), success: after as f64 / 6.0, success_p: 0.9, cost, cost_p: 0.001, per_solved: (None, None) };
        assert!(better(&v(1, 0.5), 0.05) && !better(&v(0, 0.2), 0.05), "giving up is cheap, not better");
    }

    #[test]
    fn a_first_message_is_only_what_the_user_wrote() {
        assert_eq!(own_words("<env>\nos: linux\n</env>\n\nWhat does </env> do?\n\n<hook_context>\na\n</hook_context>\n\n<hook_context>\nb\n</hook_context>"), "What does </env> do?");
        assert_eq!(own_words("Plain"), "Plain");
    }

    #[test]
    fn a_candidate_holds_instructions_and_nothing_that_runs() {
        let old = Files::from([("tools.md".to_string(), "Old.\n".to_string())]);
        let skill = "<file path=\"skills/find-cause/SKILL.md\">\n---\ndescription: When a test fails\n---\nRead the assertion first.\n</file>";
        let (files, why) = candidate(&format!("Here:\n<why>It guessed.</why>\n<file path=\"guardrails.md\">\nDon't guess.\n</file>\n{skill}\n<remove path=\"tools.md\"/>"), &old).unwrap();
        assert_eq!((files.keys().map(String::as_str).collect::<Vec<_>>(), why.as_str(), files["guardrails.md"].as_str()), (vec!["guardrails.md", "skills/find-cause/SKILL.md"], "It guessed.", "Don't guess.\n"));
        let (files, _) = candidate("<file path=\"guardrails.md\">Don't guess.</file><remove path=\"system.append.md\"/>", &old).unwrap();
        assert_eq!(files.len(), 2, "a removal of nothing doesn't lose the rest");
        let long = "x".repeat(MAX_CHARS);
        for (reply, says) in [
            ("I would change tools.md.", "there is no <file"),
            ("<remove path=\"guardrails.md\"/>", "it changes nothing"),
            ("<file path=\"hooks.json\">{}</file>", "not a file you can write"),
            ("<file path=\"settings.json\">{}</file>", "not a file you can write"),
            ("<file path=\"system.md\">x</file>", "not a file you can write"),
            ("<file path=\"skills/a/run.sh\">x</file>", "not a file you can write"),
            ("<file path=\"skills/../SKILL.md\">x</file>", "not a file you can write"),
            ("<file path=\"/etc/agents/a.md\">x</file>", "not a file you can write"),
            ("<file path=\"agents/a.md\">---\ndescription: x\nmodel: acp/claude\n---\nx</file>", "`model` is not allowed"),
            ("<file path=\"skills/a/SKILL.md\">---\nname: deploy\ndescription: x\n---\nx</file>", "`name` is not allowed"),
            ("<file path=\"agents/a.md\">do it</file>", "has to start with ---"),
            ("<file path=\"guardrails.md\"> </file>", "is empty"),
            ("<file path=\"guardrails.md\">a\u{1b}[8mhidden</file>", "control characters"),
            (&format!("<file path=\"guardrails.md\">{long}</file>"), "the limit is"),
        ] {
            let e = format!("{:#}", candidate(reply, &old).unwrap_err());
            assert!(e.contains(says), "{reply:.60}: {e}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_a_trees_own_text_files_are_read() {
        let d = tempfile::tempdir().unwrap();
        let t = d.path().join("t");
        write(&t, &Files::from([("guardrails.md".into(), "a".into()), ("agents/b.md".into(), "b".into())])).unwrap();
        std::fs::write(t.join("hooks.json"), "{}").unwrap();
        std::fs::write(d.path().join("secret"), "s").unwrap();
        std::os::unix::fs::symlink(d.path().join("secret"), t.join("tools.md")).unwrap();
        assert_eq!(read(&t).into_keys().collect::<Vec<_>>(), ["agents/b.md", "guardrails.md"]);
        assert!(read(&d.path().join("none")).is_empty());
    }

    #[test]
    fn better_needs_more_than_chance_and_no_loss() {
        let v = |success, success_p, cost, cost_p| Versus { tasks: 5, before: (5, 10), after: (5, 10), success, success_p, cost, cost_p, per_solved: (None, None) };
        assert!(better(&v(0.2, 0.01, 1.3, 0.2), 0.05), "solves more");
        assert!(better(&v(0.0, 1.0, 0.8, 0.01), 0.05), "costs less");
        assert!(!better(&v(-0.1, 0.5, 0.5, 0.001), 0.05), "cheap because it gives up");
        assert!(!better(&v(0.2, 0.2, 0.9, 0.3), 0.05), "may be nothing");
        assert!(!better(&v(0.0, 1.0, 0.8, 0.04), 0.025), "a second look needs more");
    }

    #[test]
    fn a_digest_keeps_both_ends_and_its_size() {
        let say = |t: String| Ev::Assistant { text: t, calls: vec![], stopped: false };
        let evs: Vec<Ev> = (0..200).map(|i| say(format!("step {i} {}", "x".repeat(40)))).collect();
        let d = digest(&evs, 3000);
        assert!(d.len() < 3100 && d.contains("step 0 ") && d.contains("step 199 ") && d.contains("lines left out"), "{} {d:.80}", d.len());
        assert!(!digest(&evs[..3], 3000).contains("left out"));
        assert!(digest(&[say("é".repeat(9000))], 100).contains("9000") || digest(&[say("é".repeat(9000))], 100).contains("left out"));
    }
}
