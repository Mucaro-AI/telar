"""Coupon codes and how much they take off a subtotal."""

COUPONS = {
    "TENOFF": ("percent", 10),
    "FIVER": ("fixed", 500),
    "BIGSPENDER": ("percent", 20),
}


def discount_for(code, subtotal):
    """The discount a coupon gives on a subtotal, never more than the subtotal."""
    if not code or code not in COUPONS:
        return 0
    kind, value = COUPONS[code]
    amount = subtotal * value // 100 if kind == "percent" else value
    return min(amount, subtotal)
