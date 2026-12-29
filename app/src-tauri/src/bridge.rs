//! The app's link to the Telar core, which runs in-process (decided 2026-12-22; a
//! `telar serve` daemon can replace this later behind the same event stream).
//!
//! Each session runs on its own thread with a current-thread runtime, so a blocking
//! permission or question prompt only stalls that session. Events go to the webview
//! as the same JSON the CLI prints with `--json`, plus three app-only events:
//! `permission_request`, `question_wait` and `plan_request`, each with a `seq` the reply
//! must echo.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc as std_mpsc;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};
use tauri::ipc::Channel;
use tokio::sync::{mpsc, watch};

use telar::agent::{Agent, Answer, PlanAnswer};
use telar::image::{self, Image, Input};
use telar::perm::{self, Mode, Perm};
use telar::providers::Provider;
use telar::session::{self, Ev, Session, State};
use telar::start::Setup;
use telar::workspace::Workspace;
use telar::worktree::Worktree;

enum Reply {
    Permission(Answer),
    Question(Option<String>),
    Plan(PlanAnswer),
    /// Stop pressed while the agent waits: deny or give no answer.
    Cancel,
}

struct Live {
    /// Messages: they steer a run in progress, or start the next one.
    messages: mpsc::UnboundedSender<Input>,
    replies: std_mpsc::Sender<(u64, Reply)>,
    seq: Arc<AtomicU64>,
    running: Arc<AtomicBool>,
    /// True from a Stop until the next message starts a run, so none is missed.
    stop: Arc<watch::Sender<bool>>,
    mode: watch::Sender<Mode>,
    model: watch::Sender<Option<Arc<Provider>>>,
    /// Why the model can't be sent pictures, so a message with some is refused in the composer.
    blind: Arc<Mutex<Option<String>>>,
    acp: bool,
}

/// The sessions open in this window, and the ids of those that were.
#[derive(Default)]
pub struct Sessions(Mutex<HashMap<String, Live>>, Mutex<std::collections::HashSet<String>>);

impl Live {
    fn busy(&self) -> bool {
        self.running.load(Ordering::SeqCst) // also while it waits for an answer
    }

    fn stop(&self) {
        press_stop(&self.stop, &self.seq, &self.replies);
    }
}

impl Sessions {
    /// Sessions of this window whose agent works or waits for an answer.
    pub fn busy(&self) -> usize {
        self.0.lock().unwrap().values().filter(|l| l.busy()).count()
    }

    pub fn stop_all(&self) {
        self.0.lock().unwrap().values().for_each(|l| l.stop());
    }

    /// Ends the sessions in `ids` that are open here, so their folders can move. False,
    /// and nothing ends, while one of them is busy.
    pub fn end(&self, ids: &[String]) -> bool {
        let mut live = self.0.lock().unwrap();
        if ids.iter().any(|id| live.get(id).is_some_and(|l| l.busy())) {
            return false;
        }
        live.retain(|id, _| !ids.contains(id)); // a thread ends when its message channel closes
        self.1.lock().unwrap().extend(ids.iter().cloned());
        true
    }

    /// The sessions whose agent works or waits for an answer.
    pub fn working(&self) -> Vec<String> {
        self.0.lock().unwrap().iter().filter(|(_, l)| l.busy()).map(|(id, _)| id.clone()).collect()
    }

    /// Whether its thread is there. A session that failed to start has none left.
    fn live(&self, id: &str) -> bool {
        self.0.lock().unwrap().get(id).is_some_and(|l| !l.messages.is_closed())
    }

    /// Whether it is or was open here, so no other process is running it.
    pub fn open(&self, id: &str) -> bool {
        self.0.lock().unwrap().contains_key(id) || self.1.lock().unwrap().contains(id)
    }
}

pub(crate) const BUSY: &str = "The agent is still working in this session. Stop it first.";

type Out = Arc<dyn Fn(Value) + Send + Sync>;

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    format!("{e:#}")
}

/// The permission and question prompts of one session.
#[derive(Clone)]
struct Prompts {
    rx: Arc<Mutex<std_mpsc::Receiver<(u64, Reply)>>>,
    seq: Arc<AtomicU64>,
    stop: Arc<watch::Sender<bool>>,
}

impl Prompts {
    /// Shows a prompt under a new number and blocks until its reply, dropping stale ones
    /// (a late click on an old prompt). Once Stop is pressed, prompts cancel themselves.
    fn ask(&self, show: impl FnOnce(u64)) -> Reply {
        let n = self.seq.fetch_add(1, Ordering::SeqCst) + 1;
        // Looked at after counting up: a Stop pressed later than this sees `n` and cancels it.
        if *self.stop.borrow() {
            return Reply::Cancel;
        }
        show(n);
        let rx = self.rx.lock().unwrap();
        loop {
            match rx.recv() {
                Ok((s, r)) if s == n => return r,
                Ok(_) => continue,
                Err(_) => return Reply::Cancel,
            }
        }
    }
}

/// Stop: ends the run, and the prompt it may be blocked on.
fn press_stop(stop: &watch::Sender<bool>, seq: &AtomicU64, replies: &std_mpsc::Sender<(u64, Reply)>) {
    stop.send_replace(true);
    let _ = replies.send((seq.load(Ordering::SeqCst), Reply::Cancel));
}

async fn stopped(stop: &watch::Sender<bool>) {
    let _ = stop.subscribe().wait_for(|s| *s).await;
}

fn show_stopped(out: &Out) {
    out(serde_json::to_value(Ev::Status { state: State::Idle }).unwrap_or_default());
    out(json!({"type": "done", "reason": "stopped", "turns": 0, "input": 0, "cached": 0, "output": 0, "cost": 0.0}));
}

/// Marks the session as not running when its thread ends, however that happens.
struct ClearRunning(Arc<AtomicBool>);

