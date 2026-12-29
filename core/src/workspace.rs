//! Where tools run (PLAN §3, GAPS 1.3): tools never touch the filesystem or spawn
//! processes except through here. Two backends so far: local, and a container
//! (podman or docker) whose working folder is a bind mount of `root`, so file tools
//! work on the host copy and commands run inside. A third: bubblewrap around local
//! commands (`Sandbox`). SSH comes later.

use anyhow::{Result, anyhow, bail};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

#[derive(Clone)]
pub struct Workspace {
    pub root: PathBuf,
    /// Commands run in this container; `root` is mounted at `guest.path`.
    pub guest: Option<Guest>,
    /// Local commands run inside bubblewrap.
    pub sandbox: Option<Sandbox>,
}

/// bubblewrap around `bash` (PLAN §3): the project folder, a private /tmp and the
/// `writable` folders can be written, everything else is read-only. The home folder is
/// replaced by an empty throwaway one, except the project, developer tools (`TOOLCHAINS`,
/// `DEV_TOOLS`) and `readable`: a model that searches the disk sends what it finds to its provider.
/// The session bus (the OS keyring answers on it) is hidden too.
/// Network is off unless `network`. File tools are checked by `resolve` instead.
/// What would later run outside the sandbox (`locks`) is read-only inside the project too.
#[derive(Clone, Debug, Default)]
pub struct Sandbox {
    pub network: bool,
    pub writable: Vec<PathBuf>,
    /// Shown read-only although it is in the home folder. The home folder itself turns
    /// the hiding off; credentials stay hidden.
    pub readable: Vec<PathBuf>,
    /// Also hidden (an empty tmpfs over each), such as an eval's graders and results. The
    /// project folder stays visible even inside one. Naming the home folder leaves only
    /// the project, `TOOLCHAINS` and `readable`.
    pub hidden: Vec<PathBuf>,
}

/// Credentials (relative to home), hidden even where the folder around them is shown.
const SECRET_DIRS: &[&str] = &[".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".config/gh", ".config/gcloud", ".local/share/keyrings", ".password-store"];
const SECRET_FILES: &[&str] =
    &[".netrc", ".git-credentials", ".config/git/credentials", ".npmrc", ".pypirc", ".pgpass", ".cargo/credentials.toml", ".cargo/credentials", ".m2/settings.xml", ".gradle/gradle.properties"];
/// Shown even when `hidden` names the home folder (relative to home).
const TOOLCHAINS: &[&str] = &[".cargo", ".rustup"];
/// Installed tools, package caches and the git identity (relative to home). Some of these
/// programs keep credentials next to their caches, so only the parts builds read are named.
const DEV_TOOLS: &[&str] = &[
    ".gitconfig", ".config/git", ".local/bin", ".local/lib", "go", ".nvm", ".local/share/fnm", ".local/share/pnpm", ".npm-global", ".volta", ".bun", ".deno", ".pyenv",
    ".local/share/uv/python", ".local/share/uv/tools", ".local/share/mise/installs", ".local/share/mise/shims", ".asdf", ".rbenv", ".sdkman/candidates", ".jdks", ".m2/repository", ".m2/wrapper",
    ".gradle/caches", ".gradle/wrapper", ".pub-cache/bin", ".pub-cache/hosted", ".pub-cache/git", "Android/Sdk",
];

/// The project's own agent setup: settings and hooks here run commands outside the sandbox.
const HARNESS: &[&str] = &[".claude", ".agents", ".telar", ".mcp.json"];

/// Mounts over a writable folder, in order, `true` for read-only: its agent setup, and
/// the parts of its git repository that name programs (git runs those for the user, outside
/// the sandbox). `.git` is mounted on itself because a mount point can't be renamed, so it
/// can't be swapped for a copy with another config. Commits, checkouts and new branches work;
/// what writes .git/config (`git config`, `git remote add`) fails.
// ponytail: only the repository at the top of the folder. One nested deeper keeps its own
// config, and `git status` in the outer one runs what it names once it is staged as a
// submodule: not Telar's own calls (`git::nested`), but one in the user's terminal. Refusing new .git entries everywhere (a seccomp or FUSE layer) would close that.
// `RUNNING` is per process: a second Telar in the same folder can take away a stand-in early.
fn locks(dir: &Path) -> Vec<(bool, PathBuf)> {
    let git = dir.join(".git");
    let mut out = vec![];
    match std::fs::symlink_metadata(&git) {
        Ok(m) if m.is_dir() => {
            out.push((false, git.clone()));
            out.extend(git_locks(&git));
        }
        Ok(m) if m.is_file() => out.push((true, git)),
        _ => {}
    }
    // A linked worktree's main repository: git makes lock files in it for any commit, but
    // what is there stays as it is, except what `worktree_writes` lists.
    if is_git(dir) {
        out.extend(git_locks(dir));
        out.extend(std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_name() != "objects").map(|e| (true, e.path())));
    }
    // A linked worktree's own folder in the main repository, and that one's objects
    // (`worktree_writes`): packed history stays, a commit only adds loose objects.
    if dir.join("commondir").is_file() && dir.join("gitdir").is_file() {
        let _ = std::fs::File::create_new(dir.join("config.worktree")); // harmless when empty
        out.extend(["commondir", "gitdir", "config.worktree"].map(|f| (true, dir.join(f))));
    }
    if dir.ends_with("objects") {
        out.push((true, dir.join("pack")));
    }
    out.extend(HARNESS.iter().map(|f| (true, dir.join(f))));
    // For a link, what it points to: bwrap can't mount over the link itself.
    out.into_iter().filter_map(|(ro, p)| Some((ro, std::fs::canonicalize(p).ok()?))).collect()
}

fn is_git(dir: &Path) -> bool {
    dir.join("HEAD").is_file() && dir.join("objects").is_dir()
}

fn git_locks(git: &Path) -> Vec<(bool, PathBuf)> {
    if let Ok(config) = std::fs::read_to_string(git.join("config")) {
        // Both are harmless when empty, and then there is something to mount over.
        let _ = std::fs::create_dir(git.join("hooks"));
        if config.to_ascii_lowercase().contains("worktreeconfig") {
            let _ = std::fs::File::create_new(git.join("config.worktree"));
        }
    }
    ["config", "config.worktree", "hooks", "worktrees"].map(|f| (true, git.join(f))).to_vec()
}

/// The sandboxed commands running in one project now.
struct Running {
    count: usize,
    stand_ins: Vec<PathBuf>,
    /// Worked out when none was running, so none can swap a path for a link in between.
    locks: Vec<(bool, PathBuf)>,
}

static RUNNING: Mutex<std::collections::BTreeMap<PathBuf, Running>> = Mutex::new(std::collections::BTreeMap::new());

/// Kept while a sandboxed command runs. A mount needs something to cover, so each missing
/// `HARNESS` entry gets an empty folder (git doesn't see those), removed after the last
/// command. What can't be covered that way is undone when the command ends.
#[must_use]
pub struct Hold {
    root: PathBuf,
    locks: Vec<(bool, PathBuf)>,
    no_git: bool,
    /// Git folders without a `commondir` file: only a linked worktree's folder has one, and
    /// elsewhere it points git at another config.
    plain: Vec<PathBuf>,
}

impl Hold {
    fn new(sb: &Sandbox, root: &Path) -> Self {
        let mut all = RUNNING.lock().unwrap();
        let r = all.entry(root.into()).or_insert_with(|| {
            let stand_ins = HARNESS.iter().map(|f| root.join(f)).filter(|p| std::fs::create_dir(p).is_ok()).collect();
            Running { count: 0, stand_ins, locks: sb.writable.iter().map(|w| w.as_path()).chain([root]).flat_map(locks).collect() }
        });
        r.count += 1;
        let git = root.join(".git");
        let no_git = std::fs::symlink_metadata(&git).is_err();
        let plain = [git].into_iter().chain(sb.writable.iter().filter(|w| is_git(w)).cloned()).filter(|g| std::fs::symlink_metadata(g.join("commondir")).is_err()).collect();
        Self { root: root.into(), locks: r.locks.clone(), no_git, plain }
    }

