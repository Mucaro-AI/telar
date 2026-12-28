import unittest

from shop.models import Customer, Item, Line, Order
from shop import pricing


def order(country="US", coupon=None):
    mug = Item("MUG", "Coffee mug", 1200, 350)
    tee = Item("TEE", "T-shirt", 2500, 200)
    return Order("X", Customer("Ada", "ada@example.com", country), [Line(mug, 2), Line(tee, 1)], coupon)


class PricingTest(unittest.TestCase):
    def test_total_with_coupon(self):
        o = order(coupon="TENOFF")
        self.assertEqual(pricing.subtotal(o), 4900)
        self.assertEqual(pricing.discount(o), 490)
        self.assertEqual(pricing.tax(o), 353)
        self.assertEqual(pricing.total(o), 4763)

    def test_unknown_coupon_is_ignored(self):
        self.assertEqual(pricing.discount(order(coupon="NOPE")), 0)
