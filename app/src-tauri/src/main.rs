// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
  // The app holds the command line too: for the `telar` of the packages
  // (packaging/linux/telar), and for the runs it starts in the background (`evolve.rs`),
  // whose attempts are `telar run` in turn. First, since the arguments are then its own.
  if std::env::var_os("TELAR_CLI").is_some() {
    return telar::cli::main();
  }
  // Phase 0 spike: the same binary doubles as a stand-in for `telar acp`,
  // so the shell can measure an out-of-process core over stdio JSON-RPC.
  if std::env::args_os().any(|a| a == "--fake-acp-core") {
    return telar_lib::fake_core::run();
  }
  webkit_nvidia_guard();
  telar_lib::run();
}

/// WebKitGTK's DMA-BUF renderer crashes on NVIDIA + Wayland
/// ("Error 71 (Protocol error)", Jan #8673). Turn it off only on NVIDIA,
/// and never override a value the user set themselves (same rule as Jan PR #9713).
fn webkit_nvidia_guard() {
  #[cfg(target_os = "linux")]
  if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none()
    && std::path::Path::new("/proc/driver/nvidia/version").exists()
  {
    // SAFETY: called before any other thread exists.
    unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
  }
}
