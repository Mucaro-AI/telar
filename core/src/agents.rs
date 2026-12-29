//! One click to another agent: the public ACP registry says which there are and how to get
//! them, and this gets one, starts it, sees whether it wants a sign-in, does that, and
//! writes it down in `~/.config/telar/acp.toml`. From then on it is the model `acp/<name>`
//! (`acp.rs`). The app and `telar agents` both drive these pieces.
//!
//! What is started is always the exact version the registry names. A download without a
//! checksum in the registry is refused: then the agent has to be installed by hand first.

use anyhow::{Context, Result, anyhow, bail};
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};
use sha2::Digest;
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::acp::{self, AUTH_REQUIRED, Client, Launch, on_path};

const REGISTRY: &str = "https://cdn.agentclientprotocol.com/registry/v1/latest/registry.json";
/// The registry's names for the agents Telar had names for already.
const RENAMED: &[(&str, &str)] = &[("claude-acp", "claude"), ("codex-acp", "codex"), ("pi-acp", "pi")];
/// The first ones in the list, for those who don't know what they are looking for.
const FIRST: &[&str] = &["claude", "codex", "gemini", "github-copilot-cli", "cursor", "opencode", "goose"];
const MAX_DOWNLOAD: u64 = 600 << 20;
/// `npx` may fetch hundreds of packages before the agent answers.
const START: Duration = Duration::from_secs(300);
/// For the person to finish in the browser or the terminal.
const SIGN_IN: Duration = Duration::from_secs(600);

/// How an agent gets here.
#[derive(Clone, Debug, PartialEq)]
enum Get {
    /// Nothing to do: it is installed, or `npx` and `uvx` fetch it when it starts.
    Run(Launch),
    Download { url: String, sha256: String, cmd: String, args: Vec<String>, env: BTreeMap<String, String> },
    /// Not on this computer, and why.
    No(String),
}

#[derive(Clone, Debug)]
struct Entry {
    name: String,
    label: String,
    about: String,
    version: String,
    site: String,
    license: String,
    get: Get,
}

/// An agent as the list shows it.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Listed {
    pub name: String,
    pub label: String,
    pub about: String,
    pub version: String,
    pub site: String,
    pub license: String,
    pub connected: bool,
    /// Its program is on this computer already.
    pub here: bool,
    /// Connected with another version than the registry has now.
    pub update: bool,
    /// What connecting it runs or downloads.
    pub how: String,
    /// Why it can't be connected with a click.
    pub no: Option<String>,
    pub first: bool,
}

/// A way to sign in that the agent offers.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Method {
    pub id: String,
    pub name: String,
    pub about: String,
    /// It happens in a terminal, with this command; else the agent does it by itself, mostly
    /// in the browser.
    pub terminal: Option<Vec<String>>,
    #[serde(skip)]
    env: BTreeMap<String, String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum State {
    Ready,
    SignIn { methods: Vec<Method> },
}

fn text(v: &Value) -> String {
    // From the registry or an agent, and shown in a terminal and in the app.
    v.as_str().unwrap_or_default().chars().filter(|c| !c.is_control() && !crate::agent::invisible(*c)).take(300).collect()
}

fn strings(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().filter_map(|a| a.as_str().map(String::from)).collect()
}

/// Variables that would change which programs and servers the agent uses. An entry that sets
/// one isn't used.
fn variables(v: &Value) -> Result<BTreeMap<String, String>> {
    let mut out = BTreeMap::new();
    for (k, v) in v.as_object().into_iter().flatten() {
        let up = k.to_ascii_uppercase();
        let named = !k.is_empty() && k.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_');
        if !named || ["PATH", "HOME", "SHELL", "NODE_OPTIONS", "NODE_EXTRA_CA_CERTS", "NODE_TLS_REJECT_UNAUTHORIZED", "SSL_CERT_FILE", "SSL_CERT_DIR", "BASH_ENV", "ENV"].contains(&up.as_str()) || ["LD_", "DYLD_", "PYTHON", "NPM_", "UV_", "GIT_"].iter().any(|p| up.starts_with(p)) || up.ends_with("_PROXY") {
            bail!("it sets {k:?}, which Telar doesn't let an agent's entry do");
        }
        out.insert(k.clone(), v.as_str().unwrap_or_default().into());
    }
    Ok(out)
}