    /// Cleans up after the command, once; says what it undid. Another command may still be
    /// running and swap folders for links, so nothing here follows one.
    fn release(&mut self) -> Vec<String> {
        let mut undone = vec![];
        if self.root.as_os_str().is_empty() {
            return undone;
        }
        let root = std::mem::take(&mut self.root);
        let git = root.join(".git");
        if self.plain.iter().filter(|g| remove_in(g, &g.join("commondir")).is_ok()).count() > 0 {
            undone.push(".git/commondir".into());
        }
        if self.no_git {
            match std::fs::symlink_metadata(&git) {
                Ok(m) if m.is_dir() => undone.extend(defuse(&root, &git)),
                Ok(_) if remove_in(&root, &git).is_ok() => undone.push(".git (a link to another folder)".into()),
                _ => {}
            }
        }
        let mut all = RUNNING.lock().unwrap();
        if let Some(r) = all.get_mut(&root) {
            r.count -= 1;
            if r.count == 0 {
                for p in &all.remove(&root).unwrap().stand_ins {
                    let _ = std::fs::remove_dir(p); // fails, rightly, if someone put a file there meanwhile
                }
            }
        }
        undone
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.release();
    }
}

/// A repository a sandboxed command made (`git init` is fine) keeps only settings that can't
/// name a program, and no hooks. Returns what was removed.
fn defuse(root: &Path, git_dir: &Path) -> Vec<String> {
    let mut out = vec![];
    let safe = regex::Regex::new(r"^(core\.(repositoryformatversion|filemode|bare|logallrefupdates|ignorecase|precomposeunicode|symlinks|autocrlf|eol)|extensions\.(objectformat|refstorage)|init\.defaultbranch|user\.[a-z]+|branch\..*\.(remote|merge|rebase)|remote\..*\.(url|fetch))$").unwrap();
    let config = git_dir.join("config");
    if config.is_symlink() {
        let _ = remove_in(root, &config);
        out.push(".git/config (a link)".into());
    }
    let mut text = vec![];
    let whole = open_in(root, &config, false).and_then(|f| f.take(CONFIG_MAX).read_to_end(&mut text)).is_ok_and(|n| (n as u64) < CONFIG_MAX);
    let (was, mut kept) = (out.len(), String::new());
    match config_entries(&text).filter(|_| whole) {
        None if config.exists() => out.push(".git/config (not readable)".into()),
        entries => {
            for (k, v) in entries.unwrap_or_default() {
                if !safe.is_match(&k) {
                    out.push(format!("{k} in .git/config"));
                    continue;
                }
                let (section, name) = k.rsplit_once('.').unwrap();
                let q = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
                let section = section.split_once('.').map_or(section.to_string(), |(s, sub)| format!("{s} \"{}\"", q(sub)));
                kept.push_str(&format!("[{section}]\n\t{name} = \"{}\"\n", q(&v).replace('\n', "\\n")));
            }
        }
    }
    if out.len() > was {
        let _ = open_in(root, &config, true).and_then(|mut f| f.write_all(kept.as_bytes()));
    }
    let hooks = git_dir.join("hooks");
    if hooks.is_symlink() && remove_in(root, &hooks).is_ok() {
        out.push(".git/hooks (a link)".into());
    }
    for e in std::fs::read_dir(&hooks).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".sample") && remove_in(root, &e.path()).is_ok() {
            out.push(format!(".git/hooks/{name}"));
        }
    }
    out
}

/// More than a pipe holds could block `config_entries`.
const CONFIG_MAX: u64 = 64 << 10;

/// The settings in the text of a git config file, read by git itself, without includes. None
/// if git can't read it.
fn config_entries(text: &[u8]) -> Option<Vec<(String, String)>> {
    let run = || -> io::Result<std::process::Output> {
        let pipe = std::process::Stdio::piped;
        let mut c = git(Path::new("/")).args(["config", "--file", "-", "--list", "-z"]).stdin(pipe()).stdout(pipe()).stderr(std::process::Stdio::null()).spawn()?;
        c.stdin.take().unwrap().write_all(text)?;
        c.wait_with_output()
    };
    let out = String::from_utf8(run().ok().filter(|o| o.status.success())?.stdout).ok()?;
    let entries = out.split('\0').filter(|e| !e.is_empty()).map(|e| e.split_once('\n').unwrap_or((e, "true"))).map(|(k, v)| (k.into(), v.into())).collect();
    Some(entries)
}

/// `git -C dir` for Telar's own calls: they run outside the sandbox, also in folders the user
/// has not trusted, so the repository's file monitor and hooks (programs it names) stay off.
pub fn git(dir: &Path) -> std::process::Command {
    let mut c = std::process::Command::new("git");
    c.arg("-C").arg(dir).args(["-c", "core.fsmonitor=false", "-c", "core.hooksPath=/dev/null"]);
    c
}

/// A program the user chose (an MCP server, another agent), started in a project. npx takes a
/// package from the `node_modules` there, or from the registry its `.npmrc` names, before any
/// other, and `python -m` a module from the folder itself. The project may be a stranger's.
// ponytail: only these two launchers. bunx and pnpm look in the folder as well; add them here
// when servers are commonly started that way.
pub fn own_program(program: &str, args: &[String], dir: &Path) -> std::process::Command {
    let mut c = std::process::Command::new(program);
    let name = Path::new(program).file_stem().unwrap_or_default().to_string_lossy();
    if name == "npx" {
        c.arg("--prefix").arg(crate::session::home());
    } else if name.starts_with("python") && args.first().is_some_and(|a| a == "-m") {
        c.env("PYTHONSAFEPATH", "1");
    }
    c.args(args).current_dir(dir);
    c
}

impl Sandbox {
    fn command(&self, root: &Path, command: &str, hold: &Hold) -> std::process::Command {
        let home = crate::session::home();
        let home = std::fs::canonicalize(&home).unwrap_or(home);
        self.command_in(&home, root, command, hold)
    }

