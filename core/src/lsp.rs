//! Language servers for diagnostics after edits (PLAN §3, ACI guards). After a file
//! tool changes a file, the server for its language (if installed) gets the new text
//! and its errors for that file come back in the tool result, so the model sees a
//! broken edit at once instead of at the next build.
//!
//! Servers start on the first edit of their language and live as long as the session.
//! They run project code (rust-analyzer runs build scripts and proc macros), so
//! `context::harness` only turns this on in trusted folders.

use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::sync::Notify;

/// (extensions, command, how to install it). The language id comes from `language_id`.
const SERVERS: &[(&[&str], &[&str], &str)] = &[
    (&["rs"], &["rust-analyzer"], "rustup component add rust-analyzer"),
    (&["py", "pyi"], &["pyright-langserver", "--stdio"], "npm install -g pyright"),
    (&["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"], &["typescript-language-server", "--stdio"], "npm install -g typescript-language-server typescript"),
    (&["go"], &["gopls"], "go install golang.org/x/tools/gopls@latest"),
    (&["c", "h", "cc", "cpp", "cxx", "hpp", "hh"], &["clangd"], "your package manager has it in clangd, clang or clang-tools-extra"),
];

/// How long an edit waits for diagnostics once the server is idle, and at most in all
/// (a cold server indexes the project first, and reports nothing useful until then).
const WAIT: Duration = Duration::from_secs(8);
const MAX_WAIT: Duration = Duration::from_secs(60);
/// After the first diagnostics arrive, how long to wait for more (a server may send
/// its own checks first and the compiler's later).
const QUIET: Duration = Duration::from_millis(1500);
const MAX_SHOWN: usize = 15;

pub struct Lsp {
    root: PathBuf,
    /// Keyed by the server's command; None once a server failed to start.
    servers: tokio::sync::Mutex<HashMap<&'static str, Option<Arc<Server>>>>,
}

struct Server {
    name: &'static str,
    stdin: tokio::sync::Mutex<tokio::process::ChildStdin>,
    /// uri -> (version it was published for, diagnostics)
    diags: Mutex<HashMap<String, (Option<i64>, Vec<Value>)>>,
    changed: Notify,
    /// Work the server says is running (`$/progress` tokens, rust-analyzer's status).
    /// Diagnostics sent meanwhile can be empty only because indexing isn't done.
    busy: Mutex<std::collections::HashSet<String>>,
    /// The server answers `textDocument/diagnostic` (LSP 3.17 pull). rust-analyzer
    /// publishes only a file's first diagnostics and expects pulls after that.
    pull: std::sync::atomic::AtomicBool,
    /// Our requests waiting for an answer, by id.
    pending: Mutex<HashMap<i64, tokio::sync::oneshot::Sender<Value>>>,
    next_id: std::sync::atomic::AtomicI64,
    versions: Mutex<HashMap<String, i64>>,
    /// The last text checked per uri and what came back: servers don't republish for
    /// an unchanged file.
    last: Mutex<HashMap<String, (String, Option<String>)>>,
    _child: tokio::process::Child,
}

fn language_id(ext: &str) -> &'static str {
    match ext {
        "rs" => "rust",
        "py" | "pyi" => "python",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "typescriptreact",
        "jsx" => "javascriptreact",
        "js" | "mjs" | "cjs" => "javascript",
        "go" => "go",
        "c" | "h" => "c",
        _ => "cpp",
    }
}

fn uri(p: &Path) -> String {
    // ponytail: spaces only; a percent-encoder when paths with other reserved characters show up.
    format!("file://{}", p.display()).replace(' ', "%20")
}

fn on_path(bin: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(bin).is_file()))
}

/// The servers a trusted folder's sessions can start on this computer.
pub fn installed() -> Vec<&'static str> {
    known().filter(|(.., how)| how.is_none()).map(|(bin, ..)| bin).collect()
}