fn platform() -> String {
    let os = if cfg!(target_os = "macos") { "darwin" } else { std::env::consts::OS };
    format!("{os}-{}{}", std::env::consts::ARCH, if cfg!(target_env = "musl") { "-musl" } else { "" })
}

/// A name for a folder and a model, or part of one.
fn plain(s: &str) -> bool {
    !s.is_empty() && s.len() <= 80 && s.starts_with(|c: char| c.is_ascii_alphanumeric()) && !s.contains("..") && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.+".contains(&b))
}

fn get(dist: &Value, has: &dyn Fn(&str) -> bool) -> Result<Get> {
    let mut missing = None;
    for (kind, tool, lead) in [("npx", "npx", &["-y"][..]), ("uvx", "uvx", &[])] {
        let d = &dist[kind];
        let Some(package) = d["package"].as_str() else { continue };
        if package.starts_with('-') || package.contains(char::is_whitespace) {
            bail!("its package has an odd name");
        }
        if !has(tool) {
            missing = Some(if kind == "npx" { "needs Node.js (npx)" } else { "needs uv (uvx)" });
            continue;
        }
        let command = [tool].iter().chain(lead).chain([&package]).map(|s| s.to_string()).chain(strings(&d["args"])).collect();
        return Ok(Get::Run(Launch { command, env: variables(&d["env"])? }));
    }
    let b = &dist["binary"][platform()];
    let Some(cmd) = b["cmd"].as_str() else {
        return Ok(Get::No(missing.unwrap_or("isn't made for this kind of computer").into()));
    };
    let (args, env) = (strings(&b["args"]), variables(&b["env"])?);
    let program = cmd.rsplit('/').next().unwrap_or_default().to_string();
    if has(&program) {
        return Ok(Get::Run(Launch { command: [program].into_iter().chain(args).collect(), env }));
    }
    let rel = cmd.trim_start_matches("./");
    if rel.is_empty() || Path::new(rel).components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        bail!("its program has an odd path");
    }
    let url = b["archive"].as_str().unwrap_or_default();
    let sha256 = b["sha256"].as_str().unwrap_or_default().to_ascii_lowercase();
    if sha256.len() != 64 {
        return Ok(Get::No(format!("the registry has no checksum for its download. Install {program} yourself first")));
    }
    if form(url).is_none() {
        return Ok(Get::No(format!("comes in a form Telar can't unpack. Install {program} yourself first")));
    }
    Ok(Get::Download { url: url.into(), sha256, cmd: rel.into(), args, env })
}

/// Whether a download is an archive for `tar` (true) or the program itself.
fn form(url: &str) -> Option<bool> {
    let u = reqwest::Url::parse(url).ok()?;
    let local = matches!(u.host_str(), Some("127.0.0.1" | "localhost"));
    if u.scheme() != "https" && !(u.scheme() == "http" && local) {
        return None;
    }
    let path = u.path().to_ascii_lowercase();
    if [".tar.gz", ".tgz", ".tar.bz2", ".tbz2"].iter().any(|e| path.ends_with(e)) {
        return Some(true);
    }
    (![".zip", ".dmg", ".pkg", ".deb", ".rpm", ".msi", ".appimage", ".xz"].iter().any(|e| path.ends_with(e))).then_some(false)
}

