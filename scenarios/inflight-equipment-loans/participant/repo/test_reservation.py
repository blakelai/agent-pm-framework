import unittest
from src.reservation import reserve, checkout

class ExistingScope(unittest.TestCase):
    def test_24_hour_hold_and_after_expiration(self):
        self.assertEqual(reserve(0, "fixture")["expires_at"], 24)
        self.assertFalse(checkout(set(), "projector", 25, 24))

    def test_duplicate_checkout(self):
        ledger = set()
        self.assertTrue(checkout(ledger, "projector", 1, 24))
        self.assertFalse(checkout(ledger, "projector", 2, 24))

if __name__ == "__main__":
    unittest.main()
