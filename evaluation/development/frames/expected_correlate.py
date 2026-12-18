"""Prints Guion tests for `correlate.gu` against pandas 3.1.1. Run:
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_correlate.py > /tmp/correlate_tests.gu
"""

import numpy as np
import pandas as pd

CASES = []


def f(v):
    return "None" if v is None or v != v else "Some(%r)" % float(v)


def col(name, values):
    return 'column_f64_opt("%s", [%s])' % (name, ", ".join("None" if v is None else "Some(%r)" % v for v in values))


X = [1.0, 2.0, 3.5, None, 5.0, 7.0, 8.5, 9.0, 12.0, 4.0]
Y = [2.0, 1.5, 4.0, 6.0, None, 6.5, 9.0, 8.0, 15.0, 3.0]
TIES_X = [1.0, 2.0, 2.0, 3.0, 3.0, 3.0, 4.0, 5.0]
TIES_Y = [5.0, 4.0, 4.0, 4.0, 2.0, 1.0, 1.0, 0.0]
sx, sy = pd.Series(X), pd.Series(Y)
tx, ty = pd.Series(TIES_X), pd.Series(TIES_Y)
for method in ("pearson", "spearman", "kendall"):
    CASES.append(("corr_%s" % method, 'near_opt(unwrap(column_corr(%s, %s, "%s")), %s)' % (col("x", X), col("y", Y), method, f(sx.corr(sy, method=method)))))
    CASES.append(("corr_ties_%s" % method, 'near_opt(unwrap(column_corr(%s, %s, "%s")), %s)' % (col("x", TIES_X), col("y", TIES_Y), method, f(tx.corr(ty, method=method)))))
    for mp in (3, 9, 10):
        CASES.append(("corr_min_%s_%d" % (method, mp), 'near_opt(unwrap(column_corr_with(%s, %s, "%s", %d)), %s)' % (col("x", X), col("y", Y), method, mp, f(sx.corr(sy, method=method, min_periods=mp)))))
CASES.append(("corr_constant", 'near_opt(unwrap(column_corr(%s, %s, "pearson")), %s)' % (col("x", [1.0, 1.0, 1.0]), col("y", [1.0, 2.0, 3.0]), f(pd.Series([1.0, 1.0, 1.0]).corr(pd.Series([1.0, 2.0, 3.0]))))))
for ddof in (0, 1, 2):
    CASES.append(("cov_ddof%d" % ddof, 'near_opt(unwrap(column_cov(%s, %s, %d)), %s)' % (col("x", X), col("y", Y), ddof, f(sx.cov(sy, ddof=ddof)))))
for mp in (2, 9, 10):
    CASES.append(("cov_min_%d" % mp, 'near_opt(unwrap(column_cov_with(%s, %s, 1, %d)), %s)' % (col("x", X), col("y", Y), mp, f(sx.cov(sy, min_periods=mp)))))
for lag in (1, 2, -1, 3):
    CASES.append(("autocorr_%s" % str(lag).replace("-", "neg"), 'near_opt(unwrap(column_autocorr(%s, %d)), %s)' % (col("y", Y), lag, f(sy.autocorr(lag)))))
CASES.append(("corr_int_bool", 'near_opt(unwrap(column_corr(column_i64("a", [1, 2, 3, 4]), column_bool("b", [false, false, true, true]), "pearson")), %s)' % f(pd.Series([1, 2, 3, 4]).corr(pd.Series([False, False, True, True]).astype(int)))))
CASES.append(("corr_errors", 'corr_code(column_corr(column_text("t", ["a", "b"]), column_f64("v", [1.0, 2.0]), "pearson")) == "E_FRAME_KIND" and corr_code(column_corr(column_f64("v", [1.0, 2.0]), column_f64("w", [1.0]), "pearson")) == "E_FRAME_SHAPE" and corr_code(column_corr(column_f64("v", [1.0, 2.0]), column_f64("w", [1.0, 2.0]), "mean")) == "E_FRAME_VALUE"'))

DF = pd.DataFrame({"a": X, "b": Y, "c": [3.0, 1.0, 4.0, 1.0, 5.0, 9.0, 2.0, 6.0, 5.0, 3.0], "t": list("abcdefghij")})
GDF = 'unwrap(frame_new([%s, %s, %s, column_text("t", ["a", "b", "c", "d", "e", "f", "g", "h", "i", "j"])]))' % (col("a", X), col("b", Y), col("c", [3.0, 1.0, 4.0, 1.0, 5.0, 9.0, 2.0, 6.0, 5.0, 3.0]))
num = DF[["a", "b", "c"]]
for method in ("pearson", "spearman", "kendall"):
    c = num.corr(method=method)
    for name in ("a", "b", "c"):
        CASES.append(("frame_corr_%s_%s" % (method, name), 'close_opt_cells(gcol(unwrap(frame_corr(%s, "%s", 1)), "%s"), [%s])' % (GDF, method, name, ", ".join('"%s"' % ("NA" if v != v else repr(float(v))) for v in c[name]))))
for ddof in (0, 1):
    c = num.cov(ddof=ddof)
    for name in ("a", "b"):
        CASES.append(("frame_cov_d%d_%s" % (ddof, name), 'close_opt_cells(gcol(unwrap(frame_cov(%s, 1, %d)), "%s"), [%s])' % (GDF, ddof, name, ", ".join('"%s"' % ("NA" if v != v else repr(float(v))) for v in c[name]))))
CASES.append(("frame_corr_names", 'cells(gcol(unwrap(frame_corr(%s, "pearson", 1)), "column")) == ["a", "b", "c"]' % GDF))
OTHER = pd.DataFrame({"a": [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0], "c": [9.0, 7.0, 8.0, 5.0, 6.0, 3.0, 4.0, 1.0, 2.0, 0.0], "z": [1.0] * 10})
GOTHER = 'unwrap(frame_new([%s, %s, column_f64("z", [1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0, 1.0])]))' % (col("a", [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0]), col("c", [9.0, 7.0, 8.0, 5.0, 6.0, 3.0, 4.0, 1.0, 2.0, 0.0]))
cw = num.corrwith(OTHER)
CASES.append(("corrwith_names", 'cells(gcol(unwrap(frame_corrwith(%s, %s, "pearson")), "column")) == [%s]' % (GDF, GOTHER, ", ".join('"%s"' % n for n in cw.index))))
CASES.append(("corrwith_values", 'close_opt_cells(gcol(unwrap(frame_corrwith(%s, %s, "pearson")), "value"), [%s])' % (GDF, GOTHER, ", ".join('"%s"' % ("NA" if v != v else repr(float(v))) for v in cw))))

if __name__ == "__main__":
    print('''fn corr_code(result: Result[Option[Float64], StdError]) -> Text:
    match result:
        Ok(done):
            return "ok"
        Err(problem):
            return problem.code

fn close_opt_cells(column: Column, expected: List[Text]) -> Bool:
    return close_cells(column, expected)
''')
    for name, expr in CASES:
        print("fn test_correlate_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))