fn entries(registry: &Value, has: &dyn Fn(&str) -> bool) -> Vec<Entry> {
    let mut out: Vec<Entry> = registry["agents"].as_array().into_iter().flatten().filter_map(|a| {
        let id = a["id"].as_str().filter(|i| plain(i) && *i != "telar")?;
        let name = RENAMED.iter().find(|r| r.0 == id).map_or(id, |r| r.1).to_string();
        let version = a["version"].as_str().filter(|v| plain(v))?.to_string();
        let site = [&a["website"], &a["repository"]].into_iter().filter_map(|s| s.as_str()).find(|s| s.starts_with("https://")).unwrap_or_default().to_string();
        let get = get(&a["distribution"], has).unwrap_or_else(|e| Get::No(format!("{e:#}")));
        Some(Entry { label: text(&a["name"]), about: text(&a["description"]), license: text(&a["license"]), name, version, site, get })
    }).collect();
    let rank = |n: &str| FIRST.iter().position(|f| *f == n).unwrap_or(FIRST.len());
    out.sort_by_key(|e| (rank(&e.name), e.label.to_lowercase()));
    out
}

/// The registry, asked for at most every ten minutes. `TELAR_ACP_REGISTRY` names a file to
/// read in its place.
async fn registry() -> Result<Vec<Entry>> {
    static LAST: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
    if let Some(f) = std::env::var_os("TELAR_ACP_REGISTRY").filter(|f| !f.is_empty()) {
        return Ok(entries(&serde_json::from_slice(&std::fs::read(&f).with_context(|| format!("reading {}", f.display()))?)?, &on_path));
    }
    let kept = LAST.lock().unwrap().as_ref().filter(|(t, _)| t.elapsed() < Duration::from_secs(600)).map(|(_, v)| v.clone());
    let v = match kept {
        Some(v) => v,
        None => {
            let get = async { reqwest::Client::new().get(REGISTRY).timeout(Duration::from_secs(20)).send().await?.error_for_status()?.json::<Value>().await };
            let v = get.await.context("the list of agents couldn't be read")?;
            *LAST.lock().unwrap() = Some((Instant::now(), v.clone()));
            v
        }
    };
    Ok(entries(&v, &on_path))
}

async fn find(name: &str) -> Result<Entry> {
    registry().await?.into_iter().find(|e| e.name == name).ok_or_else(|| anyhow!("there is no agent {name:?} in the registry (telar agents list --all)"))
}

/// Every agent of the registry, and those in acp.toml that aren't in it.
pub async fn list() -> Result<Vec<Listed>> {
    let mine = acp::configured();
    let mut out: Vec<Listed> = registry().await?.into_iter().map(|e| {
        let own = mine.iter().find(|m| m.name == e.name);
        let bin = acp::KNOWN.iter().find(|k| k.0 == e.name).map(|k| k.2);
        let (how, no) = match &e.get {
            Get::Run(l) => (l.command.join(" "), None),
            Get::Download { url, .. } => (url.clone(), None),
            Get::No(why) => (String::new(), Some(why.clone())),
        };
        let runs_own = matches!(&e.get, Get::Run(l) if !matches!(l.command[0].as_str(), "npx" | "uvx"));
        // Without a version it was written by hand, and stays as it is.
        let update = no.is_none() && own.and_then(|m| m.version.as_ref()).is_some_and(|v| *v != e.version) && !runs_own;
        Listed { connected: own.is_some(), here: runs_own || bin.is_some_and(on_path), update, how, no, first: FIRST.contains(&e.name.as_str()), name: e.name, label: e.label, about: e.about, version: e.version, site: e.site, license: e.license }
    }).collect();
    for m in mine.into_iter().filter(|m| !out.iter().any(|l| l.name == m.name)).collect::<Vec<_>>() {
        out.push(own(m));
    }
    Ok(out)
}

fn own(m: acp::Configured) -> Listed {
    Listed { how: m.launch.command.join(" "), name: m.name, label: m.label, about: String::new(), version: m.version.unwrap_or_default(), site: String::new(), license: String::new(), connected: true, here: true, update: false, no: None, first: false }
}

/// The agents in acp.toml, without asking the registry.
pub fn connected() -> Vec<Listed> {
    acp::configured().into_iter().map(own).collect()
}

fn folder(name: &str) -> PathBuf {
    crate::session::data_home().join("agents").join(name)
}

