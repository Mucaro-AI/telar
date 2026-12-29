pub mod bridge;
pub mod changes;
mod evolve;
pub mod fake_core;
pub mod rewind;
pub mod sessions;
pub mod settings;
mod usage;

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tauri::ipc::Channel;

/// Words the fake model "types": prose with a little code, ~4 chars each.
const WORDS: &str = "The loop reads the file then runs the tests and if they fail it \
  edits `src/lib.rs` again before calling cargo test -- --nocapture so the \
  output stays short; fn main() { println!(\"ok\"); } keeps the cache prefix stable.";

pub fn token(i: usize) -> &'static str {
  let words: Vec<&'static str> = WORDS.split(' ').filter(|w| !w.is_empty()).collect();
  words[i % words.len()]
}

pub fn now_us() -> u128 {
  std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_micros()
}

/// One ACP `session/update` notification. Both paths send this exact string,
/// so the only difference measured is the transport.
pub fn update_json(i: usize) -> String {
  serde_json::json!({
    "jsonrpc": "2.0",
    "method": "session/update",
    "params": {
      "sessionId": "bench",
      "update": { "sessionUpdate": "agent_message_chunk", "content": { "type": "text", "text": format!("{} ", token(i)) } },
      "_meta": { "i": i, "t": now_us() as u64 }
    }
  })
  .to_string()
}

/// Paces `count` items at `rate` per second (0 = as fast as possible),
/// sleeping against an absolute schedule so drift doesn't accumulate.
pub fn paced(rate: u32, count: usize, mut f: impl FnMut(usize) -> bool) {
  let start = Instant::now();
  for i in 0..count {
    if rate > 0 {
      let due = start + Duration::from_secs_f64(i as f64 / rate as f64);
      if let Some(wait) = due.checked_duration_since(Instant::now()) {
        std::thread::sleep(wait);
      }
    }
    if !f(i) {
      break;
    }
  }
}

/// Path A: core in-process, tokens pushed to the webview over a Tauri Channel.
#[tauri::command]
fn stream_inproc(rate: u32, count: usize, on: Channel<String>) {
  std::thread::spawn(move || paced(rate, count, |i| on.send(update_json(i)).is_ok()));
}

#[derive(Default)]
struct Acp {
  child: Option<(Child, ChildStdin)>,
  sink: Arc<Mutex<Option<Channel<String>>>>,
}

/// Path B: core out-of-process (`--fake-acp-core`), JSON-RPC over stdio,
/// each line relayed unparsed to the webview Channel.
#[tauri::command]
fn stream_acp(rate: u32, count: usize, on: Channel<String>, state: tauri::State<Mutex<Acp>>) -> Result<(), String> {
  let mut acp = state.lock().unwrap();
  *acp.sink.lock().unwrap() = Some(on);
  if acp.child.is_none() {
    let mut child = Command::new(std::env::current_exe().map_err(|e| e.to_string())?)
      .arg("--fake-acp-core")
      .stdin(Stdio::piped())
      .stdout(Stdio::piped())
      .spawn()
      .map_err(|e| e.to_string())?;
    let stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let sink = acp.sink.clone();
    std::thread::spawn(move || {
      for line in BufReader::new(stdout).lines().map_while(Result::ok) {
        if let Some(ch) = sink.lock().unwrap().as_ref() {
          let _ = ch.send(line);
        }
      }
    });
    acp.child = Some((child, stdin));
  }
  let (_, stdin) = acp.child.as_mut().unwrap();
  let req = serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "_telar/bench_stream", "params": { "rate": rate, "count": count } });
  writeln!(stdin, "{req}").and_then(|_| stdin.flush()).map_err(|e| e.to_string())
}

/// Which bench scenario to run, from TELAR_BENCH (unset = normal app).
#[tauri::command]
fn bench_mode() -> Option<String> {
  std::env::var("TELAR_BENCH").ok()
}

