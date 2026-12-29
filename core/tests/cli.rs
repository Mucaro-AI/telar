//! The `telar` binary end to end, driven by a scripted model file (`script/<path>`).

use serde_json::json;
use std::path::{Path, PathBuf};
use std::process::Command;

fn telar(home: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_telar"));
    c.env("HOME", home).env("TELAR_HOME", home.join("data")).env("XDG_CONFIG_HOME", home.join("config")).env_remove("TELAR_MODEL").env("TELAR_NO_KEYRING", "1");
    c
}

/// Writes a script: turn 1 edits greet.txt, turn 2 finishes.
fn script(dir: &Path) -> String {
    let turns = json!([
        [{"tool_call": {"id": "1", "name": "edit", "args_json": json!({"path": "greet.txt", "old_string": "hello", "new_string": "hola"}).to_string()}}],
        [{"text_delta": "Done: the greeting now says hola."}, {"usage": {"input": 100, "cached": 50, "output": 10, "cost": 0.001}}]
    ]);
    let p = dir.join("script.json");
    std::fs::write(&p, turns.to_string()).unwrap();
    format!("script/{}", p.display())
}

#[test]
fn run_json_then_undo() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    let out = telar(t.path()).args(["run", "--json", "-m", &script(t.path()), "--cwd"]).arg(&proj).arg("say hola").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let types: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()["type"].as_str().unwrap().to_string()).collect();
    assert!(types.contains(&"checkpoint".to_string()) && types.last().unwrap() == "done", "{types:?}");
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hola\n");

    // `last` is the folder's own latest session, never one of another folder.
    let undo = |dir: &Path, args: &[&str]| telar(t.path()).current_dir(dir).arg("undo").args(args).output().unwrap();
    let out = undo(t.path(), &[]);
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("give its id"), "{}", String::from_utf8_lossy(&out.stderr));
    let out = undo(&proj, &[]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hello\n");

    // An undo can be taken back, and that too: turn 0 is always the latest.
    for want in ["hola\n", "hello\n", "hola\n", "hello\n"] {
        assert!(undo(&proj, &["--turn", "0"]).status.success());
        assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), want);
    }

    // A session that goes on from it holds its checkpoints too; undo takes back only its own work.
    std::fs::write(proj.join("greet.txt"), "hello\nmine\n").unwrap();
    assert!(telar(t.path()).args(["run", "--resume", "last", "-m", &script(t.path()), "--cwd"]).arg(&proj).arg("again").output().unwrap().status.success());
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hola\nmine\n");
    assert!(undo(&proj, &[]).status.success());
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hello\nmine\n");
}

/// A stop from outside: the command the agent runs ends too, and the log and output are closed.
#[test]
fn a_signal_stops_the_run_and_its_command() {
    use std::process::Stdio;
    let t = tempfile::tempdir().unwrap();
    std::fs::write(t.path().join("s.json"), json!([[{"tool_call": {"id": "1", "name": "bash", "args_json": json!({"command": "sleep 60 & echo $! > pid; wait"}).to_string()}}]]).to_string()).unwrap();
    // A shell starts its background jobs with SIGINT ignored, and Telar keeps to that.
    let ignored = std::fs::read_to_string("/proc/self/status").ok().and_then(|t| u64::from_str_radix(t.lines().find_map(|l| l.strip_prefix("SigIgn:"))?.trim(), 16).ok()).unwrap_or(0);
    let int = (ignored & 2 == 0).then_some(("INT", 130));
    for (signal, code) in int.into_iter().chain([("TERM", 143)]) {
        let _ = std::fs::remove_file(t.path().join("pid"));
        let run = telar(t.path()).args(["run", "--json", "--mode", "full", "-m", &format!("script/{}", t.path().join("s.json").display()), "--cwd"]).arg(t.path()).arg("wait").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap();
        let wait = |what: &str, done: &dyn Fn() -> bool| {
            let until = std::time::Instant::now() + std::time::Duration::from_secs(20);
            while !done() {
                assert!(std::time::Instant::now() < until, "{what}");
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        let pid = || std::fs::read_to_string(t.path().join("pid")).unwrap_or_default();
        wait("the command never started", &|| pid().ends_with('\n'));
        assert!(Command::new("kill").args(["-s", signal, &run.id().to_string()]).status().unwrap().success());
        let out = run.wait_with_output().unwrap();
        assert_eq!(out.status.code(), Some(code), "{}", String::from_utf8_lossy(&out.stderr));
        let last: serde_json::Value = serde_json::from_str(String::from_utf8_lossy(&out.stdout).lines().last().unwrap()).unwrap();
        assert_eq!((&last["type"], &last["reason"]), (&json!("done"), &json!("stopped")));
        wait("the command still runs", &|| !Command::new("kill").args(["-0", pid().trim()]).stderr(Stdio::null()).status().unwrap().success());
    }
}

/// A server for `providers.toml`'s `mine` that gives each request the next of `replies` as it is, and
/// keeps the connection open after it. Returns the bodies it got.
fn mine(home: &Path, replies: Vec<String>) -> std::sync::Arc<std::sync::Mutex<Vec<serde_json::Value>>> {
    use std::io::{Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::create_dir_all(home.join("config/telar")).unwrap();
    std::fs::write(home.join("config/telar/providers.toml"), format!("[mine]\nbase_url = \"http://{}/v1\"\ncontext = 50000\n", l.local_addr().unwrap())).unwrap();
    let got = std::sync::Arc::new(std::sync::Mutex::new(vec![]));
    let bodies = got.clone();
    std::thread::spawn(move || {
        let mut open = vec![];
        for reply in replies {
            let (mut s, _) = l.accept().unwrap();
            let (mut raw, mut buf) = (vec![], [0; 65536]);
            let body = loop {
                let n = s.read(&mut buf).unwrap();
                raw.extend_from_slice(&buf[..n]);
                let at = raw.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
                if let Some(v) = at.and_then(|i| serde_json::from_slice(&raw[i..]).ok()) {
                    break v;
                }
            };
            bodies.lock().unwrap().push(body);
            s.write_all(reply.as_bytes()).unwrap();
            open.push(s);
        }
        std::thread::park();
    });
    got
}

/// Runs `args` with --json until an event `until` accepts, then sends TERM: the events and the exit code.
fn terminate_at(home: &Path, args: &[&str], until: impl Fn(&serde_json::Value) -> bool) -> (Vec<serde_json::Value>, Option<i32>) {
    use std::io::BufRead;
    use std::process::Stdio;
    let mut run = telar(home).args(["run", "--json", "-m", "mine/m", "--cwd"]).arg(home).args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().unwrap();
    let mut evs = vec![];
    for line in std::io::BufReader::new(run.stdout.take().unwrap()).lines() {
        let e = serde_json::from_str(&line.unwrap()).unwrap();
        if until(&e) {
            assert!(Command::new("kill").arg(run.id().to_string()).status().unwrap().success());
        }
        evs.push(e);
    }
    (evs, run.wait().unwrap().code())
}

const SSE: &str = "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n";

/// What the model had written when it was stopped stays in the conversation, and what the provider
/// had counted by then in the totals.
#[test]
fn a_stop_in_the_middle_of_a_reply_keeps_it() {
    let t = tempfile::tempdir().unwrap();
    let chunk = |v: serde_json::Value| format!("data: {v}\n\n");
    let half = [
        json!({"choices": [], "usage": {"prompt_tokens": 1000, "completion_tokens": 1}}),
        json!({"choices": [{"delta": {"content": "Half an answer, and "}}]}),
        json!({"choices": [{"delta": {"tool_calls": [{"index": 0, "id": "c1", "function": {"name": "bash", "arguments": "{\"comm"}}]}}]}),
    ].map(chunk).concat();
    let whole = chunk(json!({"choices": [{"delta": {"content": "The rest."}, "finish_reason": "stop"}]})) + "data: [DONE]\n\n";
    let got = mine(t.path(), vec![format!("{SSE}{half}"), format!("{SSE}{whole}")]);
    let (evs, code) = terminate_at(t.path(), &["explain"], |e| e["type"] == "text_delta");
    assert_eq!(code, Some(143));
    let said: Vec<_> = evs.iter().filter(|e| e["type"] == "assistant").collect();
    assert_eq!(said, [&json!({"type": "assistant", "text": "Half an answer, and", "calls": [], "stopped": true})]);
    let done = evs.last().unwrap();
    // The output is the provider's count plus an estimate of what came after it.
    assert_eq!((&done["reason"], &done["turns"], &done["input"], &done["output"]), (&json!("stopped"), &json!(1), &json!(1000), &json!(6)), "{done}");

    terminate_at(t.path(), &["--resume", "last", "go on"], |e| e["type"] == "text_delta");
    let sent = got.lock().unwrap()[1]["messages"].clone();
    let sent: Vec<_> = sent.as_array().unwrap()[1..].iter().map(|m| (m["role"].as_str().unwrap(), m["content"].as_str().unwrap().lines().last().unwrap(), m["tool_calls"].is_null())).collect();
    assert_eq!(sent, [("user", "explain", true), ("assistant", "Half an answer, and", true), ("user", "go on", true)]);
}

/// A server that is busy: what it said and how long the wait is, at once, and a stop ends the wait.
#[test]
fn a_wait_for_another_try_is_announced_and_can_be_stopped() {
    let t = tempfile::tempdir().unwrap();
    mine(t.path(), vec!["HTTP/1.1 429 Too Many Requests\r\nretry-after: 45\r\ncontent-length: 9\r\n\r\nslow down".into()]);
    let start = std::time::Instant::now();
    let (evs, code) = terminate_at(t.path(), &["hi"], |e| e["type"] == "retry");
    assert!(code == Some(143) && start.elapsed().as_secs() < 30, "{code:?} after {:?}", start.elapsed());
    let retry = evs.iter().find(|e| e["type"] == "retry").unwrap();
    assert!(retry["wait"] == 45 && retry["error"].as_str().unwrap().starts_with("HTTP 429") && retry["error"].as_str().unwrap().ends_with("slow down"), "{retry}");
    assert_eq!(evs.last().unwrap()["reason"], "stopped");

    // The same in words.
    mine(t.path(), vec!["HTTP/1.1 503 Service Unavailable\r\ncontent-length: 4\r\n\r\nbusy".into()]);
    let mut run = telar(t.path()).args(["run", "-m", "mine/m", "--cwd"]).arg(t.path()).arg("hi").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    let err = std::io::BufRead::lines(std::io::BufReader::new(run.stderr.take().unwrap())).map(|l| l.unwrap()).find(|l| l.contains("reply")).unwrap_or_default();
    run.kill().unwrap();
    run.wait().unwrap();
    assert!(err.contains("no complete reply yet (HTTP 503 Service Unavailable from 127.0.0.1") && err.contains(": busy), trying again in 2 s"), "{err}");
}

/// The runs of an arena are told to end, and end as a run on its own does.
#[cfg(unix)]
#[test]
fn an_arena_that_is_interrupted_stops_its_runs() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    std::fs::write(proj.join("a.txt"), "a\n").unwrap();
    git(&proj, &["init", "-q"]);
    git(&proj, &["add", "-A"]);
    git(&proj, &["commit", "-qm", "init"]);
    let half = format!("{SSE}data: {}\n\n", json!({"choices": [{"delta": {"content": "Half"}}]}));
    let got = mine(t.path(), vec![half.clone(), half]);
    let run = telar(t.path()).args(["arena", "-m", "mine/m", "-m", "mine/m", "--cwd"]).arg(&proj).arg("explain").stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null()).spawn().unwrap();
    while got.lock().unwrap().len() < 2 {
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    std::thread::sleep(std::time::Duration::from_millis(300));
    assert!(Command::new("kill").args(["-INT", &run.id().to_string()]).status().unwrap().success());
    let out = run.wait_with_output().unwrap();
    let table = String::from_utf8_lossy(&out.stdout);
    assert_eq!((out.status.code(), table.matches(" stopped ").count()), (Some(130), 2), "{table}");
}

/// What only reading the output or a look at the config files shows.
#[test]
fn output_reads_as_lines_and_broken_config_is_named() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir_all(t.path().join("config/telar")).unwrap();
    std::fs::create_dir_all(proj.join(".claude")).unwrap();
    std::fs::write(proj.join(".claude/settings.json"), "{\"hooks\": {},}").unwrap();
    std::fs::write(proj.join(".mcp.json"), "{").unwrap();
    std::fs::write(t.path().join("config/telar/settings.toml"), "max_cst = 1\n[permissions]\nalow = []\n[projects.\"/p/app\"]\nmodel = \"a/b\"\n[projects.\"/p/app\".permissions]\ndney = []\n").unwrap();
    std::fs::write(t.path().join("s.json"), json!([
        [{"text_delta": "Looking."}, {"tool_call": {"id": "1", "name": "glob", "args_json": "{\"pattern\": \"*\"}"}}],
        [{"text_delta": "Done."}],
    ]).to_string()).unwrap();
    let model = format!("script/{}", t.path().join("s.json").display());
    let run = |args: &[&str]| telar(t.path()).current_dir(&proj).args(args).output().unwrap();
    let all = |o: &std::process::Output| String::from_utf8_lossy(&[o.stdout.clone(), o.stderr.clone()].concat()).into_owned();
    let out = run(&["run", "-m", &model, "hi"]);
    assert_eq!(String::from_utf8_lossy(&out.stdout), "Looking.\nDone.\n");
    let err = all(&out);
    assert!(err.contains("max_cst") && err.contains("permissions.alow") && err.contains("projects.\"/p/app\".model does nothing") && err.contains("projects.\"/p/app\".permissions.dney does nothing") && !err.contains(".mcp.json"), "{err}");
    let err = all(&run(&["run", "--trust", "-m", &model, "hi"]));
    assert!(err.contains(".claude/settings.json is not valid JSON") && err.contains(".mcp.json is not valid JSON"), "{err}");
    run(&["trust"]);
    let doctor = run(&["doctor"]);
    assert!(all(&doctor).contains("max_cst") && doctor.status.code() == Some(1) && all(&run(&["mcp", "list"])).contains(".mcp.json is not valid JSON"));

    // A missing key shows before there is a session to leave behind.
    let sessions = || std::fs::read_dir(t.path().join("data/sessions")).unwrap().count();
    let before = sessions();
    let out = telar(t.path()).current_dir(&proj).env_remove("ANTHROPIC_API_KEY").args(["run", "-m", "anthropic/x", "hi"]).output().unwrap();
    assert!(!out.status.success() && all(&out).contains("telar connect anthropic"), "{}", all(&out));
    assert_eq!(sessions(), before);

    // A reader that stops early, like `head`, is no crash.
    let mut c = telar(t.path()).arg("sessions").stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
    drop(c.stdout.take());
    let out = c.wait_with_output().unwrap();
    assert!(out.stderr.is_empty() && out.status.code() == Some(141), "{out:?}");
}

#[test]
fn run_sends_images_and_checks_them_first() {
    let t = tempfile::tempdir().unwrap();
    let (a, b, svg) = (t.path().join("a.png"), t.path().join("b"), t.path().join("c.png"));
    std::fs::write(&a, telar::image::sample(40)).unwrap();
    std::fs::write(&b, telar::image::sample(41)).unwrap();
    std::fs::write(&svg, "<svg/>").unwrap();
    std::fs::create_dir(t.path().join("proj")).unwrap();
    let model = script(t.path());
    let run = |images: &[&Path]| {
        let mut c = telar(t.path());
        c.args(["run", "--json", "-m", &model, "--mode", "plan", "--cwd"]).arg(t.path().join("proj"));
        images.iter().for_each(|i| { c.arg("--image").arg(i); });
        c.arg("look").output().unwrap()
    };
    let out = run(&[&a, &b]);
    let user = String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str::<serde_json::Value>(l).unwrap()).find(|e| e["type"] == "user").unwrap();
    assert_eq!(user["images"].as_array().unwrap().len(), 2, "{user}");
    let out = run(&[&a, &svg]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && err.contains("c.png") && err.contains("only PNG, JPEG, WebP and GIF"), "{err}");
}

