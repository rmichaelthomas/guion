# /// script
# requires-python = ">=3.9"
# dependencies = ["pyarrow"]
# ///
import csv
import json
import sys

import pyarrow as pa
import pyarrow.parquet as pq

SCHEMA = pa.schema([
    ("order_id", pa.int64()),
    ("customer_name", pa.string()),
    ("country", pa.string()),
    ("amount_cents", pa.int64()),
])


def main():
    customers_path, orders_path, output_path = sys.argv[1:4]

    with open(customers_path, encoding="utf-8-sig", newline="") as f:
        customers = {
            int(row["customer_id"]): (row["name"], row["country"])
            for row in csv.DictReader(f)
        }

    rows = []
    with open(orders_path, encoding="utf-8-sig") as f:
        for line in f:
            if not line.strip():
                continue
            order = json.loads(line)
            name, country = customers.get(order["customer_id"], ("unknown", "??"))
            rows.append({
                "order_id": order["order_id"],
                "customer_name": name,
                "country": country,
                "amount_cents": order["amount_cents"],
            })
    rows.sort(key=lambda row: row["order_id"])

    pq.write_table(pa.Table.from_pylist(rows, schema=SCHEMA), output_path)

    table = pq.read_table(output_path)
    totals = {}
    for country, amount in zip(table["country"].to_pylist(),
                               table["amount_cents"].to_pylist()):
        totals[country] = totals.get(country, 0) + amount

    sys.stdout.reconfigure(encoding="utf-8")
    print(f"rows={table.num_rows}")
    for country in sorted(totals):
        print(country, totals[country])


if __name__ == "__main__":
    main()
