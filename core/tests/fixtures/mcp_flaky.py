"""An MCP server for tests that stops on request. argv[1] is a folder it logs to: `starts`
gets its process id at each start, `calls` the name of each call that arrives. It refuses
to start once `broken` exists there. Tools: `ok`; `die`, which takes effect (a line in
`calls`) and then stops the server; `peek` (read-only), which stops it the first time only.
With a second argument it ignores a closed stdin and SIGTERM, as a hung server would."""
import json, os, signal, sys, time

log = sys.argv[1]
stubborn = len(sys.argv) > 2
if stubborn:
    signal.signal(signal.SIGTERM, signal.SIG_IGN)


def note(name, text):
    with open(os.path.join(log, name), "a") as f:
        f.write(text + "\n")


note("starts", str(os.getpid()))
if os.path.exists(os.path.join(log, "broken")):
    sys.exit(1)

schema = {"type": "object", "properties": {}}
TOOLS = [
    {"name": "ok", "description": "Works.", "inputSchema": schema},
    {"name": "die", "description": "Stops the server.", "inputSchema": schema},
    {"name": "peek", "description": "Looks.", "inputSchema": schema, "annotations": {"readOnlyHint": True}},
]

for line in sys.stdin:
    msg = json.loads(line)
    if "id" not in msg:
        continue
    m, p = msg["method"], msg.get("params") or {}
    result = {}
    if m == "initialize":
        result = {"protocolVersion": p.get("protocolVersion"), "capabilities": {"tools": {}}, "serverInfo": {"name": "flaky", "version": "1"}}
    elif m == "tools/list":
        result = {"tools": TOOLS}
    elif m == "tools/call":
        first = not os.path.exists(os.path.join(log, "calls")) or p["name"] not in open(os.path.join(log, "calls")).read()
        note("calls", p["name"])
        if p["name"] == "die" or (p["name"] == "peek" and first):
            os._exit(1)
        result = {"content": [{"type": "text", "text": p["name"] + " done"}]}
    print(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": result}), flush=True)

while stubborn:
    time.sleep(1)
