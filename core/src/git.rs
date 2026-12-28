//! The project's own repository, for the app's Changes view: what differs from the last
//! commit, commits of chosen files, pushes and pull requests.
//!
//! Looking is safe in any folder: those calls run nothing the repository brings along
//! (hooks, filters, external diffs, fsmonitor). Commit, push and pull request do run its
//! hooks and settings, as they would in a terminal, so they need a trusted folder.
//!
//! Paths from the UI are only ever compared with a fresh listing. Git gets the listing's own
//! bytes, as literal pathspecs, so no name can be read as an option, a pattern or a place
//! outside the repository.

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const LOOK: Duration = Duration::from_secs(30);
/// Hooks may run a test suite.
const COMMIT: Duration = Duration::from_secs(600);
const PUSH: Duration = Duration::from_secs(300);
const PR: Duration = Duration::from_secs(60);

/// Bigger files are listed without counts or a diff.
const LARGE: u64 = 1 << 20;
/// New files are read to count their lines, up to this much for one listing.
const COUNT_BUDGET: u64 = 16 << 20;
/// Files listed; the rest are only counted.
const MAX_FILES: usize = 1000;
/// Lines shown of one diff, and characters of one line.
const MAX_LINES: usize = 3000;
const MAX_LINE: usize = 2000;

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct File {
    /// Relative to the repository's top folder.
    pub path: String,
    /// The earlier path of a renamed file.
    pub from: Option<String>,
    /// added, modified, deleted or renamed, compared with the last commit.
    pub status: &'static str,
    /// Git doesn't know it yet.
    pub untracked: bool,
    /// Some of it is staged.
    pub staged: bool,
    pub conflict: bool,
    /// Removed from git but still on disk (`git rm --cached`).
    pub kept: bool,
    pub added: u32,
    pub removed: u32,
    pub binary: bool,
    /// Too big to count or show.
    pub large: bool,
    /// Its name says it holds credentials.
    pub secret: bool,
    #[serde(skip)]
    raw: Vec<u8>,
    #[serde(skip)]
    raw_from: Option<Vec<u8>>,
}

/// Where a push goes.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Target {
    /// The local branch.
    pub from: String,
    pub remote: String,
    /// The branch on the remote.
    pub branch: String,
    /// The branch has no upstream yet; the push sets it.
    pub new: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct Status {
    /// The repository's top folder; the other calls take it.
    pub root: String,
    /// None on a detached HEAD.
    pub branch: Option<String>,
    /// There is a commit to compare with.
    pub head: bool,
    pub upstream: Option<String>,
    /// Commits the upstream doesn't have. None when there is no upstream to compare with, or
    /// it is gone from the remote.
    pub ahead: Option<u32>,
    pub behind: u32,
    pub files: Vec<File>,
    /// Changed files left out of `files`.
    pub more: usize,
    pub trusted: bool,
    /// The folder to trust before committing.
    pub trust: String,
    /// None when there is no branch, commit, remote, or more than one remote to choose from.
    pub push: Option<Target>,
    pub remotes: usize,
    /// `gh` is installed and the pushed branch isn't the remote's main one.
    pub pull_request: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Line {
    /// add, remove or context.
    #[serde(rename = "type")]
    pub kind: &'static str,
    pub text: String,
    /// The file ends here without a line break.
    #[serde(rename = "noEol")]
    pub no_eol: bool,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Hunk {
    pub id: String,
    pub old_start: u32,
    pub new_start: u32,
    pub lines: Vec<Line>,
}

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Diff {
    pub hunks: Vec<Hunk>,
    pub binary: bool,
    pub large: bool,
    /// Cut at `MAX_LINES`.
    pub truncated: bool,
}

// ---------------------------------------------------------------- running git

struct Out {
    ok: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

impl Out {
    /// What the command said, for an error message: its end, without colour codes.
    fn said(&self) -> String {
        let both = [&self.stderr[..], &self.stdout[..]].map(|b| String::from_utf8_lossy(b).trim().to_string());
        let all = both.into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
        let all = regex::Regex::new(r"\x1b\[[0-9;?]*[A-Za-z]").unwrap().replace_all(&all, "").into_owned();
        let skip = all.chars().count().saturating_sub(6000);
        if skip > 0 { format!("…{}", all.chars().skip(skip).collect::<String>()) } else { all }
    }
}

/// Runs `cmd` in its own process group with `input` on stdin. At the time limit the group is
/// asked to end, so git can remove its lock files, then killed.
fn run(mut cmd: Command, input: Vec<u8>, limit: Duration) -> Result<Out> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| match e.kind() {
        std::io::ErrorKind::NotFound => anyhow::anyhow!("{name} isn't installed, or isn't on the PATH"),
        _ => anyhow::anyhow!("starting {name}: {e}"),
    })?;
    let mut stdin = child.stdin.take().unwrap();
    std::thread::spawn(move || stdin.write_all(&input));
    fn collect(mut r: impl Read + Send + 'static) -> (Arc<Mutex<Vec<u8>>>, std::thread::JoinHandle<()>) {
        let buf = Arc::new(Mutex::new(vec![]));
        let into = buf.clone();
        let t = std::thread::spawn(move || {
            let mut chunk = [0; 16384];
            while let Ok(n @ 1..) = r.read(&mut chunk) {
                into.lock().unwrap().extend_from_slice(&chunk[..n]);
            }
        });
        (buf, t)
    }
    let (out, err) = (collect(child.stdout.take().unwrap()), collect(child.stderr.take().unwrap()));
    let start = Instant::now();
    let mut nap = Duration::from_millis(1);
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break Some(s);
        }
        if start.elapsed() > limit {
            break None;
        }
        std::thread::sleep(nap);
        nap = (nap * 2).min(Duration::from_millis(50));
    };
    if status.is_none() {
        let signal = |s: &str| Command::new("kill").args([s, &format!("-{}", child.id())]).stderr(Stdio::null()).status();
        let _ = signal("-TERM");
        std::thread::sleep(Duration::from_secs(2));
        let _ = signal("-KILL");
        let _ = child.kill();
        let _ = child.wait();
    }
    // A process the command left behind (a credential cache, a watcher) can hold the pipes
    // open, so their end isn't waited for long.
    let end = Instant::now() + Duration::from_millis(500);
    while status.is_some() && !(out.1.is_finished() && err.1.is_finished()) && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1));
    }
    let take = |b: &Mutex<Vec<u8>>| std::mem::take(&mut *b.lock().unwrap());
    let o = Out { ok: status.is_some_and(|s| s.success()), stdout: take(&out.0), stderr: take(&err.0) };
    if status.is_none() {
        bail!("{name} was stopped after {} seconds.\n{}", limit.as_secs(), o.said());
    }
    Ok(o)
}

/// Variables that make git work on another repository, or read paths differently.
pub(crate) const ELSEWHERE: &[&str] = &["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY", "GIT_COMMON_DIR", "GIT_PREFIX", "GIT_LITERAL_PATHSPECS", "GIT_GLOB_PATHSPECS", "GIT_NOGLOB_PATHSPECS", "GIT_ICASE_PATHSPECS"];

fn git(dir: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(dir).env("GIT_TERMINAL_PROMPT", "0");
    // What a git hook or a wrapper that started Telar may have set.
    for v in ELSEWHERE {
        c.env_remove(v);
    }
    c
}

