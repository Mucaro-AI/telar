//! The Improve page: searches for better instructions (`telar::evolve`), which run as a
//! process of their own, so that they go on when the app is closed.

use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;
use telar::evolve;

fn err(e: impl Into<anyhow::Error>) -> String {
  format!("{:#}", e.into())
}

#[tauri::command(async)]
pub fn evolve_state() -> Value {
  let applied = evolve::read(&evolve::applied());
  let runs: Vec<Value> = evolve::list().into_iter().map(|(run, running)| json!({"run": run, "running": running, "better": run.verdict().map(|v| v.better), "in_use": run.best > 0 && evolve::files(&run, run.best) == applied})).collect();
  let tasks: Vec<Value> = evolve::own_tasks().into_iter().map(|(name, prompt, check)| json!({"name": name, "prompt": prompt, "check": check})).collect();
  json!({"runs": runs, "tasks": tasks, "applied": applied, "can_undo": evolve::applied().exists(), "sandbox": telar::workspace::sandbox_ready().err().map(|e| format!("{e:#}"))})
}

/// What a run's best change changes: path, old and new text.
#[tauri::command(async)]
pub fn evolve_changes(id: String) -> Result<Vec<(String, String, String)>, String> {
  let run = evolve::find(Some(&id)).map_err(err)?;
  Ok(evolve::changes(&evolve::files(&run, 0), &evolve::files(&run, run.best)))
}

#[derive(Deserialize)]
pub struct Start {
  /// None: the tasks made from sessions.
  tasks: Option<String>,
  holdout: Option<String>,
  model: String,
  editor: Option<String>,
  rounds: u32,
  runs: u32,
  finals: u32,
  budget: f64,
  /// The run to go on with. None: a new search, which adds to a finished one like it.
  id: Option<String>,
}

/// Starts a run, or goes on with it, and answers once it is under way or has failed.
#[tauri::command]
pub async fn evolve_start(start: Start) -> Result<(), String> {
  let was: Vec<String> = evolve::list().into_iter().filter(|(_, on)| *on).map(|(r, _)| r.id).collect();
  let dir = telar::session::data_home().join("evolve");
  std::fs::create_dir_all(&dir).map_err(err)?;
  let log = dir.join("last.log");
  let file = std::fs::File::create(&log).map_err(err)?;
  let mut c = std::process::Command::new(std::env::current_exe().map_err(err)?);
  c.env("TELAR_CLI", "1").args(["evolve", "run"]).arg(start.tasks.map_or_else(evolve::tasks, Into::into));
  if let Some(h) = &start.holdout {
    c.args(["--holdout", h]);
  }
  if let Some(e) = &start.editor {
    c.args(["--editor", e]);
  }
  c.args(["--model", &start.model, "--rounds", &start.rounds.to_string(), "--runs", &start.runs.to_string(), "--finals", &start.finals.to_string(), "--budget", &start.budget.to_string()]);
  match &start.id {
    Some(id) => c.args(["--go-on", id]),
    None => c.arg("--more"),
  };
  c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(file);
  // Not with the app: closing it, or Ctrl+C where it was started, doesn't end the run.
  #[cfg(unix)]
  std::os::unix::process::CommandExt::process_group(&mut c, 0);
  let mut child = c.spawn().map_err(err)?;
  loop {
    tokio::time::sleep(Duration::from_millis(100)).await;
    if let Some(end) = child.try_wait().map_err(err)? {
      let text = std::fs::read_to_string(&log).unwrap_or_default();
      let last = text.lines().rfind(|l| !l.trim().is_empty()).unwrap_or("").to_string();
      // The hint before the reason is for the command line.
      let last = last.rsplit_once("raises its limit: ").map_or(last.trim_start_matches("telar: "), |(_, why)| why).to_string();
      return if end.success() { Ok(()) } else { Err(last) };
    }
    if evolve::list().iter().any(|(r, on)| *on && !was.contains(&r.id)) {
      std::thread::spawn(move || child.wait()); // so that it doesn't stay behind as a zombie
      return Ok(());
    }
  }
}

#[tauri::command(async)]
pub fn evolve_stop(id: String) -> Result<(), String> {
  evolve::stop(&evolve::find(Some(&id)).map_err(err)?).map_err(err)
}

#[tauri::command(async)]
pub fn evolve_apply(id: String) -> Result<(), String> {
  evolve::apply(&evolve::find(Some(&id)).map_err(err)?, false).map_err(err)
}

/// Whether an earlier improvement is in use again.
#[tauri::command(async)]
pub fn evolve_undo() -> Result<bool, String> {
  evolve::undo().map_err(err)
}

#[tauri::command]
pub async fn evolve_task(session: String, check: String) -> Result<String, String> {
  let dir = telar::session::Session::find(&telar::session::data_home(), &session).map_err(err)?;
  let at = evolve::task_from(&dir, &check, None).await.map_err(err)?;
  Ok(at.file_name().unwrap_or_default().to_string_lossy().into_owned())
}

#[tauri::command(async)]
pub fn evolve_task_remove(name: String) -> Result<(), String> {
  evolve::remove_task(&name).map_err(err)
}
