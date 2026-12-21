"""Generates the pandas HDF5 fixtures (packages/frames/fixtures/binary/hdf5/pandas) with pandas 3.1.1 and PyTables 3.11.1, and
packages/frames/tests_hdf5_pandas.gu: each test reads a key of a fixture and compares the frame with the one pandas reads.
Run it with the venv of this directory. Do not edit the generated file."""
import os
import sys
import warnings

import numpy as np
import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402

warnings.simplefilter("ignore")

OUT = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "pandas")
os.makedirs(OUT, exist_ok=True)
cases = c.Cases("the pandas HDF5 fixtures", "expected_hdf5_pandas.py")


def kind_cells(series):
    d = series.dtype
    if isinstance(d, pd.PeriodDtype):
        return "period", ["NA" if v is pd.NaT else str(v) for v in series]
    if isinstance(d, pd.DatetimeTZDtype):
        series = series.dt.tz_convert("UTC").dt.tz_localize(None)
    k = c.kind_of(series)
    if k == "i64" and pd.api.types.is_integer_dtype(d):
        k = {"int8": "i8", "int16": "i16", "int32": "i32", "uint8": "u8", "uint16": "u16", "uint32": "u32", "uint64": "u64"}.get(d.name, "i64")
    if k == "f64" and d == np.float32:
        k = "f32"
    if k == "duration":
        return k, ["NA" if v is pd.NaT else str(v) for v in series]
    if k == "f32":
        return k, ["NA" if v != v else repr(float(np.float32(v))) if False else np.format_float_positional(np.float32(v), unique=True, trim="0") for v in series]
    if k == "json":
        return k, [c.jcell(v) for v in series]
    return k, [c.cell(v) for v in series]


def lines_of(obj):
    df = obj.to_frame() if isinstance(obj, pd.Series) else obj
    if isinstance(obj, pd.Series) and obj.name is None:
        df = obj.to_frame(name="0")
    names = list(df.index.names)
    plain = (len(names) == 1 and names[0] is None and not isinstance(df.index, pd.MultiIndex) and pd.api.types.is_integer_dtype(df.index.dtype)
             and list(df.index) == list(range(len(df))))
    lines = []
    cols = []
    idx_names = []
    if not plain:
        for i, n in enumerate(names):
            n = "__index_level_%d__" % i if n is None else n
            idx_names.append(n)
            vals = df.index.get_level_values(i)
            cols.append((n, pd.Series(vals, index=range(len(df)))))
    lines.append("index=" + ",".join(idx_names))
    for n in df.columns:
        cols.append((str(n), pd.Series(df[n].values if not isinstance(df[n].dtype, pd.CategoricalDtype) else df[n].array, index=range(len(df)))))
    for n, s in cols:
        k, cells = kind_cells(s)
        lines.append("%s[%s]:%s" % (n, k, "|".join(cells)))
    return lines


def put(fname, key, obj, call_extra="", fmt="fixed", **kw):
    path = os.path.join(OUT, fname)
    with pd.HDFStore(path, mode="a") as store:
        store.put(key, obj, format=fmt, **kw)
    return path


def case(name, fname, key, obj_read):
    cases.case_lines(name, 'frame_read_hdf("fixtures/binary/hdf5/pandas/%s", "%s")' % (fname, key), lines_of(obj_read))


