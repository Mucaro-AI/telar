"""Plain-text receipts."""
from . import pricing
from .money import format_money


def format_receipt(order):
    rows = [f"Order {order.id} for {order.customer.name}"]
    for line in order.lines:
        rows.append(f"  {line.qty} x {line.item.name:<20} {format_money(line.item.price * line.qty):>10}")
    rows.append(f"  {'Subtotal':<24} {format_money(pricing.subtotal(order)):>10}")
    if pricing.discount(order):
        rows.append(f"  {'Discount (' + order.coupon + ')':<24} {format_money(-pricing.discount(order)):>10}")
    rows.append(f"  {'Tax':<24} {format_money(pricing.tax(order)):>10}")
    rows.append(f"  {'Total':<24} {format_money(pricing.total(order)):>10}")
    return "\n".join(rows)
