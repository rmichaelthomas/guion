"""Generates packages/frames/tests_hdf5_multi.gu: `select_column`, `select_as_multiple`, `append_to_multiple` and `copy` as pandas'
HDFStore does them. The fixture is packages/frames/fixtures/binary/hdf5/multi/multi.h5 (written by pandas); the files the Guion tests
write are in fixtures/binary/hdf5/_written (verify_hdf5_written.py opens the multi_* ones with pandas). Run with this directory's venv."""
import os
import sys
import warnings

import numpy as np
import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402
import expected_hdf5_pandas as base  # noqa: E402

warnings.simplefilter("ignore")
DIR = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "multi")
PATH = os.path.join(DIR, "multi.h5")
REL = "fixtures/binary/hdf5/multi/multi.h5"
WRITTEN = os.path.join(c.PKG, "fixtures", "binary", "hdf5", "_written")
cases = c.Cases("pandas HDFStore select_column, select_as_multiple, append_to_multiple and copy", "expected_hdf5_multi.py")

EXTRA = '''
fn one_column(result: Result[Column, StdError]) -> Result[Frame, StdError]:
    match result:
        Ok(column):
            return frame_new([column])
        Err(problem):
            return Err(problem)

fn multi(keys: List[Text], selector: Text, columns: List[Text], start: Option[Int], stop: Option[Int], where: Text) -> Result[Frame, StdError]:
    return hdf_select_as_multiple("fixtures/binary/hdf5/multi/multi.h5", keys, selector, HdfReadOptions(columns, start, stop, where, ""))

fn fails(message: Text, result: Result[Frame, StdError]) -> Bool:
    match result:
        Ok(_frame):
            return false
        Err(problem):
            return text_contains(problem.message, message)

fn column_fails(message: Text, result: Result[Column, StdError]) -> Bool:
    match result:
        Ok(_column):
            return false
        Err(problem):
            return text_contains(problem.message, message)

fn source() -> Frame:
    match frame_read_hdf("fixtures/binary/hdf5/multi/multi.h5", "src"):
        Ok(frame):
            return frame
        Err(_problem):
            assert(false)
            return frame_empty()

fn has_data_columns(path: Text, key: Text, want: List[Text]) -> Bool:
    match hdf_data_columns(path, key):
        Ok(found):
            return found == want
        Err(_problem):
            return false

fn has_keys(path: Text, want: List[Text]) -> Bool:
    match hdf_keys(path):
        Ok(found):
            return found == want
        Err(_problem):
            return false

fn dropped() -> Frame:
    match frame_read_hdf("fixtures/binary/hdf5/multi/multi.h5", "src_na"):
        Ok(frame):
            return frame
        Err(_problem):
            assert(false)
            return frame_empty()

fn table_options(complib: Text, complevel: Int, mode: Text) -> HdfWriteOptions:
    let o = hdf_write_options()
    return HdfWriteOptions("table", mode, true, [], complevel, complib, o.min_itemsize, "", false, true, "UTF-8", "strict", false)

fn splits() -> List[HdfSplit]:
    return [HdfSplit("m1", Some(["a", "s"])), HdfSplit("m2", None)]
'''


