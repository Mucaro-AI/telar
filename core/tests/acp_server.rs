//! `telar acp` driven by a scripted client, with a scripted model.

use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

struct Editor {
    child: Child,
    stdin: Option<ChildStdin>,
    lines: Receiver<String>,
    next: u64,
}

impl Editor {
    fn start(home: &Path, turns: Value, args: &[&str]) -> Self {
        let script = home.join(format!("{}.json", telar::session::new_id()));
        std::fs::write(&script, turns.to_string()).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_telar"))
            .env("TELAR_HOME", home.join("data")).env("XDG_CONFIG_HOME", home.join("config")).env("HOME", home).env("TELAR_NO_KEYRING", "1")
            .env("TELAR_MODEL", format!("script/{}", script.display())).arg("acp").args(args)
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        let (tx, lines) = channel();
        let out = BufReader::new(child.stdout.take().unwrap());
        std::thread::spawn(move || out.lines().map_while(Result::ok).all(|l| tx.send(l).is_ok()));
        let mut e = Self { stdin: child.stdin.take(), child, lines, next: 0 };
        let init = e.call("initialize", json!({"protocolVersion": 1, "clientCapabilities": {}}), |_| None).0;
        assert_eq!((&init["protocolVersion"], &init["agentCapabilities"]["loadSession"]), (&json!(1), &json!(true)));
        e
    }

    fn send(&mut self, mut v: Value) {
        v["jsonrpc"] = "2.0".into();
        writeln!(self.stdin.as_mut().unwrap(), "{v}").unwrap();
    }

    fn request(&mut self, method: &str, params: Value) -> u64 {
        self.next += 1;
        self.send(json!({"id": self.next, "method": method, "params": params}));
        self.next
    }

    fn recv(&mut self) -> Value {
        let line = self.lines.recv_timeout(Duration::from_secs(30)).expect("a message from telar acp");
        let v: Value = serde_json::from_str(&line).unwrap_or_else(|_| panic!("not protocol on stdout: {line}"));
        assert_eq!(v["jsonrpc"], "2.0", "{line}");
        v
    }

    /// Waits for the answer to `id`: its result (or the error), and the updates before it.
    /// `pick` answers permission requests with an option id; None leaves one waiting.
    fn wait(&mut self, id: u64, pick: impl Fn(&Value) -> Option<&'static str>) -> (Value, Vec<Value>) {
        let mut updates = vec![];
        loop {
            let m = self.recv();
            match m["method"].as_str() {
                Some("session/update") => updates.push(m["params"]["update"].clone()),
                Some("session/request_permission") => {
                    if let Some(o) = pick(&m["params"]) {
                        self.send(json!({"id": m["id"], "result": {"outcome": {"outcome": "selected", "optionId": o}}}));
                    }
                }
                None if m["id"] == id => return (m.get("result").unwrap_or(&m["error"]).clone(), updates),
                _ => panic!("unexpected {m}"),
            }
        }
    }

    fn call(&mut self, method: &str, params: Value, pick: impl Fn(&Value) -> Option<&'static str>) -> (Value, Vec<Value>) {
        let id = self.request(method, params);
        self.wait(id, pick)
    }

    fn open(&mut self, cwd: &Path) -> String {
        let (r, _) = self.call("session/new", json!({"cwd": cwd, "mcpServers": []}), |_| None);
        r["sessionId"].as_str().unwrap_or_else(|| panic!("{r}")).to_string()
    }

    fn quit(mut self) {
        self.stdin.take();
        assert!(self.child.wait().unwrap().success());
    }
}

fn prompt(sid: &str, text: &str) -> Value {
    json!({"sessionId": sid, "prompt": [{"type": "text", "text": text}]})
}

fn tool(id: &str, name: &str, args: Value) -> Value {
    json!({"tool_call": {"id": id, "name": name, "args_json": args.to_string()}})
}

fn said(updates: &[Value], kind: &str) -> String {
    updates.iter().filter(|u| u["sessionUpdate"] == kind).filter_map(|u| u["content"]["text"].as_str()).collect()
}

fn project() -> (tempfile::TempDir, PathBuf) {
    let t = tempfile::tempdir().unwrap();
    let proj = t.path().join("proj");
    std::fs::create_dir(&proj).unwrap();
    std::fs::write(proj.join("greet.txt"), "hello\nworld\n").unwrap();
    let proj = proj.canonicalize().unwrap();
    (t, proj)
}

