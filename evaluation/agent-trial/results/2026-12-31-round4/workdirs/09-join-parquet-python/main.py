# /// script
# requires-python = ">=3.9"
# dependencies = ["pyarrow"]
# ///
"""Join customers.csv with orders.jsonl into a Parquet file and summarise it."""
import csv
import json
import sys

import pyarrow as pa
import pyarrow.parquet as pq

SCHEMA = pa.schema(
    [
        ("order_id", pa.int64()),
        ("customer_name", pa.string()),
        ("country", pa.string()),
        ("amount_cents", pa.int64()),
    ]
)


def read_customers(path):
    with open(path, encoding="utf-8-sig", newline="") as f:
        return {
            int(row["customer_id"]): (row["name"], row["country"])
            for row in csv.DictReader(f)
        }


def read_orders(path):
    with open(path, encoding="utf-8-sig") as f:
        return [json.loads(line) for line in f if line.strip()]


def main():
    if len(sys.argv) != 4:
        sys.exit("usage: main.py customers.csv orders.jsonl OUTPUT.parquet")
    customers_path, orders_path, output_path = sys.argv[1:]

    customers = read_customers(customers_path)
    rows = []
    for order in sorted(read_orders(orders_path), key=lambda o: o["order_id"]):
        name, country = customers.get(order["customer_id"], ("unknown", "??"))
        rows.append(
            {
                "order_id": order["order_id"],
                "customer_name": name,
                "country": country,
                "amount_cents": order["amount_cents"],
            }
        )
    pq.write_table(pa.Table.from_pylist(rows, schema=SCHEMA), output_path)

    # The summary comes from the file as written, not from the in-memory rows.
    table = pq.read_table(output_path)
    totals = {}
    for country, amount in zip(
        table["country"].to_pylist(), table["amount_cents"].to_pylist()
    ):
        totals[country] = totals.get(country, 0) + amount

    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    print(f"rows={table.num_rows}")
    for country in sorted(totals):
        print(country, totals[country])


if __name__ == "__main__":
    main()
