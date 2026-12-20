"""tests_review_5a_d_random.gu: a seeded sample of the random comparison of review D (time zones, units, missing values) with pandas.

Cases are made for each operation from random timestamps in the four units, naive and in four zones; pandas gives the expected text
(an error or an `object` result is `ERR` or `OBJ`: Guion answers with an error, or a `json` column for a concatenation).
Run from this directory with the venv: `python3 expected_review_d.py`."""
import json
import os
import random
import warnings

import numpy as np
import pandas as pd

warnings.simplefilter("ignore")
SEED = int(os.environ.get("SEED", "20261219"))
PER = int(os.environ.get("PER", "14"))
U = ["s", "ms", "us", "ns"]
F = {"s": 10**9, "ms": 10**6, "us": 10**3, "ns": 1}
Z = ["", "", "UTC", "Europe/Paris", "America/New_York", "Asia/Kolkata"]
OPS = ["sub", "cmp", "concat", "where", "mask", "fill", "isin", "ss", "merge", "asof", "describe", "period", "resample"]
rng = random.Random(SEED)
small = [False]


def rand_ns(dense):
    if small[0]:
        return rng.randint(-3 * 86400 * 10**9, 3 * 86400 * 10**9)
    if dense:
        return rng.randint(-3 * 86400 * 10**9, 3 * 86400 * 10**9) if rng.random() < 0.5 else rng.randint(-(10**18) + 2 * 10**17, 10**18)
    return rng.randint(-2 * 10**18, 4 * 10**18)


