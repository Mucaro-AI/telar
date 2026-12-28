//! Sessions: one append-only JSONL event log per session. The same events are the
//! headless contract (`telar run --json`), the UI stream and the eval input.
//! Resume and fork rebuild the conversation from this one file.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use crate::image::Image;
use crate::providers::{Call, Msg};

/// In order: the later one wins when hooks disagree.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    Allow,
    Ask,
    Deny,
}

/// Every event Telar emits. `TextDelta` streams to clients but is not logged
/// (the finished `Assistant` event carries the same text); neither is `ReasoningDelta`,
/// which is only for watching.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Ev {
    SessionStart {
        session: String,
        model: String,
        cwd: String,
        mode: String,
        trusted: bool,
        from: Option<String>,
        #[serde(default)]
        profile: String,
        /// For a session in a git worktree: the checkout it was made from.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        repo: Option<String>,
    },
    /// Status vocabulary shared with the UI, ACP and OSC 7501 (see PLAN §7).
    Status { state: State },
    User {
        text: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Image>,
        /// Telar wrote it, not the user: a nudge, a hook's reason, a failed check. The model gets
        /// it as any other message, and it counts as one for a rewind.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        note: bool,
    },
    TextDelta { text: String },
    /// What the model thinks before it answers. Empty text: it is thinking, with nothing to
    /// show yet. Never part of the conversation.
    ReasoningDelta { text: String },
    Assistant {
        text: String,
        calls: Vec<Call>,
        /// The user stopped the reply here, so it can end in the middle of a sentence. The calls
        /// it may have been about to make aren't in it.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        stopped: bool,
    },
    ToolResult {
        id: String,
        name: String,
        ok: bool,
        content: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        images: Vec<Image>,
    },
    Permission { tool: String, arg: String, decision: Decision, reason: String },
    /// Files snapshotted into the shadow repo before this turn's first change (`telar undo`).
    /// Turn 0: before the user put files back.
    Checkpoint { turn: u32, commit: String },
    /// This session goes on from before the user's message number `before` (counted from 0) of
    /// the session in `from`, which stays a conversation of its own.
    Rewind { before: usize },
    /// What the small model named the session after its first reply, and what that used.
    Title { title: String, model: String, input: u64, cached: u64, output: u64, cost: Option<f64> },
    /// `ask_user`: the run waits for an answer (a stdin line when headless).
    Question { question: String, options: Vec<String> },
    /// The answer to the `submit_plan` call `id`, with the plan as it stands: `allow` ended plan
    /// mode and the session goes on in `mode`, `deny` asks for changes (`comment`), and `ask`
    /// means nobody was there to answer, so the run ended with the plan.
    Plan {
        id: String,
        plan: String,
        decision: Decision,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        mode: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        comment: Option<String>,
    },
    /// A finish check: `verify` (command), `schema` (--output-schema) or `goal` (reviewer).
    /// Also `checkpoint`, once and only when it failed: changes can't be undone, and why.
    Check { kind: String, ok: bool, detail: String },
    Usage { input: u64, cached: u64, output: u64, cost: Option<f64> },
    Done {
        reason: String,
        turns: u32,
        input: u64,
        cached: u64,
        output: u64,
        cost: f64,
        /// The final message parsed as JSON, when --output-schema was given and it matched.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
    },
    Error { message: String },
    /// Something the user should know that doesn't stop the run.
    Notice { message: String },
    /// Edit calls the user reverted from the app's review, by call id.
    Reverted { ids: Vec<String> },
    /// A hook from the harness tree ran: its exit code (None if it timed out) and
    /// its stdout, or stderr when it failed.
    Hook { event: String, command: String, code: Option<i32>, output: String },
    /// An event from a subagent started by the `task` call `id`.
    Subagent { id: String, agent: String, ev: Box<Ev> },
    /// Context control (`compact.rs`): `elide` sends old tool results as digests,
    /// `summary` replaces messages before `upto` with `summary`; `failed` carries the
    /// error in `summary`. `before` and `after` are the context size in tokens (after is
    /// an estimate); `cost` is the summarizer's.
    Compact {
        kind: String,
        upto: usize,
        before: u64,
        after: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
    },
    /// The model `from` failed before answering (`error`), so the session goes on with
    /// `to`, the next model in the `fallback` setting. Empty `error`: the user switched.
    Fallback { from: String, to: String, error: String },
    /// The model's reply failed or broke off with `error` and is asked for again: the text deltas
    /// since the last finished message don't count. Also when a reply got stuck repeating
    /// itself: the message that follows is the part before the repeats. `wait`: the seconds until
    /// it is asked again, when Telar waits before it does.
    Retry {
        error: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        wait: Option<u64>,
    },
    /// An MCP server's state at session start.
    Mcp { server: String, ok: bool, tools: usize, error: Option<String> },
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Idle,
    Working,
    BlockedPermission,
    BlockedQuestion,
    Done,
    Error,
}

