"""Creates and upgrades the database."""

import importlib.util
import os
import re
import sys

from contacts.db import connect

FOLDER = os.path.join(os.path.dirname(os.path.abspath(__file__)), "migrations")


def version(conn):
    conn.execute("CREATE TABLE IF NOT EXISTS schema_version (version INTEGER PRIMARY KEY)")
    return conn.execute("SELECT coalesce(max(version), 0) FROM schema_version").fetchone()[0]


def migrations():
    """(number, path) of every migration, in order."""
    found = []
    for name in os.listdir(FOLDER):
        match = re.fullmatch(r"(\d+)_\w+\.(sql|py)", name)
        if match:
            found.append((int(match[1]), os.path.join(FOLDER, name)))
    return sorted(found)


def migrate(conn, up_to=None):
    """Runs the migrations that have not run yet; returns their numbers."""
    done = []
    current = version(conn)
    for number, path in migrations():
        if number <= current or (up_to is not None and number > up_to):
            continue
        if path.endswith(".sql"):
            with open(path, encoding="utf-8") as f:
                conn.executescript(f.read())
        else:
            spec = importlib.util.spec_from_file_location(f"migration_{number}", path)
            module = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(module)
            module.upgrade(conn)
        conn.execute("INSERT INTO schema_version VALUES (?)", (number,))
        conn.commit()
        done.append(number)
    return done


def main(argv):
    if len(argv) != 2 or argv[0] not in ("migrate", "version"):
        print("usage: manage.py migrate|version FILE", file=sys.stderr)
        return 2
    conn = connect(argv[1])
    if argv[0] == "version":
        print(version(conn))
        return 0
    done = migrate(conn)
    print(f"ran {', '.join(map(str, done))}" if done else "up to date")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
