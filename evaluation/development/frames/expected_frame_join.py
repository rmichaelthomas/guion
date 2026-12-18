"""Prints Guion tests for `join.gu` (frame_merge, merge_asof, merge_ordered, concat, compare, join) against pandas 3.1.1."""

import numpy as np
import pandas as pd

from expected_frame_common import *

L = {"k": [1, 2, 2, 3, None, 5], "g": ["a", "b", "a", "b", "a", "b"], "lv": [10, 20, 30, 40, 50, 60]}
R = {"k": [2, 2, 3, 4, None, 6], "rv": [1.5, 2.5, 3.5, 4.5, 5.5, 6.5], "lv": ["x", "y", "z", "w", "v", "u"]}
LF, ldf = make(L)
RF, rdf = make(R)


def opts(how, **kw):
    text = 'join_options("%s")' % how
    for key, value in kw.items():
        if key == "on":
            text = "join_with_on(%s, [%s])" % (text, ", ".join(g(v) for v in value))
        elif key == "left_on":
            text = "join_with_left_on(%s, [%s])" % (text, ", ".join(g(v) for v in value))
        elif key == "right_on":
            text = "join_with_right_on(%s, [%s])" % (text, ", ".join(g(v) for v in value))
        elif key == "left_index":
            text = "join_with_left_index(%s, true)" % text
        elif key == "right_index":
            text = "join_with_right_index(%s, true)" % text
        elif key == "sort":
            text = "join_with_sort(%s, true)" % text
        elif key == "suffixes":
            text = "join_with_suffix_right(join_with_suffix_left(%s, %s), %s)" % (text, g(value[0]), g(value[1]))
        elif key == "indicator":
            text = "join_with_indicator(%s, %s)" % (text, g(value))
        elif key == "validate":
            text = "join_with_validate(%s, %s)" % (text, g(value))
    return text


def merge_case(name, lf, rf, ldf_, rdf_, how, **kw):
    pkw = {k: v for k, v in kw.items() if k not in ("left_index", "right_index")}
    if kw.get("left_index"):
        pkw["left_index"] = True
    if kw.get("right_index"):
        pkw["right_index"] = True
    expected = ldf_.merge(rdf_, how=how, **{("indicator" if k == "indicator" else k): v for k, v in pkw.items()})
    case(name, "unwrap(frame_merge(%s, %s, %s))" % (lf, rf, opts(how, **kw)), expected)


for how in ["inner", "left", "right", "outer"]:
    merge_case("on_k_%s" % how, LF, RF, ldf, rdf, how, on=["k"])
    merge_case("on_k_%s_sorted" % how, LF, RF, ldf, rdf, how, on=["k"], sort=True)
    merge_case("on_k_%s_suffixes" % how, LF, RF, ldf, rdf, how, on=["k"], suffixes=("_l", "_r"))
    merge_case("on_k_%s_indicator" % how, LF, RF, ldf, rdf, how, on=["k"], indicator="_merge")
merge_case("indicator_named", LF, RF, ldf, rdf, "outer", on=["k"], indicator="where")
merge_case("common_columns", LF, RF, ldf.drop(columns="g"), rdf.drop(columns="rv"), "inner") if False else None
case("common_columns", "unwrap(frame_merge(%s, %s, join_options(\"inner\")))" % ("unwrap(frame_select(%s, [\"k\", \"lv\"]))" % LF, "unwrap(frame_select(%s, [\"k\", \"rv\"]))" % RF), ldf[["k", "lv"]].merge(rdf[["k", "rv"]], how="inner"))
L2 = {"a": [1, 2, 3, 4], "x": [10.0, 20.0, 30.0, 40.0]}
R2 = {"b": [2, 3, 3, 5], "y": ["p", "q", "r", "s"]}
L2F, l2 = make(L2)
R2F, r2 = make(R2)
for how in ["inner", "left", "right", "outer"]:
    case("left_on_right_on_%s" % how, "unwrap(frame_merge(%s, %s, %s))" % (L2F, R2F, opts(how, left_on=["a"], right_on=["b"])), l2.merge(r2, left_on="a", right_on="b", how=how))
# several keys
for how in ["inner", "left", "outer"]:
    case("on_two_keys_%s" % how, "unwrap(frame_merge(%s, %s, %s))" % (LF, "unwrap(frame_with_column(%s, column_text(\"g\", [\"a\", \"b\", \"a\", \"b\", \"a\", \"b\"])))" % RF, opts(how, on=["k", "g"])),
         ldf.merge(rdf.assign(g=pd.array(["a", "b", "a", "b", "a", "b"], dtype="str")), on=["k", "g"], how=how))
