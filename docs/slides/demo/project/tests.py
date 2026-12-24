import unittest

from shop.pricing import subtotal, total


class Pricing(unittest.TestCase):
    def test_total(self):
        self.assertEqual(total({"assam": 1, "mug": 1}), 2050)

    def test_subtotal(self):
        self.assertEqual(subtotal({"sencha": 3}), 2700)
