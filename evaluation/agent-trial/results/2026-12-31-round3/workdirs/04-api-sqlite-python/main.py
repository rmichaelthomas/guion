"""Catalogue import: python3 main.py BASE_URL DATABASE MIN_PRICE_CENTS"""

import json
import os
import sqlite3
import sys
import urllib.request


def fetch_items(base_url):
    items = []
    page = 1
    while page is not None:
        url = f"{base_url.rstrip('/')}/items?page={page}"
        with urllib.request.urlopen(url, timeout=30) as response:
            body = json.load(response)
        items.extend(body["items"])
        page = body["next_page"]
    return items


def store_and_summarise(database, items, min_price):
    connection = sqlite3.connect(database)
    try:
        with connection:
            connection.execute(
                "CREATE TABLE items (id INTEGER, name TEXT, category TEXT, price_cents INTEGER)"
            )
            connection.executemany(
                "INSERT INTO items VALUES (:id, :name, :category, :price_cents)", items
            )
        return connection.execute(
            "SELECT category, COUNT(*), SUM(price_cents) FROM items "
            "WHERE price_cents >= ? GROUP BY category ORDER BY category",
            (min_price,),
        ).fetchall()
    finally:
        connection.close()


def main():
    if len(sys.argv) != 4:
        sys.exit("usage: main.py BASE_URL DATABASE MIN_PRICE_CENTS")
    base_url, database, min_price = sys.argv[1], sys.argv[2], int(sys.argv[3])

    # Fetch everything first, so a failed download leaves no partial database.
    items = fetch_items(base_url)
    if os.path.exists(database):
        os.remove(database)  # the brief asks for a new database file

    sys.stdout.reconfigure(encoding="utf-8")
    for category, count, total in store_and_summarise(database, items, min_price):
        print(f"{category} count={count} total_cents={total}")


if __name__ == "__main__":
    main()