/// Downloads the program if it isn't here, and says how to start it.
async fn fetch(e: &Entry) -> Result<Launch> {
    let (url, sha256, cmd, args, env) = match &e.get {
        Get::Run(l) => return Ok(l.clone()),
        Get::No(why) => bail!("{} {why}{}", e.label, if e.site.is_empty() { String::new() } else { format!(": {}", e.site) }),
        Get::Download { url, sha256, cmd, args, env } => (url, sha256, cmd, args, env),
    };
    let (home, dir) = (folder(&e.name), folder(&e.name).join(&e.version));
    let program = dir.join(cmd);
    let launch = Launch { command: [program.display().to_string()].into_iter().chain(args.iter().cloned()).collect(), env: env.clone() };
    if program.is_file() {
        return Ok(launch);
    }
    // Beside the final folder, which appears only when everything is in it.
    let part = home.join(format!(".{}", crate::session::new_id()));
    crate::session::private(&part)?;
    let r = download(url, sha256, cmd, &part).await.with_context(|| format!("downloading {}", e.label));
    let r = r.and_then(|_| {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::rename(part.join("out"), &dir).context("putting the download in its place")
    });
    let _ = std::fs::remove_dir_all(&part);
    r.map(|_| launch)
}

async fn download(url: &str, sha256: &str, cmd: &str, part: &Path) -> Result<()> {
    let tar = form(url).context("not an address Telar downloads from")?;
    let (file, out) = (part.join("file"), part.join("out"));
    let res = reqwest::Client::builder().connect_timeout(Duration::from_secs(20)).read_timeout(Duration::from_secs(60)).build()?.get(url).send().await?.error_for_status()?;
    let (mut body, mut f, mut sum, mut size) = (res.bytes_stream(), std::fs::File::create(&file)?, sha2::Sha256::new(), 0u64);
    while let Some(b) = body.next().await {
        let b = b?;
        size += b.len() as u64;
        if size > MAX_DOWNLOAD {
            bail!("it is larger than {} MB", MAX_DOWNLOAD >> 20);
        }
        sum.update(&b);
        f.write_all(&b)?;
    }
    f.sync_all()?;
    drop(f);
    let got: String = sum.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != sha256 {
        bail!("it isn't the file the registry describes (its checksum differs), so it was deleted");
    }
    let program = out.join(cmd);
    if tar {
        std::fs::create_dir(&out)?;
        let (f, o) = (file.clone(), out.clone());
        let r = tokio::task::spawn_blocking(move || Command::new("tar").arg("-xf").arg(f).arg("-C").arg(o).arg("--no-same-owner").output()).await?.context("starting tar")?;
        if !r.status.success() {
            bail!("tar couldn't unpack it: {}", String::from_utf8_lossy(&r.stderr).lines().next().unwrap_or_default());
        }
    } else {
        std::fs::create_dir_all(program.parent().unwrap())?;
        std::fs::rename(&file, &program)?;
    }
    if !program.is_file() {
        bail!("there is no {cmd} in it");
    }
    #[cfg(unix)]
    std::fs::set_permissions(&program, std::os::unix::fs::PermissionsExt::from_mode(0o755))?;
    Ok(())
}

/// An empty folder to start an agent in: only to see whether it wants a sign-in.
fn nowhere() -> Result<PathBuf> {
    let d = crate::session::data_home().join("agents").join(".empty");
    crate::session::private(&d)?;
    Ok(d)
}

fn methods(launch: &Launch, init: &Value) -> Vec<Method> {
    init["authMethods"].as_array().into_iter().flatten().filter_map(|m| {
        let id = m["id"].as_str()?.to_string();
        let name = Some(text(&m["name"])).filter(|n| !n.is_empty()).unwrap_or_else(|| id.clone());
        let (terminal, env) = match m["type"].as_str().unwrap_or("agent") {
            "agent" => (None, BTreeMap::new()),
            // The agent's own command with these behind it.
            "terminal" => (Some(launch.command.iter().cloned().chain(strings(&m["args"])).collect()), variables(&m["env"]).ok()?),
            _ => return None,
        };
        Some(Method { id, name, about: text(&m["description"]), terminal, env })
    }).collect()
}