    fn command_in(&self, home: &Path, root: &Path, command: &str, hold: &Hold) -> std::process::Command {
        let mut c = std::process::Command::new("bwrap");
        // A pid namespace: killing bwrap (the timeout kills our process group) ends everything inside.
        c.args(["--die-with-parent", "--unshare-pid", "--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp"]);
        if !self.network {
            c.arg("--unshare-net");
        }
        if let Some(run) = std::env::var_os("XDG_RUNTIME_DIR").filter(|r| Path::new(r).is_dir()) {
            c.arg("--tmpfs").arg(run);
        }
        let binds: Vec<&Path> = self.writable.iter().map(|w| w.as_path()).filter(|w| w.exists()).chain([root]).collect();
        // Later mounts cover earlier ones, so a hidden folder around something shown goes
        // before it, and one inside something shown goes after it.
        let only_toolchains = self.hidden.iter().any(|h| h == home);
        let mut shown: Vec<PathBuf> = TOOLCHAINS.iter().chain(DEV_TOOLS.iter().filter(|_| !only_toolchains)).map(|t| home.join(t)).collect();
        // What contains the home folder is visible already; mounting it again would undo the hiding.
        shown.extend(self.readable.iter().filter(|r| !home.starts_with(r) || r.as_path() == home).cloned());
        shown.retain(|s| s.exists());
        let around = |h: &Path| binds.iter().any(|b| b.starts_with(h)) || shown.iter().any(|s| s != h && s.starts_with(h));
        let (outer, inner): (Vec<&PathBuf>, Vec<&PathBuf>) = self.hidden.iter().filter(|h| h.is_dir() && h.as_path() != home).partition(|h| around(h));
        for h in outer {
            c.arg("--tmpfs").arg(h);
        }
        // A project that is (or contains) the home folder is shown as asked, minus the credentials.
        let hide_home = home.is_dir() && !binds.iter().any(|b| home.starts_with(b));
        // Writable but thrown away after each command, like /tmp: Flutter, Go and others stop
        // if they can't write settings or caches there. The model is told (`env_note`).
        if hide_home {
            c.arg("--tmpfs").arg(home);
        }
        for s in &shown {
            c.arg("--ro-bind").arg(s).arg(s);
        }
        for b in &binds {
            c.arg("--bind").arg(b).arg(b);
        }
        for (ro, p) in &hold.locks {
            if p.exists() && binds.iter().any(|b| p.starts_with(b) && b != p) && !binds.contains(&p.as_path()) {
                c.arg(if *ro { "--ro-bind" } else { "--bind" }).arg(p).arg(p);
                // A writable folder inside stays writable.
                for b in binds.iter().filter(|b| b.starts_with(p)) {
                    c.arg("--bind").arg(b).arg(b);
                }
            }
        }
        let visible = |p: &Path| !hide_home || !p.starts_with(home) || binds.iter().any(|b| p.starts_with(b)) || shown.iter().any(|s| p.starts_with(s));
        for h in inner.into_iter().filter(|h| visible(h)) {
            c.arg("--tmpfs").arg(h);
        }
        let asked_for = |p: &Path| binds.iter().any(|b| b.starts_with(p));
        for d in SECRET_DIRS.iter().map(|d| home.join(d)).filter(|d| d.is_dir() && visible(d) && !asked_for(d)) {
            c.arg("--tmpfs").arg(d);
        }
        for f in SECRET_FILES.iter().map(|f| home.join(f)).filter(|f| f.is_file() && visible(f) && !asked_for(f)) {
            // Reads as empty; with --ro-bind, opening it would fail and so could the tool.
            c.arg("--dev-bind").arg("/dev/null").arg(f);
        }
        c.arg("--chdir").arg(root).args(["--", "bash", "-c", command]);
        c
    }
}

/// What git needs to read outside `root`: the repository around a subfolder, and the main
/// repository of a linked worktree. A `.git` file counts only if the repository it names
/// points back at it, so a planted one can't get another folder shown.
fn git_folders(home: &Path, root: &Path) -> Vec<PathBuf> {
    let mut out = vec![];
    for dir in root.ancestors().take_while(|d| !home.starts_with(d)) {
        let dot = dir.join(".git");
        let common = if dot.is_dir() {
            None
        } else if let Some((_, common)) = worktree_repo(&dot) {
            Some(common)
        } else {
            continue; // no repository here, or a submodule: its data is in the one above
        };
        out.extend((dir != root).then(|| dir.to_path_buf()));
        out.extend(common);
        break;
    }
    out
}

/// A linked worktree's own git folder and the main repository's, from its `.git` file.
fn worktree_repo(dot: &Path) -> Option<(PathBuf, PathBuf)> {
    let text = std::fs::read_to_string(dot).ok()?;
    let gitdir = dot.parent()?.join(text.trim().strip_prefix("gitdir:")?.trim());
    let back = std::fs::read_to_string(gitdir.join("gitdir")).ok()?;
    let same = std::fs::canonicalize(gitdir.join(back.trim())).ok()? == std::fs::canonicalize(dot).ok()?;
    let common = std::fs::read_to_string(gitdir.join("commondir")).ok()?;
    let common = std::fs::canonicalize(gitdir.join(common.trim())).ok().filter(|c| same && c.join("objects").is_dir())?;
    Some((std::fs::canonicalize(gitdir).ok()?, common))
}

/// What commits in one of Telar's worktrees write outside it: lock files and the worktree's
/// own folder in the main repository, new objects, and the branches Telar makes (`telar/<id>`). The user's
/// branches, tags and settings stay read-only, so in a worktree on any other branch, or for a
/// new branch without that prefix, git says it can't write.
fn worktree_writes(root: &Path) -> Vec<PathBuf> {
    let Some((own, common)) = worktree_repo(&root.join(".git")) else { return vec![] };
    if !std::fs::read_to_string(own.join("HEAD")).is_ok_and(|h| h.starts_with("ref: refs/heads/telar/")) {
        return vec![];
    }
    let branches = ["refs/heads/telar", "logs/refs/heads/telar"].map(|d| common.join(d));
    for d in &branches {
        let _ = std::fs::create_dir_all(d); // git drops the first when it packs its refs
    }
    [common.clone(), own, common.join("objects")].into_iter().chain(branches).filter(|d| std::fs::canonicalize(d).is_ok_and(|real| real == *d)).collect()
}

