"""Prints Guion tests for `missing.gu` against pandas 3.1.1. Run:

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_missing.py > /tmp/missing_tests.gu
"""

import numpy as np
import pandas as pd

CASES = []


def g(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def shown(v):
    if v is None or v is pd.NA or v is pd.NaT or (isinstance(v, float) and v != v):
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


F = [None, 1.0, None, None, 4.0, None, 6.0, None]
I = [None, 1, None, None, 4, None, 6, None]
T = [None, "a", None, None, "d", None, "f", None]
B = [None, True, None, None, False, None, True, None]


def fcol(name="f", values=F):
    return 'column_f64_opt("%s", [%s])' % (name, ", ".join("None" if v is None else "Some(%r)" % v for v in values))


def icol(name="i", values=I):
    return 'column_i64_opt("%s", [%s])' % (name, ", ".join("None" if v is None else "Some(%d)" % v for v in values))


def tcol(name="t", values=T):
    return 'column_text_opt("%s", [%s])' % (name, ", ".join("None" if v is None else "Some(%s)" % g(v) for v in values))


def bcol(name="b", values=B):
    return 'column_bool_opt("%s", [%s])' % (name, ", ".join("None" if v is None else ("Some(true)" if v else "Some(false)") for v in values))


def case(name, expr, result):
    CASES.append((name, "cells(unwrap(%s))" % expr, lit(list(result))))


sf, si, st, sb = pd.Series(F, dtype="Float64"), pd.Series(I, dtype="Int64"), pd.Series(T, dtype="str"), pd.Series(B, dtype="boolean")
case("fill_f64", "column_fill(%s, scalar_f64(9.5))" % fcol(), sf.fillna(9.5))
case("fill_i64", "column_fill(%s, scalar_i64(0))" % icol(), si.fillna(0))
case("fill_text", "column_fill(%s, scalar_text(\"zz\"))" % tcol(), st.fillna("zz"))
case("fill_bool", "column_fill(%s, scalar_bool(true))" % bcol(), sb.fillna(True))
case("fill_limit", "column_fill_limit(%s, scalar_f64(0.0), 2)" % fcol(), sf.fillna(0.0, limit=2))
case("fill_column", "column_fill_column(%s, %s)" % (fcol(), fcol("o", [10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0])), sf.fillna(pd.Series([10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0], dtype="Float64")))
for kind, col, ser in [("f64", fcol(), sf), ("i64", icol(), si), ("text", tcol(), st)]:
    case("ffill_" + kind, "column_ffill(%s)" % col, ser.ffill())
    case("bfill_" + kind, "column_bfill(%s)" % col, ser.bfill())
case("ffill_limit1", "column_ffill_with(%s, Some(1), \"\")" % fcol(), sf.ffill(limit=1))
case("bfill_limit1", "column_bfill_with(%s, Some(1), \"\")" % fcol(), sf.bfill(limit=1))
case("ffill_inside", "column_ffill_with(%s, None, \"inside\")" % fcol(), sf.ffill(limit_area="inside"))
case("ffill_outside", "column_ffill_with(%s, None, \"outside\")" % fcol(), sf.ffill(limit_area="outside"))
case("bfill_inside", "column_bfill_with(%s, None, \"inside\")" % fcol(), sf.bfill(limit_area="inside"))
case("bfill_outside", "column_bfill_with(%s, None, \"outside\")" % fcol(), sf.bfill(limit_area="outside"))
case("ffill_limit2_inside", "column_ffill_with(%s, Some(2), \"inside\")" % fcol(), sf.ffill(limit=2, limit_area="inside"))

# frames: dropna
DF = pd.DataFrame({"a": pd.Series([1, None, None, 4], dtype="Int64"), "b": pd.Series([None, None, "x", "y"], dtype="str"), "c": pd.Series([1.0, None, 3.0, 4.0], dtype="Float64")})
FRAME = 'unwrap(frame_new([%s, %s, %s]))' % (icol("a", [1, None, None, 4]), tcol("b", [None, None, "x", "y"]), fcol("c", [1.0, None, 3.0, 4.0]))


def frame_case(name, call, result):
    parts = ['cells(gcol(frame, "%s")) == %s' % (c, lit(list(result[c]))) for c in result.columns]
    CASES.append((name, None, (call.replace("FRAME", FRAME), parts)))


frame_case("dropna_any", "frame_drop_missing_with(FRAME, [], \"any\", None)", DF.dropna(how="any").reset_index(drop=True))
frame_case("dropna_all", "frame_drop_missing_with(FRAME, [], \"all\", None)", DF.dropna(how="all").reset_index(drop=True))
frame_case("dropna_thresh", "frame_drop_missing_with(FRAME, [], \"any\", Some(2))", DF.dropna(thresh=2).reset_index(drop=True))
frame_case("dropna_subset", "frame_drop_missing_with(FRAME, [\"a\", \"c\"], \"any\", None)", DF.dropna(subset=["a", "c"]).reset_index(drop=True))
frame_case("dropna_columns_any", "frame_drop_missing_columns(FRAME, \"any\", None)", DF.dropna(axis=1, how="any"))
frame_case("dropna_columns_thresh", "frame_drop_missing_columns(FRAME, \"any\", Some(3))", DF.dropna(axis=1, thresh=3))
frame_case("ffill_frame", "frame_ffill(FRAME, [])", DF.ffill())
frame_case("bfill_frame", "frame_bfill(FRAME, [\"a\"])", DF.assign(a=DF["a"].bfill()))
frame_case("fill_frame_map", "frame_fill(FRAME, {\"a\": scalar_i64(7), \"b\": scalar_text(\"q\")})", DF.fillna({"a": 7, "b": "q"}))
CASES.append(("count_rows", 'cells(unwrap(frame_count_rows(%s, [])))' % FRAME, lit(list(DF.count(axis=1)))))
CASES.append(("count_rows_subset", 'cells(unwrap(frame_count_rows(%s, ["a", "b"])))' % FRAME, lit(list(DF[["a", "b"]].count(axis=1)))))
# replace
R = [1, 2, 3, 2, None, 1]
sr = pd.Series(R, dtype="Int64")
case("replace_scalar", "column_replace(%s, scalar_i64(2), scalar_i64(20))" % icol("r", R), sr.replace(2, 20))
case("replace_to_missing", "column_replace(%s, scalar_i64(2), scalar_missing())" % icol("r", R), sr.replace(2, pd.NA))
case("replace_missing_with", "column_replace(%s, scalar_missing(), scalar_i64(-1))" % icol("r", R), sr.fillna(-1))
case("replace_map", "column_replace_map(%s, [scalar_i64(1), scalar_i64(2)], [scalar_i64(2), scalar_i64(1)])" % icol("r", R), sr.replace({1: 2, 2: 1}))
case("replace_list_one_value", "column_replace_map(%s, [scalar_i64(1), scalar_i64(3)], [scalar_i64(0), scalar_i64(0)])" % icol("r", R), sr.replace([1, 3], 0))
RT = ["apple pie", "banana split", None, "cherry pie"]
srt = pd.Series(RT, dtype="str")
case("replace_text", "column_replace(%s, scalar_text(\"banana split\"), scalar_text(\"sundae\"))" % tcol("t", RT), srt.replace("banana split", "sundae"))
case("replace_regex", "column_replace_regex(%s, \"(\\\\w+) pie\", \"pie of \\\\1\")" % tcol("t", RT), srt.replace(r"(\w+) pie", r"pie of \1", regex=True))
case("replace_float_with_text_makes_json", "column_replace(%s, scalar_f64(4.0), scalar_text(\"four\"))" % fcol(), pd.Series(F, dtype="object").replace(4.0, "four").where(pd.Series(F, dtype="object").notna() | True, None))
CASES[-1] = ("replace_float_with_text_makes_json", CASES[-1][1], lit(["NA", "1.0", "NA", "NA", '"four"', "NA", "6.0", "NA"]))
# combine_first / update (positional)
A = pd.DataFrame({"x": pd.Series([1.0, None, 3.0], dtype="Float64"), "y": pd.Series(["a", None, None], dtype="str")})
Bf = pd.DataFrame({"x": pd.Series([10.0, 20.0, 30.0, 40.0], dtype="Float64"), "z": pd.Series([1, 2, 3, 4], dtype="Int64")})
FA = 'unwrap(frame_new([%s, %s]))' % (fcol("x", [1.0, None, 3.0]), tcol("y", ["a", None, None]))
FB = 'unwrap(frame_new([%s, %s]))' % (fcol("x", [10.0, 20.0, 30.0, 40.0]), icol("z", [1, 2, 3, 4]))
res = A.combine_first(Bf)
CASES.append(("combine_first", None, ("frame_combine_first(%s, %s)" % (FA, FB), ['cells(gcol(frame, "%s")) == %s' % (c, lit(list(res[c]))) for c in ["x", "y", "z"]])))
U = pd.DataFrame({"x": [1.0, None, 3.0, 5.0], "y": ["a", "b", None, "d"]})
FU = 'unwrap(frame_new([%s, %s]))' % (fcol("x", [1.0, None, 3.0, 5.0]), tcol("y", ["a", "b", None, "d"]))
FO = 'unwrap(frame_new([%s, %s]))' % (fcol("x", [None, 9.0, None, 8.0]), tcol("y", [None, None, "c", "dd"]))
for over in (True, False):
    left = U.copy()
    left.update(pd.DataFrame({"x": [np.nan, 9.0, np.nan, 8.0], "y": [None, None, "c", "dd"]}), overwrite=over)
    CASES.append(("update_overwrite_%s" % str(over).lower(), None, ("frame_update(%s, %s, %s)" % (FU, FO, "true" if over else "false"), ['cells(gcol(frame, "%s")) == %s' % (c, lit(list(left[c]))) for c in ["x", "y"]])))

if __name__ == "__main__":
    out = []
    for name, expr, expected in CASES:
        if expr is None:
            call, parts = expected
            body = "    let frame = unwrap(%s)\n" % call + "".join("    assert(%s)\n" % p for p in parts)
            out.append("fn test_missing_pandas_%s() -> Unit:\n%s" % (name, body))
        else:
            out.append("fn test_missing_pandas_%s() -> Unit:\n    assert(%s == %s)\n" % (name, expr, expected))
    print("\n".join(out))