# validate
check("validate_one_to_one_fails", 'tf_error_code(frame_merge(%s, %s, %s)) == "E_FRAME_MERGE"' % (LF, RF, opts("inner", on=["k"], validate="one_to_one")))
check("validate_many_to_one_fails", 'tf_error_code(frame_merge(%s, %s, %s)) == "E_FRAME_MERGE"' % (LF, RF, opts("inner", on=["k"], validate="many_to_one")))
UL = {"k": [1, 2, 3], "u": [1.0, 2.0, 3.0]}
UR = {"k": [2, 3, 4], "w": [5, 6, 7]}
UF, udf = make(UL)
URF, urdf = make(UR)
check("validate_one_to_one_ok", 'tf_error_code(frame_merge(%s, %s, %s)) == "ok"' % (UF, URF, opts("inner", on=["k"], validate="1:1")))
check("validate_one_to_many_ok", 'tf_error_code(frame_merge(%s, %s, %s)) == "ok"' % (UF, RF, opts("inner", on=["k"], validate="one_to_many")))
check("validate_many_to_many", 'tf_error_code(frame_merge(%s, %s, %s)) == "ok"' % (LF, RF, opts("inner", on=["k"], validate="many_to_many")))
check("validate_bad_word", 'tf_error_code(frame_merge(%s, %s, %s)) == "E_FRAME_VALUE"' % (LF, RF, opts("inner", on=["k"], validate="nope")))
# nulls_equal false: a missing key matches nothing
check("nulls_do_not_match", 'frame_rows(unwrap(frame_merge(%s, %s, join_with_nulls_equal(%s, false)))) == %d' % (LF, RF, opts("inner", on=["k"]), len(ldf.merge(rdf, on="k", how="inner").dropna(subset=["k"]))))
check("nulls_match_by_default", 'frame_rows(unwrap(frame_merge(%s, %s, %s))) == %d' % (LF, RF, opts("inner", on=["k"]), len(ldf.merge(rdf, on="k", how="inner"))))
# cross, anti, semi
case("cross", "unwrap(frame_merge(%s, %s, %s))" % (UF, URF, opts("cross")), udf.merge(urdf, how="cross"))
case("cross_suffixes", "unwrap(frame_merge(%s, %s, %s))" % (UF, "unwrap(frame_rename(%s, \"w\", \"u\"))" % URF, opts("cross")), udf.merge(urdf.rename(columns={"w": "u"}), how="cross"))
case("left_anti", "unwrap(frame_merge(%s, %s, %s))" % (LF, RF, opts("left_anti", on=["k"])), ldf.merge(rdf[["k"]], on="k", how="left_anti"))
case("right_anti", "unwrap(frame_merge(%s, %s, %s))" % (LF, RF, opts("right_anti", on=["k"])), ldf[["k"]].merge(rdf, on="k", how="right_anti"))
case("semi_join", 'unwrap(frame_semi_join(%s, %s, ["k"]))' % (LF, RF), ldf[ldf["k"].isin(rdf["k"].dropna()) | (ldf["k"].isna() & rdf["k"].isna().any())])
case("legacy_cross", 'unwrap(frame_join(%s, %s, [], "cross"))' % (UF, "unwrap(frame_rename(%s, \"w\", \"u\"))" % URF), udf.merge(urdf.rename(columns={"w": "u_right"}), how="cross").rename(columns={"u": "u"}) if False else pd.DataFrame({"k": np.repeat(UL["k"], 3), "u": np.repeat(UL["u"], 3), "k_right": UR["k"] * 3, "u_right": UR["w"] * 3}) if False else udf.merge(urdf.rename(columns={"w": "u"}), how="cross", suffixes=("", "_right")))
# kinds that need coercion
case("key_int_with_float", "unwrap(frame_merge(%s, %s, %s))" % (UF, 'unwrap(frame_new([column_f64("k", [2.0, 3.0, 9.0]), column_i64("w", [5, 6, 7])]))', opts("outer", on=["k"])),
     udf.merge(pd.DataFrame({"k": pd.array([2.0, 3.0, 9.0], dtype="Float64"), "w": pd.array([5, 6, 7], dtype="Int64")}), on="k", how="outer"))
