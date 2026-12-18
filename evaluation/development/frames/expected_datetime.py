"""Prints Guion tests (for packages/frames/tests.gu) for the `.dt` accessor functions of `timestamp.gu`
against pandas 3.1.1. Run:

    PYTHONIOENCODING=utf-8 .venv/bin/python3 expected_datetime.py > /tmp/datetime_tests.gu
"""

import numpy as np
import pandas as pd

STAMPS = [
    "2024-03-01T10:20:30.123456", "2023-12-31T23:59:59.999999", "2024-02-29T00:00:00", "1969-12-31T23:59:59.5",
    "2021-01-03T12:00:00", "2020-12-31T18:30:15", "1900-03-01T05:06:07", None, "2024-06-30T00:00:00", "2026-01-01T00:00:00",
    "2015-01-01T01:30:00", "2024-07-04T15:45:00.000500", "2100-02-28T23:59:59", "1970-01-01T00:00:00",
]
ISO = [None if s is None else s for s in STAMPS]
SER = pd.Series(pd.to_datetime([s for s in STAMPS], format="ISO8601"))
CASES = []


def g(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def shown(v):
    if v is None or v is pd.NaT or v is pd.NA or (isinstance(v, float) and v != v):
        return "NA"
    if isinstance(v, (bool, np.bool_)):
        return "true" if v else "false"
    if isinstance(v, (int, np.integer)):
        return str(int(v))
    if isinstance(v, (float, np.floating)):
        return repr(float(v))
    return str(v)


def lit(values):
    return "[" + ", ".join(g(shown(v)) for v in values) + "]"


COL = 'unwrap(column_cast(column_text_opt("t", [%s]), "timestamp"))' % ", ".join("None" if s is None else "Some(%s)" % g(s + "Z") for s in STAMPS)


def case(name, call, result, mask=False):
    expr = ("cells_of_mask(unwrap(%s))" if mask else "cells(unwrap(%s))") % call.replace("(T)", "(" + COL + ")").replace("(T,", "(" + COL + ",")
    if mask:
        result = [bool(x) for x in result]
    CASES.append((name, expr, lit(list(result))))


def frame_case(name, call, frame):
    parts = ['cells(gcol(frame, "%s")) == %s' % (c, lit(list(frame[c]))) for c in frame.columns]
    CASES.append((name, None, (call.replace("(T)", "(" + COL + ")").replace("(T,", "(" + COL + ","), parts)))


dt = SER.dt
for name, series in [("year", dt.year), ("month", dt.month), ("day", dt.day), ("hour", dt.hour), ("minute", dt.minute), ("second", dt.second), ("weekday", dt.weekday), ("microsecond", dt.microsecond), ("nanosecond", dt.nanosecond), ("day_of_year", dt.day_of_year), ("quarter", dt.quarter), ("days_in_month", dt.days_in_month), ("day_of_week", dt.day_of_week)]:
    case(name, "column_%s(T)" % name, [None if x != x else int(x) for x in series])
case("is_leap_year", "column_is_leap_year(T)", [False if x != x else x for x in dt.is_leap_year])
CASES[-1] = ("is_leap_year", CASES[-1][1], lit([None if t is None else bool(l) for t, l in zip(STAMPS, dt.is_leap_year)]))
iso = dt.isocalendar()
frame_case("isocalendar", "column_isocalendar(T)", iso.astype("Int64").astype(object).where(iso.notna(), None))
for what in ["month_start", "month_end", "quarter_start", "quarter_end", "year_start", "year_end"]:
    expected = [None if t is None else bool(v) for t, v in zip(STAMPS, getattr(dt, "is_" + what))]
    CASES.append(("is_" + what, "cells(unwrap(column_is_%s(%s)))" % (what, COL), lit(expected)))
case("day_name", "column_day_name(T)", dt.day_name())
case("month_name", "column_month_name(T)", dt.month_name())
for i, fmt in enumerate(["%Y-%m-%d %H:%M:%S.%f", "%y/%m/%d %I:%M %p", "%a %A %b %B %j", "%U %W %w %u %G %V", "%e|%d|%%|%H%M", "%F %T", "%D %R", "%c", "%x %X", "%C %h %g"]):
    case("strftime_%d" % i, "column_strftime(T, %s)" % g(fmt), SER.dt.strftime(fmt).where(SER.notna(), None))
for how, fn in [("floor", dt.floor), ("ceil", dt.ceil), ("round", dt.round)]:
    for freq in ["h", "15min", "D", "s", "2h", "ms", "7D"]:
        case("%s_%s" % (how, freq), "column_%s_time(T, %s)" % (how, g(freq)), fn(freq))
case("normalize", "column_normalize_time(T)", dt.normalize())
case("date_part", "column_date_part(T)", dt.date)
case("time_part", "column_time_part(T)", dt.time)
for unit, div in [("s", 1_000_000_000), ("ms", 1_000_000), ("us", 1000), ("ns", 1)]:
    ints = SER.astype("datetime64[ns]").astype("int64")
    expected = [None if s is None else int(v // div) for s, v in zip(STAMPS, ints)]
    CASES.append(("epoch_" + unit, 'cells(unwrap(column_epoch(%s, "%s")))' % (COL, unit), lit(expected)))

# durations: from differences of the stamps
DUR_MICROS = [93784000005, -1000000, 86399999999, 0, -86400000000, 123456789, -90061000001, 3600000000]
DS = pd.Series(pd.to_timedelta(DUR_MICROS, unit="us"))
DCOL = 'column_duration("d", %s)' % ("[" + ", ".join(str(v) for v in DUR_MICROS) + "]")
for name, series in [("days", DS.dt.days), ("seconds", DS.dt.seconds), ("microseconds", DS.dt.microseconds), ("nanoseconds", DS.dt.nanoseconds)]:
    CASES.append(("duration_" + name, "cells(unwrap(column_duration_%s(%s)))" % (name, DCOL), lit([int(x) for x in series])))
comp = DS.dt.components
CASES.append(("duration_components", None, ("column_duration_components(%s)" % DCOL, ['cells(gcol(frame, "%s")) == %s' % (c, lit(list(comp[c]))) for c in comp.columns])))
CASES.append(("total_seconds", "close_cells(unwrap(column_total_seconds(%s)), %s)" % (DCOL, lit(list(DS.dt.total_seconds()))), None))
# from epoch
INTS = [0, 1700000000, -86400, 1234567890]
CASES.append(("from_epoch_s", 'cells(unwrap(column_from_epoch(column_i64("e", %s), "s")))' % ("[" + ", ".join(map(str, INTS)) + "]"), lit(list(pd.to_datetime(INTS, unit="s")))))
CASES.append(("from_epoch_ms", 'cells(unwrap(column_from_epoch(column_i64("e", %s), "ms")))' % ("[" + ", ".join(map(str, [v * 1000 + 7 for v in INTS])) + "]"), lit(list(pd.to_datetime([v * 1000 + 7 for v in INTS], unit="ms")))))
CASES.append(("from_epoch_float_s", 'cells(unwrap(column_from_epoch(column_f64("e", [1.5, 1700000000.25]), "s")))', lit(list(pd.to_datetime([1.5, 1700000000.25], unit="s")))))
# business days (numpy is_busday; holidays 2024-03-04 and 2024-03-05 = days 19786, 19787)
hol = ["2024-03-04", "2024-03-05"]
mask = np.is_busday(SER.dropna().values.astype("datetime64[D]"), holidays=hol)
full = []
it = iter(mask)
for s in STAMPS:
    full.append(None if s is None else bool(next(it)))
hdays = [int((np.datetime64(h) - np.datetime64("1970-01-01")).astype(int)) for h in hol]
CASES.append(("is_business_day", "cells(unwrap(column_is_business_day(%s, calendar_with_holidays(business_calendar(), %s))))" % (COL, "[" + ", ".join(map(str, hdays)) + "]"), lit(full)))

if __name__ == "__main__":
    out = []
    for name, expr, expected in CASES:
        if expr is None:
            call, parts = expected
            body = "    let frame = unwrap(%s)\n" % call + "".join("    assert(%s)\n" % p for p in parts)
            out.append("fn test_datetime_pandas_%s() -> Unit:\n%s" % (name, body))
        elif expected is None:
            out.append("fn test_datetime_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))
        else:
            out.append("fn test_datetime_pandas_%s() -> Unit:\n    assert(%s == %s)\n" % (name, expr, expected))
    print("\n".join(out))
