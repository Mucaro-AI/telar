//! Going back to one of the user's messages: what that does to the files, doing it, and undoing
//! it. The conversation's half needs no command of its own: the window shows it up to that
//! message, and `start_session` with `before` goes on from there in a new session.

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::bridge::{BUSY, Sessions, err};
use crate::sessions::{known, log_of, running_elsewhere};
use telar::checkpoint::{Checkpoints, Preview, Restored, Then, at_message};
use telar::session::{Ev, Session, data_home};

/// The files at a message, compared with the folder now.
#[derive(Serialize, Debug)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Files {
    /// They can go back; `files` is empty when they are as they were.
    Known(Preview),
    /// The agent changed none since.
    Unchanged,
    /// There is no checkpoint from then.
    Unknown,
}

/// `Changed`: the folder isn't what the preview showed any more, so nothing was done.
#[derive(Serialize, Debug)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Done(Restored),
    Changed(Preview),
}

/// A session's events, and the folder it ran in: its worktree, for a session in one.
fn session(home: &Path, id: &str) -> Result<(Vec<Ev>, PathBuf), String> {
    known(id)?;
    let evs = Session::read(&home.join("sessions").join(id)).map_err(err)?;
    let cwd = evs.iter().find_map(|e| if let Ev::SessionStart { cwd, .. } = e { Some(PathBuf::from(cwd)) } else { None }).ok_or("this session's log has no start")?;
    if !cwd.is_dir() {
        return Err(format!("{} is not there any more", cwd.display()));
    }
    Ok((evs, cwd))
}

/// Refuses while an agent works in the folder: files would change under it.
fn at_rest(home: &Path, id: &str, evs: &[Ev], cwd: &Path, live: &Sessions) -> Result<(), String> {
    let working = live.working();
    if working.iter().any(|w| w == id) {
        return Err(BUSY.into());
    }
    if working.iter().filter_map(|w| session(home, w).ok()).any(|(_, c)| c.starts_with(cwd) || cwd.starts_with(c)) {
        return Err("Another session's agent is working in this folder. Stop it first.".into());
    }
    // Turn 0 is written here, so a log that ends in it wasn't touched by another process since.
    if !live.open(id) && !matches!(evs.last(), Some(Ev::Checkpoint { turn: 0, .. })) && running_elsewhere(&log_of(home, id)) {
        return Err("This session may still be running outside this window. Try again once it has finished.".into());
    }
    Ok(())
}

async fn preview(home: &Path, id: &str, message: usize, live: &Sessions) -> Result<Files, String> {
    let (evs, cwd) = session(home, id)?;
    at_rest(home, id, &evs, &cwd, live)?;
    Ok(match at_message(&evs, message).ok_or("this session has no such message")? {
        Then::At(commit) => Files::Known(Checkpoints::new(home, &cwd).preview(&commit).await.map_err(err)?),
        Then::Unchanged => Files::Unchanged,
        Then::Unknown => Files::Unknown,
    })
}

/// Puts the files back as they are in `commit`, or at a message when that is None, unless the
/// folder changed since the snapshot `seen`.
async fn restore(home: &Path, id: &str, to: Result<usize, String>, seen: &str, live: &Sessions) -> Result<Outcome, String> {
    let (evs, cwd) = session(home, id)?;
    at_rest(home, id, &evs, &cwd, live)?;
    let commit = match to {
        Ok(message) => match at_message(&evs, message) {
            Some(Then::At(c)) => c,
            _ => return Err("there is no checkpoint for this message".into()),
        },
        // Only a checkpoint this session has: the id comes from the window.
        Err(c) if evs.iter().any(|e| matches!(e, Ev::Checkpoint { commit, .. } if *commit == c)) => c,
        Err(_) => return Err("this session has no such checkpoint".into()),
    };
    match Checkpoints::new(home, &cwd).restore_seen(&commit, seen).await.map_err(err)? {
        Ok(done) => {
            // So that going back to a later message finds the files as they were then.
            Session::append(&home.join("sessions").join(id), &Ev::Checkpoint { turn: 0, commit: done.before.clone() }).map_err(err)?;
            Ok(Outcome::Done(done))
        }
        Err(now) => Ok(Outcome::Changed(now)),
    }
}

/// What going back to the user's message number `message` (counted from 0) does to the files.
#[tauri::command]
pub async fn rewind_preview(id: String, message: usize, state: tauri::State<'_, Sessions>) -> Result<Files, String> {
    preview(&data_home(), &id, message, &state).await
}

/// Puts the files back as they were at that message, if they still are as `seen`, the preview's.
#[tauri::command]
pub async fn rewind_files(id: String, message: usize, seen: String, state: tauri::State<'_, Sessions>) -> Result<Outcome, String> {
    restore(&data_home(), &id, Ok(message), &seen, &state).await
}

