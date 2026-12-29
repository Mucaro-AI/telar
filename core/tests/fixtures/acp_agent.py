"""A minimal ACP v1 agent for tests. Each prompt: thinks, reads greet.txt, asks to edit it
(hello -> hola), applies the edit only if allowed, sends a plan and usage, and ends with
a message naming its mode and the prompt. With `signin=<file>` it opens no session until that
file is there: `authenticate` makes it, and so does the agent run with `--login`."""
import json, os, sys

mode = "default"
cost = 0.0
waiting = {}  # request id -> callback
signin = next((a[7:] for a in sys.argv if a.startswith("signin=")), None)
if "--login" in sys.argv:
    assert os.environ["FROM"] == "the agent"
    open(signin, "w").close()
    sys.exit()


def send(m):
    sys.stdout.write(json.dumps(m) + "\n")
    sys.stdout.flush()


def update(sid, u):
    send({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": sid, "update": u}})


def turn(sid, pid, prompt):
    text, pictures = prompt[0]["text"], [b["mimeType"] for b in prompt[1:] if b["type"] == "image" and b["data"]]
    global cost
    for t in ["Where is ", "the greeting?"]:
        update(sid, {"sessionUpdate": "agent_thought_chunk", "content": {"type": "text", "text": t}})
    update(sid, {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Looking. "}})
    body = open("greet.txt").read()
    update(sid, {"sessionUpdate": "tool_call", "toolCallId": "r1", "title": "Read greet.txt", "kind": "read", "status": "pending", "rawInput": {"file_path": "greet.txt"}})
    update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": "r1", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": body}}]})
    # The edit's input arrives in an update, as real adapters do.
    update(sid, {"sessionUpdate": "tool_call", "toolCallId": "e1", "title": "Edit greet.txt", "kind": "edit", "status": "pending"})
    update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": "e1", "rawInput": {"file_path": "greet.txt", "old_string": "hello", "new_string": "hola"}, "content": [{"type": "diff", "path": os.path.abspath("greet.txt"), "oldText": "hello", "newText": "hola"}]})

    def after(outcome):
        global cost
        allowed = outcome.get("outcome") == "selected" and outcome.get("optionId", "").startswith("allow")
        if allowed:
            new = open("greet.txt").read().replace("hello", "hola")
            open("greet.txt", "w").write(new)
        update(sid, {"sessionUpdate": "tool_call_update", "toolCallId": "e1", "status": "completed" if allowed else "failed", "content": [{"type": "content", "content": {"type": "text", "text": "edited" if allowed else "rejected"}}]})
        update(sid, {"sessionUpdate": "plan", "entries": [{"content": "Read the file", "priority": "high", "status": "completed"}, {"content": "Say hola", "priority": "high", "status": "in_progress"}]})
        cost += 0.002
        update(sid, {"sessionUpdate": "usage_update", "used": 1200, "size": 200000, "cost": {"amount": cost, "currency": "USD"}})
        update(sid, {"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": f"Done ({'edited' if allowed else 'not allowed'}, mode {mode}, prompt {text.split(chr(10))[-1]!r}{', saw ' + pictures[0] if pictures else ''})."}})
        send({"jsonrpc": "2.0", "id": pid, "result": {"stopReason": "end_turn"}})

    waiting[900 + pid] = after
    send({"jsonrpc": "2.0", "id": 900 + pid, "method": "session/request_permission", "params": {"sessionId": sid, "toolCall": {"toolCallId": "e1"}, "options": [
        {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
        {"optionId": "allow-always", "name": "Always", "kind": "allow_always"},
        {"optionId": "reject", "name": "Reject", "kind": "reject_once"}]}})


for line in sys.stdin:
    m = json.loads(line)
    method, mid = m.get("method"), m.get("id")
    if method is None:
        cb = waiting.pop(mid, None)
        if cb:
            cb(m["result"]["outcome"])
    elif method == "initialize":
        send({"jsonrpc": "2.0", "id": mid, "result": {"protocolVersion": 1, "agentCapabilities": {"promptCapabilities": {"image": "images" in sys.argv}}, "agentInfo": {"name": "fake", "version": "0"}, "authMethods": [{"id": "web", "name": "Browser"}, {"id": "tty", "name": "Terminal", "type": "terminal", "args": ["--login"], "env": {"FROM": "the agent"}}, {"id": "bad", "name": "Bad", "type": "terminal", "env": {"LD_PRELOAD": "x"}}] if signin else []}})
    elif method == "authenticate":
        open(signin, "w").close()
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    elif method == "session/new" and signin and not os.path.exists(signin):
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32000, "message": "Authentication required"}})
    elif method == "session/new":
        send({"jsonrpc": "2.0", "id": mid, "result": {"sessionId": "s1", "modes": {"currentModeId": "default", "availableModes": [{"id": i, "name": i} for i in ["default", "acceptEdits", "plan", "bypassPermissions"]]}}})
    elif method == "session/set_mode":
        mode = m["params"]["modeId"]
        send({"jsonrpc": "2.0", "id": mid, "result": {}})
    elif method == "session/prompt":
        turn(m["params"]["sessionId"], mid, m["params"]["prompt"])
    elif method == "session/cancel":
        pass
    elif mid is not None:
        send({"jsonrpc": "2.0", "id": mid, "error": {"code": -32601, "message": "no"}})