impl Ev {
    /// The pictures an event brings, a subagent's too.
    pub fn images(&mut self) -> &mut [Image] {
        match self {
            Ev::User { images, .. } | Ev::ToolResult { images, .. } => images,
            Ev::Subagent { ev, .. } => ev.images(),
            _ => &mut [],
        }
    }
}

pub struct Session {
    pub id: String,
    pub dir: PathBuf,
    file: std::fs::File,
    /// Held for as long as the session is open, so another process can tell (`running`).
    _lock: Option<Locked>,
}

/// A locked file. Closing it isn't enough to unlock while a command is being started, which
/// holds a copy.
pub(crate) struct Locked(pub std::fs::File);

impl Drop for Locked {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// `$TELAR_HOME`, else `$XDG_DATA_HOME/telar`, else `~/.local/share/telar`.
pub fn data_home() -> PathBuf {
    if let Some(h) = std::env::var_os("TELAR_HOME") {
        return h.into();
    }
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local/share"));
    base.join("telar")
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| ".".into())
}

pub fn new_id() -> String {
    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap();
    format!("{:x}{:04x}", t.as_millis(), (t.subsec_nanos() ^ std::process::id()) & 0xffff)
}

/// When the session `id` was made, in milliseconds since 1970: its id begins with that.
pub fn made(id: &str) -> Option<i64> {
    i64::from_str_radix(id.get(..id.len().checked_sub(4)?)?, 16).ok()
}

