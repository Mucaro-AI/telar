"""Works out an invoice and prints it."""

from dataclasses import dataclass

from billing.money import percent_of, show

WIDTH = 46


@dataclass
class Line:
    label: str
    cents: int


@dataclass
class Invoice:
    customer: str
    currency: str
    lines: list
    discount: int
    tax: int
    total: int
    footer: list


def make_invoice(book, customer):
    settings = book.settings_for(customer)
    lines = [Line(_label(u), u["quantity"] * u["unit_cents"]) for u in customer.usage]
    for name, cents in sorted(settings.get("surcharges", {}).items()):
        if cents:
            lines.append(Line(f"{name} surcharge", cents))
    subtotal = sum(line.cents for line in lines)
    discount = 0
    if subtotal >= settings["discount"]["min_total"]:
        discount = percent_of(subtotal, settings["discount"]["percent"])
    tax = percent_of(subtotal - discount, settings["tax_percent"])
    return Invoice(
        customer=customer.name,
        currency=settings["currency"],
        lines=lines,
        discount=discount,
        tax=tax,
        total=subtotal - discount + tax,
        footer=settings["footer"],
    )


def render_invoice(invoice):
    def row(label, cents):
        amount = show(cents, invoice.currency)
        return f"{label:<{WIDTH - len(amount)}}{amount}"

    out = [f"INVOICE  {invoice.customer}", "-" * WIDTH]
    out += [row(line.label, line.cents) for line in invoice.lines]
    out.append("-" * WIDTH)
    if invoice.discount:
        out.append(row("Discount", -invoice.discount))
    out.append(row("Tax", invoice.tax))
    out.append(row("Total", invoice.total))
    out.append("")
    out += invoice.footer
    return "\n".join(out) + "\n"


def _label(usage):
    return f"{usage['quantity']} x {usage['item']}"
