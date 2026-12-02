"""Prints the pandas 3.1.1 values that packages/frames/tests.gu checks for the timestamp column kind.
Run it with the dev-only requirements installed:

    python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
    .venv/bin/python3 expected_timestamps.py

The fixture is `moments()` in tests.gu: seven rows (one missing, one repeated), read as naive UTC
times with microsecond resolution.
"""

import warnings

import pandas as pd

warnings.simplefilter("ignore")

TEXT = [
    "2024-03-01 10:20:30",
    "1969-07-20 20:17:40",
    None,
    "2000-02-29 00:00:00",
    "2024-12-31 23:59:59",
    "1900-01-01 00:00:01",
    "2024-03-01 10:20:30",
]
s = pd.Series(pd.to_datetime(pd.Series(TEXT), format="mixed")).astype("datetime64[us]")


def micros(series):
    return [None if pd.isna(v) else int((v - pd.Timestamp("1970-01-01")) // pd.Timedelta(microseconds=1)) for v in series]


def ints(series):
    return [None if pd.isna(v) else int(v) for v in series]


print("micros =", micros(s))
for name in ["year", "month", "day", "hour", "minute", "second", "dayofweek"]:
    print(f"{name} =", ints(getattr(s.dt, name)))
print("min =", micros([s.min()]), "max =", micros([s.max()]))
print("astype(str) =", s.astype(str).tolist())
df = pd.DataFrame({"t": s, "n": range(7)})
print("show:")
print(df)
print("csv:")
print(df.to_csv(index=False))
print("jsonl (iso, ms):")
print(df.to_json(orient="records", lines=True, date_format="iso"))
print("sorted:", micros(s.sort_values(na_position="last")))
print("desc:", micros(s.sort_values(ascending=False, na_position="last")))
print("after 2000-01-01:", (s > pd.Timestamp("2000-01-01")).fillna(False).tolist())
g = df.groupby("t", sort=False, dropna=False)["n"].agg(["count", "sum"])
print("group by t:")
print(g)
print("group min/max by n%2:")
print(df.assign(k=df["n"] % 2).groupby("k", sort=False)["t"].agg(["min", "max"]))
other = pd.DataFrame({"t": pd.to_datetime(pd.Series(["2024-03-01 10:20:30", "2000-02-29 00:00:00", "2001-01-01 00:00:00"]), format="mixed").astype("datetime64[us]"), "z": [10, 20, 30]})
print("inner join:")
print(df.merge(other, on="t", how="inner"))
fractional = pd.Series(pd.to_datetime(pd.Series(["2024-03-01 10:20:30.123456", "2024-03-01 00:00:00", None]), format="mixed")).astype("datetime64[us]")
millis = pd.Series(pd.to_datetime(pd.Series(["2024-03-01 10:20:30.5", "2024-03-01 00:00:00"]), format="mixed")).astype("datetime64[us]")
dates = pd.Series(pd.to_datetime(pd.Series(["2024-03-01", "1999-12-31"]), format="mixed")).astype("datetime64[us]")
print("styles:", fractional.astype(str).tolist(), millis.astype(str).tolist(), dates.astype(str).tolist())
print("fractional micros:", micros(fractional), micros(millis), micros(dates))
print("fractional jsonl (iso, us):")
print(pd.DataFrame({"t": fractional}).to_json(orient="records", lines=True, date_format="iso", date_unit="us"))
