"""Reading orders from JSON files."""
import json

from .models import Customer, Item, Line, Order


def load_orders(path):
    with open(path) as f:
        data = json.load(f)
    items = {i["sku"]: Item(i["sku"], i["name"], i["price"], i.get("weight_g", 0)) for i in data["items"]}
    orders = []
    for o in data["orders"]:
        c = o["customer"]
        orders.append(Order(
            id=o["id"],
            customer=Customer(c["name"], c["email"], c.get("country", "US")),
            lines=[Line(items[sku], qty) for sku, qty in o["lines"]],
            coupon=o.get("coupon"),
        ))
    return orders
