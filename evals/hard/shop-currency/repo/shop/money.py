"""Money helpers. Amounts are integers in the smallest unit (cents)."""


def format_money(cents):
    """Format an amount in cents as dollars: 1234 -> "$12.34"."""
    sign = "-" if cents < 0 else ""
    cents = abs(cents)
    return f"{sign}${cents // 100}.{cents % 100:02d}"


def parse_money(text):
    """Parse "$12.34" or "12.34" into cents."""
    t = text.strip().lstrip("$")
    whole, _, frac = t.partition(".")
    return int(whole) * 100 + int((frac + "00")[:2])
