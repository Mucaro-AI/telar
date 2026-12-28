//! Sessions in git worktrees. Each one gets its own checkout and branch (`telar/<id>`)
//! under `<data>/worktrees`, made from the project's HEAD, so parallel agents never
//! write the same files. Apply copies its changes into the original checkout as
//! uncommitted edits; Trash removes the checkout and the branch.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Stdio;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Worktree {
    /// The session's id.
    pub id: String,
    /// The checkout it was made from, where Apply puts its changes.
    pub repo: PathBuf,
    pub path: PathBuf,
    pub branch: String,
    /// The commit it started from; changes are measured against it, so the agent's own
    /// commits count too.
    pub base: String,
    /// Where the session runs: the same subfolder of the worktree it was started from.
    pub cwd: PathBuf,
    pub model: String,
    pub task: String,
    /// Sessions started together on one task (Arena) share this.
    #[serde(default)]
    pub arena: Option<String>,
}

/// Files changed, lines added, lines removed.
#[derive(Serialize, Clone, Copy, Debug, Default, PartialEq)]
pub struct Stat {
    pub files: u32,
    pub added: u32,
    pub removed: u32,
}

fn git(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git_raw(dir, args)?).into_owned())
}

fn git_raw(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    done(crate::workspace::git(dir).args(args), args)
}

fn done(git: &mut std::process::Command, args: &[&str]) -> Result<Vec<u8>> {
    let out = git.output().context("running git")?;
    if !out.status.success() {
        let said = String::from_utf8_lossy(&out.stderr);
        let said: Vec<&str> = said.trim().lines().filter(|l| !l.starts_with("Stopping at filesystem boundary")).collect();
        bail!("git {}: {}", args.join(" "), said.join("\n"));
    }
    Ok(out.stdout)
}

/// The repository at `dir`, for calls that read or write its files (`Repo::work`).
fn repo_at(dir: &Path) -> Result<crate::git::Repo> {
    crate::git::Repo::open(dir)?.with_context(|| format!("{} is not a git repository any more", dir.display()))
}

pub fn root() -> PathBuf {
    crate::session::data_home().join("worktrees")
}

/// A repository in `dir` whose settings run a program that creates `ran` when git compares
/// its files.
#[cfg(test)]
pub(crate) fn nested_trap(dir: &Path, ran: &Path) {
    std::fs::create_dir(dir).unwrap();
    std::fs::write(dir.join("a"), "a\n").unwrap();
    std::fs::write(dir.join(".gitattributes"), "* filter=x\n").unwrap();
    let trap = format!("filter.x.clean=touch '{}'; cat", ran.display());
    let (key, value) = trap.split_once('=').unwrap();
    for args in [&["init", "-q"][..], &["add", "-A"], &["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false", "commit", "-qm", "x"], &["config", key, value]] {
        git(dir, args).unwrap();
    }
}

impl Worktree {
    /// A new worktree for session `id`, made from HEAD of the repository holding `cwd`.
    /// Uncommitted changes in the checkout are not carried over.
    pub fn create(cwd: &Path, id: &str, model: &str, task: &str, arena: Option<String>) -> Result<Self> {
        let top = git(cwd, &["rev-parse", "--show-toplevel"]).context("worktrees need a git repository")?;
        let repo = PathBuf::from(top.trim()).canonicalize()?;
        let sub = cwd.canonicalize()?.strip_prefix(&repo).map(Path::to_path_buf).unwrap_or_default();
        let base = git(&repo, &["rev-parse", "--verify", "HEAD"]).context("worktrees need a commit to start from")?.trim().to_string();
        let work = repo_at(&repo)?;
        // The session runs in the same subfolder there, so that has to be in the commit.
        let kind = ["cat-file", "-t", &format!("{base}:{}", sub.display())];
        if sub != Path::new("") && !done(work.work().args(kind), &kind).is_ok_and(|t| t.trim_ascii() == b"tree") {
            bail!("the folder {} isn't in the last commit, and a worktree is made from that. Commit it first, or start the session in {}", sub.display(), repo.display());
        }
        let path = root().join(id);
        let branch = format!("telar/{id}");
        crate::session::private(&root())?;
        let add = ["worktree", "add", "--quiet", "-b", &branch, &path.to_string_lossy(), &base];
        done(work.work().args(add), &add)?;
        let w = Self { id: id.into(), repo, cwd: path.join(sub), path, branch, base, model: model.into(), task: task.into(), arena };
        std::fs::write(root().join(format!("{id}.json")), serde_json::to_string_pretty(&w)?)?;
        Ok(w)
    }

