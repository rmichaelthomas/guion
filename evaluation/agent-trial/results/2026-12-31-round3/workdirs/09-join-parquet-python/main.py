# /// script
# requires-python = ">=3.10"
# dependencies = ["pyarrow"]
# ///
"""Join orders (JSONL) to customers (CSV), write Parquet, and summarise it."""
import csv
import json
import sys
from collections import defaultdict

import pyarrow as pa
import pyarrow.parquet as pq

SCHEMA = pa.schema([
    ("order_id", pa.int64()),
    ("customer_name", pa.string()),
    ("country", pa.string()),
    ("amount_cents", pa.int64()),
])


def main(customers_path, orders_path, output_path):
    with open(customers_path, encoding="utf-8-sig", newline="") as f:
        customers = {
            int(row["customer_id"]): (row["name"], row["country"])
            for row in csv.DictReader(f)
        }

    with open(orders_path, encoding="utf-8-sig") as f:
        orders = [json.loads(line) for line in f if line.strip()]
    orders.sort(key=lambda order: order["order_id"])

    rows = []
    for order in orders:
        name, country = customers.get(order["customer_id"], ("unknown", "??"))
        rows.append({
            "order_id": order["order_id"],
            "customer_name": name,
            "country": country,
            "amount_cents": order["amount_cents"],
        })
    pq.write_table(pa.Table.from_pylist(rows, schema=SCHEMA), output_path)

    # The summary comes from the file just written, as the brief requires.
    table = pq.read_table(output_path)
    totals = defaultdict(int)
    for country, amount in zip(table["country"].to_pylist(),
                               table["amount_cents"].to_pylist()):
        totals[country] += amount

    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    print(f"rows={table.num_rows}")
    for country in sorted(totals):
        print(country, totals[country])


if __name__ == "__main__":
    main(*sys.argv[1:])
