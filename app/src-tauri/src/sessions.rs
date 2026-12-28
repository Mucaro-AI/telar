//! The session list: one row per conversation, read from the head and tail of its log, and
//! what the user set on it (title, pin, archive), which lives in `sessions.json` in the data
//! folder and never in the logs. Deleting moves folders to `trash/` there; nothing here
//! removes a file for good. Also the question before the window closes on working agents.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager};

use crate::bridge::{BUSY, Sessions, err, user_text};
use telar::session::{Ev, Session, data_home};

#[derive(Serialize, Debug)]
pub struct SessionRow {
    id: String,
    title: String,
    cwd: String,
    model: String,
    end: String,
    pinned: bool,
    archived: bool,
    /// When its log last changed, in milliseconds since 1970.
    updated: u64,
    /// A matching line, when the row comes from a search.
    snippet: Option<String>,
}

/// What the start of a log says.
struct Head {
    id: String,
    /// The project: the original checkout for a worktree session.
    cwd: String,
    model: String,
    from: Option<String>,
    title: String,
    updated: u64,
}

pub(crate) fn log_of(root: &Path, id: &str) -> PathBuf {
    root.join("sessions").join(id).join("events.jsonl")
}

fn head(log: &Path) -> Option<Head> {
    let file = std::fs::File::open(log).ok()?;
    let updated = file.metadata().and_then(|m| m.modified()).ok()?.duration_since(UNIX_EPOCH).ok()?.as_millis() as u64;
    let (mut start, mut title) = (None, None);
    // Only MCP servers and hooks can report between the start and the first message.
    // A damaged line is passed over: it must not hide the session.
    for line in BufReader::new(file).split(b'\n').take(200) {
        match serde_json::from_slice(&line.ok()?) {
            Ok(Ev::SessionStart { cwd, model, from, repo, .. }) => start = Some((repo.unwrap_or(cwd), model, from)),
            // It doesn't hold the whole of the other conversation, so both are listed, each
            // with its own title, and each can be deleted alone.
            Ok(Ev::Rewind { .. }) => start = start.map(|(cwd, model, _)| (cwd, model, None)),
            Ok(Ev::User { text, images, .. }) => {
                let t: String = user_text(&text).chars().take(80).collect();
                title = Some(if t.is_empty() && !images.is_empty() { crate::bridge::image_title() } else { t });
            }
            _ => {}
        }
        if title.is_some() {
            break;
        }
    }
    let (cwd, model, from) = start?;
    Some(Head { id: log.parent()?.file_name()?.to_string_lossy().into_owned(), cwd, model, from, title: title?, updated })
}

