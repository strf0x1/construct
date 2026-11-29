"""Add customers with their country code."""


def migrate(rows):
    for row in rows:
        row.setdefault("country", None)
    return rows
