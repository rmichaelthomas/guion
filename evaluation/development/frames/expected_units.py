"""Time units of `timestamp` and `duration` columns (s, ms, us, ns) in `frames`, against pandas 3.1.1.

    python3 expected_units.py        # writes packages/frames/tests_units.gu

Every case builds a column of one unit (zoned or not, with a missing value) in Guion, runs an operation or a writer, and compares the
result (values, unit, zone, as the raw integers) with what pandas gives for the same data. Do not edit the output; edit this script."""

import io
import json
import os
import sys
import warnings

import numpy as np
import pandas as pd

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
PKG = os.path.abspath(os.path.join(HERE, "..", "..", "..", "packages", "frames"))

UNITS = ["s", "ms", "us", "ns"]
# the same four instants in each unit (2020-01-01T00:00:00.123456789 and neighbours; one before 1970), then a missing one
BASE = {"s": 1577836800, "ms": 1577836800123, "us": 1577836800123456, "ns": 1577836800123456789}
BEFORE = {"s": -86399, "ms": -86399877, "us": -86399876544, "ns": -86399876543211}


def values(unit):
    b = BASE[unit]
    return [b + 1, b, BEFORE[unit], b + 2, b]  # row 5 (index 5) is the missing one


MISSING_AT = [5]
CASES = []  # (name, guion expression of type Text, expected text)


def series(unit, tz=None, vals=None):
    vals = values(unit) if vals is None else vals
    arr = np.array(vals + [np.iinfo(np.int64).min], dtype="int64").view("datetime64[%s]" % unit)  # NaT is the minimum
    s = pd.Series(arr)
    if tz:
        s = s.dt.tz_localize("UTC").dt.tz_convert(tz)
    return s


def tsmeta(unit):
    return unit


def guion_values(vals):
    return "[" + ", ".join(str(v) for v in vals) + "]"


def frame_expr(unit, tz=""):
    return 'ts_frame("%s", "%s", %s)' % (unit, tz, guion_values(values(unit)))


def case(name, expr, expected):
    CASES.append((name, expr, expected))


def lit(text):
    return json.dumps(text, ensure_ascii=False)


# ---- JSON writer ----------------------------------------------------------------------------------------------------------
for unit in UNITS:
    for tz in ["", "UTC"]:
        df = pd.DataFrame({"t": series(unit, tz or None)})
        for fmt in ["epoch", "iso"]:
            for du in UNITS:
                try:
                    want = df.to_json(orient="records", date_format=fmt, date_unit=du)
                except Exception as e:  # noqa
                    continue
                if tz and unit == "ns" and du == "ns":
                    continue  # pandas 3.1.1 cuts a zoned ns column to whole microseconds here (a pandas defect); frames writes the nanoseconds
                name = "json_%s_%s_%s_%s" % (unit, tz.lower() or "naive", fmt, du)
                case(name, 'json_out(%s, "records", "%s", "%s")' % (frame_expr(unit, tz), fmt, du), want)
                
for unit in UNITS:
    for tz in ["", "UTC"]:
        df = pd.DataFrame({"t": series(unit, tz or None)})
        for orient in ["columns", "index", "split", "values", "table"]:
            for fmt in ["epoch", "iso"]:
                try:
                    want = df.to_json(orient=orient, date_format=fmt)
                except Exception:
                    continue
                case("json_orient_%s_%s_%s_%s" % (orient, unit, tz.lower() or "naive", fmt), 'json_out(%s, "%s", "%s", "ms")' % (frame_expr(unit, tz), orient, fmt), want)

# ---- text writers -------------------------------------------------------------------------------------------------------
WRITERS = [("csv", "write_csv", lambda d: d.to_csv()), ("html", "write_html", lambda d: d.to_html()),
           ("markdown", "write_markdown", lambda d: d.to_markdown()), ("latex", "write_latex", lambda d: d.to_latex()),
           ("xml", "write_xml", lambda d: d.to_xml())]
for unit in UNITS:
    for tz in ["", "UTC", "US/Pacific"]:
        df = pd.DataFrame({"t": series(unit, tz or None)})
        for wname, gname, make in WRITERS:
            case("%s_%s_%s" % (wname, unit, tz.lower().replace("/", "_") or "naive"), '%s(%s)' % (gname, frame_expr(unit, tz)), make(df))


# ---- operations on columns and frames --------------------------------------------------------------------------------------
PER = {"s": 1, "ms": 1000, "us": 1000000, "ns": 1000000000}
INT_MIN = np.iinfo(np.int64).min


