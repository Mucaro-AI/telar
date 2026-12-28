"""Compares the refactored statement.py with the original on many made-up accounts."""
import contextlib
import copy
import io
import json
import random
import subprocess
import sys
import tempfile

import statement
import statement_before

rnd = random.Random(20260412)


def account():
    a = {
        "year": 2026,
        "customer": {"name": rnd.choice(["Ana", "Bo de Vries", "Ångström & Zonen"]), "since": rnd.randint(1990, 2026)},
        "plan": {
            "name": rnd.choice(["S", "Plus", "Max"]),
            "fee": rnd.choice([0, 9.95, 24.95, 1250]),
            "minutes": rnd.choice([0, 100, 400]),
            "texts": rnd.choice([0, 50]),
            "data_gb": rnd.choice([None, 0, 5, 10]),
        },
        "usage": {},
    }
    if rnd.random() < 0.3:
        a["customer"]["business"] = True
    u = a["usage"]
    if rnd.random() < 0.8:
        u["calls"] = []
        for _ in range(rnd.randint(0, 12)):
            call = {"seconds": rnd.randint(0, 4000)}
            if rnd.random() < 0.5:
                call["zone"] = rnd.choice(["eu", "us", "asia", "sea"])
            u["calls"].append(call)
    if rnd.random() < 0.7:
        u["texts"] = rnd.choice([0, 50, 51, 700, 1050, 1051, 4321])
    if rnd.random() < 0.8:
        u["data_gb"] = rnd.choice([0, 5.04, 10, 10.05, round(rnd.uniform(0, 40), 2)])
    if rnd.random() < 0.6:
        u["purchases"] = []
        for _ in range(rnd.randint(0, 3)):
            item = {"name": rnd.choice(["Ringtone", "Parking", "A very long name for a purchase", "A very long name for a small purchase"]), "price": rnd.choice([0.5, 1.99, 0.333, 80])}
            if rnd.random() < 0.5:
                item["count"] = rnd.randint(1, 9)
            if rnd.random() < 0.4:
                item["donation"] = True
            u["purchases"].append(item)
    if rnd.random() < 0.4:
        a["credits"] = [{"reason": r, "amount": rnd.choice([2, 4.5, 60])} for r in ["outage", "goodwill"][: rnd.randint(0, 2)]]
    if rnd.random() < 0.4:
        a["previous_balance"] = rnd.choice([0, 12.5, 210.4, -3, -2000])
    return a


def printed(module, a):
    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        module.print_statement(copy.deepcopy(a))
    return out.getvalue()


def field(text, label):
    """The amount printed on the line that starts with `label`, or 0."""
    for line in text.splitlines():
        if line.startswith(label):
            return float(line.split()[-1].replace(",", ""))
    return 0.0


for n in range(1500):
    a = account()
    want = printed(statement_before, a)
    got = printed(statement, a)
    assert got == want, f"print_statement differs for {json.dumps(a)}\n{got}\n--- expected ---\n{want}"

    out = io.StringIO()
    with contextlib.redirect_stdout(out):
        data = statement.compute(copy.deepcopy(a))
        text = statement.render_text(json.loads(json.dumps(data)))
        plain = statement.render_text(data)
    assert out.getvalue() == "", "compute or render_text prints something"
    # Whether the string ends with the last line break is not said, so both are fine.
    for t in (text, plain):
        assert t.rstrip("\n") == want.rstrip("\n"), f"render_text differs for {json.dumps(a)}\n{t}\n--- expected ---\n{want}"

    assert data["customer"] == a["customer"]["name"], data["customer"]
    # Everything between the head and the first dashes is a line of the statement.
    lines = want.split("-" * 60)[0].splitlines()[3:]
    assert len(data["lines"]) == len(lines), (data["lines"], lines)
    for line, shown in zip(data["lines"], lines):
        assert shown.startswith(line["label"][:29]), (line, shown)
        assert isinstance(line["amount"], (int, float)), line
        last = shown.split()[-1]
        if last not in ("free", "included"):
            assert f"{line['amount']:,.2f}" == last, (line, shown)
        else:
            assert line["amount"] == 0, (line, shown)
        if shown.startswith("Plan "):
            assert line["quantity"] == 1, line
        else:
            assert abs(float(line["quantity"]) - float(shown[34:42])) < 0.051, (line, shown)
    assert abs(sum(l["amount"] for l in data["lines"]) - data["subtotal"]) < 1e-6, "subtotal is not the sum of the lines"
    assert f"{data['subtotal']:,.2f}" == f"{field(want, 'Subtotal'):,.2f}"
    assert data["discount"] > -1e-9 and abs(data["discount"] + field(want, "Loyalty discount")) < 0.0051, data["discount"]
    assert abs(data["tax"] - field(want, "Tax 21%")) < 0.0051
    total = field(want, "Total") or -field(want, "We owe you")
    assert abs(data["total"] - total) < 0.0051, (data["total"], total)
    exact = data["subtotal"] - data["discount"] + data["tax"] - sum(c["amount"] for c in a.get("credits", [])) + a.get("previous_balance", 0)
    assert abs(data["total"] - exact) < 1e-6, "amounts must not be rounded"

    with tempfile.NamedTemporaryFile("w", suffix=".json", encoding="utf-8") as f:
        if n < 5:
            json.dump(a, f)
            f.flush()
            run = lambda *args: subprocess.run([sys.executable, "statement.py", *args], capture_output=True, text=True, encoding="utf-8")
            r = run("--json", f.name)
            assert r.returncode == 0, r.stderr
            assert json.loads(r.stdout) == json.loads(json.dumps(data)), r.stdout
            assert run(f.name).stdout == want
print("ok")
