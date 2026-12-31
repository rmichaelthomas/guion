import csv
import io
import sys


def format_row(row):
    # Write with the default "\r\n" terminator so that a field containing
    # either "\r" or "\n" gets quoted, then end the line with "\n" only.
    buf = io.StringIO()
    csv.writer(buf).writerow(row)
    return buf.getvalue().removesuffix("\r\n") + "\n"


def main():
    totals = {}  # region -> [order count, total cents]
    # utf-8-sig drops a byte order mark, if there is one, from the header.
    with open(sys.argv[1], newline="", encoding="utf-8-sig") as f:
        for row in csv.DictReader(f):
            if row["status"] == "cancelled":
                continue
            entry = totals.setdefault(row["region"], [0, 0])
            entry[0] += 1
            entry[1] += int(row["quantity"]) * int(row["unit_price_cents"])

    out = format_row(["region", "orders", "total_cents"])
    for region, (orders, total) in sorted(
        totals.items(), key=lambda item: (-item[1][1], item[0])
    ):
        out += format_row([region, orders, total])
    sys.stdout.buffer.write(out.encode("utf-8"))


if __name__ == "__main__":
    main()
