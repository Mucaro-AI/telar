"""Runs a report and prints it as a table."""

import argparse
import os
import sqlite3

HERE = os.path.dirname(os.path.abspath(__file__))


def read(*path):
    with open(os.path.join(HERE, *path), encoding="utf-8") as f:
        return f.read()


def example():
    conn = sqlite3.connect(":memory:")
    conn.executescript(read("schema.sql"))
    conn.executescript(read("seed.sql"))
    return conn


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("report")
    parser.add_argument("--db", help="a database file instead of the example data")
    args = parser.parse_args()
    conn = sqlite3.connect(f"file:{args.db}?mode=ro", uri=True) if args.db else example()
    cursor = conn.execute(read("reports", args.report + ".sql"))
    rows = [[d[0] for d in cursor.description]]
    rows += [["NULL" if v is None else str(v) for v in row] for row in cursor]
    widths = [max(len(r[i]) for r in rows) for i in range(len(rows[0]))]
    for row in rows:
        print("  ".join(v.ljust(w) for v, w in zip(row, widths)).rstrip())


if __name__ == "__main__":
    main()
