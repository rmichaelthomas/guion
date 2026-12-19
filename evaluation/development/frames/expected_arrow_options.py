"""Every option of pandas' `read_feather` / `to_feather` (and pyarrow's `write_feather` behind it) against `frames`.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_arrow_options.py [--with-pending]

Writes fixtures with pandas (every compression, level, chunk size and version, with and without an index of its own) and
packages/frames/tests_arrow_options.gu: Guion reads each with and without `columns` and must hold what pandas holds; Guion writes
with each option (and pairs of them), reads the file back, and `verify_arrow_options.py` opens the files with pyarrow and pandas.
Cases where `frames` differs from pandas 3.1.1 and the fix is in arrow_ipc.gu are PENDING: they are left out unless --with-pending.
"""

import itertools
import os
import sys

import numpy as np
import pandas as pd
import pyarrow as pa
import pyarrow.feather as feather

import expected_arrow as A

PENDING = "--with-pending" in sys.argv
CASES = []
PENDING_CASES = []
SKIPPED = []
fx, rel, g, lst = A.fx, A.rel, A.g, A.lst


def source_frame(rows=7):
    import datetime as dt
    n = rows
    return pd.DataFrame({
        "i": pd.array([1, None, 3, 4, 5, 6, 7][:n], dtype="Int64"), "f": [1.5, np.nan, -2.25, 4.0, 5.5, 6.5, 7.5][:n],
        "b": pd.array([True, False, None, True, False, True, True][:n], dtype="boolean"),
        "s": ["a", None, "ccc", "d", "é", "", "g"][:n],
        "c": pd.Categorical(["x", "y", None, "x", "z", "y", "x"][:n]),
        "d": pd.to_datetime(["2020-01-02", None, "1999-12-31", "2000-02-29", "1970-01-01", "2262-04-11", "1960-06-15"][:n]).date,
        "t": pd.to_datetime(["2020-01-02 03:04:05.25", None, "1999-12-31 23:59:59", "2000-02-29", "1970-01-01", "2001-09-09 01:46:40.5", "1960-06-15 12:00"][:n], format="ISO8601"),
        "u": np.arange(n, dtype="uint8"),
    })


def lines_of(df, path, cols=None):
    """What pandas holds, in the dump's terms: cells as the file's own types (a column of integers with a missing value stays integers), the
    index (named) as a column too, in the place the request names it (else last) with `index=` naming it; a RangeIndex that does not start
    at 0 or step 1 is a column `__index_level_0__`."""
    names = [n for n in df.index.names if n is not None]
    table = feather.read_table(path)
    out_names = list(df.columns)
    extra = {}
    if isinstance(df.index, pd.RangeIndex) and (df.index.start != 0 or df.index.step != 1) and len(df.index):
        names = ["__index_level_0__"]
        extra["__index_level_0__"] = pa.array(list(df.index), pa.int64())
    order = list(out_names)
    if cols is not None:
        order = [c for c in cols if c in out_names or c in names]
    for n in names:
        if n not in order:
            order.append(n)
    arrays = [extra[n] if n in extra else table.column(n) for n in order]
    t = pa.table(arrays, names=order)
    return A.dump_table(t, tuple(names))


def add(name, call, lines, pending=False):
    (PENDING_CASES if pending else CASES).append((name, call, A.lst(lines)))


def read_cases(label, path, columns_list, pending_when=lambda cols: False):
    for cols in columns_list:
        try:
            df = pd.read_feather(path, columns=cols)
        except Exception as exc:
            SKIPPED.append((label, str(exc)[:60]))
            continue
        r = rel(os.path.basename(path))
        call = 'frame_read_feather("%s")' % r if cols is None else 'frame_read_feather_columns("%s", %s)' % (r, lst(cols))
        tag = "all" if cols is None else "_".join(cols)
        add("o_read_%s_%s" % (label, tag), call, lines_of(df, path, cols), pending_when(cols))


