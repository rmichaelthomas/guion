import json
import sqlite3
import sys
import urllib.request
from pathlib import Path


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


def main():
    base_url, database, min_price = sys.argv[1], sys.argv[2], int(sys.argv[3])
    # Fetch everything first, so a failed download leaves no partial database.
    items = fetch_items(base_url)

    # The brief asks for a new database file, so replace any existing one.
    Path(database).unlink(missing_ok=True)
    db = sqlite3.connect(database)
    try:
        with db:
            db.execute(
                "CREATE TABLE items "
                "(id INTEGER, name TEXT, category TEXT, price_cents INTEGER)"
            )
            db.executemany(
                "INSERT INTO items VALUES (:id, :name, :category, :price_cents)",
                items,
            )
        rows = db.execute(
            "SELECT category, COUNT(*), SUM(price_cents) FROM items "
            "WHERE price_cents >= ? GROUP BY category ORDER BY category",
            (min_price,),
        ).fetchall()
    finally:
        db.close()

    sys.stdout.reconfigure(encoding="utf-8", newline="\n")
    for category, count, total in rows:
        print(f"{category} count={count} total_cents={total}")


if __name__ == "__main__":
    main()
