import unittest

from shop.money import format_money, parse_money
from shop.storage import load_orders
from shop.receipt import format_receipt


class ReceiptTest(unittest.TestCase):
    def test_money(self):
        self.assertEqual(format_money(1234), "$12.34")
        self.assertEqual(format_money(-50), "-$0.50")
        self.assertEqual(parse_money("$12.34"), 1234)
        self.assertEqual(parse_money("7.5"), 750)

    def test_receipt(self):
        o = load_orders("orders.json")[0]
        r = format_receipt(o)
        self.assertIn("Order A1 for Ada", r)
        self.assertIn("$47.63", r)