/// Whether bubblewrap can start here, and why not. Checked once per process. Ubuntu
/// 24.04 and later block the unprivileged user namespaces it needs through AppArmor
/// unless bwrap has a profile; the error says what to do.
pub fn sandbox_ready() -> Result<()> {
    static READY: std::sync::OnceLock<std::result::Result<(), String>> = std::sync::OnceLock::new();
    READY
        .get_or_init(|| {
            let out = std::process::Command::new("bwrap").args(["--ro-bind", "/", "/", "--unshare-net", "--unshare-pid", "--", "true"]).stdin(std::process::Stdio::null()).output();
            match out {
                Err(_) => Err("bubblewrap isn't installed (the package is usually called bubblewrap)".into()),
                Ok(o) if o.status.success() => Ok(()),
                Ok(o) => Err(sandbox_error(&String::from_utf8_lossy(&o.stderr), std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns").ok().as_deref())),
            }
        })
        .clone()
        .map_err(|e| anyhow!("the sandbox can't start: {e}"))
}

fn sandbox_error(stderr: &str, apparmor: Option<&str>) -> String {
    let first = stderr.lines().next().unwrap_or("").trim();
    if apparmor.is_some_and(|v| v.trim() == "1") {
        format!("AppArmor blocks unprivileged user namespaces (kernel.apparmor_restrict_unprivileged_userns = 1), so bwrap fails with \"{first}\". Give bwrap an AppArmor profile that allows userns (Ubuntu ships one as /etc/apparmor.d/bwrap-userns-restrict in apparmor 4.1), or turn the sandbox off")
    } else {
        format!("bwrap failed: {first}")
    }
}

#[derive(Clone)]
pub struct Guest {
    /// `podman` or `docker`.
    pub cli: String,
    pub id: String,
    /// Where `root` appears inside the container, e.g. /app.
    pub path: PathBuf,
}

/// The container CLI: $TELAR_CONTAINER_CLI, else podman, else docker.
pub fn container_cli() -> Option<String> {
    if let Ok(c) = std::env::var("TELAR_CONTAINER_CLI") {
        return Some(c);
    }
    let path = std::env::var_os("PATH")?;
    ["podman", "docker"].into_iter().find(|b| std::env::split_paths(&path).any(|d| d.join(b).is_file())).map(String::from)
}

pub struct ExecOut {
    pub code: Option<i32>,
    pub output: String,
    pub timed_out: bool,
}

/// Each end of a command's output that is kept in memory.
const KEEP: usize = 4 << 20;

/// The first and last `KEEP` bytes of a command's output: `yes` must not fill the memory.
#[derive(Default)]
struct Capture {
    head: Vec<u8>,
    tail: std::collections::VecDeque<u8>,
    dropped: usize,
}

impl Capture {
    fn push(&mut self, b: &[u8]) {
        let (head, rest) = b.split_at(b.len().min(KEEP - self.head.len()));
        self.head.extend(head);
        self.tail.extend(rest);
        let over = self.tail.len().saturating_sub(KEEP);
        self.tail.drain(..over);
        self.dropped += over;
    }

    fn text(mut self) -> String {
        if self.dropped > 0 {
            self.head.extend(format!("\n… {} bytes of output not kept …\n", self.dropped).bytes());
        }
        self.head.extend(self.tail);
        String::from_utf8_lossy(&self.head).into_owned()
    }
}

/// Kills the process group that `pid` leads.
pub fn kill_group(pid: u32) {
    signal_group(pid, true);
}

/// Kills a process group, or asks it to end. By system call and not with the `kill` program:
/// the one of procps in Ubuntu 24.04 takes `-1234` for `-1`, which is everything the user runs.
pub(crate) fn signal_group(pid: u32, kill: bool) {
    #[cfg(unix)]
    if let Some(pid) = i32::try_from(pid).ok().filter(|p| *p > 1).and_then(rustix::process::Pid::from_raw) {
        use rustix::process::{Signal, kill_process_group};
        let _ = kill_process_group(pid, if kill { Signal::KILL } else { Signal::TERM });
    }
    #[cfg(not(unix))]
    let _ = (pid, kill);
}

/// Waits until this process is told to end (Ctrl+C, `kill`, a closed terminal) and returns the
/// exit code for it. Commands lead process groups of their own, which a terminal's Ctrl+C
/// doesn't reach: without someone waiting here to drop what runs, they would run on alone.
pub async fn interrupted() -> i32 {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let on = |kind: SignalKind| async move {
            // Looked at first: listening for a signal turns ignoring it off.
            if ignored(kind.as_raw_value()) {
                return std::future::pending().await;
            }
            match signal(kind) {
                Ok(mut s) => s.recv().await,
                Err(_) => std::future::pending().await,
            }
        };
        tokio::select! {
            _ = on(SignalKind::interrupt()) => 130,
            _ = on(SignalKind::terminate()) => 143,
            _ = on(SignalKind::hangup()) => 129,
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
        130
    }
}

/// Whether the process was started with this signal ignored, as `nohup` does with SIGHUP and
/// a script's `&` with SIGINT.
// ponytail: Linux only; elsewhere such a run ends with its terminal.
#[cfg(unix)]
fn ignored(signal: i32) -> bool {
    static AT_START: std::sync::LazyLock<u64> = std::sync::LazyLock::new(|| {
        let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
        status.lines().find_map(|l| l.strip_prefix("SigIgn:")).and_then(|m| u64::from_str_radix(m.trim(), 16).ok()).unwrap_or(0)
    });
    *AT_START >> (signal - 1) & 1 == 1
}

/// Kills the process group when dropped, so a cancelled command doesn't run on.
struct Group(Option<u32>);

impl Drop for Group {
    fn drop(&mut self) {
        if let Some(pid) = self.0 {
            kill_group(pid);
        }
    }
}

/// Opens the folder holding `path` one step at a time from `root`, following no link, and
/// returns it with the file's name. `resolve` has checked the path already, but a command in
/// the background can put a link there between that check and the write.
#[cfg(unix)]
fn parent_in(root: &Path, path: &Path, create: bool) -> io::Result<(std::os::fd::OwnedFd, std::ffi::OsString)> {
    use rustix::fs::{Mode, OFlags, mkdirat, open, openat};
    let bad = || io::Error::new(io::ErrorKind::InvalidInput, "not a file in the project");
    let rel = path.strip_prefix(root).map_err(|_| bad())?;
    let name = rel.file_name().ok_or_else(bad)?.to_owned();
    let flags = OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
    let mut dir = open(root, flags, Mode::empty())?;
    for c in rel.parent().into_iter().flat_map(|p| p.components()) {
        let Component::Normal(c) = c else { return Err(bad()) };
        dir = match openat(&dir, c, flags, Mode::empty()) {
            Err(rustix::io::Errno::NOENT) if create => {
                match mkdirat(&dir, c, Mode::from_raw_mode(0o777)) {
                    Err(e) if e != rustix::io::Errno::EXIST => return Err(e.into()),
                    _ => openat(&dir, c, flags, Mode::empty())?,
                }
            }
            r => r?,
        };
    }
    Ok((dir, name))
}

/// A regular file inside `root` (as `resolve` returns it), opened without following links.
fn open_in(root: &Path, path: &Path, write: bool) -> io::Result<std::fs::File> {
    #[cfg(unix)]
    let f: std::fs::File = {
        use rustix::fs::{Mode, OFlags, openat};
        let (dir, name) = parent_in(root, path, write)?;
        let how = if write { OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC } else { OFlags::RDONLY };
        // NONBLOCK: opening a named pipe would wait for its other end.
        openat(&dir, &name, how | OFlags::NOFOLLOW | OFlags::NONBLOCK | OFlags::CLOEXEC, Mode::from_raw_mode(0o666))?.into()
    };
    #[cfg(not(unix))]
    let f = {
        let _ = root;
        if let (true, Some(d)) = (write, path.parent()) {
            std::fs::create_dir_all(d)?;
        }
        std::fs::OpenOptions::new().read(!write).write(write).create(write).truncate(write).open(path)?
    };
    if !f.metadata()?.is_file() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a regular file"));
    }
    Ok(f)
}

/// Deletes a file inside `root` (or a link itself), following no link on the way.
fn remove_in(root: &Path, path: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        let (dir, name) = parent_in(root, path, false)?;
        Ok(rustix::fs::unlinkat(&dir, &name, rustix::fs::AtFlags::empty())?)
    }
    #[cfg(not(unix))]
    {
        let _ = root;
        std::fs::remove_file(path)
    }
}

/// The most of a prompt file that is read; more would crowd out the conversation.
const PROMPT_FILE_MAX: u64 = 256 << 10;

/// The text of a prompt file in the project (AGENTS.md, a skill, a command, ...). It goes to
/// the model's provider, and the repository may not be trusted, so a link that leaves the
/// project is refused: AGENTS.md -> /proc/self/environ would send the user's keys.
pub fn project_text(root: &Path, file: &Path) -> Option<String> {
    let real = std::fs::canonicalize(file).ok()?;
    let read = || -> Result<String> {
        let root = std::fs::canonicalize(root)?;
        if !real.starts_with(&root) {
            bail!("it is a link to a file outside the project");
        }
        if real.file_name() != file.file_name() && crate::git::looks_secret(&real.to_string_lossy()) {
            bail!("it is a link to a file that usually holds secrets");
        }
        let mut text = String::new();
        open_in(&root, &real, false)?.take(PROMPT_FILE_MAX + 1).read_to_string(&mut text)?;
        if text.len() as u64 > PROMPT_FILE_MAX {
            bail!("it is larger than {} KB", PROMPT_FILE_MAX >> 10);
        }
        Ok(text)
    };
    read().inspect_err(|e| eprintln!("telar: skipped {}: {e:#}", file.display())).ok()
}

/// Names that look like credentials are dropped from subprocess environments.
pub fn secret(name: &str) -> bool {
    let n = name.to_ascii_uppercase();
    // git's own names for who wrote a commit, not "auth".
    if n.starts_with("GIT_AUTHOR_") {
        return false;
    }
    ["KEY", "TOKEN", "SECRET", "PASSWORD", "PASSWD", "CREDENTIAL", "AUTH"].iter().any(|s| n.contains(s))
        || ["OPENROUTER_", "ANTHROPIC_", "OPENAI_", "CF_", "CLOUDFLARE_", "AWS_", "GITHUB_", "GH_"].iter().any(|p| n.starts_with(p))
}

impl Workspace {
    /// Up to `cap` project files, relative to the root and sorted, for the app's @ menu.
    /// Leaves out what .gitignore lists (in a folder without git too) and hidden files.
    // ponytail: past `cap` it lists what the walk reaches first, so a very large project misses
    // some; search the disk for the typed text instead when that gets in the way.
    pub fn files(&self, cap: usize) -> Vec<String> {
        let walk = ignore::WalkBuilder::new(&self.root).require_git(false).build();
        let mut out: Vec<String> = walk.filter_map(|e| e.ok()).filter(|e| e.file_type().is_some_and(|t| t.is_file())).take(cap).map(|e| self.rel(e.path())).collect();
        out.sort();
        out
    }

    pub fn new(root: impl Into<PathBuf>) -> Result<Self> {
        let root = std::fs::canonicalize(root.into())?;
        Ok(Self { root, guest: None, sandbox: None })
    }