/// Undoes `rewind_files`: goes back to its `before`, if nothing changed since its `after`.
#[tauri::command]
pub async fn rewind_undo(id: String, before: String, seen: String, state: tauri::State<'_, Sessions>) -> Result<Outcome, String> {
    restore(&data_home(), &id, Err(before), &seen, &state).await
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A finished session in `<temp>/<folder>` whose second message changed `a.txt`.
    async fn changed(name: &str, repo: Option<String>) -> (Temp, String, PathBuf) {
        let t = Temp(std::env::temp_dir().join(format!("telar-rewind-{name}-{}", std::process::id())));
        let _ = std::fs::remove_dir_all(&t.0);
        std::fs::create_dir_all(t.0.join("proj")).unwrap();
        let cwd = std::fs::canonicalize(t.0.join("proj")).unwrap();
        std::fs::write(cwd.join("a.txt"), "one\n").unwrap();
        let mut s = Session::create(&t.0).unwrap();
        let user = |x: &str| Ev::User { text: x.into(), images: vec![], note: false };
        let start = Ev::SessionStart { session: s.id.clone(), model: "m".into(), cwd: cwd.display().to_string(), mode: "ask".into(), trusted: false, from: None, profile: String::new(), repo };
        let commit = Checkpoints::new(&t.0, &cwd).snapshot("turn 2").await.unwrap();
        let done = Ev::Done { reason: "done".into(), turns: 1, input: 0, cached: 0, output: 0, cost: 0.0, result: None };
        let ran = Ev::ToolResult { id: "1".into(), name: "bash".into(), ok: true, content: String::new(), images: vec![] };
        for e in [start, user("look"), user("change it"), Ev::Checkpoint { turn: 2, commit }, ran, user("thanks"), done] {
            s.log(&e).unwrap();
        }
        std::fs::write(cwd.join("a.txt"), "two\n").unwrap();
        std::fs::write(cwd.join("by-a-command.txt"), "x\n").unwrap();
        (t, s.id, cwd)
    }

    #[tokio::test]
    async fn files_go_back_to_a_message_and_forth_again() {
        let (t, id, cwd) = changed("files", None).await;
        let (home, live) = (t.0.as_path(), Sessions::default());
        let read = || std::fs::read_to_string(cwd.join("a.txt")).unwrap();
        let Files::Known(see) = preview(home, &id, 1, &live).await.unwrap() else { panic!() };
        assert_eq!(see.files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["a.txt", "by-a-command.txt"]);
        assert!(matches!(preview(home, &id, 2, &live).await.unwrap(), Files::Unchanged));
        assert!(preview(home, &id, 3, &live).await.is_err() && preview(home, "../x", 0, &live).await.is_err());

        std::fs::write(cwd.join("a.txt"), "mine\n").unwrap();
        let Outcome::Changed(see) = restore(home, &id, Ok(1), &see.seen, &live).await.unwrap() else { panic!("the user's edit was overwritten") };
        assert_eq!(read(), "mine\n");
        let Outcome::Done(done) = restore(home, &id, Ok(1), &see.seen, &live).await.unwrap() else { panic!() };
        assert_eq!((read().as_str(), cwd.join("by-a-command.txt").exists()), ("one\n", false));

        // The last message was sent with the files as they were before going back.
        let Files::Known(see) = preview(home, &id, 2, &live).await.unwrap() else { panic!() };
        assert_eq!(see.files.len(), 2);

        let Outcome::Done(_) = restore(home, &id, Err(done.before.clone()), &done.after, &live).await.unwrap() else { panic!() };
        assert_eq!((read().as_str(), cwd.join("by-a-command.txt").exists()), ("mine\n", true));
        assert!(restore(home, &id, Err("0123abc".into()), &done.after, &live).await.unwrap_err().contains("no such checkpoint"));
    }

    #[tokio::test]
    async fn a_worktree_session_goes_back_in_its_worktree() {
        let (t, id, cwd) = changed("worktree", Some("/the/checkout".into())).await;
        let live = Sessions::default();
        let Files::Known(see) = preview(&t.0, &id, 0, &live).await.unwrap() else { panic!() };
        let Outcome::Done(_) = restore(&t.0, &id, Ok(0), &see.seen, &live).await.unwrap() else { panic!() };
        assert_eq!(std::fs::read_to_string(cwd.join("a.txt")).unwrap(), "one\n");
        std::fs::remove_dir_all(&cwd).unwrap(); // trashed from the Board
        assert!(preview(&t.0, &id, 0, &live).await.unwrap_err().contains("not there any more"));
    }
}