def q(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def opt(v):
    return "None" if v is None else "Some(%d)" % v


def frames():
    n = 30
    r = np.random.default_rng(7)
    df = pd.DataFrame({
        "a": r.integers(0, 10, n),
        "s": [["x", "y", "zz"][j] for j in r.integers(0, 3, n)],
        "f": np.where(r.random(n) < .2, np.nan, np.round(r.normal(size=n), 2)),
        "d": pd.date_range("2020-01-01", periods=n, freq="D"),
        "b": r.random(n) < .5,
    }, index=pd.date_range("2021-01-01", periods=n, freq="12h", name="when"))
    return df


def with_gaps(df):
    d = df.copy()
    d["a"] = d["a"].astype(float)
    d.loc[d.index[2], ["a", "s"]] = [np.nan, None]
    d.loc[d.index[2], ["f", "d"]] = [np.nan, pd.NaT]
    d = d.drop(columns=["b"])
    return d


def main():
    os.makedirs(DIR, exist_ok=True)
    os.makedirs(WRITTEN, exist_ok=True)
    if os.path.exists(PATH):
        os.remove(PATH)
    df = frames()
    with pd.HDFStore(PATH, mode="w") as st:
        st.put("src", df, format="fixed")
        st.put("src_na", with_gaps(df), format="fixed")
        st.append("t", df, data_columns=["a", "s", "d"])
        st.append("tall", df, data_columns=True)
        st.append_to_multiple({"m1": ["a", "s"], "m2": None}, df, selector="m1")
        st.append("m3", df.iloc[:10])
        st.put("fx", df)
        mi = df.reset_index().set_index(["when", "a"])
        st.append("mi", mi, data_columns=["s"])
    with pd.HDFStore(PATH, mode="r") as st:
        k = 0
        for key, column in [("t", "a"), ("t", "s"), ("t", "d"), ("t", "index"), ("tall", "f"), ("tall", "b"), ("tall", "index"), ("mi", "s"), ("mi", "when"), ("mi", "a")]:
            for start, stop in [(None, None), (3, 20), (-5, None), (None, -4), (-8, -2), (25, 100), (10, 5)]:
                got = st.select_column(key, column, start=start, stop=stop)
                cases.case_lines("column_%02d_%s_%s" % (k, key, column), 'one_column(hdf_select_column("%s", "%s", "%s", %s, %s))' % (REL, key, column, opt(start), opt(stop)),
                                 base.lines_of(got.reset_index(drop=True)))
                k += 1
        for key, column, msg in [("t", "f", "column [f] not found in the table"), ("t", "zz", "column [zz] not found"), ("fx", "a", "can only read_column with a table")]:
            try:
                st.select_column(key, column)
                raise SystemExit("pandas accepted %s %s" % (key, column))
            except (KeyError, TypeError):
                pass
            cases.case_assert("column_refused_%s_%s" % (key, column), '    assert(column_fails(%s, hdf_select_column("%s", "%s", "%s", None, None)))' % (q(msg), REL, key, column))
        k = 0
        for keys, selector in [(["m1", "m2"], None), (["m2", "m1"], None), (["m1", "m2"], "m1"), (["m1", "m2"], "m2"), (["m1"], None), (["t", "tall"], "t")]:
            for where in [None, "a>5", "a>5 & s=='x'", "a<3 | a>8", "index>'2021-01-10'", "s in ['x','zz']", "a>100"]:
                for columns in [None, ["a", "f"], ["s"], ["zz"]]:
                    for start, stop in [(None, None), (3, 20), (-6, None)]:
                        if k % 3 and not (where is None or columns is None):
                            continue
                        try:
                            got = st.select_as_multiple(keys, where=where, selector=selector, columns=columns, start=start, stop=stop)
                        except Exception as e:  # noqa: BLE001
                            print("pandas refuses", keys, selector, where, columns, type(e).__name__)
                            continue
                        if len(got.columns) != len(set(got.columns)):
                            continue
                        cases.case_lines("multi_%03d" % k, 'multi([%s], %s, [%s], %s, %s, %s)' % (", ".join(q(x) for x in keys), q(selector or ""), ", ".join(q(x) for x in (columns or [])), opt(start), opt(stop), q(where or "")),
                                         base.lines_of(got))
                        k += 1
        for keys, msg in [(["m1", "m3"], "same nrows"), (["m1", "fx"], "not a table"), ([], "non-zero length")]:
            try:
                st.select_as_multiple(keys)
                raise SystemExit("pandas accepted %s" % keys)
            except (ValueError, TypeError, KeyError):
                pass
            cases.case_assert("multi_refused_%s" % "_".join(keys) if keys else "multi_refused_none", '    assert(fails(%s, multi([%s], "", [], None, None, "")))' % (q(msg), ", ".join(q(x) for x in keys)))
    # append_to_multiple: written twice by pandas and by Guion; every table must read the same
    for name, dropna, dc, lib, lvl in [("plain", False, None, "zlib", 0), ("dc", False, ["a", "s", "f"], "zlib", 4), ("blosc", False, None, "blosc:lz4", 5), ("dropna", True, None, "bzip2", 3)]:
        path = os.path.join(WRITTEN, "ref_multi_%s.h5" % name)
        if os.path.exists(path):
            os.remove(path)
        d = with_gaps(df)
        with pd.HDFStore(path, mode="w", complib=lib, complevel=lvl) as st:
            for _ in range(2):
                kw = {"dropna": True} if dropna else {}
                st.append_to_multiple({"m1": ["a", "s"], "m2": None}, d if dropna else df, selector="m1", data_columns=dc, **kw)
            outs = {k: st.select(k) for k in ("m1", "m2")}
            dcs = {k: st.get_storer(k).data_columns for k in ("m1", "m2")}
        dest = "fixtures/binary/hdf5/_written/multi_%s.h5" % name
        src = "source()" if not dropna else "dropped()"
        body = ['    let _gone = fs_remove("%s")' % dest,
                '    let opts = table_options("%s", %d, "w")' % (lib, lvl),
                '    let more = table_options("%s", %d, "a")' % (lib, lvl),
                '    let frame = %s' % src,
                '    assert(is_ok(hdf_append_to_multiple(frame, "%s", splits(), "m1", %s, %s, opts)))' % (dest, "None" if dc is None else "Some([%s])" % ", ".join(q(x) for x in dc), "true" if dropna else "false"),
                '    assert(is_ok(hdf_append_to_multiple(frame, "%s", splits(), "m1", %s, %s, more)))' % (dest, "None" if dc is None else "Some([%s])" % ", ".join(q(x) for x in dc), "true" if dropna else "false")]
        for k2 in ("m1", "m2"):
            body.append('    expect("%s", frame_read_hdf("%s", "%s"), %s)' % (k2, dest, k2, c.lst(base.lines_of(outs[k2]))))
            body.append('    assert(has_data_columns("%s", "%s", [%s]))' % (dest, k2, ", ".join(q(x) for x in dcs[k2])))
        cases.case_assert("append_to_multiple_%s" % name, "\n".join(body))
    # copy: the same objects in another file, every table with the data columns it had
    for name, keys, lib, lvl, overwrite in [("all", None, "zlib", 0, True), ("some", ["t", "fx"], "bzip2", 2, True), ("blosc", ["tall", "mi", "m1"], "blosc:zstd", 3, True), ("lzo", ["t"], "lzo", 5, True)]:
        path = os.path.join(WRITTEN, "ref_copy_%s.h5" % name)
        if os.path.exists(path):
            os.remove(path)
        with pd.HDFStore(PATH, mode="r") as st:
            st.copy(path, keys=[("/" + k) for k in keys] if keys else None, complib=lib, complevel=lvl).close()
        with pd.HDFStore(path, mode="r") as st:
            ks = st.keys()
            outs = {k: st.select(k) for k in ks}
            dcs = {k: (st.get_storer(k).data_columns if st.get_storer(k).is_table else None) for k in ks}
        dest = "fixtures/binary/hdf5/_written/copy_%s.h5" % name
        body = ['    let _gone = fs_remove("%s")' % dest,
                '    let opts = table_options("%s", %d, "w")' % (lib, lvl),
                '    assert(is_ok(hdf_copy("%s", "%s", [%s], %s, opts)))' % (REL, dest, ", ".join(q(x) for x in (keys or [])), "true" if overwrite else "false"),
                '    assert(has_keys("%s", [%s]))' % (dest, ", ".join(q(x) for x in ks))]
        for k2 in ks:
            body.append('    expect("%s", frame_read_hdf("%s", "%s"), %s)' % (k2, dest, k2, c.lst(base.lines_of(outs[k2]))))
            if dcs[k2] is not None:
                body.append('    assert(has_data_columns("%s", "%s", [%s]))' % (dest, k2, ", ".join(q(x) for x in dcs[k2])))
        cases.case_assert("copy_%s" % name, "\n".join(body))
    cases.write(os.path.join(c.PKG, "tests_hdf5_multi.gu"), imports=("src/lib.gu", "std:text", "std:fs"), extra=EXTRA)


if __name__ == "__main__":
    main()
