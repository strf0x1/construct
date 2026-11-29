"""Money helpers. Every amount is a Decimal; floats never touch money."""

from decimal import ROUND_HALF_EVEN, Decimal

CENT = Decimal("0.01")
LATE_FEE_RATE = Decimal("0.015")


def round_cents(amount: Decimal) -> Decimal:
    """Round an amount to whole cents."""
    return amount.quantize(CENT, rounding=ROUND_HALF_EVEN)


def late_fee(net: Decimal, gross: Decimal) -> Decimal:
    """The fee added to an overdue invoice."""
    return round_cents(gross * LATE_FEE_RATE)
