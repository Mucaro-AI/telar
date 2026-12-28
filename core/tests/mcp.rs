//! MCP servers that stop: restarts, calls that may have had an effect, and no leftovers.

use serde_json::json;
use std::path::Path;
use telar::mcp::{Config, Mcp};

fn flaky(log: &Path, extra: &[&str]) -> Config {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mcp_flaky.py");
    let mut args = vec![json!(script), json!(log)];
    args.extend(extra.iter().map(|a| json!(a)));
    Config { name: "flaky".into(), spec: json!({"command": "python3", "args": args}), source: "test".into() }
}

fn lines(log: &Path, file: &str) -> Vec<String> {
    std::fs::read_to_string(log.join(file)).unwrap_or_default().lines().map(String::from).collect()
}

#[tokio::test]
async fn a_stopped_server_comes_back_without_repeating_what_may_have_happened() {
    let d = tempfile::tempdir().unwrap();
    let mcp = Mcp::connect(&[flaky(d.path(), &[])], d.path()).await;
    let call = async |tool: &str| mcp.call(&format!("mcp__flaky__{tool}"), &json!({})).await.map(|(ok, text, _)| (ok, text));
    assert_eq!(call("ok").await.unwrap(), (true, "ok done".into()));

    // It stopped during a call that may have done something: said so, not repeated.
    let e = call("die").await.unwrap_err().to_string();
    assert!(e.contains("may or may not have taken effect"), "{e}");
    assert_eq!(lines(d.path(), "calls"), ["ok", "die"]);
    // The next call starts it again.
    assert_eq!(call("ok").await.unwrap(), (true, "ok done".into()));
    assert_eq!(lines(d.path(), "starts").len(), 2);

    // A read-only call is repeated, once.
    assert_eq!(call("peek").await.unwrap(), (true, "peek done".into()));
    assert_eq!(lines(d.path(), "calls"), ["ok", "die", "ok", "peek", "peek"]);

    // One that no longer starts is given up on, and later calls don't try again.
    call("die").await.unwrap_err();
    std::fs::write(d.path().join("broken"), "").unwrap();
    let before = lines(d.path(), "starts").len();
    let e = call("ok").await.unwrap_err().to_string();
    assert!(e.contains("gone for the rest of this session"), "{e}");
    assert_eq!(lines(d.path(), "starts").len(), before + 3);
    assert!(call("peek").await.unwrap_err().to_string().contains("gone"));
    assert_eq!(lines(d.path(), "starts").len(), before + 3);
}

/// `telar run` exits right after its session ends, before rmcp's own cleanup gets to run.
#[test]
fn a_hung_server_does_not_outlive_the_run() {
    let t = tempfile::tempdir().unwrap();
    let (log, conf) = (t.path().join("log"), t.path().join("config/telar"));
    std::fs::create_dir_all(&log).unwrap();
    std::fs::create_dir_all(&conf).unwrap();
    std::fs::write(conf.join("mcp.json"), json!({"mcpServers": {"flaky": flaky(&log, &["stubborn"]).spec}}).to_string()).unwrap();
    std::fs::write(t.path().join("s.json"), json!([[{"text_delta": "Done."}]]).to_string()).unwrap();
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_telar"))
        .env("TELAR_HOME", t.path().join("data")).env("XDG_CONFIG_HOME", t.path().join("config")).env("HOME", t.path()).env("TELAR_NO_KEYRING", "1")
        .args(["run", "-m", &format!("script/{}", t.path().join("s.json").display()), "--cwd"]).arg(&log).arg("hi")
        .output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let pid = lines(&log, "starts").pop().expect("the server started");
    let alive = || std::process::Command::new("kill").args(["-0", &pid]).stderr(std::process::Stdio::null()).status().unwrap().success();
    for _ in 0..60 {
        if !alive() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _ = std::process::Command::new("kill").args(["-KILL", &pid]).status();
    panic!("server {pid} outlived the run");
}

/// Why a server didn't start is on its stderr, often with more after it.
#[tokio::test]
async fn a_server_that_does_not_start_says_why() {
    let c = Config { name: "db".into(), spec: json!({"command": "sh", "args": ["-c", "echo 'Error: DATABASE_URL is not set' >&2; echo 'at main.js:3' >&2; exit 1"]}), source: "test".into() };
    let mcp = Mcp::connect(&[c], Path::new("/")).await;
    let e = mcp.status[0].error.clone().unwrap();
    assert!(e.ends_with("Error: DATABASE_URL is not set"), "{e}");
}