/// Creates a folder of Telar's data that only the user may look into: it holds conversations
/// and copies of project files.
pub(crate) fn private(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    // As good as before where the file system has no permissions.
    #[cfg(unix)]
    let _ = std::fs::set_permissions(dir, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    Ok(())
}

impl Session {
    pub fn create(root: &Path) -> Result<Self> {
        let id = new_id();
        private(&root.join("sessions")).with_context(|| format!("creating {}", root.join("sessions").display()))?;
        let dir = root.join("sessions").join(&id);
        private(&dir).with_context(|| format!("creating {}", dir.display()))?; // also once it is in the trash
        let file = std::fs::OpenOptions::new().create(true).read(true).append(true).open(dir.join("events.jsonl"))?;
        // No lock file at all, where the file system has no locks: `running` then can't say.
        let lock = std::fs::File::create(dir.join(LOCK)).ok().filter(|f| f.try_lock().is_ok());
        if lock.is_none() {
            let _ = std::fs::remove_file(dir.join(LOCK));
        }
        Ok(Self { id, dir, file, _lock: lock.map(Locked) })
    }

    /// Whether the session in folder `dir` is open somewhere, in this process or another. None
    /// when that is unknown: sessions from before Telar locked them have no lock file.
    pub fn running(dir: &Path) -> Option<bool> {
        let f = std::fs::File::open(dir.join(LOCK)).ok()?;
        match f.try_lock_shared() {
            Ok(()) => Some(false),
            Err(std::fs::TryLockError::WouldBlock) => Some(true),
            Err(std::fs::TryLockError::Error(_)) => None,
        }
    }

    /// Finds a session by id or unique id prefix.
    pub fn find(root: &Path, id: &str) -> Result<PathBuf> {
        let sessions = root.join("sessions");
        let all: Vec<_> = std::fs::read_dir(&sessions).map(|r| r.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect()).unwrap_or_default();
        let hit: Vec<_> = all.iter().filter(|s| s.starts_with(id)).collect();
        match hit.as_slice() {
            [one] => Ok(sessions.join(one)),
            [] => anyhow::bail!("no session matches {id:?} (see telar sessions)"),
            _ => anyhow::bail!("{id:?} matches {} sessions; use more characters", hit.len()),
        }
    }

    /// The newest session of the folder `cwd`, one in a worktree of it included. Never one of
    /// another folder, not even a parent: `undo` and `--resume` would act on files nobody meant.
    pub fn last(root: &Path, cwd: &Path) -> Result<PathBuf> {
        let mut all: Vec<PathBuf> = std::fs::read_dir(root.join("sessions")).map(|r| r.filter_map(|e| e.ok()).map(|e| e.path()).collect()).unwrap_or_default();
        all.sort();
        let mut newest = None;
        for dir in all.into_iter().rev() {
            let mut first = String::new();
            let read = std::fs::File::open(dir.join("events.jsonl")).and_then(|f| std::io::BufRead::read_line(&mut std::io::BufReader::new(f), &mut first));
            let (Ok(_), Ok(Ev::SessionStart { cwd: at, repo, .. })) = (read, serde_json::from_str(&first)) else { continue };
            if cwd == Path::new(&at) || repo.is_some_and(|r| cwd == Path::new(&r)) {
                return Ok(dir);
            }
            newest.get_or_insert((dir, at));
        }
        match newest {
            Some((dir, at)) => anyhow::bail!("no session in {} yet. The newest one is {}, in {at}; give its id to use that one", cwd.display(), dir.file_name().unwrap_or_default().to_string_lossy()),
            None => anyhow::bail!("no sessions yet. Start one with: telar run \"...\""),
        }
    }

    /// The events in a session's log. Lines that can't be read are left out; `load` counts them.
    pub fn read(dir: &Path) -> Result<Vec<Ev>> {
        Ok(Self::load(dir)?.0)
    }

    /// The events, and how many lines couldn't be read: a crash or a full disk can cut a line
    /// short, and that must not take the rest of the session along. An error when no line can.
    pub fn load(dir: &Path) -> Result<(Vec<Ev>, usize)> {
        let log = dir.join("events.jsonl");
        let bytes = std::fs::read(&log).with_context(|| format!("reading {}", log.display()))?;
        let (mut evs, mut bad) = (vec![], 0);
        for line in bytes.split(|b| *b == b'\n') {
            // Older versions could put two events on one line.
            for ev in serde_json::Deserializer::from_slice(line).into_iter::<Ev>() {
                match ev {
                    Ok(mut ev) => {
                        ev.images().iter_mut().for_each(|i| *i = Image::open(dir, &i.file));
                        evs.push(ev);
                    }
                    Err(_) => {
                        bad += 1;
                        break;
                    }
                }
            }
        }
        if evs.is_empty() && bad > 0 {
            anyhow::bail!("{} can't be read: none of its {bad} lines is an event", log.display());
        }
        if bad > 0 {
            // They count messages, and with some of them gone would cut in the wrong place.
            evs.retain(|e| !matches!(e, Ev::Compact { .. }));
        }
        Ok((evs, bad))
    }

    /// Appends one event to a session's log from outside its run (the app's review).
    pub fn append(dir: &Path, ev: &Ev) -> Result<()> {
        add_line(&std::fs::OpenOptions::new().read(true).append(true).open(dir.join("events.jsonl"))?, ev)
    }

    pub fn log(&mut self, ev: &Ev) -> Result<()> {
        let inner = if let Ev::Subagent { ev, .. } = ev { ev } else { ev };
        if matches!(inner, Ev::TextDelta { .. } | Ev::ReasoningDelta { .. }) {
            return Ok(());
        }
        ev.clone().images().iter().try_for_each(|i| i.keep(&self.dir))?;
        add_line(&self.file, ev)
    }

    /// The plan the user approved, as `plan.md` in the session's folder.
    pub fn save_plan(&self, plan: &str) -> Result<()> {
        let f = self.dir.join("plan.md");
        std::fs::write(&f, redact(plan)).with_context(|| format!("writing {}", f.display()))
    }

    /// The provider body of the latest turn, for `telar debug prompt`: exact, but for the
    /// data of pictures.
    /// Headers (which may hold keys) are never written.
    pub fn save_request(&self, body: &serde_json::Value) -> Result<()> {
        std::fs::write(self.dir.join("last_request.json"), redact(&serde_json::to_string_pretty(&crate::providers::codec::without_images(body))?).as_bytes())?;
        Ok(())
    }
}

const LOCK: &str = "lock";

/// Adds one event to a log opened for reading and appending. The line goes out in one write,
/// so that two writers can't mix theirs. After a line that was cut short it starts a new one.
fn add_line(mut file: &std::fs::File, ev: &Ev) -> Result<()> {
    let mut last = [b'\n'];
    if file.seek(SeekFrom::End(0))? > 0 {
        file.seek(SeekFrom::End(-1))?;
        file.read_exact(&mut last)?;
    }
    let cut = if last == [b'\n'] { "" } else { "\n" };
    file.write_all(format!("{cut}{}\n", redact(&serde_json::to_string(ev)?)).as_bytes())?;
    Ok(())
}

/// Tells the user about lines `Session::load` couldn't read.
pub fn skipped(bad: usize) -> Option<Ev> {
    let lines = if bad == 1 { "1 line".into() } else { format!("{bad} lines") };
    (bad > 0).then(|| Ev::Notice { message: format!("{lines} of this session's log couldn't be read, so part of the conversation may be missing.") })
}

/// Secret-looking environment values (by name, as scrubbed from subprocesses) and
/// common token shapes are replaced before anything is written to disk or stdout.
static SECRETS: LazyLock<(Vec<(String, String)>, regex::Regex)> = LazyLock::new(|| {
    let mut vals: Vec<(String, String)> = std::env::vars().filter(|(k, v)| crate::workspace::secret(k) && v.len() >= 8 && !v.starts_with('/')).flat_map(|(k, v)| spellings(&k, &v)).collect();
    vals.sort_by_key(|(v, _)| std::cmp::Reverse(v.len())); // longest first, so a value inside another can't split it
    let shapes = regex::Regex::new(concat!(
        r"\bsk-[A-Za-z0-9_\-]{20,}|\bgh[pousr]_[A-Za-z0-9]{36,}|\bgithub_pat_[A-Za-z0-9_]{40,}|\bAKIA[0-9A-Z]{16}|\bxox[abprs]-[A-Za-z0-9-]{10,}",
        r"|-----BEGIN [A-Z ]*PRIVATE KEY-----.*?-----END [A-Z ]*PRIVATE KEY-----|(?i:bearer)\s+[A-Za-z0-9._~+/\-]{20,}=*",
    ))
    .unwrap();
    (vals, shapes)
});

/// A secret as it can stand in what is written: plain, and with the quotes, backslashes and
/// newlines in it escaped, once for the event's JSON and again for a call's arguments in it.
fn spellings(name: &str, value: &str) -> Vec<(String, String)> {
    let mut all = vec![value.to_string()];
    for i in 0..2 {
        let quoted = serde_json::Value::from(all[i].as_str()).to_string();
        all.push(quoted[1..quoted.len() - 1].to_string());
    }
    all.dedup();
    all.into_iter().map(|v| (v, format!("[redacted:{name}]"))).collect()
}

// ponytail: env values and a fixed list of token shapes; entropy-based detection
// (gitleaks-style rules) if real leaks get past this.
/// Secrets loaded after startup (the keyring), redacted like environment values.
static EXTRA: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());

