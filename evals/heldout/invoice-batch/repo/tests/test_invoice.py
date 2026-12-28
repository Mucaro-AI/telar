import unittest

from billing.customers import Book
from billing.invoice import make_invoice


class InvoiceTest(unittest.TestCase):
    def test_plain_customer(self):
        book = Book()
        invoice = make_invoice(book, book.get("alder"))
        self.assertEqual(invoice.discount, 0)
        self.assertEqual(invoice.total, 8954)

    def test_customer_discount(self):
        book = Book()
        invoice = make_invoice(book, book.get("birch"))
        self.assertEqual(invoice.discount, 4229)


if __name__ == "__main__":
    unittest.main()
