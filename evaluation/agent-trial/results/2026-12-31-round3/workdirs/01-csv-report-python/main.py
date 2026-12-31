import csv
import io
import sys


def main():
    totals = {}  # region -> [orders, total_cents]
    with open(sys.argv[1], newline="", encoding="utf-8-sig") as f:
        for row in csv.DictReader(f):
            if row["status"] == "cancelled":
                continue
            entry = totals.setdefault(row["region"], [0, 0])
            entry[0] += 1
            entry[1] += int(row["quantity"]) * int(row["unit_price_cents"])

    # newline="" keeps "\n" line endings on every platform.
    out = io.TextIOWrapper(sys.stdout.buffer, encoding="utf-8", newline="")
    writer = csv.writer(out, lineterminator="\n")
    writer.writerow(["region", "orders", "total_cents"])
    for region, (orders, total) in sorted(
        totals.items(), key=lambda item: (-item[1][1], item[0])
    ):
        writer.writerow([region, orders, total])
    out.flush()


if __name__ == "__main__":
    main()
