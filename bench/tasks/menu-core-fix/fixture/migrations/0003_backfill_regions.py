"""Backfill customers.region from customers.country."""

REGIONS = {
    "DE": "eu-central",
    "FR": "eu-west",
    "US": "us-east",
    "CA": "us-east",
    "JP": "ap-northeast",
}


def migrate(rows):
    for row in rows:
        row["region"] = REGIONS[row["country"]]
    return rows
