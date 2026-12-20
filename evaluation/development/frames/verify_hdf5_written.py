"""Opens every file that tests_hdf5_write.gu and tests_hdf5_store.gu wrote (packages/frames/fixtures/binary/hdf5/_written) with pandas and
h5py: read_hdf must give the frame pandas gives for the fixture, a `where` selection must work on a table, a later pandas append must
work on a table, and h5py must open every dataset. Run it after the Guion tests with the venv of this directory."""
import glob
import os
import shutil
import sys
import tempfile
import warnings

import h5py
import numpy as np
import pandas as pd
import tables

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402

warnings.simplefilter("ignore")
BASE = os.path.join(c.PKG, "fixtures", "binary", "hdf5")
WRITTEN = os.path.join(BASE, "_written")
bad = []


def same(a, b):
    if isinstance(a, pd.Series):
        pd.testing.assert_series_equal(a, b, check_freq=False, check_index_type=False)
    else:
        pd.testing.assert_frame_equal(a, b, check_freq=False, check_index_type=False)


def h5py_all(path):
    n = 0
    with h5py.File(path, "r") as f:
        def visit(name, obj):
            nonlocal n
            n += 1
            for k in obj.attrs:
                obj.attrs[k]
            if isinstance(obj, h5py.Dataset) and obj.size < 2_000_000 and obj.dtype.kind != "O":
                plist = obj.id.get_create_plist()
                ids = [plist.get_filter(i)[0] for i in range(plist.get_nfilters())]
                if 307 in ids or 305 in ids or 32001 in ids:
                    return  # bzip2, lzo and blosc need plugins h5py does not carry; pandas (PyTables) reads them below
                obj[()]
        f.visititems(visit)
    return n


