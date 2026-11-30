import unittest
from decimal import Decimal

from billing.money import late_fee, round_cents


class MoneyTest(unittest.TestCase):
    def test_round_cents(self):
        self.assertEqual(round_cents(Decimal("10.004")), Decimal("10.00"))
        self.assertEqual(round_cents(Decimal("10.006")), Decimal("10.01"))

    def test_late_fee_is_positive(self):
        self.assertGreater(late_fee(Decimal("100.00"), Decimal("120.00")), 0)


if __name__ == "__main__":
    unittest.main()