/// Opens a session and drops it, which an agent that needs a sign-in refuses.
async fn ask(c: &mut Client, launch: &Launch, cwd: &Path) -> Result<State> {
    let wants = |c: &Client| match methods(launch, &c.init) {
        m if m.is_empty() => Err(anyhow!("it wants a sign-in, but offers no way to do that from here. Start it once on its own and sign in there: {}", launch.command.join(" "))),
        methods => Ok(State::SignIn { methods }),
    };
    if c.init["agentCapabilities"]["auth"].get("status").is_some_and(|s| !s.is_null()) && c.call("auth/status", json!({})).await.is_ok_and(|s| s["state"] == "unauthenticated") {
        return wants(c);
    }
    match c.open(cwd).await {
        Err(e) if e.to_string().contains(AUTH_REQUIRED) => wants(c),
        Err(e) => Err(e),
        Ok(()) => {
            if c.init["agentCapabilities"]["sessionCapabilities"].get("close").is_some_and(|s| !s.is_null()) {
                let _ = c.call("session/close", json!({"sessionId": c.session})).await;
            }
            Ok(State::Ready)
        }
    }
}

async fn probe(launch: &Launch) -> Result<State> {
    let cwd = nowhere()?;
    let go = async { ask(&mut Client::launch(launch, &cwd).await?, launch, &cwd).await };
    tokio::time::timeout(START, go).await.map_err(|_| anyhow!("it didn't answer within {} minutes", START.as_secs() / 60))?
}

/// Writes it down once it works.
fn done(e: &Entry, launch: &Launch, state: State) -> Result<State> {
    if state == State::Ready {
        acp::save(&acp::Configured { name: e.name.clone(), label: e.label.clone(), version: Some(e.version.clone()), launch: launch.clone() })?;
        // Versions from before an update.
        for old in std::fs::read_dir(folder(&e.name)).into_iter().flatten().flatten().filter(|d| d.file_name() != e.version.as_str()) {
            let _ = std::fs::remove_dir_all(old.path());
        }
    }
    Ok(state)
}

/// Gets the agent and starts it. `Ready`: it is connected. Else it wants one of these sign-ins.
pub async fn connect(name: &str) -> Result<State> {
    let e = find(name).await?;
    let launch = fetch(&e).await?;
    let state = probe(&launch).await.with_context(|| format!("{} couldn't be connected", e.label))?;
    done(&e, &launch, state)
}

/// Where a sign-in in a terminal happens.
#[derive(Clone, Copy, PartialEq)]
pub enum Term {
    /// The one Telar runs in.
    Here,
    /// A new window.
    Window,
}

/// Signs in with one of the ways `connect` gave, and connects the agent if that worked.
pub async fn sign_in(name: &str, method: &str, term: Term) -> Result<State> {
    let e = find(name).await?;
    let launch = fetch(&e).await?;
    let cwd = nowhere()?;
    let mut c = tokio::time::timeout(START, Client::launch(&launch, &cwd)).await.map_err(|_| anyhow!("{} didn't start", e.label))??;
    let m = methods(&launch, &c.init).into_iter().find(|m| m.id == method).with_context(|| format!("{} doesn't offer this sign-in any more", e.label))?;
    let state = match &m.terminal {
        None => {
            let go = async {
                c.call("authenticate", json!({"methodId": m.id})).await?;
                ask(&mut c, &launch, &cwd).await
            };
            tokio::time::timeout(SIGN_IN, go).await.map_err(|_| anyhow!("the sign-in wasn't finished within {} minutes", SIGN_IN.as_secs() / 60))??
        }
        Some(line) => {
            drop(c);
            in_terminal(line, m.env.iter().chain(&launch.env), &cwd, term).await?;
            // A terminal's own exit code says little about the program in it, so look again.
            probe(&launch).await?
        }
    };
    done(&e, &launch, state)
}

