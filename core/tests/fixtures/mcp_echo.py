"""A minimal MCP server over stdio for tests: tools `echo` (read-only), which also
returns the pictures it gets in `images` (base64), and `shout`."""
import json, sys

TOOLS = [
    {"name": "echo", "description": "Echo the text back.", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}, "annotations": {"readOnlyHint": True}},
    {"name": "shout", "description": "Upper-case the text.", "inputSchema": {"type": "object", "properties": {"text": {"type": "string"}}, "required": ["text"]}},
]

for line in sys.stdin:
    msg = json.loads(line)
    if "id" not in msg:
        continue  # notifications
    m, p = msg["method"], msg.get("params") or {}
    if m == "initialize":
        result = {"protocolVersion": p.get("protocolVersion"), "capabilities": {"tools": {}}, "serverInfo": {"name": "echo", "version": "1"}}
    elif m == "tools/list":
        result = {"tools": TOOLS}
    elif m == "tools/call":
        text = p.get("arguments", {}).get("text", "")
        result = {"content": [{"type": "text", "text": text.upper() if p["name"] == "shout" else text}], "isError": False}
        result["content"] += [{"type": "image", "data": d, "mimeType": "image/png"} for d in p.get("arguments", {}).get("images", [])]
    else:
        print(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "error": {"code": -32601, "message": m}}), flush=True)
        continue
    print(json.dumps({"jsonrpc": "2.0", "id": msg["id"], "result": result}), flush=True)