#[test]
fn a_thread_edits_asks_and_loads_again() {
    let (t, proj) = project();
    let turns = json!([
        [{"reasoning_delta": ""}, {"reasoning_delta": "They want "}, {"reasoning_delta": "Spanish."}, {"text_delta": "On it. "}, tool("1", "todo", json!({"items": [{"text": "edit", "status": "in_progress"}, {"text": "check", "status": "pending"}]})), tool("2", "edit", json!({"path": "greet.txt", "old_string": "hello", "new_string": "hola"}))],
        [tool("1", "bash", json!({"command": "touch ran"}))],
        [tool("1", "ask_user", json!({"question": "Which one?", "options": ["red", "blue"]}))],
        [{"text_delta": "All done."}],
    ]);
    let mut e = Editor::start(t.path(), turns, &[]);
    let (r, _) = e.call("session/new", json!({"cwd": proj, "mcpServers": []}), |_| None);
    let sid = r["sessionId"].as_str().unwrap().to_string();
    assert_eq!(r["modes"]["currentModeId"], "ask");
    assert_eq!(r["modes"]["availableModes"].as_array().unwrap().len(), 5);

    let (r, ups) = e.call("session/prompt", prompt(&sid, "say hola"), |p| {
        let title = p["toolCall"]["title"].as_str().unwrap();
        Some(match title {
            "Edit greet.txt" => {
                assert_eq!(p["toolCall"]["content"][0]["newText"], "hola", "the change shows before it is allowed");
                "allow"
            }
            "`touch ran`" => {
                let kinds: Vec<&str> = p["options"].as_array().unwrap().iter().map(|o| o["kind"].as_str().unwrap()).collect();
                assert_eq!(kinds, ["allow_once", "allow_always", "reject_once"]);
                "reject"
            }
            "Which one?" => {
                assert_eq!(p["options"][1]["name"], "blue");
                "1"
            }
            t => panic!("{t}"),
        })
    });
    assert_eq!(r["stopReason"], "end_turn", "{r}");
    let text = said(&ups, "agent_message_chunk");
    assert_eq!(said(&ups, "agent_thought_chunk"), "They want Spanish.");
    assert!(ups.iter().all(|u| u["sessionUpdate"] != "agent_thought_chunk" || u["content"]["text"] != ""));
    assert!(text.contains("This folder isn't trusted") && text.find("trusted") < text.find("On it.") && text.ends_with("All done."), "{text}");
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hola\nworld\n");
    assert!(!proj.join("ran").exists());
    let plan = ups.iter().find(|u| u["sessionUpdate"] == "plan").unwrap();
    assert_eq!(plan["entries"][0], json!({"content": "edit", "priority": "medium", "status": "in_progress"}));
    // Every call has an id of its own, though the model used "1" again and again.
    let calls: Vec<&Value> = ups.iter().filter(|u| u["sessionUpdate"] == "tool_call").collect();
    let ids: Vec<&str> = calls.iter().map(|c| c["toolCallId"].as_str().unwrap()).collect();
    assert_eq!(ids, ["call-1", "call-2", "call-3"]);
    assert_eq!((&calls[0]["kind"], &calls[0]["locations"][0]["path"]), (&json!("edit"), &json!(proj.join("greet.txt"))));
    let last = |id: &str| ups.iter().rev().find(|u| u["toolCallId"] == id).unwrap();
    // The finished edit shows the whole file, so its line numbers are right.
    assert_eq!(last("call-1")["status"], "completed");
    assert_eq!(last("call-1")["content"], json!([{"type": "diff", "path": proj.join("greet.txt"), "oldText": "hello\nworld\n", "newText": "hola\nworld\n"}]));
    assert_eq!(last("call-2")["status"], "failed");
    assert!(last("call-3")["content"][0]["content"]["text"].as_str().unwrap().contains("The user answered: blue"));

    // Another mode: edits are refused without a question.
    assert_eq!(e.call("session/set_mode", json!({"sessionId": sid, "modeId": "plan"}), |_| None).0, json!({}));
    let (r, _) = e.call("session/set_mode", json!({"sessionId": sid, "modeId": "nope"}), |_| None);
    assert!(r["message"].as_str().unwrap().contains("no such session or mode"), "{r}");
    e.quit();

    // Loaded later, twice: the second load has what the first one added.
    for (i, want) in ["first", "second"].iter().enumerate() {
        let mut e = Editor::start(t.path(), json!([[{"text_delta": format!("The {want} answer.")}]]), &[]);
        let (r, ups) = e.call("session/load", json!({"sessionId": sid, "cwd": proj, "mcpServers": []}), |_| None);
        assert_eq!(r["modes"]["currentModeId"], "ask", "{r}");
        assert!(said(&ups, "user_message_chunk").starts_with("say hola"), "{ups:?}");
        assert!(said(&ups, "agent_message_chunk").contains("On it. All done."), "{ups:?}");
        assert_eq!(said(&ups, "agent_message_chunk").contains("The first answer."), i == 1);
        assert_eq!(ups.iter().filter(|u| u["sessionUpdate"] == "tool_call").count(), 3);
        let (r, ups) = e.call("session/prompt", prompt(&sid, "more"), |_| None);
        assert_eq!(r["stopReason"], "end_turn", "{r}");
        assert!(said(&ups, "agent_message_chunk").ends_with(&format!("The {want} answer.")));
        e.quit();
    }
    let mut e = Editor::start(t.path(), json!([]), &[]);
    let (r, _) = e.call("session/load", json!({"sessionId": "nope", "cwd": proj, "mcpServers": []}), |_| None);
    assert_eq!(r["code"], -32602, "{r}");
    // A damaged log: the rest still loads, with a word about it. One that can't be read at all is
    // an error, not an empty conversation.
    let newest = std::fs::read_dir(t.path().join("data/sessions")).unwrap().map(|d| d.unwrap().path()).max().unwrap().join("events.jsonl");
    let text = std::fs::read_to_string(&newest).unwrap();
    std::fs::write(&newest, format!("{text}{{\"type\":\"us")).unwrap();
    let (_, ups) = e.call("session/load", json!({"sessionId": sid, "cwd": proj, "mcpServers": []}), |_| None);
    let shown = said(&ups, "agent_message_chunk");
    assert!(shown.contains("The second answer.") && shown.contains("1 line of this session's log couldn't be read"), "{shown}");
    std::fs::write(&newest, "{\"type\":\"us").unwrap();
    let (r, _) = e.call("session/load", json!({"sessionId": sid, "cwd": proj, "mcpServers": []}), |_| None);
    assert!(r["message"].as_str().unwrap().contains("can't be read"), "{r}");
    e.quit();
}