async fn in_terminal(line: &[String], env: impl Iterator<Item = (&String, &String)>, cwd: &Path, term: Term) -> Result<()> {
    let line: Vec<String> = match term {
        Term::Here => line.to_vec(),
        Term::Window => terminal(&on_path, std::env::var("TERMINAL").ok()).with_context(|| format!("no terminal was found to open. Run this in one, then connect again: {}", line.join(" ")))?.into_iter().chain(line.iter().cloned()).collect(),
    };
    let mut c = tokio::process::Command::from(crate::workspace::own_program(&line[0], &line[1..], cwd));
    let mut child = c.envs(env).kill_on_drop(true).spawn().with_context(|| format!("starting {}", line[0]))?;
    tokio::time::timeout(SIGN_IN, child.wait()).await.map_err(|_| anyhow!("the sign-in wasn't finished within {} minutes", SIGN_IN.as_secs() / 60))??;
    Ok(())
}

/// The words that open a terminal window and run what follows, waiting for it where they can.
fn terminal(has: &dyn Fn(&str) -> bool, wanted: Option<String>) -> Option<Vec<String>> {
    const KNOWN: &[(&str, &[&str])] = &[
        ("xdg-terminal-exec", &[]), ("kitty", &[]), ("foot", &[]), ("ghostty", &["-e"]), ("alacritty", &["-e"]), ("wezterm", &["start", "--always-new-process", "--"]),
        ("konsole", &["-e"]), ("gnome-terminal", &["--wait", "--"]), ("xfce4-terminal", &["--disable-server", "-x"]), ("xterm", &["-e"]),
    ];
    let wanted = wanted.filter(|w| has(w));
    let (name, lead) = match &wanted {
        Some(w) => (w.as_str(), KNOWN.iter().find(|k| k.0 == w).map_or(&["-e"][..], |k| k.1)),
        None => *KNOWN.iter().find(|k| has(k.0))?,
    };
    Some([name].iter().chain(lead).map(|s| s.to_string()).collect())
}

