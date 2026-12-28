from dataclasses import dataclass, field


@dataclass
class Item:
    sku: str
    name: str
    price: int  # smallest currency unit
    weight_g: int = 0


@dataclass
class Line:
    item: Item
    qty: int


@dataclass
class Customer:
    name: str
    email: str
    country: str = "US"


@dataclass
class Order:
    id: str
    customer: Customer
    lines: list = field(default_factory=list)
    coupon: str | None = None