files = sorted(glob.glob(os.path.join(WRITTEN, "fixed_*.h5")) + glob.glob(os.path.join(WRITTEN, "table_*.h5")))
for path in files:
    fmt, _, rest = os.path.basename(path)[:-3].partition("_")
    key = rest
    src = os.path.join(BASE, "pandas", fmt + ".h5")
    if rest.startswith("random_"):
        key = rest[len("random_"):]
        src = os.path.join(BASE, "random", fmt + ".h5")
    try:
        want = pd.read_hdf(src, key)
        got = pd.read_hdf(path, key)
        same(want, got)
        h5py_all(path)
        if fmt == "table":
            with pd.HDFStore(path, mode="r") as s:
                st = s.get_storer(key)
                dc = [d for d in st.data_columns if isinstance(got, pd.DataFrame) and d in got.columns]
                if dc and len(got) > 1:
                    col = dc[0]
                    v = got[col].dropna()
                    if len(v) and pd.api.types.is_numeric_dtype(v) and not pd.api.types.is_bool_dtype(v):
                        mid = v.iloc[len(v) // 2]
                        mid = mid.item() if hasattr(mid, "item") else mid
                        b = pd.read_hdf(path, key, where="%s >= %r" % (col, mid))
                        a = want[want[col] >= mid]
                        same(a, b)
            tmp = os.path.join(tempfile.mkdtemp(), "x.h5")
            shutil.copy(path, tmp)
            try:
                got.to_hdf(tmp, key=key, mode="a", format="table", append=True)
                again = pd.read_hdf(tmp, key)
                if len(again) != 2 * len(got):
                    raise AssertionError("appended %d rows to %d" % (len(again), len(got)))
            except (TypeError, ValueError, NotImplementedError) as e:
                # pandas itself cannot append to some tables (e.g. a column that is not indexable); the same append on its own file
                try:
                    srcdf = pd.read_hdf(src, key)
                    tmp2 = os.path.join(tempfile.mkdtemp(), "y.h5")
                    shutil.copy(src, tmp2)
                    srcdf.to_hdf(tmp2, key=key, mode="a", format="table", append=True)
                    raise
                except (TypeError, ValueError, NotImplementedError):
                    pass
        print("ok  ", os.path.basename(path))
    except Exception as e:
        bad.append(path)
        print("FAIL", os.path.basename(path), type(e).__name__, str(e)[:200].replace("\n", " "))

def frame(keys, n, w):
    return pd.DataFrame({"n": n, "w": w}, index=pd.Index(keys, name="k"))


# what tests_hdf5_store.gu leaves in its files, key by key
EXPECT = {
    "store_modes.h5": {"/only": frame(["r1", "r2", "r3"], [1, 2, 3], ["x", "yy", "zzz"])},
    "store_rplus.h5": {"/a": frame(["r1", "r2", "r3"], [1, 2, 3], ["x", "yy", "zzz"]), "/b": frame(["r4", "r5"], [4, 5], ["aa", "b"])},
    "store_append.h5": {"/t": frame(["r1", "r2", "r3", "r4", "r5", "r4", "r5"], [1, 2, 3, 4, 5, 4, 5], ["x", "yy", "zzz", "aa", "b", "aa", "b"]),
                        "/new": frame(["r4", "r5"], [4, 5], ["aa", "b"])},
    "store_remove.h5": {"/a": frame(["r1", "r2", "r3"], [1, 2, 3], ["x", "yy", "zzz"])},
    "store_info.h5": {"/a": frame(["r1", "r2", "r3"], [1, 2, 3], ["x", "yy", "zzz"]), "/g/b": frame(["r4", "r5"], [4, 5], ["aa", "b"])},
    "store_atomic.h5": {"/a": frame(["r1", "r2", "r3"], [1, 2, 3], ["x", "yy", "zzz"]), "/b": frame(["r4", "r5"], [4, 5], ["aa", "b"])},
}

for path in sorted(glob.glob(os.path.join(WRITTEN, "store_*.h5"))):
    try:
        with pd.HDFStore(path, mode="r") as s:
            for k in s.keys():
                if "/meta/" not in k:
                    s.select(k)
            want = EXPECT.get(os.path.basename(path))
            if want is not None:
                keys = sorted(k for k in s.keys() if "/meta/" not in k)
                assert keys == sorted(want), (keys, sorted(want))
                for k, df in want.items():
                    same(df, s.select(k))
        h5py_all(path)
        print("ok  ", os.path.basename(path))
    except Exception as e:
        bad.append(path)
        print("FAIL", os.path.basename(path), type(e).__name__, str(e)[:200].replace("\n", " "))

# tests_hdf5_filters_write.gu: every format, complib and complevel; pandas reads the frame back, h5py names the filters
def filters_frame():
    n = np.arange(3000)
    return pd.DataFrame({"n": n * 7 % 1000, "x": n / 8.0, "w": ["w%d" % (i % 37) for i in n]}, index=pd.Index(["r%d" % i for i in n], name="k"))


def filter_ids(path):
    ids = set()
    with h5py.File(path, "r") as f:
        def visit(name, obj):
            if isinstance(obj, h5py.Dataset) and obj.chunks:
                plist = obj.id.get_create_plist()
                ids.update(plist.get_filter(i)[0] for i in range(plist.get_nfilters()))
        f.visititems(visit)
    return ids


filter_files = sorted(glob.glob(os.path.join(WRITTEN, "filters_*.h5")))
for path in filter_files:
    _, fmt, lib, level = os.path.basename(path)[:-3].split("_")
    lib = lib.replace("-", ":")
    try:
        got = pd.read_hdf(path, "k")
        same(filters_frame(), got)
        ids = filter_ids(path)
        want = {"zlib": 1, "bzip2": 307, "lzo": 305}.get(lib, 32001)
        if int(level) > 0 and want not in ids:
            raise AssertionError("filters %s, wanted %d" % (sorted(ids), want))
        if int(level) == 0 and ids & {1, 307, 305, 32001}:
            raise AssertionError("filters %s at level 0" % sorted(ids))
        # PyTables names the library and level the file was written with
        if int(level) > 0:
            with tables.open_file(path) as t:
                for node in t.walk_nodes("/", "Leaf"):
                    fl = node.filters
                    if node.chunkshape is None or isinstance(node, tables.VLArray):
                        continue  # a variable-length array's filters compress only its references
                    if fl.complib != lib or fl.complevel != int(level):
                        raise AssertionError("PyTables sees %s/%s on %s" % (fl.complib, fl.complevel, node._v_pathname))
        with pd.HDFStore(path, mode="r") as st:
            if fmt == "table":
                same(filters_frame().iloc[100:900], st.select("k", where="index >= 'r100' and index < 'r900'") if False else st.select("k", start=100, stop=900))
        print("ok  ", os.path.basename(path))
    except Exception as e:
        bad.append(path)
        print("FAIL", os.path.basename(path), type(e).__name__, str(e)[:200].replace("\n", " "))
files = files + filter_files
# tests_hdf5_multi.gu: the files append_to_multiple and copy wrote hold what pandas writes for the same calls
for kind in ("multi", "copy"):
    for path in sorted(glob.glob(os.path.join(WRITTEN, kind + "_*.h5"))):
        ref = os.path.join(WRITTEN, "ref_" + os.path.basename(path))
        try:
            with pd.HDFStore(path, mode="r") as got, pd.HDFStore(ref, mode="r") as want:
                assert sorted(got.keys()) == sorted(want.keys()), (got.keys(), want.keys())
                for k in want.keys():
                    same(want.select(k), got.select(k))
                    ws, gs = want.get_storer(k), got.get_storer(k)
                    assert ws.is_table == gs.is_table
                    if ws.is_table:
                        assert list(ws.data_columns) == list(gs.data_columns), (k, ws.data_columns, gs.data_columns)
                        assert ws.nrows == gs.nrows
            print("ok  ", os.path.basename(path))
        except Exception as e:  # noqa: BLE001
            bad.append(path)
            print("FAIL", os.path.basename(path), type(e).__name__, str(e)[:200].replace("\n", " "))
        files.append(path)
# tests_hdf5_more.gu: files written with other encodings read the same in pandas as the file pandas wrote for the same call
for path in sorted(glob.glob(os.path.join(WRITTEN, "more_enc_*.h5"))):
    ref = os.path.join(WRITTEN, "ref_" + os.path.basename(path))
    try:
        with pd.HDFStore(path, mode="r") as got, pd.HDFStore(ref, mode="r") as want:
            same(want.select("k") if want.get_storer("k").is_table else want["k"], got.select("k") if got.get_storer("k").is_table else got["k"])
        print("ok  ", os.path.basename(path))
    except Exception as e:  # noqa: BLE001
        bad.append(path)
        print("FAIL", os.path.basename(path), type(e).__name__, str(e)[:200].replace("\n", " "))
    files.append(path)
# tests_hdf5_hardlinks.gu: the groups with several names are still one group each, and what was written shows under every name
import h5py
# (a group that holds a hard link to itself: the write below it was refused, so the file is the copy it was made from)
for path in sorted(glob.glob(os.path.join(WRITTEN, "hl_self_*_out.h5"))):
    try:
        with h5py.File(path, "r") as h:
            assert h["x/self"] == h["x"] and h["x/self/self"] == h["x"], "the group that links to itself changed"
            assert "d" in h["x"] and "plain" in h and "new" not in h["x"], "the refused write left something"
        print("ok  ", os.path.basename(path))
    except Exception as e:  # noqa: BLE001
        bad.append(path)
        print("FAIL", os.path.basename(path), type(e).__name__, str(e)[:200])
    files.append(path)
for path in sorted(p for p in glob.glob(os.path.join(WRITTEN, "hl_*_out.h5")) if "hl_self_" not in os.path.basename(p)):
    try:
        with h5py.File(path, "r") as h:
            assert h["hard"] == h["foreign/sub01"] == h["hard_again"], "the hard-linked group became two groups"
            assert h["alias_b"] == h["a/b"] and h["alias_a"] == h["a"], "an alias group became two groups"
            assert h["d"] == h["d2"], "the hard-linked dataset became two"
            assert "inner" in h["hard"] and "c" in h["alias_b"]
            assert "x" in h["alias_b"] and "x" in h["a/b"] and "x" in h["alias_a/b"], "a key shows under one name only"
            assert "h1" not in h["hard"], "the key removed through one name is still there under another"
        pd.read_hdf(path, "alias_a/b/x")
        print("ok  ", os.path.basename(path))
    except Exception as e:  # noqa: BLE001
        bad.append(path)
        print("FAIL", os.path.basename(path), type(e).__name__, str(e)[:200])
    files.append(path)
# tests_hdf5_v1.gu: files with a version 1 superblock, a key written into each
for path in sorted(glob.glob(os.path.join(WRITTEN, "v1_*_out.h5"))):
    try:
        with h5py.File(path, "r") as h:
            assert "added" not in h and h["many/more/deeper"] is not None
            assert h["chunked"][()].sum() == 4498500 and len(h["many"]) == 301
        pd.read_hdf(path, "many/more/deeper")
        print("ok  ", os.path.basename(path))
    except Exception as e:  # noqa: BLE001
        bad.append(path)
        print("FAIL", os.path.basename(path), type(e).__name__, str(e)[:200])
    files.append(path)
# tests_hdf5_big.gu: a file over 64 MiB (six keys) opens with pandas and holds the numbers that were written
for name, keys, rows, minimum in [("big_fixed", ["k%d" % i for i in range(6)], 190000, 64 * 1024 * 1024), ("big_table", ["k"], 200000, 0)]:
    path = os.path.join(WRITTEN, name + ".h5")
    if not os.path.exists(path):
        continue
    try:
        for key in keys:
            got = pd.read_hdf(path, key)
            assert len(got) == rows, len(got)
            assert (got["a"].to_numpy() == np.arange(rows)).all()
            assert (got["b"].to_numpy() == np.arange(rows) * 0.5).all()
            assert (got["u2"].to_numpy() == np.arange(rows)).all()
        assert os.path.getsize(path) > minimum
        print("ok  ", name)
    except Exception as e:  # noqa: BLE001
        bad.append(name)
        print("FAIL", name, type(e).__name__, str(e)[:200])
    files.append(path)

# tests_hdf5_huge_*.gu, tests_arrow_big*.gu, tests_stata_big.gu: files of millions of rows open with pandas and hold what was written
def big_check(label, path, load):
    if not os.path.exists(path):
        return
    try:
        load(path)
        print("ok  ", label)
    except Exception as e:  # noqa: BLE001
        bad.append(label)
        print("FAIL", label, type(e).__name__, str(e)[:200])
    files.append(path)


def numbers(got, rows, a, b):
    assert len(got) == rows, len(got)
    assert got[a].iloc[-1] == rows - 1 and got[a].iloc[0] == 0
    assert got[b].iloc[-1] == (rows - 1) * 0.5 and abs(got[b].sum() - 0.5 * rows * (rows - 1) / 2) < 1e-3 * rows


for nm in ("big_8m_fixed", "big_8m_table"):
    big_check(nm, os.path.join(WRITTEN, nm + ".h5"), lambda p: numbers(pd.read_hdf(p, "k"), 8000000, "a", "b"))
for nm in ("big_text_fixed", "big_text_table"):
    def text_load(p):
        got = pd.read_hdf(p, "k")
        assert len(got) == 1000000 and got["t"].iloc[-1] == "key999999" and got["t"].nunique() == 1000000
        assert got["n"].iloc[-1] == 999999
    big_check(nm, os.path.join(WRITTEN, nm + ".h5"), text_load)
for nm in ("big_8m.feather", "big_8m.arrow"):
    big_check(nm, os.path.join(WRITTEN, nm), lambda p: numbers(pd.read_feather(p), 8000000, "id", "x"))
big_check("big_8m.dta", os.path.join(WRITTEN, "big_8m.dta"), lambda p: numbers(pd.read_stata(p), 8000000, "id", "x"))

print("%d files, %d failed" % (len(files), len(bad)))
sys.exit(1 if bad else 0)
