"""Customer emails."""
from . import pricing
from .money import format_money
from .shipping import shipping_cost


def confirmation(order):
    grand = pricing.total(order) + shipping_cost(order)
    return (
        f"To: {order.customer.email}\n"
        f"Subject: Order {order.id} confirmed\n\n"
        f"Hi {order.customer.name},\n\n"
        f"Thanks for your order of {len(order.lines)} item(s). "
        f"You paid {format_money(grand)}, shipping included.\n"
    )


def shipped(order, tracking):
    return f"To: {order.customer.email}\nSubject: Order {order.id} shipped\n\nTracking number: {tracking}\n"
