from shop.pricing import PRICES, total


def receipt(cart):
    rows = [(f"{name} x{count}", PRICES[name] * count) for name, count in cart.items()]
    rows.append(("Total", total(cart)))
    return "\n".join(f"{label:<12}{cents / 100:>7.2f}" for label, cents in rows)
