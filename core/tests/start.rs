//! What `telar run`, the app and `telar acp` share when they start a session (`start.rs`).
//! One test, because it sets the environment for its whole process.

use serde_json::json;
use std::path::Path;
use telar::perm::Mode;
use telar::session::{Ev, Session, data_home};
use telar::start::Setup;
use telar::workspace::{Guest, Workspace};
use telar::worktree::Worktree;

fn git(dir: &Path, args: &[&str]) {
    let mut c = std::process::Command::new("git");
    assert!(c.arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false"]).args(args).status().unwrap().success());
}

#[tokio::test]
async fn a_start_carries_the_conversation_and_a_failed_one_leaves_nothing() {
    let t = tempfile::tempdir().unwrap();
    unsafe {
        std::env::set_var("TELAR_HOME", t.path().join("data"));
        std::env::set_var("TELAR_OFF", "user"); // the config folder is one inside TELAR_HOME
        std::env::set_var("TELAR_MANAGED", t.path().join("none.toml"));
        std::env::set_var("TELAR_NO_KEYRING", "1");
    }
    let proj = t.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    std::fs::write(proj.join("a.txt"), "a\n").unwrap();
    let script = t.path().join("script.json");
    std::fs::write(&script, "[]").unwrap();
    let open = || {
        let mut s = Setup::open(Workspace::new(&proj).unwrap(), Mode::Ask, false).unwrap();
        s.settings.model = Some(format!("script/{}", script.display()));
        s
    };
    let sessions = || std::fs::read_dir(data_home().join("sessions")).map_or(0, |d| d.count());

    // Not a git repository, so there is no worktree to make.
    assert!(open().begin(Some(("x", None))).is_err());
    assert_eq!(sessions(), 0);
    git(&proj, &["init", "-q"]);
    git(&proj, &["add", "-A"]);
    git(&proj, &["commit", "-qm", "init"]);
    // A subfolder that the worktree wouldn't have.
    let refs = || String::from_utf8(std::process::Command::new("git").arg("-C").arg(&proj).args(["branch", "--list", "telar/*"]).output().unwrap().stdout).unwrap();
    std::fs::create_dir_all(proj.join("new/sub")).unwrap();
    let below = || {
        let mut s = open();
        s.ws = Workspace::new(proj.join("new/sub")).unwrap();
        s
    };
    let e = below().begin(Some(("x", None))).err().unwrap().to_string();
    assert!(e.contains("the folder new/sub isn't in the last commit") && e.contains("Commit it first"), "{e}");
    assert_eq!((sessions(), Worktree::list().len(), refs().as_str()), (0, 0, ""));
    assert!(std::fs::read_dir(telar::worktree::root()).map_or(true, |mut d| d.next().is_none()));
    std::fs::write(proj.join("new/sub/b.txt"), "b\n").unwrap();
    git(&proj, &["add", "-A"]);
    git(&proj, &["commit", "-qm", "sub"]);
    let w = below().begin(Some(("x", None))).unwrap().worktree.unwrap();
    assert!(w.cwd.ends_with("new/sub") && w.cwd.join("b.txt").is_file());
    w.trash().unwrap();
    std::fs::remove_dir_all(data_home().join("sessions")).unwrap();

    let first = open().begin(Some(("x", None))).unwrap();
    let dir = first.session.dir.clone();
    let mut seen = vec![];
    let (mut agent, _, _) = first.agent(" x ", &mut |e| seen.push(e.clone())).await.unwrap();
    assert!(matches!(&seen[..], [Ev::SessionStart { repo: Some(_), .. }]), "{seen:?}");
    agent.emit(Ev::User { text: "remember 41".into(), images: vec![], note: false }, &mut |_| {}).unwrap();

    // A worktree isn't mounted in the project's container.
    let mut s = open();
    s.prior = Some(dir.clone());
    s.ws.guest = Some(Guest { cli: "podman".into(), id: "x".into(), path: "/app".into() });
    assert!(s.begin(None).err().unwrap().to_string().contains("container"));

    // A log that can't be read is an error, not a conversation that starts from nothing.
    let bad = t.path().join("bad");
    std::fs::create_dir(&bad).unwrap();
    std::fs::write(bad.join("events.jsonl"), "{\"type\":\"us").unwrap();
    let mut s = open();
    s.prior = Some(bad);
    assert!(s.begin(None).is_err());
    assert_eq!((sessions(), Worktree::list().len()), (1, 1));

    // Two sets of MCP servers, each too big to show in full, make one list of tools. The
    // configured server wins over the client's of the same name.
    let py = std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mcp_echo.py")).unwrap();
    std::fs::write(t.path().join("many.py"), py.replace("for line in sys.stdin", "TOOLS = [dict(TOOLS[0], name=f'e{i}') for i in range(20)]\nfor line in sys.stdin")).unwrap();
    let spec = json!({"command": "python3", "args": [t.path().join("many.py")]});
    std::fs::create_dir_all(telar::perm::config_home()).unwrap();
    std::fs::write(telar::perm::config_home().join("mcp.json"), json!({"mcpServers": {"own": spec}}).to_string()).unwrap();
    let mut s = open();
    s.prior = Some(dir);
    let server = |name: &str, spec| telar::mcp::Config { name: name.into(), spec, source: "the editor".into() };
    s.servers = vec![server("own", json!({"command": "/nowhere"})), server("editor", spec)];
    let started = s.begin(None).unwrap();
    assert_eq!(Worktree::list()[0].id, started.session.id, "it goes on in the worktree");
    let (agent, _, _) = started.agent("more", &mut |_| {}).await.unwrap();
    assert!(matches!(&agent.msgs[..], [telar::providers::Msg::User(t, _)] if t == "remember 41"));
    assert_eq!((agent.system.matches("# Deferred tools").count(), agent.system.matches("- mcp__own__e7:").count(), agent.system.matches("- mcp__editor__e7:").count()), (1, 1, 1));
    let log = Session::read(&agent.session.dir).unwrap();
    assert!(matches!(&log[..], [Ev::SessionStart { from: Some(_), .. }, Ev::User { .. }, Ev::Status { .. }, Ev::Mcp { ok: true, .. }, Ev::Mcp { ok: true, .. }]), "{log:?}");
}
