# A tiny language server for lsp.rs tests: answers initialize, asks the client one
# question (to check it answers), and after each save publishes one error per line
# containing BAD, tagged with the document's version. Stale diagnostics go out first,
# as real servers sometimes do. For text with BAD it first reports progress and empty
# diagnostics while "indexing", for longer than the client's quiet period, as
# rust-analyzer does on a cold start. With --pull it acts like rust-analyzer after
# that: it offers textDocument/diagnostic and publishes nothing after the first version.
import json, sys, time

PULL = "--pull" in sys.argv

def diags_of(text):
    return [{"severity": 1, "message": l, "range": {"start": {"line": i, "character": 0}}} for i, l in enumerate(text.splitlines()) if "BAD" in l]

def read():
    n = 0
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            sys.exit(0)
        line = line.strip()
        if not line:
            break
        if line.lower().startswith(b"content-length:"):
            n = int(line.split(b":")[1])
    return json.loads(sys.stdin.buffer.read(n))

def send(m):
    b = json.dumps(m).encode()
    sys.stdout.buffer.write(b"Content-Length: %d\r\n\r\n" % len(b) + b)
    sys.stdout.buffer.flush()

docs = {}
while True:
    m = read()
    meth = m.get("method")
    if meth == "initialize":
        send({"jsonrpc": "2.0", "id": 99, "method": "workspace/configuration", "params": {"items": [{}]}})
        caps = {"textDocumentSync": 1}
        if PULL:
            caps["diagnosticProvider"] = {"interFileDependencies": True, "workspaceDiagnostics": False}
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"capabilities": caps}})
    elif meth == "textDocument/diagnostic":
        send({"jsonrpc": "2.0", "id": m["id"], "result": {"kind": "full", "items": diags_of(docs[m["params"]["textDocument"]["uri"]][1])}})
    elif meth == "textDocument/didOpen":
        td = m["params"]["textDocument"]
        docs[td["uri"]] = (td["version"], td["text"])
    elif meth == "textDocument/didChange":
        td = m["params"]["textDocument"]
        docs[td["uri"]] = (td["version"], m["params"]["contentChanges"][0]["text"])
    elif meth == "textDocument/didSave":
        uri = m["params"]["textDocument"]["uri"]
        v, text = docs[uri]
        if PULL:
            if v == 1:
                send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": v, "diagnostics": diags_of(text)}})
            continue
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": v - 1, "diagnostics": [{"severity": 1, "message": "stale", "range": {"start": {"line": 0, "character": 0}}}]}})
        if "BAD" in text:
            send({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "idx", "value": {"kind": "begin", "title": "Indexing"}}})
            send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": v, "diagnostics": []}})
            time.sleep(2)
            send({"jsonrpc": "2.0", "method": "$/progress", "params": {"token": "idx", "value": {"kind": "end"}}})
        diags = diags_of(text)
        send({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "version": v, "diagnostics": diags}})