impl Drop for ClearRunning {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Runs `next`, then each message as it comes, until the app drops the session. Messages
/// that are waiting when a run is stopped start the next one. With `unnamed`, the data folder
/// and the session's first message, the small model names the session after its first reply.
async fn runs(agent: &mut Agent, mut next: Option<Input>, expand: impl Fn(&str) -> (String, Vec<telar::tree::Shell>), stop: &watch::Sender<bool>, running: &AtomicBool, out: &Out, mut unnamed: Option<(&Path, &str)>) {
    let mut sink = |ev: &Ev| out(serde_json::to_value(ev).unwrap_or_default());
    let mut naming: Option<(&Path, tokio::task::JoinHandle<anyhow::Result<telar::agent::Reply>>)> = None;
    loop {
        let input = match next.take() {
            Some(i) => i,
            // Also a message that arrived just as the last run ended.
            None => tokio::select! {
                i = agent.steer.as_mut().unwrap().recv() => match i {
                    Some(i) => {
                        stop.send_replace(false);
                        let (text, shell) = expand(&i.text);
                        agent.shell = shell;
                        Input { text, ..i }
                    }
                    None => return, // the app dropped the session
                },
                // Between runs only: a title never holds one up.
                (home, answer) = async { let (home, asked) = naming.as_mut().unwrap(); (*home, asked.await) }, if naming.is_some() => {
                    naming = None;
                    if let Ok(Ok((raw, usage))) = answer {
                        let title = telar::agent::clean_title(&session::redact(&raw)).filter(|t| crate::sessions::name(home, &agent.session.id, t));
                        let _ = agent.titled(title.unwrap_or_default(), usage, &mut sink);
                    }
                    continue;
                }
            },
        };
        running.store(true, Ordering::SeqCst);
        let ended = if *stop.borrow() {
            // Stopped before it began: the message stays in the conversation.
            let _ = agent.emit(Ev::User { text: input.text, images: input.images, note: false }, &mut sink);
            false
        } else {
            tokio::select! {
                biased; // the run takes its message in before a Stop can drop it
                r = agent.run(input, &mut sink) => {
                    if let (Ok(_), Some((home, message))) = (r, unnamed) {
                        if crate::sessions::named(home, &agent.session.id) {
                            unnamed = None;
                        } else if let Some(h) = agent.ask_title(message) {
                            (naming, unnamed) = (Some((home, h)), None);
                        }
                    }
                    true
                }
                _ = stopped(stop) => false,
            }
        };
        if !ended {
            let _ = agent.stopped(&mut sink);
            show_stopped(out);
        }
        running.store(false, Ordering::SeqCst);
    }
}

/// Starts a session in `cwd` and runs `task`, with `images` as base64. With `resume`, the earlier session's
/// conversation is carried into the new one (like `telar run --resume`); with `before` too,
/// only what came before its user message with that number, and it stays in the list.
#[tauri::command]
pub fn start_session(cwd: String, model: String, mode: String, profile: Option<String>, task: String, images: Option<Vec<String>>, resume: Option<String>, before: Option<usize>, max_cost: Option<f64>, worktree: Option<bool>, arena: Option<String>, on: Channel<String>, app: tauri::AppHandle, state: tauri::State<Sessions>) -> Result<String, String> {
    let ws = Workspace::new(&cwd).map_err(|e| format!("opening {cwd}: {e}"))?;
    let mode = Mode::from_name(&mode).ok_or_else(|| format!("unknown mode {mode}"))?;
    let images = image::decode(&images.unwrap_or_default()).map_err(err)?;
    let mut setup = Setup::open(ws, mode, false).map_err(err)?;
    setup.profile = telar::profile::Profile::parse(profile.as_deref().unwrap_or("telar")).map_err(err)?;
    setup.settings.model = Some(model.clone());
    setup.settings.max_cost = max_cost.filter(|c| *c > 0.0).or(setup.settings.max_cost);
    setup.prior = resume.map(|id| Session::find(&session::data_home(), &id)).transpose().map_err(err)?;
    setup.rewind = before;
    // The session that is rewound may still be open here; it ends once this one can start.
    let rewound = setup.prior.as_ref().filter(|_| before.is_some()).map(|d| d.file_name().unwrap_or_default().to_string_lossy().into_owned());
    if rewound.as_ref().is_some_and(|id| state.working().contains(id)) {
        return Err(BUSY.into());
    }
    // A continued session keeps the name it has.
    let unnamed = setup.prior.is_none() || before.is_some();
    if setup.kept().is_some_and(|w| rewound.as_ref() != Some(&w.id) && state.live(&w.id)) {
        return Err("This session is still open. Pick it in the sidebar to go on.".into());
    }
    let started = setup.begin(worktree.unwrap_or(false).then(|| (task.trim(), arena))).map_err(err)?;
    let images = image::save_all(&started.session.dir, &images).map_err(err)?;
    let id = started.session.id.clone();

    let out: Out = Arc::new(move |v: Value| {
        notify(&app, &v);
        let _ = on.send(session::redact(&v.to_string()));
    });
    let (messages_tx, messages_rx) = mpsc::unbounded_channel();
    let (model_tx, model_rx) = watch::channel(None);
    let (reply_tx, reply_rx) = std_mpsc::channel();
    let (seq, running, stop) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicBool::new(true)), Arc::new(watch::channel(false).0));
    let prompts = Prompts { rx: Arc::new(Mutex::new(reply_rx)), seq: seq.clone(), stop: stop.clone() };
    if let Some(id) = rewound {
        state.end(&[id]);
    }
    let shared_mode = watch::Sender::new(mode);
    let blind = Arc::new(Mutex::new(None));
    state.0.lock().unwrap().insert(id.clone(), Live { messages: messages_tx, model: model_tx, blind: blind.clone(), acp: model.starts_with("acp/"), replies: reply_tx, seq, running: running.clone(), stop: stop.clone(), mode: shared_mode.clone() });

    std::thread::Builder::new().name(format!("session-{id}")).spawn(move || {
        let _clear = ClearRunning(running.clone());
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().expect("runtime");
        rt.block_on(async move {
            let emit = |ev: &Ev| out(serde_json::to_value(ev).unwrap_or_default());
            let running2 = running.clone();
            let fail = |m: String| {
                running2.store(false, Ordering::SeqCst); // this session's thread ends here
                emit(&Ev::Status { state: State::Error });
                emit(&Ev::Error { message: m });
            };
            let wt = started.worktree.clone();
            let mut on = |ev: &Ev| {
                emit(ev);
                if let (Ev::SessionStart { .. }, Some(w)) = (ev, &wt) {
                    out(json!({"type": "worktree", "worktree": w}));
                }
            };
            let mut startup = std::pin::pin!(started.agent(&task, &mut on));
            // Connecting can take a while. Stop shows at once; the connecting goes on, so the
            // session is ready for the next message.
            let mut early = false;
            let started = tokio::select! {
                biased;
                r = &mut startup => r,
                _ = stopped(&stop) => {
                    early = true;
                    emit(&Ev::User { text: task.trim().into(), images: images.clone(), note: false });
                    show_stopped(&out);
                    running.store(false, Ordering::SeqCst);
                    startup.await
                }
            };
            let (mut agent, tree, first) = match started {
                Ok(r) => r,
                Err(e) => return fail(err(e)),
            };
            {
                let mut blind = blind.lock().unwrap();
                // Unless another model was picked meanwhile: that one is used, and is known.
                if model_rx.borrow().is_none() {
                    *blind = agent.provider.blind();
                }
                // Not started, so the composer gets the message back.
                if let (Some(why), false, false) = (blind.clone(), early, images.is_empty()) {
                    return fail(why);
                }
            }
            agent.steer = Some(messages_rx);
            agent.switch = Some(model_rx);
            agent.mode = Some(shared_mode);
            {
                let (out, prompts) = (out.clone(), prompts.clone());
                agent.asker = Some(Arc::new(move |tool, arg, reason, rule| {
                    match prompts.ask(|n| out(json!({"type": "permission_request", "seq": n, "tool": tool, "arg": arg, "reason": reason, "rule": rule}))) {
                        Reply::Permission(a) => a,
                        _ => Answer::Deny,
                    }
                }));
            }
            {
                let (out, prompts) = (out.clone(), prompts.clone());
                agent.planner = Some(Arc::new(move |_, modes| {
                    let modes: Vec<_> = modes.iter().map(|m| m.name()).collect();
                    match prompts.ask(|n| out(json!({"type": "plan_request", "seq": n, "modes": modes}))) {
                        Reply::Plan(a) => Some(a),
                        _ => None,
                    }
                }));
            }
            {
                let out = out.clone();
                agent.questioner = Some(Arc::new(move |_, _| match prompts.ask(|n| out(json!({"type": "question_wait", "seq": n}))) {
                    Reply::Question(a) => a,
                    _ => None,
                }));
            }
            let next = if early {
                let _ = agent.emit(Ev::User { text: first, images, note: false }, &mut |_| {}); // shown already
                None
            } else {
                Some(Input { text: first, images })
            };
            let home = session::data_home();
            let unnamed = unnamed.then_some((home.as_path(), task.trim()));
            runs(&mut agent, next, |t| tree.expand(t), &stop, &running, &out, unnamed).await;
        });
    })
    .map_err(err)?;
    Ok(id)
}

/// The UI language, for the few strings the bridge writes itself (notifications).
static SPANISH: AtomicBool = AtomicBool::new(false);

/// The title of a session that began with a picture and no words.
pub(crate) fn image_title() -> String {
    if SPANISH.load(Ordering::Relaxed) { "Imagen".into() } else { "Image".into() }
}

