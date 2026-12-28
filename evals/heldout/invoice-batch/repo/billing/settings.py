"""The settings an invoice is made with, before the plan and the customer change them."""

DEFAULTS = {
    "currency": "EUR",
    "tax_percent": 21,
    "discount": {"percent": 0, "min_total": 0},
    "reminder": {"after_days": 14, "fee": 0, "tone": "friendly"},
    "footer": ["Payable within 30 days."],
}


def defaults():
    """A fresh copy of the defaults, for the caller to change."""
    return dict(DEFAULTS)
