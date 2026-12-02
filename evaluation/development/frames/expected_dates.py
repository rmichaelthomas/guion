"""Prints the pandas 3.1.1 values (Unix microseconds) that std:time's parse_timestamp_with and the
frames date parsing are checked against. Run it with the dev-only requirements installed:

    python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
    .venv/bin/python3 expected_dates.py

A value with no %z is read as UTC, as pandas reads a naive time. A case pandas rejects prints ERR.
"""

import pandas as pd

CASES = [
    ("03/01/2024 10:20", "%m/%d/%Y %H:%M"),
    ("3/5/2024 7:08", "%m/%d/%Y %H:%M"),
    ("2024-03-01T10:20:30.5+02:00", "%Y-%m-%dT%H:%M:%S.%f%z"),
    ("2024-03-01T10:20:30.123456Z", "%Y-%m-%dT%H:%M:%S.%f%z"),
    ("1 Mar 2024", "%d %b %Y"),
    ("1 mar 2024", "%d %b %Y"),
    ("2024-061", "%Y-%j"),
    ("2024-366", "%Y-%j"),
    ("2023-366", "%Y-%j"),
    ("2024-03", "%Y-%m"),
    ("3/5/1969 23:59:59 -0530", "%m/%d/%Y %H:%M:%S %z"),
    ("2024-03-01 -05:30", "%Y-%m-%d %z"),
    ("2024-03-01Z", "%Y-%m-%d%z"),
    ("2000-02-29", "%Y-%m-%d"),
    ("1900-02-29", "%Y-%m-%d"),
    ("2024-02-30", "%Y-%m-%d"),
    ("2024-13-01", "%Y-%m-%d"),
    ("2024-03-01 24:00", "%Y-%m-%d %H:%M"),
    ("2024-03-01x", "%Y-%m-%d"),
    ("2024/03/01", "%Y-%m-%d"),
    ("0001-01-01", "%Y-%m-%d"),
    ("9999-12-31 23:59:59", "%Y-%m-%d %H:%M:%S"),
]

for text, fmt in CASES:
    try:
        stamp = pd.to_datetime(pd.Series([text]), format=fmt, utc=True)
        micros = stamp.dt.as_unit("us").astype("int64").iloc[0]
        print(f"{text!r} {fmt!r} = {int(micros)}")
    except Exception as problem:
        print(f"{text!r} {fmt!r} = ERR {type(problem).__name__}")