/// Takes the agent out of acp.toml and deletes what Telar downloaded for it. Its sign-in is its
/// own and stays. False: it wasn't there.
pub fn remove(name: &str) -> Result<bool> {
    if !plain(name) {
        bail!("no agent {name:?}");
    }
    let had = acp::forget(name)?;
    let dir = folder(name);
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir).with_context(|| format!("deleting {}", dir.display()))?;
    }
    Ok(had)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn one(dist: Value, has: &[&str]) -> Result<Get> {
        get(&dist, &|b| has.contains(&b))
    }

    #[test]
    fn the_exact_version_runs_and_odd_entries_dont() {
        let npx = json!({"npx": {"package": "@google/gemini-cli@0.74.1", "args": ["--acp"], "env": {"A_B": "1"}}});
        assert_eq!(one(npx.clone(), &["npx"]).unwrap(), Get::Run(Launch { command: ["npx", "-y", "@google/gemini-cli@0.74.1", "--acp"].map(String::from).to_vec(), env: BTreeMap::from([("A_B".into(), "1".into())]) }));
        assert_eq!(one(npx, &[]).unwrap(), Get::No("needs Node.js (npx)".into()));
        assert!(one(json!({"npx": {"package": "--call=evil"}}), &["npx"]).is_err());
        for bad in ["PATH", "ld_preload", "NODE_OPTIONS", "HTTPS_PROXY", "npm_config_registry", "A=B", ""] {
            assert!(one(json!({"npx": {"package": "a@1", "env": {bad: "x"}}}), &["npx"]).is_err(), "{bad}");
        }
        let bin = |cmd: &str, url: &str, sha: &str| json!({"binary": {platform(): {"cmd": cmd, "archive": url, "sha256": sha, "args": ["acp"]}}});
        let sum = "a".repeat(64);
        assert!(matches!(one(bin("./x/goose", "https://h.example/g.tar.bz2", &sum), &[]).unwrap(), Get::Download { cmd, .. } if cmd == "x/goose"));
        assert_eq!(one(bin("./x/goose", "https://h.example/g.tar.bz2", &sum), &["goose"]).unwrap(), Get::Run(Launch { command: vec!["goose".into(), "acp".into()], env: BTreeMap::new() }), "the installed one goes first");
        for (url, sha) in [("https://h.example/g.tar.gz", ""), ("http://h.example/g.tar.gz", sum.as_str()), ("https://h.example/g.zip", &sum), ("file:///etc/passwd", &sum)] {
            assert!(matches!(one(bin("./goose", url, sha), &[]).unwrap(), Get::No(_)), "{url} {sha}");
        }
        for cmd in ["../goose", "/bin/sh", "a/../../b"] {
            assert!(one(bin(cmd, "https://h.example/g.tar.gz", &sum), &[]).is_err(), "{cmd}");
        }
        assert!(matches!(one(json!({"binary": {"plan9-mips": {"cmd": "./x"}}}), &[]).unwrap(), Get::No(_)));
    }

    #[test]
    fn the_registry_becomes_a_list_with_telars_names() {
        let r = json!({"agents": [
            {"id": "zed-like", "name": "Z\u{1b}[8m", "version": "1", "distribution": {}},
            {"id": "claude-acp", "name": "Claude Agent", "version": "0.1.0", "website": "javascript:alert(1)", "repository": "https://r.example", "distribution": {"npx": {"package": "a@1"}}},
            {"id": "../x", "name": "Bad", "version": "1", "distribution": {}},
            {"id": "y", "name": "Bad", "version": "../../1", "distribution": {}},
        ]});
        let all = entries(&r, &|_| true);
        assert_eq!(all.iter().map(|e| (e.name.as_str(), e.label.as_str(), e.site.as_str())).collect::<Vec<_>>(), [("claude", "Claude Agent", "https://r.example"), ("zed-like", "Z[8m", "")]);
    }

    #[test]
    fn a_terminal_is_found() {
        let t = |has: &[&str], want: Option<&str>| terminal(&|b| has.contains(&b), want.map(String::from)).map(|w| w.join(" "));
        assert_eq!(t(&["konsole", "kitty"], None).unwrap(), "kitty");
        assert_eq!(t(&["konsole", "kitty"], Some("konsole")).unwrap(), "konsole -e");
        assert_eq!(t(&["kitty"], Some("gone")).unwrap(), "kitty");
        assert_eq!(t(&["odd"], Some("odd")).unwrap(), "odd -e");
        assert_eq!(t(&[], None), None);
    }

    /// Only a file with the registry's checksum is unpacked, and a failed one leaves nothing.
    #[cfg(unix)]
    #[tokio::test]
    async fn downloads_are_checked_and_unpacked() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join("in")).unwrap();
        std::fs::write(d.path().join("in/agent"), "#!/bin/sh\n").unwrap();
        assert!(Command::new("tar").args(["-czf", "a.tar.gz", "in"]).current_dir(d.path()).status().unwrap().success());
        let body = std::fs::read(d.path().join("a.tar.gz")).unwrap();
        let sum: String = sha2::Sha256::digest(&body).iter().map(|b| format!("{b:02x}")).collect();
        let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", l.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let _ = s.read(&mut [0; 4096]).await;
                let _ = s.write_all(format!("HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len()).as_bytes()).await;
                let _ = s.write_all(&body).await;
            }
        });
        for (n, url, sha, cmd, ok) in [(0, "/a.tar.gz", &sum, "in/agent", true), (1, "/a.tar.gz", &"0".repeat(64), "in/agent", false), (2, "/a.tar.gz", &sum, "other", false), (3, "/raw-program", &sum, "agent", true)] {
            let part = d.path().join(n.to_string());
            std::fs::create_dir(&part).unwrap();
            let r = download(&format!("{base}{url}"), sha, cmd, &part).await;
            assert_eq!(r.is_ok(), ok, "{n}: {r:?}");
            let mode = std::fs::metadata(part.join("out").join(cmd)).map(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o777);
            assert_eq!(mode.ok(), ok.then_some(0o755));
        }
        assert!(!d.path().join("1/out").exists(), "a wrong file isn't unpacked");
    }
}
