"""Order totals."""
from .discounts import discount_for

TAX_RATE = {"US": 0.08, "DE": 0.19, "GB": 0.20, "JP": 0.10}


def subtotal(order):
    return sum(line.item.price * line.qty for line in order.lines)


def discount(order):
    return discount_for(order.coupon, subtotal(order))


def tax(order):
    rate = TAX_RATE.get(order.customer.country, 0.0)
    return round((subtotal(order) - discount(order)) * rate)


def total(order):
    return subtotal(order) - discount(order) + tax(order)
