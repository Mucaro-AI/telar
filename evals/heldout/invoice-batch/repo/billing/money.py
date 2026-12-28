"""Amounts are whole cents."""

SYMBOLS = {"EUR": "€", "USD": "$", "GBP": "£"}


def percent_of(cents, percent):
    """`percent` % of an amount, rounded half up to a whole cent."""
    return (cents * percent * 2 + 100) // 200


def show(cents, currency):
    sign = "-" if cents < 0 else ""
    cents = abs(cents)
    return f"{sign}{SYMBOLS[currency]}{cents // 100}.{cents % 100:02d}"