/// The process `pid` ends within a few seconds.
#[track_caller]
fn gone(pid: &str) {
    // Killed already, but the kernel may take a moment to clear it away.
    let runs = || Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status().unwrap().success();
    let until = Instant::now() + Duration::from_secs(5);
    while runs() {
        assert!(Instant::now() < until, "the command still runs");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The id a command wrote to `pid`.
#[track_caller]
fn started(proj: &Path) -> String {
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        match std::fs::read_to_string(proj.join("pid")) {
            Ok(p) if p.ends_with('\n') => return p.trim().to_string(),
            _ => assert!(Instant::now() < until, "the command never started"),
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// An editor that kills Telar instead of closing its stdin leaves no command running.
#[test]
fn a_signal_ends_the_commands_too() {
    let (t, proj) = project();
    let mut e = Editor::start(t.path(), json!([[tool("1", "bash", json!({"command": "sleep 60 & echo $! > pid; wait"}))]]), &["--mode", "full"]);
    let sid = e.open(&proj);
    assert!(e.call("session/prompt", prompt(&sid, " "), |_| None).0["message"].as_str().unwrap().contains("empty"));
    e.request("session/prompt", prompt(&sid, "wait"));
    let pid = started(&proj);
    assert!(Command::new("kill").arg(e.child.id().to_string()).status().unwrap().success());
    e.child.wait().unwrap();
    gone(&pid);
}

#[test]
fn cancel_kills_the_command_and_the_session_goes_on() {
    let (t, proj) = project();
    let turns = json!([
        [tool("1", "bash", json!({"command": "sleep 60 & echo $! > pid; wait"}))],
        [tool("2", "bash", json!({"command": "touch ran"}))],
        [{"text_delta": "Still here."}],
    ]);
    let mut e = Editor::start(t.path(), turns, &["--mode", "full"]);
    let sid = e.open(&proj);
    let id = e.request("session/prompt", prompt(&sid, "wait"));
    let pid = started(&proj);
    e.send(json!({"method": "session/cancel", "params": {"sessionId": sid}}));
    let (r, ups) = e.wait(id, |_| None);
    assert_eq!(r["stopReason"], "cancelled", "{r}");
    assert_eq!(ups.last().unwrap()["status"], "failed");
    gone(&pid);

    // Cancelled while it waits for an answer.
    e.call("session/set_mode", json!({"sessionId": sid, "modeId": "ask"}), |_| None);
    let id = e.request("session/prompt", prompt(&sid, "again"));
    while e.recv()["method"] != "session/request_permission" {}
    e.send(json!({"method": "session/cancel", "params": {"sessionId": sid}}));
    assert_eq!(e.wait(id, |_| None).0["stopReason"], "cancelled");
    assert!(!proj.join("ran").exists());

    let (r, ups) = e.call("session/prompt", prompt(&sid, "still there?"), |_| None);
    assert_eq!((&r["stopReason"], said(&ups, "agent_message_chunk").as_str()), (&json!("end_turn"), "Still here."));
    e.quit();
}

#[test]
fn subagents_that_run_together_keep_their_own_calls() {
    let (t, proj) = project();
    let explore = |id: &str, d: &str| tool(id, "task", json!({"description": d, "prompt": "Look.", "subagent_type": "explore"}));
    let fetch = |n: u32| json!([tool("s", "web_fetch", json!({"url": format!("https://example.test/{n}")}))]);
    // Both ask before either gets its answer from the model; their calls have the same id.
    let turns = json!([[explore("1", "first"), explore("2", "second")], fetch(1), fetch(2), [{"text_delta": "One."}], [{"text_delta": "Two."}], [{"text_delta": "Done."}]]);
    let mut e = Editor::start(t.path(), turns, &[]);
    let sid = e.open(&proj);
    let asked = std::cell::RefCell::new(vec![]);
    let (r, ups) = e.call("session/prompt", prompt(&sid, "look"), |p| {
        let c = &p["toolCall"];
        asked.borrow_mut().push(format!("{} {} {}", c["toolCallId"].as_str().unwrap(), c["title"].as_str().unwrap(), c["content"][0]["content"]["text"].as_str().unwrap()));
        Some("reject")
    });
    assert_eq!(r["stopReason"], "end_turn", "{r}");
    assert_eq!(asked.into_inner(), [
        "call-3 Fetch https://example.test/1 Asks because: subagent explore (first): ask mode",
        "call-4 Fetch https://example.test/2 Asks because: subagent explore (second): ask mode",
    ]);
    let states = |id: &str| ups.iter().filter(|u| u["toolCallId"] == id).filter_map(|u| u["status"].as_str()).collect::<Vec<_>>();
    assert_eq!((states("call-1"), states("call-2")), (vec!["pending", "in_progress", "completed"], vec!["pending", "in_progress", "completed"]));
    assert_eq!((states("call-3").last(), states("call-4").last()), (Some(&"failed"), Some(&"failed")));
    let at = |id: &str, s: &str| ups.iter().position(|u| u["toolCallId"] == id && u["status"] == s).unwrap();
    assert!(at("call-2", "in_progress") < at("call-1", "completed"), "the second runs while the first does");
    e.quit();
}

#[test]
fn the_editors_mcp_servers_work_and_a_missing_model_is_named() {
    let (t, proj) = project();
    let turns = json!([[tool("1", "mcp__echo__shout", json!({"text": "hi"}))], [{"text_delta": "ok"}]]);
    let mut e = Editor::start(t.path(), turns, &[]);
    let server = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mcp_echo.py");
    let (r, _) = e.call("session/new", json!({"cwd": proj, "mcpServers": [{"name": "echo", "command": "python3", "args": [server], "env": []}]}), |_| None);
    let sid = r["sessionId"].as_str().unwrap().to_string();
    let (_, ups) = e.call("session/prompt", prompt(&sid, "shout"), |p| {
        assert_eq!(p["toolCall"]["title"], "mcp__echo__shout");
        Some("allow")
    });
    assert!(ups.iter().any(|u| u["status"] == "completed" && u["content"][0]["content"]["text"] == "```\nHI\n```"), "{ups:?}");
    e.quit();

    let mut e = Editor::start(t.path(), json!([]), &["-m", "script/nowhere.json"]);
    let (r, _) = e.call("session/new", json!({"cwd": proj, "mcpServers": []}), |_| None);
    assert!(r["message"].as_str().unwrap().contains("nowhere.json"), "{r}");
    e.quit();
}

#[test]
fn a_picture_in_a_prompt_reaches_the_session_and_is_shown_again() {
    let (t, proj) = project();
    let mut e = Editor::start(t.path(), json!([[{"text_delta": "A square."}]]), &[]);
    let sid = e.open(&proj);
    let picture = |data: &str| json!({"sessionId": sid, "prompt": [{"type": "text", "text": "What is this?"}, {"type": "image", "mimeType": "image/gif", "data": data}]});
    // "<svg/>" and then a real PNG, whatever its claimed type.
    let (r, _) = e.call("session/prompt", picture("PHN2Zy8+"), |_| None);
    assert!(r["message"].as_str().unwrap().starts_with("only PNG"), "{r}");
    let data = "iVBORw0KGgoAAAANSUhEUgAAACgAAAAoCAIAAAA=";
    let (r, _) = e.call("session/prompt", picture(data), |_| None);
    assert_eq!(r["stopReason"], "end_turn", "{r}");
    let (_, updates) = e.call("session/load", json!({"sessionId": sid, "cwd": proj, "mcpServers": []}), |_| None);
    let shown = updates.iter().find(|u| u["content"]["type"] == "image").unwrap_or_else(|| panic!("{updates:?}"));
    assert_eq!((&shown["sessionUpdate"], &shown["content"]["mimeType"], &shown["content"]["data"]), (&json!("user_message_chunk"), &json!("image/png"), &json!(data)));
    e.quit();
}

#[test]
fn a_plan_is_a_permission_request_and_its_approval_switches_the_mode() {
    let (t, proj) = project();
    let plan = |id: &str, text: &str| json!([tool(id, "submit_plan", json!({"plan": text}))]);
    let turns = json!([
        plan("1", "# First"),
        [{"text_delta": "What should change?"}],
        plan("2", "# Second"),
        [tool("3", "edit", json!({"path": "greet.txt", "old_string": "hello", "new_string": "hola"}))],
        [{"text_delta": "Done."}],
        plan("4", "# Third"),
        [{"text_delta": "Still here."}],
    ]);
    let mut e = Editor::start(t.path(), turns, &["--mode", "plan"]);
    let sid = e.open(&proj);
    let ask = |p: &Value, text: &str| {
        assert_eq!((&p["toolCall"]["kind"], &p["toolCall"]["content"][0]["content"]["text"]), (&json!("switch_mode"), &json!(text)), "{p}");
        let options: Vec<(&str, &str)> = p["options"].as_array().unwrap().iter().map(|o| (o["optionId"].as_str().unwrap(), o["kind"].as_str().unwrap())).collect();
        assert_eq!(options, [("accept-edits", "allow_always"), ("ask", "allow_once"), ("revise", "reject_once")]);
    };
    let modes = |ups: &[Value]| -> Vec<Value> { ups.iter().filter(|u| u["sessionUpdate"] == "current_mode_update").map(|u| u["currentModeId"].clone()).collect() };

    let (r, ups) = e.call("session/prompt", prompt(&sid, "say hola"), |p| (ask(p, "# First"), Some("revise")).1);
    assert_eq!((&r["stopReason"], modes(&ups).len()), (&json!("end_turn"), 0));
    let shown = ups.iter().rev().find(|u| u["toolCallId"] == "call-1").unwrap();
    assert_eq!((&shown["status"], &shown["content"][0]["content"]["text"]), (&json!("failed"), &json!("# First")), "the plan stays readable");

    let (_, ups) = e.call("session/prompt", prompt(&sid, "in Spanish"), |p| (ask(p, "# Second"), Some("accept-edits")).1);
    assert_eq!(modes(&ups), ["accept-edits"]);
    assert_eq!(std::fs::read_to_string(proj.join("greet.txt")).unwrap(), "hola\nworld\n");

    // Cancelled while the plan waits: the mode stays, and the session goes on.
    e.call("session/set_mode", json!({"sessionId": sid, "modeId": "plan"}), |_| None);
    let id = e.request("session/prompt", prompt(&sid, "again"));
    while e.recv()["method"] != "session/request_permission" {}
    e.send(json!({"method": "session/cancel", "params": {"sessionId": sid}}));
    let (r, ups) = e.wait(id, |_| None);
    assert_eq!((&r["stopReason"], modes(&ups).len()), (&json!("cancelled"), 0));
    let (r, _) = e.call("session/prompt", prompt(&sid, "still there?"), |_| None);
    assert_eq!(r["stopReason"], "end_turn");
    e.quit();
}
