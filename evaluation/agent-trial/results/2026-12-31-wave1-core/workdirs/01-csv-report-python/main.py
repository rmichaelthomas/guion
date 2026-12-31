import csv
import sys


def quote(field):
    """Quote a CSV field only when CSV requires it."""
    if any(c in field for c in ',"\r\n'):
        return '"' + field.replace('"', '""') + '"'
    return field


def main():
    orders = {}
    totals = {}
    with open(sys.argv[1], newline="", encoding="utf-8-sig") as f:
        for row in csv.DictReader(f):
            if row["status"] == "cancelled":
                continue
            region = row["region"]
            orders[region] = orders.get(region, 0) + 1
            amount = int(row["quantity"]) * int(row["unit_price_cents"])
            totals[region] = totals.get(region, 0) + amount

    sys.stdout.reconfigure(encoding="utf-8", newline="")
    sys.stdout.write("region,orders,total_cents\n")
    for region in sorted(totals, key=lambda r: (-totals[r], r)):
        sys.stdout.write(f"{quote(region)},{orders[region]},{totals[region]}\n")


if __name__ == "__main__":
    main()
