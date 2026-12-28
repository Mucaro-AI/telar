import sys

from recon_before.match import match
from recon_before.read import read_invoices, read_payments
from recon_before.report import report


def main(argv):
    if len(argv) != 2:
        print("usage: python3 -m recon INVOICES PAYMENTS", file=sys.stderr)
        return 2
    invoices = read_invoices(argv[0])
    payments = read_payments(argv[1])
    matches = match(invoices, payments)
    sys.stdout.write(report(invoices, payments, matches))
    return 0


sys.exit(main(sys.argv[1:]))
