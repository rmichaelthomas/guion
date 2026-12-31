import csv
import sys
from decimal import MAX_EMAX, MAX_PREC, MIN_EMIN, ROUND_HALF_EVEN, Decimal, getcontext

CENT = Decimal("0.01")


def fmt(value):
    if value == 0:
        value = Decimal(0)  # never print -0.00
    return f"{value:.2f}"


def main():
    # Unbounded precision keeps every product and sum exact.
    ctx = getcontext()
    ctx.prec, ctx.Emax, ctx.Emin = MAX_PREC, MAX_EMAX, MIN_EMIN

    totals = {}
    with open(sys.argv[1], newline="", encoding="utf-8-sig") as f:
        for row in csv.DictReader(f):
            product = Decimal(row["amount"]) * Decimal(row["rate"])
            rounded = product.quantize(CENT, rounding=ROUND_HALF_EVEN)
            account = row["account"]
            totals[account] = totals.get(account, Decimal(0)) + rounded

    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    for account in sorted(totals):
        print(account, fmt(totals[account]))
    print("TOTAL", fmt(sum(totals.values(), Decimal(0))))


if __name__ == "__main__":
    main()
