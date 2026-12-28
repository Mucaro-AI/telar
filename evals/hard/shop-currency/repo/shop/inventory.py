"""Stock levels."""


class Inventory:
    def __init__(self):
        self.stock = {}

    def add(self, sku, qty):
        self.stock[sku] = self.stock.get(sku, 0) + qty

    def reserve(self, order):
        """Take an order's items out of stock, or raise if any is short."""
        need = {}
        for line in order.lines:
            need[line.item.sku] = need.get(line.item.sku, 0) + line.qty
        short = [sku for sku, qty in need.items() if self.stock.get(sku, 0) < qty]
        if short:
            raise ValueError(f"not enough stock for {', '.join(sorted(short))}")
        for sku, qty in need.items():
            self.stock[sku] -= qty
