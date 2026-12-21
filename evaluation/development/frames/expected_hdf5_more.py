"""Generates packages/frames/tests_hdf5_more.gu: files that other writers shape differently from PyTables, read by pandas and by Guion:
pandas objects copied by h5py into files of the newest format (dense attributes, superblock 3, SWMR), with a user block, a table
of many Blosc 2 chunks, and series with names that are not plain ASCII. Guion's writes with other encodings and the `errors` option
are in the same file; verify_hdf5_written.py opens the more_* files they write with pandas. Run with this directory's venv."""
import os
import sys
import warnings

import h5py
import numpy as np
import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402
import expected_hdf5_pandas as base  # noqa: E402

warnings.simplefilter("ignore")
DIR = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "more")
REL = "fixtures/binary/hdf5/more/"
WRITTEN = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "_written")
cases = c.Cases("pandas reads of files of other writers", "expected_hdf5_more.py")
EXTRA = '''
fn latin() -> Frame:
    match frame_new([column_text("name", ["café", "naïve", "plain"]), column_i64("n", [1, 2, 3])]):
        Ok(frame):
            return frame
        Err(_problem):
            assert(false)
            return frame_empty()

fn encoded(encoding: Text, errors: Text, format: Text, path: Text) -> Result[Int, StdError]:
    let o = hdf_write_options()
    let opts = HdfWriteOptions(format, "w", false, [], 0, "zlib", o.min_itemsize, "", false, true, encoding, errors, false)
    return frame_write_hdf_with(latin(), path, "k", opts)
'''


def frame():
    r = np.random.default_rng(11)
    n = 40
    return pd.DataFrame({"a": r.integers(0, 100, n), "b": np.round(r.normal(size=n), 3), "s": ["w%d" % (i % 5) for i in range(n)]},
                        index=pd.Index(["r%d" % i for i in range(n)], name="id"))


def copy_into_latest(src, dst, keys, attrs=0, **kw):
    with h5py.File(src, "r") as f, h5py.File(dst, "w", libver="latest", **kw) as g:
        for k in keys:
            f.copy(f[k], g, name=k)
        for i in range(attrs):
            g[keys[0]].attrs["extra_attribute_%02d" % i] = "value %d" % i
            g.attrs["file_attribute_%02d" % i] = i


def main():
    os.makedirs(DIR, exist_ok=True)
    os.makedirs(WRITTEN, exist_ok=True)
    df = frame()
    plain = os.path.join(DIR, "source.h5")
    with pd.HDFStore(plain, mode="w") as st:
        st.put("fx", df, format="fixed")
        st.put("tb", df, format="table", data_columns=["a", "s"])
        st.put("ser", df["b"], format="fixed")
        st.put("ser_tb", df["a"], format="table")
    made = {}
    for name, kw, attrs in [("dense", {}, 30), ("userblock", {"userblock_size": 512}, 0), ("swmr", {}, 12)]:
        dst = os.path.join(DIR, name + ".h5")
        copy_into_latest(plain, dst, ["fx", "tb", "ser", "ser_tb"], attrs=attrs, **kw)
        if name == "swmr":
            with h5py.File(dst, "r+", libver="latest") as g:
                g.swmr_mode = True
        made[name] = dst
    for name, path in made.items():
        for key, obj in [("fx", df), ("tb", df), ("ser", df["b"]), ("ser_tb", df["a"])]:
            got = pd.read_hdf(path, key)
            cases.case_lines("%s_%s" % (name, key), 'frame_read_hdf("%s%s.h5", "%s")' % (REL, name, key), base.lines_of(got))
        # where on the copied table and the attributes the copy kept
        got = pd.read_hdf(path, "tb", where="a > 50 & s == 'w1'")
        cases.case_lines("%s_where" % name, 'frame_read_hdf_where("%s%s.h5", "tb", "a > 50 & s == \'w1\'")' % (REL, name), base.lines_of(got))
    os.remove(plain)
    # a table of many Blosc 2 chunks
    big = pd.DataFrame({"a": np.arange(300000), "b": np.arange(300000) * 0.25})
    bp = os.path.join(DIR, "blosc2_many.h5")
    if os.path.exists(bp):
        os.remove(bp)
    big.to_hdf(bp, key="k", format="table", complib="blosc2:zstd", complevel=4)
    cases.case_assert("blosc2_many_chunks", "\n".join([
        '    match frame_read_hdf("%sblosc2_many.h5", "k"):' % REL, "        Ok(frame):", "            assert(frame_rows(frame) == 300000)",
        '            match frame_column(frame, "a"):', "                Ok(a):", '                    assert(column_cell_text(a, 299999) == "299999")',
        '                    assert(column_cell_text(a, 123456) == "123456")', "                Err(_problem):", "                    assert(false)",
        '            match frame_column(frame, "b"):', "                Ok(b):", '                    assert(column_cell_text(b, 299999) == "74999.75")', "                Err(_problem):",
        "                    assert(false)", "        Err(_problem):", "            assert(false)"]))
    # series with names that are not plain ASCII, spaces, slashes
    sp = os.path.join(DIR, "names.h5")
    if os.path.exists(sp):
        os.remove(sp)
    with pd.HDFStore(sp, mode="w") as st:
        for i, nm in enumerate(["é b", "a b", "naïve", "日本", "x.y", "0lead"]):
            st.put("s%d" % i, pd.Series([1.5, 2.5], name=nm), format="fixed")
            st.append("t%d" % i, pd.Series([1, 2], name=nm), format="table")
    for i in range(6):
        for pre in ("s", "t"):
            got = pd.read_hdf(sp, "%s%d" % (pre, i))
            cases.case_lines("names_%s%d" % (pre, i), 'frame_read_hdf("%snames.h5", "%s%d")' % (REL, pre, i), base.lines_of(got))
    # encodings and the `errors` option on write: what pandas reads from Guion's file
    for enc, errs, fmt in [("latin-1", "strict", "fixed"), ("latin-1", "strict", "table"), ("cp1252", "strict", "table"), ("utf-8", "strict", "table"),
                           ("ascii", "replace", "table"), ("ascii", "ignore", "table"), ("ascii", "strict", "table"), ("ascii", "strict", "fixed")]:
        name = "enc_%s_%s_%s" % (enc.replace("-", ""), errs, fmt)
        dest = "fixtures/binary/hdf5/_written/more_%s.h5" % name
        d = pd.DataFrame({"name": ["café", "naïve", "plain"], "n": [1, 2, 3]})
        ref = os.path.join(WRITTEN, "ref_more_%s.h5" % name)
        if os.path.exists(ref):
            os.remove(ref)
        try:
            d.to_hdf(ref, key="k", format=fmt, encoding=enc, errors=errs)
            want = base.lines_of(pd.read_hdf(ref, "k"))
        except Exception as e:  # noqa: BLE001
            want = None
            print("pandas refuses", name, type(e).__name__)
        if want is None:
            cases.case_assert(name, '    assert(not is_ok(encoded("%s", "%s", "%s", "%s")))' % (enc, errs, fmt, dest))
        else:
            cases.case_assert(name, "\n".join(['    assert(is_ok(encoded("%s", "%s", "%s", "%s")))' % (enc, errs, fmt, dest),
                                               '    expect("%s", frame_read_hdf("%s", "k"), %s)' % (name, dest, c.lst(want))]))
    cases.write(os.path.join(c.PKG, "tests_hdf5_more.gu"), imports=("src/lib.gu", "std:text", "std:fs"), extra=EXTRA)


if __name__ == "__main__":
    main()
