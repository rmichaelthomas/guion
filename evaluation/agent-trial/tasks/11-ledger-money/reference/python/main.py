import csv
import sys
from decimal import ROUND_HALF_EVEN, Decimal

CENT = Decimal("0.01")
totals = {}
with open(sys.argv[1], newline="", encoding="utf-8") as handle:
    for row in csv.DictReader(handle):
        value = (Decimal(row["amount"]) * Decimal(row["rate"])).quantize(CENT, ROUND_HALF_EVEN)
        totals[row["account"]] = totals.get(row["account"], Decimal("0.00")) + value
for account in sorted(totals):
    print(f"{account} {totals[account] + Decimal('0.00')}")
print(f"TOTAL {sum(totals.values(), Decimal('0.00'))}")
