import importlib
import unittest

backfill = importlib.import_module("migrations.0003_backfill_regions")


class BackfillTest(unittest.TestCase):
    def test_known_countries(self):
        rows = backfill.migrate([{"country": "DE"}, {"country": "US"}])
        self.assertEqual([r["region"] for r in rows], ["eu-central", "us-east"])


if __name__ == "__main__":
    unittest.main()