pub fn add_secret(name: &str, value: &str) {
    let mut x = EXTRA.lock().unwrap();
    if value.len() >= 8 && !x.iter().any(|(v, _)| v == value) {
        x.extend(spellings(name, value));
        x.sort_by_key(|(v, _)| std::cmp::Reverse(v.len()));
    }
}

pub fn redact(s: &str) -> String {
    let (vals, shapes) = &*SECRETS;
    let mut out = s.to_string();
    for (v, label) in EXTRA.lock().unwrap().iter().chain(vals) {
        if out.contains(v.as_str()) {
            out = out.replace(v.as_str(), label);
        }
    }
    shapes.replace_all(&out, "[redacted]").into_owned()
}

/// The tool calls in `msgs` that have no result, which providers reject for good. Each
/// comes with the index its result belongs at: after the results its turn did get.
pub fn open_calls(msgs: &[Msg]) -> Vec<(usize, Call)> {
    let mut open = vec![];
    for (i, m) in msgs.iter().enumerate() {
        let Msg::Assistant { calls, .. } = m else { continue };
        let mut left = calls.clone();
        let mut at = i + 1;
        for (j, m) in msgs.iter().enumerate().skip(i + 1) {
            match m {
                _ if left.is_empty() => break,
                Msg::ToolResult { id, .. } => {
                    at += usize::from(at == j);
                    if let Some(k) = left.iter().position(|c| c.id == *id) {
                        left.remove(k);
                    }
                }
                // Some local models use the same ids in every turn.
                Msg::Assistant { calls, .. } => left.retain(|c| {
                    let reused = calls.iter().any(|d| d.id == c.id);
                    if reused {
                        open.push((at, c.clone()));
                    }
                    !reused
                }),
                Msg::User(..) => {}
            }
        }
        open.extend(left.into_iter().map(|c| (at, c)));
    }
    open
}