/// Writes a bench result next to the spike, then quits if asked to.
#[tauri::command]
fn bench_report(app: tauri::AppHandle, name: String, json: String) -> Result<String, String> {
  bench_mode().ok_or("not a bench run")?; // it names a file, so only when asked for
  let dir = std::env::var("TELAR_BENCH_OUT").unwrap_or_else(|_| "bench-out".into());
  std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
  let path = format!("{dir}/{name}.json");
  std::fs::write(&path, json).map_err(|e| e.to_string())?;
  if std::env::var("TELAR_BENCH_EXIT").is_ok() {
    app.exit(0);
  }
  Ok(path)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
  tauri::Builder::default()
    .manage(Mutex::new(Acp::default()))
    .manage(bridge::Sessions::default())
    .plugin(tauri_plugin_dialog::init())
    .plugin(tauri_plugin_notification::init())
    .setup(|app| {
      if cfg!(debug_assertions) {
        app.handle().plugin(tauri_plugin_log::Builder::default().level(log::LevelFilter::Info).build())?;
      }
      // Once the start is over and before much has begun; it gives way when a session starts.
      tauri::async_runtime::spawn(async {
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        telar::checkpoint::tidy(&telar::session::data_home()).await;
      });
      Ok(())
    })
    .on_window_event(sessions::on_window_event)
    .invoke_handler(tauri::generate_handler![
      bridge::warm,
      stream_inproc,
      stream_acp,
      bench_mode,
      bench_report,
      bridge::start_session,
      bridge::send_message,
      bridge::reply,
      bridge::stop_session,
      sessions::list_sessions,
      sessions::list_projects,
      sessions::set_session_meta,
      sessions::delete_session,
      sessions::restore_sessions,
      sessions::close_seen,
      sessions::quit,
      bridge::session_events,
      bridge::session_image,
      bridge::list_models,
      bridge::pick_folder,
      bridge::home_dir,
      settings::settings_get,
      settings::settings_set,
      settings::settings_list,
      settings::providers_get,
      settings::provider_add,
      settings::provider_remove,
      settings::trust_review,
      settings::trust_set,
      bridge::connect_status,
      bridge::connect_openrouter,
      bridge::set_mode,
      bridge::set_model,
      sessions::search_sessions,
      bridge::export_session,
      bridge::save_key,
      bridge::connect_cloudflare,
      bridge::forget_provider,
      bridge::data_dir,
      bridge::open_cloudflare_tokens,
      bridge::open_url,
      bridge::mcp_login,
      bridge::mcp_login_cancel,
      bridge::mcp_logout,
      bridge::agents_list,
      bridge::agents_connected,
      bridge::agent_connect,
      bridge::agent_sign_in,
      bridge::agent_cancel,
      bridge::agent_remove,
      bridge::ui_log,
      bridge::set_lang,
      bridge::revert_edits,
      rewind::rewind_preview,
      rewind::rewind_files,
      rewind::rewind_undo,
      bridge::last_request,
      bridge::context_parts,
      bridge::harness,
      bridge::project_files,
      bridge::worktree_stat,
      bridge::list_worktrees,
      bridge::memory_page,
      bridge::memory_remove,
      bridge::curator_accept,
      bridge::curator_reject,
      bridge::curator_check,
      bridge::curator_archive,
      bridge::curator_restore,
      evolve::evolve_state,
      evolve::evolve_changes,
      evolve::evolve_start,
      evolve::evolve_stop,
      evolve::evolve_apply,
      evolve::evolve_undo,
      evolve::evolve_task,
      evolve::evolve_task_remove,
      bridge::recipe_prompt,
      bridge::schedule_remove,
      bridge::schedule_run,
      bridge::worktree_close,
      usage::usage,
      changes::changes_status,
      changes::changes_diff,
      changes::changes_commit,
      changes::changes_push,
      changes::changes_pull_request,
    ])
    .run(tauri::generate_context!())
    .expect("error while building tauri application");
}
