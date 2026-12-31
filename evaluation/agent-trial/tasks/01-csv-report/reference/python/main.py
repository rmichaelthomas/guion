import csv
import sys

totals = {}
with open(sys.argv[1], newline="", encoding="utf-8") as handle:
    for row in csv.DictReader(handle):
        if row["status"] == "cancelled":
            continue
        entry = totals.setdefault(row["region"], [0, 0])
        entry[0] += 1
        entry[1] += int(row["quantity"]) * int(row["unit_price_cents"])

out = csv.writer(sys.stdout, lineterminator="\n")
out.writerow(["region", "orders", "total_cents"])
for region, (orders, total) in sorted(totals.items(), key=lambda item: (-item[1][1], item[0])):
    out.writerow([region, orders, total])