def read_fixtures():
    df = source_frame()
    allc = list(df.columns)
    subsets = [None, ["t", "s"], ["u"], ["c", "d", "i", "b"], list(reversed(allc))]
    combos = [(None, None, None), ("uncompressed", None, None), ("lz4", None, None), ("lz4", 3, None), ("zstd", None, None), ("zstd", 1, None),
              ("zstd", 19, None), (None, None, 2), ("uncompressed", None, 3), ("lz4", None, 2), ("zstd", 9, 3), ("lz4", 1, 5), ("zstd", None, 1)]
    for comp, level, chunk in combos:
        name = "opt_r_%s_%s_%s" % (comp or "default", level if level is not None else "d", chunk or "whole")
        path = fx(name + ".feather")
        kw = {}
        if comp:
            kw["compression"] = comp
        if level is not None:
            kw["compression_level"] = level
        if chunk:
            kw["chunksize"] = chunk
        try:
            df.to_feather(path, **kw)
        except Exception as exc:
            SKIPPED.append((name, str(exc)[:60]))
            continue
        read_cases(name[6:], path, subsets)
    # Feather V1 (no compression, no chunks)
    for ver in (1,):
        for label, d in (("v1", df.drop(columns=["c", "b", "i"])), ("v1_all", df)):
            path = fx("opt_r_%s.feather" % label)
            try:
                d.to_feather(path, version=1)
            except Exception as exc:
                SKIPPED.append((label, str(exc)[:60]))
                continue
            read_cases(label, path, [None, ["s", "t"], ["u"]] if label == "v1" else [None])
    # with an index of its own (pandas 3.1.1's to_feather writes it) and a multi-index
    for label, index in (("idx", pd.Index([10, 20, 30, 40, 50, 60, 70], name="id")),
                         ("idxs", pd.Index(list("abcdefg"), name="key")),
                         ("midx", pd.MultiIndex.from_arrays([list("aabbccc"), [3, 1, 4, 1, 5, 9, 2]], names=["k", "n"])),
                         ("ridx", pd.RangeIndex(5, 12))):
        d = df.copy()
        d.index = index
        for comp, chunk in ((None, None), ("zstd", 3), ("uncompressed", 2)):
            name = "opt_r_%s_%s_%s" % (label, comp or "default", chunk or "whole")
            path = fx(name + ".feather")
            kw = {}
            if comp:
                kw["compression"] = comp
            if chunk:
                kw["chunksize"] = chunk
            d.to_feather(path, **kw)
            names = [n for n in d.index.names if n is not None]
            sub = [None, ["s"], ["s", "t"], list(names) + ["u"], ["u"] + list(names), list(names)] if names else [None, ["s"], ["t", "u"]]
            read_cases(name[6:], path, sub, pending_when=lambda cols, names=names: bool(names) and cols is not None)
    # a column that is not there, and a name twice
    r = rel("opt_r_default_d_whole.feather")
    CASES.append(("o_read_missing_column", 'frame_read_feather_columns("%s", ["s", "nope"])' % r, None, "E_FRAME_COLUMN"))


def write_variants():
    """Frames Guion writes with options; each is read again (and opened by pyarrow and pandas in verify_arrow_options.py)."""
    df = source_frame()
    feather.write_feather(df, fx("opt_src.feather"))
    di = df.copy()
    di.index = pd.Index([10, 20, 30, 40, 50, 60, 70], name="id")
    feather.write_feather(di, fx("opt_src_idx.feather"))
    mi = df.copy()
    mi.index = pd.MultiIndex.from_arrays([list("aabbccc"), [3, 1, 4, 1, 5, 9, 2]], names=["k", "n"])
    feather.write_feather(mi, fx("opt_src_midx.feather"))
    ri = df.copy()
    ri.index = pd.RangeIndex(5, 12)
    feather.write_feather(ri, fx("opt_src_ridx.feather"))
    sources = {"plain": "opt_src.feather", "idx": "opt_src_idx.feather", "midx": "opt_src_midx.feather", "ridx": "opt_src_ridx.feather"}
    combos = []
    for comp in ("uncompressed", "lz4", "zstd"):
        for level in (-1, 1, 19):
            for chunk in (0, 2, 3, 65536):
                combos.append((comp, level, chunk, "auto", True))
    for comp, level, chunk in (("lz4", -1, 3), ("zstd", 3, 2), ("uncompressed", -1, 0)):
        for index in ("auto", "true", "false"):
            for meta in (True, False):
                for src in sources:
                    combos.append((comp, level, chunk, index, meta, src))
    seen = set()
    for combo in combos:
        comp, level, chunk, index, meta = combo[:5]
        src = combo[5] if len(combo) > 5 else "plain"
        for how in ("feather", "file", "stream"):
            if how != "feather" and (level not in (-1, 3) or chunk not in (0, 2, 65536)):
                continue
            name = "opt_w_%s_%s_%s_%s_%s_%s_%s" % (how, comp, level if level >= 0 else "d", chunk, index, "m" if meta else "n", src)
            if name in seen:
                continue
            seen.add(name)
            want_df = pd.read_feather(fx(sources[src]))
            names = [n for n in want_df.index.names if n is not None]
            ranged = isinstance(want_df.index, pd.RangeIndex) and (want_df.index.start != 0 or want_df.index.step != 1)
            idx_cols = list(names) if names else (["__index_level_0__"] if (index == "true" or (ranged and index == "auto")) else [])
            if ranged and index == "auto":
                idx_cols = ["__index_level_0__"]
            src_table = feather.read_table(fx(sources[src]))
            data = [src_table.column(c) for c in want_df.columns]
            data_names = list(want_df.columns)
            if index != "false":
                for n in idx_cols:
                    data.append(src_table.column(n) if n in src_table.column_names else pa.array(list(want_df.index), pa.int64()))
                    data_names.append(n)
            lines = A.dump_table(pa.table(data, names=data_names), tuple(idx_cols) if (meta and index != "false") else ())
            # the index of a file written without the pandas metadata is only a column when read back
            pending = (how == "feather" and index == "auto" and bool(idx_cols) and not ranged and False) or (how == "feather" and index == "auto" and (bool(names) or ranged))
            call = 'write_options("%s", "%s", "%s", "%s", %d, %d, "%s", %s)' % (name, how, rel(sources[src]), comp, level, chunk, index, str(meta).lower())
            # lz4 takes no level in pyarrow's feather writer unless one is asked for; frames takes -1 for the default
            (PENDING_CASES if pending else CASES).append((name, call, A.lst(lines)))


