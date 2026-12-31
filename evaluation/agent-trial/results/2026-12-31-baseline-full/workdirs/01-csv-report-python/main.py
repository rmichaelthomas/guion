import csv
import sys


def quote(field):
    """Quote a CSV field only when CSV requires it."""
    if any(c in field for c in ',"\r\n'):
        return '"' + field.replace('"', '""') + '"'
    return field


def main():
    totals = {}  # region -> [orders, total_cents]
    with open(sys.argv[1], newline="", encoding="utf-8-sig") as f:
        for row in csv.DictReader(f):
            if row["status"] == "cancelled":
                continue
            entry = totals.setdefault(row["region"], [0, 0])
            entry[0] += 1
            entry[1] += int(row["quantity"]) * int(row["unit_price_cents"])

    lines = ["region,orders,total_cents"]
    for region, (orders, total) in sorted(totals.items(), key=lambda kv: (-kv[1][1], kv[0])):
        lines.append(f"{quote(region)},{orders},{total}")
    sys.stdout.buffer.write("".join(line + "\n" for line in lines).encode("utf-8"))


if __name__ == "__main__":
    main()