/// Where what belongs to the user's message at `at` begins: a slash command's `!` lines run
/// before it is logged, and so does the checkpoint before them.
pub(crate) fn begins(evs: &[Ev], at: usize) -> usize {
    let ended = |e: &Ev| matches!(e, Ev::User { .. } | Ev::Assistant { .. } | Ev::ToolResult { .. } | Ev::Done { .. } | Ev::Status { state: State::Idle | State::Done | State::Error });
    match evs[..at].iter().rposition(ended) {
        // Telar was killed during that call, so the checkpoint is the call's.
        Some(i) if matches!(&evs[i], Ev::Assistant { calls, .. } if !calls.is_empty()) => at,
        i => i.map_or(0, |i| i + 1),
    }
}

/// What a session that goes on from an earlier one takes over from its log `evs`: the
/// conversation, not the status or permission events. With `before`, only what came before the
/// user's message with that number. `cwd` is where the new session runs: the checkpoints of
/// another folder mean nothing there.
pub fn carried(evs: Vec<Ev>, before: Option<usize>, cwd: &Path) -> Vec<Ev> {
    let here = evs.iter().any(|e| matches!(e, Ev::SessionStart { cwd: c, .. } if Path::new(c) == cwd));
    let cut = before.and_then(|n| evs.iter().enumerate().filter(|(_, e)| matches!(e, Ev::User { .. })).nth(n)).map_or(evs.len(), |(at, _)| begins(&evs, at));
    let mut out: Vec<Ev> = before.map(|before| Ev::Rewind { before }).into_iter().collect();
    for (i, ev) in evs.into_iter().enumerate() {
        let keep = match &ev {
            Ev::Reverted { .. } => true, // also when an earlier edit was reverted later on
            _ if i >= cut => false,
            Ev::User { .. } | Ev::Assistant { .. } | Ev::ToolResult { .. } | Ev::Compact { .. } | Ev::Plan { .. } => true,
            // So a subagent's edits can still be reverted.
            Ev::Subagent { ev, .. } => matches!(**ev, Ev::Assistant { .. } | Ev::ToolResult { .. }),
            // A failed one tells that there is no going back to that point.
            Ev::Check { kind, .. } => here && kind == "checkpoint",
            Ev::Checkpoint { .. } => here,
            _ => false,
        };
        if keep {
            out.push(ev);
        }
    }
    out
}

