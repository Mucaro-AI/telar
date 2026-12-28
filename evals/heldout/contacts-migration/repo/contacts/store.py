"""Reading and writing contacts. Every function takes an open connection (see db.connect)."""


def _split(text):
    phones = []
    for entry in (text or "").split(";"):
        if entry.strip():
            label, colon, number = entry.partition(":")
            phones.append({"label": label.strip() if colon else "other", "number": (number if colon else label).strip()})
    return phones


def _join(phones):
    return "; ".join(f"{p['label']}: {p['number']}" for p in phones) or None


def _contact(conn, row):
    notes = conn.execute("SELECT count(*) FROM notes WHERE contact_id = ?", (row["id"],)).fetchone()[0]
    return {
        "id": row["id"],
        "name": row["name"],
        "email": row["email"],
        "starred": bool(row["starred"]),
        "phones": _split(row["phones"]),
        "notes": notes,
    }


def add_contact(conn, name, email=None, phones=()):
    """Adds a contact and returns its id. `phones` are dicts with `label` and `number`."""
    cursor = conn.execute("INSERT INTO contacts (name, email, phones) VALUES (?, ?, ?)", (name, email, _join(phones)))
    conn.commit()
    return cursor.lastrowid


def get_contact(conn, contact_id):
    """The contact as a dict with `id`, `name`, `email`, `starred`, `phones` (dicts with `label`
    and `number`, in their order) and `notes` (how many there are), or None."""
    row = conn.execute("SELECT * FROM contacts WHERE id = ?", (contact_id,)).fetchone()
    return _contact(conn, row) if row else None


def all_contacts(conn):
    """Every contact, as get_contact gives it, starred ones first, then by name."""
    rows = conn.execute("SELECT * FROM contacts ORDER BY starred DESC, name, id").fetchall()
    return [_contact(conn, row) for row in rows]


def set_phones(conn, contact_id, phones):
    """Replaces the phone numbers of a contact."""
    conn.execute("UPDATE contacts SET phones = ? WHERE id = ?", (_join(phones), contact_id))
    conn.commit()


def find_by_phone(conn, part):
    """The contacts that have a number containing `part`, each one once, by name."""
    rows = conn.execute("SELECT * FROM contacts WHERE phones LIKE ? ORDER BY name, id", (f"%{part}%",)).fetchall()
    found = [_contact(conn, row) for row in rows]
    return [c for c in found if any(part in p["number"] for p in c["phones"])]


def star(conn, contact_id, on=True):
    conn.execute("UPDATE contacts SET starred = ? WHERE id = ?", (int(on), contact_id))
    conn.commit()


def add_note(conn, contact_id, written, body):
    cursor = conn.execute("INSERT INTO notes (contact_id, written, body) VALUES (?, ?, ?)", (contact_id, written, body))
    conn.commit()
    return cursor.lastrowid


def delete_contact(conn, contact_id):
    """Deletes a contact and everything that belongs to it."""
    conn.execute("DELETE FROM contacts WHERE id = ?", (contact_id,))
    conn.commit()
