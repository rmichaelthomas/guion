import csv
import sys
from decimal import MAX_EMAX, MAX_PREC, MIN_EMIN, ROUND_HALF_EVEN, Decimal, getcontext

CENT = Decimal("0.01")


def fmt(value):
    if value == 0:
        value = Decimal("0.00")  # never print -0.00
    return f"{value:.2f}"


def main():
    # Unlimited precision, so products and sums are never rounded implicitly.
    context = getcontext()
    context.prec = MAX_PREC
    context.Emax = MAX_EMAX
    context.Emin = MIN_EMIN

    totals = {}
    with open(sys.argv[1], newline="", encoding="utf-8-sig") as f:
        for row in csv.DictReader(f):
            product = Decimal(row["amount"]) * Decimal(row["rate"])
            rounded = product.quantize(CENT, rounding=ROUND_HALF_EVEN)
            account = row["account"]
            totals[account] = totals.get(account, Decimal("0.00")) + rounded

    for account in sorted(totals):
        print(account, fmt(totals[account]))
    print("TOTAL", fmt(sum(totals.values(), Decimal("0.00"))))


if __name__ == "__main__":
    main()
