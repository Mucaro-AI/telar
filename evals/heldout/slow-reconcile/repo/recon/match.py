"""Finds the invoice that each payment is for."""

TOLERANCE = 2  # cents


def same_customer(a, b):
    return a.strip().lower() == b.strip().lower()


def match(invoices, payments):
    """Pairs of (payment, invoice), in the order of the payments."""
    matches = []
    for payment in payments:
        for invoice in invoices:
            if is_settled(invoice, matches):
                continue
            if not same_customer(invoice.customer, payment.customer):
                continue
            if abs(invoice.cents - payment.cents) <= TOLERANCE and invoice.issued <= payment.day:
                matches.append((payment, invoice))
                break
    return matches


def is_settled(invoice, matches):
    return any(settled is invoice for _, settled in matches)