/// Prefills a local model's prompt cache for a session about to start in `cwd`, while
/// the user types the first message (`providers::warm`). Skipped when the folder has
/// MCP servers: building the same prompt would start them twice.
#[tauri::command]
pub async fn warm(cwd: String, model: String, profile: Option<String>) -> Result<(), String> {
    if !(model.starts_with("ollama/") || model.starts_with("llamacpp/")) {
        return Ok(());
    }
    let ws = Workspace::new(&cwd).map_err(err)?;
    let trusted = perm::is_trusted(&ws.root);
    if !telar::mcp::configs(&ws.root, trusted).is_empty() {
        return Ok(());
    }
    let profile = telar::profile::Profile::parse(profile.as_deref().unwrap_or("telar")).map_err(err)?;
    let provider = Provider::resolve(&model).await.map_err(err)?;
    let h = telar::context::harness(ws, std::env::temp_dir().join("telar-warm"), trusted, profile, vec![]).await;
    let all = h.tools.defs();
    let (defs, _) = profile.outgoing(&all, &[]);
    telar::providers::warm(&provider, &h.system, &defs).await.map_err(err)
}

#[tauri::command]
pub fn set_lang(lang: String) {
    SPANISH.store(lang == "es", Ordering::Relaxed);
}

/// A desktop notification for events that want the user, only while the window is
/// in the background.
fn notify(app: &tauri::AppHandle, v: &Value) {
    use tauri::Manager;
    use tauri_plugin_notification::NotificationExt;
    // A subagent's question waits for the user like the session's own.
    let v = if v["ev"]["type"] == "question" { &v["ev"] } else { v };
    let s = |k: &str| v[k].as_str().unwrap_or_default().chars().take(100).collect::<String>();
    let es = SPANISH.load(Ordering::Relaxed);
    let tr = |en: &str, sp: &str| if es { sp.to_string() } else { en.to_string() };
    let body = match s("type").as_str() {
        "permission_request" => format!("{} {} {}", tr("Needs your OK:", "Necesita tu visto bueno:"), s("tool"), s("arg")),
        "plan_request" => tr("Has a plan for you to approve.", "Tiene un plan para que lo apruebes."),
        "question" => format!("{} {}", tr("Asks:", "Pregunta:"), s("question")),
        "error" => format!("Error: {}", s("message")),
        "done" => match s("reason").as_str() {
            "stopped" => return,
            "budget" => tr("Stopped at your spend limit.", "Se detuvo en tu límite de gasto."),
            "max_turns" => tr("Stopped after the turn limit.", "Se detuvo al llegar al límite de turnos."),
            "stuck" => tr("Stopped: the agent kept repeating a call that can't succeed.", "Se detuvo: el agente repetía una llamada que no puede salir bien."),
            "verify_failed" => tr("Finished, but its own check still fails.", "Terminó, pero su propia comprobación sigue fallando."),
            _ => tr("Done.", "Listo."),
        },
        _ => return,
    };
    if app.get_webview_window("main").and_then(|w| w.is_focused().ok()).unwrap_or(false) {
        return;
    }
    if let Err(e) = app.notification().builder().title("Telar").body(session::redact(&body)).show() {
        eprintln!("telar: notification failed: {e}");
    }
}

/// A message from the composer: steers the run in progress, or starts the next run.
#[tauri::command]
pub fn send_message(id: String, text: String, images: Option<Vec<String>>, state: tauri::State<Sessions>) -> Result<(), String> {
    let images = image::decode(&images.unwrap_or_default()).map_err(err)?;
    let map = state.0.lock().unwrap();
    let live = map.get(&id).ok_or("session is not running in this window")?;
    if let (Some(why), false) = (live.blind.lock().unwrap().clone(), images.is_empty()) {
        return Err(why);
    }
    let images = if images.is_empty() { vec![] } else { image::save_all(&Session::find(&session::data_home(), &id).map_err(err)?, &images).map_err(err)? };
    live.messages.send(Input { text, images }).map_err(|_| "session has ended".to_string())
}

/// Answers prompt `seq`: "allow", "always", "deny", or "answer" with `text` (None = no answer).
/// A plan: "approve" with the `mode` to go on in and, if the user edited it, the plan as `text`,
/// or "revise" with what to change.
#[tauri::command]
pub fn reply(id: String, seq: u64, kind: String, text: Option<String>, mode: Option<String>, state: tauri::State<Sessions>) -> Result<(), String> {
    let map = state.0.lock().unwrap();
    let live = map.get(&id).ok_or("session is not running in this window")?;
    let r = match kind.as_str() {
        "allow" => Reply::Permission(Answer::Allow),
        "always" => Reply::Permission(Answer::Always),
        "deny" => Reply::Permission(Answer::Deny),
        "answer" => Reply::Question(text),
        "approve" => Reply::Plan(PlanAnswer::Approve { mode: mode.as_deref().and_then(Mode::from_name).ok_or("approve needs a mode")?, edited: text }),
        "revise" => Reply::Plan(PlanAnswer::Revise(text.unwrap_or_default())),
        k => return Err(format!("unknown reply {k}")),
    };
    live.replies.send((seq, r)).map_err(|_| "session has ended".into())
}

/// Switches a live session to another model from its next model call.
#[tauri::command]
pub async fn set_model(id: String, model: String, state: tauri::State<'_, Sessions>) -> Result<(), String> {
    match state.0.lock().unwrap().get(&id) {
        None => return Ok(()), // the next start uses the new model
        // An outside agent keeps the conversation itself, so there is nothing to hand over.
        Some(l) if l.acp || model.starts_with("acp/") => return Err("Start a new session to switch to or from an outside agent.".into()),
        Some(_) => {}
    }
    let p = Arc::new(Provider::resolve(&model).await.map_err(err)?);
    if let Some(l) = state.0.lock().unwrap().get(&id) {
        let mut blind = l.blind.lock().unwrap();
        *blind = p.blind();
        l.model.send_replace(Some(p));
    }
    Ok(())
}

/// Switches the permission mode of a running session; it applies from the next tool call.
#[tauri::command]
pub fn set_mode(id: String, mode: String, state: tauri::State<Sessions>) -> Result<(), String> {
    let mode = Mode::from_name(&mode).ok_or_else(|| format!("unknown mode {mode}"))?;
    // Refused here when the managed policy doesn't allow the mode, so the switch doesn't show it as on.
    perm::load_settings(&mut Perm::new(mode), std::path::Path::new("/"), false).map_err(err)?;
    if let Some(live) = state.0.lock().unwrap().get(&id) {
        live.mode.send_replace(mode);
    }
    Ok(())
}

/// A worktree session's changes so far.
#[tauri::command]
pub fn worktree_stat(id: String) -> Result<telar::worktree::Stat, String> {
    Worktree::find(&id).and_then(|w| w.stat()).map_err(err)
}

/// Worktrees on disk, live or left from earlier runs, with their changes.
#[tauri::command]
pub fn list_worktrees() -> Vec<Value> {
    Worktree::list().into_iter().map(|w| json!({"worktree": w, "stat": w.stat().ok()})).collect()
}

/// Copies a worktree's changes into its checkout, or with `trash` alone deletes it. Either
/// way the worktree, its branch and its live session end. Refused while the agent works.
#[tauri::command]
pub fn worktree_close(id: String, apply: bool, state: tauri::State<Sessions>) -> Result<Option<telar::worktree::Stat>, String> {
    let mut live = state.0.lock().unwrap();
    if live.get(&id).is_some_and(|l| l.running.load(Ordering::SeqCst)) {
        return Err("The agent is still working in this worktree. Stop it first.".into());
    }
    let here = live.contains_key(&id) || state.1.lock().unwrap().contains(&id);
    if !here && crate::sessions::running_elsewhere(&crate::sessions::log_of(&session::data_home(), &id)) {
        return Err("This session may still be running outside this window. Try again once it has finished.".into());
    }
    let w = Worktree::find(&id).map_err(err)?;
    let stat = if apply { Some(w.apply().map_err(err)?) } else { None };
    w.trash().map_err(err)?;
    live.remove(&id); // its thread ends when the task channel closes
    Ok(stat)
}