    /// Every worktree Telar made that hasn't been trashed, oldest first.
    pub fn list() -> Vec<Self> {
        let mut all: Vec<Self> = std::fs::read_dir(root())
            .map(|d| d.filter_map(|e| e.ok()).filter(|e| e.path().extension().is_some_and(|x| x == "json")).filter_map(|e| serde_json::from_str(&std::fs::read_to_string(e.path()).ok()?).ok()).collect())
            .unwrap_or_default();
        all.sort_by(|a, b| a.id.cmp(&b.id));
        all
    }

    /// By session id or a unique prefix of one.
    pub fn find(id: &str) -> Result<Self> {
        let hits: Vec<_> = Self::list().into_iter().filter(|w| w.id.starts_with(id)).collect();
        match <[Self; 1]>::try_from(hits) {
            Ok([w]) => Ok(w),
            Err(h) if h.is_empty() => bail!("no worktree matches {id:?}"),
            Err(h) => bail!("{id:?} matches {} worktrees; use more characters", h.len()),
        }
    }

    /// The worktree the session in folder `dir` ran in, if it is still there and belongs to
    /// the project at `root`.
    pub fn of_session(dir: &Path, root: &Path) -> Option<Self> {
        use crate::session::{Ev, Session};
        let cwd = Session::read(dir).ok()?.into_iter().find_map(|e| if let Ev::SessionStart { cwd, repo: Some(_), .. } = e { Some(PathBuf::from(cwd)) } else { None })?;
        Self::list().into_iter().find(|w| w.cwd == cwd && w.cwd.is_dir() && root.starts_with(&w.repo))
    }

    /// Hands the worktree to `id`, the session that continues the one it was made for: its
    /// work is there, not in the checkout.
    pub fn hand_to(mut self, id: &str) -> Result<Self> {
        let old = std::mem::replace(&mut self.id, id.into());
        std::fs::write(root().join(format!("{id}.json")), serde_json::to_string_pretty(&self)?)?;
        std::fs::remove_file(root().join(format!("{old}.json")))?;
        Ok(self)
    }

    /// Everything the session changed, new files included. Bytes, since a changed file need
    /// not be UTF-8.
    pub fn diff(&self) -> Result<Vec<u8>> {
        self.diff_as("--binary")
    }

    /// `diff-index`, not `diff`: it leaves out most of the user's diff settings (colours,
    /// context lines, submodule format), which could make a patch `git apply` can't read.
    /// The options turn off the rest, and what attributes can add.
    fn diff_as(&self, format: &str) -> Result<Vec<u8>> {
        // New files are staged in a copy of the index: the agent may be about to commit from
        // its own, and only what it staged itself.
        let repo = repo_at(&self.path)?;
        let own = PathBuf::from(git(&self.path, &["rev-parse", "--absolute-git-dir"])?.trim_end_matches('\n')).join("index");
        let copy = own.with_file_name(format!("index-telar-{}", crate::session::new_id()));
        if own.exists() {
            // With its time: git reads files again that changed as late as the index did.
            std::fs::copy(&own, &copy).and_then(|_| std::fs::File::options().append(true).open(&copy)?.set_modified(std::fs::metadata(&own)?.modified()?)).context("copying the worktree's index")?;
        }
        let with_copy = |args: &[&str]| done(repo.work().args(args).env("GIT_INDEX_FILE", &copy), args);
        // Submodules that aren't checked out have no settings, and would look deleted.
        let nested = || -> Result<()> {
            let there = crate::git::nested(&with_copy(&["ls-files", "--stage", "-z"])?).filter(|p| self.path.join(crate::git::os(p)).join(".git").exists()).map(|p| Ok(String::from_utf8(p)?)).collect::<Result<Vec<_>>>()?;
            there.iter().try_for_each(|p| with_copy(&["update-index", "--force-remove", "--", p]).map(drop))
        };
        let diff = nested().and_then(|_| with_copy(&["add", "-A"])).and_then(|_| with_copy(&["diff-index", "--cached", "-M", "--no-ext-diff", "--no-textconv", "--no-color", "--src-prefix=a/", "--dst-prefix=b/", format, &self.base]));
        let _ = std::fs::remove_file(&copy);
        diff
    }

