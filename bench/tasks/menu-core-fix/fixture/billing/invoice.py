"""Invoice totals and the header line printed on every invoice."""

from gen.invoice import Invoice

from .money import round_cents


def total(inv: Invoice):
    return round_cents(inv.net + inv.tax)


def render_header(inv: Invoice) -> str:
    return f"Invoice {inv.number} for {inv.customer_id}"