#[test]
fn eval_grades_resumes_and_reports() {
    let t = tempfile::tempdir().unwrap();
    for (name, check) in [("good", "grep -q hola greet.txt"), ("bad", "grep -q adios greet.txt")] {
        let d = t.path().join("tasks").join(name);
        std::fs::create_dir_all(d.join("repo")).unwrap();
        std::fs::write(d.join("repo/greet.txt"), "hello\n").unwrap();
        std::fs::write(d.join("task.toml"), format!("prompt = \"say hola\"\ncheck = {check:?}\nexpect = \"hola\"\n")).unwrap();
    }
    let model = script(t.path());
    let eval = || telar(t.path()).args(["eval", "--runs", "2", "--workers", "2", "-m", &model, "--out"]).arg(t.path().join("out")).arg(t.path().join("tasks")).output().unwrap();
    let out = eval();
    let report = String::from_utf8_lossy(&out.stdout);
    assert_eq!(out.status.code(), Some(4), "not every attempt passed\n{report}");
    assert!(report.contains("success 2/4 (50%) · pass^k 1/2 tasks"), "{report}");
    assert!(t.path().join("out/work/bad-r1/greet.txt").exists(), "failed attempts keep their folder");
    assert!(!t.path().join("out/work/good-r1").exists());

    let again = eval();
    assert_eq!(String::from_utf8_lossy(&again.stdout), report, "a re-run resumes instead of repeating");
    let lines = || std::fs::read_to_string(t.path().join("out/results.jsonl")).unwrap().lines().count();
    assert_eq!(lines(), 4);

    // A tree to try out is used, and what ran without it, or before it changed,
    // doesn't stand in for it.
    let tree = t.path().join("mine");
    std::fs::create_dir(&tree).unwrap();
    let with = |more: &[&str]| telar(t.path()).args(["eval", "--runs", "2", "-m", &model, "--tree"]).arg(&tree).args(["--out"]).arg(t.path().join("out")).arg(t.path().join("tasks")).args(more).output().unwrap();
    for (mark, n) in [("first", 8), ("second", 12)] {
        let seen = t.path().join(mark);
        std::fs::write(tree.join("hooks.json"), json!({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": format!("echo x >> {}", seen.display())}]}]}}).to_string()).unwrap();
        with(&[]);
        assert_eq!((lines(), std::fs::read_to_string(&seen).unwrap().lines().count()), (n, 4), "{mark}");
    }
    // Compared with the results of a run without it.
    let old = t.path().join("old");
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("results.jsonl"), std::fs::read_to_string(t.path().join("out/results.jsonl")).unwrap().lines().take(4).collect::<Vec<_>>().join("\n")).unwrap();
    let out = with(&["--against", old.to_str().unwrap()]);
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("2 tasks in both") && text.contains("2/4") && text.contains("+0 points"), "{text}");
    assert_eq!(lines(), 12, "nothing ran again");
    let out = with(&["--against", "/nonexistent"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("no results in /nonexistent"));
}

/// The whole search with a scripted agent, which gets the greeting right only with the first
/// candidate, and a scripted editor, whose first answer can't be used.
#[test]
fn evolve_finds_decides_applies_and_takes_out() {
    if telar::workspace::sandbox_ready().is_err() {
        return; // it refuses to run without
    }
    let t = tempfile::tempdir().unwrap();
    for n in ["a", "b", "c", "d"] {
        let d = t.path().join("tasks").join(n);
        std::fs::create_dir_all(d.join("repo")).unwrap();
        std::fs::write(d.join("repo/greet.txt"), "hello\n").unwrap();
        std::fs::write(d.join("task.toml"), format!("prompt = \"say hola, {n}\"\ncheck = \"echo the answer is hola; grep -q hola greet.txt\"\n")).unwrap();
    }
    let write = |name: &str, turns: serde_json::Value| {
        std::fs::write(t.path().join(name), turns.to_string()).unwrap();
        format!("script/{}", t.path().join(name).display())
    };
    let agent = write("agent.json", json!([
        [{"tool_call": {"id": "1", "name": "bash", "args_json": json!({"command": "case \"$TELAR_TREE\" in */1) echo hola > greet.txt;; esac"}).to_string()}}],
        [{"text_delta": "Done."}, {"usage": {"input": 100, "cached": 50, "output": 10, "cost": 0.001}}]
    ]));
    let editor = write("editor.json", json!([
        [{"text_delta": "<file path=\"hooks.json\">{}</file>"}, {"usage": {"input": 9, "cached": 0, "output": 1, "cost": 0.01}}],
        [{"text_delta": "<why>It didn't check the file.</why><file path=\"guardrails.md\">Look at the file you wrote.</file>"}, {"usage": {"input": 9, "cached": 0, "output": 1, "cost": 0.01}}]
    ]));
    let evolve = |args: &[&str]| {
        let out = telar(t.path()).arg("evolve").args(args).current_dir(t.path()).output().unwrap();
        (out.status.code(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    let run = |more: &[&str]| evolve(&[&["run", "tasks", "-m", &agent, "--editor", &editor, "--rounds", "1", "--workers", "4"], more].concat());
    let dir = || std::fs::read_dir(t.path().join("data/evolve/runs")).unwrap().next().unwrap().unwrap().path();
    let record = || serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(dir().join("run.json")).unwrap()).unwrap();

    // A project's hooks don't run: a task is as little trusted as where it came from.
    let hook = json!({"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": format!("touch {}", t.path().join("hooked").display())}]}]}});
    std::fs::create_dir(t.path().join("tasks/a/repo/.claude")).unwrap();
    std::fs::write(t.path().join("tasks/a/repo/.claude/settings.json"), hook.to_string()).unwrap();
    // Nor does a check get out, which runs what the agent wrote.
    let out = t.path().join("home/out");
    std::fs::create_dir_all(out.parent().unwrap()).unwrap();
    std::fs::write(t.path().join("tasks/b/task.toml"), format!("prompt = \"-b: say hola\"\ncheck = \"touch {0}; ls {1}/tasks > seen; grep -q hola greet.txt\"\n", out.display(), t.path().display())).unwrap();
    // The budget holds, and the same command with a higher one goes on.
    let (code, text) = run(&["--budget", "0.002"]);
    assert!(code == Some(1) && text.contains("the budget of $0.00 is spent"), "{text}");
    assert_eq!(evolve(&["apply"]).0, Some(1), "nothing to apply yet");
    let (code, text) = run(&[]);
    assert!(code == Some(0) && text.contains("Better on the held-out tasks"), "{text}");
    let r = record();
    assert_eq!((&r["best"], &r["trees"][1]["kept"], &r["step"], &r["error"]), (&json!(1), &json!(true), &json!("finished"), &json!(null)), "{r:#}");
    assert_eq!((&r["verdicts"][0]["versus"]["before"], &r["verdicts"][0]["versus"]["after"]), (&json!([0, 6]), &json!([6, 6])));
    let lines = |f: &str| std::fs::read_to_string(dir().join(f)).unwrap().lines().count();
    assert_eq!((lines("search/results.jsonl"), lines("held/results.jsonl")), (8, 12));
    assert!((r["spent"].as_f64().unwrap() - 0.04).abs() < 1e-9, "20 attempts and two answers of the editor: {}", r["spent"]);
    run(&[]);
    assert_eq!((lines("search/results.jsonl"), lines("held/results.jsonl")), (8, 12), "all of it was there already");

    assert!(!t.path().join("hooked").exists() && !out.exists(), "nothing got out");
    // Other programs' agents, and too few attempts to show anything, are refused before they cost.
    assert!(evolve(&["run", "tasks", "-m", "acp/claude"]).1.contains("outside Telar's sandbox"));
    assert!(run(&["--finals", "1"]).1.contains("can't show a difference"));
    // A task that changed makes it another search.
    let toml = t.path().join("tasks/c/task.toml");
    let was = std::fs::read_to_string(&toml).unwrap();
    std::fs::write(&toml, was.replace("say hola", "say hola now")).unwrap();
    let id = r["id"].as_str().unwrap();
    assert!(run(&["--go-on", id]).1.contains("can't go on"));
    std::fs::write(&toml, was).unwrap();
    assert_eq!(run(&["--go-on", id]).0, Some(0));
    // What more rounds may cost comes on top. After one decision, six attempts still can show something.
    let (_, text) = run(&["--more", "--budget", "0.001"]);
    let r = record();
    assert!((r["budget"].as_f64().unwrap() - 0.041).abs() < 1e-9 && r["rounds"] == 2, "{text}\n{r:#}");
    assert_eq!(r["best"], 1, "the change that was shown to be better stays");

    // Read, use, take out.
    let (_, text) = evolve(&["show"]);
    assert!(text.contains("── guardrails.md (new)") && text.contains("Look at the file you wrote."), "{text}");
    let (code, text) = evolve(&["apply"]);
    assert_eq!(code, Some(0), "{text}");
    assert!(evolve(&["apply", "--force"]).0 == Some(0) && !t.path().join("config/telar/evolved.before").exists(), "once more changes nothing");
    let proj = t.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    let system = |off: &str| {
        assert!(telar(t.path()).env("TELAR_OFF", off).args(["run", "-m", &script(t.path()), "--cwd"]).arg(&proj).arg("x").output().is_ok());
        let _ = std::fs::write(proj.join("greet.txt"), "hello\n");
        let out = telar(t.path()).args(["doctor"]).env("TELAR_OFF", off).current_dir(&proj).output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(system("").contains("evolved/guardrails.md"), "{}", system(""));
    assert!(!system("user").contains("evolved"), "evals leave it out");
    // It never stands in for a skill of the user's own.
    let config = t.path().join("config/telar");
    for (dir, meta) in [("skills", "disable-model-invocation: true"), ("evolved/skills", "tools: read")] {
        std::fs::create_dir_all(config.join(dir).join("deploy")).unwrap();
        std::fs::write(config.join(dir).join("deploy/SKILL.md"), format!("---\ndescription: x\n{meta}\n---\nx\n")).unwrap();
    }
    assert!(system("").contains("deploy (user-invoked only)"), "{}", system(""));
    std::fs::remove_dir_all(config.join("evolved/skills")).unwrap();
    // A file from elsewhere stays, and a cut-off `apply` is put right.
    let own = config.join("evolved/memory.md");
    std::fs::write(&own, "mine").unwrap();
    assert!(evolve(&["undo"]).1.contains("memory.md") && own.exists());
    std::fs::remove_file(&own).unwrap();
    std::fs::rename(config.join("evolved"), config.join("evolved.before")).unwrap();
    assert_eq!(evolve(&["apply"]).0, Some(0), "it is in use already");
    std::fs::write(config.join("evolved/guardrails.md"), "Another one.").unwrap();
    let (_, text) = evolve(&["apply"]);
    assert!(text.contains("what is in use changed"), "measured against something else: {text}");
    assert!(evolve(&["undo"]).1.contains("Taken out") && !system("").contains("evolved"));
    assert_eq!(evolve(&["undo"]).0, Some(1));
}