/// Every server Telar can use: its command, the file types it checks, and for one that isn't
/// on PATH how to install it.
// ponytail: rustup puts a rust-analyzer on PATH even without the component, which counts as
// installed here; run it with --version if that confuses people.
pub fn known() -> impl Iterator<Item = (&'static str, &'static [&'static str], Option<&'static str>)> {
    SERVERS.iter().map(|(exts, cmd, how)| (cmd[0], *exts, (!on_path(cmd[0])).then_some(*how)))
}

impl Lsp {
    pub fn new(root: PathBuf) -> Self {
        Self { root, servers: Default::default() }
    }

    /// The errors a language server reports for `path` after it changed to `text`: a
    /// short block for the tool result, or None when no server covers the file or it
    /// didn't answer in time.
    pub async fn check(&self, path: &Path, text: &str) -> Option<String> {
        let ext = path.extension()?.to_str()?;
        let (_, cmd, _) = SERVERS.iter().find(|(exts, ..)| exts.contains(&ext))?;
        self.check_with(cmd, path, text).await
    }

    async fn check_with(&self, cmd: &[&'static str], path: &Path, text: &str) -> Option<String> {
        let ext = path.extension()?.to_str()?;
        self.server(cmd).await?.check(path, text, ext).await
    }

    /// Starts the server for `path`'s language in the background, so it has indexed
    /// the project by the time the model edits a file it read.
    pub fn warm(self: &Arc<Self>, path: &Path) {
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else { return };
        let Some((_, cmd, _)) = SERVERS.iter().find(|(exts, ..)| exts.contains(&ext)) else { return };
        let me = self.clone();
        tokio::spawn(async move { me.server(cmd).await });
    }

    async fn server(&self, cmd: &[&'static str]) -> Option<Arc<Server>> {
        let mut servers = self.servers.lock().await;
        if let Some(s) = servers.get(cmd[0]) {
            return s.clone();
        }
        let s = if on_path(cmd[0]) { start(cmd, &self.root).await } else { None };
        servers.insert(cmd[0], s.clone());
        s
    }
}

async fn send(stdin: &tokio::sync::Mutex<tokio::process::ChildStdin>, msg: Value) -> Option<()> {
    let body = msg.to_string();
    let mut w = stdin.lock().await;
    w.write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes()).await.ok()?;
    w.flush().await.ok()
}

/// Starts a server and completes the `initialize` handshake.
async fn start(cmd: &[&'static str], root: &Path) -> Option<Arc<Server>> {
    let mut child = tokio::process::Command::new(cmd[0])
        .args(&cmd[1..])
        .current_dir(root)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let stdin = tokio::sync::Mutex::new(child.stdin.take()?);
    let mut out = BufReader::new(child.stdout.take()?);
    let server = Arc::new(Server { name: cmd[0], stdin, diags: Default::default(), changed: Notify::new(), busy: Default::default(), pull: Default::default(), pending: Default::default(), next_id: 2.into(), versions: Default::default(), last: Default::default(), _child: child });
    let root_uri = uri(root);
    let init = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {
        "processId": std::process::id(),
        "rootUri": root_uri,
        "workspaceFolders": [{"uri": root_uri, "name": "project"}],
        "capabilities": {
            "textDocument": {"publishDiagnostics": {"versionSupport": true}, "synchronization": {"didSave": true}, "diagnostic": {}},
            "workspace": {"configuration": true, "workspaceFolders": true},
            "window": {"workDoneProgress": true},
            "experimental": {"serverStatusNotification": true},
        },
    }});
    send(&server.stdin, init).await?;
    // Read until the initialize answer; the reader task takes over after that.
    let initialized = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let m = read(&mut out).await?;
            if m["id"] == 1 && m.get("method").is_none() {
                server.pull.store(m["result"]["capabilities"].get("diagnosticProvider").is_some(), std::sync::atomic::Ordering::Relaxed);
                return Some(());
            }
            reply(&server, &m).await;
        }
    });
    initialized.await.ok()??;
    send(&server.stdin, json!({"jsonrpc": "2.0", "method": "initialized", "params": {}})).await?;
    let s = server.clone();
    tokio::spawn(async move {
        while let Some(m) = read(&mut out).await {
            if m["method"] == "textDocument/publishDiagnostics" {
                let p = &m["params"];
                let (list, version) = (p["diagnostics"].as_array().cloned().unwrap_or_default(), p["version"].as_i64());
                let mut d = s.diags.lock().unwrap();
                let key = p["uri"].as_str().unwrap_or("").to_string();
                // A late answer for an older version doesn't replace a newer one.
                if !matches!((d.get(&key), version), (Some((Some(old), _)), Some(v)) if v < *old) {
                    d.insert(key, (version, list));
                }
                drop(d);
                s.changed.notify_waiters();
            } else if m["method"] == "$/progress" || m["method"] == "experimental/serverStatus" {
                let p = &m["params"];
                let (key, on) = match p.get("token") {
                    Some(t) => (t.to_string(), p["value"]["kind"] != "end"),
                    None => ("status".into(), p["quiescent"] == false),
                };
                let mut b = s.busy.lock().unwrap();
                if on { b.insert(key) } else { b.remove(&key) };
                drop(b);
                s.changed.notify_waiters();
            } else if let (Some(id), None) = (m["id"].as_i64(), m.get("method")) {
                if let Some(tx) = s.pending.lock().unwrap().remove(&id) {
                    let _ = tx.send(m["result"].clone());
                }
            } else {
                reply(&s, &m).await;
            }
        }
    });
    Some(server)
}

