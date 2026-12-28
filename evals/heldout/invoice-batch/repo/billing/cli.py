import argparse
import sys

from billing.customers import Book
from billing.invoice import make_invoice, render_invoice
from billing.reminders import reminder_for


def main(argv, book=None, out=sys.stdout):
    parser = argparse.ArgumentParser(prog="billing")
    commands = parser.add_subparsers(dest="command", required=True)
    invoice = commands.add_parser("invoice", help="print invoices")
    invoice.add_argument("customers", nargs="*", metavar="customer")
    invoice.add_argument("--all", action="store_true", help="every customer")
    commands.add_parser("remind", help="print the reminders that are due")
    args = parser.parse_args(argv)

    book = book or Book()
    if args.command == "remind":
        for customer in book.all():
            text = reminder_for(book, customer)
            if text:
                print(text, file=out)
        return 0

    if not args.all and not args.customers:
        parser.error("name a customer, or use --all")
    try:
        chosen = book.all() if args.all else [book.get(c) for c in args.customers]
    except LookupError as e:
        print(f"billing: {e.args[0]}", file=sys.stderr)
        return 1
    print("\n".join(render_invoice(make_invoice(book, c)) for c in chosen), end="", file=out)
    return 0