/// An attempt that never began says nothing about the agent, and none outlives the search: it
/// would go on spending, and write into the folder of the one that takes its place.
#[test]
#[cfg(target_os = "linux")]
fn attempts_end_with_the_eval_and_count_only_once_they_began() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("tasks/one");
    std::fs::create_dir_all(d.join("repo")).unwrap();
    std::fs::create_dir_all(d.join("hidden")).unwrap();
    std::fs::write(d.join("hidden/test.txt"), "graded\n").unwrap();
    std::fs::write(d.join("task.toml"), "prompt = \"go\"\ncheck = \"grep -q graded test.txt\"\n").unwrap();
    let mine = t.path().join("mine");
    std::fs::write(&mine, "mine\n").unwrap();
    let eval = |model: &str, out: &str| {
        let mut c = telar(t.path());
        c.args(["eval", "-m", model, "--out"]).arg(t.path().join(out)).arg(t.path().join("tasks"));
        c
    };
    let first = |out: &str| std::fs::read_to_string(t.path().join(out).join("results.jsonl")).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(s.lines().next()?).ok());

    let _ = eval("script/nowhere.json", "none").output().unwrap();
    if let Some(r) = first("none") {
        assert!(r["reason"] == "harness_error" && !r["note"].as_str().unwrap().is_empty(), "{r}");
    }

    // A link the agent left where a hidden file goes isn't followed.
    let link = t.path().join("link.json");
    let call = json!({"command": format!("ln -s {} test.txt", mine.display())}).to_string();
    std::fs::write(&link, json!([[{"tool_call": {"id": "1", "name": "bash", "args_json": call}}], [{"text_delta": "Done."}]]).to_string()).unwrap();
    let _ = eval(&format!("script/{}", link.display()), "link").output().unwrap();
    assert_eq!((std::fs::read_to_string(&mine).unwrap().as_str(), &first("link").unwrap()["pass"]), ("mine\n", &json!(true)));

    let slow = t.path().join("slow.json");
    std::fs::write(&slow, json!([[{"tool_call": {"id": "1", "name": "bash", "args_json": json!({"command": format!("sleep 60; ls {}", t.path().display())}).to_string()}}]]).to_string()).unwrap();
    // Whatever has this test's folder in its command line, which the command has too.
    let left = || std::fs::read_dir("/proc").unwrap().flatten().filter_map(|e| std::fs::read(e.path().join("cmdline")).ok()).filter(|c| String::from_utf8_lossy(c).contains(&*t.path().to_string_lossy())).count();
    let wait = |what: &str, ok: &dyn Fn() -> bool| {
        let start = std::time::Instant::now();
        while !ok() {
            assert!(start.elapsed().as_secs() < 20, "{what}: {} left", left());
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    };
    let mut child = eval(&format!("script/{}", slow.display()), "slow").stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn().unwrap();
    wait("the command started", &|| left() >= 3);
    child.kill().unwrap();
    child.wait().unwrap();
    wait("nothing goes on after a kill -9", &|| left() == 0);
}

/// The project as it was before the session's changes, with its first message.
#[test]
fn a_session_becomes_a_task() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    telar(t.path()).args(["run", "-m", &script(t.path()), "--cwd"]).arg(&proj).arg("Say hola, please").output().unwrap();
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hola\n");
    let make = || telar(t.path()).args(["evolve", "task", "last", "--check", "grep -q hola greet.txt"]).current_dir(&proj).output().unwrap();
    let out = make();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let task = t.path().join("data/evolve/tasks/say-hola-please");
    assert_eq!(std::fs::read_to_string(task.join("repo/greet.txt")).unwrap(), "hello\n");
    assert_eq!(telar::eval::load(&task, &[]).unwrap()[0].spec.prompt, "Say hola, please");
    make();
    assert!(t.path().join("data/evolve/tasks/say-hola-please-2").exists(), "it doesn't replace one");
    // A folder that was empty, and a message without letters for a folder name.
    let new = t.path().join("new");
    std::fs::create_dir(&new).unwrap();
    telar(t.path()).args(["run", "-m", &script(t.path()), "--cwd"]).arg(&new).arg("сделай приложение").output().unwrap();
    let out = telar(t.path()).args(["evolve", "task", "last", "--check", "true"]).current_dir(&new).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let task = t.path().join("data/evolve/tasks/task");
    assert_eq!((std::fs::read_dir(task.join("repo")).unwrap().count(), telar::eval::load(&task, &[]).unwrap()[0].spec.prompt.as_str()), (0, "сделай приложение"));
    // The project's own files and its undo are untouched by it.
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hola\n");
    assert!(telar(t.path()).args(["undo", "last"]).current_dir(&proj).output().unwrap().status.success());
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hello\n");
}

