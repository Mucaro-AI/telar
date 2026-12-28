"""python3 -m shop.cli receipt orders.json [--id ID] | email orders.json --id ID"""
import argparse

from .emails import confirmation
from .receipt import format_receipt
from .storage import load_orders


def main(argv=None):
    p = argparse.ArgumentParser(prog="shop")
    p.add_argument("command", choices=["receipt", "email"])
    p.add_argument("orders")
    p.add_argument("--id")
    a = p.parse_args(argv)
    orders = [o for o in load_orders(a.orders) if a.id in (None, o.id)]
    for o in orders:
        print(format_receipt(o) if a.command == "receipt" else confirmation(o))
        print()


if __name__ == "__main__":
    main()
