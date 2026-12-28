//! The Changes view's commands: `telar::git` off the UI thread. All but the first take the
//! `root` that `changes_status` answered with.

use std::path::Path;

use telar::git::{Diff, Repo, Status, Target};
use telar::worktree::Worktree;

/// Git can take a while (big repositories, hooks, the network), so it gets its own thread.
async fn off_thread<T: Send + 'static>(f: impl FnOnce() -> anyhow::Result<T> + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())?.map_err(|e| format!("{e:#}"))
}

async fn in_repo<T: Send + 'static>(root: String, f: impl FnOnce(&Repo) -> anyhow::Result<T> + Send + 'static) -> Result<T, String> {
    off_thread(move || f(&Repo::open(Path::new(&root))?.ok_or_else(|| anyhow::anyhow!("{root} is not a git repository any more"))?)).await
}

/// What changed in the repository holding `cwd`; None when there is no repository. `session` is
/// a past session shown read-only: if its worktree is still there, its work is in it.
#[tauri::command]
pub async fn changes_status(cwd: String, session: Option<String>) -> Result<Option<Status>, String> {
    off_thread(move || {
        let cwd = std::fs::canonicalize(&cwd)?;
        let worktree = session.and_then(|id| Worktree::of_session(&telar::session::Session::find(&telar::session::data_home(), &id).ok()?, &cwd));
        Repo::open(worktree.as_ref().map_or(&cwd, |w| &w.cwd))?.map(|r| r.status()).transpose()
    })
    .await
}

#[tauri::command]
pub async fn changes_diff(root: String, path: String) -> Result<Diff, String> {
    in_repo(root, move |r| r.diff(&path)).await
}

/// Commits the files at `paths` and returns the commit's short id.
#[tauri::command]
pub async fn changes_commit(root: String, paths: Vec<String>, message: String) -> Result<String, String> {
    in_repo(root, move |r| r.commit(&paths, &message)).await
}

#[tauri::command]
pub async fn changes_push(root: String, target: Target) -> Result<(), String> {
    in_repo(root, move |r| r.push(&target)).await
}

/// Opens the browser where a pull request for the pushed branch is written and sent.
#[tauri::command]
pub async fn changes_pull_request(root: String, target: Target) -> Result<(), String> {
    let url = in_repo(root, move |r| r.pull_request(&target)).await?;
    if !telar::connect::open_browser(&url) {
        return Err(format!("could not open a browser; open {url}"));
    }
    Ok(())
}