def gen_vals(unit, n, dense=False, na=0.2, sort=False, allow_na=True, coarse=False):
    v = []
    for _ in range(n):
        if allow_na and rng.random() < na:
            v.append(None)
            continue
        if v and rng.random() < 0.15 and v[-1] is not None:
            v.append(v[-1])
            continue
        ns = rand_ns(dense)
        if coarse:
            ns = (ns // (3600 * 10**9)) * 3600 * 10**9 + rng.choice([0, 0, 10**9])
        v.append(ns // F[unit])
    if sort:
        v = sorted(x for x in v if x is not None)
    return v


def fmt(v):
    return "-" if not v else ",".join("NA" if x is None else str(x) for x in v)


def ser(unit, zone, vals):
    arr = np.array([np.datetime64("NaT") if x is None else np.datetime64(x, unit) for x in vals], dtype=f"M8[{unit}]")
    s = pd.Series(arr)
    if zone:
        s = s.dt.tz_localize("UTC").dt.tz_convert(zone)
    return s


def make_cases():
    cases = []
    for op in OPS:
        for _ in range(PER):
            ua, ub = rng.choice(U), rng.choice(U)
            za = rng.choice(Z)
            zb = za if rng.random() < 0.5 else rng.choice(Z)
            if op in ("sub", "cmp", "where", "mask", "fill") and rng.random() < 0.5:
                zb = za  # a few more same-zone pairs next to the mixed ones
            n = rng.randint(1, 8)
            small[0] = op == "resample"
            dense = op == "resample" or rng.random() < 0.4
            extra = "-"
            vb = []
            if op in ("sub", "cmp", "where", "mask", "fill"):
                va, vb = gen_vals(ua, n, dense), gen_vals(ub, n, dense)
                if op in ("where", "mask"):
                    extra = ",".join(rng.choice("TF") for _ in range(n))
            elif op in ("concat", "isin", "merge"):
                va, vb = gen_vals(ua, n, dense), gen_vals(ub, rng.randint(1, 8), dense)
                if op in ("merge", "isin"):
                    pool = [x for x in va if x is not None]
                    if pool:
                        vb = [(rng.choice(pool) * F[ua] // F[ub]) if rng.random() < 0.5 else x for x in vb]
                extra = rng.choice(["inner", "left", "right", "outer"]) if op == "merge" else "-"
                if op == "merge" and extra in ("right", "outer"):
                    zb = za  # pandas refuses or changes the key's zone in ways that depend on the units for two zones
            elif op == "ss":
                va = gen_vals(ua, n, dense, allow_na=False)
                vb = gen_vals(ub, rng.randint(1, 8), dense, allow_na=False, sort=True) or [0]
                extra = rng.choice(["left", "right"])
            elif op == "asof":
                va = gen_vals(ua, n, dense, allow_na=False, sort=True) or [0]
                vb = gen_vals(ub, rng.randint(1, 8), dense, allow_na=False, sort=True) or [0]
            elif op == "resample":
                va = gen_vals(ua, n, True, coarse=rng.random() < 0.3)
                ub, zb = ua, za
                extra = rng.choice(["1h", "1D", "30min"])
            else:  # describe, period
                va = gen_vals(ua, n, dense)
                ub, zb = ua, za
                if op == "period":
                    extra = rng.choice(["D", "h", "M", "Y"])
            cases.append(dict(op=op, ua=ua, za=za, ub=ub, zb=zb, va=va, vb=vb, extra=extra))
    return cases


def norm_dt(s):
    if str(s.dtype) == "object":
        return "OBJ"
    if s.dtype.kind == "m":
        v = s.to_numpy().view("i8")
        return ("duration", s.dt.unit, "", ["NA" if m else str(int(x)) for x, m in zip(v, s.isna())])
    if getattr(s.dt, "tz", None) is not None:
        tz, u, v = str(s.dt.tz), s.dt.unit, s.dt.tz_convert(None).to_numpy().view("i8")
    else:
        tz, u, v = "", s.dt.unit, s.to_numpy().view("i8")
    return ("timestamp", u, tz, ["NA" if m else str(int(x)) for x, m in zip(v, s.isna())])


def norm_int(s):
    return ("i64", "", "", ["NA" if pd.isna(x) else str(int(x)) for x in s])


def col_text(name, c):
    kind, unit, tz, cells = c
    return "%s[%s/%s/%s]:%s" % (name, kind, unit, tz, "|".join(cells))


def mask_str(a):
    return "bool//:" + "|".join("true" if x else "false" for x in a)


def stamp_text(ts):
    if ts.tzinfo is not None:
        ts = ts.tz_convert("UTC").tz_localize(None)
    return str(ts)


def expected(c):
    A = ser(c["ua"], c["za"], c["va"])
    B = ser(c["ub"], c["zb"], c["vb"]) if c["vb"] else None
    op, x = c["op"], c["extra"]
    try:
        if op == "sub":
            r = norm_dt(A - B)
            return "ERR" if r == "OBJ" else col_text("t", r)
        if op == "cmp":
            import operator as o

            out = []
            for f in [o.lt, o.le, o.eq, o.ne, o.ge, o.gt]:
                r = f(A, B) & A.notna() & B.notna()
                out.append(mask_str(r.to_numpy()))
            return ";".join(out)
        if op == "concat":
            r = norm_dt(pd.concat([pd.DataFrame({"t": A}), pd.DataFrame({"t": B})], ignore_index=True)["t"])
            return "OBJ" if r == "OBJ" else col_text("t", r)
        if op in ("where", "mask"):
            m = pd.Series([p == "T" for p in x.split(",")])
            r = norm_dt(A.where(m, B) if op == "where" else A.mask(m, B))
            return "ERR" if r == "OBJ" else col_text("t", r)
        if op == "fill":
            r = norm_dt(A.fillna(B))
            return "ERR" if r == "OBJ" else col_text("t", r)
        if op == "isin":
            return mask_str(A.isin(B).to_numpy())
        if op == "ss":
            r = pd.Index(B.dt.as_unit("ns")).searchsorted(pd.Index(A.dt.as_unit("ns")), side=x)
            return "i64//:" + "|".join(str(int(v)) for v in r)
        if op == "merge":
            l = pd.DataFrame({"t": A, "l": range(1, len(A) + 1)})
            r = pd.DataFrame({"t": B, "r": range(1, len(B) + 1)})
            m = l.merge(r, on="t", how=x)
            return "\n".join([col_text("t", norm_dt(m["t"])), col_text("l", norm_int(m["l"])), col_text("r", norm_int(m["r"]))])
        if op == "asof":
            l = pd.DataFrame({"t": A, "l": range(1, len(A) + 1)})
            r = pd.DataFrame({"t": B, "r": range(1, len(B) + 1)})
            fu = max(c["ua"], c["ub"], key=U.index)
            l["t"] = l["t"].dt.as_unit(fu)
            r["t"] = r["t"].dt.as_unit(fu)
            m = pd.merge_asof(l, r, on="t")
            return "\n".join([col_text("t", norm_dt(m["t"])), col_text("l", norm_int(m["l"])), col_text("r", norm_int(m["r"]))])
        if op == "resample":
            df = pd.DataFrame({"t": A, "n": range(1, len(A) + 1)})
            r = df.resample(x, on="t")["n"].agg(["sum", "count"])
            return "\n".join([col_text("t", norm_dt(pd.Series(r.index))), col_text("n_sum", norm_int(r["sum"])), col_text("n_count", norm_int(r["count"]))])
        if op == "describe":
            d = A.describe()
            cells = [str(int(d.iloc[0]))]
            for v in d.iloc[1:]:
                cells.append('"' + stamp_text(v) + '"' if not pd.isna(v) else "NA")
            return "stats:" + "|".join(cells)
        if op == "period":
            r = A.dt.to_period(x).astype(str)
            return col_text("t", ("text", "", "", ["NA" if (v == "NaT" or isinstance(v, float)) else v for v in r]))
    except Exception:
        return "ERR"
    raise SystemExit("unknown op " + op)


def lit(text):
    return json.dumps(text)


HEAD = '''# Generated by evaluation/development/frames/expected_review_d.py (seed %d): a seeded sample of the random comparison of review D
# (docs/superpowers/plans/2026-12-19-batch-4-review-5a-d.md) with pandas: timestamps in the four units, naive and in four zones, missing
# values, for subtraction, comparison, concatenation, where / mask / fillna, isin, searchsorted, merge, merge_asof, describe, to_period
# and resample. `ERR` is an error (pandas gives an error or an `object` column), `OBJ` a `json` column.

import "src/lib.gu"
import "std:text"

fn main() -> Int:
    return 0

fn parse_ints(s: Text) -> List[Int]:
    var out: List[Int] = []
    if s == "-":
        return out
    for piece in text_split(s, ","):
        if piece == "NA":
            set out = list_push(out, 0)
        else:
            set out = list_push(out, unwrap(text_parse_int(piece)))
    return out

fn parse_valid(s: Text) -> List[Bool]:
    var out: List[Bool] = []
    if s == "-":
        return out
    for piece in text_split(s, ","):
        set out = list_push(out, piece != "NA")
    return out

fn mk(unit: Text, tz: Text, vals: Text) -> Column:
    var column = column_from_ints_kind("t", "timestamp", array_i64(parse_ints(vals)), array_bool(parse_valid(vals)))
    if unit != "us":
        set column = column_with_meta(column, "unit", unit)
    if tz != "":
        set column = column_with_meta(column, "tz", tz)
    return column

fn seq(n: Int) -> List[Int]:
    var out: List[Int] = []
    var i = 0
    while i < n:
        set out = list_push(out, i + 1)
        set i = i + 1
    return out

fn col_line(column: Column) -> Text:
    var unit = ""
    var tz = ""
    let kind = column_kind(column)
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
        else if kind == "bool" or kind == "text" or kind == "f64" or kind == "json":
            set cells = list_push(cells, column_cell_text(column, row))
        else:
            set cells = list_push(cells, int_to_text(array_get(column_ints(column), row)))
        set row = row + 1
    return column_name(column) + "[" + kind + "/" + unit + "/" + tz + "]:" + text_join(cells, "|")

fn out_col(got: Result[Column, StdError]) -> Text:
    match got:
        Ok(column):
            return col_line(column)
        Err(problem):
            return "ERR " + problem.code
fn out_frame(got: Result[Frame, StdError]) -> Text:
    match got:
        Ok(frame):
            var lines: List[Text] = []
            for column in frame_columns(frame):
                set lines = list_push(lines, col_line(column))
            return text_join(lines, "\\n")
        Err(problem):
            return "ERR " + problem.code

fn mask_text(a: Array[bool]) -> Text:
    var out: List[Text] = []
    var i = 0
    while i < array_size(a):
        if array_get(a, i):
            set out = list_push(out, "true")
        else:
            set out = list_push(out, "false")
        set i = i + 1
    return "bool//:" + text_join(out, "|")

fn res_mask(r: Result[Array[bool], StdError]) -> Text:
    match r:
        Ok(a):
            return mask_text(a)
        Err(e):
            return "ERR " + e.code

fn res_ints(r: Result[Array[i64], StdError]) -> Text:
    match r:
        Ok(a):
            var out: List[Text] = []
            var i = 0
            while i < array_size(a):
                set out = list_push(out, int_to_text(array_get(a, i)))
                set i = i + 1
            return "i64//:" + text_join(out, "|")
        Err(e):
            return "ERR " + e.code

fn stats_text(r: Result[Frame, StdError]) -> Text:
    match r:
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
            return "stats:" + text_join(lines, "|")
        Err(e):
            return "ERR " + e.code

fn run_case(op: Text, ua: Text, za: Text, ub: Text, zb: Text, va: Text, vb: Text, extra: Text) -> Text:
    let ca = mk(ua, za, va)
    let cb = mk(ub, zb, vb)
    let na = column_len(ca)
    let nb = column_len(cb)
    if op == "sub":
        return out_col(column_sub(ca, cb))
    if op == "cmp":
        var parts: List[Text] = []
        for o in ["<", "<=", "==", "!=", ">=", ">"]:
            set parts = list_push(parts, res_mask(column_compare_columns(ca, o, cb)))
        return text_join(parts, ";")
    if op == "concat":
        return out_frame(frame_concat([unwrap(frame_new([ca])), unwrap(frame_new([cb]))]))
    if op == "where" or op == "mask":
        var mv: List[Bool] = []
        for p in text_split(extra, ","):
            set mv = list_push(mv, p == "T")
        let m = column_from_bool("m", array_bool(mv), array_bool_zeros([0]))
        if op == "where":
            return out_col(column_where_column(ca, m, cb))
        return out_col(column_mask_column(ca, m, cb))
    if op == "fill":
        return out_col(column_fill_column(ca, cb))
    if op == "isin":
        return res_mask(column_isin_column(ca, cb))
    if op == "ss":
        return res_ints(column_searchsorted(cb, ca, extra))
    if op == "merge":
        let fa = unwrap(frame_new([ca, column_i64("l", seq(na))]))
        let fb = unwrap(frame_new([cb, column_i64("r", seq(nb))]))
        return out_frame(frame_merge(fa, fb, join_with_on(join_options(extra), ["t"])))
    if op == "asof":
        let fa = unwrap(frame_new([ca, column_i64("l", seq(na))]))
        let fb = unwrap(frame_new([cb, column_i64("r", seq(nb))]))
        return out_frame(frame_merge_asof(fa, fb, asof_with_on(asof_options(), "t")))
    if op == "resample":
        let fa = unwrap(frame_new([ca, column_i64("n", seq(na))]))
        return out_frame(frame_resample(fa, "t", extra, ["n:sum", "n:count"]))
    if op == "describe":
        return stats_text(frame_describe_with(unwrap(frame_new([ca])), describe_options()))
    if op == "period":
        return out_col(column_cast(unwrap(column_to_period(ca, extra)), "text"))
    return "BADOP"

fn check(op: Text, ua: Text, za: Text, ub: Text, zb: Text, va: Text, vb: Text, extra: Text, want: Text) -> Unit:
    let got = run_case(op, ua, za, ub, zb, va, vb, extra)
    var same = got == want
    if want == "ERR":
        set same = text_starts_with(got, "ERR")
    if want == "OBJ":
        set same = text_contains(got, "[json/")
    if not same:
        print("case " + op + " " + ua + " " + za + " " + ub + " " + zb + " " + va + " | " + vb + " " + extra)
        print("  want " + want)
        print("  got  " + got)
    assert(same)
'''


def main():
    cases = make_cases()
    path = os.environ.get("OUT") or os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "..", "packages", "frames", "tests_review_5a_d_random.gu")
    out = [HEAD % SEED]
    for op in OPS:
        out.append("\nfn test_review_d_random_%s() -> Unit:\n" % op)
        for c in [c for c in cases if c["op"] == op]:
            want = expected(c)
            out.append("    check(%s, %s, %s, %s, %s, %s, %s, %s, %s)\n" % tuple(lit(v) for v in (c["op"], c["ua"], c["za"], c["ub"], c["zb"], fmt(c["va"]), fmt(c["vb"]), c["extra"], want)))
    with open(path, "w") as f:
        f.write("".join(out))
    print(len(cases), "cases")


main()
