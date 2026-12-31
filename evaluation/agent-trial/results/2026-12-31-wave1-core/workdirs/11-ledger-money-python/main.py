import csv
import sys
from decimal import MAX_EMAX, MAX_PREC, MIN_EMIN, ROUND_HALF_EVEN, Decimal, getcontext

CENT = Decimal("0.01")


def money(value):
    # Avoid printing "-0.00".
    if value == 0:
        value = Decimal(0)
    return f"{value:.2f}"


def main(path):
    # Unbounded precision, so products and sums are never rounded implicitly.
    context = getcontext()
    context.prec = MAX_PREC
    context.Emax = MAX_EMAX
    context.Emin = MIN_EMIN

    totals = {}
    with open(path, newline="", encoding="utf-8-sig") as handle:
        for row in csv.DictReader(handle):
            product = Decimal(row["amount"]) * Decimal(row["rate"])
            rounded = product.quantize(CENT, rounding=ROUND_HALF_EVEN)
            account = row["account"]
            totals[account] = totals.get(account, Decimal(0)) + rounded

    for account in sorted(totals):
        print(f"{account} {money(totals[account])}")
    print(f"TOTAL {money(sum(totals.values(), Decimal(0)))}")


if __name__ == "__main__":
    main(sys.argv[1])