#[tauri::command]
pub fn stop_session(id: String, state: tauri::State<Sessions>) {
    if let Some(live) = state.0.lock().unwrap().get(&id) {
        live.stop();
    }
}

/// Writes a session as Markdown to a file the user picks. Returns the path, or None if cancelled.
#[tauri::command]
pub async fn export_session(id: String, app: tauri::AppHandle) -> Result<Option<String>, String> {
    use tauri_plugin_dialog::DialogExt;
    let dir = Session::find(&session::data_home(), &id).map_err(err)?;
    let evs = Session::read(&dir).map_err(err)?;
    let title = crate::sessions::title(&session::data_home(), &id).unwrap_or_else(|| id.clone());
    let name = title.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).take(8).collect::<Vec<_>>().join("-");
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().set_title("Export session").set_file_name(format!("{name}.md")).add_filter("Markdown", &["md"]).save_file(move |p| {
        let _ = tx.send(p.and_then(|p| p.into_path().ok()));
    });
    let Some(path) = rx.await.ok().flatten() else { return Ok(None) };
    export(&evs, &path).map_err(err)?;
    Ok(Some(path.display().to_string()))
}

/// Writes the Markdown to `path`, and the conversation's pictures to a folder next to it.
fn export(evs: &[Ev], path: &Path) -> anyhow::Result<()> {
    let folder = format!("{}-images", path.file_stem().unwrap_or_default().to_string_lossy());
    for i in evs.iter().filter_map(pictures).flatten().filter(|i| i.path().is_file()) {
        let dir = path.with_file_name(&folder);
        std::fs::create_dir_all(&dir)?;
        std::fs::copy(i.path(), dir.join(&i.file))?;
    }
    Ok(std::fs::write(path, markdown(evs, &folder))?)
}

fn pictures(e: &Ev) -> Option<&Vec<Image>> {
    match e {
        Ev::User { images, .. } | Ev::ToolResult { images, .. } => Some(images),
        _ => None,
    }
}

/// The conversation as Markdown: messages in full, tool calls and their output clipped, and
/// links to the pictures in `folder`.
fn markdown(evs: &[Ev], folder: &str) -> String {
    let fence = "```";
    let mut md = String::new();
    for e in evs {
        match e {
            Ev::SessionStart { model, cwd, .. } if md.is_empty() => md += &format!("<!-- Telar session · {model} · {cwd} -->\n\n"),
            Ev::User { text, note: true, .. } => md += &format!("> Telar to the agent: {}\n\n", text.strip_prefix("Note from Telar: ").unwrap_or(text).trim().replace('\n', "\n> ")),
            Ev::User { text, .. } => md += &format!("## You\n\n{}\n\n", user_text(text)),
            Ev::Assistant { text, calls, stopped } => {
                if !text.trim().is_empty() {
                    md += &format!("## Telar\n\n{}\n\n", text.trim());
                }
                if *stopped {
                    md += "> Stopped here by the user\n\n";
                }
                for c in calls {
                    md += &format!("**{}** `{}`\n\n", c.name, c.args_json.chars().take(300).collect::<String>().replace('`', "'"));
                }
            }
            Ev::ToolResult { content, .. } => {
                let clip = content.lines().take(30).collect::<Vec<_>>().join("\n").replace(fence, "'''");
                md += &format!("{fence}\n{clip}\n{fence}\n\n");
            }
            Ev::Plan { plan, .. } => md += &format!("## Plan\n\n{plan}\n\n"),
            Ev::Error { message } => md += &format!("> Error: {message}\n\n"),
            _ => {}
        }
        for i in pictures(e).into_iter().flatten() {
            md += &if i.path().is_file() { format!("![Image](<{folder}/{}>)\n\n", i.file) } else { "(An image that is gone)\n\n".into() };
        }
    }
    session::redact(&md)
}

/// The first user message carries the `<env>` note; the user typed what follows it.
/// What the user typed: after the env note, and only the command line of an expanded `/command`.
pub(crate) fn user_text(t: &str) -> String {
    let t = t.rsplit("</env>").next().unwrap_or(t).split("<hook_context>").next().unwrap_or_default().trim();
    let t = t.strip_prefix("<command-name>").and_then(|r| r.split_once("</command-name>")).map_or(t, |(c, _)| c);
    t.replace('\n', " ")
}

/// A past session's events, for showing it in the transcript. Async, so a long log is read off
/// the UI thread and the window can say it is loading.
#[tauri::command]
pub async fn session_events(id: String) -> Result<Vec<Value>, String> {
    let home = session::data_home();
    let dir = Session::find(&home, &id).map_err(err)?;
    let (mut evs, bad) = Session::load(&dir).map_err(err)?;
    evs.extend(session::skipped(bad));
    Ok(with_times(&home, &evs).await)
}

/// The events with what is known of when they were, in milliseconds since 1970. The log itself has
/// no times, so this is not much: a checkpoint has the time of its commit (`at`), and the first
/// message came at some point after the session was made (`after`). That one isn't said of a session
/// that goes on from another, since its first messages are older than it is.
async fn with_times(home: &std::path::Path, evs: &[Ev]) -> Vec<Value> {
    let start = evs.iter().find_map(|e| if let Ev::SessionStart { session, cwd, from, .. } = e { Some((session, cwd, from)) } else { None });
    let commits: Vec<&str> = evs.iter().filter_map(|e| if let Ev::Checkpoint { commit, .. } = e { Some(commit.as_str()) } else { None }).collect();
    let times = match start {
        Some((_, cwd, _)) => telar::checkpoint::Checkpoints::new(home, std::path::Path::new(cwd)).times(&commits).await,
        None => Default::default(),
    };
    let mut made = start.filter(|(.., from)| from.is_none()).and_then(|(id, ..)| session::made(id));
    evs.iter()
        .filter_map(|e| {
            let mut v = serde_json::to_value(e).ok()?;
            match e {
                Ev::Checkpoint { commit, .. } => times.get(commit).map(|t| v["at"] = json!(t)),
                Ev::User { .. } => made.take().map(|t| v["after"] = json!(t)),
                _ => None,
            };
            Some(v)
        })
        .collect()
}

/// A picture of a session as a `data:` URL, to show it.
#[tauri::command]
pub async fn session_image(id: String, file: String) -> Result<String, String> {
    let dir = Session::find(&session::data_home(), &id).map_err(err)?;
    Image::open(&dir, &file).data_url().ok_or_else(|| "this image is gone".into())
}

/// Per-hunk review: reverts the given edit calls. Returns `{id, error}` for the ones that
/// could not be reverted.
#[tauri::command]
pub async fn revert_edits(id: String, calls: Vec<String>) -> Result<Vec<Value>, String> {
    let home = session::data_home();
    let dir = Session::find(&home, &id).map_err(err)?;
    let evs = Session::read(&dir).map_err(err)?;
    let failed = telar::tools::revert(&home, &evs, &calls).await;
    let ids: Vec<String> = calls.into_iter().filter(|c| !failed.iter().any(|(f, _)| f == c)).collect();
    if !ids.is_empty() {
        Session::append(&dir, &Ev::Reverted { ids }).map_err(err)?;
    }
    Ok(failed.into_iter().map(|(id, error)| json!({"id": id, "error": error})).collect())
}

/// The inspector's raw view: the exact provider body of the latest turn (redacted on write).
#[tauri::command]
pub fn last_request(id: String) -> Result<Option<String>, String> {
    let dir = Session::find(&session::data_home(), &id).map_err(err)?;
    Ok(std::fs::read_to_string(dir.join("last_request.json")).ok())
}

