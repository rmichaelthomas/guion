"""Prints Guion tests for `nested.gu` (list, struct and map accessors) against pandas 3.1.1 with pyarrow
dtypes. Run:  PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_nested.py > /tmp/nested_tests.gu
"""

import pandas as pd
import pyarrow as pa

LISTS = [[1, 2, 3], [4], None, [], [5, 6, 7, 8, 9]]
ser = pd.Series(LISTS, dtype=pd.ArrowDtype(pa.list_(pa.int64())))
G_LIST = ('unwrap(column_from_list("l", array_i64([0, 3, 4, 4, 4, 9]), column_i64("e", [1, 2, 3, 4, 5, 6, 7, 8, 9]), '
          'array_bool([true, true, false, true, true])))')
STRUCT_ROWS = [{"a": 1, "b": "x"}, None, {"a": None, "b": "z"}, {"a": 4, "b": None}]
sser = pd.Series(STRUCT_ROWS, dtype=pd.ArrowDtype(pa.struct([("a", pa.int64()), ("b", pa.string())])))
G_STRUCT = ('unwrap(column_from_struct("s", [column_i64_opt("a", [Some(1), None, None, Some(4)]), '
            'column_text_opt("b", [Some("x"), None, Some("z"), None])], array_bool([true, false, true, true])))')
MAP_ROWS = [[("k", 1), ("j", 2)], None, [], [("j", 5), ("j", 6)]]
mser = pd.Series(MAP_ROWS, dtype=pd.ArrowDtype(pa.map_(pa.string(), pa.int64())))
G_MAP = ('unwrap(column_from_map("m", array_i64([0, 2, 2, 2, 4]), column_text("k", ["k", "j", "j", "j"]), column_i64("v", [1, 2, 5, 6]), '
         'array_bool([true, false, true, true])))')


def g(v):
    return '"' + str(v) + '"'


def shown(v):
    if v is None or v is pd.NA or (isinstance(v, float) and v != v):
        return "NA"
    return str(v)


def lit(series):
    return "[" + ", ".join(g(shown(v)) for v in series) + "]"


CASES = []
CASES.append(("list_len", 'cells(unwrap(column_list_len(%s))) == %s' % (G_LIST, lit(ser.list.len()))))
for i in (0, 1, -1):
    sub = pd.Series([r for r in LISTS if r is None or len(r) > 1 or r == []], dtype=ser.dtype)
    # rows with a missing list only; pyarrow raises for short lists, so test on a fixture of long lists
G_LONG = 'unwrap(column_from_list("l", array_i64([0, 3, 3, 8]), column_i64("e", [1, 2, 3, 5, 6, 7, 8, 9]), array_bool([true, false, true])))'
long = pd.Series([[1, 2, 3], None, [5, 6, 7, 8, 9]], dtype=ser.dtype)
for i in (0, 1, 2, -1, -3):
    CASES.append(("list_get_%s" % str(i).replace("-", "neg"), 'cells(unwrap(column_list_get(%s, %d))) == %s' % (G_LONG, i, lit(long.list[i]))))
CASES.append(("list_get_out_of_range", 'column_error_code(column_list_get(%s, 2)) == "E_FRAME_VALUE"' % G_LIST))
for start, stop, step in [(0, None, 1), (1, None, 1), (1, 3, 1), (0, None, 2), (1, 4, 2), (2, 100, 1), (5, None, 1)]:
    res = ser.list[start:stop:step] if stop is not None else ser.list[start::step]
    got = 'column_list_slice(%s, %d, %s, %d)' % (G_LIST, start, "None" if stop is None else "Some(%d)" % stop, step)
    CASES.append(("list_slice_%d_%s_%d" % (start, stop, step), 'list_cells(unwrap(%s)) == %s' % (got, lit(res.apply(lambda r: "NA" if r is None or r is pd.NA else "[" + ", ".join(str(x) for x in r) + "]")))))
CASES.append(("list_flatten", 'cells(unwrap(column_list_flatten(%s))) == %s' % (G_LIST, lit(ser.list.flatten()))))
CASES.append(("struct_field_a", 'cells(unwrap(column_struct_field(%s, "a"))) == %s' % (G_STRUCT, lit(sser.struct.field("a")))))
CASES.append(("struct_field_b", 'cells(unwrap(column_struct_field(%s, "b"))) == %s' % (G_STRUCT, lit(sser.struct.field("b")))))
CASES.append(("struct_field_at_1", 'cells(unwrap(column_struct_field_at(%s, 1))) == %s' % (G_STRUCT, lit(sser.struct.field(1)))))
CASES.append(("struct_field_neg", 'cells(unwrap(column_struct_field_at(%s, -2))) == %s' % (G_STRUCT, lit(sser.struct.field(0)))))
CASES.append(("struct_kinds", 'map_get(unwrap(column_struct_kinds(%s)), "a") == Some("i64") and map_get(unwrap(column_struct_kinds(%s)), "b") == Some("text")' % (G_STRUCT, G_STRUCT)))
CASES.append(("struct_field_unknown", 'column_error_code(column_struct_field(%s, "zz")) == "E_FRAME_NAME"' % G_STRUCT))
ex = sser.struct.explode()
CASES.append(("struct_explode", 'frame_names(unwrap(column_struct_explode(%s))) == ["a", "b"] and cells(gcol(unwrap(column_struct_explode(%s)), "a")) == %s' % (G_STRUCT, G_STRUCT, lit(ex["a"]))))
CASES.append(("struct_field_path", 'cells(unwrap(column_struct_field_path(%s, ["a"]))) == %s' % (G_STRUCT, lit(sser.struct.field("a")))))
CASES.append(("map_keys", 'list_cells(unwrap(column_map_keys(%s))) == ["[\\"k\\", \\"j\\"]", "NA", "[]", "[\\"j\\", \\"j\\"]"]' % G_MAP))
CASES.append(("map_values", 'list_cells(unwrap(column_map_values(%s))) == ["[1, 2]", "NA", "[]", "[5, 6]"]' % G_MAP))
CASES.append(("map_lookup_j", 'cells(unwrap(column_map_lookup(%s, scalar_text("j")))) == ["2", "NA", "NA", "5"]' % G_MAP))
CASES.append(("map_lookup_k", 'cells(unwrap(column_map_lookup(%s, scalar_text("k")))) == ["1", "NA", "NA", "NA"]' % G_MAP))
CASES.append(("kind_errors", 'column_error_code(column_list_len(column_i64("a", [1]))) == "E_FRAME_KIND" and column_error_code(column_map_keys(%s)) == "E_FRAME_KIND"' % G_LIST))
CASES.append(("from_lists_text", 'list_cells(unwrap(column_from_lists("l", [Some(column_text("e", ["a", "b"])), None, Some(column_text("e", [])), Some(column_text("e", ["c"]))]))) == ["[\\"a\\", \\"b\\"]", "NA", "[]", "[\\"c\\"]"]'))
CASES.append(("from_lists_dates", 'column_kind(column_children(unwrap(column_from_lists("l", [Some(unwrap(column_cast(column_text("e", ["2024-01-02"]), "date")))])))[0]) == "date"'))
CASES.append(("to_struct", 'cells(unwrap(column_struct_field(unwrap(frame_to_struct(unwrap(frame_new([column_i64("a", [1, 2]), column_text("b", ["x", "y"])])), ["a", "b"], "s")), "b"))) == ["x", "y"]'))

if __name__ == "__main__":
    for name, expr in CASES:
        print("fn test_nested_pandas_%s() -> Unit:\n    assert(%s)\n" % (name, expr))