    /// Repositories inside the worktree that the session made or moved to another commit. Git
    /// records only their commit, so a patch leaves their files behind.
    // ponytail: uncommitted edits inside a submodule the session checked out aren't noticed:
    // asking git there would run filters the agent can configure.
    fn nested(&self) -> Result<Vec<String>> {
        let raw = self.diff_as("--raw")?;
        Ok(String::from_utf8_lossy(&raw).lines().filter(|l| l.split(' ').nth(1) == Some("160000")).filter_map(|l| Some(l.rsplit_once('\t')?.1.to_string())).collect())
    }

    pub fn stat(&self) -> Result<Stat> {
        let mut s = Stat::default();
        for l in String::from_utf8_lossy(&self.diff_as("--numstat")?).lines() {
            let mut f = l.split('\t');
            s.files += 1;
            s.added += f.next().and_then(|n| n.parse().ok()).unwrap_or(0); // "-" for binary files
            s.removed += f.next().and_then(|n| n.parse().ok()).unwrap_or(0);
        }
        Ok(s)
    }

    /// Puts the changes into the original checkout as uncommitted edits. Nothing changes
    /// if any part doesn't apply cleanly; the worktree stays so you can merge its branch.
    pub fn apply(&self) -> Result<Stat> {
        if let Some(n) = self.nested()?.first() {
            bail!("{n} is a git repository of its own, and Apply can't bring its files over. Copy it from {} yourself, then delete it there and apply the rest.", self.path.join(n).display());
        }
        let (patch, stat) = (self.diff()?, self.stat()?);
        if patch.is_empty() {
            bail!("the session changed nothing");
        }
        let mut child = repo_at(&self.repo)?.work().args(["apply", "--whitespace=nowarn", "-"]).stdin(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        child.stdin.take().unwrap().write_all(&patch)?;
        let out = child.wait_with_output()?;
        if !out.status.success() {
            bail!("the changes don't apply cleanly to {} (it changed since): {}. Merge the branch {} yourself, or trash it.", self.repo.display(), String::from_utf8_lossy(&out.stderr).trim(), self.branch);
        }
        Ok(stat)
    }

    /// Removes the checkout, its branch and its record. Tolerates a folder already gone.
    pub fn trash(&self) -> Result<()> {
        let repo = repo_at(&self.repo).inspect_err(|_| drop(std::fs::remove_dir_all(&self.path)))?;
        let git = |args: &[&str]| done(repo.work().args(args), args);
        if git(&["worktree", "remove", "--force", &self.path.to_string_lossy()]).is_err() {
            let _ = std::fs::remove_dir_all(&self.path);
            git(&["worktree", "prune"])?;
        }
        let _ = git(&["branch", "-D", &self.branch]);
        let _ = std::fs::remove_file(root().join(format!("{}.json", self.id)));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository with one commit, and a session's worktree of it.
    fn session(t: &Path) -> Worktree {
        let (repo, path) = (t.join("repo"), t.join("wt"));
        std::fs::create_dir(&repo).unwrap();
        std::fs::write(repo.join("a.txt"), "one\n").unwrap();
        commit(&repo, &["init", "-q"]);
        let base = git(&repo, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        git(&repo, &["worktree", "add", "-q", "-b", "telar/x", &path.to_string_lossy()]).unwrap();
        Worktree { id: "x".into(), repo, cwd: path.clone(), path, branch: "telar/x".into(), base, model: String::new(), task: String::new(), arena: None }
    }

    /// Runs `first`, then commits everything in `dir`.
    fn commit(dir: &Path, first: &[&str]) {
        git(dir, first).unwrap();
        for (k, v) in [("user.name", "t"), ("user.email", "t@localhost"), ("commit.gpgsign", "false")] {
            git(dir, &["config", k, v]).unwrap();
        }
        git(dir, &["add", "-A"]).unwrap();
        git(dir, &["commit", "-qm", "x"]).unwrap();
    }

    /// The board counts changes while the agent works, which must not stage anything for it.
    #[test]
    fn counting_changes_leaves_the_agents_index_alone() {
        let t = tempfile::tempdir().unwrap();
        let w = session(t.path());
        std::fs::write(w.path.join("a.txt"), "two\n").unwrap();
        std::fs::write(w.path.join("notes.txt"), "x\n").unwrap();
        git(&w.path, &["add", "a.txt"]).unwrap();
        assert_eq!(w.stat().unwrap(), Stat { files: 2, added: 2, removed: 1 });
        assert_eq!(git(&w.path, &["diff", "--cached", "--name-only"]).unwrap(), "a.txt\n");
        let git_dir = git(&w.path, &["rev-parse", "--absolute-git-dir"]).unwrap();
        assert!(std::fs::read_dir(git_dir.trim()).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains("telar")), "the copy is gone");
    }

    /// Apply is followed by deleting the worktree, and with it the only copy of such files.
    #[test]
    fn apply_refuses_a_repository_inside_the_worktree() {
        let t = tempfile::tempdir().unwrap();
        let w = session(t.path());
        std::fs::write(w.path.join("a.txt"), "two\n").unwrap();
        std::fs::create_dir(w.path.join("lib")).unwrap();
        std::fs::write(w.path.join("lib/work.txt"), "x\n").unwrap();
        commit(&w.path.join("lib"), &["init", "-q"]);
        let e = w.apply().unwrap_err().to_string();
        assert!(e.starts_with("lib is a git repository of its own"), "{e}");
        assert_eq!(std::fs::read_to_string(w.repo.join("a.txt")).unwrap(), "one\n");
        std::fs::remove_dir_all(w.path.join("lib")).unwrap();
        assert_eq!(w.apply().unwrap().files, 1);
    }

    /// Neither the settings of a repository nobody trusted, nor those of one the agent made
    /// inside the worktree, name programs that counting and applying changes would run.
    #[cfg(unix)]
    #[test]
    fn looking_at_changes_and_applying_them_runs_no_programs() {
        let t = tempfile::tempdir().unwrap();
        let (w, ran) = (session(t.path()), t.path().join("ran"));
        std::fs::write(w.path.join(".gitattributes"), "*.txt filter=x\n").unwrap();
        std::fs::write(w.repo.join(".git/info/attributes"), "*.txt filter=x\n").unwrap();
        for k in ["clean", "smudge"] {
            git(&w.repo, &["config", &format!("filter.x.{k}"), &format!("touch {}; cat", ran.display())]).unwrap();
        }
        std::fs::write(w.path.join("a.txt"), "two\n").unwrap();
        w.stat().unwrap();
        w.apply().unwrap();
        assert!(!ran.exists(), "the repository's");
        super::nested_trap(&w.path.join("inner"), &ran);
        git(&w.path, &["add", "inner"]).unwrap();
        std::fs::write(w.path.join("inner/a"), "longer\n").unwrap();
        let _ = std::fs::remove_file(&ran);
        w.stat().unwrap();
        assert!(!ran.exists(), "the nested one's");
    }

    /// The patch is git's own data: neither the user's diff settings nor a file that isn't
    /// UTF-8 may change what Apply writes.
    #[test]
    fn apply_ignores_diff_settings_and_keeps_bytes() {
        let t = tempfile::tempdir().unwrap();
        let (repo, path) = (t.path().join("repo"), t.path().join("wt"));
        std::fs::create_dir_all(repo.join("src/src")).unwrap();
        let old = b"one\ntwo\ncaf\xe9\nfour\nfive\n";
        std::fs::write(repo.join("src/latin1.txt"), old).unwrap();
        std::fs::write(repo.join(".gitattributes"), "*.txt diff=loud\n").unwrap();
        git(&repo, &["init", "-q"]).unwrap();
        for (k, v) in [
            ("user.name", "t"), ("user.email", "t@localhost"), ("commit.gpgsign", "false"), ("core.autocrlf", "false"),
            ("diff.noprefix", "true"), ("diff.context", "0"), ("diff.external", "true"), ("color.diff", "always"), ("diff.loud.textconv", "wc -c <"),
        ] {
            git(&repo, &["config", k, v]).unwrap();
        }
        git(&repo, &["add", "-A"]).unwrap();
        git(&repo, &["commit", "-qm", "init"]).unwrap();
        let base = git(&repo, &["rev-parse", "HEAD"]).unwrap().trim().to_string();
        git(&repo, &["worktree", "add", "-q", "-b", "telar/x", &path.to_string_lossy()]).unwrap();
        let w = Worktree { id: "x".into(), repo: repo.clone(), path: path.clone(), branch: "telar/x".into(), base, cwd: path.clone(), model: String::new(), task: String::new(), arena: None };

        let new = b"one\ntwo\ncaf\xe9 \xff\nfour\nfive\n";
        std::fs::write(path.join("src/latin1.txt"), new).unwrap();
        std::fs::write(path.join("src/new.txt"), b"\xf1\n").unwrap();
        assert_eq!(w.apply().unwrap(), Stat { files: 2, added: 2, removed: 1 });
        assert_eq!(std::fs::read(repo.join("src/latin1.txt")).unwrap(), new);
        assert_eq!(std::fs::read(repo.join("src/new.txt")).unwrap(), b"\xf1\n");
        assert!(!repo.join("new.txt").exists());
    }
}
