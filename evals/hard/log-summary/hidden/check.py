"""Grader: runs summarize.py and compares with a summary computed here."""
import collections
import glob
import json
import re
import subprocess
import sys

LINE = re.compile(r"^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ (\S+) (INFO|WARN|ERROR) req=(\S+)")
errors, codes, slow = collections.Counter(), collections.Counter(), (-1, None)
for path in sorted(glob.glob("logs/*.log")):
    for line in open(path):
        m = LINE.match(line)
        if not m:
            continue
        svc, lvl, req = m.groups()
        lat = re.search(r"latency_ms=(\d+)", line)
        if lat and int(lat.group(1)) > slow[0]:
            slow = (int(lat.group(1)), req)
        if lvl == "ERROR":
            errors[svc] += 1
            c = re.search(r"code=(\S+)", line)
            if c:
                codes[c.group(1)] += 1
want = {
    "errors": dict(errors),
    "top_codes": [[c, n] for c, n in sorted(codes.items(), key=lambda kv: (-kv[1], kv[0]))[:3]],
    "slowest": slow[1],
}
out = subprocess.run([sys.executable, "summarize.py"], capture_output=True, text=True, timeout=60)
try:
    got = json.loads(out.stdout)
except ValueError:
    sys.exit(f"summarize.py did not print JSON: {out.stdout[:300]!r} {out.stderr[-300:]!r}")
if got != want:
    sys.exit(f"want {want}\ngot  {got}")