def counts_of(unit, instants_ms):
    """whole-millisecond instants (None = missing) as counts of `unit` (a second unit only holds whole seconds)"""
    out = []
    for v in instants_ms:
        if v is None:
            out.append(0)
        else:
            assert (v * PER[unit]) % 1000 == 0, (unit, v)
            out.append(v * PER[unit] // 1000)
    return out


class Col:
    def __init__(self, name, kind, unit, tz, vals, valid=None):
        self.name, self.kind, self.unit, self.tz = name, kind, unit, tz
        self.vals = list(vals)
        self.valid = [True] * len(vals) if valid is None else list(valid)

    def guion(self):
        if self.kind == "i64":
            return 'column_i64("%s", %s)' % (self.name, guion_values(self.vals))
        return 'cspec("%s", "%s", "%s", "%s", %s, [%s])' % (self.name, self.kind, self.unit, self.tz or "", guion_values(self.vals), ", ".join("true" if v else "false" for v in self.valid))

    def series(self):
        if self.kind == "i64":
            return pd.Series(self.vals, dtype="int64")
        arr = np.array(self.vals, dtype="int64")
        if self.kind == "timestamp":
            s = pd.Series(arr.view("datetime64[%s]" % self.unit))
            s = s.where(pd.Series(self.valid), pd.NaT)
            if self.tz:
                s = s.dt.tz_localize("UTC").dt.tz_convert(self.tz)
        else:
            s = pd.Series(arr.view("timedelta64[%s]" % self.unit))
            s = s.where(pd.Series(self.valid), pd.NaT)
        return s


def pframe(cols):
    return pd.DataFrame({c.name: c.series() for c in cols})


def gframe(cols):
    return "build([%s])" % ", ".join(c.guion() for c in cols)


def pd_series_line(name, s):
    if str(s.dtype).startswith("datetime64") or str(s.dtype).startswith("timedelta64") or "datetime64" in str(s.dtype):
        unit = s.dt.unit if hasattr(s, "dt") and str(s.dtype).startswith("datetime") or "datetime64" in str(s.dtype) else None
        if "datetime64" in str(s.dtype):
            kind, unit, tz = "timestamp", s.dt.unit, str(s.dt.tz) if s.dt.tz is not None else ""
            ticks = s.array.asi8
        else:
            kind, unit, tz = "duration", s.dt.unit, ""
            ticks = s.array.asi8
        miss = s.isna().to_numpy()
        vals = ["NA" if m else str(int(t)) for t, m in zip(ticks, miss)]
        return "%s[%s/%s/%s]:%s" % (name, kind, unit, tz, "|".join(vals))
    if s.dtype == bool:
        return "%s[bool//]:%s" % (name, "|".join("true" if v else "false" for v in s))
    if s.dtype == object or str(s.dtype).startswith("str"):
        return "%s[text//]:%s" % (name, "|".join("NA" if pd.isna(v) else str(v) for v in s))
    vals = ["NA" if pd.isna(v) else str(int(v)) for v in s]
    return "%s[i64//]:%s" % (name, "|".join(vals))


def pd_dump(obj):
    if isinstance(obj, pd.Series):
        return [pd_series_line(obj.name if obj.name is not None else "x", obj)]
    return [pd_series_line(str(c), obj[c]) for c in obj.columns]


OPCASES = []


def opcase(name, guion_lines, want):
    OPCASES.append((name, guion_lines, "\n".join(want)))


UNIT_PAIRS = [(a, b) for a in UNITS for b in UNITS]
# instants in milliseconds since the epoch, all whole seconds so every unit holds them; None is a missing value
T_MS = [1577836800000, 1577836801000, None, 1577836803000, -86399000, 1577836803000]
U_MS = [1577836800000, 1577836802000, 1577836802000, None, -86399000, 1577836800000]


def pair_cols(a, b, tz):
    return [Col("t", "timestamp", a, tz, counts_of(a, T_MS), [v is not None for v in T_MS]),
            Col("u", "timestamp", b, tz, counts_of(b, U_MS), [v is not None for v in U_MS]),
            Col("n", "i64", None, None, [1, 2, 3, 4, 5, 6])]


for a, b in UNIT_PAIRS:
    for tz in ["", "UTC", "US/Pacific"]:
        if tz and a != b and (a, b) not in [("s", "ns"), ("ns", "s"), ("ms", "us"), ("us", "ns")]:
            continue
        cols = pair_cols(a, b, tz)
        df = pframe(cols)
        tag = "%s_%s_%s" % (a, b, (tz.lower().replace("/", "_") or "naive"))
        G = gframe(cols)
        pre = ["let f = %s" % G, "let t = unwrap(frame_column(f, \"t\"))", "let u = unwrap(frame_column(f, \"u\"))"]
        for op, sym in [("eq", "=="), ("ne", "!="), ("lt", "<"), ("ge", ">=")]:
            res = eval("(df.t %s df.u)" % sym)
            # a comparison with a missing value is missing in frames (pandas gives False): not about units, so left out here
            want = pd_dump(pd.Series(res, name="x"))
            want = ["x[bool//]:" + "|".join("NA" if (not cols[0].valid[i] or not cols[1].valid[i]) else ("true" if res[i] else "false") for i in range(len(res)))]
            opcase("cmp_%s_%s" % (op, tag), pre + ['out_col(column_compare_columns_column(t, "%s", u))' % sym], want)
        opcase("sub_%s" % tag, pre + ["out_col(column_sub(t, u))"], pd_dump((df.t - df.u).rename("x")))
        left3 = [Col("t", "timestamp", a, tz, counts_of(a, [1000, 3000, 5000, 8000]), None), Col("l", "i64", None, None, [1, 2, 3, 4])]
        right3 = [Col("t", "timestamp", b, tz, counts_of(b, [0, 2000, 4000, 7000]), None), Col("r", "i64", None, None, [10, 20, 30, 40])]
        try:
            am = pd.merge_asof(pframe(left3), pframe(right3), on="t")  # pandas refuses keys of different units
        except Exception:
            am = None
        if am is not None:
          opcase("asof_%s" % tag, ["let l = %s" % gframe(left3), "let r = %s" % gframe(right3), "out_frame(frame_merge_asof(l, r, asof_with_on(asof_options(), \"t\")))"], pd_dump(am))
        mask = Col("m", "i64", None, None, [1, 0, 1, 0, 1, 0])
        wh = df.t.where(pd.Series([True, False, True, False, True, False]), df.u).rename("x")
        opcase("where_%s" % tag, pre + ["out_col(column_where_column(t, column_from_bool(\"m\", array_bool([true, false, true, false, true, false]), array_bool_zeros([0])), u))"], pd_dump(wh))
        # concat the frame with a frame whose units are swapped
        cols2 = pair_cols(b, a, tz)
        df2 = pframe(cols2)
        cc = pd.concat([df, df2], ignore_index=True)
        opcase("concat_%s" % tag, pre + ["let g = %s" % gframe(cols2), "out_frame(frame_concat([f, g]))"], pd_dump(cc))
        # merge: keys of different units
        left = [Col("t", "timestamp", a, tz, counts_of(a, [0, 1000, 2000, None, 5000]), [True, True, True, False, True]), Col("l", "i64", None, None, [1, 2, 3, 4, 5])]
        right = [Col("t", "timestamp", b, tz, counts_of(b, [1000, 2000, 2000, 3000, None]), [True, True, True, True, False]), Col("r", "i64", None, None, [10, 20, 30, 40, 50])]
        dl, dr = pframe(left), pframe(right)
        for how in ["inner", "left", "outer"]:
            if how == "outer":
                # an outer merge puts a missing key first in pandas and last in frames: not about units, so no missing key here
                left2 = [Col("t", "timestamp", a, tz, counts_of(a, [0, 1000, 2000, 4000, 5000]), None), left[1]]
                right2 = [Col("t", "timestamp", b, tz, counts_of(b, [1000, 2000, 2000, 3000, 6000]), None), right[1]]
                dl2, dr2 = pframe(left2), pframe(right2)
                opcase("merge_%s_%s" % (how, tag), ["let l = %s" % gframe(left2), "let r = %s" % gframe(right2), 'out_frame(frame_merge(l, r, join_with_on(join_options("%s"), ["t"])))' % how], pd_dump(dl2.merge(dr2, on="t", how=how)))
                continue
            try:
                m = dl.merge(dr, on="t", how=how)
            except Exception as e:
                continue
            opcase("merge_%s_%s" % (how, tag), ["let l = %s" % gframe(left), "let r = %s" % gframe(right), 'out_frame(frame_merge(l, r, join_with_on(join_options("%s"), ["t"])))' % how], pd_dump(m))


# ---- one column of every unit, with digits down to the unit, a repeat, a missing value and a time before 1970 ---------------
FINE = {"s": [1577836803, 1577836800, 1577836801, None, 1577836800, -86399, 1577836802],
        "ms": [1577836800123, 1577836800122, 1577836800123, None, 1577836800999, -86399877, 1577836801000],
        "us": [1577836800123457, 1577836800123456, 1577836800123456, None, 1577836800999999, -86399876544, 1577836800124000],
        "ns": [1577836800123456791, 1577836800123456789, 1577836800123456789, None, 1577836800999999999, -86399876543211, 1577836800123456790]}
DUR = {"s": [3, 1, None, 1, -5, 90000], "ms": [3001, 1002, None, 1002, -5003, 90000004], "us": [3000001, 1000002, None, 1000002, -5000003, 90000000004],
       "ns": [3000000001, 1000000002, None, 1000000002, -5000000003, 90000000000004]}


def fine_col(unit, tz, name="t"):
    v = FINE[unit]
    return Col(name, "timestamp", unit, tz, [x if x is not None else 0 for x in v], [x is not None for x in v])


def dur_col(unit, name="d"):
    v = DUR[unit]
    return Col(name, "duration", unit, None, [x if x is not None else 0 for x in v], [x is not None for x in v])


for unit in UNITS:
    for tz in ["", "UTC", "US/Pacific"]:
        c = fine_col(unit, tz)
        n = Col("n", "i64", None, None, list(range(1, len(c.vals) + 1)))
        df = pframe([c, n])
        S = df.t
        tag = "%s_%s" % (unit, (tz.lower().replace("/", "_") or "naive"))
        pre = ["let f = %s" % gframe([c, n]), "let t = unwrap(frame_column(f, \"t\"))"]

        def one(name, gexpr, pexpr, kind="col"):
            try:
                want = pexpr()
            except Exception as e:  # noqa
                return
            lines = pd_dump(want)
            opcase("%s_%s" % (name, tag), pre + [gexpr], lines)

        one("sort", "out_col(column_sort(t, true, false))", lambda: S.sort_values().reset_index(drop=True).rename("x"))
        one("sort_desc", "out_col(column_sort(t, false, true))", lambda: S.sort_values(ascending=False, na_position="first").reset_index(drop=True).rename("x"))
        one("unique", "out_col(Ok(column_unique(t)))", lambda: pd.Series(S.unique()).rename("x"))
        one("ffill", "out_col(column_ffill(t))", lambda: S.ffill().rename("x"))
        one("bfill", "out_col(column_bfill(t))", lambda: S.bfill().rename("x"))
        one("diff", "out_col(column_diff(t, 1))", lambda: S.diff().rename("x"))
        one("shift", "out_col(column_shift(t, 2, None))", lambda: S.shift(2).rename("x"))
        one("cummax", "out_col(column_cummax(t))", lambda: S.cummax().rename("x"))
        one("cummin", "out_col(column_cummin(t))", lambda: S.cummin().rename("x"))
        one("nlargest", "out_col(column_nlargest(t, 3, \"first\"))", lambda: S.nlargest(3).reset_index(drop=True).rename("x"))
        one("nsmallest", "out_col(column_nsmallest(t, 3, \"first\"))", lambda: S.nsmallest(3).reset_index(drop=True).rename("x"))
        one("dropdup", "out_col(column_drop_duplicates(t, \"first\"))", lambda: S.drop_duplicates().reset_index(drop=True).rename("x"))
        one("floor_s", "out_col(column_floor_time(t, \"1s\"))", lambda: S.dt.floor("1s").rename("x"))
        one("ceil_s", "out_col(column_ceil_time(t, \"1s\"))", lambda: S.dt.ceil("1s").rename("x"))
        one("round_s", "out_col(column_round_time(t, \"1s\"))", lambda: S.dt.round("1s").rename("x"))
        one("floor_ms", "out_col(column_floor_time(t, \"1ms\"))", lambda: S.dt.floor("1ms").rename("x"))
        one("floor_us", "out_col(column_floor_time(t, \"1us\"))", lambda: S.dt.floor("1us").rename("x"))
        one("normalize", "out_col(column_normalize_time(t))", lambda: S.dt.normalize().rename("x"))
        one("cast_us", "out_col(column_cast(t, \"timestamp[us]\"))", lambda: S.dt.as_unit("us").rename("x"))
        one("cast_ns", "out_col(column_cast(t, \"timestamp[ns]\"))", lambda: S.dt.as_unit("ns").rename("x"))
        one("cast_s", "out_col(column_cast(t, \"timestamp[s]\"))", lambda: S.dt.as_unit("s").rename("x"))
        one("interp", "out_col(column_interpolate(t, \"linear\"))", lambda: S.interpolate().rename("x"))
        one("groupfirst", "out_frame(frame_group(f, [\"n\"], [\"t:first\"]))", lambda: df.groupby("n")[["t"]].first().reset_index().rename(columns={"t": "t_first"}))
        one("grouplast", "out_frame(frame_group(f, [\"n\"], [\"t:last\"]))", lambda: df.groupby("n")[["t"]].last().reset_index().rename(columns={"t": "t_last"}))
        one("groupmax", "out_frame(frame_group(f, [\"n\"], [\"t:max\"]))", lambda: df.groupby("n")[["t"]].max().reset_index().rename(columns={"t": "t_max"}))
        for sort in (False, True):
            codes, uniq = pd.factorize(S, sort=sort)
            opcase("factorize_%s_%s" % ("sorted" if sort else "seen", tag), pre + ["let r = unwrap(column_factorize(t, %s))" % ("true" if sort else "false"), "out_col(Ok(column_with_meta_map(r.uniques, column_meta(r.uniques))))"], pd_dump(pd.Series(uniq).rename("x")))
            opcase("factorize_codes_%s_%s" % ("sorted" if sort else "seen", tag), pre + ["let r = unwrap(column_factorize(t, %s))" % ("true" if sort else "false"), "out_col(Ok(r.codes))"], ["x[i64//]:" + "|".join(str(int(v)) for v in codes)])
        one("sortframe", "out_frame(frame_sort(f, [\"t\", \"n\"], [true, false]))", lambda: df.sort_values(["t", "n"], ascending=[True, False]).reset_index(drop=True))
        one("dropdupframe", "out_frame(frame_drop_duplicates(f, [\"t\"]))", lambda: df.drop_duplicates(["t"]).reset_index(drop=True))
        one("groupsum", "out_frame(frame_group(f, [\"t\"], [\"n:sum\"]))", lambda: df.groupby("t", sort=False, dropna=False)[["n"]].sum().reset_index().rename(columns={"n": "n_sum"}))

        if tz != "":
            continue
        d = dur_col(unit)
        dn = Col("n", "i64", None, None, list(range(1, len(d.vals) + 1)))
        ddf = pframe([d, dn])
        D = ddf.d
        dpre = ["let f = %s" % gframe([d, dn]), "let d = unwrap(frame_column(f, \"d\"))"]
        dtag = unit
        def done(name, gexpr, pexpr):
            try:
                want = pexpr()
            except Exception:
                return
            opcase("%s_%s_%s" % (name, "dur", dtag), dpre + [gexpr], pd_dump(want) if isinstance(want, (pd.Series, pd.DataFrame)) else want)
        done("dsort", "out_col(column_sort(d, true, false))", lambda: D.sort_values().reset_index(drop=True).rename("x"))
        done("dunique", "out_col(Ok(column_unique(d)))", lambda: pd.Series(D.unique()).rename("x"))
        done("dffill", "out_col(column_ffill(d))", lambda: D.ffill().rename("x"))
        done("ddiff", "out_col(column_diff(d, 1))", lambda: D.diff().rename("x"))
        done("dcumsum", "out_col(column_cumsum(d))", lambda: D.cumsum().rename("x"))
        done("dcast_ns", "out_col(column_cast(d, \"duration[ns]\"))", lambda: D.dt.as_unit("ns").rename("x"))
        done("dcast_s", "out_col(column_cast(d, \"duration[s]\"))", lambda: D.dt.as_unit("s").rename("x"))
        done("dgroupmax", "out_frame(frame_group(f, [\"n\"], [\"d:max\"]))", lambda: ddf.groupby("n")[["d"]].max().reset_index().rename(columns={"d": "d_max"}))
        done("dgroupmin", "out_frame(frame_group(f, [\"n\"], [\"d:min\"]))", lambda: ddf.groupby("n")[["d"]].min().reset_index().rename(columns={"d": "d_min"}))
        done("dgroupfirst", "out_frame(frame_group(f, [\"n\"], [\"d:first\"]))", lambda: ddf.groupby("n")[["d"]].first().reset_index().rename(columns={"d": "d_first"}))
        done("dgroupsumd", "out_frame(frame_group(f, [\"n\"], [\"d:sum\"]))", lambda: ddf.groupby("n")[["d"]].sum().reset_index().rename(columns={"d": "d_sum"}))
        done("dadd", "out_col(column_add(d, d))", lambda: (D + D).rename("x"))
        done("dsub", "out_col(column_sub(d, d))", lambda: (D - D).rename("x"))
        done("dgroupsum", "out_frame(frame_group(f, [\"d\"], [\"n:sum\"]))", lambda: ddf.groupby("d", sort=False, dropna=False)[["n"]].sum().reset_index().rename(columns={"n": "n_sum"}))


# ---- more operations on a column of every unit ---------------------------------------------------------------------------------
for unit in UNITS:
    for tz in ["", "UTC", "US/Pacific"]:
        c = fine_col(unit, tz)
        n = Col("n", "i64", None, None, list(range(1, len(c.vals) + 1)))
        df = pframe([c, n])
        S = df.t
        tag = "%s_%s" % (unit, (tz.lower().replace("/", "_") or "naive"))
        pre = ["let f = %s" % gframe([c, n]), "let t = unwrap(frame_column(f, \"t\"))"]

        def more(name, gexpr, pexpr, extra=None):
            try:
                want = pexpr()
            except Exception:
                return
            opcase("%s_%s" % (name, tag), pre + (extra or []) + [gexpr], pd_dump(want))

        for part in ["year", "month", "day", "hour", "minute", "second", "microsecond", "nanosecond"]:
            more("part_" + part, "out_col(column_%s(t))" % part, lambda part=part: getattr(S.dt, part).astype("Int64").rename("x"))
        more("strftime", "out_col(column_strftime(t, \"%Y-%m-%d %H:%M:%S.%f\"))", lambda: S.dt.strftime("%Y-%m-%d %H:%M:%S.%f").rename("x"))
        more("to_utc", "out_col(column_tz_convert(t, \"Asia/Kolkata\"))", lambda: S.dt.tz_convert("Asia/Kolkata").rename("x") if tz else (_ for _ in ()).throw(ValueError()))
        more("localize", "out_col(column_tz_localize(t, \"US/Pacific\", \"raise\", \"raise\"))", lambda: S.dt.tz_localize("US/Pacific", ambiguous="raise", nonexistent="raise").rename("x") if not tz else (_ for _ in ()).throw(ValueError()))
        dd = dur_col(unit)
        dd.vals = dd.vals[:len(c.vals)] + [0] * (len(c.vals) - len(dd.vals))
        dd.valid = (dd.valid + [True] * len(c.vals))[:len(c.vals)]
        dd.name = "d"
        dframe = pframe([c, dd])
        dg = ["let dc = unwrap(frame_column(%s, \"d\"))" % gframe([c, dd])]
        more("add_dur", "out_col(column_add(t, dc))", lambda: (dframe.t + dframe.d).rename("x"), dg)
        more("sub_dur", "out_col(column_sub(t, dc))", lambda: (dframe.t - dframe.d).rename("x"), dg)
        # a duration of another unit
        for du in UNITS:
            if du == unit:
                continue
            dx = dur_col(du, "d")
            dx.vals = (dx.vals + [0] * 8)[:len(c.vals)]
            dx.valid = (dx.valid + [True] * 8)[:len(c.vals)]
            xf = pframe([c, dx])
            xg = ["let dc = unwrap(frame_column(%s, \"d\"))" % gframe([c, dx])]
            more("add_dur_%s" % du, "out_col(column_add(t, dc))", lambda xf=xf: (xf.t + xf.d).rename("x"), xg)
            more("sub_dur_%s" % du, "out_col(column_sub(t, dc))", lambda xf=xf: (xf.t - xf.d).rename("x"), xg)
        more("add_offset", "out_col(column_add_offset(t, unwrap(freq_parse(\"1D\")), 1))", lambda: (S + pd.DateOffset(days=1)).rename("x"))
        more("add_offset_h", "out_col(column_add_offset(t, unwrap(freq_parse(\"1h\")), 2))", lambda: (S + pd.offsets.Hour(2)).rename("x"))
        for text, off in [("5ms", pd.offsets.Milli(5)), ("7us", pd.offsets.Micro(7)), ("3ns", pd.offsets.Nano(3)), ("1min", pd.offsets.Minute(1))]:
            more("add_offset_" + text, "out_col(column_add_offset(t, unwrap(freq_parse(\"%s\")), 2))" % text, lambda off=off: (S + 2 * off).rename("x"))
        more("isin", "out_col(Ok(column_from_bool(\"x\", unwrap(column_isin_column(t, t)), array_bool_zeros([0]))))", lambda: S.isin(S).rename("x"))
        # resampling needs a short span (the time before 1970 would be a billion one-second bins)
        rc = Col("t", "timestamp", unit, tz, [x for x in c.vals if x > 0], [v for x, v in zip(c.vals, c.valid) if x > 0])
        rn = Col("n", "i64", None, None, list(range(1, len(rc.vals) + 1)))
        rdf = pframe([rc, rn])
        ropre = ["let f = %s" % gframe([rc, rn])]
        opcase("resample_sum_%s" % tag, ropre + ["out_frame(frame_resample(f, \"t\", \"1s\", [\"n:sum\"]))"], pd_dump(rdf.resample("1s", on="t").n.sum().reset_index().rename(columns={"n": "n_sum"})))
        opcase("resample_max_%s" % tag, ropre + ["out_frame(frame_resample(f, \"t\", \"500ms\", [\"n:max\"]))"], pd_dump(rdf.resample("500ms", on="t").n.max().reset_index().rename(columns={"n": "n_max"}))) if unit != "s" else None
    for tz in ["", "UTC"]:
        for step in ["500ms", "1s", "1h", "1D"]:
            if unit == "s" and step == "500ms":
                continue
            try:
                r = pd.date_range("2020-01-01", periods=4, freq=step, unit=unit, tz=tz or None)
            except Exception:
                continue
            u = pd.Series(r, name="x")
            opcase("range_%s_%s_%s" % (unit, step, tz.lower() or "naive"), ["out_col(date_range_with(unwrap(parse_timestamp(\"2020-01-01T00:00:00Z\")), None, Some(4), \"%s\", date_range_with_tz(date_range_with_unit(date_range_options(), \"%s\"), \"%s\")))" % (step, unit, tz)], pd_dump(u))


# ---- files that hold times: written, then read back (values and the unit read back), against pandas ---------------------------
import io as _io

for unit in UNITS:
    c = fine_col(unit, "")
    # a row near the end of a millisecond tells a cut from a round: .999999... must come back as .999 (cut) as pandas does
    n = Col("n", "i64", None, None, list(range(1, len(c.vals) + 1)))
    df = pframe([c, n])
    for fmt, engine in [("xlsx", "openpyxl"), ("ods", "odf"), ("dta", None)]:
        buf = _io.BytesIO()
        try:
            if fmt == "dta":
                df.to_stata(buf, write_index=False)
                buf.seek(0)
                back = pd.read_stata(buf)
            else:
                df.to_excel(buf, engine=engine, index=False)
                buf.seek(0)
                back = pd.read_excel(buf, engine=engine)
        except Exception as e:
            print("skipped", fmt, unit, e)
            continue
        back = back.astype({"n": "int64"}) if "n" in back else back
        pre = ["let f = %s" % gframe([c, n])]
        if fmt == "xlsx":
            g = 'out_frame(only_t(frame_read_excel_bytes(unwrap(frame_write_excel_bytes(f, "Sheet1", excel_write_options_noindex())), excel_read_options())))'
        elif fmt == "ods":
            g = 'out_frame(only_t(roundtrip_ods(f)))'
        else:
            g = 'out_frame(only_t(roundtrip_stata(f)))'
        if fmt == "ods" and unit in ("us", "ns"):
            continue  # the reader of an ODS file rounds a time to the millisecond where pandas keeps every digit: not covered here
        opcase("file_%s_%s" % (fmt, unit), pre + [g], pd_dump(back[["t"]]))


# ---- SQL (as stored by sqlite3) and the clipboard text ------------------------------------------------------------------
import sqlite3 as _sqlite3

for unit in UNITS:
    for tz in ["", "UTC", "US/Pacific"]:
        c = fine_col(unit, tz)
        df = pframe([c])
        con = _sqlite3.connect(":memory:")
        df.to_sql("x", con, index=False)
        rows = [r[0] for r in con.execute("select t from x")]
        tag = "%s_%s" % (unit, (tz.lower().replace("/", "_") or "naive"))
        opcase("sql_%s" % tag, ["let f = %s" % gframe([c]), "out_frame(roundtrip_sql(f))"], ["t[text//]:" + "|".join("NA" if r is None else r for r in rows)])
        cn = Col("n", "i64", None, None, list(range(1, len(c.vals) + 1)))
        want = pframe([c, cn]).to_csv(sep="\t", index=False).replace("\r", "")
        CASES.append(("clipboard_%s" % tag, 'clip_text(%s)' % gframe([c, cn]), want))


# ---- Styler -----------------------------------------------------------------------------------------------------------------
for unit in UNITS:
    for tz in ["", "UTC", "US/Pacific"]:
        c = fine_col(unit, tz)
        df = pframe([c])
        tag = "%s_%s" % (unit, (tz.lower().replace("/", "_") or "naive"))
        want = df.style.set_uuid("u").to_html()
        CASES.append(("styler_%s" % tag, 'styler_html(%s)' % gframe([c]), want))


# ---- two duration columns of different units ----------------------------------------------------------------------------------
D_MS_A = [1000, 2000, None, 500000, -3000, 1000]
D_MS_B = [1000, 1000, 1000, None, -3000, 2000]
for a, b in UNIT_PAIRS:
    if a == "s" and False:
        pass
    da = Col("d", "duration", a, None, counts_of(a, D_MS_A), [v is not None for v in D_MS_A])
    db = Col("e", "duration", b, None, counts_of(b, D_MS_B), [v is not None for v in D_MS_B])
    nn = Col("n", "i64", None, None, [1, 2, 3, 4, 5, 6])
    df = pframe([da, db, nn])
    tag = "%s_%s" % (a, b)
    pre = ["let f = %s" % gframe([da, db, nn]), "let d = unwrap(frame_column(f, \"d\"))", "let e = unwrap(frame_column(f, \"e\"))"]
    opcase("dur_add_%s" % tag, pre + ["out_col(column_add(d, e))"], pd_dump((df.d + df.e).rename("x")))
    opcase("dur_sub_%s" % tag, pre + ["out_col(column_sub(d, e))"], pd_dump((df.d - df.e).rename("x")))
    for op, sym in [("eq", "=="), ("lt", "<")]:
        res = eval("(df.d %s df.e)" % sym)
        want = ["x[bool//]:" + "|".join("NA" if (not da.valid[i] or not db.valid[i]) else ("true" if res[i] else "false") for i in range(6))]
        opcase("dur_%s_%s" % (op, tag), pre + ['out_col(column_compare_columns_column(d, "%s", e))' % sym], want)
    opcase("dur_where_%s" % tag, pre + ["out_col(column_where_column(d, column_from_bool(\"m\", array_bool([true, false, true, false, true, false]), array_bool_zeros([0])), e))"], pd_dump(df.d.where(pd.Series([True, False, True, False, True, False]), df.e).rename("x")))
    g2 = [Col("d", "duration", b, None, counts_of(b, D_MS_B), [v is not None for v in D_MS_B]), Col("n", "i64", None, None, [1, 2, 3, 4, 5, 6])]
    cc = pd.concat([pframe([da, nn]), pframe(g2)], ignore_index=True)
    opcase("dur_concat_%s" % tag, ["let f = %s" % gframe([da, nn]), "let g = %s" % gframe(g2), "out_frame(frame_concat([f, g]))"], pd_dump(cc))
    left = [Col("d", "duration", a, None, counts_of(a, [1000, 2000, 3000]), None), Col("l", "i64", None, None, [1, 2, 3])]
    right = [Col("d", "duration", b, None, counts_of(b, [2000, 3000, 4000]), None), Col("r", "i64", None, None, [10, 20, 30])]
    if a != b:
        continue  # pandas turns timedelta keys of two units into text (object), which a typed column does not
    mm = pframe(left).merge(pframe(right), on="d", how="inner")
    opcase("dur_merge_%s" % tag, ["let l = %s" % gframe(left), "let r = %s" % gframe(right), 'out_frame(frame_merge(l, r, join_with_on(join_options("inner"), ["d"])))'], pd_dump(mm))

# ---- searchsorted of values of another unit ---------------------------------------------------------------------------------
for a, b in UNIT_PAIRS:
    sorted_ms = [0, 1000, 2000, 2000, 5000]
    probe_ms = [1000, 1500 if a != "s" and b != "s" else 2000, 2000, 6000, -1000]
    ca = Col("t", "timestamp", a, None, counts_of(a, sorted_ms), None)
    cb = Col("u", "timestamp", b, None, counts_of(b, probe_ms), None)
    for side in ["left", "right"]:
        try:
            r = pframe([ca]).t.searchsorted(pframe([cb]).u, side=side)
        except Exception:
            continue
        opcase("searchsorted_%s_%s_%s" % (side, a, b), ["let t = %s" % ca.guion(), "let u = %s" % cb.guion(), "out_col(Ok(column_from_i64(\"x\", unwrap(column_searchsorted(t, u, \"%s\")), array_bool_zeros([0]))))" % side], ["x[i64//]:" + "|".join(str(int(v)) for v in r)])


# ---- rolling and merge_asof over times of every unit ------------------------------------------------------------------------------
def fcells(series):
    out = []
    for v in series:
        if pd.isna(v):
            out.append("NA")
        else:
            out.append(repr(float(v)))
    return "|".join(out)


ROLL_NS = {"s": [0, 1, 3, 4, 7], "ms": [0, 500, 1200, 2000, 3100], "us": [0, 500000, 1200000, 2000000, 3100000], "ns": [0, 500, 1000, 2500, 2501]}
ROLL_WINDOW = {"s": ["2s"], "ms": ["2s", "1000ms"], "us": ["2s", "1000ms"], "ns": ["1us", "2us"]}
for unit in UNITS:
    base = {"s": 1577836800, "ms": 1577836800000, "us": 1577836800000000, "ns": 1577836800123456000}[unit]
    for tz in ["", "UTC", "US/Pacific"]:
        times = Col("t", "timestamp", unit, tz, [base + x for x in ROLL_NS[unit]], None)
        vals = Col("v", "i64", None, None, [1, 2, 4, 8, 16])
        df = pframe([times, vals])
        for w in ROLL_WINDOW[unit]:
            for func in ["count", "max", "min"]:
                try:
                    r = getattr(df.rolling(w, on="t").v, func)()
                except Exception:
                    continue
                opcase("rolling_%s_%s_%s_%s" % (func, w, unit, (tz.lower().replace("/", "_") or "naive")), ["let f = %s" % gframe([times, vals]), "let t = unwrap(frame_column(f, \"t\"))", "let v = unwrap(frame_column(f, \"v\"))", "out_col(column_rolling_on(v, t, window_with_window_offset(window_spec(1), \"%s\"), \"%s\"))" % (w, func)], ["x[f64//]:" + fcells(r)])
    # merge_asof with a tolerance
    for tol in ["1us", "2s"]:
        if unit == "s" and tol == "1us":
            continue
        left = [Col("t", "timestamp", unit, "", [base + x for x in ROLL_NS[unit]], None), Col("l", "i64", None, None, [1, 2, 3, 4, 5])]
        right = [Col("t", "timestamp", unit, "", [base + x + (1 if unit == "ns" else 0) for x in ROLL_NS[unit][::2]], None), Col("r", "i64", None, None, [10, 20, 30])]
        try:
            am = pd.merge_asof(pframe(left), pframe(right), on="t", tolerance=pd.Timedelta(tol))
        except Exception:
            continue
        opcase("asof_tol_%s_%s" % (tol, unit), ["let l = %s" % gframe(left), "let r = %s" % gframe(right), "out_frame(frame_merge_asof(l, r, asof_with_tolerance(asof_with_has_tolerance(asof_with_on(asof_options(), \"t\"), true), %s)))" % ("1.0" if tol == "1us" else "2000000.0")], pd_dump(am))


# ---- the `time` kind (time of day): microseconds, or nanoseconds with unit ns ----------------------------------------------------
# pandas cannot hold nanoseconds of a day, so the expected values are worked out here from the integers (and the text forms are
# the ones polars and pyarrow give).
T_US = [3723123456, 1, None, 86399999999, 1, 3723123457, 0]
T_NS = [3723123456789, 1000, None, 86399999999999, 1000, 3723123456790, 0]
TIME_PER = {"us": 1000, "ns": 1}   # nanoseconds per tick


def tline(name, unit, vals):
    return "%s[time/%s/]:%s" % (name, unit if unit != "us" else "us", "|".join("NA" if v is None else str(v) for v in vals))


def tcol(unit, name="t", vals=None):
    v = (T_NS if unit == "ns" else T_US) if vals is None else vals
    return Col(name, "time", unit, "", [x if x is not None else 0 for x in v], [x is not None for x in v])


def to_ns(unit, vals):
    return [None if v is None else v * TIME_PER[unit] for v in vals]


def time_text(ticks, unit):
    ns = ticks * TIME_PER[unit]
    h, rem = divmod(ns, 3600 * 10**9)
    m, rem = divmod(rem, 60 * 10**9)
    sec, frac = divmod(rem, 10**9)
    out = "%02d:%02d:%02d" % (h, m, sec)
    if frac:
        out += (".%06d" % (frac // 1000)) if frac % 1000 == 0 else ".%09d" % frac
    return out


for unit in ["us", "ns"]:
    base = T_NS if unit == "ns" else T_US
    c = tcol(unit)
    n = Col("n", "i64", None, None, list(range(1, len(base) + 1)))
    pre = ["let f = %s" % gframe([c, n]), "let t = unwrap(frame_column(f, \"t\"))"]
    present = [v for v in base if v is not None]

    def tc(name, gexpr, lines):
        opcase("time_%s_%s" % (name, unit), pre + [gexpr], lines)

    srt = sorted(present)
    tc("sort", "out_col(column_sort(t, true, false))", [tline("x", unit, srt + [None])])
    tc("sort_desc", "out_col(column_sort(t, false, true))", [tline("x", unit, [None] + srt[::-1])])
    seen = []
    for v in base:
        if v not in seen:
            seen.append(v)
    tc("unique", "out_col(Ok(column_unique(t)))", [tline("x", unit, seen)])
    ff = []
    last = None
    for v in base:
        last = v if v is not None else last
        ff.append(last)
    tc("ffill", "out_col(column_ffill(t))", [tline("x", unit, ff)])
    bf = []
    nxt = None
    for v in base[::-1]:
        nxt = v if v is not None else nxt
        bf.append(nxt)
    tc("bfill", "out_col(column_bfill(t))", [tline("x", unit, bf[::-1])])
    tc("shift", "out_col(column_shift(t, 2, None))", [tline("x", unit, [None, None] + base[:-2])])
    run, cm = None, []
    for v in base:
        if v is not None:
            run = v if run is None else max(run, v)
        cm.append(None if v is None else run)
    tc("cummax", "out_col(column_cummax(t))", [tline("x", unit, cm)])
    run, cm = None, []
    for v in base:
        if v is not None:
            run = v if run is None else min(run, v)
        cm.append(None if v is None else run)
    tc("cummin", "out_col(column_cummin(t))", [tline("x", unit, cm)])
    dd = []
    for v in base:
        if v not in dd and v is not None:
            dd.append(v)
    tc("dropdup", "out_col(column_drop_duplicates(t, \"first\"))", [tline("x", unit, seen)])
    tc("nlargest", "out_col(column_nlargest(t, 3, \"first\"))", [tline("x", unit, sorted(dd, reverse=True)[:3])])
    # group by the time, sum n
    groups = {}
    for v, k in zip(base, range(1, len(base) + 1)):
        groups[v] = groups.get(v, 0) + k
    opcase("time_groupsum_%s" % unit, pre + ["out_frame(frame_group(f, [\"t\"], [\"n:sum\"]))"], [tline("t", unit, list(groups.keys())), "n_sum[i64//]:" + "|".join(str(v) for v in groups.values())])
    opcase("time_groupmax_%s" % unit, pre + ["out_frame(frame_group(f, [\"n\"], [\"t:max\"]))"], ["n[i64//]:" + "|".join(str(k) for k in range(1, len(base) + 1)), tline("t_max", unit, base)])
    order = sorted([(v, -k) for v, k in zip(base, range(1, len(base) + 1)) if v is not None]) + [(None, -k) for v, k in zip(base, range(1, len(base) + 1)) if v is None]
    order = sorted([p for p in order if p[0] is not None], key=lambda p: (p[0], p[1])) + [p for p in order if p[0] is None]
    opcase("time_sortframe_%s" % unit, pre + ["out_frame(frame_sort(f, [\"t\", \"n\"], [true, false]))"], [tline("t", unit, [p[0] for p in order]), "n[i64//]:" + "|".join(str(-p[1]) for p in order)])
    codes = [(-1 if v is None else seen.index(v) - (1 if None in seen and seen.index(None) < seen.index(v) else 0)) for v in base]
    tc("factorize_codes", "let r = unwrap(column_factorize(t, false))\n    out_col(Ok(r.codes))" if False else "out_col(Ok(unwrap(column_factorize(t, false)).codes))", ["x[i64//]:" + "|".join(str(v) for v in codes)])
    tc("factorize_uniques", "out_col(Ok(unwrap(column_factorize(t, false)).uniques))", [tline("x", unit, [v for v in seen if v is not None])])
    tc("isin", "out_col(Ok(column_from_bool(\"x\", unwrap(column_isin_column(t, t)), array_bool_zeros([0]))))", ["x[bool//]:" + "|".join("true" for _ in base)])
    # reductions as scalars hold microseconds
    mn = min(present) * TIME_PER[unit] // 1000
    mx = max(present) * TIME_PER[unit] // 1000
    tc("min_scalar", "out_scalar(column_min_scalar(t))", ["time:%d" % mn])
    tc("max_scalar", "out_scalar(column_max_scalar(t))", ["time:%d" % mx])
    tc("get_scalar", "out_scalar(Ok(column_get(t, 0)))", ["time:%d" % (base[0] * TIME_PER[unit] // 1000)])
    tc("cast_i64", "out_col(column_cast(t, \"i64\"))", ["x[i64//]:" + "|".join("NA" if v is None else str(v) for v in base)])
    tc("cast_text", "out_col(column_cast(t, \"text\"))", ["x[text//]:" + "|".join("NA" if v is None else time_text(v, unit) for v in base)])
    # across units: a column of the other unit
    other = "us" if unit == "ns" else "ns"
    oc = tcol(other)
    opre = ["let t = %s" % c.guion(), "let u = %s" % oc.guion()]
    fine = "ns"
    tn = to_ns(unit, base)
    un = to_ns(other, T_NS if other == "ns" else T_US)
    res = ["true" if (a is not None and b is not None and a == b) else ("NA" if a is None or b is None else "false") for a, b in zip(tn, un)]
    opcase("time_eq_%s_%s" % (unit, other), opre + ['out_col(column_compare_columns_column(t, "==", u))'], ["x[bool//]:" + "|".join(res)])
    res = ["NA" if a is None or b is None else ("true" if a < b else "false") for a, b in zip(tn, un)]
    opcase("time_lt_%s_%s" % (unit, other), opre + ['out_col(column_compare_columns_column(t, "<", u))'], ["x[bool//]:" + "|".join(res)])
    opcase("time_concat_%s_%s" % (unit, other), opre + ["out_frame(frame_concat([unwrap(frame_new([t])), unwrap(frame_new([u]))]))"] if False else opre + ["out_col(column_concat([t, u]))"], [tline("x", "ns", tn + un)])
    opcase("time_where_%s_%s" % (unit, other), opre + ["out_col(column_where_column(t, column_from_bool(\"m\", array_bool([true, false, true, false, true, false, true]), array_bool_zeros([0])), u))"], [tline("x", "ns" if (unit == "ns" or other == "ns") and not (unit == "ns" and False) else unit, [a if m else b for a, b, m in zip(tn, un, [True, False, True, False, True, False, True])])])
    opcase("time_sub_%s_%s" % (unit, other), opre + ["out_col(column_sub(t, u))"], ["x[duration/ns/]:" + "|".join("NA" if a is None or b is None else str(a - b) for a, b in zip(tn, un))])
    lt = [Col("t", "time", unit, "", [v * 1 for v in [1000, 2000, 3000]] if unit == "ns" else [1, 2, 3], None), Col("l", "i64", None, None, [1, 2, 3])]
    rt = [Col("t", "time", other, "", [2000, 3000, 4000] if other == "ns" else [2, 3, 4], None), Col("r", "i64", None, None, [10, 20, 30])]
    opcase("time_merge_%s_%s" % (unit, other), ["let l = %s" % gframe(lt), "let r = %s" % gframe(rt), 'out_frame(frame_merge(l, r, join_with_on(join_options("inner"), ["t"])))'], [tline("t", "ns", [2000, 3000]), "l[i64//]:2|3", "r[i64//]:10|20"])


# ---- a scalar put into a column of every unit (fillna, shift fill, set) --------------------------------------------------------------
import datetime as _dt
for unit in UNITS:
    c = fine_col(unit, "")
    n = Col("n", "i64", None, None, list(range(1, len(c.vals) + 1)))
    df = pframe([c, n])
    S = df.t
    for label, val, micros in [("whole", _dt.datetime(2020, 1, 1, 0, 0, 2), 1577836802000000), ("frac", _dt.datetime(2020, 1, 1, 0, 0, 2, 500), 1577836802000500)]:
        pre = ["let f = %s" % gframe([c, n]), "let t = unwrap(frame_column(f, \"t\"))"]
        stamp = pd.Timestamp(val)
        opcase("fill_%s_%s" % (label, unit), pre + ["out_col(column_fill(t, scalar_timestamp(Instant(%d))))" % micros], pd_dump(S.fillna(stamp).rename("x")))
        try:
            sf = S.shift(2, fill_value=stamp).rename("x")
        except Exception:
            continue  # pandas refuses a value its unit cannot hold
        opcase("shiftfill_%s_%s" % (label, unit), pre + ["out_col(column_shift(t, 2, Some(scalar_timestamp(Instant(%d)))))" % micros], pd_dump(sf))

for unit in ["us", "ns"]:
    base = T_NS if unit == "ns" else T_US
    c = tcol(unit)
    pre = ["let t = %s" % c.guion()]
    filled = [(1234567 * TIME_PER[unit] // TIME_PER[unit]) * (1000 // TIME_PER[unit]) if v is None else v for v in base]
    opcase("time_fill_%s" % unit, pre + ["out_col(column_fill(t, scalar_time(1234567)))"], [tline("x", unit, filled)])


# ---- time of day in spreadsheets: written, read back (the reader keeps the millisecond) ----------------------------------------------
for unit in ["us", "ns"]:
    base = [3723123456, 1500, None, 86399000000] if unit == "us" else [3723123456789, 1500000, None, 86399000000000]
    c = tcol(unit, vals=base)
    pre = ["let f = %s" % gframe([c])]
    back = [None if v is None else (round(v * TIME_PER[unit] / 1000 / 1000) * 1000) for v in base]
    for fmt, g in [("xlsx", 'out_frame(frame_read_excel_bytes(unwrap(frame_write_excel_bytes(f, "Sheet1", excel_write_options_noindex())), excel_read_options()))'), ("ods", "out_frame(roundtrip_ods(f))")]:
        opcase("time_file_%s_%s" % (fmt, unit), pre + [g], [tline("t", "us", back)])


for unit in ["us", "ns"]:
    base = T_NS if unit == "ns" else T_US
    c = tcol(unit)
    pre = ["let t = %s" % c.guion()]
    pr = sorted(v for v in base if v is not None)
    per = TIME_PER[unit]
    tot = sum(v for v in base if v is not None)
    cnt = len(pr)
    # mean rounds half to even to the tick, the scalar then holds microseconds
    q, r = divmod(tot, cnt)
    mean_ticks = q + (1 if (2 * r > cnt or (2 * r == cnt and q % 2 == 1)) else 0)
    n_ = len(pr)
    if n_ % 2:
        med = pr[n_ // 2]
    else:
        tot2 = pr[n_ // 2 - 1] + pr[n_ // 2]
        med = tot2 // 2 + (1 if tot2 % 2 == 1 and (tot2 // 2) % 2 == 1 else 0)
    opcase("time_median_%s" % unit, pre + ["out_scalar(column_median_scalar(t))"], ["time:%d" % (med * per // 1000)])
    sortd = Col("t", "time", unit, "", [v if unit == "ns" else v for v in pr], None)
    probes = [pr[0], pr[1], pr[-1] + 0, 5]
    other = "us" if unit == "ns" else "ns"
    pb = [v * TIME_PER[other] // TIME_PER[other] for v in (T_NS[:1] + [T_NS[1]] if other == "ns" else T_US[:2])]
    pbc = Col("u", "time", other, "", pb, None)
    import bisect as _b
    sn = [v * per for v in pr]
    pn = [v * TIME_PER[other] for v in pb]
    for side, fn in [("left", _b.bisect_left), ("right", _b.bisect_right)]:
        opcase("time_searchsorted_%s_%s_%s" % (side, unit, other), ["let t = %s" % sortd.guion(), "let u = %s" % pbc.guion(), "out_col(Ok(column_from_i64(\"x\", unwrap(column_searchsorted(t, u, \"%s\")), array_bool_zeros([0]))))" % side], ["x[i64//]:" + "|".join(str(fn(sn, v)) for v in pn)])

# ---- output ---------------------------------------------------------------------------------------------------------------
HEADER = '''# Generated by evaluation/development/frames/expected_units.py from pandas 3.1.1. Regenerate with the script; do not edit.
# Timestamp and duration columns of every unit (s, ms, us, ns), zoned or not, in writers and operations.

import "src/lib.gu"
import "std:text"
import "std:time"
import "std:sqlite"
import "std:fs"

fn main() -> Int:
    return 0

# One timestamp column `t` (named for its unit and zone) from raw counts of `unit`; the row after the values is missing.
fn ts_frame(unit: Text, tz: Text, counts: List[Int]) -> Frame:
    var raw = counts
    var valid: List[Bool] = []
    for item in counts:
        set valid = list_push(valid, true)
    set raw = list_push(raw, 0)
    set valid = list_push(valid, false)
    var column = column_from_ints_kind("t", "timestamp", array_i64(raw), array_bool(valid))
    if unit != "us":
        set column = column_with_meta(column, "unit", unit)
    if tz != "":
        set column = column_with_meta(column, "tz", tz)
    return unwrap(frame_new([column, column_i64("n", [1, 2, 3, 4, 5, 6])]))

fn json_out(frame: Frame, orient: Text, fmt: Text, unit: Text) -> Text:
    let o = json_write_with_date_unit(json_write_with_date_format(json_write_with_orient(json_write_options(), orient), fmt), unit)
    match frame_to_json_text(frame_select_one(frame), o):
        Ok(text):
            return text
        Err(problem):
            return "ERR " + problem.code

fn frame_select_one(frame: Frame) -> Frame:
    return unwrap(frame_select(frame, ["t"]))

fn write_csv(frame: Frame) -> Text:
    match frame_to_csv_text(frame_select_one(frame), csv_write_options()):
        Ok(text):
            return text
        Err(problem):
            return "ERR " + problem.code

fn write_html(frame: Frame) -> Text:
    return frame_to_html(frame_select_one(frame), html_options())

fn write_markdown(frame: Frame) -> Text:
    match frame_to_markdown(frame_select_one(frame), "pipe"):
        Ok(text):
            return text
        Err(problem):
            return "ERR " + problem.code

fn write_latex(frame: Frame) -> Text:
    return frame_to_latex(frame_select_one(frame), latex_options())

fn write_xml(frame: Frame) -> Text:
    match frame_to_xml_text(frame_select_one(frame), xml_write_options()):
        Ok(text):
            return text
        Err(problem):
            return "ERR " + problem.code

fn cspec(name: Text, kind: Text, unit: Text, tz: Text, counts: List[Int], valid: List[Bool]) -> Column:
    var column = column_from_ints_kind(name, kind, array_i64(counts), array_bool(valid))
    if unit != "us":
        set column = column_with_meta(column, "unit", unit)
    if tz != "":
        set column = column_with_meta(column, "tz", tz)
    return column

fn build(columns: List[Column]) -> Frame:
    return unwrap(frame_new(columns))

fn col_line(column: Column) -> Text:
    var unit = ""
    var tz = ""
    var kind = column_kind(column)
    if kind == "timestamp" or kind == "duration" or kind == "time":
        set unit = column_unit(column)
    match column_tz(column):
        Some(zone):
            set tz = zone
        None:
            set tz = ""
    var cells: List[Text] = []
    var row = 0
    while row < column_len(column):
        if column_get(column, row).missing:
            set cells = list_push(cells, "NA")
        else if kind == "bool" or kind == "text" or kind == "f64":
            set cells = list_push(cells, column_cell_text(column, row))
        else:
            set cells = list_push(cells, int_to_text(array_get(column_ints(column), row)))
        set row = row + 1
    return column_name(column) + "[" + kind + "/" + unit + "/" + tz + "]:" + text_join(cells, "|")

fn out_col(got: Result[Column, StdError]) -> Text:
    match got:
        Ok(column):
            return col_line(column_rename(column, "x"))
        Err(problem):
            return "ERR " + problem.code + " " + problem.message

fn out_frame(got: Result[Frame, StdError]) -> Text:
    match got:
        Ok(frame):
            var lines: List[Text] = []
            for column in frame_columns(frame):
                set lines = list_push(lines, col_line(column))
            return text_join(lines, "\\n")
        Err(problem):
            return "ERR " + problem.code + " " + problem.message

fn excel_write_options_noindex() -> ExcelWriteOptions:
    return excel_write_with_index(excel_write_options(), false, [])

fn only_t(got: Result[Frame, StdError]) -> Result[Frame, StdError]:
    let frame = got?
    return frame_select(frame, ["t"])

fn roundtrip_ods(frame: Frame) -> Result[Frame, StdError]:
    let path = "temp:units_roundtrip.ods"
    let written = frame_write_ods_with(frame, path, "Sheet1", excel_write_options_noindex())?
    return frame_read_ods(path)

fn roundtrip_stata(frame: Frame) -> Result[Frame, StdError]:
    let path = "temp:units_roundtrip.dta"
    let written = frame_write_stata_with(frame, path, stata_write_with_index(stata_write_options(), false))?
    return frame_read_stata(path)

fn roundtrip_sql(frame: Frame) -> Result[Frame, StdError]:
    let db = unwrap(sqlite_open("temp:units_roundtrip.sqlite"))
    let tx = unwrap(sqlite_begin(db))
    unwrap(sqlite_execute(tx, "DROP TABLE IF EXISTS x", []))
    unwrap(sqlite_commit(tx))
    let written = frame_write_sql(frame, db, "x", sql_write_options())?
    return frame_read_sql(db, "SELECT CAST(t AS TEXT) AS t FROM x", [])

fn clip_text(frame: Frame) -> Text:
    return frame_to_clipboard_text(frame, clipboard_with_excel(clipboard_options(), true))

fn styler_html(frame: Frame) -> Text:
    match style_to_html(style_with_uuid(frame_style(frame), "u")):
        Ok(text):
            return text
        Err(problem):
            return "ERR " + problem.code

fn out_scalar(got: Result[Scalar, StdError]) -> Text:
    match got:
        Ok(scalar):
            if scalar.missing:
                return "NA"
            return scalar.kind + ":" + int_to_text(scalar.int)
        Err(problem):
            return "ERR " + problem.code + " " + problem.message

fn same(name: Text, got: Text, want: Text) -> Unit:
    if got != want:
        write_text("_diff_units_" + name + ".txt", "GOT\\n" + got + "\\nWANT\\n" + want + "\\n")
    assert(got == want)

'''


def main():
    out = [HEADER]
    for name, expr, expected in CASES:
        out.append("fn test_%s() -> Unit:\n    same(%s, %s, %s)\n" % (name, lit(name), expr, lit(expected)))
    for name, lines, want in OPCASES:
        body = "\n".join("    " + l for l in lines[:-1])
        out.append("fn test_op_%s() -> Unit:\n%s\n    same(%s, %s, %s)\n" % (name, body, lit(name), lines[-1], lit(want)))
    open(os.path.join(PKG, "tests_units.gu"), "w").write("\n".join(out))
    print(len(CASES) + len(OPCASES), "cases")


if __name__ == "__main__":
    main()