/// How the last run ended: a `done` reason, "error", or empty when it didn't (still
/// running, stopped or cut off).
fn end(log: &Path) -> String {
    let read = || -> std::io::Result<Vec<u8>> {
        let mut f = std::fs::File::open(log)?;
        let from = f.metadata()?.len().saturating_sub(16 * 1024);
        f.seek(SeekFrom::Start(from))?;
        let mut b = vec![];
        f.read_to_end(&mut b)?;
        Ok(b)
    };
    let tail = read().unwrap_or_default();
    // The first line may be cut; it then doesn't parse and is passed over.
    let last = String::from_utf8_lossy(&tail).lines().rev().find_map(|l| match serde_json::from_str(l) {
        Ok(Ev::Done { reason, .. }) => Some(reason),
        Ok(Ev::Error { .. }) => Some("error".into()),
        Ok(Ev::User { .. }) => Some(String::new()),
        _ => None,
    });
    last.unwrap_or_default()
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Meta {
    /// Empty: back to the first message.
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    /// The small model's title, shown while the user hasn't set one.
    #[serde(skip_serializing_if = "Option::is_none")]
    auto: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pinned: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    archived: Option<bool>,
}
type Metas = BTreeMap<String, Meta>;

fn meta_file(root: &Path) -> PathBuf {
    root.join("sessions.json")
}

fn metas(root: &Path) -> Metas {
    std::fs::read_to_string(meta_file(root)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

/// Changes one session's entry. A file that doesn't parse is kept beside the new one.
fn set_meta(root: &Path, id: &str, change: impl FnOnce(&mut Meta)) -> anyhow::Result<()> {
    // ponytail: one lock per process; two Telar windows saving in the same instant keep one of the changes.
    static LOCK: Mutex<()> = Mutex::new(());
    let _one = LOCK.lock().unwrap();
    let f = meta_file(root);
    let mut all: Metas = match std::fs::read_to_string(&f) {
        Ok(t) => match serde_json::from_str(&t) {
            Ok(m) => m,
            Err(_) => {
                std::fs::copy(&f, f.with_extension("json.bad"))?;
                Metas::default()
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Metas::default(),
        Err(e) => return Err(e.into()), // unreadable is not empty
    };
    change(all.entry(id.into()).or_default());
    write_atomic(&f, &serde_json::to_string_pretty(&all)?)?;
    Ok(())
}

/// Replaces `file` in one step, so a crash leaves the old or the new text, never half. A
/// link (dotfiles kept elsewhere) stays a link, and the file keeps its permissions.
pub(crate) fn write_atomic(file: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let target = std::fs::canonicalize(file).unwrap_or_else(|_| file.into());
    let dir = target.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{}.{}.tmp", target.file_name().unwrap_or_default().to_string_lossy(), std::process::id()));
    let write = || {
        let mut f = std::fs::File::create(&tmp)?;
        if let Ok(m) = std::fs::metadata(&target) {
            f.set_permissions(m.permissions())?;
        }
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        std::fs::rename(&tmp, &target)
    };
    write().inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

/// Every session's head, last used first, and what the user set.
struct List {
    heads: Vec<Head>,
    by_id: HashMap<String, usize>,
    metas: Metas,
}

impl List {
    fn load(root: &Path) -> Self {
        let mut heads: Vec<Head> = std::fs::read_dir(root.join("sessions")).map(|d| d.filter_map(|e| head(&e.ok()?.path().join("events.jsonl"))).collect()).unwrap_or_default();
        heads.sort_by(|a, b| (b.updated, &b.id).cmp(&(a.updated, &a.id)));
        let by_id = heads.iter().enumerate().map(|(i, h)| (h.id.clone(), i)).collect();
        Self { heads, by_id, metas: metas(root) }
    }

    /// A session and the ones it continues, newest first.
    fn chain<'a>(&'a self, id: &'a str) -> Vec<&'a str> {
        let mut out = vec![id];
        while let Some(from) = self.by_id.get(out[out.len() - 1]).and_then(|i| self.heads[*i].from.as_deref()).filter(|f| self.by_id.contains_key(*f) && !out.contains(f)) {
            out.push(from);
        }
        out
    }

    /// Sessions nothing continues: a continuation carries the whole conversation.
    fn latest(&self) -> impl Iterator<Item = &Head> {
        let continued: HashSet<&str> = self.heads.iter().filter_map(|h| h.from.as_deref()).collect();
        self.heads.iter().filter(move |h| !continued.contains(h.id.as_str()))
    }

    fn title(&self, h: &Head) -> String {
        let set = self.inherited(&h.id, |m| m.title.clone()).or_else(|| self.inherited(&h.id, |m| m.auto.clone()));
        set.filter(|t| !t.is_empty()).unwrap_or_else(|| h.title.clone())
    }

    /// Title and pin carry over when a session is continued.
    fn inherited<T>(&self, id: &str, get: impl Fn(&Meta) -> Option<T>) -> Option<T> {
        self.chain(id).into_iter().find_map(|i| self.metas.get(i).and_then(&get))
    }

    fn row(&self, h: &Head) -> SessionRow {
        SessionRow {
            id: h.id.clone(),
            title: self.title(h),
            cwd: h.cwd.clone(),
            model: h.model.clone(),
            end: String::new(),
            pinned: self.inherited(&h.id, |m| m.pinned).unwrap_or(false),
            // Not inherited: writing in an archived session brings it back.
            archived: self.metas.get(&h.id).and_then(|m| m.archived).unwrap_or(false),
            updated: h.updated,
            snippet: None,
        }
    }

    /// The folders that go when row `id` is deleted: its chain, except what another row also continues.
    fn family(&self, id: &str) -> Vec<String> {
        let others: HashSet<&str> = self.latest().filter(|h| h.id != id).flat_map(|h| self.chain(&h.id)).collect();
        self.chain(id).into_iter().filter(|i| !others.contains(i)).map(String::from).collect()
    }
}

fn page(root: &Path, limit: usize, archived: bool) -> Vec<SessionRow> {
    let list = List::load(root);
    let mut rows: Vec<SessionRow> = list.latest().map(|h| list.row(h)).filter(|r| r.archived == archived).collect();
    rows.sort_by_key(|r| !r.pinned); // stable: by last use within each half
    rows.truncate(limit);
    for r in &mut rows {
        r.end = end(&log_of(root, &r.id));
    }
    rows
}

fn search(root: &Path, q: &str) -> Vec<SessionRow> {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return vec![];
    }
    // As the log spells it, so a log without it is passed over before it is parsed.
    let spelled = serde_json::to_string(&q).unwrap_or_default();
    let spelled = &spelled[1..spelled.len() - 1];
    let list = List::load(root);
    let hit = |h: &Head| -> Option<SessionRow> {
        let mut r = list.row(h);
        let text = std::fs::read(log_of(root, &h.id)).ok()?;
        let text = String::from_utf8_lossy(&text);
        if text.to_lowercase().contains(spelled) {
            r.snippet = text.lines().find_map(|l| {
                let t = match serde_json::from_str(l).ok()? {
                    Ev::User { text, .. } => user_text(&text),
                    Ev::Assistant { text, .. } => text,
                    _ => return None,
                };
                t.lines().find(|l| l.to_lowercase().contains(&q)).map(|l| l.trim().chars().take(140).collect())
            });
        }
        (r.snippet.is_some() || r.title.to_lowercase().contains(&q)).then_some(r)
    };
    list.latest().filter_map(hit).take(30).collect()
}

/// A plain session id: it becomes a path, and it comes from the webview.
pub(crate) fn known(id: &str) -> Result<(), String> {
    if !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric()) { Ok(()) } else { Err(format!("not a session id: {id:?}")) }
}

/// Moves session folders, all of them or none.
fn shift(from: &Path, to: &Path, ids: &[String]) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(err)?;
    if let Some(id) = ids.iter().find(|id| to.join(id).exists()) {
        return Err(format!("{} already exists", to.join(id).display()));
    }
    for (i, id) in ids.iter().enumerate() {
        if let Err(e) = std::fs::rename(from.join(id), to.join(id)) {
            for done in &ids[..i] {
                let _ = std::fs::rename(to.join(done), from.join(done));
            }
            return Err(format!("moving {}: {e}", from.join(id).display()));
        }
    }
    Ok(())
}

/// Whether a session that isn't open here runs in another process (`telar run`, a schedule).
/// Its lock tells. A session from before Telar locked them has none: then only that its log
/// was just written and doesn't say how it ended.
pub(crate) fn running_elsewhere(log: &Path) -> bool {
    if let Some(running) = log.parent().and_then(Session::running) {
        return running;
    }
    let fresh = std::fs::metadata(log).and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok()).is_some_and(|d| d < Duration::from_secs(600));
    fresh && end(log).is_empty()
}

pub(crate) async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(f).await.map_err(err)
}

/// Recent conversations, pinned first, then last used first, CLI runs included; or, with
/// `archived`, the archived ones.
#[tauri::command]
pub async fn list_sessions(limit: Option<usize>, archived: Option<bool>) -> Result<Vec<SessionRow>, String> {
    blocking(move || page(&data_home(), limit.unwrap_or(60), archived.unwrap_or(false))).await
}

/// Sessions whose title or messages contain `q` (case-insensitive), last used first, with
/// the first matching line.
// ponytail: reads every session log on each search; move to SQLite FTS when the
// history is big enough for this to lag.
#[tauri::command]
pub async fn search_sessions(q: String) -> Result<Vec<SessionRow>, String> {
    blocking(move || search(&data_home(), &q)).await
}

/// Folders sessions ran in that still exist, last used first.
#[tauri::command]
pub async fn list_projects() -> Result<Vec<String>, String> {
    blocking(|| {
        let mut seen = HashSet::new();
        List::load(&data_home()).heads.into_iter().map(|h| h.cwd).filter(|c| seen.insert(c.clone()) && Path::new(c).is_dir()).take(15).collect()
    })
    .await
}

/// The title shown for a session, for naming its export.
pub(crate) fn title(root: &Path, id: &str) -> Option<String> {
    let l = List::load(root);
    l.by_id.get(id).map(|i| l.title(&l.heads[*i]))
}

/// Whether a session, or one it continues, has a title of its own already.
pub(crate) fn named(root: &Path, id: &str) -> bool {
    List::load(root).inherited(id, |m| m.title.clone().or(m.auto.clone())).is_some()
}

/// Saves the small model's title for a session; false when it couldn't be.
pub(crate) fn name(root: &Path, id: &str, title: &str) -> bool {
    set_meta(root, id, |m| m.auto = Some(title.into())).inspect_err(|e| eprintln!("telar: saving a session's title failed: {e:#}")).is_ok()
}

/// Renames (an empty title goes back to the first message), pins or archives a session.
#[tauri::command]
pub async fn set_session_meta(id: String, title: Option<String>, pinned: Option<bool>, archived: Option<bool>) -> Result<(), String> {
    known(&id)?;
    blocking(move || {
        set_meta(&data_home(), &id, |m| {
            if let Some(t) = title {
                m.title = Some(t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(200).collect());
            }
            m.pinned = pinned.or(m.pinned);
            m.archived = archived.or(m.archived);
        })
        .map_err(err)
    })
    .await?
}

/// Moves a conversation to the trash folder and returns the folders moved, for Undo.
/// Refused while its agent works; an open session that is idle ends first.
#[tauri::command]
pub async fn delete_session(id: String, app: tauri::AppHandle) -> Result<Vec<String>, String> {
    known(&id)?;
    blocking(move || {
        let (root, live) = (data_home(), app.state::<Sessions>());
        let ids = List::load(&root).family(&id);
        if telar::worktree::Worktree::list().iter().any(|w| ids.contains(&w.id)) {
            return Err("This session's worktree still holds its changes. Apply or trash them on the Board first.".to_string());
        }
        // Not only the last of the chain: another process can still have an earlier one open.
        let held = ids.iter().any(|i| *i != id && !live.open(i) && Session::running(&root.join("sessions").join(i)) == Some(true));
        if held || !live.open(&id) && running_elsewhere(&log_of(&root, &id)) {
            return Err("This session may still be running outside this window. Try again once it has finished.".into());
        }
        if !live.end(&ids) {
            return Err(BUSY.into());
        }
        shift(&root.join("sessions"), &root.join("trash"), &ids)?;
        Ok(ids)
    })
    .await?
}

/// Undoes `delete_session`.
#[tauri::command]
pub async fn restore_sessions(ids: Vec<String>) -> Result<(), String> {
    ids.iter().try_for_each(|id| known(id))?;
    blocking(move || shift(&data_home().join("trash"), &data_home().join("sessions"), &ids)).await?
}

// ---------------------------------------------------------------- closing the window

/// A close request the page hasn't acknowledged yet.
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);

