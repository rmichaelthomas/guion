"""`describe` prints what the database holds; `verify` compares it with the expected copy."""

import json
import sqlite3
import sys
from pathlib import Path


def describe(folder):
    with sqlite3.connect(Path(folder, "shop.db").resolve().as_uri() + "?mode=ro", uri=True) as database:
        rows = database.execute("SELECT id, name, category, price_cents FROM items ORDER BY id").fetchall()
    return json.dumps(rows, ensure_ascii=False) + "\n"


if sys.argv[1] == "describe":
    sys.stdout.write(describe(sys.argv[2]))
else:
    want = Path(sys.argv[3], "artifact.json").read_text(encoding="utf-8")
    if describe(sys.argv[2]) != want:
        sys.exit("shop.db table items does not hold the fetched rows")
