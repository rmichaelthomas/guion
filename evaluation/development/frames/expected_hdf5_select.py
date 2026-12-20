"""Generates packages/frames/tests_hdf5_select.gu: selections (where, columns, start, stop, chunks) of the table fixtures that
expected_hdf5_pandas.py wrote, with the frames pandas 3.1.1 gives. Run it with the venv of this directory after that script."""
import os
import sys
import warnings

import pandas as pd

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import expected_binary_common as c  # noqa: E402
import expected_hdf5_pandas as base  # noqa: E402

warnings.simplefilter("ignore")
T = os.path.join(base.OUT, "table.h5")
REL = "fixtures/binary/hdf5/pandas/table.h5"
cases = c.Cases("the pandas HDF5 table fixtures (selections)", "expected_hdf5_select.py")


def q(text):
    return '"' + text.replace("\\", "\\\\").replace('"', '\\"') + '"'


def opt(n):
    return "None" if n is None else "Some(%d)" % n


def sel(name, key, where=None, columns=None, start=None, stop=None, src=None):
    path = src or T
    with pd.HDFStore(path, mode="r") as s:
        got = s.select(key, where=where, columns=columns, start=start, stop=stop)
    opts = "hdf_read_options()"
    parts = []
    if columns is not None:
        parts.append("columns: [%s]" % ", ".join(q(x) for x in columns))
    call_opts = "HdfReadOptions(%s, %s, %s, %s, \"\")" % (
        "[%s]" % ", ".join(q(x) for x in (columns or [])), opt(start), opt(stop), q(where or ""))
    rel = REL if src is None else "fixtures/binary/hdf5/pandas/" + os.path.basename(src)
    cases.case_lines(name, 'frame_read_hdf_with("%s", "%s", %s)' % (rel, key, call_opts), base.lines_of(got))


def must_fail(name, key, where):
    with pd.HDFStore(T, mode="r") as s:
        try:
            s.select(key, where=where)
        except Exception:
            pass
        else:
            raise SystemExit("pandas accepted " + where)
    body = ('    match frame_read_hdf_where("%s", "%s", %s):\n        Ok(frame):\n            assert(false)\n        Err(problem):\n'
            '            assert(len(problem.message) > 0)') % (REL, key, q(where))
    cases.case_assert(name, body)


sel("select_basic_a", "basic", where="a > 1")
sel("select_basic_index", "basic", where="index > 'r1'")
sel("select_basic_cols", "basic", columns=["b", "a"])
sel("select_basic_where_cols", "basic", where="a >= 2", columns=["s"])
sel("select_basic_rows", "basic", start=1, stop=3)
sel("select_many_range", "many_rows", where="a >= 100 & a < 130")
sel("select_many_text", "many_rows", where="s == 'k3' & a < 50")
sel("select_many_or", "many_rows", where="a < 3 | a > 2995")
sel("select_many_rows_where", "many_rows", where="a > 10", start=5, stop=40)
sel("select_many_cols", "many_rows", where="s == 'k1'", columns=["b"])
sel("select_many_none", "many_rows", where="a > 100000")
sel("select_many_index", "many_rows", where="index >= 2990")
sel("select_cat_dc", "category_dc", where="n > 1")
sel("select_multi_q", "multi", where="p == 'a'")
sel("select_wide", "wide", where="c3 > 50", columns=["c0", "c3", "c7"])
sel("select_str_min", "str_min", where="s == 'a'")
sel("select_unicode", "unicode", where="s == 'héllo'")
sel("select_series", "series", where="v > 2")
# start and stop are Python slice bounds: negative, past the end, reversed, empty
FIXED = os.path.join(os.path.dirname(T), "fixed.h5")
RANGES = [(-5, None), (None, -5), (-3, -1), (100000, 200000), (10, 5), (5, 10), (-100000, 5), (0, 100000), (None, 0), (None, None), (2, None), (None, 2)]
for key in ("many_rows", "basic"):
    for k, (a, b) in enumerate(RANGES):
        n = lambda v: "none" if v is None else ("m%d" % -v if v < 0 else str(v))
        sel("range_table_%s_%s_%s" % (key, n(a), n(b)), key, start=a, stop=b)
        sel("range_fixed_%s_%s_%s" % (key, n(a), n(b)), key, start=a, stop=b, src=FIXED)
for a, b in ((-20, None), (None, -20), (10, 30), (-30, -5), (100, 5)):
    nm = lambda v: "none" if v is None else ("m%d" % -v if v < 0 else str(v))
    sel("range_where_many_%s_%s" % (nm(a), nm(b)), "many_rows", where="a > 100", start=a, stop=b)
must_fail("select_not_a_data_column", "basic", "b > 1")
must_fail("select_unknown_name", "basic", "zzz > 1")
must_fail("select_syntax", "basic", "a >")

with pd.HDFStore(T, mode="r") as s:
    pieces = list(s.select("many_rows", chunksize=1000))
    whole = s.select("many_rows")
    wp = list(s.select("many_rows", where="a % 2 == 0" if False else "a < 2500", chunksize=700))
body = ['    match frame_read_hdf_chunks("%s", "many_rows", hdf_read_options(), 1000):' % REL,
        '        Ok(pieces):', '            assert(len(pieces) == %d)' % len(pieces)]
for i, pc in enumerate(pieces):
    body.append("            assert(frame_rows(pieces[%d]) == %d)" % (i, len(pc)))
body += ['        Err(problem):', '            assert(false)']
cases.case_assert("select_chunks", "\n".join(body))
body = ['    match frame_read_hdf_chunks("%s", "many_rows", HdfReadOptions([], None, None, "a < 2500", ""), 700):' % REL,
        '        Ok(pieces):', '            assert(len(pieces) == %d)' % len(wp)]
for i, pc in enumerate(wp):
    body.append("            assert(frame_rows(pieces[%d]) == %d)" % (i, len(pc)))
body += ['            assert(dump(pieces[1]) == %s)' % c.lst(base.lines_of(wp[1])), '        Err(problem):', '            assert(false)']
cases.case_assert("select_chunks_where", "\n".join(body))
body = ['    match hdf_info("%s"):' % REL, '        Ok(items):', '            assert(len(items) == %d)' % len(pd.HDFStore(T, mode="r").keys() and [k for k in pd.HDFStore(T, mode="r").keys() if "/meta/" not in k]),
        '        Err(problem):', '            assert(false)']
cases.case_assert("select_info", "\n".join(body))
cases.write(os.path.join(c.PKG, "tests_hdf5_select.gu"), imports=("src/lib.gu", "std:text", "std:fs"))