/// The project's harness tree, for the composer's `/` menu and the Installed view:
/// commands and user-invocable skills, plus the hooks that will run.
#[tauri::command]
pub fn harness(cwd: String) -> Result<Value, String> {
    let root = std::fs::canonicalize(&cwd).map_err(err)?;
    let trusted = perm::is_trusted(&root);
    let t = telar::tree::load(&root, trusted);
    let commands: Vec<Value> = t
        .commands
        .iter()
        .map(|c| json!({"name": c.name, "description": c.description}))
        .chain(t.skills.iter().map(|s| json!({"name": s.name, "description": s.description, "skill": true})))
        .collect();
    let hooks: Vec<Value> = t.hooks.iter().map(|h| json!({"event": h.event, "matcher": h.matcher, "command": h.command})).collect();
    let agents: Vec<Value> = t.agents.iter().map(|a| json!({"name": a.name, "description": a.description})).collect();
    let mcp: Vec<Value> = telar::mcp::configs(&root, perm::is_trusted(&root)).iter().map(|c| json!({"name": c.name, "source": c.source, "signed_in": telar::mcp_auth::remote(c).is_some_and(|url| telar::mcp_auth::signed_in(&url))})).collect();
    // For one of Claude Code's (`claude` is its id) also what turning it on would run.
    let plugins: Vec<Value> = telar::plugin::all(&root, trusted).iter().map(|p| {
        let (hooks, servers) = if p.claude.is_some() { p.runs() } else { Default::default() };
        json!({"name": p.name, "version": p.version, "description": p.description, "source": p.source, "commit": p.commit, "claude": p.claude, "on": p.on, "hooks": hooks, "servers": servers})
    }).collect();
    Ok(json!({"commands": commands, "hooks": hooks, "agents": agents, "mcp": mcp, "plugins": plugins, "sources": t.sources, "trusted": trusted}))
}

/// The project's files, for the composer's @ menu.
#[tauri::command]
pub async fn project_files(cwd: String) -> Result<Vec<String>, String> {
    let ws = Workspace::new(&cwd).map_err(err)?;
    tokio::task::spawn_blocking(move || ws.files(5000)).await.map_err(err)
}

/// What fills the context, from the latest request: base instructions, project instructions,
/// tool schemas and the conversation, in characters. The UI scales these to the token count
/// the provider reported.
#[tauri::command]
pub fn context_parts(id: String) -> Result<Option<Value>, String> {
    let Some(text) = last_request(id)? else { return Ok(None) };
    Ok(Some(context_split(&serde_json::from_str(&text).map_err(err)?)))
}

fn context_split(b: &Value) -> Value {
    let text = |v: &Value| v.as_str().map(String::from).unwrap_or_else(|| if v.is_null() { String::new() } else { v.to_string() });
    let msgs = b["messages"].as_array().cloned().unwrap_or_default();
    let (sys, rest): (Vec<&Value>, Vec<&Value>) = msgs.iter().partition(|m| m["role"] == "system");
    let system = sys.iter().map(|m| text(&m["content"])).collect::<String>() + &text(&b["system"]);
    let memory = system.find("\n\n# Project instructions (").map_or(0, |at| system.len() - at);
    json!({
        "system": system.len() - memory,
        "memory": memory,
        "tools": if b["tools"].is_null() { 0 } else { b["tools"].to_string().len() },
        "history": rest.iter().map(|m| m.to_string().len()).sum::<usize>(),
    })
}

#[tauri::command]
pub async fn list_models() -> Vec<telar::catalog::Model> {
    telar::catalog::models().await
}

#[tauri::command]
pub async fn pick_folder(app: tauri::AppHandle) -> Option<String> {
    use tauri_plugin_dialog::DialogExt;
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.dialog().file().set_title("Choose a project folder").pick_folder(move |p| {
        let _ = tx.send(p.and_then(|p| p.into_path().ok()).map(|p| p.display().to_string()));
    });
    rx.await.ok().flatten()
}

#[tauri::command]
pub fn home_dir() -> String {
    session::home().display().to_string()
}

/// Where each provider's credentials come from: "environment", "keyring", or null.
/// Names and sources only, never values.
#[tauri::command]
pub fn connect_status() -> Value {
    let mut out = serde_json::Map::new();
    for (p, need, _) in telar::creds::PROVIDERS {
        let src: Option<Vec<&str>> = need.iter().map(|v| telar::creds::source(v)).collect();
        out.insert(p.into(), json!(src.map(|s| if s.contains(&"environment") { "environment" } else { "keyring" })));
    }
    Value::Object(out)
}

/// Saves a single-key provider's key (Anthropic, Tavily, one from providers.toml) to the OS
/// keyring.
#[tauri::command]
pub fn save_key(provider: String, key: String) -> Result<(), String> {
    let var = match provider.as_str() {
        "anthropic" => "ANTHROPIC_API_KEY".into(),
        "tavily" => "TAVILY_API_KEY".into(),
        p => telar::providers::custom::find(p).map_err(err)?.and_then(|c| c.key_env).ok_or_else(|| format!("{p} takes no key here"))?,
    };
    let key = key.trim();
    if key.len() < 8 || key.contains(char::is_whitespace) {
        return Err("That doesn't look like an API key.".into());
    }
    telar::creds::set(&var, key).map_err(err)
}

/// Cloudflare: checks the token by listing its accounts. With one account (or
/// `account` chosen), saves token, account and gateway to the keyring and returns
/// `{connected: name}`; with several, returns `{accounts: [[id, name], ...]}` to pick from.
#[tauri::command]
pub async fn connect_cloudflare(token: String, account: Option<String>, gateway: Option<String>) -> Result<Value, String> {
    let token = token.trim().to_string();
    let accounts = telar::connect::cloudflare_accounts(&token).await.map_err(err)?;
    let pick = match (&account, accounts.as_slice()) {
        (Some(id), _) => accounts.iter().find(|(a, _)| a == id).cloned(),
        (None, [one]) => Some(one.clone()),
        (None, []) => return Err("This token can't see any account. Give it Account · Workers AI · Read.".into()),
        _ => None,
    };
    let Some((id, name)) = pick else { return Ok(json!({ "accounts": accounts })) };
    telar::creds::set("CF_API_TOKEN", &token).map_err(err)?;
    telar::creds::set("CF_ACCOUNT_ID", &id).map_err(err)?;
    match gateway.map(|g| g.trim().to_string()).filter(|g| !g.is_empty()) {
        Some(g) => telar::creds::set("CF_GATEWAY_ID", &g).map_err(err)?,
        None => {
            telar::creds::remove("CF_GATEWAY_ID").map_err(err)?;
        }
    }
    Ok(json!({ "connected": name }))
}

/// Removes a provider's keys from the keyring (environment variables stay).
#[tauri::command]
pub fn forget_provider(provider: String) -> Result<(), String> {
    let (_, need, opt) = telar::creds::PROVIDERS.iter().find(|(p, _, _)| *p == provider).ok_or("unknown provider")?;
    for v in need.iter().chain(opt.iter()) {
        telar::creds::remove(v).map_err(err)?;
    }
    Ok(())
}

#[tauri::command]
pub fn data_dir() -> String {
    session::data_home().display().to_string()
}

/// OpenRouter one-click sign-in (OAuth PKCE); the key goes to the OS keyring.
#[tauri::command]
pub async fn connect_openrouter() -> Result<String, String> {
    use telar::connect as c;
    let pkce = c::Pkce::new();
    let (cb, wait) = c::callback_listener().await.map_err(err)?;
    let url = c::openrouter_auth_url(&pkce, Some(&cb), None);
    if !c::open_browser(&url) {
        return Err(format!("could not open a browser; open {url}"));
    }
    let (code, st) = tokio::time::timeout(std::time::Duration::from_secs(300), wait).await.map_err(|_| "timed out waiting for the browser".to_string())?.map_err(err)?;
    if st != pkce.state {
        return Err("the sign-in reply did not match this request; try again".into());
    }
    let key = c::openrouter_exchange(&code, &pkce.verifier).await.map_err(err)?;
    let info = c::openrouter_check(&key).await.map_err(err)?;
    telar::creds::set("OPENROUTER_API_KEY", &key).map_err(err)?;
    Ok(info)
}

