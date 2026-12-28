"""Writes the report."""

from recon_before.match import is_settled, same_customer


def money(cents):
    return f"{cents // 100}.{cents % 100:02d}"


def customers(invoices):
    """Every customer once, spelled as on its first invoice."""
    names = []
    for invoice in invoices:
        if not any(same_customer(invoice.customer, name) for name in names):
            names.append(invoice.customer)
    return [name.strip() for name in names]


def report(invoices, payments, matches):
    out = ""
    out += "MATCHED\n"
    for payment, invoice in matches:
        out += f"{payment.ref} {invoice.number} {money(payment.cents)}\n"

    out += "\nNO INVOICE\n"
    for payment in payments:
        if not any(matched is payment for matched, _ in matches):
            out += f"{payment.ref} {payment.customer.strip()} {money(payment.cents)}\n"

    out += "\nSTILL OPEN\n"
    for name in customers(invoices):
        open_cents = 0
        count = 0
        for invoice in invoices:
            if same_customer(invoice.customer, name) and not is_settled(invoice, matches):
                open_cents += invoice.cents
                count += 1
        paid = len([p for p in payments if same_customer(p.customer, name)])
        if count:
            out += f"{name}: {count} open, {money(open_cents)}; paid {paid} times\n"
    return out