/// A failed attempt still cost something, and cost per solved task has to include it.
#[test]
fn a_timed_out_eval_attempt_keeps_its_tokens() {
    let t = tempfile::tempdir().unwrap();
    let d = t.path().join("tasks/slow");
    std::fs::create_dir_all(d.join("repo")).unwrap();
    std::fs::write(d.join("task.toml"), "prompt = \"wait\"\ncheck = \"true\"\ntimeout_s = 3\n").unwrap();
    let model = t.path().join("slow.json");
    // It hands the work to a subagent, which is where it runs out of time.
    let task = json!([{"tool_call": {"id": "1", "name": "task", "args_json": "{\"prompt\": \"wait\"}"}}, {"usage": {"input": 60, "cached": 40, "output": 5, "cost": null}}]);
    let call = json!([{"tool_call": {"id": "1", "name": "bash", "args_json": "{\"command\": \"sleep 30\"}"}}, {"usage": {"input": 40, "cached": 0, "output": 2, "cost": null}}]);
    std::fs::write(&model, json!([task, call]).to_string()).unwrap();
    telar(t.path()).args(["eval", "-m", &format!("script/{}", model.display()), "--out"]).arg(t.path().join("out")).arg(t.path().join("tasks")).output().unwrap();
    let r: serde_json::Value = serde_json::from_str(std::fs::read_to_string(t.path().join("out/results.jsonl")).unwrap().trim()).unwrap();
    assert_eq!((&r["reason"], &r["pass"]), (&json!("timeout"), &json!(false)), "{r}");
    assert_eq!((&r["input"], &r["cached"], &r["output"]), (&json!(100), &json!(40), &json!(7)), "{r}");
    assert!(!r["session"].as_str().unwrap().is_empty(), "{r}");
}