check("key_text_with_int_refused", 'tf_error_code(frame_merge(%s, %s, %s)) == "E_FRAME_KIND"' % (UF, 'unwrap(frame_new([column_text("k", ["2"])]))', opts("inner", on=["k"])))
CATL = 'unwrap(frame_new([unwrap(column_category(column_text("k", ["a", "b", "c"]), ["a", "b", "c"], false)), column_i64("u", [1, 2, 3])]))'
check("key_category_with_text", 'frame_rows(unwrap(frame_merge(%s, %s, %s))) == 2' % (CATL, 'unwrap(frame_new([column_text("k", ["b", "c", "z"]), column_i64("w", [5, 6, 7])]))', opts("inner", on=["k"])))
DATEL = 'unwrap(frame_new([unwrap(column_cast(column_text("d", ["2024-01-01", "2024-02-01", "2024-03-01"]), "date")), column_i64("u", [1, 2, 3])]))'
DATER = 'unwrap(frame_new([unwrap(column_cast(column_text("d", ["2024-02-01", "2024-03-01", "2024-04-01"]), "date")), column_i64("w", [5, 6, 7])]))'
check("key_date", 'tf_column_is(tf_col(unwrap(frame_merge(%s, %s, %s)), "u"), ["2", "3"])' % (DATEL, DATER, opts("inner", on=["d"])))
check("key_decimal", 'frame_rows(unwrap(frame_merge(%s, %s, %s))) == 2' % ('unwrap(frame_new([unwrap(column_decimal_unscaled("d", [Some(150), Some(250), Some(350)], 5, 2)), column_i64("u", [1, 2, 3])]))', 'unwrap(frame_new([unwrap(column_decimal_unscaled("d", [Some(250), Some(350), Some(450)], 5, 2)), column_i64("w", [5, 6, 7])]))', opts("inner", on=["d"])))
check("key_list_refused", 'tf_error_code(frame_merge(%s, %s, %s)) == "E_FRAME_KIND"' % ('unwrap(frame_new([column_list_i64("k", [[1], [2]])]))', 'unwrap(frame_new([column_list_i64("k", [[1], [2]])]))', opts("inner", on=["k"])))

# index joins
IL = {"id": [1, 2, 3, 4], "lv": [10.0, 20.0, 30.0, 40.0]}
IR = {"id": [2, 3, 5], "rv": ["a", "b", "c"]}
ILF, ildf = make(IL)
IRF, irdf = make(IR)
ILI = 'unwrap(frame_set_index(%s, ["id"]))' % ILF
IRI = 'unwrap(frame_set_index(%s, ["id"]))' % IRF
for how in ["inner", "left", "right", "outer"]:
    case("index_index_%s" % how, "unwrap(frame_merge(%s, %s, %s))" % (ILI, IRI, opts(how, left_index=True, right_index=True)), ildf.set_index("id").merge(irdf.set_index("id"), left_index=True, right_index=True, how=how))
    case("join_index_%s" % how, "unwrap(frame_join_index(%s, [%s], \"%s\"))" % (ILI, IRI, how), ildf.set_index("id").join(irdf.set_index("id"), how=how))
KL = {"k": [2, 3, 3, 9], "z": ["p", "q", "r", "s"]}
KLF, kldf = make(KL)
for how in ["inner", "left"]:
    case("join_on_%s" % how, 'unwrap(frame_join_on(%s, %s, ["k"], "%s"))' % (KLF, IRI, how), kldf.join(irdf.set_index("id"), on="k", how=how))
IMR = {"k": [1, 2, 3], "rv": [10, 20, 30]}
IML = {"v": [1.0, 2.0, 3.0]}
IMRF, imr = make(IMR)
IMLF, iml = make(IML)
for how in ["inner", "left", "right", "outer"]:
    case("left_index_right_on_%s" % how, 'unwrap(frame_merge(unwrap(frame_set_index(%s, ["id"])), %s, %s))' % (ILF, IRF, opts(how, left_index=True, right_on=["id"])), ildf.set_index("id").merge(irdf, left_index=True, right_on="id", how=how))
    case("right_index_left_on_%s" % how, 'unwrap(frame_merge(%s, %s, %s))' % (ILF, IRI, opts(how, left_on=["id"], right_index=True)), ildf.merge(irdf.set_index("id"), left_on="id", right_index=True, how=how))

