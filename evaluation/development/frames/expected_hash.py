"""Prints Guion tests for `hash.gu` against pandas 3.1.1 (`hash_array`, `hash_pandas_object`). Run:
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_hash.py > /tmp/hash_tests.gu
"""

import numpy as np
import pandas as pd
from pandas.util import hash_array, hash_pandas_object

CASES = []


def u(values):
    return "[" + ", ".join('"%d"' % int(v) for v in values) + "]"


def opt(values, wrap):
    return "[" + ", ".join("None" if v is None else "Some(%s)" % wrap(v) for v in values) + "]"


def case(name, guion, expected):
    CASES.append((name, "unsigned_text(unwrap(column_hash(%s))) == %s" % (guion, u(expected))))


case("i64", 'column_i64("v", [1, 2, 3, -1, 0, 9223372036854775807, -9223372036854775807])', hash_array(np.array([1, 2, 3, -1, 0, 9223372036854775807, -9223372036854775807])))
case("i64_missing", 'column_i64_opt("v", [Some(1), Some(2), None])', hash_pandas_object(pd.Series([1, 2, None], dtype="Int64"), index=False))
case("f64", 'column_f64("v", [1.5, 0.0, -0.0, 3.14159, -2.5, 1e300])', hash_array(np.array([1.5, 0.0, -0.0, 3.14159, -2.5, 1e300])))
case("f64_missing", 'column_f64_opt("v", [Some(1.5), None, Some(0.0)])', hash_pandas_object(pd.Series([1.5, None, 0.0]), index=False))
case("bool", 'column_bool("v", [true, false, true])', hash_array(np.array([True, False, True])))
case("bool_missing", 'column_bool_opt("v", [Some(true), None, Some(false)])', hash_pandas_object(pd.Series([True, None, False], dtype="boolean"), index=False))
TEXT = ["a", "b", None, "a", "", "hello world, this is longer than eight bytes", "é日本", "0123456789abcdefg"]
case("text", 'column_text_opt("v", %s)' % opt(TEXT, lambda v: '"%s"' % v), hash_pandas_object(pd.Series(TEXT, dtype="str"), index=False))
case("text_object", 'column_text("v", ["a", "b", "a"])', hash_array(np.array(["a", "b", "a"], dtype=object)))
case("category", 'unwrap(column_category(column_text_opt("v", %s), ["a", "b", "c"], false))' % opt(["a", "c", None, "b"], lambda v: '"%s"' % v), hash_pandas_object(pd.Series(pd.Categorical(["a", "c", None, "b"], categories=["a", "b", "c"])), index=False))
case("narrow_i8", 'unwrap(column_narrow_opt("v", "i8", [Some(1), Some(-1), Some(127), Some(-128)]))', hash_array(np.array([1, -1, 127, -128], dtype="int8")))
case("narrow_i32", 'unwrap(column_narrow_opt("v", "i32", [Some(1), Some(-1), Some(2147483647)]))', hash_array(np.array([1, -1, 2147483647], dtype="int32")))
case("narrow_u8", 'unwrap(column_narrow_opt("v", "u8", [Some(1), Some(255), Some(0)]))', hash_array(np.array([1, 255, 0], dtype="uint8")))
case("narrow_u64", 'unwrap(column_narrow_opt("v", "u64", [Some(1), Some(9223372036854775807)]))', hash_array(np.array([1, 9223372036854775807], dtype="uint64")))
case("f32", 'unwrap(column_narrow_opt("v", "f32", [Some(1.5), Some(-2.25), Some(0.0)]))' if False else 'unwrap(column_cast(column_f64("v", [1.5, -2.25, 0.0, 100.125]), "f32"))', hash_array(np.array([1.5, -2.25, 0.0, 100.125], dtype="float32")))
TS = ["2024-01-01 00:00:00", "2024-01-03 12:30:45", None, "1969-12-31 23:59:59"]
case("timestamp", 'unwrap(column_cast(column_text_opt("v", %s), "timestamp"))' % opt(TS, lambda v: '"%sZ"' % v.replace(" ", "T")), hash_pandas_object(pd.Series(pd.to_datetime(TS)), index=False))
case("duration", 'column_duration_opt("v", [Some(1000000), Some(-5), Some(0)])', hash_array(np.array([1000000, -5, 0], dtype="timedelta64[us]")))

df = pd.DataFrame({"a": [1, 2, 3], "b": ["x", "y", None], "c": [1.5, 2.5, 3.5]})
GDF = 'unwrap(frame_new([column_i64("a", [1, 2, 3]), column_text_opt("b", [Some("x"), Some("y"), None]), column_f64("c", [1.5, 2.5, 3.5])]))'
df["a"] = df["a"].astype("Int64")
df["b"] = df["b"].astype("str")
CASES.append(("rows_all", "unsigned_text(unwrap(frame_hash_rows(%s, []))) == %s" % (GDF, u(hash_pandas_object(df, index=False)))))
CASES.append(("rows_two", 'unsigned_text(unwrap(frame_hash_rows(%s, ["a", "c"]))) == %s' % (GDF, u(hash_pandas_object(df[["a", "c"]], index=False)))))
CASES.append(("rows_one", 'unsigned_text(unwrap(frame_hash_rows(%s, ["a"]))) == %s' % (GDF, u(hash_pandas_object(df[["a"]], index=False)))))
CASES.append(("error", 'hash_code(column_hash(column_list_i64("l", [[1]]))) == "E_FRAME_KIND"'))

if __name__ == "__main__":
    print('''fn unsigned_text(values: Array[i64]) -> List[Text]:
    var out: List[Text] = []
    for value in array_to_list(values):
        set out = list_push(out, int_to_text(int_to_unsigned(value, 64)))
    return out

fn hash_code(result: Result[Array[i64], StdError]) -> Text:
    match result:
        Ok(done):
            return "ok"
        Err(problem):
            return problem.code
''')
    for name, expr in CASES:
        print("fn test_hash_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))
