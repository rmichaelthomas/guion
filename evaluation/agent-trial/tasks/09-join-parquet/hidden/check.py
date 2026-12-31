# /// script
# requires-python = ">=3.10"
# dependencies = ["pyarrow"]
# ///
"""`describe` prints the Parquet file's table; `verify` compares it with the expected copy."""

import json
import sys
from pathlib import Path

import pyarrow.parquet as pq


def describe(folder):
    table = pq.read_table(Path(folder, "joined.parquet"))
    types = {f.name: str(f.type).replace("large_string", "string") for f in table.schema}
    # A dictionary-encoded string column is still a string column.
    types = {n: "string" if t.startswith("dictionary<values=string") else t for n, t in types.items()}
    return json.dumps({"types": types, "rows": table.to_pylist()}, ensure_ascii=False, sort_keys=True) + "\n"


if sys.argv[1] == "describe":
    sys.stdout.write(describe(sys.argv[2]))
else:
    want = Path(sys.argv[3], "artifact.json").read_text(encoding="utf-8")
    got = describe(sys.argv[2])
    if got != want:
        sys.exit(f"joined.parquet differs: got {got[:300]} expected {want[:300]}")