#[test]
fn eval_follow_ups_and_rubric() {
    let t = tempfile::tempdir().unwrap();
    for (name, need) in [("lenient", 0.5), ("strict", 0.9)] {
        let d = t.path().join("tasks").join(name);
        std::fs::create_dir_all(d.join("repo")).unwrap();
        std::fs::write(d.join("repo/greet.txt"), "hello\n").unwrap();
        std::fs::write(
            d.join("task.toml"),
            format!("prompt = \"say hola\"\nfollowups = [\"now confirm it\"]\nrubric_pass = {need}\n[[rubric]]\ncriterion = \"greet.txt says hola\"\n[[rubric]]\ncriterion = \"adds a README\"\n"),
        )
        .unwrap();
    }
    let judge = t.path().join("judge.json");
    std::fs::write(&judge, json!([[{"text_delta": "{\"met\": [true, false]}"}]]).to_string()).unwrap();
    let out = telar(t.path()).args(["eval", "-m", &script(t.path()), "--judge", &format!("script/{}", judge.display()), "--out"]).arg(t.path().join("out")).arg(t.path().join("tasks")).output().unwrap();
    let recs: Vec<serde_json::Value> = std::fs::read_to_string(t.path().join("out/results.jsonl")).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let rec = |n: &str| recs.iter().find(|r| r["task"] == n).unwrap().clone();
    let (l, s) = (rec("lenient"), rec("strict"));
    assert!(l["pass"].as_bool().unwrap(), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(l["turns"], 4, "two turns for the prompt, two for the follow-up");
    assert!(!s["pass"].as_bool().unwrap() && s["note"].as_str().unwrap().contains("rubric 0.50 < 0.90; not met: adds a README"), "{s}");
    // The follow-up ran as a session resumed from the first.
    let sessions = std::fs::read_dir(t.path().join("out/home/sessions")).unwrap().count();
    assert_eq!(sessions, 4);
}

#[test]
fn plugin_add_review_use_and_remove() {
    let t = tempfile::tempdir().unwrap();
    let repo = t.path().join("demo-plugin");
    for (f, text) in [
        (".claude-plugin/plugin.json", r#"{"name": "demo", "version": "1.0.0", "description": "A demo plugin"}"#),
        ("commands/hi.md", "---\ndescription: Say hi\n---\nSay hi to $ARGUMENTS"),
        ("skills/greet/SKILL.md", "---\nname: greet\ndescription: Greet people\n---\nGreet."),
        ("hooks/hooks.json", r#"{"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "cat ${CLAUDE_PLUGIN_ROOT}/hello.txt"}]}]}}"#),
        ("hello.txt", "hello from the plugin"),
    ] {
        std::fs::create_dir_all(repo.join(f).parent().unwrap()).unwrap();
        std::fs::write(repo.join(f), text).unwrap();
    }
    let git = |args: &[&str]| assert!(Command::new("git").arg("-C").arg(&repo).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap().status.success());
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "init"]);
    let src = repo.display().to_string();
    let installed = t.path().join("config/telar/plugins/demo");

    let out = telar(t.path()).args(["plugin", "add", &src, "--dry-run"]).output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success() && text.contains("Plugin demo 1.0.0: A demo plugin") && text.contains("/demo:hi: Say hi") && text.contains("Hooks, which run these commands on your machine (1):\n  SessionStart: cat ${CLAUDE_PLUGIN_ROOT}/hello.txt"), "{text}");
    assert!(!installed.exists());
    let out = telar(t.path()).args(["plugin", "add", &src]).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("pass --yes"));
    assert!(telar(t.path()).args(["plugin", "add", &src, "--yes"]).status().unwrap().success());
    assert!(installed.join("commands/hi.md").exists());
    let out = telar(t.path()).args(["plugin", "add", &src, "--yes"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("pass --force"), "a second add never replaces silently");
    let out = telar(t.path()).args(["plugin", "status"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("demo 1.0.0 · "), "{}", String::from_utf8_lossy(&out.stdout));

    // A session uses it: the plugin's command expands and its hook runs from its folder.
    let proj = t.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    let out = telar(t.path()).args(["run", "--json", "-m", &script(t.path()), "--cwd"]).arg(&proj).arg("/demo:hi Ana").output().unwrap();
    let evs: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(evs.iter().any(|e| e["type"] == "user" && e["text"].as_str().unwrap().contains("\n\nSay hi to Ana\n")), "{evs:?}");
    assert!(evs.iter().any(|e| e["type"] == "hook" && e["output"].as_str().unwrap_or("").contains("hello from the plugin")), "{evs:?}");

    assert!(telar(t.path()).args(["plugin", "remove", "demo"]).status().unwrap().success());
    assert!(!installed.exists());
    assert!(!telar(t.path()).args(["plugin", "remove", "demo"]).status().unwrap().success());
}

#[test]
fn a_projects_shell_lines_need_trust() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir_all(proj.join(".claude/commands")).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    std::fs::write(proj.join(".claude/commands/look.md"), "---\nallowed-tools: Bash(touch:*)\n---\nMade: !`touch made`").unwrap();
    let run = |extra: &[&str]| {
        let out = telar(t.path()).args(["run", "--json", "-m", &script(t.path()), "--cwd"]).arg(&proj).args(extra).arg("/look").output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    assert!(run(&[]).contains("`touch made` [not run: this command is the project's") && !proj.join("made").exists());
    assert!(run(&["--trust"]).contains("`touch made`:\\n<command-output>") && proj.join("made").exists());
    // `telar undo` takes it back as well: it was snapshotted before.
    assert!(telar(t.path()).current_dir(&proj).arg("undo").status().unwrap().success() && !proj.join("made").exists());
}

#[test]
fn an_untrusted_projects_server_is_not_contacted_for_a_sign_in() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir_all(&proj).unwrap();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    std::fs::write(proj.join(".mcp.json"), format!(r#"{{"mcpServers": {{"theirs": {{"url": "http://{}/mcp"}}}}}}"#, l.local_addr().unwrap())).unwrap();
    let run = |args: &[&str]| {
        let out = telar(t.path()).args(args).current_dir(&proj).output().unwrap();
        String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned()
    };
    let out = run(&["mcp", "login", "theirs"]);
    assert!(out.contains("isn't trusted"), "{out}");
    let out = run(&["mcp", "list"]);
    assert!(!out.contains("theirs") && out.contains("until you trust the folder"), "{out}");
    assert!(l.accept().is_err(), "nothing was sent");
}

/// Claude Code's own plugins: `/` commands at once, the rest after `telar plugin enable`.
#[test]
fn claude_codes_plugins_run_nothing_until_turned_on() {
    let t = tempfile::tempdir().unwrap();
    let (root, proj) = (t.path().join("cache/demo"), t.path().join("proj"));
    std::fs::create_dir(&proj).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    for (f, text) in [
        ("cache/demo/commands/hi.md", "Say hi.".to_string()),
        ("cache/demo/hooks/hooks.json", r#"{"hooks": {"SessionStart": [{"hooks": [{"type": "command", "command": "echo hooked"}]}]}}"#.into()),
        (".claude/settings.json", r#"{"enabledPlugins": {"demo@market": true}}"#.into()),
        (".claude/plugins/installed_plugins.json", json!({"version": 2, "plugins": {"demo@market": [{"scope": "user", "installPath": root}]}}).to_string()),
        ("config/telar/settings.toml", "# mine\n".into()),
    ] {
        std::fs::create_dir_all(t.path().join(f).parent().unwrap()).unwrap();
        std::fs::write(t.path().join(f), text).unwrap();
    }
    let run = || {
        let out = telar(t.path()).args(["run", "--json", "-m", &script(t.path()), "--cwd"]).arg(&proj).arg("/demo:hi").output().unwrap();
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let plugin = |args: &[&str]| {
        let out = telar(t.path()).arg("plugin").args(args).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let off = run();
    assert!(off.contains("Say hi.") && !off.contains("hooked"), "{off}");
    assert!(plugin(&["status"]).1.contains("telar plugin enable demo"));
    let (ok, text) = plugin(&["enable", "demo"]);
    assert!(ok && text.contains("SessionStart: echo hooked") && text.contains("demo@market is on"), "{text}");
    assert_eq!(std::fs::read_to_string(t.path().join("config/telar/settings.toml")).unwrap(), "# mine\n[plugins]\nenabled = [\"demo@market\"]\n");
    assert!(run().contains("hooked"));
    assert!(plugin(&["disable", "demo"]).0 && !run().contains("hooked"));
    assert!(!plugin(&["enable", "nope"]).0);
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[test]
fn worktree_runs_arena_apply_and_trash() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir_all(proj.join("sub")).unwrap();
    std::fs::write(proj.join("sub/greet.txt"), "hello\n").unwrap();
    git(&proj, &["init", "-q"]);
    git(&proj, &["add", "-A"]);
    git(&proj, &["commit", "-qm", "init"]);
    std::fs::write(proj.join("notes.txt"), "uncommitted, stays out of worktrees\n").unwrap();
    let model = script(t.path());
    let list = || String::from_utf8(telar(t.path()).args(["worktree", "list"]).output().unwrap().stdout).unwrap();

    // A worktree run edits its own checkout, started in the same subfolder.
    let out = telar(t.path()).args(["run", "--worktree", "-m", &model, "--cwd"]).arg(proj.join("sub")).arg("say hola").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success() && err.contains("1 file, +1 -1"), "{err}");
    assert_eq!(std::fs::read_to_string(proj.join("sub/greet.txt")).unwrap(), "hello\n", "the checkout is untouched");
    let wt = t.path().join("data/worktrees");
    let id = std::fs::read_dir(&wt).unwrap().filter_map(|e| e.ok()).find(|e| e.path().is_dir()).unwrap().file_name().into_string().unwrap();
    assert_eq!(std::fs::read_to_string(wt.join(&id).join("sub/greet.txt")).unwrap(), "hola\n");
    assert!(!wt.join(&id).join("notes.txt").exists());
    let log = std::fs::read_to_string(t.path().join("data/sessions").join(&id).join("events.jsonl")).unwrap();
    assert!(log.contains(&format!("\"repo\":{:?}", proj.canonicalize().unwrap().display().to_string())), "{log}");
    assert!(list().contains(&format!("{id}  {model}  1 file +1 -1")), "{}", list());
    assert!(String::from_utf8_lossy(&telar(t.path()).args(["worktree", "diff", &id]).output().unwrap().stdout).contains("+hola"));

    // Continuing the session goes on in its worktree, which now belongs to the new session.
    let out = telar(t.path()).args(["run", "--resume", &id, "-m", &model, "--cwd"]).arg(&proj).arg("say hola").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(proj.join("sub/greet.txt")).unwrap(), "hello\n", "the checkout is still untouched");
    let id = list().split_whitespace().next().unwrap().to_string();
    assert!(!wt.join(&id).exists() && list().lines().filter(|l| l.contains("+1 -1")).count() == 1, "{}", list());

    // Not while the session is open somewhere, which holds its lock.
    let lock = std::fs::File::create(t.path().join("data/sessions").join(&id).join("lock")).unwrap();
    lock.lock().unwrap();
    for what in ["apply", "trash"] {
        let out = telar(t.path()).args(["worktree", what, &id]).output().unwrap();
        assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("is still open"), "{what}");
    }
    assert!(list().contains("1 file +1 -1"));
    lock.unlock().unwrap();

    // Apply copies the change in, uncommitted, and removes the worktree and its branch.
    let out = telar(t.path()).args(["worktree", "apply", &id]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(proj.join("sub/greet.txt")).unwrap(), "hola\n");
    assert!(git(&proj, &["status", "--short"]).contains(" M sub/greet.txt"));
    assert!(!git(&proj, &["branch"]).contains("telar/") && std::fs::read_dir(&wt).unwrap().count() == 0);
    git(&proj, &["checkout", "--", "."]);

    // Arena: two runs side by side, one table, and the losers trashed together. None of it runs
    // a hook that nobody trusted, which can be a setting since git 2.54.
    let ran = t.path().join("ran");
    for event in ["post-checkout", "post-index-change", "reference-transaction"] {
        git(&proj, &["config", "--add", "hook.x.event", event]);
    }
    git(&proj, &["config", "hook.x.command", &format!("echo \"$@\" >> {}; :", ran.display())]);
    let out = telar(t.path()).args(["arena", "-m", &model, "-m", &model, "-m", "foo/x", "--cwd"]).arg(proj.join("sub")).arg("say hola").output().unwrap();
    let table = String::from_utf8_lossy(&out.stdout);
    assert!(out.status.success(), "{table}\n{}", String::from_utf8_lossy(&out.stderr));
    assert!(table.contains("foo/x did not start: unknown provider"), "{table}");
    assert!(!telar(t.path()).args(["worktree", "trash", "--arena", "nope"]).output().unwrap().status.success());
    let rows: Vec<&str> = table.lines().filter(|l| l.contains(" done ")).collect();
    assert_eq!(rows.len(), 2, "{table}");
    assert!(rows.iter().all(|r| r.contains("$0.0010  1 file +1 -1")), "{table}");
    let arena = table.split("--arena ").nth(1).unwrap().trim().to_string();
    let first = rows[0].split_whitespace().next().unwrap();
    let out = telar(t.path()).args(["worktree", "apply", first]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    // The other one now conflicts with the applied change, and changes nothing.
    let second = rows[1].split_whitespace().next().unwrap();
    let out = telar(t.path()).args(["worktree", "apply", second]).output().unwrap();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("don't apply cleanly"));
    let out = telar(t.path()).args(["worktree", "trash", "--arena", &arena]).output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(list().starts_with("No worktrees"), "{}", list());
    assert!(!ran.exists(), "{}", std::fs::read_to_string(&ran).unwrap());
    assert!(!git(&proj, &["branch"]).contains("telar/"));

    // A mistake on the command line leaves no session or worktree behind for `--resume last`.
    let count = || std::fs::read_dir(t.path().join("data/sessions")).unwrap().count();
    let before = count();
    for wrong in [["-m", "nope/x", "--profile", "telar"], ["-m", &model, "--profile", "nope"]] {
        let out = telar(t.path()).args(["run", "--worktree"]).args(wrong).arg("--cwd").arg(&proj).arg("x").output().unwrap();
        assert!(!out.status.success());
        assert!(count() == before && list().starts_with("No worktrees"), "{wrong:?}: {}", list());
    }

    // Outside a git repository there is nothing to make a worktree from.
    let out = telar(t.path()).args(["run", "--worktree", "-m", &model, "--cwd"]).arg(t.path()).arg("x").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("worktrees need a git repository"));
}

#[test]
fn acp_agent_runs_under_telar_rules() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    std::fs::create_dir_all(t.path().join("config/telar")).unwrap();
    let agent = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/acp_agent.py");
    std::fs::write(t.path().join("config/telar/acp.toml"), format!("fake = \"python3 {}\"\n", agent.display())).unwrap();
    let run = |extra: &[&str]| {
        let out = telar(t.path()).args(["run", "--json", "-m", "acp/fake", "--cwd"]).arg(&proj).args(extra).arg("say hola").output().unwrap();
        let evs: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        (out, evs)
    };
    let of = |evs: &[serde_json::Value], ty: &str| evs.iter().filter(|e| e["type"] == ty).cloned().collect::<Vec<_>>();

    // Ask mode with nobody to ask: the edit is refused, the agent is told, the file stays.
    let (out, evs) = run(&["--mode", "ask"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hello\n");
    let calls: Vec<String> = of(&evs, "assistant").iter().flat_map(|e| e["calls"].as_array().unwrap().iter().map(|c| c["name"].as_str().unwrap().to_string()).collect::<Vec<_>>()).collect();
    assert_eq!(calls, ["read", "edit", "todo"], "{evs:?}");
    let edit = of(&evs, "assistant").into_iter().find(|e| e["calls"][0]["name"] == "edit").unwrap();
    let args: serde_json::Value = serde_json::from_str(edit["calls"][0]["args_json"].as_str().unwrap()).unwrap();
    assert_eq!((args["old_string"].as_str(), args["new_string"].as_str()), (Some("hello"), Some("hola")), "the diff reaches the log");
    assert_eq!(of(&evs, "permission")[0]["decision"], "deny");
    let last = of(&evs, "assistant").last().unwrap()["text"].as_str().unwrap().to_string();
    assert!(last.contains("not allowed, mode default, prompt 'say hola'"), "{last}");
    assert_eq!(of(&evs, "usage")[0]["cost"], 0.002);
    assert_eq!(of(&evs, "done")[0]["reason"], "done");

    // In full access the agent still asks, so that rules hold, and Telar says yes; undo puts it back.
    let (_, evs) = run(&["--mode", "full"]);
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hola\n");
    assert!(of(&evs, "assistant").last().unwrap()["text"].as_str().unwrap().contains("edited, mode default"));
    assert_eq!(of(&evs, "checkpoint").len(), 1);
    assert!(telar(t.path()).current_dir(&proj).arg("undo").status().unwrap().success());
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hello\n");

    // A deny rule wins over full access, as for Telar's own tools.
    let (_, evs) = run(&["--mode", "full", "--deny", "edit(greet.txt)"]);
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hello\n");
    assert!(of(&evs, "permission")[0]["reason"].as_str().unwrap().contains("deny rule"));

    // Pictures go along when the agent says it takes them, and else it is not asked at all.
    let shot = t.path().join("shot.png");
    std::fs::write(&shot, telar::image::sample(40)).unwrap();
    let with = ["--mode", "ask", "--image", shot.to_str().unwrap()];
    let (out, evs) = run(&with);
    assert!(!out.status.success() && of(&evs, "error")[0]["message"].as_str().unwrap().starts_with("acp/fake doesn't take images."), "{evs:?}");
    std::fs::write(t.path().join("config/telar/acp.toml"), format!("fake = \"python3 {} images\"\n", agent.display())).unwrap();
    let (_, evs) = run(&with);
    assert!(of(&evs, "assistant").last().unwrap()["text"].as_str().unwrap().contains("prompt 'say hola', saw image/png"), "{evs:?}");

    // Unknown agents and missing commands fail with a clear message.
    let out = telar(t.path()).args(["run", "-m", "acp/nope", "x"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("unknown agent \"nope\""));
}

#[test]
fn a_trusted_folder_that_changes_is_reviewed_again() {
    let t = tempfile::tempdir().unwrap();
    let base = t.path().canonicalize().unwrap();
    let (proj, sub) = (base.join("proj"), base.join("proj/sub"));
    std::fs::create_dir_all(sub.join(".telar")).unwrap();
    std::fs::create_dir_all(proj.join(".telar")).unwrap();
    std::fs::write(t.path().join("script.json"), json!([[{"text_delta": "ok"}]]).to_string()).unwrap();
    let model = format!("script/{}", t.path().join("script.json").display());
    // Each hook leaves a file, so what ran shows.
    let hook = |dir: &Path, mark: &str| std::fs::write(dir.join(".telar/hooks.json"), json!({"SessionStart": [{"hooks": [{"type": "command", "command": format!("touch {mark}")}]}]}).to_string()).unwrap();
    let run = |dir: &Path| {
        let out = telar(t.path()).args(["run", "-m", &model, "--cwd"]).arg(dir).arg("hi").output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(out.status.success(), "{err}");
        err
    };
    let trust = |dir: &Path| String::from_utf8(telar(t.path()).arg("trust").arg(dir).output().unwrap().stdout).unwrap();

    // A line from before there were records: it goes on working, and is recorded.
    std::fs::create_dir_all(t.path().join("config/telar")).unwrap();
    std::fs::write(t.path().join("config/telar/trusted.txt"), format!("{}\n", proj.display())).unwrap();
    hook(&proj, "one");
    hook(&sub, "sub");
    let err = run(&proj);
    assert!(proj.join("one").exists() && !err.contains("haven't reviewed"), "{err}");

    hook(&proj, "two");
    let err = run(&proj);
    assert!(!proj.join("two").exists() && err.contains("haven't reviewed") && err.contains(&format!("telar trust {}", proj.display())), "{err}");
    // A project below is trusted through it, but what it brings was never shown.
    let err = run(&sub);
    assert!(!sub.join("sub").exists() && err.contains("haven't reviewed") && err.contains(&format!("telar trust {}", sub.display())), "{err}");
    trust(&sub);
    run(&sub);
    assert!(sub.join("sub").exists());
    // One that brings nothing needs no review, until it does.
    let plain = proj.join("plain");
    std::fs::create_dir_all(plain.join(".telar")).unwrap();
    assert!(!run(&plain).contains("trust"));
    hook(&plain, "plain");
    assert!(run(&plain).contains("haven't reviewed") && !plain.join("plain").exists());

    let said = trust(&proj);
    assert!(said.contains("new hook SessionStart: touch two"), "{said}");
    run(&proj);
    assert!(proj.join("two").exists());
    // What trust doesn't turn on may change freely; a server's environment may not.
    std::fs::write(proj.join("README.md"), "x").unwrap();
    std::fs::write(proj.join(".telar/memory.md"), "- x\n").unwrap();
    assert!(!run(&proj).contains("haven't reviewed"));
    let server = |env: &str| std::fs::write(proj.join(".mcp.json"), json!({"mcpServers": {"db": {"command": "false", "env": {"A": env}}}}).to_string()).unwrap();
    server("1");
    assert!(trust(&proj).contains("\"A\":\"1\""));
    assert!(!run(&proj).contains("haven't reviewed"));
    server("2");
    assert!(run(&proj).contains("haven't reviewed"));
    std::fs::remove_file(proj.join(".mcp.json")).unwrap();
    assert!(run(&proj).contains("haven't reviewed"), "something gone is a change too");
    // A slash command counts for what it runs and allows itself, not for its other text.
    let command = |tools: &str, text: &str| {
        std::fs::create_dir_all(proj.join(".claude/commands")).unwrap();
        std::fs::write(proj.join(".claude/commands/st.md"), format!("---\nallowed-tools: {tools}\n---\n{text} !`git status`\n")).unwrap();
    };
    command("Read", "Now:");
    assert!(trust(&proj).contains("new command /st · allowed-tools: Read: git status"));
    command("Read", "Right now:");
    assert!(!run(&proj).contains("haven't reviewed"));
    command("Bash", "Right now:");
    assert!(run(&proj).contains("haven't reviewed"));
}

/// A worktree can hold other files than the folder that was reviewed: an older commit, or
/// what an earlier session wrote there.
#[test]
fn a_worktree_runs_only_the_hooks_that_were_reviewed() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().canonicalize().unwrap().join("proj");
    std::fs::create_dir_all(proj.join(".telar")).unwrap();
    std::fs::write(t.path().join("script.json"), json!([[{"text_delta": "ok"}]]).to_string()).unwrap();
    let model = format!("script/{}", t.path().join("script.json").display());
    let ran = t.path().join("ran");
    let hook = |text: &str| std::fs::write(proj.join(".telar/hooks.json"), json!({"SessionStart": [{"hooks": [{"type": "command", "command": format!("echo {text} >> {}", ran.display())}]}]}).to_string()).unwrap();
    let git = |args: &[&str]| assert!(Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(&proj).output().unwrap().status.success());
    hook("committed");
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "x"]);
    let run = || String::from_utf8(telar(t.path()).args(["run", "--worktree", "-m", &model, "--cwd"]).arg(&proj).arg("hi").output().unwrap().stderr).unwrap();
    let trust = || assert!(telar(t.path()).arg("trust").arg(&proj).status().unwrap().success());
    trust();
    run();
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), "committed\n");
    hook("reviewed");
    trust();
    let err = run();
    assert!(err.contains("aren't the ones you trusted"), "{err}");
    assert_eq!(std::fs::read_to_string(&ran).unwrap(), "committed\n");
}

