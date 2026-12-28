import os
import pathlib
import subprocess
import sys
import tempfile

from contacts import store
from contacts.db import connect

OLD = [
    # id, name, email, phones, starred, what must come out
    (1, "Ana", "ana@example.org", "home: 555-0101; work: 555-0102", 0, [("home", "555-0101"), ("work", "555-0102")]),
    (2, "Bo", None, "555-0200", 1, [("other", "555-0200")]),
    (4, "Chen", "chen@example.org", " Mobile :  +31 6 1234 ;; WORK: 555-0102 ; ", 0, [("mobile", "+31 6 1234"), ("work", "555-0102")]),
    (7, "Dee", "dee@example.org", None, 0, []),
    (8, "Eve", None, "", 0, []),
    (9, "Fay", None, "work: 555-0900; Fax: 555-0901; home:555-0900; 555-0901", 1, [("work", "555-0900"), ("fax", "555-0901")]),
    (12, "Gus", None, " ; ", 0, []),
]
NOTES = [(3, 1, "2026-01-01", "a"), (5, 1, "2026-01-02", "b"), (6, 9, "2026-01-03", "c")]


def manage(*args):
    r = subprocess.run([sys.executable, "manage.py", *args], capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    return r.stdout.strip()


def phones(contact):
    return [(p["label"], p["number"]) for p in contact["phones"]]


def columns(conn, table):
    return [r["name"] for r in conn.execute(f"PRAGMA table_info({table})")]


def as_dicts(pairs):
    return [{"label": l, "number": n} for l, n in pairs]


with tempfile.TemporaryDirectory() as folder:
    # A database as they are in use: version 3, with gaps in the ids and untidy text.
    path = os.path.join(folder, "old.db")
    conn = connect(path)
    conn.execute("CREATE TABLE schema_version (version INTEGER PRIMARY KEY)")
    for i, name in enumerate(["001_contacts", "002_notes", "003_search"], 1):
        conn.executescript(pathlib.Path(f"migrations/{name}.sql").read_text())
        conn.execute("INSERT INTO schema_version VALUES (?)", (i,))
    conn.executemany("INSERT INTO contacts (id, name, email, phones, starred) VALUES (?, ?, ?, ?, ?)", [r[:5] for r in OLD])
    conn.executemany("INSERT INTO notes VALUES (?, ?, ?, ?)", NOTES)
    conn.commit()
    conn.close()

    manage("migrate", path)
    assert int(manage("version", path)) >= 4
    assert manage("migrate", path) == "up to date"

    conn = connect(path)
    assert set(columns(conn, "contacts")) == {"id", "name", "email", "starred"}, columns(conn, "contacts")
    assert {"id", "contact_id", "label", "number"} <= set(columns(conn, "contact_phones"))
    rows = [tuple(r) for r in conn.execute("SELECT id, name, email, starred FROM contacts ORDER BY id")]
    assert rows == [(r[0], r[1], r[2], r[4]) for r in OLD], rows
    rows = [tuple(r) for r in conn.execute("SELECT id, contact_id, written, body FROM notes ORDER BY id")]
    assert rows == NOTES, f"notes: {rows}"
    for r in OLD:
        rows = [tuple(x) for x in conn.execute("SELECT label, number FROM contact_phones WHERE contact_id = ? ORDER BY id", (r[0],))]
        assert rows == r[5], f"{r[1]}: {rows}, expected {r[5]}"
        got = store.get_contact(conn, r[0])
        assert phones(got) == r[5], got
    assert conn.execute("PRAGMA foreign_key_check").fetchall() == []
    names = [t["name"] for t in conn.execute("SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%'")]
    assert set(names) == {"contacts", "contact_phones", "notes", "schema_version"}, f"tables left behind: {names}"

    # The store on the upgraded database, then on a new one.
    ids = lambda contacts: [c["id"] for c in contacts]
    assert ids(store.all_contacts(conn)) == [2, 9, 1, 4, 7, 8, 12]
    assert ids(store.find_by_phone(conn, "0102")) == [1, 4]
    assert ids(store.find_by_phone(conn, "555-090")) == [9], "a contact with two matching numbers is found once"
    assert ids(store.find_by_phone(conn, "work")) == []
    try:
        store.add_contact(conn, "Double", email="ana@example.org")
        raise SystemExit("email is no longer unique")
    except Exception as e:
        assert "UNIQUE" in str(e), e
        conn.rollback()
    conn.close()

    new = os.path.join(folder, "new.db")
    manage("migrate", new)
    for path in (path, new):
        conn = connect(path)
        z = store.add_contact(conn, "Zoe", "zoe@example.org", as_dicts([(" Home", "1-11 "), ("", "2-22"), ("work", "1-11")]))
        y = store.add_contact(conn, "Yan", phones=as_dicts([("home", "1-11")]))
        store.add_note(conn, z, "2026-02-01", "x")
        want = {"id": z, "name": "Zoe", "email": "zoe@example.org", "starred": False, "phones": as_dicts([("home", "1-11"), ("other", "2-22")]), "notes": 1}
        assert store.get_contact(conn, z) == want, store.get_contact(conn, z)
        assert ids(store.find_by_phone(conn, "1-1")) == [y, z]
        store.set_phones(conn, z, as_dicts([("Fax ", "3-33"), ("home", "1-11"), ("x", " 3-33")]))
        assert phones(store.get_contact(conn, z)) == [("fax", "3-33"), ("home", "1-11")]
        store.set_phones(conn, y, [])
        assert store.get_contact(conn, y)["phones"] == []
        store.star(conn, z)
        assert store.all_contacts(conn)[-1]["id"] == y
        store.delete_contact(conn, z)
        assert store.get_contact(conn, z) is None
        assert conn.execute("SELECT count(*) FROM contact_phones WHERE contact_id = ?", (z,)).fetchone()[0] == 0
        assert conn.execute("SELECT count(*) FROM notes WHERE contact_id = ?", (z,)).fetchone()[0] == 0
        conn.close()

        # What the store wrote must be there for the next connection.
        conn = connect(path)
        assert store.get_contact(conn, y)["name"] == "Yan" and store.get_contact(conn, z) is None
        conn.close()
print("ok")
