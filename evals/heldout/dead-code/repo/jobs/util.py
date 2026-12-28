"""Small helpers."""

import csv
import os
import re
import time

DATA = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "data")
UNITS = ["B", "kB", "MB", "GB"]
VOWELS = "aeiou"
SLUG = re.compile(r"[^a-z0-9]+")


def data_path(name):
    return os.path.join(DATA, name)


def read_rows(name):
    with open(data_path(name), encoding="utf-8", newline="") as f:
        return list(csv.DictReader(f))


def read_pairs(name):
    """A file with `key = value` lines."""
    with open(data_path(name), encoding="utf-8") as f:
        return dict(re.split(r"\s*=\s*", line.strip(), maxsplit=1) for line in f if "=" in line)


def human_size(size):
    for unit in UNITS:
        if size < 1000 or unit == UNITS[-1]:
            return f"{size:.0f} {unit}" if unit == "B" else f"{size:.1f} {unit}"
        size /= 1000


def plural(n, word):
    return f"{n} {word}" + ("" if n == 1 else "s")


def article(word):
    return ("an " if word[0].lower() in VOWELS else "a ") + word


def shorten(text, width):
    return text if len(text) <= width else text[: width - 1].rstrip() + "…"


def slug(text):
    return SLUG.sub("-", text.lower()).strip("-")


def parse_amount(text):
    """Cents from text like `12.50` or `1,250`."""
    whole, _, cents = text.replace(",", "").partition(".")
    return int(whole) * 100 + int((cents + "00")[:2])


def show_amount(cents):
    return f"{cents // 100}.{cents % 100:02d}"


def timed(function):
    def wrapper(*args, **kwargs):
        start = time.monotonic()
        try:
            return function(*args, **kwargs)
        finally:
            print(f"{function.__name__} took {elapsed(start)}")

    return wrapper


def elapsed(start):
    return f"{time.monotonic() - start:.1f} s"


def chunks(items, size):
    return [items[i : i + size] for i in range(0, len(items), size)]