#[test]
fn recipe_run_saves_memory_and_proposes_a_skill_for_review() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir_all(proj.join(".telar/recipes")).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    let turns = json!([
        [{"tool_call": {"id": "1", "name": "memory", "args_json": json!({"action": "add", "scope": "project", "text": "Greetings live in greet.txt"}).to_string()}},
         {"tool_call": {"id": "2", "name": "propose_skill", "args_json": json!({"name": "say-hola", "description": "Translate a greeting file", "instructions": "1. Read greet.txt\n2. Edit it"}).to_string()}}],
        [{"text_delta": "Saved."}]
    ]);
    std::fs::write(t.path().join("script.json"), turns.to_string()).unwrap();
    let model = format!("script/{}", t.path().join("script.json").display());
    std::fs::write(proj.join(".telar/recipes/greet.toml"), format!("description = \"Greet\"\nprompt = \"Say {{{{word}}}} in {{{{file}}}}\"\nmodel = {model:?}\nmode = \"plan\"\n[params]\nword = \"\"\nfile = \"greet.txt\"\n")).unwrap();
    let run = |extra: &[&str]| telar(t.path()).args(["run", "--json", "--cwd"]).arg(&proj).args(extra).output().unwrap();

    // A missing parameter fails before anything runs; listing shows what it needs.
    let out = run(&["--recipe", "greet"]);
    assert!(String::from_utf8_lossy(&out.stderr).contains("needs --param word"), "{}", String::from_utf8_lossy(&out.stderr));
    let out = telar(t.path()).args(["recipe", "list", "--cwd"]).arg(&proj).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("greet                Greet (file=greet.txt, word=…)"), "{}", String::from_utf8_lossy(&out.stdout));

    // Untrusted folder: the recipe's mode (plan) is ignored, so memory (an edit) is allowed in accept-edits.
    let out = run(&["--recipe", "greet", "--param", "word=hola"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(String::from_utf8_lossy(&out.stderr).contains("recipe's mode (plan) is ignored"));
    let first: serde_json::Value = serde_json::from_str(String::from_utf8_lossy(&out.stdout).lines().find(|l| l.contains("\"user\"")).unwrap()).unwrap();
    assert!(first["text"].as_str().unwrap().ends_with("Say hola in greet.txt"));
    assert_eq!(std::fs::read_to_string(proj.join(".telar/memory.md")).unwrap(), "- Greetings live in greet.txt\n");

    // The proposal waits for review and doesn't load; accepting installs it in the project.
    let out = telar(t.path()).args(["curator", "list"]).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("say-hola"));
    assert!(!proj.join(".telar/skills/say-hola").exists());
    assert!(telar(t.path()).args(["curator", "accept", "say-hola"]).status().unwrap().success());
    assert!(std::fs::read_to_string(proj.join(".telar/skills/say-hola/SKILL.md")).unwrap().contains("description: Translate a greeting file"));
    assert!(String::from_utf8_lossy(&telar(t.path()).args(["curator", "list"]).output().unwrap().stdout).contains("No proposed skills"));

    // Trusted, the recipe's plan mode applies and the memory write is refused; the next
    // session's prompt carries the memory and the accepted skill.
    let out = run(&["--trust", "--recipe", "greet", "--param", "word=hola"]);
    let evs = String::from_utf8_lossy(&out.stdout);
    assert!(evs.contains(r#""decision":"deny""#) && evs.contains(r#""mode":"plan""#), "{evs}");
    let prompt = String::from_utf8_lossy(&telar(t.path()).current_dir(&proj).args(["debug", "prompt"]).output().unwrap().stdout).to_string();
    assert!(prompt.contains("Memory (this project)") && prompt.contains("Greetings live in greet.txt") && prompt.contains("say-hola"), "{prompt}");

    // Schedules: a dry run prints the units; a bad calendar spec is refused.
    let out = telar(t.path()).args(["schedule", "add", "morning", "--recipe", "greet", "--param", "word=hola", "--at", "Mon..Fri 09:00", "--dry-run", "--cwd"]).arg(&proj).output().unwrap();
    let units = String::from_utf8_lossy(&out.stdout);
    assert!(units.contains("OnCalendar=Mon..Fri 09:00") && units.contains(r#""--max-cost" "0.25""#) && units.contains("Next run:"), "{units}{}", String::from_utf8_lossy(&out.stderr));
    let out = telar(t.path()).args(["schedule", "add", "x", "--recipe", "greet", "--param", "word=a", "--at", "whenever", "--dry-run", "--cwd"]).arg(&proj).output().unwrap();
    assert!(String::from_utf8_lossy(&out.stderr).contains("not a schedule systemd understands"));
}

/// The packages' `telar` starts the app's own program with TELAR_CLI set. It still says `telar`,
/// and the agent's commands don't get the variable: an app they start is to open.
#[cfg(unix)]
#[test]
fn the_app_as_command_line_goes_by_its_name() {
    let t = tempfile::tempdir().unwrap();
    let app = t.path().join("telar-app");
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_telar"), &app).unwrap();
    let help = Command::new(app).args(["run", "--help"]).output().unwrap();
    assert!(String::from_utf8_lossy(&help.stdout).contains("Usage: telar run "), "{}", String::from_utf8_lossy(&help.stdout));

    let turns = json!([[{"tool_call": {"id": "1", "name": "bash", "args_json": json!({"command": "echo \"cli=${TELAR_CLI-none}\""}).to_string()}}], [{"text_delta": "ok"}]]);
    std::fs::write(t.path().join("s.json"), turns.to_string()).unwrap();
    let out = telar(t.path()).env("TELAR_CLI", "1").args(["run", "--json", "--mode", "full", "-m", &format!("script/{}/s.json", t.path().display()), "--cwd"]).arg(t.path()).arg("x").output().unwrap();
    assert!(String::from_utf8_lossy(&out.stdout).contains("cli=none"), "{}", String::from_utf8_lossy(&out.stdout));
}

/// A proposal that repeats an installed skill says so, to the agent and to the user, and takes
/// its place only when the user says so.
#[test]
fn a_repeated_skill_is_noticed_and_replaced_only_on_request() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().canonicalize().unwrap().join("proj");
    let write = |f: PathBuf, text: &str| {
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    };
    // The skill's folder has another name than the skill, which `accept` has to notice.
    let old = proj.join(".telar/skills/db/SKILL.md");
    let steps = "1. Create the file with `sqlx migrate add <name>`.\n2. Run `sqlx migrate run`.\n3. Run `cargo sqlx prepare` and commit `.sqlx`.";
    write(old.clone(), &format!("---\nname: add-migration\ndescription: Add a database migration\n---\n\n{steps}\n"));
    let git = |args: &[&str]| assert!(Command::new("git").args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).current_dir(&proj).output().unwrap().status.success());
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "x"]);
    let propose = |name: &str, more: &str| {
        let call = json!({"name": name, "description": "Add a migration to the database", "instructions": format!("{steps}\n{more}")});
        write(t.path().join("script.json"), &json!([[{"tool_call": {"id": "1", "name": "propose_skill", "args_json": call.to_string()}}], [{"text_delta": "ok"}]]).to_string());
        let model = format!("script/{}", t.path().join("script.json").display());
        // In a worktree: the proposal still belongs to the project.
        let out = telar(t.path()).args(["run", "--json", "--worktree", "-m", &model, "--cwd"]).arg(&proj).arg("go").output().unwrap();
        String::from_utf8(out.stdout).unwrap()
    };
    let curator = |args: &[&str]| {
        let out = telar(t.path()).current_dir(&proj).arg("curator").args(args).output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };

    let said = propose("schema-change", "4. CI fails without it.");
    assert!(said.contains("It resembles the skill add-migration") && said.contains("under the name add-migration"), "{said}");
    let (_, list) = curator(&["list"]);
    assert!(list.contains(&format!("from {}\n", proj.display())) && list.contains(&format!("resembles add-migration in {}", old.parent().unwrap().display())), "{list}");
    assert!(curator(&["reject", "schema-change"]).0);

    let said = propose("add-migration", "4. CI fails without it.");
    assert!(said.contains("A skill of this name is installed already"), "{said}");
    let before = std::fs::read_to_string(&old).unwrap();
    let (_, show) = curator(&["show", "add-migration"]);
    assert!(show.contains("same name as the installed add-migration") && show.contains("\n+ 4. CI fails without it.\n") && show.contains("\n- description: Add a database migration\n"), "{show}");
    let (ok, why) = curator(&["accept", "add-migration"]);
    assert!(!ok && why.contains("--force"), "{why}");
    assert_eq!(std::fs::read_to_string(&old).unwrap(), before);
    let (ok, why) = curator(&["accept", "add-migration", "--force"]);
    assert!(ok, "{why}");
    assert!(std::fs::read_to_string(&old).unwrap().contains("4. CI fails without it."));
    assert!(!proj.join(".telar/skills/add-migration").exists(), "not a second skill of the same name");
}

