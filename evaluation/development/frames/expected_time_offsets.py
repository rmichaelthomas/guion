"""Cross-checks offsets, frequencies and date_range against pandas 3.1.1. Used by build_tests_time.py."""
import datetime

import pandas as pd

EPOCH = pd.Timestamp("1970-01-01")
HOLS = ["2024-01-01", "2024-03-29", "2024-07-04", "2024-12-25", "2024-05-31", "2024-08-30"]
HOL_DAYS = [(pd.Timestamp(h) - EPOCH).days for h in HOLS]
DATES = ["2024-01-15 10:30:00", "2024-01-31 00:00:00", "2024-02-29 12:00:00", "2023-12-31 09:00:00", "2024-03-16 08:15:00", "2024-03-17 23:59:59", "2024-05-27 00:00:00",
         "2024-12-25 08:00:00", "2024-07-04 17:00:00", "2024-04-01 13:00:00", "2024-04-02 09:00:00", "2024-04-02 16:30:00", "2024-04-05 17:00:00", "2024-04-05 18:30:00", "2024-09-30 00:00:00", "2024-11-28 12:00:00", "2024-06-15 00:00:00", "2025-01-01 00:00:00", "2024-03-29 10:00:00"]

OFFSETS = [
    ("ME", 'unwrap(freq_parse("ME"))', pd.offsets.MonthEnd()),
    ("MS", 'unwrap(freq_parse("MS"))', pd.offsets.MonthBegin()),
    ("SME", 'unwrap(freq_parse("SME"))', pd.offsets.SemiMonthEnd()),
    ("SMS", 'unwrap(freq_parse("SMS"))', pd.offsets.SemiMonthBegin()),
    ("QE", 'unwrap(freq_parse("QE"))', pd.offsets.QuarterEnd()),
    ("QE_JAN", 'unwrap(freq_parse("QE-JAN"))', pd.offsets.QuarterEnd(startingMonth=1)),
    ("QS", 'unwrap(freq_parse("QS"))', pd.offsets.QuarterBegin(startingMonth=1)),
    ("QS_FEB", 'unwrap(freq_parse("QS-FEB"))', pd.offsets.QuarterBegin(startingMonth=2)),
    ("YE", 'unwrap(freq_parse("YE"))', pd.offsets.YearEnd()),
    ("YE_JUN", 'unwrap(freq_parse("YE-JUN"))', pd.offsets.YearEnd(month=6)),
    ("YS", 'unwrap(freq_parse("YS"))', pd.offsets.YearBegin()),
    ("YS_APR", 'unwrap(freq_parse("YS-APR"))', pd.offsets.YearBegin(month=4)),
    ("W", 'unwrap(freq_parse("W"))', pd.offsets.Week(weekday=6)),
    ("W_FRI", 'unwrap(freq_parse("W-FRI"))', pd.offsets.Week(weekday=4)),
    ("B", 'unwrap(freq_parse("B"))', pd.offsets.BusinessDay()),
    ("BME", 'unwrap(freq_parse("BME"))', pd.offsets.BMonthEnd()),
    ("BMS", 'unwrap(freq_parse("BMS"))', pd.offsets.BMonthBegin()),
    ("BQE", 'unwrap(freq_parse("BQE"))', pd.offsets.BQuarterEnd(startingMonth=12)),
    ("BQS", 'unwrap(freq_parse("BQS"))', pd.offsets.BQuarterBegin(startingMonth=1)),
    ("BYE", 'unwrap(freq_parse("BYE"))', pd.offsets.BYearEnd(month=12)),
    ("BYS", 'unwrap(freq_parse("BYS"))', pd.offsets.BYearBegin(month=1)),
    ("C", 'offset_custom_business_day([true, true, true, true, true, false, false], %s)' % HOL_DAYS, pd.offsets.CustomBusinessDay(holidays=HOLS)),
    ("C_FRI_OFF", 'offset_custom_business_day([true, true, true, true, false, false, false], %s)' % HOL_DAYS, pd.offsets.CustomBusinessDay(holidays=HOLS, weekmask="Mon Tue Wed Thu")),
    ("CBME", 'offset_with_calendar(unwrap(freq_parse("CBME")), [true, true, true, true, true, false, false], %s)' % HOL_DAYS, pd.offsets.CustomBusinessMonthEnd(holidays=HOLS)),
    ("CBMS", 'offset_with_calendar(unwrap(freq_parse("CBMS")), [true, true, true, true, true, false, false], %s)' % HOL_DAYS, pd.offsets.CustomBusinessMonthBegin(holidays=HOLS)),
    ("WOM_2MON", 'unwrap(freq_parse("WOM-2MON"))', pd.offsets.WeekOfMonth(week=1, weekday=0)),
    ("WOM_4THU", 'unwrap(freq_parse("WOM-4THU"))', pd.offsets.WeekOfMonth(week=3, weekday=3)),
    ("LWOM_FRI", 'unwrap(freq_parse("LWOM-FRI"))', pd.offsets.LastWeekOfMonth(weekday=4)),
    ("Easter", 'offset_easter()', pd.offsets.Easter()),
    ("DateOffset", 'offset_date_offset(0, 1, 3, 0)', pd.DateOffset(months=1, days=3)),
    ("DateOffset_y", 'offset_date_offset(1, 0, -2, 3600000000)', pd.DateOffset(years=1, days=-2, hours=1)),
    ("bh", 'unwrap(freq_parse("bh"))', pd.offsets.BusinessHour()),
    ("cbh", 'offset_with_calendar(unwrap(freq_parse("cbh")), [true, true, true, true, true, false, false], %s)' % HOL_DAYS, pd.offsets.CustomBusinessHour(holidays=HOLS)),
    ("D", 'unwrap(freq_parse("D"))', pd.offsets.Day()),
    ("h", 'unwrap(freq_parse("h"))', pd.offsets.Hour()),
    ("15min", 'unwrap(freq_parse("15min"))', pd.offsets.Minute(15)),
    ("2ME", 'unwrap(freq_parse("2ME"))', pd.offsets.MonthEnd(2)),
    ("3QS", 'unwrap(freq_parse("3QS"))', pd.offsets.QuarterBegin(3, startingMonth=1)),
]


