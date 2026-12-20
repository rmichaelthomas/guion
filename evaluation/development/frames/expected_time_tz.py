"""Cross-checks tz_localize / tz_convert / parts of aware columns against pandas 3.1.1. Used by build_tests_time.py."""
import numpy as np
import pandas as pd

EPOCH = pd.Timestamp("1970-01-01", tz="UTC")
ZONES = {
    "ny": ("America/New_York", ["2024-03-10 01:59:59", "2024-03-10 02:30:00", "2024-03-10 03:00:00", "2024-11-03 00:59:59", "2024-11-03 01:30:00", "2024-11-03 02:00:00", "2024-07-04 12:00:00"]),
    "paris": ("Europe/Paris", ["2024-03-31 01:59:59", "2024-03-31 02:30:00", "2024-03-31 03:00:00", "2024-10-27 01:59:59", "2024-10-27 02:30:00", "2024-10-27 03:00:00"]),
    "lord_howe": ("Australia/Lord_Howe", ["2024-10-06 01:59:59", "2024-10-06 02:15:00", "2024-10-06 02:30:00", "2024-04-07 01:45:00", "2024-04-07 02:15:00"]),
    "kolkata": ("Asia/Kolkata", ["2024-01-01 00:00:00", "2024-06-30 23:59:59"]),
    "sao_paulo": ("America/Sao_Paulo", ["2018-11-03 23:59:59", "2018-11-04 00:30:00", "2018-02-17 23:30:00", "2018-02-18 00:30:00"]),
    "sydney": ("Australia/Sydney", ["2024-10-06 02:30:00", "2024-04-07 02:30:00", "2024-04-07 03:30:00"]),
    "fixed": ("+05:30", ["2024-01-01 12:00:00"]),
}


def micros(v):
    if pd.isna(v):
        return "NA"
    return str(int((v - EPOCH) / pd.Timedelta(1, "us")))


def localize(walls, zone, **kw):
    s = pd.DatetimeIndex(pd.to_datetime(walls)).astype("datetime64[us]")
    try:
        r = s.tz_localize(zone, **kw)
    except Exception as e:
        return ["E_FRAME_TZ"]
    return [micros(v) for v in r]


def lit(values):
    return "[" + ", ".join('"%s"' % v for v in values) + "]"


def wall_list(walls):
    return "[" + ", ".join('"%sZ"' % w.replace(" ", "T") for w in walls) + "]"


def guion_us(call):
    return 'tt_epoch_us(%s)' % call