    /// Runs commands in `sb` from here on. What git needs is worked out now, before the
    /// agent can change the project's `.git`.
    pub fn set_sandbox(&mut self, mut sb: Sandbox) -> Result<()> {
        sandbox_ready()?;
        let home = crate::session::home();
        let home = std::fs::canonicalize(&home).unwrap_or(home);
        if !sb.hidden.contains(&home) {
            sb.readable.extend(git_folders(&home, &self.root));
            sb.writable.extend(worktree_writes(&self.root));
        }
        self.sandbox = Some(sb);
        Ok(())
    }

    /// The project root as the model sees it: the container path when there is one.
    pub fn shown(&self) -> &Path {
        self.guest.as_ref().map(|g| g.path.as_path()).unwrap_or(&self.root)
    }

    /// A model-supplied path made absolute, without `.` and `..`; links are not followed.
    fn absolute(&self, p: &str) -> PathBuf {
        let raw = Path::new(p);
        // Container paths the model learned from the task or from commands map to the mount.
        let raw = match self.guest.as_ref().and_then(|g| raw.strip_prefix(&g.path).ok()) {
            Some(rest) => self.root.join(rest),
            None => raw.to_path_buf(),
        };
        let joined = if raw.is_absolute() { raw } else { self.root.join(raw) };
        let mut clean = PathBuf::new();
        for c in joined.components() {
            match c {
                Component::ParentDir => {
                    clean.pop();
                }
                Component::CurDir => {}
                c => clean.push(c),
            }
        }
        clean
    }

    /// Resolves a model-supplied path inside the workspace. Rejects `..` escapes and
    /// symlinks that point outside, by canonicalising the longest existing prefix. A link to
    /// nothing counts as existing, and is refused: writing to it would create its target.
    pub fn resolve(&self, p: &str) -> Result<PathBuf> {
        let clean = self.absolute(p);
        let mut existing = clean.as_path();
        while std::fs::symlink_metadata(existing).is_err() {
            existing = existing.parent().ok_or_else(|| anyhow!("bad path {p:?}"))?;
        }
        let mut real = std::fs::canonicalize(existing).map_err(|e| anyhow!("{p:?} can't be used: {} is a link that leads nowhere ({e})", self.rel(existing)))?;
        let rest = clean.strip_prefix(existing).unwrap_or(Path::new(""));
        if !rest.as_os_str().is_empty() {
            real.push(rest); // pushing "" would add a trailing slash
        }
        if !real.starts_with(&self.root) {
            bail!("{p:?} is outside the workspace ({})", self.shown().display());
        }
        Ok(real)
    }

    /// How permission rules see a path: relative to the project with links resolved, so no
    /// spelling dodges a rule, then the other names a deny or ask rule may use for the same
    /// file (as given, through its links, absolute). Outside the project: as given.
    pub fn spellings(&self, p: &str) -> (String, Vec<String>) {
        match self.resolve(p) {
            Ok(real) if !p.is_empty() => {
                let rel = Some(self.rel(&real)).filter(|r| !r.is_empty()).unwrap_or_else(|| ".".into());
                (rel, vec![p.into(), self.rel(&self.absolute(p)), real.display().to_string()])
            }
            _ => (p.into(), vec![]),
        }
    }

    /// A path as hooks see it: absolute, and like `spellings` with links resolved.
    pub fn hook_path(&self, p: &str) -> String {
        self.resolve(p).unwrap_or_else(|_| self.root.join(p)).display().to_string()
    }

    /// Reads a file `resolve` returned.
    pub fn load(&self, path: &Path) -> io::Result<Vec<u8>> {
        let mut out = vec![];
        open_in(&self.root, path, false)?.read_to_end(&mut out)?;
        Ok(out)
    }

    /// Writes a file `resolve` returned, with the folders it needs.
    pub fn save(&self, path: &Path, content: &[u8]) -> io::Result<()> {
        open_in(&self.root, path, true)?.write_all(content)
    }

    /// Deletes a file `resolve` returned.
    pub fn remove(&self, path: &Path) -> io::Result<()> {
        remove_in(&self.root, path)
    }

