"""The tasks a schedule can name, and what can be done with a result `after` a step."""

import glob
import os
from collections import Counter, defaultdict

from jobs.util import chunks, data_path, parse_amount, plural, read_pairs, read_rows, show_amount, slug

LOW_STOCK = 5
BATCH = 25
VAT = {"NL": 21, "DE": 19, "FR": 20}
DEFAULT_VAT = 21
FTP_HOST = "ftp.old-supplier.example"
LEGACY_CODES = {"A1": "chairs", "B7": "tables"}


class Base:
    """What tasks share."""

    def stock(self):
        return read_rows("stock.csv")

    def orders(self, country=None):
        rows = read_rows("orders.csv")
        return [r for r in rows if country in (None, r["country"])]

    def customers(self):
        return sorted({r["customer"] for r in self.orders()})

    def legacy_name(self, code):
        return LEGACY_CODES.get(code, code)


class Tasks(Base):
    # stock

    def do_low_stock(self, limit=LOW_STOCK):
        """Names of the articles that have to be ordered."""
        return [r["name"] for r in self.stock() if int(r["count"]) < limit]

    def do_stock_value(self):
        total = sum(int(r["count"]) * parse_amount(r["price"]) for r in self.stock())
        return {"value": show_amount(total)}

    def do_stock_by_shelf(self):
        shelves = Counter()
        for r in self.stock():
            shelves[r["shelf"]] += int(r["count"])
        return dict(sorted(shelves.items()))

    def do_reorder_mail(self):
        names = self.do_low_stock()
        return f"please order: {', '.join(names)}" if names else "nothing to order"

    def do_price_list(self, prefix=""):
        return {slug(r["name"]): r["price"] for r in self.stock() if r["name"].startswith(prefix)}

    # orders

    def do_revenue(self, country=None):
        cents = sum(parse_amount(r["amount"]) for r in self.orders(country))
        return {"country": country or "all", "revenue": show_amount(cents)}

    def do_vat(self):
        """VAT per country, from amounts that include it."""
        out = defaultdict(int)
        for r in self.orders():
            rate = VAT.get(r["country"], DEFAULT_VAT)
            out[r["country"]] += round(parse_amount(r["amount"]) * rate / (100 + rate))
        return {country: show_amount(cents) for country, cents in sorted(out.items())}

    def do_best_customers(self, top=3):
        spent = Counter()
        for r in self.orders():
            spent[r["customer"]] += parse_amount(r["amount"])
        best = sorted(spent.items(), key=lambda kv: (-kv[1], kv[0]))[:top]
        return [f"{name} ({show_amount(cents)})" for name, cents in best]

    def do_newsletter(self):
        batches = chunks(self.customers(), BATCH)
        return plural(len(batches), "batch") + "es"

    def do_refunds(self):
        return [r for r in self.orders() if is_refund(r)]

    def do_settings(self):
        return read_pairs("shop.txt")

    # files

    def do_data_size(self, pattern="*"):
        return sum(os.path.getsize(p) for p in glob.glob(data_path(pattern)))

    def do_ftp_upload(self):
        return upload(FTP_HOST, self.do_price_list())


def upload(host, content):
    import ftplib

    with ftplib.FTP(host) as ftp:
        ftp.login()
        return ftp.storlines("STOR prices.txt", iter(content))


def is_refund(row):
    return row["amount"].startswith("-")


def country_name(code):
    return {"NL": "Netherlands", "DE": "Germany", "FR": "France"}.get(code, code)


# What a step can do with its result: `"after": "sort"` calls then_sort.


def then_sort(result):
    return sorted(result) if isinstance(result, list) else dict(sorted(result.items()))


def then_first(result):
    return result[0] if result else "none"


def then_count(result):
    return len(result)


def then_reverse(result):
    return result[::-1]
