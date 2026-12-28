"""Prints the monthly statement of a phone account."""

import json
import sys

WIDTH = 60
MINUTE = 0.085
TEXT = 0.04
GIGABYTE = 3.5
ZONES = {"eu": 0.0, "us": 0.32, "asia": 0.475, "sea": 2.9}


def print_statement(account):
    customer = account["customer"]
    plan = account["plan"]
    usage = account["usage"]
    print("=" * WIDTH)
    print(("Statement for " + customer["name"]).center(WIDTH).rstrip())
    print("=" * WIDTH)
    subtotal = 0
    taxfree = 0

    # the plan itself
    fee = plan["fee"]
    if customer.get("business"):
        fee = fee * 0.95
    print(f"{'Plan ' + plan['name']:<34}{'':>8}{fee:>18,.2f}")
    subtotal += fee

    # minutes over what the plan includes, by the started minute per call
    minutes = 0
    for call in usage.get("calls", []):
        if call.get("zone") is None:
            minutes += -(-call["seconds"] // 60)
    over = max(0, minutes - plan["minutes"])
    if over > 0:
        amount = over * MINUTE
        print(f"{'Extra minutes':<34}{over:>8}{amount:>18,.2f}")
        subtotal += amount

    # calls to other zones, dearest first; the EU is free but shown
    zones = {}
    for call in usage.get("calls", []):
        zone = call.get("zone")
        if zone is not None:
            zones[zone] = zones.get(zone, 0) + -(-call["seconds"] // 60)
    for zone in sorted(zones, key=lambda z: (-zones[z] * ZONES[z], z)):
        amount = zones[zone] * ZONES[zone]
        label = "Calls to " + (zone.upper() if len(zone) == 2 else zone.capitalize())
        if amount == 0:
            print(f"{label:<34}{zones[zone]:>8}{'free':>18}")
        else:
            print(f"{label:<34}{zones[zone]:>8}{amount:>18,.2f}")
        subtotal += amount

    # texts: above 1000 extra ones they are half price
    extra = max(0, usage.get("texts", 0) - plan["texts"])
    if extra:
        amount = 0
        left = extra
        if left > 1000:
            amount += 1000 * TEXT
            left -= 1000
            amount += left * TEXT / 2
        else:
            amount += left * TEXT
        print(f"{'Extra texts':<34}{extra:>8}{amount:>18,.2f}")
        subtotal += amount

    # data, by the tenth of a gigabyte
    if plan["data_gb"] is not None:
        used = usage.get("data_gb", 0)
        if used > plan["data_gb"]:
            gigabytes = round(used - plan["data_gb"], 1)
            if gigabytes > 0:
                amount = gigabytes * GIGABYTE
                if amount > 40:
                    amount = 40
                    print(f"{'Extra data (capped)':<34}{gigabytes:>8.1f}{amount:>18,.2f}")
                else:
                    print(f"{'Extra data':<34}{gigabytes:>8.1f}{amount:>18,.2f}")
                subtotal += amount
    else:
        print(f"{'Data, unlimited':<34}{usage.get('data_gb', 0):>8.1f}{'included':>18}")

    # things bought through the phone bill; donations carry no tax and get no discount
    for item in usage.get("purchases", []):
        amount = item["price"] * item.get("count", 1)
        label = item["name"]
        if item.get("donation"):
            label += " *"
            taxfree += amount
        if len(label) > 32:
            label = label[:29] + "..."
        print(f"{label:<34}{item.get('count', 1):>8}{amount:>18,.2f}")
        subtotal += amount

    print("-" * WIDTH)
    print(f"{'Subtotal':<42}{subtotal:>18,.2f}")

    # loyalty: 2 % per full five years, at most 10 %
    discount = 0
    years = account["year"] - customer["since"]
    if years >= 5:
        percent = min(10, years // 5 * 2)
        discount = (subtotal - taxfree) * percent / 100
        print(f"{'Loyalty discount ' + str(percent) + '%':<42}{-discount:>18,.2f}")

    tax = (subtotal - taxfree - discount) * 0.21
    print(f"{'Tax 21%':<42}{tax:>18,.2f}")
    total = subtotal - discount + tax

    for credit in account.get("credits", []):
        print(f"{'Credit: ' + credit['reason']:<42}{-credit['amount']:>18,.2f}")
        total -= credit["amount"]
    balance = account.get("previous_balance", 0)
    if balance:
        word = "Still open from last month" if balance > 0 else "Paid too much last month"
        print(f"{word:<42}{balance:>18,.2f}")
        total += balance

    print("=" * WIDTH)
    if total < 0:
        print(f"{'We owe you':<42}{-total:>18,.2f}")
    else:
        print(f"{'Total':<42}{total:>18,.2f}")
        if total > 250:
            print("You can pay this in two parts: call us.")
    if taxfree:
        print("* no tax on donations")
    if customer.get("business"):
        print("Business customer: tax is reverse-charged on request.")


def main(argv):
    if len(argv) != 1:
        print("usage: statement.py FILE", file=sys.stderr)
        return 2
    with open(argv[0], encoding="utf-8") as f:
        print_statement(json.load(f))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
