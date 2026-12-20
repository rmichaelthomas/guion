"""Parquet files that hold NaN and infinity, written by pyarrow, and packages/frames/tests_parquet_nan.gu.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore generate_parquet_nan.py

A NaN in a float column reads as a missing value (as it is in pandas); an infinity in a present row is E_PARQUET_VALUE naming the
column and the first row. The expected cells are what pyarrow holds with each NaN as `NA`.
"""

import os
import shutil

import pyarrow as pa
import pyarrow.parquet as pq

HERE = os.path.dirname(os.path.abspath(__file__))
PKG = os.path.abspath(os.path.join(HERE, "..", "..", "..", "packages", "frames"))
FIX = os.path.join(PKG, "fixtures", "parquet_nan")
shutil.rmtree(FIX, ignore_errors=True)
os.makedirs(FIX)
nan, inf = float("nan"), float("inf")
TESTS = []


def g(text):
    return '"' + str(text).replace("\\", "\\\\").replace('"', '\\"') + '"'


def lst(items):
    return "[" + ", ".join(g(x) for x in items) + "]"


def cell(v):
    if v is None or (isinstance(v, float) and v != v):
        return "NA"
    if isinstance(v, float):
        return repr(v)
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, dict):
        return "{" + ", ".join("%s: %s" % (k, cell(x)) for k, x in v.items()) + "}"
    if isinstance(v, list):
        return "[" + ", ".join(cell(x) for x in v) + "]"
    return str(v)


def kind(t):
    if pa.types.is_floating(t):
        return "f64"
    if pa.types.is_integer(t):
        return "i64"
    if pa.types.is_list(t):
        return "list"
    if pa.types.is_struct(t):
        return "struct"
    return "text"


def dump(table, rows=None):
    lines = ["index="]
    for name in table.column_names:
        values = table.column(name).to_pylist()
        if rows is not None:
            values = [values[i] for i in rows]
        lines.append("%s[%s]:%s" % (name, kind(table.schema.field(name).type), "|".join(cell(v) for v in values)))
    return lines


def add(name, call, lines=None, code=None, contains=None):
    TESTS.append((name, call, lines, code, contains))


def write(name, table, **kw):
    path = os.path.join(FIX, name + ".parquet")
    pq.write_table(table, path, **kw)
    return "fixtures/parquet_nan/" + name + ".parquet"


# NaN in every float width, nulls beside NaN, dictionary and plain encodings, several pages and row groups
t = pa.table({"d": pa.array([1.5, nan, None, -2.0, nan, 7.0], pa.float64()), "s": pa.array([1.5, nan, None, 2.25, nan, 7.0], pa.float32()),
              "h": pa.array([1.5, nan, None, 2.0, nan, 0.5], pa.float16()), "k": pa.array([1, 2, 3, 4, 5, 6], pa.int64())})
for label, kw in (("plain", {"use_dictionary": False}), ("dictionary", {"use_dictionary": True}), ("groups", {"row_group_size": 2}), ("snappy_v2", {"data_page_version": "2.0", "compression": "zstd"})):
    p = write("nan_" + label, t, **kw)
    add("nan_" + label, 'frame_read_parquet("%s")' % p, dump(t))
    add("nan_%s_one_column" % label, 'frame_read_parquet_columns("%s", ["k", "d"])' % p, dump(t.select(["k", "d"])))
p = write("only_nan", pa.table({"d": pa.array([nan, nan, nan], pa.float64()), "k": pa.array([1, 2, 3], pa.int64())}), row_group_size=2)
add("only_nan", 'frame_read_parquet("%s")' % p, ["index=", "d[f64]:NA|NA|NA", "k[i64]:1|2|3"])
# filters: a missing row matches nothing, and no row group is skipped because of NaN
f = pa.table({"d": pa.array([1.0, nan, 3.0, nan, nan, 6.0, 7.0, nan], pa.float64()), "k": pa.array(range(8), pa.int64())})
p = write("filter_groups", f, row_group_size=2)
for op, name, arg, want in ((">", "gt", 2.5, lambda v: v > 2.5), ("<", "lt", 6.5, lambda v: v < 6.5), ("==", "eq", 3.0, lambda v: v == 3.0),
                            ("!=", "ne", 3.0, lambda v: v != 3.0), (">=", "ge", 1.0, lambda v: v >= 1.0)):
    rows = [i for i, v in enumerate(f.column("d").to_pylist()) if v == v and want(v)]
    add("filter_" + name, 'frame_read_parquet_filtered("%s", [[parquet_filter_float("d", "%s", %r)]])' % (p, op, arg), dump(f, rows))
add("row_groups_option", 'frame_read_parquet_options("%s", parquet_read_with_row_groups(parquet_read_options(), [1, 3]))' % p, dump(f, [2, 3, 6, 7]))
# infinity
for label, values in (("positive", [1.0, 2.0, inf]), ("negative", [-inf, 2.0, 3.0]), ("after_nan", [nan, 2.0, -inf]), ("masked", None)):
    if values is None:
        tt = pa.table({"d": pa.array([inf, 2.0, 3.0], mask=pa.array([True, False, False]), type=pa.float64()), "k": pa.array([1, 2, 3], pa.int64())})
        p = write("inf_masked", tt)
        add("inf_masked_is_missing", 'frame_read_parquet("%s")' % p, ["index=", "d[f64]:NA|2.0|3.0", "k[i64]:1|2|3"])
        continue
    tt = pa.table({"d": pa.array(values, pa.float64()), "k": pa.array([1, 2, 3], pa.int64())})
    p = write("inf_" + label, tt)
    row = [i for i, v in enumerate(values) if v in (inf, -inf)][0]
    add("inf_" + label, 'frame_read_parquet("%s")' % p, None, "E_PARQUET_VALUE", ["`d`", "row %d" % row, "infinity"])
    add("inf_%s_other_column" % label, 'frame_read_parquet_columns("%s", ["k"])' % p, ["index=", "k[i64]:1|2|3"])
