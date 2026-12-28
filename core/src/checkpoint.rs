//! Shadow-git checkpoints (PLAN §3 Sessions, GAPS 1.8). Snapshots of the project go
//! into a separate git dir under Telar's data folder, one per project, so untracked
//! files are captured and the user's own repository and history are never touched.
//! The project's .gitignore still applies, so build output and node_modules stay out.

use anyhow::{Context, Result, bail};
use serde::Serialize;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::session::{Ev, Locked, Session};

/// In a snapshot's commit message: what follows are the files and folders it left out.
const LEFT_OUT: &str = "\n\nNot in this checkpoint:\n";

/// In a shadow repo: someone waits for the lock, so tidying up lets go of it.
const WANTED: &str = "telar.wanted";
/// In a shadow repo: snapshots were let go, and git hasn't cleared them away yet.
const UNFINISHED: &str = "telar.gc";
/// A snapshot this young stays, named or not: its session may be about to log it, and an Undo
/// may be on the screen.
const YOUNG: Duration = Duration::from_secs(24 * 3600);

#[derive(Clone)]
pub struct Checkpoints {
    git_dir: PathBuf,
    root: PathBuf,
}

/// What going back to a checkpoint does to one file.
#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Fate {
    Modified,
    /// It was deleted since, and comes back.
    Added,
    /// It was created since, and goes.
    Deleted,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Change {
    pub path: String,
    pub fate: Fate,
    /// Lines, counted from the folder now to the checkpoint. Both 0 for a binary file.
    pub added: u32,
    pub removed: u32,
}

/// What a restore would do.
#[derive(Serialize, Clone, Debug)]
pub struct Preview {
    /// A snapshot of the folder as this was worked out; `restore_seen` compares with it.
    pub seen: String,
    pub files: Vec<Change>,
    /// Files and folders (`node_modules/`) that checkpoints don't hold, so they stay as they are.
    pub left_out: Vec<String>,
}

/// What a restore did.
#[derive(Serialize, Clone, Debug)]
pub struct Restored {
    /// The folder just before: going back there undoes the restore.
    pub before: String,
    /// The folder just after, to see whether it changed since. Empty when that is unknown.
    pub after: String,
    pub files: Vec<Change>,
}

/// The folder as it was when a message was sent.
#[derive(Clone, Debug, PartialEq)]
pub enum Then {
    At(String),
    /// Nothing the agent did since has changed files.
    Unchanged,
    /// Something changed files without a checkpoint first.
    Unknown,
}

/// The files at the user's message number `n`, counted from 0; None when there is no such
/// message. That is its first checkpoint, since one is taken before the first change.
pub fn at_message(evs: &[Ev], n: usize) -> Option<Then> {
    let at = evs.iter().enumerate().filter(|(_, e)| matches!(e, Ev::User { .. })).nth(n)?.0;
    // Turn 0 is the folder before the user put files back, so not how this message found it.
    let ahead = evs[crate::session::begins(evs, at)..at].iter().filter(|e| matches!(e, Ev::Checkpoint { turn: 1.., .. } | Ev::Check { .. }));
    for e in ahead.chain(&evs[at..]) {
        match if let Ev::Subagent { ev, .. } = e { ev } else { e } {
            Ev::Checkpoint { commit, .. } => return Some(Then::At(commit.clone())),
            Ev::Check { kind, ok: false, .. } if kind == "checkpoint" => return Some(Then::Unknown),
            Ev::ToolResult { name, ok: true, .. } if crate::tools::class(name).is_some_and(|c| c != crate::perm::Class::Read) => return Some(Then::Unknown),
            _ => {}
        }
    }
    Some(Then::Unchanged)
}

/// Drops the snapshots that no session in the list or the trash names, and lets git pack the
/// rest. Does nothing while a session is open, or when a log can't be read. Nobody waits for
/// this, so what fails is left for the next time.
pub async fn tidy(data: &Path) {
    let from = data.to_path_buf();
    let Ok(Ok(Some(named))) = tokio::task::spawn_blocking(move || if in_use(&from)? { Ok(None) } else { named(&from).map(Some) }).await else { return };
    for e in std::fs::read_dir(data.join("checkpoints")).into_iter().flatten().flatten() {
        // Nothing here looks at the project, whose folder the name doesn't tell exactly.
        let _ = Checkpoints { git_dir: e.path(), root: e.path() }.tidy(data, &named, YOUNG).await;
    }
}