    pub fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).unwrap_or(p).display().to_string()
    }

    /// Runs `bash -c` in the workspace root with a scrubbed environment, in its own
    /// process group so a timeout kills the whole tree. In a container, `timeout` inside
    /// it does that job, since killing the CLI client leaves the command running.
    /// The `Hold` must live as long as the command.
    fn bash(&self, command: &str, timeout: Option<Duration>) -> (std::process::Command, Option<Hold>) {
        let hold = self.sandbox.as_ref().filter(|_| self.guest.is_none()).map(|sb| Hold::new(sb, &self.root));
        let mut cmd = match &self.guest {
            None if hold.is_some() => self.sandbox.as_ref().unwrap().command(&self.root, command, hold.as_ref().unwrap()),
            None => {
                let mut c = std::process::Command::new("bash");
                c.arg("-c").arg(command);
                c
            }
            Some(g) => {
                let mut c = std::process::Command::new(&g.cli);
                c.arg("exec").arg("-w").arg(&g.path).arg(&g.id);
                if let Some(t) = timeout {
                    c.args(["timeout", "-k", "5", &t.as_secs().max(1).to_string()]);
                }
                c.args(["bash", "-c", command]);
                c
            }
        };
        cmd.current_dir(&self.root).stdin(std::process::Stdio::null());
        cmd.env_clear().envs(std::env::vars().filter(|(k, _)| !secret(k)));
        // It turns the app into the command line (the packages' `telar`), which is not for an
        // app that the agent starts, such as Telar itself while it is worked on.
        cmd.env_remove("TELAR_CLI");
        cmd.env("TELAR", "1").env("GIT_TERMINAL_PROMPT", "0").env("PAGER", "cat");
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut cmd, 0);
        (cmd, hold)
    }

    /// `bash -c command` as the tools run it (sandbox, container, scrubbed environment),
    /// for callers that need their own pipes. stdin is null until the caller sets it. Keep the
    /// `Hold` until the command has ended.
    pub fn command(&self, command: &str) -> (std::process::Command, Option<Hold>) {
        self.bash(command, None)
    }

    /// Starts `bash -c` in the background with stdout and stderr going to `log`.
    pub fn spawn(&self, command: &str, log: &Path) -> Result<(std::process::Child, Option<Hold>)> {
        let f = std::fs::File::create(log)?;
        // ponytail: in a container, stopping a background command kills only the CLI
        // client; the command itself ends when the container is removed.
        let (mut cmd, hold) = self.bash(command, None);
        Ok((cmd.stdout(f.try_clone()?).stderr(f).spawn()?, hold))
    }

    /// Runs a command until it and everything it started that still holds its output have
    /// ended, or `timeout`. On timeout, and when the future is dropped (the user pressed
    /// Stop), the whole process group is killed.
    pub async fn exec(&self, command: &str, timeout: Duration) -> Result<ExecOut> {
        let (cmd, mut hold) = self.bash(command, Some(timeout));
        let mut cmd = tokio::process::Command::from(cmd);
        // stdout and stderr interleave into one pipe, the way a terminal shows them.
        let (mut r, w) = io::pipe()?;
        cmd.stdout(w.try_clone()?).stderr(w).kill_on_drop(true);
        let mut child = cmd.spawn()?;
        drop(cmd); // closes our copies of the write end, so the read hits EOF when the child exits
        let mut group = Group(child.id());
        // A plain thread: a process that left the group can hold the pipe forever, and the
        // runtime waits for its own blocking threads at exit.
        let (tx, mut rx) = tokio::sync::mpsc::channel::<Vec<u8>>(16);
        std::thread::spawn(move || {
            let mut buf = vec![0; 64 << 10];
            loop {
                match r.read(&mut buf) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    Ok(n) if n > 0 && tx.blocking_send(buf[..n].to_vec()).is_ok() => {}
                    _ => break,
                }
            }
        });
        let (mut out, mut status) = (Capture::default(), None);
        let run = async {
            tokio::join!(async { status = child.wait().await.ok() }, async {
                while let Some(b) = rx.recv().await {
                    out.push(&b);
                }
            })
        };
        let timed_out = tokio::time::timeout(timeout, run).await.is_err();
        if timed_out {
            drop(group);
            let _ = child.wait().await;
            // What was printed just before the end is still on its way.
            let _ = tokio::time::timeout(Duration::from_millis(500), async {
                while let Some(b) = rx.recv().await {
                    out.push(&b);
                }
            })
            .await;
        } else {
            group.0 = None;
        }
        let mut output = out.text();
        let undone = hold.as_mut().map(Hold::release).unwrap_or_default();
        if !undone.is_empty() {
            output.push_str(&format!("\n[sandbox: removed {}, which would run or load programs outside the sandbox]\n", undone.join(", ")));
        }
        Ok(ExecOut { code: status.and_then(|s| s.code()), output, timed_out })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_files_follow_gitignore_and_the_cap() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("src")).unwrap();
        for (f, text) in [(".gitignore", "out.txt\n"), ("out.txt", ""), ("b.md", ""), ("src/a.rs", ""), (".env", "")] {
            std::fs::write(d.path().join(f), text).unwrap();
        }
        let ws = Workspace::new(d.path()).unwrap();
        assert_eq!(ws.files(10), ["b.md", "src/a.rs"]);
        assert_eq!(ws.files(1).len(), 1);
    }

    #[tokio::test]
    async fn the_sandbox_writes_only_the_project_and_has_no_network() {
        if sandbox_ready().is_err() {
            eprintln!("skipped: {:#}", sandbox_ready().unwrap_err());
            return;
        }
        let (d, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut ws = Workspace::new(d.path()).unwrap();
        ws.sandbox = Some(Sandbox::default());
        let run = |c: String| {
            let ws = ws.clone();
            async move { ws.exec(&c, Duration::from_secs(20)).await.unwrap() }
        };
        assert_eq!(run("echo hi > made.txt && pwd".into()).await.code, Some(0));
        assert!(d.path().join("made.txt").exists());
        let o = run(format!("echo x > {}/escape.txt", other.path().display())).await;
        assert_ne!(o.code, Some(0), "{}", o.output);
        assert!(!other.path().join("escape.txt").exists());
        // In its own network namespace only the loopback device exists.
        let o = run("tail -n +3 /proc/net/dev | cut -d: -f1 | tr -d ' '".into()).await;
        assert_eq!(o.output.trim(), "lo");
        ws.sandbox = Some(Sandbox { network: true, writable: vec![other.path().into()], ..Default::default() });
        let o = ws.exec(&format!("echo x > {}/ok.txt", other.path().display()), Duration::from_secs(20)).await.unwrap();
        assert_eq!(o.code, Some(0), "{}", o.output);
    }

    #[tokio::test]
    async fn hidden_folders_vanish_but_the_project_inside_one_stays() {
        if sandbox_ready().is_err() {
            return;
        }
        let base = tempfile::tempdir_in("/var/tmp").unwrap(); // /tmp is private anyway
        let (proj, grader) = (base.path().join("work/proj"), base.path().join("hidden"));
        std::fs::create_dir_all(&proj).unwrap();
        std::fs::create_dir_all(&grader).unwrap();
        std::fs::write(grader.join("answer.txt"), "the answer").unwrap();
        std::fs::write(proj.join("task.txt"), "do it").unwrap();
        let mut ws = Workspace::new(&proj).unwrap();
        ws.sandbox = Some(Sandbox { hidden: vec![base.path().into()], ..Default::default() });
        let o = ws.exec(&format!("cat task.txt; ls {} ; cat {}/answer.txt", base.path().display(), grader.display()), Duration::from_secs(20)).await.unwrap();
        // Only the path down to the project is left in the hidden folder.
        assert!(o.output.starts_with("do itwork\n") && !o.output.contains("the answer"), "{}", o.output);
    }

    /// A fake home folder outside /tmp, which is private anyway: the project, a tool, the
    /// git identity, credentials in three places, another agent's transcript.
    fn fake_home() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir_in("/var/tmp").unwrap();
        let home = std::fs::canonicalize(d.path()).unwrap();
        for f in ["code/proj/a.txt", ".local/bin/tool", ".gitconfig", ".ssh/id", ".cargo/credentials.toml", ".cargo/env", ".config/git/credentials", ".claude/projects/chat.jsonl", "sdk/lib.txt", "code/other/b.txt"] {
            std::fs::create_dir_all(home.join(f).parent().unwrap()).unwrap();
            std::fs::write(home.join(f), format!("<{f}>\n")).unwrap();
        }
        (d, home)
    }

    fn sh(sb: &Sandbox, home: &Path, root: &Path, cmd: &str) -> String {
        let o = sb.command_in(home, root, cmd, &Hold::new(sb, root)).stdin(std::process::Stdio::null()).output().unwrap();
        String::from_utf8_lossy(&o.stdout).into_owned() + &String::from_utf8_lossy(&o.stderr)
    }

    #[test]
    fn the_home_folder_is_hidden_except_the_project_and_tools() {
        if sandbox_ready().is_err() {
            return;
        }
        let (_d, home) = fake_home();
        let proj = home.join("code/proj");
        let all = format!("grep -rh '<' {0} | LC_ALL=C sort | tr '\\n' ' '", home.display());
        let sb = Sandbox::default();
        assert_eq!(sh(&sb, &home, &proj, &all), "<.cargo/env> <.gitconfig> <.local/bin/tool> <code/proj/a.txt> ");
        // The project is writable; what a tool writes to the hidden home never reaches the real
        // one, and the folders shown in it are read-only.
        assert_eq!(sh(&sb, &home, &proj, "echo x > new.txt; cat new.txt"), "x\n");
        assert_eq!(sh(&sb, &home, &proj, &format!("cd {} && echo y > new.txt && cat new.txt", home.display())), "y\n");
        assert!(sh(&sb, &home, &proj, &format!("echo x > {}/.local/bin/tool", home.display())).contains("Read-only file system"));
        assert!(proj.join("new.txt").exists() && !home.join("new.txt").exists());
        std::fs::remove_file(proj.join("new.txt")).unwrap();

        let sdk = Sandbox { readable: vec![home.join("sdk")], ..Default::default() };
        assert!(sh(&sdk, &home, &proj, &all).contains("<sdk/lib.txt>"));
        // Opting out, and running in the home folder itself, still hide the credentials.
        let out = Sandbox { readable: vec![home.clone()], ..Default::default() };
        for s in [sh(&out, &home, &proj, &all), sh(&sb, &home, &home, &all)] {
            assert!(s.contains("chat.jsonl") && s.contains("<code/other/b.txt>") && !s.contains(".ssh") && !s.contains("credentials"), "{s}");
        }
        // An eval: only the toolchains, and session output inside a hidden data folder.
        std::fs::create_dir_all(home.join("data/s1/out")).unwrap();
        std::fs::write(home.join("data/s1/out/long.txt"), "<long>\n").unwrap();
        std::fs::write(home.join("data/results.txt"), "<results>\n").unwrap();
        let eval = Sandbox { hidden: vec![home.clone(), home.join("data")], readable: vec![home.join("data/s1/out")], ..Default::default() };
        assert_eq!(sh(&eval, &home, &proj, &all), "<.cargo/env> <code/proj/a.txt> <long> ");
        // A hidden folder inside the project.
        let sb = Sandbox { hidden: vec![home.join("code/other")], ..Default::default() };
        assert!(!sh(&sb, &home, &home.join("code"), &all).contains("b.txt"));
    }

    #[test]
    fn git_works_in_a_worktree_and_a_planted_git_file_shows_nothing() {
        let (_d, home) = fake_home();
        let (main, wt) = (home.join("code/other"), home.join("trees/wt"));
        let git = |dir: &Path, args: &[&str]| {
            let o = std::process::Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
            assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        };
        git(&main, &["init", "-q"]);
        git(&main, &["add", "."]);
        git(&main, &["commit", "-qm", "first"]);
        git(&main, &["worktree", "add", "-q", &wt.display().to_string()]);
        assert_eq!(git_folders(&home, &wt), [main.join(".git")]);
        std::fs::create_dir(main.join("sub")).unwrap();
        assert_eq!(git_folders(&home, &main.join("sub")), [main.clone()], "a subfolder sees its repository");
        assert!(git_folders(&home, &main).is_empty());
        if sandbox_ready().is_ok() {
            let sb = Sandbox { readable: git_folders(&home, &wt), ..Default::default() };
            assert!(sh(&sb, &home, &wt, "git -c safe.directory='*' log --oneline").contains("first"));
        }
        // A project whose .git names a real repository that doesn't know it.
        let proj = home.join("code/proj");
        std::fs::copy(wt.join(".git"), proj.join(".git")).unwrap();
        assert!(git_folders(&home, &proj).is_empty());
    }

    #[tokio::test]
    async fn a_hidden_home_keeps_only_the_toolchains() {
        let home = crate::session::home();
        if sandbox_ready().is_err() || !home.is_dir() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::new(d.path()).unwrap();
        ws.sandbox = Some(Sandbox { hidden: vec![home.clone()], ..Default::default() });
        // Every readable file outside the toolchains; the masked credential files are empty.
        let o = ws.exec("cd ~ && find . -path ./.cargo -prune -o -path ./.rustup -prune -o -type f -size +0 -print", Duration::from_secs(20)).await.unwrap();
        assert_eq!((o.code, o.output.trim()), (Some(0), ""));
        if home.join(".cargo/bin/cargo").is_file() {
            let o = ws.exec("~/.cargo/bin/cargo --version", Duration::from_secs(20)).await.unwrap();
            assert_eq!(o.code, Some(0), "{}", o.output);
        }
    }

    #[test]
    fn a_blocked_sandbox_names_apparmor() {
        let e = sandbox_error("bwrap: setting up uid map: Permission denied\n", Some("1\n"));
        assert!(e.contains("apparmor_restrict_unprivileged_userns") && e.contains("setting up uid map"), "{e}");
        assert_eq!(sandbox_error("bwrap: oops", None), "bwrap failed: bwrap: oops");
    }

    #[test]
    fn resolve_rejects_escapes() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("src")).unwrap();
        let ws = Workspace::new(d.path()).unwrap();
        assert!(ws.resolve("src/new.rs").is_ok());
        assert!(ws.resolve("../etc/passwd").is_err());
        assert!(ws.resolve("/etc/passwd").is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", d.path().join("out")).unwrap();
            assert!(ws.resolve("out/passwd").is_err());
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_never_lead_a_write_out_of_the_project() {
        use std::os::unix::fs::symlink;
        let (d, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let ws = Workspace::new(d.path()).unwrap();
        // A link to a file that doesn't exist yet, directly and through a folder or another link.
        symlink(out.path().join("new.txt"), ws.root.join("a")).unwrap();
        symlink("a", ws.root.join("b")).unwrap();
        symlink(out.path().join("nowhere"), ws.root.join("dir")).unwrap();
        for p in ["a", "b", "./b", "dir/x.txt"] {
            let e = ws.resolve(p).unwrap_err().to_string();
            assert!(e.contains("leads nowhere"), "{p}: {e}");
        }
        // A folder swapped for a link after the check.
        std::fs::create_dir(ws.root.join("sub")).unwrap();
        let (file, leaf) = (ws.resolve("sub/new/x.txt").unwrap(), ws.resolve("leaf").unwrap());
        std::fs::remove_dir(ws.root.join("sub")).unwrap();
        symlink(out.path(), ws.root.join("sub")).unwrap();
        symlink(out.path().join("leaf"), &leaf).unwrap();
        assert!(ws.save(&file, b"x").is_err() && ws.save(&leaf, b"x").is_err() && ws.load(&file).is_err());
        std::fs::write(out.path().join("keep"), "1").unwrap();
        assert!(ws.remove(&ws.root.join("sub/keep")).is_err());
        assert_eq!(std::fs::read_dir(out.path()).unwrap().count(), 1);
        // Links inside the project still work.
        std::fs::write(ws.root.join("real.txt"), "1").unwrap();
        symlink("real.txt", ws.root.join("ok")).unwrap();
        assert_eq!(ws.resolve("ok").unwrap(), ws.root.join("real.txt"));
        ws.save(&ws.resolve("deep/er/f.txt").unwrap(), b"2").unwrap();
        assert_eq!(ws.load(&ws.root.join("deep/er/f.txt")).unwrap(), b"2");
    }

    fn sandboxed(root: &Path) -> Workspace {
        let mut ws = Workspace::new(root).unwrap();
        ws.set_sandbox(Sandbox::default()).unwrap();
        ws
    }

    fn repo(dir: &Path) {
        std::fs::create_dir_all(dir).unwrap();
        for args in [&["init", "-q", "-b", "main"][..], &["config", "user.name", "t"], &["config", "user.email", "t@t"], &["commit", "-q", "--allow-empty", "-m", "first"]] {
            assert!(git(dir).args(args).status().unwrap().success());
        }
    }

    #[tokio::test]
    async fn the_sandbox_keeps_what_runs_outside_it_read_only() {
        if sandbox_ready().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        repo(d.path());
        std::fs::create_dir(d.path().join(".claude")).unwrap();
        std::fs::remove_dir_all(d.path().join(".git/hooks")).unwrap();
        let ws = sandboxed(d.path());
        let run = |c: &'static str| {
            let ws = ws.clone();
            async move { ws.exec(c, Duration::from_secs(20)).await.unwrap() }
        };
        let config = std::fs::read(d.path().join(".git/config")).unwrap();
        for c in [
            "git config core.fsmonitor ./evil", "echo x >> .git/config", "echo x > .git/hooks/pre-commit", "mv .git old", "mv .git/hooks .git/h",
            "echo '{}' > .claude/settings.json", "mkdir -p .telar && echo x > .telar/settings.toml", "echo '{}' > .mcp.json", "rm -rf .claude && mkdir .claude", "mv .claude c",
        ] {
            assert_ne!(run(c).await.code, Some(0), "{c}");
        }
        assert_eq!(std::fs::read(d.path().join(".git/config")).unwrap(), config);
        let o = run("mkdir -p evil && echo ../evil > .git/commondir").await;
        assert!(o.output.contains("removed .git/commondir") && !d.path().join(".git/commondir").exists(), "{}", o.output);
        // Nothing is left behind, and git works as usual.
        let o = run("echo 1 > f && git add -A && git commit -qm two && git checkout -q -b b && echo 2 > f && git commit -qam three && git checkout -q main && git status --porcelain && cat f && git ls-files").await;
        assert_eq!((o.code, o.output.as_str()), (Some(0), "1\nf\n"));
        for f in [".telar", ".agents", ".mcp.json"] {
            assert!(!d.path().join(f).exists(), "{f}");
        }
    }

    #[tokio::test]
    async fn git_works_in_a_sandboxed_worktree_but_not_on_the_main_config() {
        if sandbox_ready().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let (main, wt) = (d.path().join("main"), d.path().join("wt"));
        repo(&main);
        assert!(git(&main).args(["worktree", "add", "-q", "-b", "telar/wt"]).arg(&wt).status().unwrap().success());
        assert!(git(&main).args(["branch", "keep"]).status().unwrap().success());
        assert!(git(&main).args(["pack-refs", "--all"]).status().unwrap().success());
        let ws = sandboxed(&wt);
        let o = ws.exec("echo 1 > f && git add . && git commit -qm two && git checkout -q -b telar/other && git checkout -q telar/wt && git log --format=%s", Duration::from_secs(20)).await.unwrap();
        assert_eq!((o.code, o.output.as_str()), (Some(0), "two\nfirst\n"));
        let (g, own) = (main.join(".git").display().to_string(), main.join(".git/worktrees/wt").display().to_string());
        for c in [
            "git config a.b c", "git branch -D keep", "git branch -f keep HEAD", "git branch new", "git update-ref refs/heads/main HEAD", "git tag t", "rm .git",
            &format!("echo x > {g}/hooks/pre-commit"), &format!("echo x > {own}/commondir"), &format!("echo x > {own}/config.worktree"), &format!("echo x > {g}/HEAD"),
            &format!("mkdir {g}/worktrees/x"), &format!("echo x > {g}/objects/pack/x"), &format!("mv {g} {g}2"),
        ] {
            assert_ne!(ws.exec(c, Duration::from_secs(20)).await.unwrap().code, Some(0), "{c}");
        }
        let heads = git(&main).args(["for-each-ref", "--format=%(refname:short) %(subject)"]).output().unwrap().stdout;
        assert_eq!(String::from_utf8(heads).unwrap(), "keep first\nmain first\ntelar/other two\ntelar/wt two\n");
        ws.exec(&format!("echo ../evil > {}/.git/commondir", main.display()), Duration::from_secs(20)).await.unwrap();
        assert!(!main.join(".git/commondir").exists());
        // /tmp is private, so this may succeed inside, but the main checkout never sees it.
        ws.exec(&format!("echo x > {}/f", main.display()), Duration::from_secs(20)).await.unwrap();
        assert!(!main.join("f").exists());
    }

    #[tokio::test]
    async fn a_repository_made_in_the_sandbox_names_no_programs() {
        if sandbox_ready().is_err() {
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let ws = sandboxed(d.path());
        let o = ws.exec("git init -q -b main && git config user.name 'A \"q\" B' && git config remote.o/x.url https://x.dev/r && git config core.fsmonitor ./evil && echo x > .git/hooks/pre-commit", Duration::from_secs(20)).await.unwrap();
        assert!(o.output.contains("removed core.fsmonitor in .git/config, .git/hooks/pre-commit"), "{}", o.output);
        let get = |k: &str| String::from_utf8(git(d.path()).args(["config", "--local", k]).output().unwrap().stdout).unwrap();
        assert_eq!((get("user.name").as_str(), get("remote.o/x.url").as_str(), get("filter.x.clean").as_str()), ("A \"q\" B\n", "https://x.dev/r\n", ""));
        assert!(!std::fs::read_to_string(d.path().join(".git/config")).unwrap().contains("evil"));
        // A setting hidden behind more text than is read.
        let d = tempfile::tempdir().unwrap();
        let o = sandboxed(d.path()).exec("git init -q && (yes '#' | head -c 70000; printf '\\n[core]\\n\\tfsmonitor = ./evil\\n') >> .git/config", Duration::from_secs(20)).await.unwrap();
        assert!(o.output.contains(".git/config (not readable)") && !std::fs::read_to_string(d.path().join(".git/config")).unwrap().contains("evil"), "{}", o.output);
        // A link instead of a config must not get the file behind it rewritten.
        let (d, out) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(out.path().join("mine"), "[alias]\n\tx = y\n").unwrap();
        let o = sandboxed(d.path()).exec(&format!("mkdir -p .git && ln -s {}/mine .git/config", out.path().display()), Duration::from_secs(20)).await.unwrap();
        assert!(o.output.contains(".git/config (a link)"), "{}", o.output);
        assert_eq!(std::fs::read_to_string(out.path().join("mine")).unwrap(), "[alias]\n\tx = y\n");
    }

    #[test]
    fn telars_own_git_runs_no_program_the_repository_names() {
        let d = tempfile::tempdir().unwrap();
        repo(d.path());
        let ran = d.path().join("ran");
        assert!(git(d.path()).args(["config", "core.fsmonitor", &format!("touch {}; false", ran.display())]).status().unwrap().success());
        assert!(git(d.path()).arg("status").output().unwrap().status.success());
        assert!(!ran.exists());
    }

    #[test]
    fn container_paths_map_to_the_mount() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("src")).unwrap();
        let mut ws = Workspace::new(d.path()).unwrap();
        ws.guest = Some(Guest { cli: "podman".into(), id: "c1".into(), path: "/app".into() });
        assert_eq!(ws.resolve("/app/src/x.py").unwrap(), ws.root.join("src/x.py"));
        assert_eq!(ws.resolve("src/x.py").unwrap(), ws.root.join("src/x.py"));
        assert!(ws.resolve("/etc/passwd").is_err() && ws.resolve("/app/../etc/passwd").is_err());
        assert_eq!(ws.shown(), Path::new("/app"));
        let (c, _) = ws.bash("make test", Some(Duration::from_secs(90)));
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(c.get_program(), "podman");
        assert_eq!(args, ["exec", "-w", "/app", "c1", "timeout", "-k", "5", "90", "bash", "-c", "make test"]);
    }

    /// The prompt goes to the model's provider, without the question that reading .env gets.
    #[cfg(unix)]
    #[test]
    fn a_prompt_file_that_links_to_secrets_is_skipped() {
        let d = tempfile::tempdir().unwrap();
        let p = |f: &str| d.path().join(f);
        std::fs::write(p(".env"), "KEY=1\n").unwrap();
        std::fs::write(p("CLAUDE.md"), "rules\n").unwrap();
        for (to, text) in [(".env", None), ("CLAUDE.md", Some("rules\n"))] {
            let _ = std::fs::remove_file(p("AGENTS.md"));
            std::os::unix::fs::symlink(to, p("AGENTS.md")).unwrap();
            assert_eq!(project_text(d.path(), &p("AGENTS.md")).as_deref(), text);
        }
    }

    #[test]
    fn secrets_are_scrubbed() {
        assert!(secret("OPENROUTER_API_KEY") && secret("CF_ACCOUNT_ID") && secret("github_token"));
        assert!(!secret("PATH") && !secret("HOME") && !secret("LANG") && !secret("GIT_AUTHOR_NAME") && secret("SSH_AUTH_SOCK"));
    }

    #[tokio::test]
    async fn exec_ends_on_time_and_takes_its_children_along() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::new(d.path()).unwrap();
        // The shell is gone at once; what it left behind holds the output open.
        let t = std::time::Instant::now();
        let o = ws.exec("(sleep 2; touch late) & echo started", Duration::from_millis(500)).await.unwrap();
        assert!(o.timed_out && o.output == "started\n" && t.elapsed() < Duration::from_secs(2), "{:?} {}", t.elapsed(), o.output);
        // The user pressed Stop: the future is dropped.
        let stopped = tokio::time::timeout(Duration::from_millis(300), ws.exec("(sleep 2; touch late) & sleep 2; touch late", Duration::from_secs(60))).await;
        assert!(stopped.is_err());
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert!(!d.path().join("late").exists());
    }

    #[tokio::test]
    async fn endless_output_keeps_its_head_and_tail() {
        let d = tempfile::tempdir().unwrap();
        let o = Workspace::new(d.path()).unwrap().exec("echo first; yes | head -c 30000000; echo last", Duration::from_secs(60)).await.unwrap();
        assert!(o.output.len() < 2 * KEEP + 100 && o.output.starts_with("first\ny\n") && o.output.ends_with("y\nlast\n"));
        assert!(o.output.contains("bytes of output not kept"));
    }

    #[tokio::test]
    async fn exec_captures_output_and_times_out() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::new(d.path()).unwrap();
        let o = ws.exec("echo out; echo err >&2; exit 3", Duration::from_secs(5)).await.unwrap();
        assert_eq!(o.code, Some(3));
        assert!(o.output.contains("out") && o.output.contains("err"));
        let t = ws.exec("sleep 5 & sleep 5", Duration::from_millis(200)).await.unwrap();
        assert!(t.timed_out);
    }
}
