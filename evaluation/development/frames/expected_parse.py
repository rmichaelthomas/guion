"""Prints Guion tests for `timestamp_parse.gu` (`pd.to_datetime` in full) against pandas 3.1.1. Results
are compared as microseconds since the epoch (UTC). Run:

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_parse.py > /tmp/parse_tests.gu
"""

import pandas as pd

CASES = []


def g(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def micros(result):
    out = []
    for v in result:
        if v is pd.NaT or v != v:
            out.append("NA")
        else:
            t = pd.Timestamp(v)
            if t.tzinfo is not None:
                t = t.tz_convert("UTC").tz_localize(None)
            out.append(str(int(t.value // 1000)))
    return out


def lit(values):
    return "[" + ", ".join(g(v) for v in values) + "]"


def col(values):
    return "column_text_opt(\"t\", [%s])" % ", ".join("None" if v is None else "Some(%s)" % g(v) for v in values)


def text_case(name, values, options, **kwargs):
    present = [v for v in values]
    series = pd.Series(present, dtype="object")
    result = pd.to_datetime(series, **kwargs)
    expr = 'cells(unwrap(column_epoch(unwrap(column_to_datetime_with(%s, %s)), "us")))' % (col(values), options)
    CASES.append((name, expr, lit(micros(result))))


O = "datetime_options()"


def fmt(options, f):
    return "datetime_with_format(%s, %s)" % (options, g(f))


text_case("fmt_dmy_hm", ["01/03/2024 10:20", "31/12/1999 23:59", None, "29/02/2024 00:00"], fmt(O, "%d/%m/%Y %H:%M"), format="%d/%m/%Y %H:%M")
text_case("fmt_12h", ["2024-03-01 10:20:30 PM", "2024-03-01 12:00:00 AM", "2024-03-01 12:00:00 PM", "2024-03-01 01:05:06 am"], fmt(O, "%Y-%m-%d %I:%M:%S %p"), format="%Y-%m-%d %I:%M:%S %p")
text_case("fmt_month_name", ["March 05, 2024", "December 31, 1999", "february 29, 2024"], fmt(O, "%B %d, %Y"), format="%B %d, %Y")
text_case("fmt_abbrev", ["Mar 05 2024", "Dec 31 1999", "sep 1 2020"], fmt(O, "%b %d %Y"), format="%b %d %Y")
text_case("fmt_weekday", ["Tue Mar 05 2024", "Fri Dec 31 1999"], fmt(O, "%a %b %d %Y"), format="%a %b %d %Y")
text_case("fmt_compact", ["20240301", "19991231", "20000229"], fmt(O, "%Y%m%d"), format="%Y%m%d")
text_case("fmt_yday", ["2024-061", "2023-365", "2024-366"], fmt(O, "%Y-%j"), format="%Y-%j")
text_case("fmt_two_digit_year", ["240301", "991231", "680101", "690101"], fmt(O, "%y%m%d"), format="%y%m%d")
text_case("fmt_fraction_offset", ["2024-03-01T10:20:30.123456+02:00", "2024-03-01T10:20:30.5-0530", "2024-03-01T10:20:30.000001Z"], fmt(O, "%Y-%m-%dT%H:%M:%S.%f%z"), format="%Y-%m-%dT%H:%M:%S.%f%z", utc=True)
text_case("fmt_iso_week", ["2024-W10-5", "2021-W01-1", "2020-W53-7"], fmt(O, "%G-W%V-%u"), format="%G-W%V-%u")
text_case("fmt_week_number_sunday", ["2024 10 1", "2024 00 5", "2021 52 0"], fmt(O, "%Y %U %w"), format="%Y %U %w")
text_case("fmt_week_number_monday", ["2024 10 1", "2024 00 5", "2021 52 0"], fmt(O, "%Y %W %w"), format="%Y %W %w")
text_case("fmt_literal_percent", ["50% 2024-03-01"], fmt(O, "50%% %Y-%m-%d"), format="50%% %Y-%m-%d")
text_case("fmt_coerce", ["2024-03-01", "nonsense", "2024-13-01", None, "2024-02-30"], "datetime_with_errors(%s, \"coerce\")" % fmt(O, "%Y-%m-%d"), format="%Y-%m-%d", errors="coerce")
text_case("fmt_not_exact", ["on 2024-03-01 at noon", "2024-03-02"], "datetime_with_exact(%s, false)" % fmt(O, "%Y-%m-%d"), format="%Y-%m-%d", exact=False)
text_case("iso_default", ["2024-03-01", "2024-03-01T10:20:30", "2024-03-01 10:20:30.123456", "20240301", "2024-03-01T10:20:30Z", "2024-03-01T10:20:30+02:00"], O, format="ISO8601", utc=True)
text_case("iso_default_utc_flag", ["2024-03-01T10:20:30+02:00", "2024-03-01T10:20:30"], "datetime_with_utc(%s, true)" % O, utc=True, format="ISO8601")
text_case("mixed", ["2024-03-01", "Mar 5 2024 10:20", "5 March 2024", "03/04/2024", "2024/03/09 11:12:13"], "datetime_with_format(%s, \"mixed\")" % O, format="mixed")
text_case("mixed_dayfirst", ["03/04/2024", "13/04/2024", "5-Mar-2024"], "datetime_with_dayfirst(datetime_with_format(%s, \"mixed\"), true)" % O, format="mixed", dayfirst=True)
text_case("mixed_monthfirst", ["03/04/2024", "04/13/2024"], "datetime_with_format(%s, \"mixed\")" % O, format="mixed")
text_case("ordinal_date_needs_format", ["2024-366", "2023-001"], "datetime_with_errors(%s, \"coerce\")" % O, format="ISO8601", errors="coerce")
# numbers
def num_case(name, values, options, kind="i64", **kwargs):
    series = pd.Series(values)
    result = pd.to_datetime(series, **kwargs)
    lit_values = "[" + ", ".join(repr(v) for v in values) + "]"
    constructor = 'column_i64("n", %s)' % lit_values if kind == "i64" else 'column_f64("n", %s)' % lit_values
    CASES.append((name, 'cells(unwrap(column_epoch(unwrap(column_to_datetime_with(%s, %s)), "us")))' % (constructor, options), lit(micros(result))))


num_case("unit_s", [0, 1700000000, -86400], "datetime_with_unit(datetime_options(), \"s\")", unit="s")
num_case("unit_ms", [0, 1700000000123, -1], "datetime_with_unit(datetime_options(), \"ms\")", unit="ms")
num_case("unit_us", [0, 1700000000123456], "datetime_with_unit(datetime_options(), \"us\")", unit="us")
num_case("unit_d", [0, 19000, -1], "datetime_with_unit(datetime_options(), \"D\")", unit="D")
num_case("unit_d_origin", [1, 365], "datetime_with_origin(datetime_with_unit(datetime_options(), \"D\"), \"2000-01-01\")", unit="D", origin="2000-01-01")
num_case("excel_serial", [45000.5, 25569.0, 1.0], "datetime_with_origin(datetime_with_unit(datetime_options(), \"D\"), \"1899-12-30\")", kind="f64", unit="D", origin="1899-12-30")
CASES.append(("excel_helper", 'cells(unwrap(column_epoch(unwrap(column_from_excel_dates(column_f64("n", [45000.5, 25569.0]))), "us")))', lit(micros(pd.to_datetime(pd.Series([45000.5, 25569.0]), unit="D", origin="1899-12-30")))))
frame = pd.DataFrame({"year": [2024, 1999], "month": [3, 12], "day": [1, 31], "hour": [10, 23], "minute": [20, 59], "second": [30, 59], "millisecond": [123, 0]})
CASES.append(("frame_parts", 'cells(unwrap(column_epoch(unwrap(frame_to_datetime(unwrap(frame_new([column_i64("year", [2024, 1999]), column_i64("month", [3, 12]), column_i64("day", [1, 31]), column_i64("hour", [10, 23]), column_i64("minute", [20, 59]), column_i64("second", [30, 59]), column_i64("millisecond", [123, 0])])), {})), "us")))', lit(micros(pd.to_datetime(frame)))))

if __name__ == "__main__":
    out = []
    for name, expr, expected in CASES:
        out.append("fn test_parse_pandas_%s() -> Unit:\n    assert(%s == %s)\n" % (name, expr, expected))
    print("\n".join(out))
