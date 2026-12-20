"""The pandas side of docio.gu: the same lanes, the same checksums (the median of three timed calls after one warm-up)."""

import sqlite3
import statistics
import time
import warnings

import pandas as pd

warnings.filterwarnings("ignore")


def lane_xlsx_read(wide, rows):
    frame = pd.read_excel("data/wide.xlsx")
    return float(frame["c0"].sum() + frame["f1"].sum() + len(frame))


def lane_xlsx_write(wide, rows):
    wide.to_excel("out_pandas.xlsx", sheet_name="Data", index=False)
    return float(len(wide))


def lane_sql_read(wide, rows):
    con = sqlite3.connect("data/rows.sqlite")
    frame = pd.read_sql('select id, "group", x, y from rows', con)
    con.close()
    return float(frame["x"].sum() + len(frame))


def lane_sql_write(wide, rows):
    con = sqlite3.connect("out_pandas.sqlite")
    rows.to_sql("rows", con, if_exists="replace", index=False)
    con.close()
    return float(len(rows))


def lane_xml_read(wide, rows):
    frame = pd.read_xml("data/wide.xml")
    return float(frame["c0"].sum() + frame["f1"].sum() + len(frame))


def lane_html_read(wide, rows):
    frame = pd.read_html("data/wide.html")[0]
    return float(frame["c0"].sum() + frame["f1"].sum() + len(frame))


def lane_parquet_filtered(wide, rows):
    frame = pd.read_parquet("data/rows.parquet", filters=[[("id", ">=", 900000)], [("group", "==", "g121")]])
    return float(frame["x"].sum() + len(frame))


def main():
    wide = pd.read_parquet("data/wide.parquet")
    rows = pd.read_parquet("data/rows.parquet")
    lanes = [("xlsx_read", lane_xlsx_read), ("xlsx_write", lane_xlsx_write), ("sql_read", lane_sql_read), ("sql_write", lane_sql_write),
             ("xml_read", lane_xml_read), ("html_read", lane_html_read), ("parquet_filtered", lane_parquet_filtered)]
    for label, fn in lanes:
        check = fn(wide, rows)
        samples = []
        for _ in range(3):
            start = time.perf_counter()
            check = fn(wide, rows)
            samples.append((time.perf_counter() - start) * 1000)
        print(label, repr(statistics.median(samples)), repr(check))


main()