/// For calls that only look: no program from the repository's settings runs, and git takes no
/// lock just to refresh its index.
fn look(dir: &Path) -> Command {
    let mut c = git(dir);
    c.env("LC_ALL", "C").env("GIT_OPTIONAL_LOCKS", "0").env("GIT_NO_LAZY_FETCH", "1");
    c.arg("--no-pager");
    for kv in ["core.fsmonitor=false", "core.hooksPath=/dev/null", "diff.autoRefreshIndex=true"] {
        c.args(["-c", kv]);
    }
    // Bigger files count as binary, so a huge one isn't diffed line by line.
    c.arg("-c").arg(format!("core.bigFileThreshold={LARGE}"));
    c
}

const DIFF: &[&str] = &["diff", "--no-ext-diff", "--no-textconv", "--no-color", "--no-relative", "--ignore-submodules=dirty", "--submodule=short", "--src-prefix=a/", "--dst-prefix=b/", "-M"];

/// Matches only the path itself. Written out rather than set with `--literal-pathspecs`, which
/// the repository's hooks would inherit.
fn literal(path: &[u8]) -> Vec<u8> {
    [b":(top,literal)", path].concat()
}

#[cfg(unix)]
pub(crate) fn os(b: &[u8]) -> OsString {
    std::os::unix::ffi::OsStringExt::from_vec(b.to_vec())
}
#[cfg(not(unix))]
pub(crate) fn os(b: &[u8]) -> OsString {
    String::from_utf8_lossy(b).into_owned().into()
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

pub(crate) fn nul(paths: impl IntoIterator<Item = Vec<u8>>) -> Vec<u8> {
    paths.into_iter().flat_map(|mut p| { p.push(0); p }).collect()
}

/// The repositories inside another that its index records, from `ls-files --stage -z`. `git
/// add` compares their files as well, with the settings of each, which can name programs. So
/// Telar takes them out of its own copy of the index first (`update-index --force-remove`):
/// for one that is new there, `add` only reads which commit it is at.
pub(crate) fn nested(staged: &[u8]) -> impl Iterator<Item = Vec<u8>> {
    staged.split(|b| *b == 0).filter_map(|l| Some(l.strip_prefix(b"160000 ")?.splitn(2, |b| *b == b'\t').nth(1)?.to_vec()))
}

/// `git status` as a terminal in `dir` shows it, for the model. None outside a repository.
pub fn brief(dir: &Path) -> Option<String> {
    let repo = Repo::open(dir).ok()??;
    Some(text(&repo.read(&["-C", dir.to_str()?, "status", "--short", "--branch", "--ignore-submodules=dirty"]).ok()?))
}

// ---------------------------------------------------------------- the repository

pub struct Repo {
    top: PathBuf,
    /// The folder whose trust counts: for a Telar worktree, the checkout it was made from.
    trust: PathBuf,
    trusted: bool,
    /// Settings (key and value) every looking call gets on top of `look`'s.
    config: Vec<(OsString, &'static str)>,
    untracked: bool,
}

impl Repo {
    /// The repository holding `dir`; None when there is none.
    pub fn open(dir: &Path) -> Result<Option<Self>> {
        let dir = std::fs::canonicalize(dir).with_context(|| format!("opening {}", dir.display()))?;
        let mut c = look(&dir);
        c.args(["rev-parse", "--show-toplevel"]);
        let o = run(c, vec![], LOOK)?;
        if !o.ok {
            return if text(&o.stderr).contains("not a git repository") { Ok(None) } else { bail!("{}", o.said()) };
        }
        let top = std::fs::canonicalize(os(o.stdout.strip_suffix(b"\n").unwrap_or(&o.stdout)))?;
        let trust = crate::worktree::Worktree::list().into_iter().find(|w| std::fs::canonicalize(&w.path).is_ok_and(|p| p == top)).map_or_else(|| top.clone(), |w| w.repo);
        let trusted = crate::perm::is_trusted(&trust);
        Self::with_trust(top, trust, trusted).map(Some)
    }

    pub(crate) fn with_trust(top: PathBuf, trust: PathBuf, trusted: bool) -> Result<Self> {
        let mut repo = Self { top, trust, trusted, config: vec![], untracked: true };
        // Status and diff run a file's `filter` program to compare it. The user's own filters
        // (git-lfs) are needed for a right answer; ones an untrusted repository sets are not run.
        // Hooks can be settings too, since git 2.54, and `core.hooksPath` doesn't turn those off.
        let mut c = look(&repo.top);
        c.args(["config", "--includes", "--show-scope", "-z", "--get-regexp", r"^((filter|hook)\..*|status\.showuntrackedfiles)$"]);
        let o = run(c, vec![], LOOK)?; // fails when nothing matches
        let mut fields = o.stdout.split(|b| *b == 0);
        while let (Some(scope), Some(entry)) = (fields.next(), fields.next()) {
            let mut kv = entry.splitn(2, |b| *b == b'\n');
            let (key, value) = (kv.next().unwrap_or_default(), kv.next().unwrap_or_default());
            if key.eq_ignore_ascii_case(b"status.showuntrackedfiles") {
                // Set for home folders kept in git, where listing everything else takes minutes.
                repo.untracked = !matches!(text(value).to_ascii_lowercase().as_str(), "no" | "false" | "off" | "0");
            } else if key.starts_with(b"hook.") {
                let hook = &key[..key.iter().rposition(|b| *b == b'.').unwrap_or(0)];
                repo.config.push((os(&[hook, b".enabled"].concat()), "false"));
            } else if !trusted && matches!(scope, b"local" | b"worktree") {
                let driver = &key[..key.iter().rposition(|b| *b == b'.').unwrap_or(0)];
                for (name, off) in [(".clean", ""), (".smudge", ""), (".process", ""), (".required", "false")] {
                    repo.config.push((os(&[driver, name.as_bytes()].concat()), off));
                }
            }
        }
        Ok(repo)
    }

    fn look(&self, args: &[&str]) -> Command {
        let mut c = self.configured(look(&self.top));
        c.args(args);
        c
    }

    /// `workspace::git` for what writes files or the index (worktrees). An untrusted
    /// repository's filters stay off, and so does fetching what a partial clone lacks, which
    /// runs its `core.sshCommand`.
    pub fn work(&self) -> Command {
        let mut c = self.configured(crate::workspace::git(&self.top));
        if !self.trusted {
            c.env("GIT_NO_LAZY_FETCH", "1");
        }
        c
    }

    /// Settings (`key=value`) with which a reading command the agent wrote starts no program
    /// that the repository names. Its filters stay off even where it is trusted: the agent may
    /// have changed the script one runs. An error when `dir` isn't plainly inside the repository
    /// or a setting can't be turned off this way.
    pub(crate) fn harmless(&self, dir: &Path) -> Result<Vec<String>> {
        // `core.worktree` can name any folder, and a diff would then show the files in it.
        if dir.ancestors().find(|a| a.join(".git").exists()) != Some(&self.top) {
            bail!("{} is not the repository of {}", self.top.display(), dir.display());
        }
        // A signature check runs gpg, and showing a merge by doing it again runs merge drivers.
        let mut out: Vec<String> = ["core.fsmonitor=false", "core.hooksPath=/dev/null", "diff.autoRefreshIndex=true", "status.submoduleSummary=false", "log.showSignature=false", "gpg.program=false", "gpg.openpgp.program=false", "gpg.x509.program=false", "gpg.ssh.program=false", "log.diffMerges=separate"].map(String::from).to_vec();
        let mut c = look(&self.top);
        c.args(["config", "--includes", "--show-scope", "-z", "--get-regexp", r"^((filter|hook)\..*|blame\.ignorerevsfile)$"]);
        let o = run(c, vec![], LOOK)?;
        if !o.ok && !o.stderr.is_empty() {
            bail!("{}", o.said()); // no match says nothing
        }
        let mut fields = o.stdout.split(|b| *b == 0);
        while let (Some(scope), Some(entry)) = (fields.next(), fields.next()) {
            let entry = std::str::from_utf8(entry)?;
            let (key, value) = entry.split_once('\n').unwrap_or((entry, "")); // `required` alone is true
            let (filter, own) = (key.starts_with("filter."), matches!(scope, b"global" | b"system"));
            if key == "blame.ignorerevsfile" {
                // Git's error shows a line of it that is no commit, and nothing takes the
                // setting back. A `~` or `:(optional)` in front has a meaning of its own there.
                let file = std::fs::canonicalize(self.top.join(value));
                let plain = !value.starts_with(['~', ':', '%', '/']) && !value.contains("..");
                if !own && !(plain && file.map_or(true, |f| f.starts_with(&self.top))) {
                    bail!("{key} names a file outside the repository");
                }
                continue;
            }
            if filter && self.trusted && own {
                continue; // the user's own, such as git-lfs
            }
            let driver = key.rsplit_once('.').map_or(key, |k| k.0);
            if driver.contains('=') {
                bail!("{driver} can't be turned off");
            }
            if !filter {
                out.push(format!("{driver}.enabled=false"));
                continue;
            }
            out.extend(["clean=", "smudge=", "process=", "required=false"].map(|v| format!("{driver}.{v}")));
        }
        Ok(out)
    }

    fn configured(&self, mut c: Command) -> Command {
        // Not `-c`, which would split a driver name that holds a `=` in the wrong place.
        for (i, (key, value)) in self.config.iter().enumerate() {
            c.env(format!("GIT_CONFIG_KEY_{i}"), key).env(format!("GIT_CONFIG_VALUE_{i}"), value);
        }
        if !self.config.is_empty() {
            c.env("GIT_CONFIG_COUNT", self.config.len().to_string());
        }
        c
    }

    /// Runs a looking command and returns its output.
    fn read(&self, args: &[&str]) -> Result<Vec<u8>> {
        let o = run(self.look(args), vec![], LOOK)?;
        if !o.ok {
            bail!("{}", o.said());
        }
        Ok(o.stdout)
    }

    /// What changes are measured against: HEAD, or an empty tree before the first commit.
    fn base(&self) -> Result<(String, bool)> {
        if run(self.look(&["rev-parse", "--verify", "--quiet", "HEAD^{commit}"]), vec![], LOOK)?.ok {
            return Ok(("HEAD".into(), true));
        }
        Ok((text(&self.read(&["hash-object", "-t", "tree", "--stdin"])?).trim().into(), false))
    }

    /// Every changed file, sorted by path. Lines of new files are not counted here.
    fn files(&self, base: &str, porcelain: &[u8]) -> Result<Vec<File>> {
        let mut files: Vec<File> = vec![];
        let diff = self.read(&[DIFF, &["--raw", "--numstat", "-z", base, "--"]].concat())?;
        let mut at: HashMap<Vec<u8>, usize> = HashMap::new();
        let mut f = diff.split(|b| *b == 0);
        // First `:modes hashes STATUS`, path (two for a rename); then `added removed path`,
        // where a rename leaves the path empty and its two paths follow.
        while let Some(head) = f.next().filter(|h| !h.is_empty()) {
            if head[0] == b':' {
                let status = head.rsplit(|b| *b == b' ').next().and_then(|s| s.first()).copied().unwrap_or(b'M');
                let first = f.next().unwrap_or_default().to_vec();
                let (raw_from, raw) = if status == b'R' { (Some(first), f.next().unwrap_or_default().to_vec()) } else { (None, first) };
                if at.contains_key(&raw) {
                    continue; // an unmerged file comes twice
                }
                let on_disk = self.top.join(os(&raw)).symlink_metadata().ok();
                at.insert(raw.clone(), files.len());
                files.push(File {
                    path: text(&raw),
                    from: raw_from.as_deref().map(text),
                    status: match status {
                        b'A' => "added",
                        b'D' => "deleted",
                        b'R' => "renamed",
                        _ => "modified",
                    },
                    kept: status == b'D' && on_disk.as_ref().is_some_and(|m| !m.is_dir()),
                    large: on_disk.is_some_and(|m| m.is_file() && m.len() > LARGE),
                    secret: status != b'D' && looks_secret(&text(&raw)),
                    raw,
                    raw_from,
                    ..File::default()
                });
            } else {
                let mut n = head.splitn(3, |b| *b == b'\t');
                let (added, removed) = (n.next().unwrap_or_default(), n.next().unwrap_or_default());
                let mut path = n.next().unwrap_or_default();
                if path.is_empty() {
                    f.next();
                    path = f.next().unwrap_or_default();
                }
                if let Some(file) = at.get(path).map(|i| &mut files[*i]) {
                    file.binary = added == b"-" && !file.large;
                    file.added = text(added).parse().unwrap_or(0);
                    file.removed = text(removed).parse().unwrap_or(0);
                }
            }
        }
        for entry in porcelain.split(|b| *b == 0) {
            // `1 XY …` has 8 fields before the path and `u XY …` (unmerged) 10. Renames are
            // turned off for this call, so there is no `2`.
            let (kind, rest) = (entry.first(), entry.get(2..).unwrap_or_default());
            let path = |n| entry.splitn(n + 1, |b| *b == b' ').nth(n).unwrap_or_default();
            match kind {
                Some(b'?') if rest.ends_with(b"/") => {} // a repository inside this one: adding it would record a bare link
                Some(b'?') if !at.contains_key(rest) => {
                    files.push(File { path: text(rest), status: "added", untracked: true, secret: looks_secret(&text(rest)), raw: rest.to_vec(), ..File::default() });
                }
                Some(b'1') if entry.get(2) != Some(&b'.') => {
                    if let Some(i) = at.get(path(8)) {
                        files[*i].staged = true;
                    }
                }
                Some(b'u') => {
                    if let Some(i) = at.get(path(10)) {
                        files[*i].conflict = true;
                    }
                }
                _ => {}
            }
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(files)
    }

    fn porcelain(&self) -> Result<Vec<u8>> {
        self.read(&["status", "--porcelain=v2", "-z", "--branch", "--no-renames", "--ignore-submodules=dirty", if self.untracked { "--untracked-files=all" } else { "--untracked-files=no" }])
    }

    pub fn status(&self) -> Result<Status> {
        let (base, head) = self.base()?;
        let porcelain = self.porcelain()?;
        let mut files = self.files(&base, &porcelain)?;
        let more = files.len().saturating_sub(MAX_FILES);
        files.truncate(MAX_FILES);
        let mut budget = COUNT_BUDGET;
        for f in files.iter_mut().filter(|f| f.untracked) {
            match self.new_file(f, &mut budget)? {
                Some(b) if is_binary(&b) => f.binary = true,
                Some(b) => f.added = b.split_inclusive(|c| *c == b'\n').count() as u32,
                None => f.large = true,
            }
        }
        let (mut branch, mut upstream, mut ahead, mut behind) = (None, None, None, 0);
        for h in porcelain.split(|b| *b == 0).filter_map(|e| e.strip_prefix(b"# branch.")).map(text) {
            match h.split_once(' ') {
                Some(("head", b)) if b != "(detached)" => branch = Some(b.to_string()),
                Some(("upstream", u)) => upstream = Some(u.to_string()),
                Some(("ab", ab)) => {
                    let mut n = ab.split(' ').map(|n| n[1..].parse().unwrap_or(0));
                    (ahead, behind) = (n.next(), n.next().unwrap_or(0));
                }
                _ => {}
            }
        }
        let remotes = self.remotes()?;
        let push = match &branch {
            Some(b) if head => self.target(b, &remotes)?,
            _ => None,
        };
        let pull_request = match &push {
            Some(t) if !t.new && ahead == Some(0) => !self.is_main(t) && on_path("gh", &std::env::var_os("PATH").unwrap_or_default()).is_some(),
            _ => false,
        };
        Ok(Status {
            root: self.top.display().to_string(),
            branch,
            head,
            upstream,
            ahead,
            behind,
            files,
            more,
            trusted: self.trusted,
            trust: self.trust.display().to_string(),
            push,
            remotes: remotes.len(),
            pull_request,
        })
    }

    /// The bytes of a new file (a symlink's target, as git stores it), or None when it is too
    /// big or the budget is used up.
    fn new_file(&self, f: &File, budget: &mut u64) -> Result<Option<Vec<u8>>> {
        let p = self.top.join(os(&f.raw));
        let Ok(m) = p.symlink_metadata() else { return Ok(Some(vec![])) }; // gone since the listing
        if m.is_symlink() {
            return Ok(Some(std::fs::read_link(&p)?.into_os_string().into_encoded_bytes()));
        }
        if !m.is_file() || m.len() > LARGE.min(*budget) {
            return Ok(None);
        }
        *budget -= m.len();
        Ok(Some(std::fs::read(&p).unwrap_or_default())) // unreadable: listed, and commit says why it fails
    }

    /// The listed files with these paths, or an error naming one that is no longer changed.
    fn pick(&self, paths: &[String]) -> Result<Vec<File>> {
        let mut want: HashSet<&str> = paths.iter().map(String::as_str).collect();
        let files = self.files(&self.base()?.0, &self.porcelain()?)?;
        let picked: Vec<File> = files.into_iter().filter(|f| paths.contains(&f.path)).collect();
        for f in &picked {
            want.remove(f.path.as_str());
        }
        if let Some(p) = want.into_iter().next() {
            bail!("{p} has no changes in this repository any more. Refresh the list.");
        }
        Ok(picked)
    }

    /// One file compared with the last commit.
    pub fn diff(&self, path: &str) -> Result<Diff> {
        let f = self.pick(&[path.to_string()])?.remove(0);
        if f.untracked {
            return Ok(match self.new_file(&f, &mut { u64::MAX })? {
                None => Diff { large: true, ..Diff::default() },
                Some(b) if is_binary(&b) => Diff { binary: true, ..Diff::default() },
                Some(b) if b.is_empty() => Diff::default(),
                Some(b) => {
                    let n = b.split_inclusive(|c| *c == b'\n').count();
                    let mut patch = format!("@@ -0,0 +1,{n} @@\n").into_bytes();
                    for l in b.split_inclusive(|c| *c == b'\n') {
                        patch.push(b'+');
                        patch.extend_from_slice(l);
                    }
                    if !b.ends_with(b"\n") {
                        patch.extend_from_slice(b"\n\\ No newline at end of file\n");
                    }
                    parse(&patch)
                }
            });
        }
        if f.binary || f.large {
            return Ok(Diff { binary: f.binary, large: f.large, ..Diff::default() });
        }
        let mut c = self.look(DIFF);
        c.args(["-U3", &self.base()?.0, "--"]);
        for p in f.raw_from.iter().chain([&f.raw]) {
            c.arg(os(&literal(p)));
        }
        let o = run(c, vec![], LOOK)?;
        if !o.ok {
            bail!("{}", o.said());
        }
        Ok(parse(&o.stdout))
    }

    fn need_trust(&self, what: &str) -> Result<()> {
        if !self.trusted {
            bail!("{what} runs this repository's own git hooks and settings, and {} isn't a trusted folder. Trust it first.", self.trust.display());
        }
        Ok(())
    }

    /// Commits the files at `paths` as they are on disk, and nothing else: what is staged for
    /// other files stays staged. Runs the repository's hooks and uses the user's identity.
    /// Returns the new commit's short id.
    pub fn commit(&self, paths: &[String], message: &str) -> Result<String> {
        self.need_trust("Committing")?;
        if message.trim().is_empty() {
            bail!("write a commit message first");
        }
        if paths.is_empty() {
            bail!("choose at least one file to commit");
        }
        let files = self.pick(paths)?;
        if let Some(f) = files.iter().find(|f| f.conflict) {
            bail!("{} has merge conflicts. Resolve them first.", f.path);
        }
        /// Both paths of a renamed file.
        fn both(f: &File) -> impl Iterator<Item = &Vec<u8>> {
            f.raw_from.iter().chain([&f.raw])
        }
        let from_stdin = ["--pathspec-from-file=-", "--pathspec-file-nul"];
        let git = |args: &[&str], input: Vec<u8>| {
            let mut c = git(&self.top);
            c.args(args);
            run(c, input, COMMIT)
        };
        let message = format!("--message={message}");

        // `--only` takes files from disk, so it would put back one that was removed from git but
        // kept, and git refuses it during a merge. Then the index has to be committed as it is,
        // which works if nothing else is in it.
        let kept = files.iter().find(|f| f.kept);
        let merging = ["MERGE_HEAD", "CHERRY_PICK_HEAD"].iter().any(|h| self.read(&["rev-parse", "--verify", "--quiet", h]).is_ok());
        if merging || kept.is_some() {
            let all = self.files(&self.base()?.0, &self.porcelain()?)?;
            if let Some(f) = all.iter().find(|f| merging && f.conflict) {
                bail!("{} has merge conflicts. Resolve them first: a merge is committed as a whole.", f.path);
            }
            if let Some(other) = all.iter().find(|f| f.staged && !paths.contains(&f.path)) {
                let Some(kept) = kept.filter(|_| !merging) else {
                    bail!("a merge is committed as a whole, and {} is part of it. Select it too.", other.path);
                };
                bail!("{} was removed from git but kept on disk, and that can't be committed while {} is staged. Select it too, or unstage it.", kept.path, other.path);
            }
            let rest = nul(files.iter().filter(|f| !f.kept).flat_map(both).cloned());
            let o = git(&["update-index", "--add", "--remove", "-z", "--stdin"], rest)?;
            if !o.ok {
                bail!("{}", o.said());
            }
            return self.committed(git(&["commit", "--quiet", &message], vec![]));
        }

        // `--only` knows tracked files only: new ones are announced first, without content.
        let new: Vec<&File> = files.iter().filter(|f| f.untracked).collect();
        let forget = || git(&["update-index", "--force-remove", "-z", "--stdin"], nul(new.iter().map(|f| f.raw.clone())));
        if !new.is_empty() {
            let o = git(&[&["add", "--intent-to-add"], &from_stdin[..]].concat(), nul(new.iter().map(|f| literal(&f.raw))))?;
            if !o.ok {
                let _ = forget();
                bail!("{}", o.said());
            }
        }
        let done = self.committed(git(&[&["commit", "--quiet", "--only", &message], &from_stdin[..]].concat(), nul(files.iter().flat_map(both).map(|p| literal(p)))));
        if done.is_err() && !new.is_empty() {
            let _ = forget();
        }
        done
    }

    fn committed(&self, o: Result<Out>) -> Result<String> {
        let o = o?;
        if !o.ok {
            let said = o.said();
            bail!("{}", if said.is_empty() { "git refused the commit without saying why. A hook may have stopped it.".into() } else { said });
        }
        Ok(text(&self.read(&["rev-parse", "--short", "HEAD"])?).trim().into())
    }

    fn remotes(&self) -> Result<Vec<String>> {
        Ok(text(&self.read(&["remote"])?).lines().map(String::from).collect())
    }

    /// The branch's upstream, or a branch of the same name on the only remote.
    fn target(&self, branch: &str, remotes: &[String]) -> Result<Option<Target>> {
        let up = text(&self.read(&["for-each-ref", "--format=%(upstream:remotename)%00%(upstream:remoteref)", &format!("refs/heads/{branch}")])?);
        let (remote, name) = up.trim_end_matches('\n').split_once('\0').unwrap_or_default();
        let from = branch.to_string();
        if let Some(name) = name.strip_prefix("refs/heads/") {
            // "." tracks a local branch, and a bare URL has no name to show.
            return Ok(remotes.iter().any(|r| r == remote).then(|| Target { from, remote: remote.into(), branch: name.into(), new: false }));
        }
        Ok(match remotes {
            [only] => Some(Target { branch: from.clone(), from, remote: only.clone(), new: true }),
            _ => None,
        })
    }

    fn is_main(&self, t: &Target) -> bool {
        match self.read(&["symbolic-ref", "--quiet", &format!("refs/remotes/{}/HEAD", t.remote)]) {
            Ok(r) => text(&r).trim() == format!("refs/remotes/{}/{}", t.remote, t.branch),
            Err(_) => matches!(t.branch.as_str(), "main" | "master"),
        }
    }

    /// Fails unless `t`, which the button showed, is still where a push goes.
    fn check_target(&self, t: &Target) -> Result<()> {
        // Not `--short`: that says heads/x when there is a tag x too.
        let head = text(&self.read(&["symbolic-ref", "--quiet", "HEAD"]).context("no branch is checked out")?);
        let branch = head.trim_end().strip_prefix("refs/heads/").context("no branch is checked out")?;
        if self.target(branch, &self.remotes()?)?.as_ref() != Some(t) {
            bail!("the branch or its upstream changed since the list was read. Refresh and check where this goes.");
        }
        Ok(())
    }

    /// Pushes the branch to `t` and nothing else: no force, tags or submodules.
    pub fn push(&self, t: &Target) -> Result<()> {
        self.need_trust("Pushing")?;
        self.check_target(t)?;
        let mut c = git(&self.top);
        // No terminal to answer in: ssh fails instead of asking. The user's ssh command stays.
        // ponytail: `-o` is OpenSSH's; look at ssh.variant if someone pushes with plink.
        if let Some(ssh) = std::env::var("GIT_SSH_COMMAND").ok().or_else(|| self.read(&["config", "core.sshCommand"]).ok().map(|s| text(&s).trim().to_string())).or_else(|| std::env::var_os("GIT_SSH").is_none().then(|| "ssh".into())) {
            c.env("GIT_SSH_COMMAND", format!("{ssh} -o BatchMode=yes"));
        }
        c.args(["push", "--no-follow-tags", "--recurse-submodules=check"]);
        if t.new {
            c.arg("--set-upstream");
        }
        c.args(["--", &t.remote, &format!("refs/heads/{}:refs/heads/{}", t.from, t.branch)]);
        let o = run(c, vec![], PUSH)?;
        if !o.ok {
            bail!("{}", o.said());
        }
        Ok(())
    }

    /// The page where the user finishes a pull request for the pushed branch, from
    /// `gh pr create --web`. Nothing is published here.
    pub fn pull_request(&self, t: &Target) -> Result<String> {
        self.need_trust("Opening a pull request")?;
        self.check_target(t)?;
        self.pull_request_with(&on_path("gh", &std::env::var_os("PATH").unwrap_or_default()).context("gh, GitHub's command line tool, isn't installed")?)
    }

    fn pull_request_with(&self, gh: &Path) -> Result<String> {
        let mut c = Command::new(gh);
        // `echo` as the browser: gh hands over the address, and a browser it started itself
        // would be stopped with it at the time limit.
        c.args(["pr", "create", "--web"]).current_dir(&self.top).env("GH_BROWSER", "echo");
        c.env("GH_PROMPT_DISABLED", "1").env("GH_NO_UPDATE_NOTIFIER", "1").env("NO_COLOR", "1").env("GIT_TERMINAL_PROMPT", "0");
        let o = run(c, vec![], PR)?;
        if !o.ok {
            bail!("{}", o.said());
        }
        text(&o.stdout).lines().map(str::trim).find(|l| l.starts_with("https://")).map(String::from).with_context(|| format!("gh gave no address. {}", o.said()))
    }
}

fn on_path(name: &str, path: &std::ffi::OsStr) -> Option<PathBuf> {
    std::env::split_paths(path).flat_map(|d| [d.join(name), d.join(format!("{name}.exe"))]).find(|p| p.is_file())
}

/// Git's own test: a zero byte near the start.
fn is_binary(b: &[u8]) -> bool {
    b[..b.len().min(8000)].contains(&0)
}

/// Files that usually hold credentials, so a commit leaves them out until they are picked.
pub(crate) fn looks_secret(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    if [".example", ".sample", ".template", ".dist", ".pub"].iter().any(|s| name.ends_with(s)) {
        return false;
    }
    name == ".env" || name.starts_with(".env.")
        || [".env", ".pem", ".key", ".p12", ".pfx", ".jks", ".keystore", ".kdbx", ".ppk"].iter().any(|s| name.ends_with(s))
        || ["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", ".netrc", ".npmrc", ".pypirc", ".pgpass", ".git-credentials", "credentials", "credentials.json", "credentials.toml"].contains(&name.as_str())
        || (["secret", "service-account", "service_account"].iter().any(|s| name.starts_with(s)) && [".json", ".yaml", ".yml", ".toml", ".txt"].iter().any(|s| name.ends_with(s)))
}

/// The hunks of a patch about one file (or a rename's two).
fn parse(patch: &[u8]) -> Diff {
    let mut d = Diff::default();
    let (mut total, mut inside) = (0, false);
    for l in patch.strip_suffix(b"\n").unwrap_or(patch).split(|b| *b == b'\n') {
        // Lines of a hunk always have a mark in front, so these two can only be headers.
        if l.starts_with(b"@@ -") {
            let start = |i: usize| text(l).split(' ').nth(i).and_then(|r| r[1..].split(',').next()?.parse().ok()).unwrap_or(1).max(1);
            d.hunks.push(Hunk { id: format!("h{}", d.hunks.len()), old_start: start(1), new_start: start(2), lines: vec![] });
            inside = true;
            continue;
        }
        if l.starts_with(b"diff --git ") {
            inside = false;
        }
        if !inside {
            continue;
        }
        let lines = &mut d.hunks.last_mut().unwrap().lines;
        let kind = match l.first() {
            Some(b'+') => "add",
            Some(b'-') => "remove",
            Some(b'\\') => {
                if let Some(last) = lines.last_mut() {
                    last.no_eol = true;
                }
                continue;
            }
            _ => "context",
        };
        if total == MAX_LINES {
            d.truncated = true;
            break;
        }
        total += 1;
        let mut line = text(l.get(1..).unwrap_or_default());
        if let Some((cut, _)) = line.char_indices().nth(MAX_LINE) {
            line.truncate(cut);
            line.push('…');
        }
        lines.push(Line { kind, text: line, no_eol: false });
    }
    d.hunks.retain(|h| !h.lines.is_empty());
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixture {
        _d: tempfile::TempDir,
        dir: PathBuf,
        /// The repository, in `dir/repo`.
        top: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let d = tempfile::tempdir().unwrap();
            let dir = std::fs::canonicalize(d.path()).unwrap();
            let top = dir.join("repo");
            std::fs::create_dir(&top).unwrap();
            let f = Self { _d: d, dir, top };
            f.git(&["init", "-q", "-b", "main"]);
            // Whatever this machine's own git settings say.
            for kv in [["user.name", "Ana"], ["user.email", "ana@example.com"], ["commit.gpgsign", "false"], ["core.hooksPath", ".git/hooks"], ["core.autocrlf", "false"]] {
                f.git(&["config", kv[0], kv[1]]);
            }
            f
        }
        fn git_in(dir: &Path, args: &[&str]) -> String {
            let o = Command::new("git").arg("-C").arg(dir).args(args).output().unwrap();
            assert!(o.status.success(), "git {args:?}: {}", text(&o.stderr));
            text(&o.stdout)
        }
        fn git(&self, args: &[&str]) -> String {
            Self::git_in(&self.top, args)
        }
        fn write(&self, name: &str, content: impl AsRef<[u8]>) {
            let p = self.top.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, content).unwrap();
        }
        fn first(&self) {
            self.write("a.txt", "one\ntwo\n");
            self.write("b.txt", "bee\n");
            self.git(&["add", "."]);
            self.git(&["commit", "-qm", "first"]);
        }
        fn repo(&self) -> Repo {
            Repo::with_trust(self.top.clone(), self.top.clone(), true).unwrap()
        }
        fn untrusted(&self) -> Repo {
            Repo::with_trust(self.top.clone(), self.top.clone(), false).unwrap()
        }
        #[cfg(unix)]
        fn script(&self, path: &Path, body: &str) {
            use std::os::unix::fs::PermissionsExt;
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    fn row(f: &File) -> String {
        let flags = [(f.untracked, " new"), (f.staged, " staged"), (f.binary, " binary"), (f.large, " large"), (f.kept, " kept"), (f.secret, " secret"), (f.conflict, " conflict")];
        format!("{} {} +{} -{}{}", f.path, f.status, f.added, f.removed, flags.iter().filter(|x| x.0).map(|x| x.1).collect::<String>())
    }
    fn rows(r: &Repo) -> Vec<String> {
        r.status().unwrap().files.iter().map(row).collect()
    }
    fn show(d: &Diff) -> String {
        d.hunks.iter().flat_map(|h| &h.lines).map(|l| format!("{}{}\n", match l.kind { "add" => "+", "remove" => "-", _ => " " }, l.text)).collect()
    }
    fn paths(p: &[&str]) -> Vec<String> {
        p.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn lists_and_diffs_every_kind_of_change() {
        let f = Fixture::new();
        f.first();
        f.write("moved.txt", "a\nlonger\nfile\nto\nrecognise\n");
        f.write("gone.txt", "bye\n");
        f.write("pic.bin", b"\0\x01");
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", "second"]);
        f.write("a.txt", "one\n-- dashes\n@@ -1 +1 @@\n");
        f.git(&["mv", "moved.txt", "sub dir.txt"]);
        std::fs::remove_file(f.top.join("gone.txt")).unwrap();
        f.write("pic.bin", b"\0\x02");
        f.write("new/file.rs", "x\ny");
        f.write(".env", "KEY=1\n");
        f.write("huge.log", vec![b'x'; LARGE as usize + 1]);
        Fixture::git_in(&f.dir, &["init", "-q", "repo/inner"]);
        let r = f.untrusted();
        assert_eq!(rows(&r), [
            ".env added +1 -0 new secret",
            "a.txt modified +2 -1",
            "gone.txt deleted +0 -1",
            "huge.log added +0 -0 new large",
            "new/file.rs added +2 -0 new",
            "pic.bin modified +0 -0 binary",
            "sub dir.txt renamed +0 -0 staged",
        ]);
        let d = r.diff("a.txt").unwrap();
        assert_eq!(show(&d), " one\n-two\n+-- dashes\n+@@ -1 +1 @@\n");
        assert_eq!((d.hunks[0].old_start, d.hunks[0].new_start), (1, 1));
        let d = r.diff("new/file.rs").unwrap();
        assert_eq!(show(&d), "+x\n+y\n");
        assert_eq!(d.hunks[0].lines.iter().map(|l| l.no_eol).collect::<Vec<_>>(), [false, true]);
        assert_eq!(show(&r.diff("gone.txt").unwrap()), "-bye\n");
        assert!(r.diff("pic.bin").unwrap().binary && r.diff("huge.log").unwrap().large);
        assert!(r.diff("sub dir.txt").unwrap().hunks.is_empty(), "only the name changed");
        assert_eq!(r.status().unwrap().files[6].from.as_deref(), Some("moved.txt"));
        for bad in ["../repo/a.txt", "/etc/passwd", "b.txt", ":/a.txt", "*.txt", "--output=x"] {
            assert!(r.diff(bad).is_err(), "{bad}");
        }
        // Long files and lines are cut.
        f.write("a.txt", "y\n".repeat(MAX_LINES + 5));
        let d = r.diff("a.txt").unwrap();
        assert!(d.truncated && d.hunks[0].lines.len() == MAX_LINES);
        f.write("a.txt", "é".repeat(MAX_LINE + 5));
        assert_eq!(r.diff("a.txt").unwrap().hunks[0].lines.last().unwrap().text.chars().count(), MAX_LINE + 1);
    }

    #[test]
    fn odd_file_names_are_listed_diffed_and_committed() {
        let f = Fixture::new();
        f.first();
        let odd = ["with space", "line\nbreak", "tab\there", "añadido 日本.txt", "-leading", "--all", ":(glob)*", "*.txt", "quote\"s"];
        for n in odd {
            f.write(n, "hi\n");
        }
        let r = f.repo();
        let mut want: Vec<String> = odd.iter().map(|n| format!("{n} added +1 -0 new")).collect();
        want.sort();
        assert_eq!(rows(&r), want);
        for n in odd {
            assert_eq!(show(&r.diff(n).unwrap()), "+hi\n", "{n:?}");
        }
        f.write("a.txt", "changed\n");
        // "*.txt" and ":(glob)*" are names here, not patterns.
        r.commit(&paths(&["*.txt", ":(glob)*"]), "two").unwrap();
        assert_eq!(f.git(&["show", "--format=", "--name-only", "-z"]), "*.txt\0:(glob)*\0");
        r.commit(&odd.iter().filter(|n| !n.contains('*')).map(|n| n.to_string()).collect::<Vec<_>>(), "rest").unwrap();
        assert_eq!(rows(&r), ["a.txt modified +1 -2"]);
        f.write("with space", "hi\nmore\n");
        f.write("-leading", "bye\n");
        assert_eq!(show(&r.diff("-leading").unwrap()), "-hi\n+bye\n");
        r.commit(&paths(&["-leading", "with space"]), "tracked now").unwrap();
        assert_eq!(rows(&r), ["a.txt modified +1 -2"]);
        #[cfg(target_os = "linux")]
        {
            // Not UTF-8: shown with a replacement character, committed by its real name.
            std::fs::write(f.top.join(os(b"caf\xe9")), "x\n").unwrap();
            assert_eq!(show(&r.diff("caf\u{fffd}").unwrap()), "+x\n");
            r.commit(&paths(&["caf\u{fffd}"]), "latin").unwrap();
            assert_eq!(rows(&r).len(), 1);
        }
    }

    #[test]
    fn a_partial_commit_leaves_other_staged_files_alone() {
        let f = Fixture::new();
        f.first();
        f.write("a.txt", "staged\n");
        f.write("other new", "n\n");
        f.git(&["add", "a.txt", "other new"]);
        f.write("a.txt", "staged\nand not\n");
        f.write("b.txt", "bee two\n");
        f.write("mine", "m\n");
        let index = f.git(&["ls-files", "-s", "a.txt", "other new"]);
        let id = f.repo().commit(&paths(&["b.txt", "mine"]), "# Título\n\nbody").unwrap();
        assert_eq!(f.git(&["show", "--format=%h|%an|%B", "--name-status"]), format!("{id}|Ana|# Título\n\nbody\n\n\nM\tb.txt\nA\tmine\n"));
        assert_eq!(f.git(&["ls-files", "-s", "a.txt", "other new"]), index);
        assert_eq!(rows(&f.repo()), ["a.txt modified +2 -2 staged", "other new added +1 -0 staged"]);
        // A rename and a deletion take both sides along.
        f.git(&["mv", "b.txt", "c.txt"]);
        std::fs::remove_file(f.top.join("mine")).unwrap();
        f.repo().commit(&paths(&["c.txt", "mine"]), "move").unwrap();
        assert_eq!(f.git(&["ls-tree", "-r", "--name-only", "HEAD"]), "a.txt\nc.txt\n");
        assert_eq!(rows(&f.repo()).len(), 2);
        assert!(f.repo().commit(&paths(&["a.txt"]), "  ").is_err());
        assert!(f.repo().commit(&[], "x").is_err());
        assert!(f.repo().commit(&paths(&["c.txt"]), "x").unwrap_err().to_string().contains("no changes"));
    }

    #[test]
    fn a_file_removed_from_git_but_kept_on_disk_is_committed_as_removed() {
        let f = Fixture::new();
        f.first();
        f.git(&["rm", "-q", "--cached", "b.txt"]);
        f.write(".gitignore", "b.txt\n");
        f.write("a.txt", "x\n");
        f.git(&["add", "a.txt"]);
        let r = f.repo();
        assert_eq!(rows(&r), [".gitignore added +1 -0 new", "a.txt modified +1 -2 staged", "b.txt deleted +0 -1 staged kept"]);
        assert!(r.commit(&paths(&["b.txt", ".gitignore"]), "untrack").unwrap_err().to_string().contains("a.txt is staged"));
        f.git(&["reset", "-q", "a.txt"]);
        r.commit(&paths(&["b.txt", ".gitignore"]), "untrack").unwrap();
        assert_eq!(f.git(&["ls-tree", "-r", "--name-only", "HEAD"]), ".gitignore\na.txt\n");
        assert!(f.top.join("b.txt").exists());
        assert_eq!(rows(&r), ["a.txt modified +1 -2"]);
    }

    #[cfg(unix)]
    #[test]
    fn hooks_run_and_a_failing_one_leaves_everything_as_it_was() {
        let f = Fixture::new();
        f.first();
        let hook = f.top.join(".git/hooks/pre-commit");
        f.script(&hook, "echo 'lint: \x1b[31mbad\x1b[0m line'; git diff --cached --name-only -- '*.txt' >&2; exit 1");
        f.write("new.txt", "n\n");
        f.write("a.txt", "staged\n");
        f.git(&["add", "a.txt"]);
        let before = (f.git(&["status", "--porcelain"]), f.git(&["ls-files", "-s"]));
        let e = f.repo().commit(&paths(&["new.txt"]), "m").unwrap_err().to_string();
        // The hook's own patterns work, and it sees only what is being committed.
        assert_eq!(e, "lint: bad line\nnew.txt");
        assert_eq!((f.git(&["status", "--porcelain"]), f.git(&["ls-files", "-s"])), before);
        // Untrusted, no hook gets to run.
        f.script(&hook, "touch ran");
        let e = f.untrusted().commit(&paths(&["new.txt"]), "m").unwrap_err().to_string();
        assert!(e.contains("Trust it first") && !f.top.join("ran").exists(), "{e}");
        f.repo().commit(&paths(&["new.txt"]), "m").unwrap();
        assert!(f.top.join("ran").exists());
    }

    #[cfg(unix)]
    #[test]
    fn looking_runs_nothing_the_repository_brings() {
        let f = Fixture::new();
        f.first();
        f.write(".gitattributes", "*.txt filter=a=b diff=evil\nb.txt filter=inc\n");
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", "attributes"]);
        let evil = f.dir.join("evil.sh");
        f.script(&evil, &format!("touch {}/ran; cat", f.dir.display()));
        let evil = evil.to_str().unwrap();
        for key in ["core.fsmonitor", "core.pager", "diff.external", "diff.evil.command", "diff.evil.textconv", "filter.a=b.clean", "filter.a=b.process"] {
            f.git(&["config", key, evil]);
        }
        f.git(&["config", "filter.a=b.required", "true"]);
        f.write(".git/more", format!("[filter \"inc\"]\n\tclean = {evil}\n\trequired\n"));
        f.git(&["config", "include.path", "more"]);
        f.script(&f.top.join(".git/hooks/post-index-change"), &format!("touch {}/ran", f.dir.display()));
        std::thread::sleep(Duration::from_millis(1100)); // so the index can't trust the file times
        for n in ["a.txt", "b.txt"] {
            f.write(n, "one\ntwo\nthree\n");
        }
        let _ = std::fs::remove_file(f.dir.join("ran"));
        let r = f.untrusted();
        assert_eq!(rows(&r), ["a.txt modified +1 -0", "b.txt modified +3 -1"]);
        assert_eq!(show(&r.diff("a.txt").unwrap()), " one\n two\n+three\n");
        assert!(!f.dir.join("ran").exists(), "a program from the repository's settings ran");
        let _ = f.repo().status(); // trusted, its filters do run, as in a terminal
        assert!(f.dir.join("ran").exists());
    }

    #[test]
    fn works_before_the_first_commit_detached_and_in_a_linked_worktree() {
        let f = Fixture::new();
        assert!(Repo::open(&f.dir).unwrap().is_none(), "not a repository");
        f.write("a.txt", "one\n");
        f.write("b.txt", "bee\n");
        f.git(&["add", "b.txt"]);
        let r = f.repo();
        let s = r.status().unwrap();
        assert_eq!((s.branch.as_deref(), s.head, s.push), (Some("main"), false, None));
        assert_eq!(rows(&r), ["a.txt added +1 -0 new", "b.txt added +1 -0 staged"]);
        assert_eq!(show(&r.diff("b.txt").unwrap()), "+bee\n");
        r.commit(&paths(&["a.txt"]), "root").unwrap();
        assert_eq!(rows(&r), ["b.txt added +1 -0 staged"]);
        r.commit(&paths(&["b.txt"]), "b").unwrap();

        // A linked worktree: its own files and branch, opened from a folder inside it.
        let wt = f.dir.join("wt");
        f.git(&["worktree", "add", "-q", "-b", "side", wt.to_str().unwrap()]);
        std::fs::create_dir(wt.join("sub")).unwrap();
        std::fs::write(wt.join("sub/new"), "w\n").unwrap();
        let open = Repo::open(&wt.join("sub")).unwrap().unwrap();
        assert_eq!((open.top.clone(), open.trusted), (wt.clone(), false));
        let w = Repo::with_trust(open.top, wt.clone(), true).unwrap();
        assert_eq!((rows(&w), w.status().unwrap().branch.as_deref()), (vec!["sub/new added +1 -0 new".to_string()], Some("side")));
        w.commit(&paths(&["sub/new"]), "in the worktree").unwrap();
        assert_eq!(f.git(&["log", "-1", "--format=%s", "side"]), "in the worktree\n");
        assert!(rows(&r).is_empty());

        f.git(&["checkout", "-q", "--detach"]);
        f.write("a.txt", "two\n");
        let s = r.status().unwrap();
        assert_eq!((s.branch, s.push, rows(&r).len()), (None, None, 1));
        r.commit(&paths(&["a.txt"]), "detached").unwrap();
        assert_eq!(f.git(&["log", "-1", "--format=%s"]), "detached\n");
    }

    #[test]
    fn a_conflicted_file_is_marked_and_not_committed() {
        let f = Fixture::new();
        f.first();
        f.git(&["checkout", "-q", "-b", "side"]);
        f.write("a.txt", "side\n");
        f.write("c.txt", "sea\n");
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", "side"]);
        f.git(&["checkout", "-q", "main"]);
        f.write("a.txt", "main\n");
        f.git(&["commit", "-qam", "main"]);
        assert!(!Command::new("git").arg("-C").arg(&f.top).args(["merge", "side"]).output().unwrap().status.success());
        let files = f.repo().status().unwrap().files;
        assert!(files.len() == 2 && files[0].conflict && !files[1].conflict, "{files:?}");
        assert!(f.repo().commit(&paths(&["a.txt"]), "m").unwrap_err().to_string().contains("merge conflicts"));

        // Resolved, the merge is committed with everything in it.
        f.write("a.txt", "both\n");
        f.git(&["add", "a.txt"]);
        let e = f.repo().commit(&paths(&["a.txt"]), "merged").unwrap_err().to_string();
        assert!(e.contains("c.txt is part of it"), "{e}");
        f.write("a.txt", "both, better\n"); // as it is on disk
        f.repo().commit(&paths(&["a.txt", "c.txt"]), "merged").unwrap();
        assert_eq!(f.git(&["log", "-1", "--format=%s %P"]).split_whitespace().count(), 3, "two parents");
        assert_eq!(f.git(&["show", "HEAD:a.txt"]), "both, better\n");
        assert_eq!(f.git(&["status", "--short"]), "");
    }

    #[test]
    fn pushes_to_the_shown_branch_only() {
        let f = Fixture::new();
        f.first();
        assert_eq!(f.repo().status().unwrap().push, None, "no remote");
        let bare = f.dir.join("bare.git");
        Fixture::git_in(&f.dir, &["init", "-q", "--bare", "-b", "main", "bare.git"]);
        f.git(&["remote", "add", "hub", bare.to_str().unwrap()]);
        f.git(&["tag", "-a", "v1", "-m", "v1"]);
        f.git(&["config", "push.followTags", "true"]);
        let r = f.repo();
        let new = Target { from: "main".into(), remote: "hub".into(), branch: "main".into(), new: true };
        let s = r.status().unwrap();
        assert_eq!((s.push.as_ref(), s.ahead), (Some(&new), None));
        assert!(f.untrusted().push(&new).unwrap_err().to_string().contains("Trust it first"));
        r.push(&new).unwrap();
        assert_eq!(Fixture::git_in(&bare, &["for-each-ref", "--format=%(refname)"]), "refs/heads/main\n", "the branch and no tag");
        let s = r.status().unwrap();
        assert_eq!((s.upstream.as_deref(), s.ahead, s.behind, s.pull_request), (Some("hub/main"), Some(0), 0, false));

        f.write("a.txt", "more\n");
        r.commit(&paths(&["a.txt"]), "more").unwrap();
        let s = r.status().unwrap();
        assert_eq!((s.ahead, s.push.clone()), (Some(1), Some(Target { new: false, ..new.clone() })));
        assert!(r.push(&new).unwrap_err().to_string().contains("changed since"), "the button showed something else");
        r.push(s.push.as_ref().unwrap()).unwrap();
        assert_eq!(r.status().unwrap().ahead, Some(0));

        // Never by force: a rewritten branch is refused, with git's reason.
        f.git(&["commit", "-q", "--amend", "-m", "rewritten"]);
        assert!(r.push(s.push.as_ref().unwrap()).unwrap_err().to_string().contains("rejected"));

        // A new branch goes to the only remote; with two there is nothing to guess.
        f.git(&["checkout", "-q", "-b", "feat/x"]);
        let to = Target { from: "feat/x".into(), remote: "hub".into(), branch: "feat/x".into(), new: true };
        assert_eq!(r.status().unwrap().push.as_ref(), Some(&to));
        f.git(&["tag", "feat/x"]); // a name of its own for git, but not for the branch
        r.push(&to).unwrap();
        f.git(&["branch", "--unset-upstream"]);
        f.git(&["remote", "add", "fork", bare.to_str().unwrap()]);
        let s = r.status().unwrap();
        assert_eq!((s.push, s.remotes), (None, 2));
    }

    #[cfg(unix)]
    #[test]
    fn a_pull_request_starts_from_gh_with_the_address_it_gives() {
        let f = Fixture::new();
        f.first();
        let (bin, r) = (f.dir.join("bin"), f.repo());
        let gh = bin.join("gh");
        f.script(&gh, "[ \"$*\" = 'pr create --web' ] || exit 2\necho 'Warning: 1 uncommitted change' >&2\n$GH_BROWSER \"https://github.com/o/r/compare/main...feat?expand=1&from=$(basename \"$PWD\")\"");
        // Another test starting a program right now can hold the new script open for a moment.
        let open = || loop {
            let r = r.pull_request_with(&gh);
            if !r.as_ref().is_err_and(|e| e.to_string().contains("Text file busy")) {
                break r;
            }
        };
        let path = std::env::join_paths([f.dir.join("none"), bin]).unwrap();
        assert_eq!(on_path("gh", &path), Some(gh.clone()));
        assert_eq!(on_path("gh", f.dir.join("none").as_os_str()), None);
        assert_eq!(open().unwrap(), "https://github.com/o/r/compare/main...feat?expand=1&from=repo");
        f.script(&gh, "echo 'not logged in; run gh auth login' >&2; exit 4");
        assert_eq!(open().unwrap_err().to_string(), "not logged in; run gh auth login");
        let t = Target { from: "main".into(), remote: "hub".into(), branch: "main".into(), new: false };
        assert!(f.untrusted().pull_request(&t).unwrap_err().to_string().contains("Trust it first"));
    }

    #[cfg(unix)]
    #[test]
    fn a_command_past_its_limit_ends_with_everything_it_started() {
        let d = tempfile::tempdir().unwrap();
        let sh = |s: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", s]).current_dir(d.path());
            c
        };
        let e = run(sh("echo started; (sleep 4; touch late) & sleep 30"), vec![], Duration::from_millis(200)).map(|_| ()).unwrap_err().to_string();
        assert!(e.contains("stopped after") && e.contains("started"), "{e}");
        // One left behind that holds the output open doesn't hold up the answer.
        let t = Instant::now();
        assert!(run(sh("sleep 3 & echo done"), vec![], Duration::from_secs(20)).unwrap().stdout == b"done\n");
        assert!(t.elapsed() < Duration::from_secs(2));
        std::thread::sleep(Duration::from_secs(3));
        assert!(!d.path().join("late").exists());
    }

    #[test]
    fn names_that_look_like_credentials() {
        for n in [".env", "app/.env.local", "prod.env", "certs/server.PEM", "id_ed25519", ".npmrc", "secrets.yaml", "config/credentials.json"] {
            assert!(looks_secret(n), "{n}");
        }
        for n in [".env.example", "id_ed25519.pub", "src/secrets.rs", "environment.ts", "keyboard.tsx", "tokens.css"] {
            assert!(!looks_secret(n), "{n}");
        }
    }
}
