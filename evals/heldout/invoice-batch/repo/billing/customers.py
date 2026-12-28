"""Customers, their plans and what they used this month."""

import json
import os
from dataclasses import dataclass, field

from billing.layers import overlay
from billing.settings import defaults

DATA = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "data")


@dataclass
class Customer:
    id: str
    name: str
    plan: str
    settings: dict = field(default_factory=dict)
    usage: list = field(default_factory=list)
    days_late: int = 0


class Book:
    """All customers and plans of one data folder."""

    def __init__(self, folder=DATA):
        self.plans = _read(folder, "plans.json")
        usage = _read(folder, "usage.json")
        self.customers = {}
        for row in _read(folder, "customers.json"):
            self.customers[row["id"]] = Customer(
                id=row["id"],
                name=row["name"],
                plan=row["plan"],
                settings=row.get("settings", {}),
                usage=usage.get(row["id"], []),
                days_late=row.get("days_late", 0),
            )

    def get(self, customer_id):
        try:
            return self.customers[customer_id]
        except KeyError:
            raise LookupError(f"no such customer: {customer_id}") from None

    def all(self):
        return list(self.customers.values())

    def settings_for(self, customer):
        """The settings that hold for this customer: defaults, then plan, then its own."""
        settings = overlay(defaults(), self.plans[customer.plan])
        return overlay(settings, customer.settings)


def _read(folder, name):
    with open(os.path.join(folder, name), encoding="utf-8") as f:
        return json.load(f)
