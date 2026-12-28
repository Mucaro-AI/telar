"""Reads latency exports: CSV with a header row, one request per line."""
import csv


def read_latencies(path, column="latency_ms"):
    """The values of one numeric column, in file order. Blank cells are skipped."""
    with open(path, newline="") as f:
        rows = csv.reader(f)
        header = next(rows)
        idx = header.index(column)
        next(rows)  # skip the header
        out = []
        for row in rows:
            if idx < len(row) and row[idx].strip():
                out.append(float(row[idx]))
        return out
