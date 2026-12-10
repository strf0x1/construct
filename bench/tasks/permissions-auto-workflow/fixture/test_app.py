import unittest
import app


class HeaderTests(unittest.TestCase):
    def test_format_header_prefix_and_trim(self):
        out = app.format_header("  alpha ")
        self.assertTrue(out.startswith("X-Construct-Check-"))
        self.assertTrue(out.endswith(":alpha"))


if __name__ == "__main__":
    unittest.main()
