"""Tea shop prices, in cents."""

PRICES = {"assam": 650, "sencha": 900, "mug": 1400}


def subtotal(cart):
    return sum(PRICES[name] * count for name, count in cart.items())


def total(cart):
    return subtotal(cart)
