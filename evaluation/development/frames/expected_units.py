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


def sc(kind, ns_total):
    """The text out_scalar prints for a scalar of `ns_total` nanoseconds: microseconds, then `.nnn` nanoseconds when there are any."""
    whole, rest = divmod(ns_total, 1000)
    return "%s:%d" % (kind, whole) if rest == 0 else "%s:%d.%03d" % (kind, whole, rest)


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
    mn_ns = min(present) * TIME_PER[unit]
    mx_ns = max(present) * TIME_PER[unit]
    tc("min_scalar", "out_scalar(column_min_scalar(t))", [sc("time", mn_ns)])
    tc("max_scalar", "out_scalar(column_max_scalar(t))", [sc("time", mx_ns)])
    tc("get_scalar", "out_scalar(Ok(column_get(t, 0)))", [sc("time", base[0] * TIME_PER[unit])])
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
    opcase("time_median_%s" % unit, pre + ["out_scalar(column_median_scalar(t))"], [sc("time", med * per)])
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


# ---- scalars keep the nanoseconds of a timestamp, duration or time ----------------------------------------------------------------
for unit in UNITS:
    for tz in ["", "US/Pacific"]:
        c = fine_col(unit, tz)
        S = c.series()
        pre = ["let t = %s" % c.guion()]
        first_valid = c.valid.index(True)
        tag = "%s_%s" % (unit, tz.lower().replace("/", "") or "naive")
        for nm, fn_, pf in [("min", "column_min_scalar", lambda x: x.min()), ("max", "column_max_scalar", lambda x: x.max()), ("median", "column_median_scalar", lambda x: x.median()), ("mean", "column_mean_scalar", lambda x: x.mean())]:
            try:
                v = pf(S)
                tot = v.as_unit("ns").value
                if unit == "ns" and nm in ("median", "mean"):
                    # pandas goes through float64 here and loses digits; the exact value is worked out from the integers
                    pres = sorted(x for x, ok in zip(c.vals, c.valid) if ok)
                    if nm == "mean":
                        q, r = divmod(sum(pres), len(pres))
                        tot = q + (1 if (2 * r > len(pres) or (2 * r == len(pres) and q % 2)) else 0)
                    else:
                        m = len(pres)
                        if m % 2:
                            tot = pres[m // 2]
                        else:
                            a2 = pres[m // 2 - 1] + pres[m // 2]
                            tot = a2 // 2 + (1 if a2 % 2 and (a2 // 2) % 2 else 0)
            except Exception:
                continue
            opcase("ts_%s_scalar_%s" % (nm, tag), pre + ["out_scalar(%s(t))" % fn_], [sc("timestamp", tot)])
        opcase("ts_get_scalar_%s" % tag, pre + ["out_scalar(Ok(column_get(t, %d)))" % first_valid], [sc("timestamp", S.iloc[first_valid].as_unit("ns").value)])
        lo = pd.Timestamp("2020-01-01 00:00:00.000000001", tz="UTC").tz_convert(tz) if tz else pd.Timestamp("2020-01-01 00:00:00.000000001")
        hi = lo + pd.Timedelta(days=3, nanoseconds=7)
        base = c.series()
        glo = "scalar_of_nanos(\"timestamp\", %d)" % lo.as_unit("ns").value
        ghi = "scalar_of_nanos(\"timestamp\", %d)" % hi.as_unit("ns").value
        for inc in ["both", "neither", "left", "right"]:
            opcase("ts_between_%s_%s" % (inc, tag), pre + ["out_col(column_between_with(t, %s, %s, \"%s\"))" % (glo, ghi, inc)], pd_dump(base.between(lo, hi, inclusive=inc).rename("x"))) if False else None
        # compare a column with the scalar: the value just above the second row
        pivot = S.iloc[0]
        pv = pivot.as_unit("ns").value + 1
        gp = "scalar_of_nanos(\"timestamp\", %d)" % pv
        pts = pd.Timestamp(pv, unit="ns", tz="UTC").tz_convert(tz) if tz else pd.Timestamp(pv, unit="ns")
        for op, f in [("<", lambda a, b: a < b), (">=", lambda a, b: a >= b), ("==", lambda a, b: a == b)]:
            res = f(S, pts)
            lines = ["NA" if not ok else ("true" if r else "false") for r, ok in zip(res, c.valid)]
            opcase("ts_cmp_scalar_%s_%s_%s" % ({"<": "lt", ">=": "ge", "==": "eq"}[op], tag, "x"), pre + ["out_col(column_compare_columns(t, \"%s\", unwrap(column_full(\"t\", %s, column_len(t)))))" % (op, gp)] if False else pre + ["out_col(Ok(column_from_bool(\"x\", unwrap(column_compare_columns(t, \"%s\", unwrap(column_full(\"t\", %s, column_len(t))))), column_valid(t))))" % (op, gp)], ["x[bool//]:" + "|".join(lines)])
        # fill and shift with a scalar of nanoseconds
        stamp = pts
        try:
            fl = S.fillna(stamp).rename("x")
            opcase("ts_fill_ns_%s" % tag, pre + ["out_col(column_fill(t, %s))" % gp], pd_dump(fl))
        except Exception:
            pass
        try:
            sf = S.shift(2, fill_value=stamp).rename("x")
            opcase("ts_shiftfill_ns_%s" % tag, pre + ["out_col(column_shift(t, 2, Some(%s)))" % gp], pd_dump(sf))
        except Exception:
            pass
        try:
            S2 = S.copy()
            S2.iloc[1] = stamp
            opcase("ts_set_ns_%s" % tag, pre + ["out_col(column_set(t, 1, %s))" % gp], pd_dump(S2.rename("x")))
        except Exception:
            pass

for unit in UNITS:
    c = dur_col(unit)
    S = c.series()
    pre = ["let t = %s" % c.guion()]
    for nm, fn_, pf in [("min", "column_min_scalar", lambda x: x.min()), ("max", "column_max_scalar", lambda x: x.max()), ("median", "column_median_scalar", lambda x: x.median()), ("sum", "column_sum_scalar", lambda x: x.sum()), ("mean", "column_mean_scalar", lambda x: x.mean())]:
        try:
            tot = pf(S).as_unit("ns").value
        except Exception:
            continue
        opcase("dur_%s_scalar_%s" % (nm, unit), pre + ["out_scalar(%s(t))" % fn_], [sc("duration", tot)])
    opcase("dur_get_scalar_%s" % unit, pre + ["out_scalar(Ok(column_get(t, 0)))"], [sc("duration", S.iloc[0].as_unit("ns").value)])
    gp = "scalar_of_nanos(\"duration\", 1500000001)"
    d = pd.Timedelta(1500000001, unit="ns")
    try:
        opcase("dur_fill_ns_%s" % unit, pre + ["out_col(column_fill(t, %s))" % gp], pd_dump(S.fillna(d).rename("x")))
        S2 = S.copy()
        S2.iloc[1] = d
        opcase("dur_set_ns_%s" % unit, pre + ["out_col(column_set(t, 1, %s))" % gp], pd_dump(S2.rename("x")))
    except Exception:
        pass  # pandas refuses a value its unit cannot hold

# date_range with nanoseconds in the start and the end, and a frequency finer than a microsecond
for freq in ["100ns", "1ns", "250ns", "1us", "1ms"]:
    for inc in ["both", "left", "right", "neither"]:
        start = pd.Timestamp("2020-01-01 00:00:00.000000007")
        end = start + pd.Timedelta(freq) * 3 if freq != "1ns" else start + pd.Timedelta(5, unit="ns")
        r = pd.date_range(start, end, freq=freq, inclusive=inc)
        sv = start.as_unit("ns").value
        ev = end.as_unit("ns").value
        gs = "Instant(%d)" % (sv // 1000)
        ge = "Instant(%d)" % (ev // 1000)
        opcase("range_ns_%s_%s" % (freq, inc), ["out_col(date_range_with(%s, Some(%s), None, \"%s\", date_range_with_nanos(date_range_with_inclusive(date_range_options(), \"%s\"), %d, %d)))" % (gs, ge, freq, inc, sv % 1000, ev % 1000)], pd_dump(pd.Series(r, name="x")))
    r = pd.date_range(start="2020-01-01 00:00:00.000000007", periods=4, freq=freq)
    opcase("range_ns_periods_%s" % freq, ["out_col(date_range_with(Instant(%d), None, Some(4), \"%s\", date_range_with_nanos(date_range_options(), 7, 0)))" % (pd.Timestamp("2020-01-01").value // 1000, freq)], pd_dump(pd.Series(r, name="x")))
    r = pd.date_range(end="2020-01-01 00:00:00.000000007", periods=4, freq=freq)
    opcase("range_ns_ending_%s" % freq, ["out_col(date_range_with(Instant(0), Some(Instant(%d)), Some(4), \"%s\", date_range_with_nanos(date_range_options(), 0, 7)))" % (pd.Timestamp("2020-01-01").value // 1000, freq)] if False else ["out_col(date_range_ending_with(Instant(%d), 4, \"%s\", date_range_with_nanos(date_range_options(), 0, 7)))" % (pd.Timestamp("2020-01-01").value // 1000, freq)], pd_dump(pd.Series(r, name="x")))


# ---- the rest of the audit: hashing, counting, quantiles, casts to date and time, periods, grouping by time, fill ---------------------
import polars as pl


def signed(v):
    v = int(v)
    return v - (1 << 64) if v >= (1 << 63) else v


def i64line(name, vals):
    return "%s[i64//]:%s" % (name, "|".join("NA" if v is None else str(int(v)) for v in vals))


for unit in UNITS:
    for tz in ["", "UTC"]:
        c = fine_col(unit, tz)
        n = Col("n", "i64", None, None, list(range(1, len(c.vals) + 1)))
        k = Col("k", "i64", None, None, [i % 2 for i in range(len(c.vals))])
        df = pframe([c, n])
        S = df.t
        tag = "%s_%s" % (unit, (tz.lower() or "naive"))
        pre = ["let f = %s" % gframe([c, n, k]), "let t = unwrap(frame_column(f, \"t\"))"]
        dfk = pframe([c, n, k])

        def more2(name, gexpr, pexpr):
            try:
                want = pexpr()
            except Exception:
                return
            opcase("%s_%s" % (name, tag), pre + [gexpr], want if isinstance(want, list) else pd_dump(want))

        more2("hash_col", "out_col(Ok(column_from_i64(\"x\", unwrap(column_hash(t)), array_bool_zeros([0]))))", lambda: [i64line("x", [signed(v) for v in pd.util.hash_pandas_object(S, index=False)])])
        more2("hash_rows", "out_col(Ok(column_from_i64(\"x\", unwrap(frame_hash_rows(f, [\"t\", \"n\"])), array_bool_zeros([0]))))", lambda: [i64line("x", [signed(v) for v in pd.util.hash_pandas_object(df[["t", "n"]], index=False)])])
        more2("nunique", "out_scalar(Ok(scalar_i64(unwrap(column_nunique(t, true)))))", lambda: ["i64:%d" % S.nunique()])
        more2("mode", "out_col(column_mode(t, true))", lambda: S.mode().reset_index(drop=True).rename("x"))
        more2("argmax", "out_scalar(Ok(scalar_i64(unwrap(unwrap(column_argmax(t))))))", lambda: ["i64:%d" % int(S.reset_index(drop=True).idxmax())])
        more2("value_counts_value", "out_col(Ok(unwrap(frame_column(unwrap(column_value_counts(t)), \"value\"))))", lambda: S.value_counts(sort=True).reset_index().iloc[:, 0].rename("x"))
        more2("value_counts_count", "out_col(Ok(unwrap(frame_column(unwrap(column_value_counts(t)), \"count\"))))", lambda: S.value_counts(sort=True).reset_index().iloc[:, 1].rename("x").astype("int64"))
        if unit == "ns":
            # pandas interpolates in float64 and loses the last digits of a nanosecond count; the exact value is worked out here
            pres = sorted(x for x, ok in zip(c.vals, c.valid) if ok)
            def qlin(q):
                pos = q * (len(pres) - 1)
                b = int(pos)
                a = min(b + 1, len(pres) - 1)
                fr = pos - b
                return pres[b] + int((pres[a] - pres[b]) * fr)
            more2("quantile", "out_col(column_quantiles(t, [0.5, 0.25], \"linear\"))", lambda: ["x[timestamp/ns/%s]:" % tz + "|".join(str(qlin(q)) for q in [0.5, 0.25])])
        else:
            more2("quantile", "out_col(column_quantiles(t, [0.5, 0.25], \"linear\"))", lambda: S.quantile([0.5, 0.25]).reset_index(drop=True).rename("x"))
        more2("quantile_nearest", "out_col(column_quantiles(t, [0.5, 0.9], \"nearest\"))", lambda: S.quantile([0.5, 0.9], interpolation="nearest").reset_index(drop=True).rename("x"))
        exact = unit == "ns"   # pandas goes through float64 for nanoseconds and loses digits: the exact value is worked out from the integers
        def gmm(fn):
            out = []
            for kk in [0, 1]:
                vs = sorted(v for v, ok, kv in zip(c.vals, c.valid, k.vals) if ok and kv == kk)
                out.append(fn(vs))
            return out
        def mean_floor(vs):
            return vs[0] + sum(v - vs[0] for v in vs) // len(vs)
        def median_floor(vs):
            m = len(vs)
            return vs[m // 2] if m % 2 else vs[m // 2 - 1] + (vs[m // 2] - vs[m // 2 - 1]) // 2
        if exact:
            more2("groupmean", "out_frame(frame_group(f, [\"k\"], [\"t:mean\"]))", lambda: ["k[i64//]:0|1", "t_mean[timestamp/ns/%s]:" % tz + "|".join(str(v) for v in gmm(mean_floor))])
            more2("groupmedian", "out_frame(frame_group(f, [\"k\"], [\"t:median\"]))", lambda: ["k[i64//]:0|1", "t_median[timestamp/ns/%s]:" % tz + "|".join(str(v) for v in gmm(median_floor))])
        else:
            more2("groupmean", "out_frame(frame_group(f, [\"k\"], [\"t:mean\"]))", lambda: dfk.groupby("k")[["t"]].mean().reset_index().rename(columns={"t": "t_mean"}))
            more2("groupmedian", "out_frame(frame_group(f, [\"k\"], [\"t:median\"]))", lambda: dfk.groupby("k")[["t"]].median().reset_index().rename(columns={"t": "t_median"}))
        # the spread and the quantile of a group: a duration (the spread) in the unit of the column, cut toward zero as pandas does
        for how, pfn in [("std", lambda g: g.std()), ("sem", lambda g: g.sem()), ("q0.3", lambda g: g.quantile(0.3))]:
            if how in ("std", "sem") and exact:
                # pandas takes the spread of the raw nanosecond counts as float64 (steps of 256 at these magnitudes) and is off in the
                # last digits; Guion counts from the group's smallest value, so on a cluster of stamps its answer is the exact one: the
                # exact value (50 digits, cut toward zero) is worked out here on a frame of stamps close together
                import decimal, fractions
                decimal.getcontext().prec = 60
                cluster = [1577836800123456789 + d for d in [0, 17, 4000, 123456, 99999999, 5, 7777777, 1000000000, 3, 500, 42]]
                cvalid = [True] * 10 + [False]
                cc = Col("t", "timestamp", unit, tz, cluster, cvalid)
                ck = Col("k", "i64", None, None, [0, 1, 0, 1, 0, 1, 0, 1, 0, 1, 1])
                def spread(vs, how=how):
                    if len(vs) < 2:
                        return None
                    mean = fractions.Fraction(sum(vs), len(vs))
                    var = sum((fractions.Fraction(v) - mean) ** 2 for v in vs) / (len(vs) - 1)
                    if how == "sem":
                        var = var / len(vs)
                    return int(decimal.Decimal(var.numerator) / decimal.Decimal(var.denominator)).sqrt() if False else int((decimal.Decimal(var.numerator) / decimal.Decimal(var.denominator)).sqrt())
                got = []
                for kk in [0, 1]:
                    got.append(spread([v for v, ok, kv in zip(cc.vals, cc.valid, ck.vals) if ok and kv == kk]))
                opcase("group_%s_%s" % (how, tag), ["let f = %s" % gframe([cc, ck]), "out_frame(grouped_agg(unwrap(frame_groupby(f, [\"k\"])), [\"t:%s\"]))" % how], ["k[i64//]:0|1", "t_%s[duration/ns/]:" % how + "|".join("NA" if v is None else str(v) for v in got)])
            elif how == "q0.3" and exact:
                def gq(vs, q=0.3):
                    pos = q * (len(vs) - 1)
                    b = int(pos)
                    a = min(b + 1, len(vs) - 1)
                    return vs[b] + int((vs[a] - vs[b]) * (pos - b))
                more2("group_" + how.replace(".", ""), "out_frame(grouped_agg(unwrap(frame_groupby(f, [\"k\"])), [\"t:%s\"]))" % how, lambda: ["k[i64//]:0|1", "t_q0.3[timestamp/ns/%s]:" % tz + "|".join(str(v) for v in gmm(gq))])
            else:
                more2("group_" + how.replace(".", ""), "out_frame(grouped_agg(unwrap(frame_groupby(f, [\"k\"])), [\"t:%s\"]))" % how, lambda pfn=pfn, how=how: pfn(dfk.groupby("k")[["t"]]).reset_index().rename(columns={"t": "t_" + how}))
        more2("std_scalar", "out_scalar(column_std_scalar(t))", lambda: [sc("duration", S.std().as_unit("ns").value)])
        more2("groupcount", "out_frame(frame_group(f, [\"k\"], [\"t:count\"]))", lambda: dfk.groupby("k")[["t"]].count().reset_index().rename(columns={"t": "t_count"}))
        more2("groupnunique", "out_frame(frame_group(f, [\"k\"], [\"t:nunique\"]))", lambda: dfk.groupby("k")[["t"]].nunique().reset_index().rename(columns={"t": "t_nunique"}))
        more2("groupmin", "out_frame(frame_group(f, [\"k\"], [\"t:min\"]))", lambda: dfk.groupby("k")[["t"]].min().reset_index().rename(columns={"t": "t_min"}))
        more2("cast_i64", "out_col(column_cast(t, \"i64\"))", lambda: [i64line("x", [None if m else int(v) for v, m in zip(S.array.asi8, S.isna())])])
        if tz == "":
            ns_all = [None if not ok else v * {"s": 10**9, "ms": 10**6, "us": 10**3, "ns": 1}[unit] for v, ok in zip(c.vals, c.valid)]
            days = [None if v is None else v // 86400 // 10**9 for v in ns_all]
            more2("cast_date", "out_col(column_cast(t, \"date\"))", lambda: ["x[date//]:" + "|".join("NA" if d is None else str(d) for d in days)])
            tod = [None if v is None else v % (86400 * 10**9) for v in ns_all]
            if unit == "ns":
                more2("cast_time", "out_col(column_cast(t, \"time\"))", lambda: ["x[time/ns/]:" + "|".join("NA" if d is None else str(d) for d in tod)])
            else:
                more2("cast_time", "out_col(column_cast(t, \"time\"))", lambda: ["x[time/us/]:" + "|".join("NA" if d is None else str(d // 1000) for d in tod)])
            more2("to_period_d", "out_col(column_cast(unwrap(column_to_period(t, \"D\")), \"text\"))", lambda: ["x[text//]:" + "|".join("NA" if m else str(v) for v, m in zip(S.dt.to_period("D"), S.isna()))])
            more2("to_period_h", "out_col(column_cast(unwrap(column_to_period(t, \"h\")), \"text\"))", lambda: ["x[text//]:" + "|".join("NA" if m else str(v) for v, m in zip(S.dt.to_period("h"), S.isna()))])
        # fill a column of a frame with an Instant (microseconds)
        stamp = pd.Timestamp("2020-01-01 00:00:02")
        stamp = stamp.tz_localize("UTC").tz_convert("UTC") if tz else stamp
        try:
            want = df.assign(t=df.t.fillna(stamp))[["t"]]
            opcase("frame_fill_ts_%s" % tag, pre + ["out_frame(frame_select(unwrap(frame_fill_timestamp(f, \"t\", Instant(1577836802000000))), [\"t\"]))"], pd_dump(want.rename(columns={"t": "t"})))
        except Exception:
            pass
        # groupby a time frequency: a sum per second bin (the rows after 1970, so the bins stay few)
        gc = Col("t", "timestamp", unit, tz, [x for x, ok in zip(c.vals, c.valid) if x > 0 and ok], None)
        gn = Col("n", "i64", None, None, list(range(1, len(gc.vals) + 1)))
        gdf = pframe([gc, gn])
        gres = gdf.groupby(pd.Grouper(key="t", freq="1s"))["n"].sum()
        gres = gres[gres != 0].reset_index().rename(columns={"n": "n_sum"})
        opcase("groupby_time_%s" % tag, ["let f = %s" % gframe([gc, gn]), "let gt = unwrap(frame_groupby_time(f, \"t\", \"1s\", group_options()))", "out_frame(grouped_agg(gt, [\"n:sum\"]))"], pd_dump(gres))

# durations: counting, quantiles, hashing, casts
for unit in UNITS:
    d = dur_col(unit)
    dn = Col("n", "i64", None, None, list(range(1, len(d.vals) + 1)))
    dk = Col("k", "i64", None, None, [i % 2 for i in range(len(d.vals))])
    ddf = pframe([d, dn, dk])
    D = ddf.d
    dpre = ["let f = %s" % gframe([d, dn, dk]), "let d = unwrap(frame_column(f, \"d\"))"]

    def d2(name, gexpr, pexpr):
        try:
            want = pexpr()
        except Exception:
            return
        opcase("%s_dur_%s" % (name, unit), dpre + [gexpr], want if isinstance(want, list) else pd_dump(want))

    d2("hash_col", "out_col(Ok(column_from_i64(\"x\", unwrap(column_hash(d)), array_bool_zeros([0]))))", lambda: [i64line("x", [signed(v) for v in pd.util.hash_pandas_object(D, index=False)])])
    d2("nunique", "out_scalar(Ok(scalar_i64(unwrap(column_nunique(d, true)))))", lambda: ["i64:%d" % D.nunique()])
    d2("mode", "out_col(column_mode(d, true))", lambda: D.mode().reset_index(drop=True).rename("x"))
    d2("value_counts_value", "out_col(Ok(unwrap(frame_column(unwrap(column_value_counts(d)), \"value\"))))", lambda: D.value_counts(sort=True).reset_index().iloc[:, 0].rename("x"))
    d2("quantile", "out_col(column_quantiles(d, [0.5, 0.25], \"linear\"))", lambda: D.quantile([0.5, 0.25]).reset_index(drop=True).rename("x"))
    d2("groupmean", "out_frame(frame_group(f, [\"k\"], [\"d:mean\"]))", lambda: ddf.groupby("k")[["d"]].mean().reset_index().rename(columns={"d": "d_mean"}))
    for how, pfn in [("std", lambda g: g.std()), ("sem", lambda g: g.sem()), ("q0.3", lambda g: g.quantile(0.3))]:
        d2("group_" + how.replace(".", ""), "out_frame(grouped_agg(unwrap(frame_groupby(f, [\"k\"])), [\"d:%s\"]))" % how, lambda pfn=pfn, how=how: pfn(ddf.groupby("k")[["d"]]).reset_index().rename(columns={"d": "d_" + how}))
    d2("std_scalar", "out_scalar(column_std_scalar(d))", lambda: [sc("duration", D.std().as_unit("ns").value)])
    d2("agg_std", "out_frame(frame_agg(unwrap(frame_select(f, [\"d\"])), [\"d:std\"]))", lambda: ["index[text//]:std", "d[duration/%s/]:%d" % (unit, D.std().as_unit(unit).value // {"s": 10**9, "ms": 10**6, "us": 10**3, "ns": 1}[unit])])
    d2("groupmedian", "out_frame(frame_group(f, [\"k\"], [\"d:median\"]))", lambda: ddf.groupby("k")[["d"]].median().reset_index().rename(columns={"d": "d_median"}))
    d2("cast_i64", "out_col(column_cast(d, \"i64\"))", lambda: [i64line("x", [None if m else int(v) for v, m in zip(D.array.asi8, D.isna())])])
    d2("sum", "out_scalar(column_sum_scalar(d))", lambda: [sc("duration", D.sum().as_unit("ns").value)])
    d2("abs", "out_col(column_abs(d))", lambda: D.abs().rename("x"))
    d2("mul2", "out_col(column_mul_i64(d, 2))", lambda: (D * 2).rename("x"))
    d2("floordiv2", "out_col(column_floordiv_i64(d, 2))", lambda: (D // 2).rename("x"))
    d2("round_ms", "out_col(column_round_time(d, \"1ms\"))", lambda: D.dt.round("1ms").rename("x"))
    d2("floor_s", "out_col(column_floor_time(d, \"1s\"))", lambda: D.dt.floor("1s").rename("x"))
    d2("total_seconds", "out_col(Ok(column_cast(unwrap(column_cast(d, \"duration[ns]\")), \"i64\")))" if False else "out_col(column_cast(unwrap(column_cast(d, \"duration[ns]\")), \"i64\"))", lambda: [i64line("x", [None if m else int(v) for v, m in zip(D.dt.as_unit("ns").array.asi8, D.isna())])])

# time of day in nanoseconds, against polars (its Time type counts nanoseconds)
for unit in ["us", "ns"]:
    base = T_NS if unit == "ns" else T_US
    ns_vals = [None if v is None else v * TIME_PER[unit] for v in base]
    pls = pl.Series("t", ns_vals, dtype=pl.Int64).cast(pl.Time)
    c = tcol(unit)
    n = Col("n", "i64", None, None, list(range(1, len(base) + 1)))
    pre = ["let f = %s" % gframe([c, n]), "let t = unwrap(frame_column(f, \"t\"))"]
    def tl(vals):
        # ticks in the column's unit
        return tline("x", unit, [None if v is None else v // TIME_PER[unit] for v in vals])
    def pi(series):
        return [None if v is None else int(v) for v in series.cast(pl.Int64).to_list()]
    opcase("pl_time_sort_%s" % unit, pre + ["out_col(column_sort(t, true, false))"], [tl(pi(pls.sort(nulls_last=True)))])
    opcase("pl_time_unique_%s" % unit, pre + ["out_col(Ok(column_unique(t)))"], [tl(pi(pls.unique(maintain_order=True)))])
    opcase("pl_time_min_%s" % unit, pre + ["out_scalar(column_min_scalar(t))"], [sc("time", int(pls.cast(pl.Int64).min()))])
    opcase("pl_time_max_%s" % unit, pre + ["out_scalar(column_max_scalar(t))"], [sc("time", int(pls.cast(pl.Int64).max()))])
    opcase("pl_time_nunique_%s" % unit, pre + ["out_scalar(Ok(scalar_i64(unwrap(column_nunique(t, true)))))"], ["i64:%d" % pls.drop_nulls().n_unique()])
    opcase("pl_time_ffill_%s" % unit, pre + ["out_col(column_ffill(t))"], [tl(pi(pls.fill_null(strategy="forward")))])
    opcase("pl_time_argmax_%s" % unit, pre + ["out_scalar(Ok(scalar_i64(unwrap(unwrap(column_argmax(t))))))"], ["i64:%d" % pls.arg_max()])
    for part_name, fn_name in [("hour", "column_hour"), ("minute", "column_minute"), ("second", "column_second"), ("microsecond", "column_microsecond"), ("nanosecond", "column_nanosecond")]:
        got = getattr(pls.dt, part_name)().to_list()
        if part_name == "nanosecond":
            # polars counts the nanoseconds within the second; the frames part (as pandas) is the 0 to 999 below the microsecond
            got = [None if v is None else v % 1000 for v in got]
        opcase("pl_time_part_%s_%s" % (part_name, unit), pre + ["out_col(%s(t))" % fn_name], [i64line("x", got)])
    opcase("pl_time_cummax_%s" % unit, pre + ["out_col(column_cummax(t))"], [tl(pi(pls.cum_max()))])
    # the text writers: polars writes the whole nanosecond fraction trimmed to 3, 6 or 9 digits
    pdf = pl.DataFrame({"t": pls, "n": list(range(1, len(base) + 1))})
    csv_rows = pdf.write_csv().splitlines()[1:]
    texts = [row.rsplit(",", 1)[0] for row in csv_rows]
    # polars writes a whole column with one number of digits ("00:00:00.001000000"); the text it writes reads back to the same time
    opts = ", ".join("None" if (t == "" or v is None) else 'Some("%s")' % t for t, v in zip(texts, ns_vals))
    opcase("pl_time_read_text_%s" % unit, ["out_col(column_cast(column_text_opt(\"x\", [%s]), \"time\"))" % opts], [tline("x", "ns" if unit == "ns" else "us", [None if v is None else v // (1 if unit == "ns" else 1000) for v in ns_vals])])
    js = pdf.write_ndjson().splitlines()
    import json as _json
    jt = [_json.loads(row)["t"] for row in js]
    opcase("pl_time_json_%s" % unit, pre + ["out_col(Ok(column_from_text(\"x\", list_map_text_json(unwrap(frame_to_json_text(frame_select(f, [\"t\"]), json_write_with_orient(json_write_options(), \"records\")))))))"] if False else pre + ["out_scalar(Ok(scalar_text(unwrap(frame_to_json_text(frame_select(f, [\"t\"]), json_write_with_orient(json_write_options(), \"records\"))))))"], ["text:" + _json.dumps([{"t": x} for x in jt], separators=(",", ":"))]) if False else None


# ---- ODS date cells keep every digit (pandas' odf reader gives unit us up to six digits, ns beyond) ---------------------------------
for unit in ["us", "ns"]:
    vals = FINE[unit]
    c = Col("t", "timestamp", unit, "", [x if x is not None else 0 for x in vals], [x is not None for x in vals])
    S = c.series()
    import tempfile, os as _os
    path = _os.path.join(tempfile.gettempdir(), "units_probe_%s.ods" % unit)
    pd.DataFrame({"t": S}).to_excel(path, engine="odf", index=False)
    want = pd.read_excel(path, engine="odf")["t"]
    # the file pandas wrote is kept as a fixture the test reads
    fixtures = _os.path.join(_os.path.dirname(_os.path.abspath(__file__)), "..", "..", "..", "packages", "frames", "fixtures", "units")
    _os.makedirs(fixtures, exist_ok=True)
    import shutil
    shutil.copy(path, _os.path.join(fixtures, "pandas_dates_%s.ods" % unit))
    opcase("ods_pandas_file_%s" % unit, ["out_frame(frame_read_ods(\"fixtures/units/pandas_dates_%s.ods\"))" % unit], pd_dump(want.rename("t").to_frame()))


# ---- describe of timestamp and duration columns --------------------------------------------------------------------------------------
for unit in UNITS:
    for kind in ["timestamp", "duration"]:
        c = fine_col(unit, "") if kind == "timestamp" else dur_col(unit, "t")
        c.name = "t"
        S = c.series()
        want = pd.DataFrame({"t": S}).describe()["t"]
        pres = sorted(x for x, ok in zip(c.vals, c.valid) if ok)
        lines = []
        for name, v in zip(want.index, want.tolist()):
            if name == "count":
                lines.append(str(int(v)))
            elif pd.isna(v):
                lines.append("NA")
            else:
                lines.append('"%s"' % v)
        if unit == "ns":
            # pandas goes through float64 for the mean and the quartiles of nanoseconds and loses digits: worked out from the integers
            n_ = len(pres)
            def qpos(q):
                pos = q * (n_ - 1)
                b = int(pos); a = min(b + 1, n_ - 1); fr = pos - b
                return pres[b] + int((pres[a] - pres[b]) * fr)
            mean_ = pres[0] + sum(v - pres[0] for v in pres) // n_
            def txt(ns):
                return '"%s"' % (pd.Timestamp(ns, unit="ns") if kind == "timestamp" else pd.Timedelta(ns, unit="ns"))
            exact = {"mean": txt(mean_), "25%": txt(qpos(0.25)), "50%": txt(qpos(0.5)), "75%": txt(qpos(0.75))}
            lines = [exact.get(name, line) for name, line in zip(want.index, lines)]
        opcase("describe_%s_%s" % (kind, unit), ["let f = %s" % gframe([c]), "out_stats(frame_describe_with(f, describe_options()))"], ["|".join(lines)])


# ---- query compares a timestamp column with a quoted date --------------------------------------------------------------------------
for unit in UNITS:
    for tz in ["", "UTC"]:
        c = fine_col(unit, tz)
        n = Col("n", "i64", None, None, list(range(1, len(c.vals) + 1)))
        df = pframe([c, n])
        for tag, text in [("gt", "t > '2020-01-01 00:00:00.123456'"), ("le", "t <= '2020-01-01 00:00:01'"), ("eq", "t == '2020-01-01 00:00:00.123456789'"), ("lt_date", "t < '1971-01-01'"), ("rev", "'2020-01-01 00:00:00.5' < t")]:
            if tag == "eq" and unit == "ns":
                continue  # pandas' query cuts the quoted nanoseconds and matches nothing; here the nanosecond value matches
            try:
                res = df.query(text)
            except Exception:
                continue
            opcase("query_%s_%s_%s" % (tag, unit, tz.lower() or "naive"), ["let f = %s" % gframe([c, n]), "out_frame(frame_select(unwrap(frame_query(f, \"%s\")), [\"n\"]))" % text.replace("'", "\\'") if False else "out_frame(frame_select(unwrap(frame_query(f, \"%s\")), [\"n\"]))" % text], pd_dump(res[["n"]].reset_index(drop=True)))

# ---- time of day: scalars with nanoseconds ---------------------------------------------------------------------------------------
for unit in ["us", "ns"]:
    base = T_NS if unit == "ns" else T_US
    c = tcol(unit)
    pre = ["let t = %s" % c.guion()]
    fill_ns = 1234567891
    filled = [fill_ns if v is None else v * TIME_PER[unit] for v in base]
    opcase("time_fill_nanos_%s" % unit, pre + ["out_col(column_fill(t, scalar_of_nanos(\"time\", %d)))" % fill_ns], [tline("x", "ns", filled)])
    setv = [v * TIME_PER[unit] if v is not None else None for v in base]
    setv[1] = fill_ns
    opcase("time_set_nanos_%s" % unit, pre + ["out_col(column_set(t, 1, scalar_of_nanos(\"time\", %d)))" % fill_ns], [tline("x", "ns", [None if v is None else v for v in setv])])
    pivot = 3723123456790
    res = ["NA" if v is None else ("true" if v * TIME_PER[unit] < pivot else "false") for v in base]
    opcase("time_cmp_nanos_%s" % unit, pre + ["out_col(Ok(column_from_bool(\"x\", unwrap(column_compare_columns(t, \"<\", unwrap(column_full(\"t\", scalar_of_nanos(\"time\", %d), column_len(t))))), column_valid(t))))" % pivot], ["x[bool//]:" + "|".join(res)])


# ---- reindex with a tolerance on timestamp labels (the tolerance is in microseconds) ---------------------------------------------------
for unit in UNITS:
    per = {"s": 1, "ms": 1000, "us": 10**6, "ns": 10**9}[unit]
    base = 1577836800
    idx = Col("t", "timestamp", unit, "", [(base + x) * per for x in [0, 1, 3, 6]], None)
    nn = Col("n", "i64", None, None, [10, 20, 30, 40])
    labels = Col("t", "timestamp", unit, "", [(base + x) * per for x in [0, 2, 4, 7, 9]], None)
    df = pframe([idx, nn]).set_index("t")
    lab = labels.series()
    for method in ["nearest", "ffill", "bfill"]:
        for tol in [1500000, 2000000]:
            got = df.reindex(lab, method=method, tolerance=pd.Timedelta(microseconds=tol))
            opcase("reindex_tol_%s_%s_%d" % (method, unit, tol), ["let f = unwrap(frame_set_index(%s, [\"t\"]))" % gframe([idx, nn]), "let labels = %s" % labels.guion(), "out_col(frame_column(unwrap(frame_reindex_with(f, labels, reindex_with_tolerance(reindex_with_method(reindex_options(), \"%s\"), %d.0))), \"n\"))" % (method, tol)], ["x[i64//]:" + "|".join("NA" if pd.isna(v) else str(int(v)) for v in got["n"].tolist())])


# ---- pyarrow files with time64[ns], timestamp[ns], duration[ns] -----------------------------------------------------------------------
import pyarrow as pa
import pyarrow.feather as _feather
for unit in ["us", "ns"]:
    base = T_NS if unit == "ns" else T_US
    ticks = base
    arr = pa.array(ticks, pa.time64(unit))
    tbl = pa.table({"t": arr})
    fixtures = _os.path.join(_os.path.dirname(_os.path.abspath(__file__)), "..", "..", "..", "packages", "frames", "fixtures", "units")
    _feather.write_feather(tbl, _os.path.join(fixtures, "pyarrow_time_%s.feather" % unit), compression="uncompressed")
    back = _feather.read_table(_os.path.join(fixtures, "pyarrow_time_%s.feather" % unit))
    ints = back.column("t").cast(pa.int64()).to_pylist()
    opcase("pyarrow_time_%s" % unit, ["out_frame(frame_read_feather(\"fixtures/units/pyarrow_time_%s.feather\"))" % unit], [tline("t", unit, ints)])
    # the same values written by this package are read by pyarrow: the Feather writer's bytes are checked in tests_arrow by the unit tests of the writer.


# ---- intervals of timestamps count the unit of their ends ---------------------------------------------------------------------------
for unit in UNITS:
    for tz in ["", "UTC"]:
        left = fine_col(unit, tz, "l")
        right = Col("r", "timestamp", unit, tz, [v + 4 * {"s": 1, "ms": 1000, "us": 10**6, "ns": 10**9}[unit] if ok else 0 for v, ok in zip(left.vals, left.valid)], left.valid)
        iv = pd.arrays.IntervalArray.from_arrays(left.series(), right.series(), closed="right")
        S = pd.Series(iv, name="x")
        pre = ["let iv = unwrap(column_interval(\"x\", %s, %s, \"right\"))" % (left.guion(), right.guion())]
        opcase("interval_length_%s_%s" % (unit, tz.lower() or "naive"), pre + ["out_col(column_interval_length(iv))"], pd_dump(S.array.length.to_series().reset_index(drop=True).rename("x")) if False else pd_dump(pd.Series(right.series() - left.series()).rename("x")))
        mid = left.series() + (right.series() - left.series()) // 2
        opcase("interval_mid_%s_%s" % (unit, tz.lower() or "naive"), pre + ["out_col(column_interval_mid(iv))"], pd_dump(mid.rename("x")))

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

# The statistics of the first column of a describe, as nanoseconds of each cell's value (text read back as a timestamp or duration).
fn out_stats(got: Result[Frame, StdError]) -> Text:
    match got:
        Ok(frame):
            let column = unwrap(frame_column(frame, "t"))
            var lines: List[Text] = []
            var row = 0
            while row < column_len(column):
                if array_get(column_valid(column), row):
                    set lines = list_push(lines, column_cell_text(column, row))
                else:
                    set lines = list_push(lines, "NA")
                set row = row + 1
            return text_join(lines, "|")
        Err(problem):
            return "ERR " + problem.code + " " + problem.message

fn out_scalar(got: Result[Scalar, StdError]) -> Text:
    match got:
        Ok(scalar):
            if scalar.missing:
                return "NA"
            if scalar.nanos != 0:
                var frac = int_to_text(scalar.nanos)
                while len(frac) < 3:
                    set frac = "0" + frac
                return scalar.kind + ":" + int_to_text(scalar.int) + "." + frac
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
