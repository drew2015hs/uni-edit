import unittest

from scripts.ownership_checks import ownership_failures


class OwnershipCheckTests(unittest.TestCase):
    def test_product_and_reference_ownership_is_machine_enforced(self) -> None:
        self.assertEqual(ownership_failures(), [])


if __name__ == "__main__":
    unittest.main()
