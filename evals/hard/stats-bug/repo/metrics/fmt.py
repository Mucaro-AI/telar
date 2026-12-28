"""Formatting for reports."""


def ms(x):
    return f"{x:.1f} ms"


def table(rows):
    width = max(len(k) for k, _ in rows)
    return "\n".join(f"{k:<{width}}  {v}" for k, v in rows)
