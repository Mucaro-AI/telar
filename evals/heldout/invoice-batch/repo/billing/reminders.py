"""Reminders for customers who are late with a payment."""

from billing.money import show

OPENING = {
    "friendly": "Dear {name}, it may have slipped your mind:",
    "firm": "{name}: despite our earlier letter",
}


def reminder_for(book, customer):
    """The text of a customer's reminder, or None when it is not late enough for one."""
    settings = book.settings_for(customer)
    rules = settings["reminder"]
    if customer.days_late < rules["after_days"]:
        return None
    text = OPENING[rules["tone"]].format(name=customer.name)
    text += f" your payment is {customer.days_late} days late."
    if rules["fee"]:
        text += f" We have to charge {show(rules['fee'], settings['currency'])} for this reminder."
    return text