fn mcp_server(cwd: &str, name: &str) -> Result<telar::mcp::Config, String> {
    let root = std::fs::canonicalize(cwd).map_err(err)?;
    telar::mcp::find(&root, perm::is_trusted(&root), name).map_err(err)
}

/// Ends the sign-in that waits for the browser: by a message, or dropped for a newer one.
static MCP_LOGIN: Mutex<Option<tokio::sync::oneshot::Sender<()>>> = Mutex::new(None);

/// Signs in to a remote MCP server in the browser. The tokens go to the OS keyring; running
/// sessions connect to it at their next step.
#[tauri::command]
pub async fn mcp_login(cwd: String, server: String) -> Result<(), String> {
    let c = mcp_server(&cwd, &server)?;
    let (tx, cancelled) = tokio::sync::oneshot::channel();
    *MCP_LOGIN.lock().unwrap() = Some(tx);
    let login = telar::mcp_auth::login(&c, |url| open_url(url.into()).map_err(|_| anyhow::anyhow!("could not open a browser")));
    tokio::select! {
        r = login => r.map_err(|e| session::redact(&err(e))),
        _ = cancelled => Ok(()),
    }
}

#[tauri::command]
pub fn mcp_login_cancel() {
    MCP_LOGIN.lock().unwrap().take();
}

#[tauri::command]
pub fn mcp_logout(cwd: String, server: String) -> Result<(), String> {
    let url = telar::mcp_auth::remote(&mcp_server(&cwd, &server)?).ok_or("this server has no sign-in")?;
    telar::mcp_auth::logout(&url).map(drop).map_err(err)
}

/// The other coding agents of the public registry, with what is connected.
#[tauri::command]
pub async fn agents_list() -> Result<Vec<telar::agents::Listed>, String> {
    telar::agents::list().await.map_err(err)
}

#[tauri::command]
pub fn agents_connected() -> Vec<telar::agents::Listed> {
    telar::agents::connected()
}

/// The one agent being connected or signed in to. Dropping the sender ends it.
static AGENT: Mutex<Option<tokio::sync::oneshot::Sender<()>>> = Mutex::new(None);

/// `None`: cancelled, or another one took its place.
async fn unless_cancelled(work: impl Future<Output = anyhow::Result<telar::agents::State>>) -> Result<Option<telar::agents::State>, String> {
    let (tx, cancelled) = tokio::sync::oneshot::channel();
    *AGENT.lock().unwrap() = Some(tx);
    tokio::select! {
        r = work => r.map(Some).map_err(|e| session::redact(&err(e))),
        _ = cancelled => Ok(None),
    }
}

#[tauri::command]
pub async fn agent_connect(name: String) -> Result<Option<telar::agents::State>, String> {
    unless_cancelled(telar::agents::connect(&name)).await
}

#[tauri::command]
pub async fn agent_sign_in(name: String, method: String) -> Result<Option<telar::agents::State>, String> {
    unless_cancelled(telar::agents::sign_in(&name, &method, telar::agents::Term::Window)).await
}

#[tauri::command]
pub fn agent_cancel() {
    AGENT.lock().unwrap().take();
}

#[tauri::command]
pub fn agent_remove(name: String) -> Result<(), String> {
    telar::agents::remove(&name).map(drop).map_err(err)
}

/// Uncaught errors from the webview, so they reach the app's stderr (the webview's own
/// console is out of reach in a release build).
#[tauri::command]
pub fn ui_log(message: String) {
    eprintln!("telar ui: {}", session::redact(&message));
}

/// Opens Cloudflare's API-token page (a fixed URL, so the webview can't open arbitrary ones).
#[tauri::command]
pub fn open_cloudflare_tokens() {
    telar::connect::open_browser(telar::connect::CLOUDFLARE_TOKEN_URL);
}

/// What a link in a reply may open: web pages and mail, never files, scripts or an app's own
/// scheme. The address was written by a model, so it is parsed and rebuilt, not passed through.
fn web_url(url: &str) -> Option<String> {
    let mut url = tauri::Url::parse(url).ok()?;
    match url.scheme() {
        "http" | "https" => {}
        "mailto" => url.set_query(None), // some mail programs take attachments from here
        _ => return None,
    }
    Some(url.into())
}

