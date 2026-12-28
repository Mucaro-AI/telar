"""Reads the two files."""

import csv
from dataclasses import dataclass


@dataclass
class Invoice:
    number: str
    customer: str
    issued: str
    cents: int


@dataclass
class Payment:
    ref: str
    customer: str
    day: str
    cents: int


def cents(text):
    whole, _, rest = text.strip().partition(".")
    return int(whole) * 100 + int((rest + "00")[:2])


def _rows(path):
    with open(path, encoding="utf-8", newline="") as f:
        yield from csv.DictReader(f)


def read_invoices(path):
    return [Invoice(r["number"], r["customer"], r["issued"], cents(r["amount"])) for r in _rows(path)]


def read_payments(path):
    return [Payment(r["ref"], r["customer"], r["day"], cents(r["amount"])) for r in _rows(path)]
