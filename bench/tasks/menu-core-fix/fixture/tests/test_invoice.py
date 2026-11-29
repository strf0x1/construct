import unittest
from decimal import Decimal

from billing.invoice import render_header, total
from billing.pricing import discounted
from gen.invoice import Invoice


class InvoiceTest(unittest.TestCase):
    def setUp(self):
        self.inv = Invoice(number="INV-1", customer_id="C-9", net=Decimal("100.00"), tax=Decimal("19.00"))

    def test_total(self):
        self.assertEqual(total(self.inv), Decimal("119.00"))

    def test_header(self):
        self.assertEqual(render_header(self.inv), "Invoice INV-1 for C-9")

    def test_discount_lowers_price(self):
        self.assertLess(discounted(Decimal("50.00")), Decimal("50.00"))


if __name__ == "__main__":
    unittest.main()