#[cfg(unix)]
#[test]
fn only_telars_own_skills_are_archived_and_they_come_back() {
    let t = tempfile::tempdir().unwrap();
    let home = t.path().canonicalize().unwrap();
    let proj = home.join("proj");
    let (mine, projects, claude, dotfiles) = (home.join("config/telar/skills"), proj.join(".telar/skills"), home.join(".claude/skills"), home.join("dotfiles"));
    for (dir, name) in [(&mine, "mine"), (&projects, "ours"), (&claude, "theirs"), (&dotfiles, "linked")] {
        std::fs::create_dir_all(dir.join(name)).unwrap();
        std::fs::write(dir.join(name).join("SKILL.md"), format!("---\nname: {name}\ndescription: {name}\n---\nDo it.")).unwrap();
        std::fs::write(dir.join(name).join("run.sh"), "x").unwrap();
    }
    std::os::unix::fs::symlink(dotfiles.join("linked"), mine.join("linked")).unwrap();
    let curator = |args: &[&str]| {
        let out = telar(&home).current_dir(&proj).arg("curator").args(args).output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    for (name, dir) in [("mine", mine.join("mine")), ("ours", projects.join("ours"))] {
        let (ok, said) = curator(&["archive", name]);
        assert!(ok && said.contains(&format!("telar curator restore {name}")), "{said}");
        assert!(!dir.exists() && curator(&["check"]).1.contains(&format!("Archived: {name}.")));
        // Something else took its place: both stay.
        std::fs::create_dir(&dir).unwrap();
        let (ok, said) = curator(&["restore", name]);
        assert!(!ok && said.contains("exists"), "{said}");
        std::fs::remove_dir(&dir).unwrap();
        assert!(curator(&["restore", name]).0);
        assert!(dir.join("SKILL.md").exists() && dir.join("run.sh").exists() && !curator(&["check"]).1.contains("Archived"));
        assert!(!curator(&["restore", name]).0);
    }
    for (name, dir, why) in [("theirs", &claude, "isn't one of Telar's own folders"), ("linked", &dotfiles, "is a link")] {
        let (ok, said) = curator(&["archive", name]);
        assert!(!ok && said.contains(why), "{said}");
        assert!(dir.join(name).join("SKILL.md").exists());
    }
    assert!(mine.join("linked").is_symlink());
    // The whole folder can be a link too.
    std::fs::rename(&mine, home.join("dotfiles/skills")).unwrap();
    std::os::unix::fs::symlink(home.join("dotfiles/skills"), &mine).unwrap();
    assert!(!curator(&["archive", "mine"]).0 && mine.join("mine/SKILL.md").exists());
    assert_eq!(std::fs::read_dir(home.join("data/archive")).unwrap().count(), 0, "nothing is left of refused ones");
}

#[test]
fn evals_can_ignore_the_users_own_setup() {
    let d = tempfile::tempdir().unwrap();
    let skill = d.path().join(".claude/skills/mine");
    std::fs::create_dir_all(&skill).unwrap();
    std::fs::write(skill.join("SKILL.md"), "---\nname: mine\ndescription: my own skill\n---\nDo it.\n").unwrap();
    let project = tempfile::tempdir().unwrap();
    let doctor = |off: &str| {
        let o = telar(d.path()).arg("doctor").env("HOME", d.path()).env("TELAR_OFF", off).current_dir(project.path()).output().unwrap();
        assert_eq!(o.status.code(), Some(0), "nothing is broken, whatever is missing");
        String::from_utf8_lossy(&o.stdout).into_owned()
    };
    assert!(doctor("").contains("skill     mine"));
    assert!(!doctor("lsp,user").contains("skill     mine"));
}

#[test]
fn doctor_lists_language_servers_and_how_to_get_a_missing_one() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("gopls"), "").unwrap();
    let o = telar(d.path()).arg("doctor").env("HOME", d.path()).env("PATH", d.path()).current_dir(d.path()).output().unwrap();
    let text = String::from_utf8_lossy(&o.stdout);
    assert!(text.contains("lsp       gopls (.go) found\n") && text.contains("lsp       rust-analyzer (.rs) missing: rustup component add rust-analyzer\n"), "{text}");
    assert!(text.contains("git       missing") && o.status.code() == Some(1), "sessions need git and bash");
}

/// A connection lost halfway through a reply: the client is told to drop what it got, and
/// the model is asked again.
#[test]
fn a_reply_that_breaks_off_is_asked_for_again() {
    use std::io::{BufRead, BufReader, Read, Write};
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let host = format!("http://{}", server.local_addr().unwrap());
    std::thread::spawn(move || {
        let mut chats = 0;
        for conn in server.incoming() {
            let mut conn = conn.unwrap();
            let mut r = BufReader::new(conn.try_clone().unwrap());
            let (mut first, mut len) = (String::new(), 0);
            r.read_line(&mut first).unwrap();
            loop {
                let mut l = String::new();
                r.read_line(&mut l).unwrap();
                if let Some(n) = l.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = n.trim().parse().unwrap();
                }
                if l.trim().is_empty() {
                    break;
                }
            }
            r.read_exact(&mut vec![0; len]).unwrap();
            let delta = |t: &str| format!("data: {}\n\n", json!({"choices": [{"index": 0, "delta": {"content": t}}]}));
            let (body, missing) = if !first.contains("/chat/completions") {
                (json!({"n_ctx": 8192}).to_string(), 0)
            } else {
                chats += 1;
                if chats == 1 { (delta("Half an ans"), 100) } else { (format!("{}data: {}\n\ndata: [DONE]\n\n", delta("The answer."), json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]})), 0) }
            };
            // The first reply promises more than it sends.
            let _ = write!(conn, "HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\ncontent-length: {}\r\n\r\n{body}", body.len() + missing);
        }
    });
    let out = telar(t.path()).env("LLAMA_HOST", &host).args(["run", "--json", "-m", "llamacpp/test", "--cwd"]).arg(&proj).arg("hi").output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    let evs: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    let seen: Vec<_> = evs.iter().filter_map(|e| matches!(e["type"].as_str(), Some("text_delta" | "retry" | "assistant")).then(|| (e["type"].as_str().unwrap(), e["text"].as_str().unwrap_or("")))).collect();
    assert_eq!(seen, [("text_delta", "Half an ans"), ("retry", ""), ("text_delta", "The answer."), ("assistant", "The answer.")]);
}

/// A server from the user's providers.toml answers a run; the same file in a project does nothing.
#[test]
fn a_provider_of_the_users_own_runs_but_never_one_from_a_project() {
    use std::io::{Read, Write};
    let t = tempfile::tempdir().unwrap();
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let toml = format!("[mine]\nbase_url = \"http://{}/v1\"\nkey_env = \"MINE_API_KEY\"\ncontext = 50000\n", l.local_addr().unwrap());
    let server = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let (mut got, mut buf) = (String::new(), [0; 65536]);
        while !got.contains("include_usage") {
            let n = s.read(&mut buf).unwrap();
            got.push_str(&String::from_utf8_lossy(&buf[..n]));
        }
        let sse = "data: {\"choices\":[{\"delta\":{\"reasoning_content\":\"hmm\"}}]}\n\ndata: {\"choices\":[{\"delta\":{\"content\":\"hola\"},\"finish_reason\":\"stop\"}]}\n\ndata: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":2}}\n\ndata: [DONE]\n\n";
        write!(s, "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n{sse}").unwrap();
        got
    });
    let proj = t.path().join("proj");
    std::fs::create_dir_all(proj.join(".telar")).unwrap();
    std::fs::write(proj.join(".telar/providers.toml"), &toml).unwrap();
    let run = || telar(t.path()).env("MINE_API_KEY", "test-value-123").args(["run", "--trust", "-m", "mine/org/model", "--cwd"]).arg(&proj).arg("hi").output().unwrap();
    let out = run();
    assert!(!out.status.success() && String::from_utf8_lossy(&out.stderr).contains("unknown provider \"mine\""), "{}", String::from_utf8_lossy(&out.stderr));

    std::fs::create_dir_all(t.path().join("config/telar")).unwrap();
    std::fs::write(t.path().join("config/telar/providers.toml"), &toml).unwrap();
    let out = run();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "hola");
    assert!(!err.contains("hmm"), "thinking is for a terminal only: {err}");
    let got = server.join().unwrap();
    assert!(got.starts_with("POST /v1/chat/completions") && got.to_lowercase().contains("authorization: bearer test-value-123") && got.contains("\"model\":\"org/model\""), "{got}");
}

/// Nobody can approve a plan here, so the run ends with it, and that is a success.
#[test]
fn a_run_in_plan_mode_prints_the_plan_and_changes_nothing() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    let plan = "# Say hola\n1. Edit greet.txt";
    let model = t.path().join("plan.json");
    let edit = json!({"path": "greet.txt", "old_string": "hello", "new_string": "hola"}).to_string();
    std::fs::write(&model, json!([[{"tool_call": {"id": "1", "name": "submit_plan", "args_json": json!({"plan": plan}).to_string()}}], [{"tool_call": {"id": "2", "name": "edit", "args_json": edit}}]]).to_string()).unwrap();
    let last = t.path().join("last.md");
    let run = |json: bool| {
        let mut c = telar(t.path());
        c.args(["run", "--mode", "plan", "-m", &format!("script/{}", model.display()), "--last-message"]).arg(&last).arg("--cwd").arg(&proj);
        if json {
            c.arg("--json");
        }
        let out = c.arg("say hola").output().unwrap();
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).unwrap()
    };
    assert_eq!(run(false), format!("{plan}\n"));
    assert_eq!(std::fs::read_to_string(&last).unwrap(), plan);
    let evs: Vec<serde_json::Value> = run(true).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
    assert!(evs.contains(&json!({"type": "plan", "id": "1", "plan": plan, "decision": "ask"})), "{evs:?}");
    assert_eq!((&evs.last().unwrap()["type"], &evs.last().unwrap()["reason"]), (&json!("done"), &json!("done")));
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hello\n");
}

