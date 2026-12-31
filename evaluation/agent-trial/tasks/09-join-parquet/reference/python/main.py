# /// script
# requires-python = ">=3.10"
# dependencies = ["pyarrow"]
# ///
import csv
import json
import sys

import pyarrow as pa
import pyarrow.parquet as pq

customers_path, orders_path, output = sys.argv[1:4]
with open(customers_path, newline="", encoding="utf-8") as handle:
    customers = {int(row["customer_id"]): row for row in csv.DictReader(handle)}
with open(orders_path, encoding="utf-8") as handle:
    orders = [json.loads(line) for line in handle if line.strip()]
orders.sort(key=lambda order: order["order_id"])
unknown = {"name": "unknown", "country": "??"}
joined = [customers.get(order["customer_id"], unknown) for order in orders]
table = pa.table(
    {
        "order_id": pa.array([o["order_id"] for o in orders], pa.int64()),
        "customer_name": pa.array([c["name"] for c in joined], pa.string()),
        "country": pa.array([c["country"] for c in joined], pa.string()),
        "amount_cents": pa.array([o["amount_cents"] for o in orders], pa.int64()),
    }
)
pq.write_table(table, output)
back = pq.read_table(output)
print(f"rows={back.num_rows}")
totals = {}
for country, amount in zip(back["country"].to_pylist(), back["amount_cents"].to_pylist()):
    totals[country] = totals.get(country, 0) + amount
for country in sorted(totals):
    print(f"{country} {totals[country]}")
