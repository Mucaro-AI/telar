import json
import os
import tempfile
import unittest

from shop.emails import confirmation
from shop.models import Customer, Item, Line, Order
from shop.money import format_money, parse_money
from shop.receipt import format_receipt
from shop.shipping import quote_text
from shop.storage import load_orders


def order(currency, price=1200):
    o = Order("C1", Customer("Ada", "ada@example.com"), [Line(Item("MUG", "Mug", price, 350), 2)])
    o.currency = currency
    return o


class CurrencyTest(unittest.TestCase):
    def test_format(self):
        self.assertEqual(format_money(1234), "$12.34")
        self.assertEqual(format_money(1234, "EUR"), "€12.34")
        self.assertEqual(format_money(1234, "GBP"), "£12.34")
        self.assertEqual(format_money(1500, "JPY"), "¥1500")
        self.assertEqual(format_money(-50, "EUR"), "-€0.50")
        self.assertEqual(format_money(5, "USD"), "$0.05")

    def test_parse(self):
        self.assertEqual(parse_money("€12.34", "EUR"), 1234)
        self.assertEqual(parse_money("¥1500", "JPY"), 1500)
        self.assertEqual(parse_money("£3", "GBP"), 300)
        self.assertEqual(parse_money("12.34"), 1234)

    def test_default_currency(self):
        o = Order("D", Customer("Bo", "bo@example.com"))
        self.assertEqual(o.currency, "USD")

    def test_load(self):
        data = {"items": [{"sku": "M", "name": "Mug", "price": 900}],
                "orders": [{"id": "1", "customer": {"name": "A", "email": "a@x"}, "lines": [["M", 1]], "currency": "EUR"},
                           {"id": "2", "customer": {"name": "B", "email": "b@x"}, "lines": [["M", 1]]}]}
        with tempfile.TemporaryDirectory() as d:
            p = os.path.join(d, "o.json")
            with open(p, "w") as f:
                json.dump(data, f)
            a, b = load_orders(p)
        self.assertEqual((a.currency, b.currency), ("EUR", "USD"))

    def test_documents_use_the_order_currency(self):
        o = order("EUR")
        for text in (format_receipt(o), quote_text(o), confirmation(o)):
            self.assertIn("€", text)
            self.assertNotIn("$", text)
        j = order("JPY", 1500)
        self.assertIn("¥3000", format_receipt(j))