/// Whether a session is open, in this process or another. Of one from before Telar locked them,
/// only that its log is a day old says that it isn't.
fn in_use(data: &Path) -> Result<bool> {
    for e in std::fs::read_dir(data.join("sessions"))? {
        let dir = e?.path();
        let old = || std::fs::metadata(dir.join("events.jsonl")).and_then(|m| m.modified()).ok()?.elapsed().ok().map(|d| d > YOUNG);
        if Session::running(&dir).unwrap_or_else(|| dir.join("events.jsonl").exists() && old() != Some(true)) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Every commit id in the logs of the sessions in the list and the trash. Taken from the text,
/// so that a line this version can't read counts too. An error when one may have been missed.
fn named(data: &Path) -> Result<HashSet<String>> {
    let (mut seen, mut ids) = (HashSet::new(), HashSet::new());
    // The list a second time: a session may come back from the trash in between.
    for d in ["sessions", "trash", "sessions"] {
        let dir = match std::fs::read_dir(data.join(d)) {
            Err(e) if d == "trash" && e.kind() == std::io::ErrorKind::NotFound => continue,
            r => r?,
        };
        for e in dir {
            let e = e?;
            if !std::fs::metadata(e.path())?.is_dir() || !seen.insert(e.file_name()) {
                continue;
            }
            match std::fs::read(e.path().join("events.jsonl")) {
                Ok(log) => ids.extend(log.split(|b| !b.is_ascii_hexdigit()).filter(|w| w.len() >= 40).map(|w| String::from_utf8_lossy(w).into_owned())),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound && e.path().is_dir() => {} // it has none
                Err(err) => return Err(err.into()),
            }
        }
    }
    Ok(ids)
}

impl Checkpoints {
    /// The first snapshot creates the shadow repo, so a session hears why when it can't be.
    pub fn new(data: &Path, root: &Path) -> Self {
        let name: String = root.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
        Self { git_dir: data.join("checkpoints").join(name.trim_start_matches('_')), root: root.into() }
    }

    /// None when git is missing or the shadow repo can't be created.
    pub async fn open(data: &Path, root: &Path) -> Option<Self> {
        let cp = Self::new(data, root);
        let _one = cp.lock().await.ok()?;
        cp.init().await.ok()?;
        Some(cp)
    }

    /// Waits until no other session or Telar is working in the shadow repo: they share its
    /// index, and git fails on another git's lock.
    async fn lock(&self) -> Result<Locked> {
        crate::session::private(&self.git_dir).with_context(|| format!("creating {}", self.git_dir.display()))?;
        let f = std::fs::File::create(self.git_dir.join("telar.lock"))?;
        while let Err(std::fs::TryLockError::WouldBlock) = f.try_lock() {
            let _ = std::fs::File::create(self.git_dir.join(WANTED));
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        Ok(Locked(f)) // also where the file system has no locks: then as good as before
    }

    async fn init(&self) -> Result<()> {
        if !self.git_dir.join("HEAD").exists() {
            // Over the project's own .gitattributes, whose line endings, encodings and filters
            // would store something else than the file, and give that back. Not in a shadow repo
            // from before: its older checkpoints hold converted files, which would then come
            // back as they were stored.
            std::fs::create_dir_all(self.git_dir.join("info"))?;
            std::fs::write(self.git_dir.join("info/attributes"), "* -text !eol !ident !filter !working-tree-encoding\n")?;
            self.git(&["init", "-q"]).await?;
        }
        Ok(())
    }

    async fn git(&self, args: &[&str]) -> Result<String> {
        Ok(String::from_utf8_lossy(&self.git_raw(args, None, false).await?).into_owned())
    }

    fn command(&self, args: &[&str]) -> tokio::process::Command {
        let mut c = tokio::process::Command::new("git");
        c.arg(format!("--git-dir={}", self.git_dir.display())).arg(format!("--work-tree={}", self.root.display()));
        // No user hooks, signing or line-ending rewrites in the shadow repo.
        for kv in ["user.name=telar", "user.email=telar@localhost", "core.hooksPath=/dev/null", "commit.gpgsign=false", "core.autocrlf=false", "core.quotepath=false"] {
            c.args(["-c", kv]);
        }
        c.args(args).current_dir(&self.root);
        for v in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY"] {
            c.env_remove(v);
        }
        c
    }

    /// `partial` accepts exit code 1, which `add --ignore-errors` ends with when it skipped files.
    async fn git_raw(&self, args: &[&str], input: Option<&[u8]>, partial: bool) -> Result<Vec<u8>> {
        let mut c = self.command(args);
        c.stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        c.stdin(if input.is_some() { std::process::Stdio::piped() } else { std::process::Stdio::null() });
        let mut child = c.spawn().context("running git")?;
        if let (Some(t), Some(mut stdin)) = (input, child.stdin.take()) {
            tokio::io::AsyncWriteExt::write_all(&mut stdin, t).await?;
        }
        let o = child.wait_with_output().await?;
        if !o.status.success() && !(partial && o.status.code() == Some(1)) {
            bail!("git {}: {}", args.join(" "), String::from_utf8_lossy(&o.stderr).trim());
        }
        Ok(o.stdout)
    }

    /// Commits the working tree; returns the commit id. Files git ignores or can't read stay
    /// out, and the commit's message lists them, so a file missing from the commit isn't
    /// taken for one that didn't exist.
    // ponytail: `add -A` hashes every changed file each turn; fine for source trees,
    // a size cap or fsmonitor if huge untracked folders without a .gitignore show up.
    pub async fn snapshot(&self, msg: &str) -> Result<String> {
        let (cp, msg) = (self.clone(), msg.to_string());
        // As a task of its own: git goes on when the run is stopped, and needs the lock until
        // it ends.
        tokio::spawn(async move {
            let _one = cp.lock().await?;
            cp.snap(&msg).await
        }).await?
    }

    async fn snap(&self, msg: &str) -> Result<String> {
        self.init().await?;
        let nested = crate::git::nul(crate::git::nested(&self.git_raw(&["ls-files", "--stage", "-z"], None, false).await?));
        if !nested.is_empty() {
            self.git_raw(&["update-index", "--force-remove", "-z", "--stdin"], Some(&nested), false).await?;
        }
        self.git_raw(&["add", "-A", "--ignore-errors", "."], None, true).await?;
        // A folder with nothing captured in it is listed as one line, `node_modules/`.
        let rest = self.git(&["ls-files", "--others", "--directory", "--no-empty-directory"]).await?;
        self.git_raw(&["commit", "-q", "--no-verify", "--allow-empty", "--cleanup=verbatim", "-F", "-"], Some(format!("{msg}{LEFT_OUT}{rest}").as_bytes()), false).await?;
        Ok(self.git(&["rev-parse", "HEAD"]).await?.trim().to_string())
    }

    /// What was there at `commit` but isn't in it: files, folders ending in `/`, and nested
    /// repositories, whose files git doesn't take.
    async fn left_out(&self, commit: &str) -> Result<Vec<String>> {
        is_id(commit)?;
        let msg = self.git(&["show", "-s", "--format=%B", commit]).await?;
        let mut out: Vec<String> = msg.split_once(LEFT_OUT).map_or("", |(_, l)| l).lines().filter(|l| !l.is_empty()).map(String::from).collect();
        out.extend(self.git(&["ls-tree", "-r", commit]).await?.lines().filter_map(|l| l.strip_prefix("160000 ")?.split_once('\t')).map(|(_, p)| format!("{p}/")));
        Ok(out)
    }

    /// When each of `commits` was made, in milliseconds since 1970. Ones that are gone, or were
    /// never commits, are left out, and all of them when the folder or git is missing.
    pub async fn times(&self, commits: &[&str]) -> std::collections::HashMap<String, i64> {
        let ids: Vec<&str> = commits.iter().copied().filter(|c| is_id(c).is_ok()).collect();
        if ids.is_empty() {
            return Default::default();
        }
        let out = self.git_raw(&["log", "--no-walk", "--ignore-missing", "--format=%H %ct", "--stdin"], Some(ids.join("\n").as_bytes()), false).await.unwrap_or_default();
        String::from_utf8_lossy(&out).lines().filter_map(|l| l.split_once(' ')).filter_map(|(id, s)| Some((id.to_string(), s.parse::<i64>().ok()? * 1000))).collect()
    }

    /// A file's content at `commit`, or None when it didn't exist then. An error when the
    /// checkpoint doesn't know, because the file was left out of it.
    pub async fn file_at(&self, commit: &str, rel: &str) -> Result<Option<Vec<u8>>> {
        is_id(commit)?;
        if !self.git(&["ls-tree", "--name-only", commit, "--", rel]).await?.trim().is_empty() {
            return Ok(Some(self.git_raw(&["cat-file", "blob", &format!("{commit}:{rel}")], None, false).await?));
        }
        if covers(&self.left_out(commit).await?, rel) {
            bail!("{rel} is not in the checkpoint (git ignores it or couldn't read it), so its earlier content is unknown and it was left as it is");
        }
        Ok(None)
    }

    /// What turns the folder from how it is at `now` into how it was at `commit`.
    async fn changes(&self, now: &str, commit: &str) -> Result<Vec<Change>> {
        is_id(commit)?;
        let out = self.git(&["diff-tree", "-r", "-z", "--raw", "--numstat", "--no-renames", "--no-ext-diff", "--no-textconv", now, commit]).await?;
        let (mut files, mut counts) = (vec![], std::collections::HashMap::new());
        let mut parts = out.split('\0');
        while let Some(p) = parts.next() {
            if let Some(modes) = p.strip_prefix(':') {
                let Some(path) = parts.next() else { break };
                // A nested repository: only its commit is known, not its files.
                if !modes.split(' ').take(2).any(|m| m == "160000") {
                    let fate = match modes.chars().last() {
                        Some('A') => Fate::Added,
                        Some('D') => Fate::Deleted,
                        _ => Fate::Modified,
                    };
                    files.push(Change { path: path.into(), fate, added: 0, removed: 0 });
                }
            } else if let [a, r, path] = p.splitn(3, '\t').collect::<Vec<_>>()[..] {
                counts.insert(path, (a.parse().unwrap_or(0), r.parse().unwrap_or(0))); // "-" for a binary file
            }
        }
        // A file only one of the two holds because the other left it out wasn't created or
        // deleted in between: it is on disk, with content nobody has a copy of.
        let (then, here) = (self.left_out(commit).await?, self.left_out(now).await?);
        files.retain(|f| match f.fate {
            // Nor may it take the place of a left-out file: git removes what is in the way.
            Fate::Added => !covers(&here, &f.path) && !here.iter().any(|l| within(l, &f.path) || within(&f.path, l)),
            Fate::Deleted => !covers(&then, &f.path),
            Fate::Modified => true,
        });
        for f in &mut files {
            (f.added, f.removed) = counts.get(f.path.as_str()).copied().unwrap_or_default();
        }
        Ok(files)
    }

    /// Makes `files` as they are in `commit`, and touches no others.
    async fn put_back(&self, commit: &str, files: &[Change]) -> Result<()> {
        let (gone, kept): (Vec<_>, Vec<_>) = files.iter().partition(|f| f.fate == Fate::Deleted);
        for f in gone {
            match std::fs::remove_file(self.root.join(&f.path)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => bail!("removing {}: {e}", f.path),
                _ => {}
            }
        }
        if !kept.is_empty() {
            let paths: String = kept.iter().map(|f| format!("{}\0", f.path)).collect();
            self.git_raw(&["--literal-pathspecs", "checkout", commit, "--pathspec-from-file=-", "--pathspec-file-nul"], Some(paths.as_bytes()), false).await?;
        }
        Ok(())
    }

    /// Goes from the snapshot `now` back to `commit`. When that fails halfway, what it did is
    /// taken back as far as possible.
    async fn go_back(&self, now: String, commit: &str) -> Result<Restored> {
        let files = self.changes(&now, commit).await?;
        if let Err(e) = self.put_back(commit, &files).await {
            let undo: Vec<Change> = files.into_iter().map(|f| Change { fate: match f.fate { Fate::Added => Fate::Deleted, Fate::Deleted => Fate::Added, m => m }, ..f }).collect();
            return Err(match self.put_back(&now, &undo).await {
                Ok(()) => e.context("the files couldn't be put back, so they were left as they were"),
                Err(_) => e.context(format!("only some files were put back; checkpoint {now} holds them all as they were")),
            });
        }
        let after = self.snap(&format!("after restoring {commit}")).await.unwrap_or_default();
        Ok(Restored { before: now, after, files })
    }

    /// Puts the files back as they were at `commit`: changed and deleted files are
    /// restored, files created since are removed; files a checkpoint leaves out stay as they are.
    /// The current state is snapshotted first, so an undo can itself be undone.
    pub async fn restore(&self, commit: &str) -> Result<Restored> {
        let _one = self.lock().await?;
        let now = self.snap(&format!("before restoring {commit}")).await?;
        self.go_back(now, commit).await
    }

    /// Writes the files as they were at `commit` into `to`, an empty folder.
    pub async fn copy_to(&self, commit: &str, to: &Path) -> Result<()> {
        if commit.is_empty() || !commit.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("{commit:?} is not a snapshot");
        }
        let _one = self.lock().await?;
        if self.git(&["ls-tree", "--name-only", commit]).await?.trim().is_empty() {
            return Ok(()); // the folder was empty, and git finds nothing to check out
        }
        // The index then says what `to` holds, which the next snapshot looks at afresh.
        Self { git_dir: self.git_dir.clone(), root: to.into() }.git(&["checkout", "-q", "-f", commit, "--", "."]).await.map(drop)
    }

    /// What `restore` would do now.
    pub async fn preview(&self, commit: &str) -> Result<Preview> {
        let _one = self.lock().await?;
        self.preview_of(self.snap(&format!("looking at {commit}")).await?, commit).await
    }

    async fn preview_of(&self, seen: String, commit: &str) -> Result<Preview> {
        let files = self.changes(&seen, commit).await?;
        let mut left_out = self.left_out(commit).await?;
        left_out.extend(self.left_out(&seen).await?);
        left_out.sort();
        left_out.dedup();
        Ok(Preview { seen, files, left_out })
    }

    /// `restore` for someone who looked at a preview: when the folder is no longer as it was at
    /// `seen`, nothing changes and a new preview comes back.
    // ponytail: a file saved in the moment between the snapshot and the checkout is still
    // overwritten; closing that needs the editor's help.
    pub async fn restore_seen(&self, commit: &str, seen: &str) -> Result<std::result::Result<Restored, Preview>> {
        let _one = self.lock().await?;
        let now = self.snap(&format!("before restoring {commit}")).await?;
        let tree = |c: String| async move { self.git(&["rev-parse", "--verify", "--quiet", "--end-of-options", &format!("{c}^{{tree}}")]).await };
        let now_tree = tree(now.clone()).await?;
        // A `seen` git doesn't know counts as changed.
        if !tree(seen.into()).await.is_ok_and(|t| t == now_tree) {
            return Ok(Err(self.preview_of(now, commit).await?));
        }
        self.go_back(now, commit).await.map(Ok)
    }

    async fn tidy(&self, data: &Path, named: &HashSet<String>, young: Duration) -> Result<()> {
        if !self.git_dir.join("HEAD").exists() {
            return Ok(());
        }
        let one = std::fs::File::create(self.git_dir.join("telar.lock"))?;
        one.try_lock()?;
        let one = Locked(one);
        let _ = std::fs::remove_file(self.git_dir.join(WANTED));
        if in_use(data)? {
            return Ok(()); // it began since, and may have a snapshot that `named` doesn't know
        }
        let head = self.git(&["rev-parse", "--verify", "HEAD"]).await?;
        let now = std::time::UNIX_EPOCH.elapsed()?.as_secs();
        let all = self.git(&["rev-list", "--all", "--timestamp"]).await?;
        let all: Vec<(u64, &str)> = all.lines().filter_map(|l| l.split_once(' ')).map(|(t, id)| (t.parse().unwrap_or(u64::MAX), id)).collect();
        let keep: Vec<&str> = all.iter().filter(|(t, id)| named.contains(*id) || *id == head.trim() || t.saturating_add(young.as_secs()) > now).map(|(_, id)| *id).collect();
        let unfinished = self.git_dir.join(UNFINISHED);
        if keep.len() == all.len() && !unfinished.exists() {
            self.gc("--auto", &one).await?;
            return Ok(());
        }
        // Each snapshot has the one before as its parent, and so holds on to it. Now a ref holds
        // each that stays, and `shallow` tells git to look for no parents; the ids don't change.
        let refs = self.git(&["for-each-ref", "--format=%(refname)", "refs/telar/"]).await?;
        let stays: HashSet<&str> = keep.iter().copied().collect();
        let mut turn: String = keep.iter().map(|id| format!("update refs/telar/{id} {id}\n")).collect();
        turn.extend(refs.lines().filter(|r| !r.strip_prefix("refs/telar/").is_some_and(|id| stays.contains(id))).map(|r| format!("delete {r}\n")));
        std::fs::File::create(&unfinished)?;
        self.git_raw(&["update-ref", "--stdin"], Some(turn.as_bytes()), false).await?;
        // Git's own index of who is whose parent, now wrong. It isn't used beside `shallow`, but
        // `git fsck` would call the repo damaged.
        let _ = std::fs::remove_file(self.git_dir.join("objects/info/commit-graph"));
        let _ = std::fs::remove_dir_all(self.git_dir.join("objects/info/commit-graphs"));
        let new = self.git_dir.join("telar.shallow");
        std::fs::write(&new, keep.iter().map(|id| format!("{id}\n")).collect::<String>())?;
        std::fs::rename(&new, self.git_dir.join("shallow"))?;
        let held = self.git(&["rev-list", "--all"]).await?;
        let held: HashSet<&str> = held.lines().collect();
        anyhow::ensure!(stays.is_subset(&held), "git doesn't hold on to every snapshot that stays");
        if self.gc(&format!("--prune={}.seconds.ago", young.as_secs()), &one).await? {
            std::fs::remove_file(&unfinished)?;
        }
        Ok(())
    }

    /// Whether git got to its end; it stops as soon as someone else wants the repo, which
    /// leaves nothing half done.
    async fn gc(&self, how: &str, lock: &Locked) -> Result<bool> {
        let mut c = self.command(&["-c", "gc.autoDetach=false", "-c", "maintenance.autoDetach=false", "-c", "gc.reflogExpire=now", "-c", "gc.reflogExpireUnreachable=now", "-c", "pack.threads=1", "gc", "-q", how]);
        #[cfg(unix)]
        c.process_group(0);
        // Its own copy of the lock: the repo stays locked when Telar ends before git does.
        let mut child = c.stdin(lock.0.try_clone()?).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn()?;
        loop {
            tokio::select! {
                s = child.wait() => return Ok(s?.success()),
                _ = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
            if self.git_dir.join(WANTED).exists() {
                // Not -KILL: git then leaves its lock files, and the next snapshot fails on them.
                #[cfg(unix)]
                if let Some(pid) = child.id() {
                    let _ = tokio::process::Command::new("kill").args(["-TERM", &format!("-{pid}")]).stderr(std::process::Stdio::null()).status().await;
                }
                child.wait().await?;
                return Ok(false);
            }
        }
    }
}

/// Commits come from a session's log. One that isn't an id could be an option to git.
fn is_id(commit: &str) -> Result<()> {
    anyhow::ensure!(!commit.is_empty() && commit.bytes().all(|b| b.is_ascii_hexdigit()), "{commit:?} is not a checkpoint");
    Ok(())
}

fn within(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

fn covers(left_out: &[String], rel: &str) -> bool {
    left_out.iter().any(|l| l == rel || l.ends_with('/') && rel.starts_with(l.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two windows, or a session and `telar run`, in one folder; and one stopped halfway.
    #[tokio::test]
    async fn sessions_in_one_folder_take_turns() {
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        (0..300).for_each(|i| std::fs::write(proj.path().join(format!("{i}.txt")), "x").unwrap());
        let cp = Checkpoints::new(data.path(), proj.path());
        let _ = tokio::time::timeout(std::time::Duration::from_millis(5), cp.snapshot("stopped")).await;
        let all: Vec<_> = (0..8).map(|i| {
            let cp = Checkpoints::new(data.path(), proj.path());
            tokio::spawn(async move { cp.snapshot(&format!("session {i}")).await })
        }).collect();
        let mut commits = std::collections::HashSet::new();
        for t in all {
            commits.insert(t.await.unwrap().unwrap());
        }
        assert_eq!(commits.len(), 8, "each got its own");
        cp.restore(commits.iter().next().unwrap()).await.unwrap();
    }

    /// Where a file was there is a folder now, or the other way round, with an ignored file
    /// that nobody has a copy of.
    #[tokio::test]
    async fn going_back_removes_no_ignored_file_that_is_in_the_way() {
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let p = |f: &str| proj.path().join(f);
        std::fs::write(p("a"), "a").unwrap();
        std::fs::create_dir(p("b.key")).unwrap();
        std::fs::write(p("b.key/f"), "f").unwrap();
        std::fs::write(p(".gitignore"), "a/*.key\n").unwrap();
        let cp = Checkpoints::new(data.path(), proj.path());
        let c = cp.snapshot("turn 1").await.unwrap();
        std::fs::remove_file(p("a")).unwrap();
        std::fs::create_dir(p("a")).unwrap();
        std::fs::write(p("a/x.key"), "secret").unwrap();
        std::fs::remove_dir_all(p("b.key")).unwrap();
        std::fs::write(p("b.key"), "secret").unwrap();
        std::fs::write(p(".gitignore"), "*.key\n").unwrap();
        cp.restore(&c).await.unwrap();
        assert_eq!([p("a/x.key"), p("b.key")].map(|f| std::fs::read_to_string(f).unwrap()), ["secret", "secret"]);
    }

    /// An empty nested repository and an unreadable file each made `git add` fail, and with
    /// it every checkpoint of the project.
    #[cfg(unix)]
    #[tokio::test]
    async fn files_git_cannot_take_are_known_as_left_out() {
        use std::os::unix::fs::PermissionsExt;
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let p = |f: &str| proj.path().join(f);
        std::fs::write(p("latin1.txt"), b"caf\xe9\n").unwrap();
        std::fs::write(p(".gitignore"), ".env\nbuild/\n").unwrap();
        std::fs::write(p(".env"), "KEY=1\n").unwrap();
        std::fs::create_dir(p("nested")).unwrap();
        assert!(std::process::Command::new("git").args(["init", "-q"]).arg(p("nested")).status().unwrap().success());
        std::fs::write(p("nested/f.txt"), "x").unwrap();
        std::fs::write(p("locked"), "x").unwrap();
        std::fs::set_permissions(p("locked"), std::fs::Permissions::from_mode(0o000)).unwrap();

        let cp = Checkpoints::new(data.path(), proj.path());
        let c = cp.snapshot("turn 1").await.unwrap();
        assert_eq!(cp.file_at(&c, "latin1.txt").await.unwrap().unwrap(), b"caf\xe9\n", "bytes, not text");
        assert!(cp.file_at(&c, "new.txt").await.unwrap().is_none(), "it didn't exist");
        for f in [".env", "nested/f.txt"] {
            let e = cp.file_at(&c, f).await.unwrap_err().to_string();
            assert!(e.starts_with(&format!("{f} is not in the checkpoint")), "{e}");
        }

        // No longer ignored, so the next snapshot takes .env in; undo must not delete it.
        std::fs::write(p(".gitignore"), "build/\n").unwrap();
        let done = cp.restore(&c).await.unwrap();
        assert_eq!(done.files, [Change { path: ".gitignore".into(), fate: Fate::Modified, added: 1, removed: 0 }]);
        assert_eq!(std::fs::read_to_string(p(".env")).unwrap(), "KEY=1\n");
    }

    #[tokio::test]
    async fn restore_undoes_edits_creations_and_deletions() {
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let p = |f: &str| proj.path().join(f);
        std::fs::write(p("a.txt"), "one\n").unwrap();
        std::fs::write(p("gone.txt"), "keep me\n").unwrap();
        std::fs::write(p(".gitignore"), "build/\n").unwrap();
        let cp = Checkpoints::open(data.path(), proj.path()).await.expect("git available");
        let first = cp.snapshot("turn 1").await.unwrap();

        std::fs::write(p("a.txt"), "two\n").unwrap();
        std::fs::write(p("new.txt"), "x").unwrap();
        std::fs::remove_file(p("gone.txt")).unwrap();
        std::fs::create_dir(p("build")).unwrap();
        std::fs::write(p("build/out.o"), "bin").unwrap();

        let changes = cp.restore(&first).await.unwrap().files;
        assert_eq!(std::fs::read_to_string(p("a.txt")).unwrap(), "one\n");
        assert_eq!(std::fs::read_to_string(p("gone.txt")).unwrap(), "keep me\n");
        assert!(!p("new.txt").exists());
        assert!(p("build/out.o").exists(), "ignored files are left alone");
        assert_eq!(changes.len(), 3, "{changes:?}");
        assert!(!proj.path().join(".git").exists(), "the user's folder gets no .git");
    }

    /// What the app does: look, confirm, undo. In between, someone else may write files.
    #[tokio::test]
    async fn a_preview_says_what_a_restore_does_and_a_changed_folder_stops_it() {
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let p = |f: &str| proj.path().join(f);
        let read = |f: &str| std::fs::read_to_string(p(f)).unwrap();
        for (f, t) in [("a.txt", "1\n2\n3\n"), ("gone.txt", "x\n"), (".gitignore", "build/\n"), ("same.txt", "s"), ("key.txt", "old\n")] {
            std::fs::write(p(f), t).unwrap();
        }
        let cp = Checkpoints::new(data.path(), proj.path());
        let first = cp.snapshot("turn 1").await.unwrap();

        let odd = "né\tw \"q\" *.txt"; // git quotes such names unless told not to
        std::fs::write(p("a.txt"), "1\ntwo\n3\n4\n").unwrap();
        std::fs::write(p(odd), "x\ny\n").unwrap();
        std::fs::remove_file(p("gone.txt")).unwrap();
        std::fs::create_dir(p("build")).unwrap();
        std::fs::write(p("build/out.o"), "bin").unwrap();
        // Deleted for a while, and ignored since it is back: no checkpoint has what is in it now.
        std::fs::remove_file(p("key.txt")).unwrap();
        cp.snapshot("turn 2").await.unwrap();
        std::fs::write(p(".gitignore"), "build/\nkey.txt\n").unwrap();
        std::fs::write(p("key.txt"), "precious\n").unwrap();

        let see = cp.preview(&first).await.unwrap();
        let mut got: Vec<_> = see.files.iter().map(|f| (f.path.as_str(), f.fate, f.added, f.removed)).collect();
        got.sort_by_key(|f| f.0);
        assert_eq!(got, [(".gitignore", Fate::Modified, 0, 1), ("a.txt", Fate::Modified, 1, 2), ("gone.txt", Fate::Added, 1, 0), (odd, Fate::Deleted, 0, 2)]);
        assert_eq!(see.left_out, ["build/", "key.txt"]);
        assert_eq!(read("a.txt"), "1\ntwo\n3\n4\n", "looking changes nothing");

        std::fs::write(p("a.txt"), "mine\n").unwrap();
        let again = cp.restore_seen(&first, &see.seen).await.unwrap().unwrap_err();
        assert_eq!((read("a.txt").as_str(), p("gone.txt").exists()), ("mine\n", false), "nothing was touched");
        let done = cp.restore_seen(&first, &again.seen).await.unwrap().unwrap();
        assert_eq!((read("a.txt").as_str(), read("gone.txt").as_str(), p(odd).exists(), p("build/out.o").exists()), ("1\n2\n3\n", "x\n", false, true));
        assert_eq!(read("key.txt"), "precious\n", "a file nobody has a copy of is left alone");

        // Undo, which also notices what was written after the restore.
        std::fs::write(p("a.txt"), "later\n").unwrap();
        let conflict = cp.restore_seen(&done.before, &done.after).await.unwrap().unwrap_err();
        assert_eq!(read("a.txt"), "later\n");
        cp.restore_seen(&done.before, &conflict.seen).await.unwrap().unwrap();
        assert_eq!((read("a.txt").as_str(), p("gone.txt").exists(), std::fs::read_to_string(p(odd)).unwrap().as_str()), ("mine\n", false, "x\ny\n"));
        assert!(cp.restore_seen(&first, "not-a-commit").await.unwrap().is_err() && cp.restore_seen(&first, "").await.unwrap().is_err());
    }

    #[test]
    fn a_message_finds_the_folder_it_was_sent_in() {
        let user = || Ev::User { text: "x".into(), images: vec![], note: false };
        let cp = |c: &str| Ev::Checkpoint { turn: 1, commit: c.into() };
        let ran = |name: &str| Ev::ToolResult { id: "1".into(), name: name.into(), ok: true, content: String::new(), images: vec![] };
        let sub = |ev: Ev| Ev::Subagent { id: "t".into(), agent: "a".into(), ev: Box::new(ev) };
        let evs = [user(), ran("read"), cp("c1"), ran("edit"), user(), ran("grep"), user(), cp("c3"), ran("bash"), user(), sub(user()), sub(ran("edit")), user(), ran("read")];
        let at = |n| at_message(&evs, n);
        assert_eq!(at(0), Some(Then::At("c1".into())));
        assert_eq!(at(1), Some(Then::At("c3".into())), "nothing changed before the next message");
        assert_eq!(at(3), Some(Then::Unknown), "a change without a checkpoint");
        assert_eq!((at(4), at(5)), (Some(Then::Unchanged), None));
        // A slash command's `!` lines run before its message is logged.
        let end = || Ev::Status { state: crate::session::State::Idle };
        let back = Ev::Checkpoint { turn: 0, commit: "back".into() };
        let shell = [user(), cp("c1"), ran("edit"), end(), back.clone(), cp("shell"), user(), end(), back, user()];
        assert_eq!([0, 1, 2].map(|n| at_message(&shell, n)), [Some(Then::At("c1".into())), Some(Then::At("shell".into())), Some(Then::Unchanged)]);
        let killed = [user(), Ev::Assistant { text: String::new(), calls: vec![crate::providers::Call { id: "1".into(), name: "bash".into(), args_json: "{}".into() }], stopped: false }, cp("c1"), user(), cp("c2")];
        assert_eq!(at_message(&killed, 1), Some(Then::At("c2".into())));
        let failed = [user(), Ev::Check { kind: "checkpoint".into(), ok: false, detail: String::new() }, ran("edit"), cp("late")];
        assert_eq!(at_message(&failed, 0), Some(Then::Unknown));
    }

    /// The project's attributes and filters say how git should store files; a checkpoint has to
    /// give back what was there.
    #[tokio::test]
    async fn files_come_back_byte_for_byte_whatever_the_attributes_say() {
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let p = |f: &str| proj.path().join(f);
        std::fs::write(p(".gitattributes"), "* text=auto eol=lf ident\nu.txt working-tree-encoding=UTF-16LE\n").unwrap();
        let files: [(&str, &[u8]); 3] = [("crlf.txt", b"one\r\ntwo\r\n"), ("id.txt", b"$Id: mine $\n"), ("u.txt", b"h\0i\0\n\0")];
        let cp = Checkpoints::new(data.path(), proj.path());
        files.iter().for_each(|(f, b)| std::fs::write(p(f), b).unwrap());
        let c = cp.snapshot("turn 1").await.unwrap();
        files.iter().for_each(|(f, _)| std::fs::write(p(f), "changed\n").unwrap());
        cp.restore(&c).await.unwrap();
        for (f, b) in files {
            assert_eq!(std::fs::read(p(f)).unwrap(), b, "{f}");
        }
    }

    /// Git looks into a repository inside the project with that one's own settings, and those
    /// can name programs. A sandboxed command could write them for Telar to run outside.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_nested_repositorys_programs_do_not_run() {
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let (ran, inner) = (data.path().join("ran"), proj.path().join("inner"));
        crate::worktree::nested_trap(&inner, &ran);
        let cp = Checkpoints::new(data.path(), proj.path());
        let c = cp.snapshot("turn 1").await.unwrap();
        std::fs::write(inner.join("a"), "longer\n").unwrap();
        cp.snapshot("turn 2").await.unwrap();
        cp.preview(&c).await.unwrap();
        assert!(!ran.exists());
        assert_eq!(cp.git(&["ls-files", "inner"]).await.unwrap(), "inner\n", "still known as a repository");
    }

    /// What a session in the list or the trash names stays, with its id and its files; what
    /// nobody names goes. Nothing goes while a session is open or a log can't be read.
    #[tokio::test]
    async fn tidying_up_drops_only_what_no_session_names() {
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let cp = Checkpoints::new(data.path(), proj.path());
        let mut ids = vec![];
        for i in 0..6 {
            std::fs::write(proj.path().join("a.txt"), format!("state {i}\n")).unwrap();
            ids.push(cp.snapshot(&format!("turn {i}")).await.unwrap());
        }
        let log = |folder: &str, id: &str, ev: Ev| {
            let dir = data.path().join(folder).join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("lock"), "").unwrap();
            std::fs::write(dir.join("events.jsonl"), format!("not json\n{}\n", serde_json::to_string(&ev).unwrap())).unwrap();
        };
        let taken = |i: usize| Ev::Checkpoint { turn: 1, commit: ids[i].clone() };
        log("sessions", "s1", taken(1));
        log("trash", "s2", Ev::Subagent { id: "t".into(), agent: "a".into(), ev: Box::new(taken(3)) });
        let there = async || {
            let mut left = vec![];
            for (i, id) in ids.iter().enumerate() {
                if cp.git(&["cat-file", "-e", id]).await.is_ok() { left.push(i) }
            }
            left
        };

        tidy(data.path()).await;
        assert_eq!(there().await, [0, 1, 2, 3, 4, 5], "all are from today");
        let zero = Duration::ZERO;
        let open = Session::create(data.path()).unwrap();
        cp.tidy(data.path(), &HashSet::new(), zero).await.unwrap();
        assert_eq!(there().await, [0, 1, 2, 3, 4, 5], "a session is open");
        drop(open);
        std::fs::create_dir_all(data.path().join("trash/s3/events.jsonl")).unwrap();
        assert!(named(data.path()).is_err(), "a log that can't be read");
        std::fs::remove_dir_all(data.path().join("trash/s3")).unwrap();

        cp.tidy(data.path(), &named(data.path()).unwrap(), zero).await.unwrap();
        assert_eq!(there().await, [1, 3, 5], "the last is where the next one starts");
        assert!(!cp.git_dir.join(UNFINISHED).exists());
        // And it goes on as before, also with a second round.
        std::fs::write(proj.path().join("a.txt"), "new\n").unwrap();
        cp.snapshot("turn 6").await.unwrap();
        std::fs::remove_dir_all(data.path().join("trash/s2")).unwrap();
        cp.tidy(data.path(), &named(data.path()).unwrap(), zero).await.unwrap();
        assert_eq!(there().await, [1]);
        assert_eq!(cp.preview(&ids[1]).await.unwrap().files.len(), 1);
        cp.restore(&ids[1]).await.unwrap();
        assert_eq!(std::fs::read_to_string(proj.path().join("a.txt")).unwrap(), "state 1\n");
        cp.git(&["fsck", "--strict"]).await.unwrap();
    }

    /// A snapshot doesn't wait until git has packed a big repo.
    #[cfg(unix)]
    #[tokio::test]
    async fn tidying_up_gives_way_to_a_snapshot() {
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let cp = Checkpoints::new(data.path(), proj.path());
        cp.snapshot("turn 1").await.unwrap();
        cp.snapshot("turn 2").await.unwrap();
        // Git asks this program first, so it stands for work that takes long.
        std::fs::create_dir(data.path().join("sessions")).unwrap();
        cp.git(&["config", "gc.recentObjectsHook", "sleep 60; true"]).await.unwrap();
        let busy = { let (cp, data) = (cp.clone(), data.path().to_path_buf()); tokio::spawn(async move { cp.tidy(&data, &HashSet::new(), Duration::ZERO).await }) };
        while !cp.git_dir.join(UNFINISHED).exists() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(!busy.is_finished(), "it is at it");
        tokio::time::timeout(Duration::from_secs(20), cp.snapshot("turn 3")).await.unwrap().unwrap();
        busy.await.unwrap().unwrap();
        assert!(cp.git_dir.join(UNFINISHED).exists(), "the next time goes on with it");
    }

    /// A session's log has no times, but its checkpoints do. One that was cleaned up, or an id from
    /// a damaged log, doesn't take the others along.
    #[tokio::test]
    async fn a_checkpoint_knows_when_it_was_made() {
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let cp = Checkpoints::new(data.path(), proj.path());
        assert!(cp.times(&["ab"]).await.is_empty(), "no shadow repo yet");
        let id = cp.snapshot("turn 1").await.unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as i64;
        let times = cp.times(&["--all", &"1".repeat(40), &id]).await;
        assert_eq!(times.keys().collect::<Vec<_>>(), [&id]);
        assert!((now - times[&id]).abs() < 20_000, "{times:?} {now}");
        assert!(cp.times(&["--all", &"1".repeat(40)]).await.is_empty());
    }

    /// Commits come from a session's log, which may not be Telar's own work.
    #[tokio::test]
    async fn a_commit_from_the_log_is_never_an_option() {
        let (data, proj) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let cp = Checkpoints::new(data.path(), proj.path());
        cp.snapshot("turn 1").await.unwrap();
        let out = data.path().join("out");
        let bad = format!("--output={}", out.display());
        assert!(cp.file_at(&bad, "a").await.is_err());
        assert!(cp.preview(&bad).await.is_err());
        assert!(cp.restore(&bad).await.is_err());
        assert!(!out.exists());
    }
}
