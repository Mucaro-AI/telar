"""Shipping prices by weight."""
from .money import format_money

BANDS = [(500, 499), (2000, 899), (10000, 1999)]  # (max grams, price)
HEAVY = 4999


def weight(order):
    return sum(line.item.weight_g * line.qty for line in order.lines)


def shipping_cost(order):
    w = weight(order)
    for limit, price in BANDS:
        if w <= limit:
            return price
    return HEAVY


def quote_text(order):
    """One line for the checkout page."""
    return f"Shipping ({weight(order)} g): {format_money(shipping_cost(order))}"
