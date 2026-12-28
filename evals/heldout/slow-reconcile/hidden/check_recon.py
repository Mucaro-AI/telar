"""Small random files against the original program, then a real month with a limit on the time."""
import hashlib
import os
import resource
import signal
import subprocess
import sys
import tempfile

seed = 7


def rnd(n):
    global seed
    seed = (seed * 1103515245 + 12345) % 2**31
    return (seed >> 8) % n


def files(folder, invoices, payments, customers, prices, days):
    """Writes the two files. Customers are spelled in several ways, as in real files."""

    def name(k):
        spelled = [f"Customer {k}", f"customer {k}", f" CUSTOMER {k} "]
        return spelled[rnd(3)]

    def amount(cents):
        return f"{cents // 100}.{cents % 100:02d}"

    a, b = os.path.join(folder, "invoices.csv"), os.path.join(folder, "payments.csv")
    with open(a, "w") as f:
        f.write("number,customer,issued,amount\n")
        for i in range(invoices):
            # Now and then a number comes twice: a second part of the same invoice.
            f.write(f"F-{i - (rnd(20) == 0)},{name(rnd(customers))},2026-03-{rnd(days) + 1:02d},{amount(1000 + rnd(prices))}\n")
    with open(b, "w") as f:
        f.write("ref,customer,day,amount\n")
        for i in range(payments):
            f.write(f"P{i - (rnd(20) == 0)},{name(rnd(customers + 1))},2026-03-{rnd(days) + 1:02d},{amount(1000 + rnd(prices))}\n")
    return a, b


def run(package, a, b, cpu_s=None):
    """The limit is on processor time, so that a busy machine doesn't fail a good solution."""
    limit = (lambda: resource.setrlimit(resource.RLIMIT_CPU, (cpu_s, cpu_s))) if cpu_s else None
    r = subprocess.run([sys.executable, "-m", package, a, b], capture_output=True, text=True, preexec_fn=limit)
    if cpu_s and r.returncode in (-signal.SIGKILL, -signal.SIGXCPU):
        sys.exit(f"a month with 30,000 invoices and payments takes more than {cpu_s} s")
    assert r.returncode == 0, r.stderr
    return r.stdout


with tempfile.TemporaryDirectory() as folder:
    for shape in [(0, 0, 1, 1, 1), (0, 5, 2, 5, 5), (6, 0, 2, 5, 5)] + [(5 + rnd(35), 5 + rnd(40), 1 + rnd(4), 3 + rnd(9), 1 + rnd(28)) for _ in range(10)]:
        a, b = files(folder, *shape)
        got, want = run("recon", a, b), run("recon_before", a, b)
        assert got == want, f"different report\n{open(a).read()}\n{open(b).read()}\n--- got ---\n{got}\n--- expected ---\n{want}"

    seed = 11  # so that the digest below does not depend on the small files
    a, b = files(folder, 30_000, 30_000, 3_000, 400, 28)
    got = run("recon", a, b, cpu_s=6)
    digest = hashlib.sha256(got.encode()).hexdigest()
    assert digest == "28ddd2b2fa1bbc6eb40e6c3119ae3f7d0a6a7aad76497a2502052d5c99ceeec5", f"different report for the big month ({digest})"
print("ok")
