"""Writes packages/frames/fixtures/parquet/tz.pandas.parquet with pandas: an aware UTC column, an aware
America/New_York column, a naive column and an aware +05:30 column (the file the reader tests read).
Run with the frames venv: .venv/bin/python3 generate_parquet_tz.py"""
import os

import pandas as pd

stamps = pd.to_datetime(["2024-03-01 10:20:30", "2024-07-01 00:00:00", None])
frame = pd.DataFrame(
    {
        "utc": stamps.tz_localize("UTC"),
        "ny": stamps.tz_localize("UTC").tz_convert("America/New_York"),
        "naive": stamps,
        "fixed": stamps.tz_localize("UTC").tz_convert("+05:30"),
        "v": [1, 2, 3],
    }
)
out = os.path.join(os.path.dirname(__file__), "../../../packages/frames/fixtures/parquet/tz.pandas.parquet")
frame.to_parquet(out)
print(out)
