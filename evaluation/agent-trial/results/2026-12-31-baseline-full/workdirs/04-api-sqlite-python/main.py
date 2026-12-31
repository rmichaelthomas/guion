import json
import sqlite3
import sys
import urllib.request
from contextlib import closing


def fetch_items(base_url):
    page = 1
    while page is not None:
        url = f"{base_url.rstrip('/')}/items?page={page}"
        with urllib.request.urlopen(url, timeout=30) as response:
            body = json.load(response)
        yield from body["items"]
        page = body["next_page"]


def main():
    base_url, database, min_price = sys.argv[1], sys.argv[2], int(sys.argv[3])
    # Fetch everything first, so a failed request leaves no partial database.
    rows = [
        (item["id"], item["name"], item["category"], item["price_cents"])
        for item in fetch_items(base_url)
    ]
    with closing(sqlite3.connect(database)) as db:
        with db:
            db.execute(
                "CREATE TABLE items "
                "(id INTEGER, name TEXT, category TEXT, price_cents INTEGER)"
            )
            db.executemany("INSERT INTO items VALUES (?, ?, ?, ?)", rows)
        summary = db.execute(
            "SELECT category, COUNT(*), SUM(price_cents) FROM items "
            "WHERE price_cents >= ? GROUP BY category ORDER BY category",
            (min_price,),
        )
        for category, count, total in summary:
            print(f"{category} count={count} total_cents={total}")


if __name__ == "__main__":
    main()