# asof
A = {"t": [1, 5, 10, 12], "x": [1, 2, 3, 4]}
B = {"t": [1, 2, 3, 7, 11], "y": [1, 2, 3, 4, 5]}
AF, adf = make(A)
BF, bdf = make(B)
adfn = adf.assign(t=adf["t"].astype("int64"))
bdfn = bdf.assign(t=bdf["t"].astype("int64"))
for d in ["backward", "forward", "nearest"]:
    for exact in (True, False):
        for tol in (None, 2):
            o = 'asof_with_allow_exact_matches(asof_with_direction(asof_with_on(asof_options(), "t"), "%s"), %s)' % (d, "true" if exact else "false")
            if tol is not None:
                o = "asof_with_tolerance(asof_with_has_tolerance(%s, true), %s)" % (o, repr(float(tol)))
            expected = pd.merge_asof(adfn, bdfn, on="t", direction=d, allow_exact_matches=exact, tolerance=tol)
            expected["y"] = expected["y"].astype("Float64")
            case("asof_%s_%s_%s" % (d, "exact" if exact else "strict", "tol" if tol else "free"), "unwrap(frame_merge_asof(%s, %s, %s))" % (AF, BF, o), expected)
AB = {"t": [1, 5, 10, 12], "g": ["a", "b", "a", "b"], "x": [1, 2, 3, 4]}
BB = {"t": [1, 2, 3, 7, 11], "g": ["a", "b", "a", "b", "a"], "y": [1, 2, 3, 4, 5]}
ABF, abdf = make(AB)
BBF, bbdf = make(BB)
for d in ["backward", "forward", "nearest"]:
    expected = pd.merge_asof(abdf.assign(t=abdf["t"].astype("int64")), bbdf.assign(t=bbdf["t"].astype("int64")), on="t", by="g", direction=d)
    expected["y"] = expected["y"].astype("Float64")
    case("asof_by_%s" % d, 'unwrap(frame_merge_asof(%s, %s, asof_with_direction(asof_with_by(asof_with_on(asof_options(), "t"), ["g"]), "%s")))' % (ABF, BBF, d), expected)
check("asof_unsorted", 'tf_error_code(frame_merge_asof(unwrap(frame_new([column_i64("t", [3, 1])])), %s, asof_with_on(asof_options(), "t"))) == "E_FRAME_VALUE"' % BF)
check("asof_missing_key", 'tf_error_code(frame_merge_asof(unwrap(frame_new([column_i64_opt("t", [Some(1), None])])), %s, asof_with_on(asof_options(), "t"))) == "E_FRAME_VALUE"' % BF)
case("asof_left_on_right_on", 'unwrap(frame_merge_asof(%s, unwrap(frame_rename(%s, "t", "u")), asof_with_right_on(asof_with_left_on(asof_options(), "t"), "u")))' % (AF, BF),
     pd.merge_asof(adfn, bdfn.rename(columns={"t": "u"}), left_on="t", right_on="u").assign(y=lambda d: d["y"].astype("Float64")))
case("asof_float_keys", 'unwrap(frame_merge_asof(%s, %s, asof_with_on(asof_options(), "t")))' % ('unwrap(frame_new([column_f64("t", [1.5, 2.5, 9.0]), column_i64("x", [1, 2, 3])]))', 'unwrap(frame_new([column_f64("t", [1.0, 2.0, 3.0]), column_i64("y", [7, 8, 9])]))'),
     pd.merge_asof(pd.DataFrame({"t": [1.5, 2.5, 9.0], "x": [1, 2, 3]}), pd.DataFrame({"t": [1.0, 2.0, 3.0], "y": [7, 8, 9]}), on="t").assign(x=lambda d: d["x"].astype("Int64"), y=lambda d: d["y"].astype("Int64")))

