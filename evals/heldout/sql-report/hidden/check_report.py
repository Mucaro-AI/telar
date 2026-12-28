"""Compares the report with the same numbers worked out in Python, on several databases."""
import random
import sqlite3
import subprocess
import sys

COLUMNS = ["customer", "orders", "last_order", "ordered", "paid", "refunded", "open"]
rnd = random.Random(11)
schema = open("schema.sql", encoding="utf-8").read()
query = open("reports/customer_balance.sql", encoding="utf-8").read()


def expected(conn):
    rows = []
    for cid, name in conn.execute("SELECT id, name FROM customers").fetchall():
        orders = ordered = paid = refunded = 0
        last = None
        for oid, placed, status, shipping in conn.execute("SELECT id, placed, status, shipping_cents FROM orders WHERE customer_id = ?", (cid,)).fetchall():
            if status != "cancelled":
                orders += 1
                last = max(last or "", placed)
                ordered += shipping + sum(q * u for q, u in conn.execute("SELECT quantity, unit_cents FROM order_items WHERE order_id = ?", (oid,)))
            for kind, cents in conn.execute("SELECT kind, cents FROM transactions WHERE order_id = ?", (oid,)):
                if kind == "payment":
                    paid += cents
                else:
                    refunded += cents
        rows.append((cid, (name, orders, last, ordered, paid, refunded, ordered - paid + refunded)))
    rows.sort(key=lambda r: (-r[1][6], r[1][0], r[0]))
    return [r[1] for r in rows]


def compare(conn, what):
    cursor = conn.execute(query)
    names = [d[0].lower() for d in cursor.description]
    assert names == COLUMNS, f"columns: {names}"
    got, want = cursor.fetchall(), expected(conn)
    if got != want:
        lines = [f"{'ok   ' if g == w else 'WRONG'} got {g}, expected {w}" for g, w in zip(got, want)]
        sys.exit(f"{what}: {len(got)} rows, expected {len(want)}\n" + "\n".join(lines))


def made_up():
    conn = sqlite3.connect(":memory:")
    conn.executescript(schema)
    conn.execute("INSERT INTO products VALUES (1, 'x', 100)")
    order = 0
    for cid in range(1, 13):
        conn.execute("INSERT INTO customers VALUES (?, ?, 'NL')", (cid, rnd.choice(["Ash", "Beech", "Cedar", "Elm"])))
        for _ in range(rnd.choice([0, 0, 1, 2, 5])):
            order += 1
            status = rnd.choice(["new", "sent", "done", "cancelled"])
            conn.execute("INSERT INTO orders VALUES (?, ?, ?, ?, ?)", (order, cid, f"2026-0{rnd.randint(1, 9)}-1{rnd.randint(0, 9)}", status, rnd.choice([0, 500])))
            for _ in range(rnd.choice([0, 1, 2, 2, 3])):
                # The same line twice is possible, and must count twice.
                conn.execute("INSERT INTO order_items VALUES (?, 1, ?, ?)", (order, rnd.randint(1, 3), rnd.choice([100, 250])))
            for _ in range(rnd.choice([0, 1, 2, 3])):
                conn.execute("INSERT INTO transactions (order_id, day, kind, cents) VALUES (?, '2026-09-30', ?, ?)", (order, rnd.choice(["payment", "payment", "refund"]), rnd.choice([100, 250, 1000])))
    return conn


example = sqlite3.connect(":memory:")
example.executescript(schema)
example.executescript(open("seed.sql", encoding="utf-8").read())
compare(example, "example data")
for n in range(40):
    compare(made_up(), f"made-up data {n}")
r = subprocess.run([sys.executable, "run.py", "customer_balance"], capture_output=True, text=True)
assert r.returncode == 0 and "Birch" in r.stdout, r.stderr
print("ok")