/// Rebuilds the model-facing conversation from a session's events. A call left without a
/// result (Telar was killed, or an older version stopped) gets one here, always in the same
/// place, so the indexes in `Compact` events mean the same live and resumed.
pub fn messages(events: &[Ev]) -> Vec<Msg> {
    let mut called = std::collections::HashSet::new();
    let mut msgs: Vec<Msg> = events
        .iter()
        .filter_map(|e| match e {
            Ev::User { text, images, .. } => Some(Msg::User(text.clone(), images.clone())),
            Ev::Assistant { text, calls, .. } => {
                called.extend(calls.iter().map(|c| &c.id));
                Some(Msg::Assistant { text: text.clone(), calls: calls.clone() })
            }
            // Its call was on a line that couldn't be read: providers reject a result alone.
            Ev::ToolResult { id, .. } if !called.contains(id) => None,
            Ev::ToolResult { id, name, content, images, .. } => Some(Msg::ToolResult { id: id.clone(), name: name.clone(), content: content.clone(), images: images.clone() }),
            _ => None,
        })
        .collect();
    let mut open = open_calls(&msgs);
    open.sort_by_key(|(at, _)| *at);
    for (at, c) in open.into_iter().rev() {
        let content = match c.name.as_str() {
            "submit_plan" => "No answer: the session ended before the user answered this plan, so it is not approved.",
            _ => "No result: the session ended before this finished. It may have run in part.",
        };
        msgs.insert(at, Msg::ToolResult { id: c.id, name: c.name, content: content.into(), images: vec![] });
    }
    msgs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calls_without_a_result_get_one_where_it_belongs() {
        let user = |t: &str| Ev::User { text: t.into(), images: vec![], note: false };
        let calls = |ids: &[&str]| Ev::Assistant { text: String::new(), calls: ids.iter().map(|i| Call { id: i.to_string(), name: "bash".into(), args_json: "{}".into() }).collect(), stopped: false };
        let result = |id: &str| Ev::ToolResult { id: id.into(), name: "bash".into(), ok: true, content: "real".into(), images: vec![] };
        let shape = |evs: &[Ev]| -> Vec<String> {
            messages(evs).iter().map(|m| match m {
                Msg::User(t, _) => t.clone(),
                Msg::Assistant { calls, .. } => calls.iter().map(|c| c.id.as_str()).collect::<Vec<_>>().join("+"),
                Msg::ToolResult { id, content, .. } => format!("{id}:{}", if content == "real" { "real" } else { "none" }),
            }).collect()
        };
        // Stopped in the first turn, and killed in the last one.
        assert_eq!(shape(&[user("x"), calls(&["1", "2", "3"]), result("1"), user("y"), calls(&["4"])]), ["x", "1+2+3", "1:real", "2:none", "3:none", "y", "4", "4:none"]);
        // The same id in every turn, and an outside agent's results after its next call.
        assert_eq!(shape(&[calls(&["0"]), user("x"), calls(&["0"]), result("0")]), ["0", "0:none", "x", "0", "0:real"]);
        assert_eq!(shape(&[calls(&["1"]), calls(&["2"]), result("1"), result("2")]), ["1", "2", "1:real", "2:real"]);
    }

    #[test]
    fn a_damaged_log_loses_only_the_damaged_line() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Session::create(d.path()).unwrap();
        let user = |t: &str| Ev::User { text: t.into(), images: vec![], note: false };
        let calls = |id: &str| Ev::Assistant { text: "é".into(), calls: vec![Call { id: id.into(), name: "read".into(), args_json: "{}".into() }], stopped: false };
        let result = |id: &str| Ev::ToolResult { id: id.into(), name: "read".into(), ok: true, content: "x".into(), images: vec![] };
        s.log(&user("a day of work")).unwrap();
        // Cut in the middle of a character, by a full disk. Both ways to append go on after it.
        let torn = serde_json::to_string(&calls("1")).unwrap();
        s.file.write_all(&torn.as_bytes()[..torn.find('é').unwrap() + 1]).unwrap();
        s.log(&result("1")).unwrap();
        s.file.write_all(b"{\"type\":").unwrap();
        Session::append(&s.dir, &Ev::Reverted { ids: vec!["1".into()] }).unwrap();
        s.log(&Ev::Compact { kind: "summary".into(), upto: 2, before: 9, after: 1, cost: None, summary: Some("s".into()) }).unwrap();
        // What an older version left when two writers mixed.
        s.file.write_all(format!("{0}{0}\n\n", serde_json::to_string(&user("both")).unwrap()).as_bytes()).unwrap();

        let (evs, bad) = Session::load(&s.dir).unwrap();
        assert_eq!((evs.len(), bad), (5, 2), "{evs:?}");
        assert!(matches!(skipped(bad), Some(Ev::Notice { message }) if message.starts_with("2 lines")));
        assert!(!evs.iter().any(|e| matches!(e, Ev::Compact { .. })));
        assert_eq!(messages(&evs).len(), 3, "the result without its call is left out");

        std::fs::write(s.dir.join("events.jsonl"), "{\"type\":\"us").unwrap();
        assert!(Session::load(&s.dir).is_err(), "a log with nothing in it to read is not an empty session");
    }

    #[test]
    fn two_writers_keep_their_lines_apart() {
        let d = tempfile::tempdir().unwrap();
        let mut s = Session::create(d.path()).unwrap();
        let dir = s.dir.clone();
        let other = std::thread::spawn(move || (0..2000).for_each(|_| Session::append(&dir, &Ev::Reverted { ids: vec!["x".into()] }).unwrap()));
        (0..2000).for_each(|i| s.log(&Ev::User { text: i.to_string(), images: vec![], note: false }).unwrap());
        other.join().unwrap();
        let text = std::fs::read_to_string(s.dir.join("events.jsonl")).unwrap();
        assert!(text.lines().count() >= 4000 && text.lines().all(|l| l.is_empty() || serde_json::from_str::<Ev>(l).is_ok()));
    }

    #[test]
    fn a_session_is_running_while_it_is_open() {
        let d = tempfile::tempdir().unwrap();
        let s = Session::create(d.path()).unwrap();
        let dir = s.dir.clone();
        assert_eq!(Session::running(&dir), Some(true));
        drop(s);
        assert_eq!(Session::running(&dir), Some(false));
        std::fs::remove_file(dir.join(LOCK)).unwrap();
        assert_eq!(Session::running(&dir), None, "from before the lock");
    }

    #[test]
    fn redacts_values_that_json_escapes() {
        let key = "pa\"ss\\wo\nrd-test";
        add_secret("ODD_KEY", key);
        let args = serde_json::json!({"command": format!("login {key}")}).to_string();
        let ev = Ev::Assistant { text: format!("it is {key}"), calls: vec![Call { id: "1".into(), name: "bash".into(), args_json: args }], stopped: false };
        let line = redact(&serde_json::to_string(&ev).unwrap());
        let Ok(Ev::Assistant { text, calls, .. }) = serde_json::from_str(&line) else { panic!("{line}") };
        assert_eq!((text.as_str(), calls[0].args_json.as_str()), ("it is [redacted:ODD_KEY]", r#"{"command":"login [redacted:ODD_KEY]"}"#));
        assert_eq!(redact(key), "[redacted:ODD_KEY]");
    }

    #[test]
    fn a_rewound_session_takes_over_what_came_before_the_message() {
        let start = Ev::SessionStart { session: "s".into(), model: "m".into(), cwd: "/p".into(), mode: "ask".into(), trusted: false, from: None, profile: String::new(), repo: None };
        let user = |t: &str| Ev::User { text: t.into(), images: vec![], note: false };
        let cp = |c: &str| Ev::Checkpoint { turn: 1, commit: c.into() };
        let sub = |ev: Ev| Ev::Subagent { id: "t".into(), agent: "a".into(), ev: Box::new(ev) };
        let result = Ev::ToolResult { id: "1".into(), name: "edit".into(), ok: true, content: "ok".into(), images: vec![] };
        let done = Ev::Done { reason: "done".into(), turns: 1, input: 1, cached: 0, output: 1, cost: 1.0, result: None };
        let reverted = Ev::Reverted { ids: vec!["1".into()] };
        let evs = vec![start, user("a"), Ev::Status { state: State::Working }, cp("c1"), sub(result.clone()), sub(done.clone()), done, cp("c2"), user("b"), result.clone(), user("c"), reverted.clone()];
        let at = |before, cwd: &str| carried(evs.clone(), before, Path::new(cwd));
        assert_eq!(at(None, "/p"), [user("a"), cp("c1"), sub(result.clone()), cp("c2"), user("b"), result.clone(), user("c"), reverted.clone()]);
        assert_eq!(at(Some(1), "/p"), [Ev::Rewind { before: 1 }, user("a"), cp("c1"), sub(result.clone()), reverted.clone()]);
        assert_eq!(at(Some(0), "/p"), [Ev::Rewind { before: 0 }, reverted.clone()]);
        assert_eq!(at(Some(1), "/other"), [Ev::Rewind { before: 1 }, user("a"), sub(result), reverted], "another folder's checkpoints mean nothing");
    }

    #[test]
    fn redacts_token_shapes() {
        let line = r#"{"content":"key sk-or-v1-0123456789abcdefghijklmnop and ghp_0123456789abcdefghijklmnopqrstuvwxyzAB, Authorization: Bearer abcdefghijklmnopqrstuvwxyz012345 -----BEGIN OPENSSH PRIVATE KEY-----\nAAAA\n-----END OPENSSH PRIVATE KEY----- ok"}"#;
        let r = super::redact(line);
        assert_eq!(r, r#"{"content":"key [redacted] and [redacted], Authorization: [redacted] [redacted] ok"}"#);
        serde_json::from_str::<serde_json::Value>(&r).unwrap();
        let fine = "disk-usage-monitoring-dashboard-panel and task-sk-runner";
        assert_eq!(super::redact(fine), fine, "no false positives inside words");
    }

    /// Sessions hold what the user wrote and what the agent read.
    #[cfg(unix)]
    #[test]
    fn only_the_user_can_look_into_the_sessions() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().join("sessions");
        std::fs::create_dir(&dir).unwrap(); // from before
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        Session::create(d.path()).unwrap();
        assert_eq!(std::fs::metadata(&dir).unwrap().permissions().mode() & 0o777, 0o700);
    }
}
