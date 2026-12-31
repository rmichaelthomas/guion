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


def store(database, items):
    # The brief asks for a new database, so any existing file is replaced.
    if os.path.exists(database):
        os.remove(database)
    connection = sqlite3.connect(database)
    with connection:
        connection.execute(
            "CREATE TABLE items (id INTEGER, name TEXT, category TEXT, price_cents INTEGER)"
        )
        connection.executemany(
            "INSERT INTO items VALUES (:id, :name, :category, :price_cents)", items
        )
    connection.close()


def summarize(items, min_price):
    totals = {}
    for item in items:
        if item["price_cents"] >= min_price:
            count, total = totals.get(item["category"], (0, 0))
            totals[item["category"]] = (count + 1, total + item["price_cents"])
    return [
        f"{category} count={count} total_cents={total}"
        for category, (count, total) in sorted(totals.items())
    ]


def main():
    if len(sys.argv) != 4:
        sys.exit("usage: main.py BASE_URL DATABASE MIN_PRICE_CENTS")
    base_url, database, min_price = sys.argv[1], sys.argv[2], int(sys.argv[3])
    # Fetch everything first, so a failed request leaves no partial database.
    items = fetch_items(base_url)
    store(database, items)
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    for line in summarize(items, min_price):
        print(line)


if __name__ == "__main__":
    main()
