import json
import sqlite3
import sys
import urllib.request

base, database, minimum = sys.argv[1], sys.argv[2], int(sys.argv[3])
connection = sqlite3.connect(database)
connection.execute("CREATE TABLE items (id INTEGER PRIMARY KEY, name TEXT, category TEXT, price_cents INTEGER)")
page = 1
while page is not None:
    with urllib.request.urlopen(f"{base}/items?page={page}", timeout=10) as response:
        body = json.load(response)
    for item in body["items"]:
        connection.execute(
            "INSERT INTO items VALUES (?, ?, ?, ?)",
            (item["id"], item["name"], item["category"], item["price_cents"]),
        )
    page = body["next_page"]
connection.commit()
query = (
    "SELECT category, COUNT(*), SUM(price_cents) FROM items "
    "WHERE price_cents >= ? GROUP BY category ORDER BY category"
)
for category, count, total in connection.execute(query, (minimum,)):
    print(f"{category} count={count} total_cents={total}")
connection.close()
