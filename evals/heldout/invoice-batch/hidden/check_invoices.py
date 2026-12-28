"""expected.json holds what every customer gets when it is handled alone in a new process."""
import io
import itertools
import json
import subprocess
import sys

expected = json.load(open("expected.json", encoding="utf-8"))
ids = list(expected["invoice"])


def run(*args):
    r = subprocess.run([sys.executable, "-m", "billing", *args], capture_output=True, text=True, encoding="utf-8")
    assert r.returncode == 0, r.stderr
    return r.stdout


def same(got, want, what):
    assert got == want, f"{what}:\n{got}\n--- expected ---\n{want}"


for i in ids:
    same(run("invoice", i), expected["invoice"][i], f"invoice {i} alone")
same(run("invoice", "--all"), "\n".join(expected["invoice"].values()), "invoice --all")
same(run("invoice", *reversed(ids)), "\n".join(expected["invoice"][i] for i in reversed(ids)), "invoices in reverse")
same(run("remind"), "".join(t + "\n" for t in expected["reminder"].values() if t), "remind")

# Many in one process: with one Book, with a new one each time, and invoices mixed with reminders.
from billing.cli import main
from billing.customers import Book
from billing.reminders import reminder_for

shared = Book()
for a, b in itertools.permutations(ids, 2):
    for book in (shared, None):
        for i in (a, b, b):
            out = io.StringIO()
            main(["invoice", i], book, out)
            same(out.getvalue(), expected["invoice"][i], f"invoice {i} after {a}")
            bk = book or Book()
            same(reminder_for(bk, bk.get(i)) or "", expected["reminder"][i], f"reminder {i} after {a}")
print("ok")
