"""Catalog prices and promotions."""

from decimal import Decimal

from .money import round_cents

# The spring promotion. Ops tune it in the flag service (flag `spring_discount`).
SPRING_DISCOUNT = Decimal("0.10")


def discounted(price: Decimal) -> Decimal:
    """A catalog price with the spring promotion applied."""
    return round_cents(price * (1 - SPRING_DISCOUNT))
