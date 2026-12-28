/// Usage of the last `days` days, for the Usage sheet. Reads every session log of the
/// period, so it runs off the UI thread.
#[tauri::command]
pub async fn usage(days: u32) -> Result<telar::usage::Report, String> {
  let read = move || telar::usage::report(&telar::session::data_home(), days);
  tauri::async_runtime::spawn_blocking(read).await.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))
}