# ordered
OL = {"t": [1, 5, 10], "g": ["a", "a", "b"], "lv": [1.0, 2.0, 3.0]}
OR_ = {"t": [1, 2, 3, 6, 7], "g": ["a", "b", "a", "a", "b"], "rv": [10, 20, 30, 40, 50]}
OLF, oldf = make(OL)
ORF, ordf = make(OR_)
ol = oldf.assign(t=oldf["t"].astype("int64"))
orr = ordf.assign(t=ordf["t"].astype("int64"))
case("ordered_outer", 'unwrap(frame_merge_ordered(%s, %s, ordered_with_on(ordered_options(), ["t"])))' % (OLF, ORF), pd.merge_ordered(ol, orr, on="t"))
case("ordered_ffill", 'unwrap(frame_merge_ordered(%s, %s, ordered_with_fill_method(ordered_with_on(ordered_options(), ["t"]), "ffill")))' % (OLF, ORF), pd.merge_ordered(ol, orr, on="t", fill_method="ffill"))
case("ordered_inner", 'unwrap(frame_merge_ordered(%s, %s, ordered_with_how(ordered_with_on(ordered_options(), ["t"]), "inner")))' % (OLF, ORF), pd.merge_ordered(ol, orr, on="t", how="inner"))
case("ordered_left_by", 'unwrap(frame_merge_ordered(%s, %s, ordered_with_left_by(ordered_with_on(ordered_options(), ["t"]), ["g"])))' % (OLF, ORF), pd.merge_ordered(ol, orr, on="t", left_by="g"))
case("ordered_left_by_ffill", 'unwrap(frame_merge_ordered(%s, %s, ordered_with_fill_method(ordered_with_left_by(ordered_with_on(ordered_options(), ["t"]), ["g"]), "ffill")))' % (OLF, ORF), pd.merge_ordered(ol, orr, on="t", left_by="g", fill_method="ffill"))

# concat with options
C1 = {"a": [1, 2], "b": [1.5, 2.5], "c": ["x", "y"]}
C2 = {"b": [3.5], "c": ["z"], "d": [True]}
C3 = {"a": [7, 8, 9], "c": ["u", "v", "w"]}
C1F, c1 = make(C1)
C2F, c2 = make(C2)
C3F, c3 = make(C3)
cat = lambda *fs: "[" + ", ".join(fs) + "]"
case("concat_outer", "unwrap(frame_concat_with(%s, concat_options()))" % cat(C1F, C2F, C3F), pd.concat([c1, c2, c3]).reset_index(drop=True))
case("concat_inner", "unwrap(frame_concat_with(%s, concat_with_join(concat_options(), \"inner\")))" % cat(C1F, C2F, C3F), pd.concat([c1, c2, c3], join="inner").reset_index(drop=True))
case("concat_sort", "unwrap(frame_concat_with(%s, concat_with_sort(concat_options(), true)))" % cat(C1F, C2F), pd.concat([c1, c2], sort=True).reset_index(drop=True))
case("concat_promote_int_float", "unwrap(frame_concat_with(%s, concat_options()))" % cat('unwrap(frame_new([column_i64("a", [1, 2])]))', 'unwrap(frame_new([column_f64("a", [2.5])]))'), pd.concat([pd.DataFrame({"a": pd.array([1, 2], dtype="Int64")}), pd.DataFrame({"a": pd.array([2.5], dtype="Float64")})]).reset_index(drop=True))
check("concat_promote_mixed_json", 'column_kind(tf_col(unwrap(frame_concat_with(%s, concat_options())), "a")) == "json"' % cat('unwrap(frame_new([column_i64("a", [1, 2])]))', 'unwrap(frame_new([column_text("a", ["q"])]))'))
case("concat_keys", "unwrap(frame_concat_with(%s, concat_with_keys(concat_options(), [\"one\", \"two\"])))" % cat(C1F, C2F), pd.concat([c1, c2], keys=["one", "two"]).rename_axis(index=["level_0", "level_1"]))
case("concat_keys_names", "unwrap(frame_concat_with(%s, concat_with_names(concat_with_keys(concat_options(), [\"one\", \"two\"]), [\"src\"])))" % cat(C1F, C2F), pd.concat([c1, c2], keys=["one", "two"], names=["src"]).rename_axis(index=["src", "level_1"]))
I1 = 'unwrap(frame_set_index(%s, ["a"]))' % C1F
I3 = 'unwrap(frame_set_index(%s, ["a"]))' % C3F
case("concat_index_kept", "unwrap(frame_concat_with(%s, concat_options()))" % cat(I1, I3), pd.concat([c1.set_index("a"), c3.set_index("a")]))
case("concat_ignore_index", "unwrap(frame_concat_with(%s, concat_with_ignore_index(concat_options(), true)))" % cat(I1, I3), pd.concat([c1.set_index("a"), c3.set_index("a")], ignore_index=True))
check("concat_verify_integrity", 'tf_error_code(frame_concat_with(%s, concat_with_verify_integrity(concat_options(), true))) == "E_FRAME_INDEX"' % cat(I1, I1))
check("concat_verify_ok", 'tf_error_code(frame_concat_with(%s, concat_with_verify_integrity(concat_options(), true))) == "ok"' % cat(I1, I3))
check("concat_empty", "frame_rows(unwrap(frame_concat_with([], concat_options()))) == 0")
# axis 1
J1 = {"a": [1, 2, 3], "x": [1.5, 2.5, 3.5]}
J2 = {"a": [2, 3, 4], "y": ["p", "q", "r"]}
J1F, j1 = make(J1)
J2F, j2 = make(J2)
JI = lambda f: 'unwrap(frame_set_index(%s, ["a"]))' % f
case("concat_columns_outer", "unwrap(frame_concat_columns(%s))" % cat(JI(J1F), JI(J2F)), pd.concat([j1.set_index("a"), j2.set_index("a")], axis=1))
case("concat_columns_inner", "unwrap(frame_concat_with(%s, concat_with_join(concat_with_axis(concat_options(), 1), \"inner\")))" % cat(JI(J1F), JI(J2F)), pd.concat([j1.set_index("a"), j2.set_index("a")], axis=1, join="inner"))
case("concat_columns_positional", "unwrap(frame_concat_columns(%s))" % cat('unwrap(frame_new([column_i64("p", [1, 2, 3])]))', 'unwrap(frame_new([column_text("q", ["u", "v"])]))'),
     pd.concat([pd.DataFrame({"p": pd.array([1, 2, 3], dtype="Int64")}), pd.DataFrame({"q": pd.array(["u", "v"], dtype="str")})], axis=1))