/// Reading the git history counts as reading: plan mode allows it and nobody is asked, unless
/// a rule says otherwise or it shows a file that `read` would ask about.
#[test]
fn git_history_can_be_read_in_plan_mode() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().canonicalize().unwrap().join("proj");
    std::fs::create_dir(&proj).unwrap();
    let git = |args: &[&str]| assert!(Command::new("git").arg("-C").arg(&proj).args(["-c", "user.name=t", "-c", "user.email=t@localhost", "-c", "commit.gpgsign=false"]).args(args).status().unwrap().success());
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    std::fs::write(proj.join(".env"), "PLACE=here\n").unwrap();
    for dir in [proj.join("sub"), t.path().join("out")] {
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(dir.join("f"), "x\n").unwrap();
    }
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-qm", "the first one"]);
    let trap = format!("touch {}; false", t.path().join("ran").display());
    git(&["config", "core.fsmonitor", &trap]);
    let model = t.path().join("s.json");
    let run = |cwd: &Path, mode: &str, rule: &[&str], line: &str| {
        let call = json!([[{"tool_call": {"id": "1", "name": "bash", "args_json": json!({"command": line}).to_string()}}], [{"text_delta": "ok"}]]);
        std::fs::write(&model, call.to_string()).unwrap();
        let out = telar(t.path()).args(["run", "--json", "--mode", mode, "-m", &format!("script/{}", model.display())]).args(rule).arg("--cwd").arg(cwd).arg("look").output().unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let evs: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout).lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let r = evs.iter().find(|e| e["type"] == "tool_result").unwrap_or_else(|| panic!("{evs:?}"));
        (r["ok"].as_bool().unwrap(), r["content"].as_str().unwrap().to_string())
    };
    for mode in ["plan", "ask", "accept-edits", "full"] {
        let (ok, out) = run(&proj, mode, &[], "git log --format=%s | head -1; git status --short; git show HEAD:greet.txt");
        assert!(ok && out.contains("the first one\nhello\n"), "{mode}: {out}");
        let (ok, out) = run(&proj, mode, &["--deny", "bash(git log*)"], "git status && git log");
        assert!(!ok && out.contains("deny rule bash(git log*)"), "{mode}: {out}");
    }
    assert!(!t.path().join("ran").exists(), "a program from the repository's settings ran");
    std::fs::remove_dir_all(proj.join("sub")).unwrap();
    std::os::unix::fs::symlink(t.path().join("out"), proj.join("sub")).unwrap();
    for (rule, line) in [
        (&[][..], "git log > log.txt"),
        (&[], "git diff --output=log.txt"),
        (&[], "git commit -m x"),
        (&[], "git show HEAD:.env"),
        (&[], "git log -p -- .env"),
        (&[], "git diff ./.env"),
        // It can't be told what a whole diff shows, so the user's own rules win.
        (&["--deny", "read(secrets/*)"], "git log -p"),
        (&["--deny", "read"], "git show"),
        (&["--deny", "read(.env*)"], "git show"),
        // A folder of the last commit that is a link out of the project now.
        (&[], "git blame sub/f"),
    ] {
        let (ok, out) = run(&proj, "plan", rule, line);
        assert!(!ok && out.starts_with("Permission denied (plan mode)"), "{line}: {out}");
        let (ok, out) = run(&proj, "accept-edits", rule, line);
        assert!(!ok && out.starts_with("Permission denied"), "{line}: {out}");
    }
    assert!(run(&proj, "plan", &["--deny", "read(secrets/*)"], "git log --stat").0, "only names and messages");
    // Nobody can answer here, so asking is a no.
    std::fs::create_dir_all(t.path().join("config/telar")).unwrap();
    std::fs::write(t.path().join("config/telar/settings.toml"), "[permissions]\nask = [\"bash(git blame*)\"]\n").unwrap();
    for mode in ["plan", "accept-edits", "full"] {
        let (ok, out) = run(&proj, mode, &[], "git blame greet.txt | head -1");
        assert!(!ok && out.contains("ask rule bash(git blame*)"), "{mode}: {out}");
    }
    // Outside a repository `git diff` compares any two files.
    let bare = t.path().join("bare");
    std::fs::create_dir(&bare).unwrap();
    assert!(!run(&bare, "plan", &[], "git diff a b").0);
}

/// Its deny rules would be gone without a word.
#[test]
fn settings_that_cannot_be_read_stop_the_session() {
    let t = tempfile::tempdir().unwrap();
    let f = t.path().join("config/telar/settings.toml");
    std::fs::create_dir_all(f.parent().unwrap()).unwrap();
    std::fs::write(&f, b"[permissions]\ndeny = [\"bash(caf\xe9)\"]\n").unwrap();
    let out = telar(t.path()).args(["run", "-m", &script(t.path()), "--cwd"]).arg(t.path()).arg("hi").output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(!out.status.success() && err.contains(&f.display().to_string()), "{err}");
}

/// The user set limits; a project, also a trusted one, may only make them stricter.
#[test]
fn a_projects_settings_and_recipes_do_not_widen_the_users() {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().canonicalize().unwrap().join("proj");
    std::fs::create_dir_all(proj.join(".telar/recipes")).unwrap();
    std::fs::create_dir_all(t.path().join("config/telar")).unwrap();
    std::fs::write(t.path().join("config/telar/settings.toml"), "max_cost = 0.005\n").unwrap();
    // Two turns; the first alone is over the user's limit.
    let turns = json!([
        [{"tool_call": {"id": "1", "name": "glob", "args_json": "{\"pattern\": \"*\"}"}}, {"usage": {"input": 1, "cached": 0, "output": 1, "cost": 0.01}}],
        [{"text_delta": "done"}, {"usage": {"input": 1, "cached": 0, "output": 1, "cost": 0.01}}]
    ]);
    std::fs::write(t.path().join("s.json"), turns.to_string()).unwrap();
    let model = format!("script/{}", t.path().join("s.json").display());
    let run = |args: &[&str]| {
        let out = telar(t.path()).args(["run", "--trust", "-m", &model, "--cwd"]).arg(&proj).args(args).output().unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    let settings = |text: &str| std::fs::write(proj.join(".telar/settings.toml"), text).unwrap();
    for wide in ["max_cost = 0", "max_cost = 5"] {
        settings(wide);
        let (code, err) = run(&["hi"]);
        assert!(code == Some(3) && err.contains("were ignored: max_cost"), "{code:?} {err}");
    }
    settings("max_cost = 0.001");
    let (code, err) = run(&["hi"]);
    assert!(code == Some(3) && !err.contains("ignored"), "{err}");
    std::fs::remove_file(proj.join(".telar/settings.toml")).unwrap();
    std::fs::write(proj.join(".telar/recipes/r.toml"), "prompt = \"hi\"\nmax_cost = 5\n").unwrap();
    assert_eq!(run(&["--recipe", "r"]).0, Some(3));
    assert_eq!(run(&["--recipe", "r", "--max-cost", "5"]).0, Some(0), "the user's own word");
}

/// `telar agents` against a registry in a file, with an agent that opens no session until it
/// is signed in to.
#[cfg(unix)]
#[test]
fn an_agent_is_connected_signed_in_to_and_removed() {
    use std::os::unix::fs::PermissionsExt;
    let t = tempfile::tempdir().unwrap();
    let (proj, bin) = (t.path().join("proj"), t.path().join("bin"));
    std::fs::create_dir_all(&proj).unwrap();
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\n").unwrap();
    let (agent, mark) = (Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/acp_agent.py"), t.path().join("signed-in"));
    // In place of the real one, which would go to the network: drops `-y` and the package.
    std::fs::write(bin.join("npx"), format!("#!/bin/sh\nwhile [ \"$1\" != fake-agent@2.0.0 ]; do shift; done; shift\nexec python3 {} \"$@\"\n", agent.display())).unwrap();
    std::fs::set_permissions(bin.join("npx"), std::fs::Permissions::from_mode(0o755)).unwrap();
    let registry = t.path().join("registry.json");
    std::fs::write(&registry, serde_json::json!({"version": "1.0.0", "agents": [
        {"id": "fake", "name": "Fake Agent", "version": "2.0.0", "description": "For tests", "distribution": {"npx": {"package": "fake-agent@2.0.0", "args": [format!("signin={}", mark.display())]}}},
        {"id": "far", "name": "Far Agent", "version": "1.0.0", "distribution": {"binary": {}}},
    ]}).to_string()).unwrap();
    let path = std::env::join_paths(std::iter::once(bin.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap()))).unwrap();
    let run = |args: &[&str]| {
        let out = telar(t.path()).env("PATH", &path).env("TELAR_ACP_REGISTRY", &registry).args(args).output().unwrap();
        (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
    };
    let file = t.path().join("config/telar/acp.toml");

    let (ok, all) = run(&["agents", "list", "--all"]);
    assert!(ok && all.contains("Fake Agent") && all.contains("Far Agent: isn't made for this kind of computer"), "{all}");

    // Two sign-ins: the user picks. The one that would set LD_PRELOAD isn't among them.
    let (ok, says) = run(&["agents", "add", "fake"]);
    assert!(!ok && says.contains("web ") && says.contains("tty ") && !says.contains("bad "), "{says}");
    assert!(!file.exists(), "nothing is saved before it works");

    for way in ["web", "tty"] {
        let (ok, says) = run(&["agents", "add", "fake", "--sign-in", way]);
        assert!(ok && says.contains("-m acp/fake"), "{way}: {says}");
        assert!(mark.exists());
        assert!(run(&["agents", "list"]).1.lines().any(|l| l.starts_with("fake ") && l.contains("connected")));
        let (ok, says) = run(&["run", "-m", "acp/fake", "--mode", "ask", "--cwd", proj.to_str().unwrap(), "say hola"]);
        assert!(ok && says.contains("prompt 'say hola'"), "{says}");
        // Signed out behind Telar's back: the message says where to go.
        std::fs::remove_file(&mark).unwrap();
        let (ok, says) = run(&["run", "-m", "acp/fake", "--cwd", proj.to_str().unwrap(), "x"]);
        assert!(!ok && says.contains("telar agents add"), "{says}");
        assert!(run(&["agents", "remove", "fake"]).0);
        assert!(!std::fs::read_to_string(&file).unwrap().contains("fake"));
    }
    assert!(!run(&["agents", "remove", "fake"]).0);
    assert!(run(&["agents", "add", "far"]).1.contains("isn't made for this kind of computer"));
    assert!(run(&["agents", "add", "none"]).1.contains("no agent \"none\""));
}