/// Whether to ask before closing. A page that has left an earlier question unanswered for a
/// few seconds hangs, and then the window must still close.
fn ask_first(busy: usize, asked: &mut Option<Instant>, now: Instant) -> bool {
    let hangs = asked.is_some_and(|t| now.duration_since(t) > Duration::from_secs(3));
    if busy == 0 || hangs {
        return false;
    }
    asked.get_or_insert(now);
    true
}

pub fn on_window_event(w: &tauri::Window, e: &tauri::WindowEvent) {
    if let tauri::WindowEvent::CloseRequested { api, .. } = e {
        let busy = w.state::<Sessions>().busy();
        if ask_first(busy, &mut ASKED.lock().unwrap(), Instant::now()) {
            api.prevent_close();
            let _ = w.emit("close_requested", busy);
        }
    }
}

/// The page shows the question.
#[tauri::command]
pub fn close_seen() {
    *ASKED.lock().unwrap() = None;
}

/// Stops every agent, gives their commands a moment to end, and quits.
#[tauri::command]
pub async fn quit(app: tauri::AppHandle) {
    for _ in 0..60 {
        let live = app.state::<Sessions>();
        if live.busy() == 0 {
            break;
        }
        live.stop_all(); // again each time: a queued message starts another run
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log(home: &Path, from: Option<&str>, evs: &[Ev]) -> String {
        std::thread::sleep(Duration::from_millis(5)); // rows sort by time
        let mut s = Session::create(home).unwrap();
        s.log(&Ev::SessionStart { session: s.id.clone(), model: "m".into(), cwd: "/p/demo".into(), mode: "ask".into(), trusted: false, from: from.map(Into::into), profile: String::new(), repo: None }).unwrap();
        evs.iter().for_each(|e| s.log(e).unwrap());
        s.id
    }
    fn user(t: &str) -> Ev {
        Ev::User { text: t.into(), images: vec![], note: false }
    }
    fn done() -> Ev {
        Ev::Done { reason: "completed".into(), turns: 1, input: 0, cached: 0, output: 0, cost: 0.0, result: None }
    }
    fn ids(rows: Vec<SessionRow>) -> Vec<String> {
        rows.into_iter().map(|r| r.id).collect()
    }
    struct Home(PathBuf);
    impl Home {
        fn new(name: &str) -> Self {
            let d = std::env::temp_dir().join(format!("telar-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Self(d)
        }
    }
    impl Drop for Home {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn a_continued_chain_is_one_row_with_its_title_and_pin() {
        let h = Home::new("rows");
        let first = log(&h.0, None, &[user("<env>x</env>\n\nFix the Parser"), done()]);
        let other = log(&h.0, None, &[user("Unrelated task"), done(), user("more")]);
        set_meta(&h.0, &first, |m| (m.title, m.pinned, m.archived) = (Some("Parser work".into()), Some(true), Some(true))).unwrap();
        let next = log(&h.0, Some(&first), &[user("Fix the Parser"), user("and the lexer"), done()]);
        let newest = log(&h.0, None, &[user("Newest")]);

        let rows = page(&h.0, 60, false);
        assert_eq!((rows[0].title.as_str(), rows[0].pinned, rows[0].end.as_str()), ("Parser work", true, "completed"));
        assert_eq!(rows[2].end, "", "its last message has no answer yet");
        assert_eq!(ids(rows), [next.clone(), newest.clone(), other.clone()], "pinned first, the continued one hidden");
        assert_eq!(ids(page(&h.0, 2, false)), [next.clone(), newest.clone()]);

        set_meta(&h.0, &next, |m| (m.title, m.pinned) = (Some(String::new()), Some(false))).unwrap();
        assert_eq!(page(&h.0, 60, false)[1].title, "Fix the Parser", "an empty title is the first message again");
        set_meta(&h.0, &other, |m| m.archived = Some(true)).unwrap();
        assert_eq!(ids(page(&h.0, 60, false)), [newest, next]);
        assert_eq!(ids(page(&h.0, 60, true)), [other]);
    }

    #[test]
    fn a_rewound_session_and_the_one_it_left_are_both_listed() {
        let h = Home::new("rewound");
        let a = log(&h.0, None, &[user("Fix the parser"), done(), user("wrong turn"), done()]);
        let b = log(&h.0, Some(&a), &[Ev::Rewind { before: 1 }, user("Fix the parser"), done(), user("better"), done()]);
        assert_eq!(ids(page(&h.0, 60, false)), [b.clone(), a.clone()]);
        assert_eq!((List::load(&h.0).family(&b), List::load(&h.0).family(&a)), (vec![b.clone()], vec![a.clone()]));
        let c = log(&h.0, Some(&b), &[user("Fix the parser"), user("better"), user("more"), done()]);
        assert_eq!(ids(page(&h.0, 60, false)), [c, a], "continuing it hides it as usual");
    }

    #[test]
    fn a_name_the_user_set_wins_over_the_small_models() {
        let h = Home::new("auto");
        let a = log(&h.0, None, &[user("Fix the parser"), done()]);
        let title = || page(&h.0, 60, false)[0].title.clone();
        assert!(!named(&h.0, &a) && name(&h.0, &a, "Parser fix") && named(&h.0, &a));
        assert_eq!(title(), "Parser fix");
        let next = log(&h.0, Some(&a), &[user("Fix the parser"), user("go on"), done()]);
        assert!(named(&h.0, &next) && title() == "Parser fix");
        set_meta(&h.0, &next, |m| m.title = Some("Mine".into())).unwrap();
        name(&h.0, &next, "Too late");
        assert_eq!(title(), "Mine");
        set_meta(&h.0, &next, |m| m.title = Some(String::new())).unwrap();
        assert_eq!(title(), "Fix the parser", "cleared by the user: the first message");
    }

    #[test]
    fn search_reads_titles_and_messages() {
        let h = Home::new("search");
        let a = log(&h.0, None, &[user("Fix the Parser"), Ev::Assistant { text: "One\nsays \"Quoted Ñu\" here".into(), calls: vec![], stopped: false }]);
        let b = log(&h.0, None, &[user("Unrelated")]);
        set_meta(&h.0, &b, |m| m.title = Some("Parser follow-up".into())).unwrap();
        assert_eq!(ids(search(&h.0, "PARSER")), [b, a.clone()]);
        let hit = search(&h.0, "\"quoted ñu\"");
        assert_eq!((hit[0].id.as_str(), hit[0].snippet.as_deref()), (a.as_str(), Some("says \"Quoted Ñu\" here")));
        assert!(search(&h.0, "completed").is_empty() && search(&h.0, " ").is_empty());
    }

    #[test]
    fn deleting_moves_the_chain_to_the_trash_and_undo_brings_it_back() {
        let h = Home::new("trash");
        let a = log(&h.0, None, &[user("a"), done()]);
        let b = log(&h.0, Some(&a), &[user("a"), user("b"), done()]);
        let (sessions, trash) = (h.0.join("sessions"), h.0.join("trash"));
        let family = List::load(&h.0).family(&b);
        assert_eq!(family, [b.clone(), a.clone()]);
        shift(&sessions, &trash, &family).unwrap();
        assert!(page(&h.0, 60, false).is_empty() && trash.join(&a).join("events.jsonl").exists());
        shift(&trash, &sessions, &family).unwrap();
        assert_eq!(ids(page(&h.0, 60, false)), [b.clone()]);

        // Two sessions that continue the same one: it stays for the other.
        let c = log(&h.0, Some(&a), &[user("a"), user("c"), done()]);
        assert_eq!(List::load(&h.0).family(&c), [c.clone()]);
        // A move that can't be finished is undone.
        let e = shift(&sessions, &trash, &[c.clone(), "missing".into()]).unwrap_err();
        assert!(e.contains("missing") && sessions.join(&c).exists() && !trash.join(&c).exists(), "{e}");
        assert!(known("../x").is_err() && known("").is_err() && known(&a).is_ok());

        assert!(!running_elsewhere(&log_of(&h.0, &c)));
        let mut s = Session::create(&h.0).unwrap();
        let of = |id: &str| log_of(&h.0, id);
        s.log(&user("quiet for an hour")).unwrap();
        assert!(running_elsewhere(&of(&s.id)));
        s.log(&done()).unwrap();
        assert!(running_elsewhere(&of(&s.id)), "open, and may go on");
        let d = s.id.clone();
        drop(s);
        assert!(!running_elsewhere(&of(&d)));
        // Without a lock file, as older versions left them, the log has to tell.
        std::fs::remove_file(h.0.join("sessions").join(&d).join("lock")).unwrap();
        assert!(!running_elsewhere(&of(&d)));
        Session::append(&h.0.join("sessions").join(&d), &user("more")).unwrap();
        assert!(running_elsewhere(&of(&d)));
    }

    #[test]
    fn a_broken_meta_file_is_kept_aside_and_a_link_stays_a_link() {
        let h = Home::new("meta");
        std::fs::write(h.0.join("real.json"), "{oops").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(h.0.join("real.json"), meta_file(&h.0)).unwrap();
        set_meta(&h.0, "a1", |m| m.pinned = Some(true)).unwrap();
        assert_eq!(metas(&h.0)["a1"].pinned, Some(true));
        assert_eq!(std::fs::read_to_string(h.0.join("sessions.json.bad")).unwrap(), "{oops");
        #[cfg(unix)]
        assert!(meta_file(&h.0).is_symlink());
        assert!(std::fs::read_dir(&h.0).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().ends_with(".tmp")));
    }

    #[test]
    fn a_cut_line_does_not_hide_the_session() {
        let h = Home::new("cut");
        let id = log(&h.0, None, &[]);
        let mut text = std::fs::read(log_of(&h.0, &id)).unwrap();
        text.extend(b"{\"type\":\"hook\",\"output\":\"\xc3\n");
        std::fs::write(log_of(&h.0, &id), text).unwrap();
        Session::append(&h.0.join("sessions").join(&id), &user("Still here")).unwrap();
        assert_eq!(ids(page(&h.0, 60, false)), [id.clone()]);
        assert_eq!(ids(search(&h.0, "still")), [id]);
    }

    #[test]
    fn hundreds_of_long_sessions_list_quickly() {
        let h = Home::new("many");
        let big = Ev::ToolResult { id: "1".into(), name: "read".into(), ok: true, content: "x".repeat(100_000), images: vec![] };
        for i in 0..500 {
            let d = h.0.join("sessions").join(format!("{i:08x}"));
            std::fs::create_dir_all(&d).unwrap();
            let start = Ev::SessionStart { session: String::new(), model: "m".into(), cwd: "/p".into(), mode: "ask".into(), trusted: false, from: None, profile: String::new(), repo: None };
            let text: String = [&start, &user("task"), &big, &done()].map(|e| serde_json::to_string(e).unwrap() + "\n").concat();
            std::fs::write(d.join("events.jsonl"), text).unwrap();
        }
        let t = Instant::now();
        assert_eq!(page(&h.0, 60, false).len(), 60);
        let took = t.elapsed();
        eprintln!("500 sessions, 50 MB: {took:?}");
        assert!(took < Duration::from_secs(1), "{took:?}");
    }

    #[test]
    fn closing_asks_while_an_agent_works_unless_the_page_hangs() {
        let (mut asked, now) = (None, Instant::now());
        assert!(!ask_first(0, &mut asked, now));
        assert!(ask_first(1, &mut asked, now));
        assert!(ask_first(1, &mut asked, now + Duration::from_secs(1)), "a second press soon after still asks");
        assert!(!ask_first(1, &mut asked, now + Duration::from_secs(4)));
    }
}