def main():
    for f in os.listdir(OUT):
        os.remove(os.path.join(OUT, f))
    rng = np.random.default_rng(5)

    def store_case(name, fname, obj, fmt="fixed", **kw):
        put(fname, name, obj, fmt=fmt, **kw)
        with pd.HDFStore(os.path.join(OUT, fname), mode="r") as s:
            got = s.get(name)
        case(("%s_%s" % (fname.split(".")[0], name)), fname, name, got)
        print("%-24s %9d" % (name, os.path.getsize(os.path.join(OUT, fname))))

    # ---- fixed ----
    F = "fixed.h5"
    base = pd.DataFrame({"a": [1, 2, 3], "b": [1.5, np.nan, 2.5], "s": ["x", "yy", None], "t": pd.to_datetime(["2020-01-01", "2020-01-02", None]),
                         "f": [True, False, True], "d": pd.to_timedelta([1, 2, 3], unit="s")}, index=pd.Index(["r1", "r2", "r3"], name="k"))
    store_case("basic", F, base)
    store_case("range", F, pd.DataFrame({"x": [1, 2, 3]}))
    store_case("int_index", F, pd.DataFrame({"x": [1.5, 2.5]}, index=pd.Index([10, 20], name="n")))
    store_case("float_index", F, pd.DataFrame({"x": [1, 2]}, index=pd.Index([0.5, 1.5])))
    store_case("dt_tz_index", F, pd.DataFrame({"x": [1, 2]}, index=pd.date_range("2020-01-01", periods=2, tz="UTC", name="when")))
    store_case("dt_tz_zone", F, pd.DataFrame({"x": [1, 2]}, index=pd.date_range("2020-03-28", periods=2, tz="Europe/Paris", freq="D")))
    store_case("dt_naive_index", F, pd.DataFrame({"x": [1, 2]}, index=pd.date_range("2020-01-01", periods=2, freq="h")))
    store_case("period_index", F, pd.DataFrame({"x": [1, 2]}, index=pd.period_range("2020-01", periods=2, freq="M")))
    store_case("td_index", F, pd.DataFrame({"x": [1, 2]}, index=pd.to_timedelta([1, 2], unit="D")))
    store_case("multi", F, pd.DataFrame({"x": [1, 2]}, index=pd.MultiIndex.from_tuples([("a", 1), ("b", 2)], names=["p", "q"])))
    store_case("multi_unnamed", F, pd.DataFrame({"x": [1, 2]}, index=pd.MultiIndex.from_tuples([("a", 1), ("b", 2)])))
    store_case("series_float", F, pd.Series([1.5, 2.5], name="v", index=["a", "b"]))
    store_case("series_unnamed", F, pd.Series([1, 2, 3]))
    store_case("narrow", F, pd.DataFrame({"i8": np.array([1, -2], dtype="i1"), "u16": np.array([1, 65535], dtype="u2"), "f4": np.array([1.5, 2.25], dtype="f4"), "u64": np.array([1, 2 ** 63 + 5], dtype="u8")}))
    store_case("empty_cols", F, pd.DataFrame(index=pd.Index(["a", "b"], name="k")))
    store_case("empty_rows", F, pd.DataFrame({"x": pd.Series([], dtype="int64"), "y": pd.Series([], dtype="float64")}))
    store_case("tz_col", F, pd.DataFrame({"t": pd.date_range("2020-06-01", periods=2, tz="US/Eastern")}))
    store_case("unicode", F, pd.DataFrame({"s": [1.5, 2.5]}, index=["é", "日本"]))
    store_case("mixed_object", F, pd.DataFrame({"m": pd.Series([1, "a", 2.5], dtype=object)}))
    store_case("wide", F, pd.DataFrame(rng.integers(0, 100, size=(5, 40)), columns=["c%d" % i for i in range(40)]))
    store_case("many_rows", F, pd.DataFrame({"a": np.arange(3000), "b": rng.random(3000)}))
    store_case("bool_series", F, pd.Series([True, False, True], name="b"))

    # ---- table ----
    T = "table.h5"
    big_idx = dict(index=False)

    def tcase(name, df, **kw):
        kw = dict(kw)
        kw.setdefault("index", False)
        put(T, name, df, fmt="table", **kw)
        with pd.HDFStore(os.path.join(OUT, T), mode="r") as s:
            got = s.get(name)
        case("table_" + name, T, name, got)

    tcase("basic", base, data_columns=["a"])
    tcase("range", pd.DataFrame({"x": [1, 2, 3], "y": [0.5, 1.5, 2.5]}))
    cat = pd.DataFrame({"c": pd.Categorical(["u", "v", "u", None]), "o": pd.Categorical(["a", "b", "a", "b"], ordered=True), "n": [1, 2, 3, 4]})
    tcase("category", cat)
    tcase("category_dc", cat, data_columns=True)
    tcase("multi", pd.DataFrame({"x": [1, 2]}, index=pd.MultiIndex.from_tuples([("a", 1), ("b", 2)], names=["p", "q"])))
    tcase("multi_unnamed", pd.DataFrame({"x": [1, 2]}, index=pd.MultiIndex.from_tuples([("a", 1), ("b", 2)])))
    tcase("dt_tz", pd.DataFrame({"t": pd.date_range("2020-03-28", periods=2, tz="Europe/Paris"), "u": pd.date_range("2020", periods=2, tz="UTC"), "n": pd.date_range("2020", periods=2)},
                              index=pd.date_range("2021", periods=2, tz="UTC", name="when")))
    tcase("td_period", pd.DataFrame({"d": pd.to_timedelta([1, 2], unit="s"), "p": pd.period_range("2020-01", periods=2, freq="M")}))
    tcase("period_index", pd.DataFrame({"x": [1, 2]}, index=pd.period_range("2020-01", periods=2, freq="D")))
    tcase("str_min", pd.DataFrame({"s": ["a", None, "ccc"]}), min_itemsize={"s": 10}, nan_rep="NULL", data_columns=True)
    tcase("str_nan", pd.DataFrame({"s": ["a", None, "nan"], "t": ["x", "y", None]}))
    tcase("narrow", pd.DataFrame({"f4": np.array([1.5, 2.25], dtype="f4"), "u8": np.array([1, 255], dtype="u1"), "i2": np.array([1, -2], dtype="i2"), "u64": np.array([1, 2 ** 63 + 5], dtype="u8"), "b": [True, False]}))
    tcase("series", pd.Series([1.5, 2.5, 3.5], name="v", index=pd.Index(["a", "b", "c"], name="k")))
    tcase("series_unnamed", pd.Series([1, 2, 3]))
    tcase("unicode", pd.DataFrame({"s": ["héllo", "中文", None]}, index=["é", "日本", "z"]), data_columns=True)
    tcase("float_nan", pd.DataFrame({"a": [1.5, np.nan, 3.5], "b": [np.nan, np.nan, np.nan]}))
    tcase("wide", pd.DataFrame(rng.integers(0, 100, size=(5, 40)), columns=["c%d" % i for i in range(40)]), data_columns=["c3", "c7"])
    tcase("many_rows", pd.DataFrame({"a": np.arange(3000), "b": rng.random(3000), "s": ["k%d" % (i % 7) for i in range(3000)]}), data_columns=["a", "s"])
    tcase("zlib", pd.DataFrame({"a": np.arange(2000), "b": np.arange(2000) * 0.5}), complevel=6, complib="zlib")
    tcase("bzip2", pd.DataFrame({"a": np.arange(2000), "b": np.arange(2000) * 0.5}), complevel=6, complib="bzip2")
    tcase("lzo", pd.DataFrame({"a": np.arange(2000), "b": np.arange(2000) * 0.5}), complevel=6, complib="lzo")
    tcase("blosc", pd.DataFrame({"a": np.arange(2000), "b": np.arange(2000) * 0.5}), complevel=6, complib="blosc")
    for lib in ("blosc:blosclz", "blosc:lz4", "blosc:lz4hc", "blosc:zlib", "blosc:zstd", "blosc2:blosclz", "blosc2:lz4", "blosc2:zstd"):
        tcase("c_" + lib.replace(":", "_"), pd.DataFrame({"a": np.arange(2000), "b": np.arange(2000) * 0.5, "s": ["k%d" % (i % 9) for i in range(2000)]}), complevel=5, complib=lib)
    with pd.HDFStore(os.path.join(OUT, T), mode="a", fletcher32=True, complevel=3, complib="zlib") as s:
        fl = pd.DataFrame({"a": np.arange(500)})
        s.put("fletcher", fl, format="table", index=False)
        got = s.get("fletcher")
    case("table_fletcher", T, "fletcher", got)

    # appended in two steps
    path = os.path.join(OUT, T)
    part1 = pd.DataFrame({"a": [1, 2], "s": ["x", "y"]}, index=pd.Index([10, 11], name="k"))
    part2 = pd.DataFrame({"a": [3], "s": ["zzz"]}, index=pd.Index([12], name="k"))
    with pd.HDFStore(path, mode="a") as s:
        s.append("appended", part1, min_itemsize={"s": 5}, index=False)
        s.append("appended", part2, index=False)
        got = s.get("appended")
    case("table_appended", T, "appended", got)

    cases.write(os.path.join(c.PKG, "tests_hdf5_pandas.gu"), imports=("src/lib.gu", "std:text", "std:fs"))


if __name__ == "__main__":
    main()