# nested
n = pa.table({"l": pa.array([[1.0, nan], None, [nan], [2.0, 3.0, nan, 4.0]], pa.list_(pa.float64())),
              "st": pa.array([{"a": nan, "b": 1.0}, None, {"a": 2.0, "b": nan}, {"a": 3.0, "b": 4.0}], pa.struct([("a", pa.float64()), ("b", pa.float64())])),
              "m": pa.array([[("x", nan)], None, [("y", 2.0)], []], pa.map_(pa.string(), pa.float64()))})
p = write("nested", n)
add("nested_nan", 'frame_read_parquet_columns("%s", ["l", "st"])' % p, dump(n.select(["l", "st"])))
# an infinity inside a nested column names the top-level column and its row (the row of the table, not the position among the values)
ni = pa.table({"l": pa.array([[1.0, 2.0], None, [3.0], [4.0, inf]], pa.list_(pa.float64()))})
p = write("nested_inf", ni)
add("nested_inf", 'frame_read_parquet("%s")' % p, None, "E_PARQUET_VALUE", ["`l`", "row 3", "infinity"])
p = write("nested_inf_groups", ni, row_group_size=2)
add("nested_inf_groups", 'frame_read_parquet("%s")' % p, None, "E_PARQUET_VALUE", ["`l`", "row 3", "infinity"])
si = pa.table({"s": pa.array([{"x": 1.0}, {"x": 2.0}, None, {"x": -inf}], pa.struct([("x", pa.float64())]))})
p = write("struct_inf", si)
add("struct_inf", 'frame_read_parquet("%s")' % p, None, "E_PARQUET_VALUE", ["`s`", "row 3", "infinity"])
mi = pa.table({"m": pa.array([[("a", 1.0)], [("b", 2.0), ("c", 3.0)], [("d", inf)]], pa.map_(pa.string(), pa.float64()))})
p = write("map_inf", mi)
add("map_inf", 'frame_read_parquet("%s")' % p, None, "E_PARQUET_VALUE", ["`m`", "row 2", "infinity"])
# a dataset: one partition holds NaN
os.makedirs(os.path.join(FIX, "ds", "part=a"))
os.makedirs(os.path.join(FIX, "ds", "part=b"))
pq.write_table(pa.table({"d": pa.array([1.0, nan], pa.float64())}), os.path.join(FIX, "ds", "part=a", "0.parquet"))
pq.write_table(pa.table({"d": pa.array([nan, 4.0], pa.float64())}), os.path.join(FIX, "ds", "part=b", "0.parquet"))
add("dataset_nan", 'frame_read_parquet_dataset("fixtures/parquet_nan/ds", parquet_read_options())', ["index=", "d[f64]:1.0|NA|NA|4.0", "part[category]:a|a|b|b"])


def emit():
    out = ['# Generated by evaluation/development/frames/generate_parquet_nan.py (pyarrow): Parquet files with NaN and infinity. Do not edit.', "",
           'import "src/lib.gu"', 'import "std:text"', "", "fn main() -> Int:", "    return 0", "",
           "fn cells_of(column: Column) -> List[Text]:", "    var out: List[Text] = []", "    var row = 0", "    while row < column_len(column):",
           "        set out = list_push(out, column_cell_text(column, row))", "        set row = row + 1", "    return out", "",
           "fn dump(frame: Frame) -> List[Text]:", '    var lines: List[Text] = ["index=" + text_join(frame_index_names(frame), ",")]',
           "    for column in frame_columns(frame):", '        set lines = list_push(lines, column_name(column) + "[" + column_kind(column) + "]:" + text_join(cells_of(column), "|"))',
           "    return lines", "",
           "fn expect(got: Result[Frame, StdError], want: List[Text]) -> Unit:", "    match got:", "        Ok(frame):",
           "            assert(dump(frame) == want)", "        Err(problem):", "            assert(false)", "",
           "fn expect_error(got: Result[Frame, StdError], code: Text, parts: List[Text]) -> Unit:", "    match got:", "        Ok(frame):", "            assert(false)",
           "        Err(problem):", "            assert(problem.code == code)", "            for part in parts:", "                assert(text_contains(problem.message, part))"]
    for name, call, lines, code, contains in TESTS:
        out += ["", "fn test_%s() -> Unit:" % name]
        if code:
            out.append("    expect_error(%s, %s, %s)" % (call, g(code), lst(contains)))
        else:
            out.append("    expect(%s, %s)" % (call, lst(lines)))
    open(os.path.join(PKG, "tests_parquet_nan.gu"), "w").write("\n".join(out) + "\n")
    print(len(TESTS), "tests")


emit()