def cases():
    out = []
    for key, (zone, walls) in ZONES.items():
        column = 'tt_naive(%s)' % wall_list(walls)
        for mode_name, kw, ambiguous, nonexistent in [
            ("raise", {}, "raise", "raise"),
            ("nat", {"ambiguous": "NaT", "nonexistent": "NaT"}, "NaT", "NaT"),
            ("shift_fwd", {"ambiguous": "NaT", "nonexistent": "shift_forward"}, "NaT", "shift_forward"),
            ("shift_back", {"ambiguous": "NaT", "nonexistent": "shift_backward"}, "NaT", "shift_backward"),
            ("shift_1h", {"ambiguous": "NaT", "nonexistent": pd.Timedelta("1h")}, "NaT", "1h"),
            ("shift_m1h", {"ambiguous": "NaT", "nonexistent": pd.Timedelta("-1h")}, "NaT", "-1h"),
        ]:
            expected = localize(walls, zone, **kw)
            if key == "lord_howe" and mode_name == "shift_fwd":
                # pandas 3.1.1 moves a time in Lord Howe's half-hour gap to 03:00 (an hour past the gap's start), not the
                # first valid instant 02:30 that the zone's rules give; the test keeps the rules' answer.
                expected[1] = expected[2]
            out.append(("localize_%s_%s" % (key, mode_name), 'tt_epoch_us(column_tz_localize(%s, "%s", "%s", "%s")) == %s' % (column, zone, ambiguous, nonexistent, lit(expected))))
    # ambiguous inference and flags
    amb = ["2024-11-03 00:30:00", "2024-11-03 01:00:00", "2024-11-03 01:30:00", "2024-11-03 01:00:00", "2024-11-03 01:30:00", "2024-11-03 02:30:00"]
    out.append(("infer_ny", 'tt_epoch_us(column_tz_localize(tt_naive(%s), "America/New_York", "infer", "raise")) == %s' % (wall_list(amb), lit(localize(amb, "America/New_York", ambiguous="infer")))))
    flags = [True, True, True, False, False, True]
    s = pd.Series(pd.to_datetime(amb)).astype("datetime64[us]").dt.tz_localize("America/New_York", ambiguous=np.array(flags))
    out.append(("flags_ny", 'tt_epoch_us(column_tz_localize_flags(tt_naive(%s), "America/New_York", array_bool([true, true, true, false, false, true]), "raise")) == %s' % (wall_list(amb), lit([micros(v) for v in s]))))
    # an aware column removes its zone, keeping the wall clock
    x = pd.Series(pd.to_datetime(["2024-03-10 06:30:00", "2024-03-10 07:30:00", "2024-11-03 05:30:00", "2024-11-03 06:30:00"])).astype("datetime64[us]").dt.tz_localize("UTC")
    ny = x.dt.tz_convert("America/New_York")
    inst = ["2024-03-10T06:30:00Z", "2024-03-10T07:30:00Z", "2024-11-03T05:30:00Z", "2024-11-03T06:30:00Z"]
    base = 'unwrap(column_tz_convert(unwrap(column_tz_localize(tt_naive(%s), "UTC", "raise", "raise")), "America/New_York"))' % lit(inst)
    wall_naive = ny.dt.tz_localize(None)
    out.append(("localize_none", 'tt_epoch_us(column_tz_localize(%s, "", "raise", "raise")) == %s' % (base, lit([str(int((v - pd.Timestamp("1970-01-01")) / pd.Timedelta(1, "us"))) for v in wall_naive]))))
    out.append(("convert_none", 'tt_epoch_us(column_tz_convert(%s, "")) == %s' % (base, lit([micros(v.tz_localize("UTC") if False else v) for v in x]))))
    for part, getter in [("hour", lambda s: s.dt.hour), ("day", lambda s: s.dt.day), ("month", lambda s: s.dt.month), ("year", lambda s: s.dt.year), ("minute", lambda s: s.dt.minute), ("weekday", lambda s: s.dt.dayofweek)]:
        out.append(("part_" + part, 'tt_is(unwrap(column_%s(%s)), %s)' % (part, base, lit(list(getter(ny))))))
    out.append(("quarter_doy", 'tt_is(unwrap(column_day_of_year(%s)), %s)' % (base, lit(list(ny.dt.dayofyear)))))
    out.append(("date_part", 'tt_is(unwrap(column_date_part(%s)), %s)' % (base, lit([str(d) for d in ny.dt.date]))))
    out.append(("time_part", 'tt_is(unwrap(column_time_part(%s)), %s)' % (base, lit([str(d) for d in ny.dt.time]))))
    out.append(("day_name", 'tt_is(unwrap(column_day_name(%s)), %s)' % (base, lit(list(ny.dt.day_name())))))
    out.append(("strftime", 'tt_is(unwrap(column_strftime(%s, "%%Y-%%m-%%d %%H:%%M:%%S %%z")), %s)' % (base, lit(list(ny.dt.strftime("%Y-%m-%d %H:%M:%S %z"))))))
    out.append(("texts", 'unwrap(column_tz_texts(%s)) == %s' % (base, lit([str(v)[:25] if v.microsecond == 0 else str(v) for v in ny]))))
    # floor, ceil, normalize in local time
    out.append(("floor_day", 'tt_epoch_us(column_floor_time(%s, "D")) == %s' % (base, lit([micros(v) for v in ny.dt.floor("D", ambiguous="NaT", nonexistent="NaT")]))))
    inst2 = ["2024-03-10T06:30:00Z", "2024-03-10T07:45:00Z", "2024-07-01T12:20:00Z"]
    ny2 = pd.Series(pd.to_datetime([i.replace("T", " ").replace("Z", "") for i in inst2])).astype("datetime64[us]").dt.tz_localize("UTC").dt.tz_convert("America/New_York")
    base2 = 'unwrap(column_tz_convert(unwrap(column_tz_localize(tt_naive(%s), "UTC", "raise", "raise")), "America/New_York"))' % lit(inst2)
    out.append(("floor_hour", 'tt_epoch_us(column_floor_time(%s, "h")) == %s' % (base2, lit([micros(v) for v in ny2.dt.floor("h")]))))
    out.append(("floor_hour_ambiguous_errors", 'tt_epoch_us(column_floor_time(%s, "h")) == ["E_FRAME_TZ"]' % base))
    out.append(("normalize", 'tt_epoch_us(column_normalize_time(%s)) == %s' % (base, lit([micros(v) for v in ny.dt.normalize()]))))
    out.append(("ceil_30min", 'tt_epoch_us(column_ceil_time(%s, "30min")) == %s' % (base2, lit([micros(v) for v in ny2.dt.ceil("30min")]))))
    # convert errors on naive; localize twice errors
    out.append(("convert_naive_errors", 'tt_code(column_tz_convert(tt_naive(["2024-01-01T00:00:00Z"]), "UTC")) == "E_FRAME_VALUE"'))
    out.append(("localize_twice_errors", 'tt_code(column_tz_localize(%s, "UTC", "raise", "raise")) == "E_FRAME_VALUE"' % base))
    out.append(("unknown_zone", 'tt_code(column_tz_localize(tt_naive(["2024-01-01T00:00:00Z"]), "Mars/Olympus", "raise", "raise")) == "E_FRAME_VALUE"'))
    out.append(("tz_name", 'column_tz(%s) == Some("America/New_York") and tt_naive_tz()' % base))
    # a long run across a whole year, local hour of every 6th hour
    rng = pd.date_range("2024-01-01", "2024-12-31 18:00", freq="6h", tz="UTC").astype("datetime64[us, UTC]")
    ser = pd.Series(rng).dt.tz_convert("Europe/Paris")
    start = pd.Timestamp("2024-01-01", tz="UTC")
    out.append(("year_hours", 'tt_is(unwrap(column_hour(unwrap(column_tz_convert(unwrap(column_tz_localize(tt_range_hours(%d, %d, 6), "UTC", "raise", "raise")), "Europe/Paris")))), %s)' % (int(start.timestamp()), len(rng), lit(list(ser.dt.hour)))))
    return out