def us(ts):
    return str(int((ts - EPOCH) / pd.Timedelta(1, "us")))


def lit(values):
    return "[" + ", ".join('"%s"' % v for v in values) + "]"


def col(dates):
    return 'column_timestamp("t", [%s])' % ", ".join('tt_ts("%sZ")' % d.replace(" ", "T") for d in dates)


def cases():
    out = []
    dates = [pd.Timestamp(d) for d in DATES]
    for tag, expr, off in OFFSETS:
        for n in (1, -1, 3, -2):
            exp = []
            for d in dates:
                try:
                    exp.append(us(d + off * n))
                except Exception:
                    exp.append("ERR")
            if "ERR" in exp:
                continue
            out.append(("add_%s_%d" % (tag, n), 'tt_epoch_us(column_add_offset(%s, %s, %d)) == %s' % (col(DATES), expr, n, lit(exp))))
        if tag in ("D", "h", "15min", "DateOffset", "DateOffset_y"):
            continue
        fwd = [us(off.rollforward(d)) for d in dates]
        back = [us(off.rollback(d)) for d in dates]
        on = [str(bool(off.is_on_offset(d))).lower() for d in dates]
        out.append(("rollforward_" + tag, 'tt_epoch_us(column_roll_forward(%s, %s)) == %s' % (col(DATES), expr, lit(fwd))))
        out.append(("rollback_" + tag, 'tt_epoch_us(column_roll_back(%s, %s)) == %s' % (col(DATES), expr, lit(back))))
        out.append(("is_on_" + tag, 'tt_is(unwrap(column_is_on_offset(%s, %s)), %s)' % (col(DATES), expr, lit(on))))
    # date_range
    ranges = [
        ("2024-01-15", "2024-12-31", None, "ME"), ("2024-01-15", None, 6, "MS"), ("2024-01-31 10:00", None, 5, "ME"), ("2024-01-01", "2024-03-31", None, "SME"),
        ("2024-01-03", None, 7, "W-FRI"), ("2024-01-03", "2024-02-20", None, "B"), ("2024-01-01", None, 5, "QE-JAN"), ("2024-02-10", None, 4, "YS-APR"),
        ("2024-01-01", None, 8, "3D"), ("2024-01-01 06:00", None, 6, "90min"), ("2024-01-01", "2024-01-02", None, "6h"), ("2024-03-29", None, 6, "BME"),
        ("2024-01-01", "2024-12-31", None, "WOM-2MON"), ("2024-01-01", None, 4, "LWOM-FRI"), ("2024-01-01", None, 5, "2ME"), ("2024-01-01", None, 5, "BYS"),
        ("2024-01-01 00:00:00", None, 5, "250ms"), ("2024-01-01", None, 5, "1s"),
    ]
    for i, (start, end, periods, freq) in enumerate(ranges):
        kw = {"freq": freq}
        if end:
            kw["end"] = end
        if periods:
            kw["periods"] = periods
        exp = pd.date_range(start, **kw)
        e = "Some(tt_ts(\"%sZ\"))" % end.replace(" ", "T") if end and " " in end else ("Some(tt_ts(\"%sT00:00:00Z\"))" % end if end else "None")
        p = "Some(%d)" % periods if periods else "None"
        s0 = pd.Timestamp(start).strftime("%Y-%m-%d %H:%M:%S")
        out.append(("date_range_%d_%s" % (i, freq.replace("-", "_")), 'tt_epoch_us(date_range(tt_ts("%sZ"), %s, %s, "%s")) == %s' % (s0.replace(" ", "T"), e, p, freq, lit([us(t) for t in exp]))))
    exp = pd.date_range(end="2024-06-30", periods=4, freq="ME")
    out.append(("date_range_ending", 'tt_epoch_us(date_range_ending(tt_ts("2024-06-30T00:00:00Z"), 4, "ME")) == %s' % lit([us(t) for t in exp])))
    exp = pd.date_range("2024-01-31 15:20", periods=3, freq="ME", normalize=True)
    out.append(("date_range_normalize", 'tt_epoch_us(date_range_with(tt_ts("2024-01-31T15:20:00Z"), None, Some(3), "ME", date_range_with_normalize(date_range_options(), true))) == %s' % lit([us(t) for t in exp])))
    for incl in ("left", "right", "neither"):
        exp = pd.date_range("2024-01-01", "2024-01-05", freq="D", inclusive=incl)
        out.append(("date_range_inclusive_" + incl, 'tt_epoch_us(date_range_with(tt_ts("2024-01-01T00:00:00Z"), Some(tt_ts("2024-01-05T00:00:00Z")), None, "D", date_range_with_inclusive(date_range_options(), "%s"))) == %s' % (incl, lit([us(t) for t in exp]))))
    exp = pd.bdate_range("2024-01-01", "2024-02-29", freq="C", holidays=HOLS, weekmask="Mon Tue Wed Thu Fri")
    out.append(("bdate_range", 'tt_epoch_us(bdate_range(tt_ts("2024-01-01T00:00:00Z"), Some(tt_ts("2024-02-29T00:00:00Z")), None, [true, true, true, true, true, false, false], %s)) == %s' % (HOL_DAYS, lit([us(t) for t in exp]))))
    exp = pd.date_range("2024-03-09", periods=4, freq="D", tz="America/New_York")
    out.append(("date_range_tz_day", 'tt_epoch_us(date_range_with(tt_ts("2024-03-09T00:00:00Z"), None, Some(4), "D", date_range_with_tz(date_range_options(), "America/New_York"))) == %s' % lit([us(t.tz_convert("UTC").tz_localize(None)) for t in exp])))
    exp = pd.date_range("2024-03-10 00:00", periods=5, freq="h", tz="America/New_York")
    out.append(("date_range_tz_hour", 'tt_epoch_us(date_range_with(tt_ts("2024-03-10T00:00:00Z"), None, Some(5), "h", date_range_with_tz(date_range_options(), "America/New_York"))) == %s' % lit([us(t.tz_convert("UTC").tz_localize(None)) for t in exp])))
    # frequency strings
    for bad in ("M", "H", "T", "S", "L", "U", "N", "A", "Y", "Q", "BM", "BQ", "BY", "SM", "2Q-JAN", "xyz", "0D", "W-XXX", "QE-XXX"):
        out.append(("bad_freq_" + bad.replace("-", "_"), 'freq_error_code("%s") == "E_FRAME_VALUE"' % bad))
    for good in ("D", "h", "min", "s", "ms", "us", "ns", "W", "W-MON", "ME", "MS", "SME", "SMS", "QE", "QE-JAN", "QS-FEB", "YE", "YE-JUN", "YS", "B", "BME", "BMS", "BQE", "BQS", "BYE", "BYS", "C", "CBME", "CBMS", "bh", "cbh", "WOM-2MON", "LWOM-FRI", "15min", "2W-FRI", "3ME"):
        norm = pd.tseries.frequencies.to_offset(good).freqstr
        out.append(("good_freq_" + good.replace("-", "_"), 'freq_text_of("%s") == "%s"' % (good, norm)))
    return out