check("concat_columns_clash", 'tf_error_code(frame_concat_columns(%s)) == "E_FRAME_COLUMN"' % cat(JI(J1F), JI(J1F)))

# compare
P = {"a": [1, 2, 3, 4], "b": ["x", "y", "z", "w"], "c": [1.0, 2.0, 3.0, 4.0]}
Q = {"a": [1, 2, 9, 4], "b": ["x", "y", "z", "q"], "c": [1.0, None, 3.0, 4.0]}
PF, pdf = make(P)
QF, qdf = make(Q)
case("compare", "unwrap(frame_compare(%s, %s))" % (PF, QF), pdf.compare(qdf))
case("compare_keep_shape", "unwrap(frame_compare_with(%s, %s, compare_with_keep_shape(compare_options(), true)))" % (PF, QF), pdf.compare(qdf, keep_shape=True))
case("compare_keep_equal", "unwrap(frame_compare_with(%s, %s, compare_with_keep_equal(compare_options(), true)))" % (PF, QF), pdf.compare(qdf, keep_equal=True))
case("compare_keep_both", "unwrap(frame_compare_with(%s, %s, compare_with_keep_equal(compare_with_keep_shape(compare_options(), true), true)))" % (PF, QF), pdf.compare(qdf, keep_shape=True, keep_equal=True))
case("compare_names", "unwrap(frame_compare_with(%s, %s, compare_with_names(compare_options(), \"old\", \"new\")))" % (PF, QF), pdf.compare(qdf, result_names=("old", "new")))
exp0 = pdf.compare(qdf, align_axis=0)
exp0.index.names = ["level_0", "level_1"]
check("compare_rows_shape", "frame_rows(unwrap(frame_compare_with(%s, %s, compare_with_align_axis(compare_options(), 0)))) == %d" % (PF, QF, len(exp0)))
check("compare_rows_levels", 'tf_column_is(tf_col(unwrap(frame_compare_with(%s, %s, compare_with_align_axis(compare_options(), 0))), "level_1"), %s)' % (PF, QF, lit(list(exp0.index.get_level_values(1)))))
check("compare_rows_values", 'tf_column_is(tf_col(unwrap(frame_compare_with(%s, %s, compare_with_align_axis(compare_options(), 0))), "a"), %s)' % (PF, QF, lit(list(exp0["a"]))))
check("compare_identical", "frame_rows(unwrap(frame_compare(%s, %s))) == 0" % (PF, PF))
check("compare_shape_mismatch", 'tf_error_code(frame_compare(%s, %s)) == "E_FRAME_SHAPE"' % (PF, 'unwrap(frame_new([column_i64("a", [1])]))'))

if __name__ == "__main__":
    CASES[:] = [c for c in CASES if c is not None]
    emit("join")