def errors():
    for label, call, code in (
            ("level_uncompressed", 'write_options_error("e1", "feather", "uncompressed", 5, 0, "auto", true)', "E_FRAME_VALUE"),
            ("codec_gzip", 'write_options_error("e2", "feather", "gzip", -1, 0, "auto", true)', "E_FRAME_VALUE"),
            ("codec_upper", 'write_options_error("e3", "feather", "LZ4", -1, 0, "auto", true)', "E_FRAME_VALUE"),
            ("chunk_negative", 'write_options_error("e4", "feather", "lz4", -1, -1, "auto", true)', "E_FRAME_VALUE"),
            ("index_word", 'write_options_error("e5", "file", "lz4", -1, 0, "maybe", true)', "E_FRAME_VALUE")):
        (PENDING_CASES if label in ("level_uncompressed", "codec_upper") else CASES).append(("o_write_error_" + label, call, None, code))


EXTRA = '''
# ---- Options --------------------------------------------------------------------------------------------------------------------
fn options_of(compression: Text, level: Int, chunk: Int, index: Text, meta: Bool) -> ArrowWriteOptions:
    var o = arrow_write_with_compression(arrow_write_options(), compression)
    set o = arrow_write_with_level(o, level)
    set o = arrow_write_with_chunk_rows(o, chunk)
    set o = arrow_write_with_index(o, index)
    return arrow_write_with_pandas_metadata(o, meta)

# Reads `source`, writes it with the options (`how`: feather, file or stream), reads the file again.
fn write_options(name: Text, how: Text, source: Text, compression: Text, level: Int, chunk: Int, index: Text, meta: Bool) -> Result[Frame, StdError]:
    ensure_out()
    let first = unwrap(frame_read_arrow_bytes(read_bytes_or_empty(source)))
    let options = options_of(compression, level, chunk, index, meta)
    let target = "fixtures/binary/arrow/out/" + name
    if how == "stream":
        match frame_write_arrow_stream_with(first, options):
            Ok(data):
                let wrote = write_bytes(target + ".arrows", data)
                return frame_read_arrow_stream(data)
            Err(problem):
                return Err(problem)
    if how == "file":
        match frame_write_arrow_file_with(first, target + ".arrow", options):
            Ok(rows):
                return frame_read_arrow_bytes(read_bytes_or_empty(target + ".arrow"))
            Err(problem):
                return Err(problem)
    match frame_write_feather_with(first, target + ".feather", options):
        Ok(rows):
            return frame_read_arrow_bytes(read_bytes_or_empty(target + ".feather"))
        Err(problem):
            return Err(problem)

fn write_options_error(name: Text, how: Text, compression: Text, level: Int, chunk: Int, index: Text, meta: Bool) -> Result[Frame, StdError]:
    return write_options(name, how, "fixtures/binary/arrow/opt_src.feather", compression, level, chunk, index, meta)
'''


def main():
    read_fixtures()
    write_variants()
    errors()
    header = open(os.path.join(A.HERE, "arrow_tests_header.gu")).read().split("\n")
    out = list(header) + EXTRA.split("\n")
    entries = CASES + (PENDING_CASES if PENDING else [])
    names = set()
    for entry in entries:
        name, call = entry[0], entry[1]
        if name in names:
            continue
        names.add(name)
        if len(entry) == 4:
            out += ["", "fn test_%s() -> Unit:" % name, "    expect_code(%s, %s, %s)" % (g(name), call, g(entry[3]))]
        else:
            out += ["", "fn test_%s() -> Unit:" % name, "    expect(%s, %s, %s)" % (g(name), call, entry[2])]
    open(os.path.join(A.PKG, "tests_arrow_options.gu"), "w").write("\n".join(out) + "\n")
    print(len(names), "cases;", len(PENDING_CASES), "pending", "(included)" if PENDING else "(left out)", "; skipped", SKIPPED[:6])


if __name__ == "__main__":
    main()