/// Answers a request from the server (configuration, progress, registration) so it
/// doesn't wait on us. Notifications need no answer.
async fn reply(s: &Server, m: &Value) {
    let (Some(id), Some(method)) = (m.get("id"), m["method"].as_str()) else { return };
    let result = match method {
        "workspace/configuration" => Value::Array(vec![Value::Null; m["params"]["items"].as_array().map_or(1, |i| i.len())]),
        _ => Value::Null,
    };
    let _ = send(&s.stdin, json!({"jsonrpc": "2.0", "id": id, "result": result})).await;
}

/// One message: headers, a blank line, then Content-Length bytes of JSON.
async fn read(out: &mut BufReader<tokio::process::ChildStdout>) -> Option<Value> {
    let mut len = 0;
    loop {
        let mut line = String::new();
        if out.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        let line = line.trim();
        if line.is_empty() {
            break;
        }
        if let Some(v) = line.strip_prefix("Content-Length:") {
            len = v.trim().parse().ok()?;
        }
    }
    let mut buf = vec![0; len];
    out.read_exact(&mut buf).await.ok()?;
    serde_json::from_slice(&buf).ok()
}

impl Server {
    async fn request(&self, method: &str, params: Value, timeout: Duration) -> Option<Value> {
        let id = self.next_id.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        send(&self.stdin, json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params})).await?;
        let r = tokio::time::timeout(timeout, rx).await.ok()?.ok();
        self.pending.lock().unwrap().remove(&id);
        r
    }

    async fn check(&self, path: &Path, text: &str, ext: &str) -> Option<String> {
        let u = uri(path);
        if let Some((t, r)) = self.last.lock().unwrap().get(&u) {
            if t == text {
                return r.clone();
            }
        }
        let version = {
            let mut v = self.versions.lock().unwrap();
            let n = v.entry(u.clone()).or_insert(0);
            *n += 1;
            *n
        };
        self.diags.lock().unwrap().remove(&u);
        let doc = if version == 1 {
            json!({"jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {"textDocument": {"uri": u, "languageId": language_id(ext), "version": version, "text": text}}})
        } else {
            json!({"jsonrpc": "2.0", "method": "textDocument/didChange", "params": {"textDocument": {"uri": u, "version": version}, "contentChanges": [{"text": text}]}})
        };
        send(&self.stdin, doc).await?;
        // Saving starts the compiler check (rust-analyzer's cargo check, for one).
        send(&self.stdin, json!({"jsonrpc": "2.0", "method": "textDocument/didSave", "params": {"textDocument": {"uri": u}, "text": text}})).await?;

        // Done once diagnostics for this version arrived while the server was idle and
        // nothing more came for QUIET; or WAIT after the server went idle; or MAX_WAIT.
        // A pull server is asked once it has been idle for QUIET (time for the save to
        // start its compiler check, which counts as busy).
        let pull = self.pull.load(std::sync::atomic::Ordering::Relaxed);
        let start = tokio::time::Instant::now();
        let (mut idle_since, mut seen) = (None, None);
        loop {
            let changed = self.changed.notified();
            tokio::pin!(changed);
            changed.as_mut().enable(); // registered before looking, so no wakeup is missed
            let now = tokio::time::Instant::now();
            let busy = !self.busy.lock().unwrap().is_empty();
            let fresh = !busy && matches!(self.diags.lock().unwrap().get(&u), Some((v, _)) if v.is_none_or(|v| v >= version));
            idle_since = if busy { None } else { idle_since.or(Some(now)) };
            seen = if fresh { seen.or(Some(now)) } else { None };
            let mut until = start + MAX_WAIT;
            if let Some(t) = idle_since {
                until = until.min(t + if pull { QUIET } else { WAIT });
            }
            if let Some(t) = seen {
                until = until.min(t + QUIET);
            }
            if tokio::time::timeout_at(until, changed).await.is_err() {
                break;
            }
            if seen.is_some() {
                seen = Some(tokio::time::Instant::now()); // more arrived: wait for quiet again
            }
        }
        let published = self.diags.lock().unwrap().get(&u).filter(|(v, _)| v.is_none_or(|v| v >= version)).map(|(_, list)| list.clone());
        let pulled = if pull { self.request("textDocument/diagnostic", json!({"textDocument": {"uri": u}}), WAIT).await.and_then(|r| r["items"].as_array().cloned()) } else { None };
        let r = match (pulled, published) {
            (None, None) => None,
            (a, b) => {
                let mut all: Vec<Value> = a.into_iter().chain(b).flatten().collect();
                // The pulled and published lists repeat each other, sometimes in other words
                // (rust-analyzer's "mismatched types" and cargo's "expected i32, found String"),
                // so one diagnostic per position.
                let mut keys = std::collections::HashSet::new();
                all.retain(|d| keys.insert(d["range"]["start"].to_string()));
                Some(format_diags(self.name, path, &all))
            }
        };
        if r.is_some() {
            self.last.lock().unwrap().insert(u, (text.to_string(), r.clone()));
        }
        r
    }
}

/// Errors in full (up to a limit), warnings as a count.
fn format_diags(server: &str, path: &Path, list: &[Value]) -> String {
    let errors: Vec<&Value> = list.iter().filter(|d| d["severity"].as_i64().unwrap_or(1) == 1).collect();
    let warnings = list.iter().filter(|d| d["severity"] == 2).count();
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let warn = if warnings > 0 { format!(" ({warnings} warning{})", if warnings == 1 { "" } else { "s" }) } else { String::new() };
    if errors.is_empty() {
        return format!("{server}: no errors in {name}{warn}.");
    }
    let mut s = format!("{server} reports {} error{} in {name}{warn}:", errors.len(), if errors.len() == 1 { "" } else { "s" });
    for d in errors.iter().take(MAX_SHOWN) {
        let line = d["range"]["start"]["line"].as_u64().unwrap_or(0) + 1;
        let col = d["range"]["start"]["character"].as_u64().unwrap_or(0) + 1;
        let msg = d["message"].as_str().unwrap_or("").lines().next().unwrap_or("");
        s.push_str(&format!("\n  {line}:{col} {msg}"));
    }
    if errors.len() > MAX_SHOWN {
        s.push_str(&format!("\n  … and {} more", errors.len() - MAX_SHOWN));
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn talks_to_a_server_and_waits_for_fresh_diagnostics() {
        let d = tempfile::tempdir().unwrap();
        let fake: &'static str = Box::leak(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/fake_lsp.py").to_string().into_boxed_str());
        let lsp = Lsp::new(d.path().into());
        let f = d.path().join("main.rs");
        let cmd: &'static [&'static str] = Box::leak(vec!["python3", fake].into_boxed_slice());
        // The fake reports one error per line containing BAD, for the version it was sent.
        assert_eq!(lsp.check_with(cmd, &f, "fn main() {}\n").await.as_deref(), Some("python3: no errors in main.rs."));
        assert_eq!(lsp.check_with(cmd, &f, "ok\nBAD one\nBAD two\n").await.as_deref(), Some("python3 reports 2 errors in main.rs:\n  2:1 BAD one\n  3:1 BAD two"));
        assert_eq!(lsp.check_with(&["no-such-server-xyz"], &f, "x").await, None);
        // A pull server publishes only the first version; later ones are asked for.
        let pull = Lsp::new(d.path().into());
        let cmd: &'static [&'static str] = Box::leak(vec!["python3", fake, "--pull"].into_boxed_slice());
        assert_eq!(pull.check_with(cmd, &f, "BAD one\n").await.as_deref(), Some("python3 reports 1 error in main.rs:\n  1:1 BAD one"));
        assert_eq!(pull.check_with(cmd, &f, "fine\nBAD two\n").await.as_deref(), Some("python3 reports 1 error in main.rs:\n  2:1 BAD two"));
    }

    #[test]
    fn formats_errors_and_counts_warnings() {
        let d = |sev: i64, line: u64, msg: &str| json!({"severity": sev, "message": msg, "range": {"start": {"line": line, "character": 4}}});
        let p = Path::new("/p/src/main.rs");
        assert_eq!(format_diags("rust-analyzer", p, &[d(2, 1, "unused")]), "rust-analyzer: no errors in main.rs (1 warning).");
        assert_eq!(format_diags("rust-analyzer", p, &[d(1, 9, "mismatched types\nexpected i32"), d(2, 1, "unused")]), "rust-analyzer reports 1 error in main.rs (1 warning):\n  10:5 mismatched types");
    }
}