/// Opens a link from a reply in the system browser; the app's own window never leaves the app.
#[tauri::command]
pub fn open_url(url: String) -> Result<(), String> {
    let url = web_url(&url).ok_or("only web and mail links can be opened")?;
    if telar::connect::open_browser(&url) { Ok(()) } else { Err(format!("could not open a browser; open {url}")) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use telar::providers::Call;

    #[test]
    fn only_web_and_mail_links_open() {
        assert_eq!(web_url("https://example.com/a?b=c&d"), Some("https://example.com/a?b=c&d".into()));
        assert_eq!(web_url("mailto:a@b.c?attach=/etc/passwd"), Some("mailto:a@b.c".into()));
        for bad in ["javascript:alert(1)", "java\nscript:alert(1)", "data:text/html,x", "file:///etc/passwd", "vscode://x", "--help", "/etc/passwd", "//evil.example", ""] {
            assert_eq!(web_url(bad), None, "{bad}");
        }
    }

    fn log(home: &std::path::Path, evs: &[Ev]) -> String {
        let mut s = Session::create(home).unwrap();
        s.log(&Ev::SessionStart { session: s.id.clone(), model: "m".into(), cwd: "/p/demo".into(), mode: "ask".into(), trusted: false, from: None, profile: String::new(), repo: None }).unwrap();
        for e in evs {
            s.log(e).unwrap();
        }
        s.id
    }

    #[tokio::test]
    async fn a_loaded_session_says_when_where_that_is_known() {
        let (home, proj) = (std::env::temp_dir().join(format!("telar-times-{}", std::process::id())), std::env::temp_dir().join(format!("telar-times-p-{}", std::process::id())));
        std::fs::create_dir_all(&proj).unwrap();
        let commit = telar::checkpoint::Checkpoints::new(&home, &proj).snapshot("turn 1").await.unwrap();
        let start = |from: Option<&str>| Ev::SessionStart { session: session::new_id(), model: "m".into(), cwd: proj.display().to_string(), mode: "ask".into(), trusted: false, from: from.map(Into::into), profile: String::new(), repo: None };
        let user = Ev::User { text: "x".into(), images: vec![], note: false };
        let gone = Ev::Checkpoint { turn: 2, commit: "1".repeat(40) };
        let evs = [start(None), user.clone(), Ev::Checkpoint { turn: 1, commit }, user.clone(), gone];
        let timed = with_times(&home, &evs).await;
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
        let near = |v: &Value| (now - v.as_i64().unwrap()).abs() < 20_000;
        assert!(near(&timed[1]["after"]) && near(&timed[2]["at"]), "{timed:?}");
        assert!(timed[3].get("after").is_none() && timed[4].get("at").is_none(), "{timed:?}");
        let resumed = with_times(&home, &[start(Some("earlier")), user]).await;
        assert!(resumed[1].get("after").is_none(), "its messages are older than the session");
        let _ = (std::fs::remove_dir_all(&home), std::fs::remove_dir_all(&proj));
    }

    #[test]
    fn context_split_finds_each_part() {
        let b = json!({"messages": [{"role": "system", "content": "base\n\n# Project instructions (AGENTS.md)\n\nuse tabs"}, {"role": "user", "content": "hi"}], "tools": [{"name": "read"}]});
        let p = context_split(&b);
        assert_eq!(p["memory"], "\n\n# Project instructions (AGENTS.md)\n\nuse tabs".len());
        assert_eq!(p["system"], 4);
        assert!(p["tools"].as_u64().unwrap() > 0 && p["history"].as_u64().unwrap() > 0);
        // Anthropic shape: a top-level system, no system message.
        assert_eq!(context_split(&json!({"system": "base", "messages": []}))["system"], 4);
    }

    #[test]
    fn a_session_exports_as_markdown() {
        let home = std::env::temp_dir().join(format!("telar-bridge-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let user = |t: &str| Ev::User { text: t.into(), images: vec![], note: false };
        let first = log(&home, &[user("<env>x</env>\n\nFix the Parser"), Ev::Assistant { text: "Fixed it.".into(), calls: vec![Call { id: "1".into(), name: "edit".into(), args_json: "{\"path\":\"p.rs\"}".into() }], stopped: false }, Ev::ToolResult { id: "1".into(), name: "edit".into(), ok: true, content: "ok".into(), images: vec![] }]);
        let evs = Session::read(&Session::find(&home, &first).unwrap()).unwrap();
        let md = markdown(&evs, "x");
        assert!(md.contains("## You\n\nFix the Parser") && !md.contains("<env>"), "{md}");
        assert!(md.contains("**edit** `{\"path\":\"p.rs\"}`") && md.contains("```\nok\n```"), "{md}");

        // What Telar told the agent isn't something the user said.
        let note = Ev::User { text: "Note from Telar: go on.\nBriefly.".into(), images: vec![], note: true };
        assert_eq!(markdown(&[note], "x"), "> Telar to the agent: go on.\n> Briefly.\n\n");

        let cut = Ev::Assistant { text: "It starts with".into(), calls: vec![], stopped: true };
        assert_eq!(markdown(&[cut], "x"), "## Telar\n\nIt starts with\n\n> Stopped here by the user\n\n");

        // Pictures go into a folder beside the file.
        let shot = Image::save(&home, &image::sample(9)).unwrap();
        let id = log(&home, &[Ev::User { text: "Look".into(), images: vec![shot.clone()], note: false }]);
        let evs = Session::read(&Session::find(&home, &id).unwrap()).unwrap();
        export(&evs, &home.join("My talk.md")).unwrap();
        let md = std::fs::read_to_string(home.join("My talk.md")).unwrap();
        assert!(md.contains(&format!("## You\n\nLook\n\n![Image](<My talk-images/{}>)", shot.file)), "{md}");
        assert_eq!(std::fs::read(home.join("My talk-images").join(&shot.file)).unwrap(), image::sample(9));
        let _ = std::fs::remove_dir_all(&home);
    }

    /// A scripted agent in a new temp folder, with what it sends to the window.
    fn scripted(name: &str, script: Value) -> (Agent, mpsc::UnboundedSender<Input>, Out, Arc<Mutex<Vec<Value>>>, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("telar-runs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("proj")).unwrap();
        let sess = Session::create(&dir).unwrap();
        let tools = telar::tools::Tools::new(Workspace::new(dir.join("proj")).unwrap(), sess.dir.join("out"));
        let mut agent = Agent::new(Provider::scripted(serde_json::from_value(script).unwrap()), tools, Perm::new(Mode::Ask), sess, String::new());
        let (tx, rx) = mpsc::unbounded_channel();
        agent.steer = Some(rx);
        let seen = Arc::new(Mutex::new(vec![]));
        let log = seen.clone();
        (agent, tx, Arc::new(move |v| log.lock().unwrap().push(v)), seen, dir)
    }

    fn types(seen: &Mutex<Vec<Value>>) -> Vec<String> {
        seen.lock().unwrap().iter().filter_map(|v| match v["type"].as_str()? {
            t @ ("user" | "assistant") => Some(format!("{t} {}", v["text"].as_str()?)),
            t @ "done" => Some(format!("{t} {}", v["reason"].as_str()?)),
            t @ ("permission_request" | "tool_result") => Some(t.into()),
            _ => None,
        }).collect()
    }

    #[tokio::test]
    async fn stop_before_the_run_begins_holds_and_a_waiting_message_starts_the_next() {
        let (mut agent, tx, out, seen, dir) = scripted("early", json!([[{"text_delta": "Hi."}]]));
        let (stop, running) = (watch::channel(true).0, AtomicBool::new(true));
        // Pictures stay with the message they came with.
        let with = |text: &str, side| Input { text: text.into(), images: image::save_all(&agent.session.dir, &[image::sample(side)]).unwrap() };
        let (first, second) = (with("first", 8), with("second", 9));
        let sent = [first.images.clone(), second.images.clone()];
        tx.send(second).unwrap();
        drop(tx);
        runs(&mut agent, Some(first), |t| (t.to_string(), vec![]), &stop, &running, &out, None).await;
        assert_eq!(types(&seen), ["user first", "done stopped", "user second", "assistant Hi.", "done done"]);
        assert!(!running.load(Ordering::SeqCst) && !*stop.borrow());
        let logged = Session::read(&agent.session.dir).unwrap();
        let kept: Vec<_> = logged.iter().filter_map(|e| if let Ev::User { images, .. } = e { Some(images.clone()) } else { None }).collect();
        assert_eq!(kept, sent);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn the_small_model_names_a_session_once_after_its_first_reply() {
        let say = |t: &str, cost: f64| json!([{"text_delta": t}, {"usage": {"input": 10, "cached": 0, "output": 2, "cost": cost}}]);
        let (mut agent, tx, out, seen, dir) = scripted("title", json!([say("Hecho.", 1.0), say("De nada.", 1.0)]));
        agent.small = Some(Arc::new(Provider::scripted(serde_json::from_value(json!([say("\"Arreglar el analizador\"\n", 0.5), say("Never asked for", 9.0)])).unwrap())));
        let id = agent.session.id.clone();
        agent.session.log(&Ev::SessionStart { session: id.clone(), model: "m".into(), cwd: "/p".into(), mode: "ask".into(), trusted: false, from: None, profile: String::new(), repo: None }).unwrap();
        // The second message comes once the title is there.
        let (log, tx) = (seen.clone(), Mutex::new(Some(tx)));
        let watch: Out = Arc::new(move |v| {
            if v["type"] == "title" {
                let _ = tx.lock().unwrap().take().unwrap().send("gracias".into());
            }
            out(v);
        });
        runs(&mut agent, Some("arregla el analizador".into()), |t| (t.to_string(), vec![]), &watch::channel(false).0, &AtomicBool::new(true), &watch, Some((&dir, "arregla el analizador"))).await;
        assert_eq!(crate::sessions::title(&dir, &id).as_deref(), Some("Arreglar el analizador"));
        let log = log.lock().unwrap();
        assert_eq!(log.iter().filter(|v| v["type"] == "title").count(), 1);
        assert_eq!(log.last().unwrap()["cost"], 2.5, "the session's total has the title's cost");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn a_title_that_fails_or_has_no_model_changes_nothing() {
        for small in [None, Some(Arc::new(Provider::scripted(vec![])))] {
            let (mut agent, tx, out, seen, dir) = scripted(if small.is_some() { "title-fails" } else { "no-title" }, json!([[{"text_delta": "Hi."}]]));
            agent.small = small;
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                drop(tx);
            });
            runs(&mut agent, Some("x".into()), |t| (t.to_string(), vec![]), &watch::channel(false).0, &AtomicBool::new(true), &out, Some((&dir, "x"))).await;
            assert_eq!(types(&seen), ["user x", "assistant Hi.", "done done"]);
            assert!(!crate::sessions::named(&dir, &agent.session.id) && !seen.lock().unwrap().iter().any(|v| v["type"] == "title" || v["type"] == "error"));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[tokio::test]
    async fn stop_at_a_prompt_ends_the_whole_turn() {
        let call = |id: &str| json!({"tool_call": {"id": id, "name": "bash", "args_json": "{\"command\": \"touch made\"}"}});
        let (mut agent, tx, out, seen, dir) = scripted("prompt", json!([[call("1"), call("2")], [{"text_delta": "Next."}]]));
        let stop = Arc::new(watch::channel(false).0);
        let (reply_tx, reply_rx) = std_mpsc::channel();
        let prompts = Prompts { rx: Arc::new(Mutex::new(reply_rx)), seq: Default::default(), stop: stop.clone() };
        let (p, o) = (prompts.clone(), out.clone());
        agent.asker = Some(Arc::new(move |_, _, _, _| match p.ask(|n| {
            o(json!({"type": "permission_request"}));
            // Stop, from the window's thread, while the prompt blocks this one.
            let (stop, seq, replies) = (p.stop.clone(), p.seq.clone(), reply_tx.clone());
            assert_eq!(n, 1, "no second prompt after Stop");
            std::thread::spawn(move || press_stop(&stop, &seq, &replies));
        }) {
            Reply::Permission(a) => a,
            _ => Answer::Deny,
        }));
        drop(tx);
        runs(&mut agent, Some("x".into()), |t| (t.to_string(), vec![]), &stop, &AtomicBool::new(true), &out, None).await;
        assert_eq!(types(&seen), ["user x", "assistant ", "permission_request", "tool_result", "tool_result", "done stopped"]);
        assert!(matches!(prompts.ask(|_| panic!("shown after Stop")), Reply::Cancel));
        let logged = Session::read(&agent.session.dir).unwrap();
        assert_eq!(logged.iter().filter(|e| matches!(e, Ev::ToolResult { ok: false, .. })).count(), 2, "both results are in the log");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The mode the user approves a plan in is the one the window's switch shares, and Stop
    /// while a plan waits approves nothing.
    #[tokio::test]
    async fn a_plan_is_approved_or_stopped_from_the_window() {
        let submit = || json!([[{"tool_call": {"id": "1", "name": "submit_plan", "args_json": "{\"plan\": \"# P\"}"}}], [{"text_delta": "Done."}]]);
        for approve in [true, false] {
            let (mut agent, tx, out, seen, dir) = scripted(if approve { "plan-yes" } else { "plan-stop" }, submit());
            let mode = watch::Sender::new(Mode::Plan);
            agent.mode = Some(mode.clone());
            let stop = Arc::new(watch::channel(false).0);
            let (reply_tx, reply_rx) = std_mpsc::channel();
            let prompts = Prompts { rx: Arc::new(Mutex::new(reply_rx)), seq: Default::default(), stop: stop.clone() };
            agent.planner = Some(Arc::new(move |_, modes| match prompts.ask(|n| {
                let (stop, seq, replies, mode) = (prompts.stop.clone(), prompts.seq.clone(), reply_tx.clone(), modes[0]);
                std::thread::spawn(move || match approve {
                    true => replies.send((n, Reply::Plan(PlanAnswer::Approve { mode, edited: None }))).unwrap(),
                    false => press_stop(&stop, &seq, &replies),
                });
            }) {
                Reply::Plan(a) => Some(a),
                _ => None,
            }));
            drop(tx);
            runs(&mut agent, Some("x".into()), |t| (t.to_string(), vec![]), &stop, &AtomicBool::new(true), &out, None).await;
            let (want, end) = if approve { (Mode::AcceptEdits, "done done") } else { (Mode::Plan, "done stopped") };
            assert_eq!((*mode.borrow(), types(&seen).last().unwrap().as_str()), (want, end));
            assert_eq!(agent.session.dir.join("plan.md").exists(), approve);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    #[test]
    fn a_command_session_is_titled_by_what_was_typed() {
        assert_eq!(user_text("<env>\nos: linux\n</env>\n\n<command-name>/explain a.py</command-name>\n\nExplain the file.\nARGUMENTS: a.py"), "/explain a.py");
        assert_eq!(user_text("<env></env>\n\nfix the\nparser"), "fix the parser");
    }
}

/// The Memory sheet: both memories, skills waiting for review, recipes and schedules.
#[tauri::command]
pub fn memory_page(cwd: String) -> Result<Value, String> {
    let root = std::fs::canonicalize(&cwd).map_err(err)?;
    let mem = |scope: &str| -> Result<Value, String> {
        let f = telar::memory::file(&root, scope).map_err(err)?;
        Ok(json!({"path": f, "entries": telar::memory::entries(&f)}))
    };
    // With the installed skill each one repeats, and what accepting it would replace.
    let proposals: Vec<Value> = telar::memory::proposals().iter().map(|p| json!({
        "name": p.name, "description": p.description, "project": p.project, "instructions": p.instructions,
        "text": p.text(), "like": p.like(), "replaces": {"project": p.replaces(false), "user": p.replaces(true)},
    })).collect();
    let recipes: Vec<Value> = telar::recipe::list(&root).into_iter().map(|r| json!({"name": r.name, "description": r.description, "params": r.params, "model": r.model, "project": r.project, "ok": !r.prompt.is_empty()})).collect();
    Ok(json!({
        "project": mem("project")?, "user": mem("user")?, "limit": telar::memory::LIMIT,
        "proposals": proposals, "recipes": recipes, "schedules": telar::recipe::schedules(),
    }))
}

#[tauri::command]
pub fn memory_remove(cwd: String, scope: String, entry: String) -> Result<(), String> {
    let f = telar::memory::file(Path::new(&cwd), &scope).map_err(err)?;
    telar::memory::update(&f, "remove", "", &entry).map(|_| ()).map_err(err)
}

/// `text` and `old` are what the page showed: the proposal, and the skill it replaces.
#[tauri::command]
pub fn curator_accept(name: String, user: bool, text: String, old: Option<String>) -> Result<String, String> {
    telar::memory::accept_shown(&name, user, &text, old.as_deref()).map(|d| d.display().to_string()).map_err(err)
}

/// Skills that go unused or repeat each other. Reads every session log, so off the UI thread.
#[tauri::command]
pub async fn curator_check(cwd: String) -> Result<telar::curator::Report, String> {
    let root = std::fs::canonicalize(&cwd).map_err(err)?;
    let check = move || telar::curator::check(&root, perm::is_trusted(&root), telar::curator::DAYS);
    tauri::async_runtime::spawn_blocking(check).await.map_err(err)
}

#[tauri::command]
pub async fn curator_archive(cwd: String, name: String) -> Result<(), String> {
    let root = std::fs::canonicalize(&cwd).map_err(err)?;
    telar::curator::archive(&root, &name).map(|_| ()).map_err(err)
}

#[tauri::command]
pub async fn curator_restore(cwd: String, name: String) -> Result<(), String> {
    let root = std::fs::canonicalize(&cwd).map_err(err)?;
    telar::curator::restore(&root, &name).map(|_| ()).map_err(err)
}

#[tauri::command]
pub fn curator_reject(name: String) -> Result<(), String> {
    telar::memory::reject(&name).map_err(err)
}

/// A recipe as a session start: the filled prompt and the settings to run it with. A
/// project recipe's mode counts only in a trusted folder, as on the command line.
#[tauri::command]
pub fn recipe_prompt(cwd: String, name: String, params: Vec<String>) -> Result<Value, String> {
    let root = std::fs::canonicalize(&cwd).map_err(err)?;
    let r = telar::recipe::find(&root, &name).map_err(err)?;
    let trusted = perm::is_trusted(&root);
    let mode = r.mode.clone().filter(|_| !r.project || trusted);
    // A project's limit holds only when it is lower than the user's.
    let limit = if r.project { perm::stricter(perm::load_settings(&mut Perm::new(Mode::Plan), &root, trusted).map_err(err)?.max_cost, r.max_cost) } else { r.max_cost };
    Ok(json!({"prompt": r.render(&params).map_err(err)?, "model": r.model_for(trusted), "mode": mode, "profile": r.profile, "max_cost": limit, "worktree": r.worktree}))
}

#[tauri::command]
pub fn schedule_remove(name: String) -> Result<(), String> {
    telar::recipe::remove(&name).map_err(err)
}

#[tauri::command]
pub fn schedule_run(name: String) -> Result<(), String> {
    telar::recipe::run_now(&name).map_err(err)
}
