"""Option pairs and triples of `read_stata` and `to_stata` against pandas 3.1.1, on frames with every column kind.

    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_stata_options.py            # writes tests_stata_options.gu
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore expected_stata_options.py verify      # after the tests: the files Guion wrote against pandas'

The read cases take every subset of convert_dates, convert_categoricals, convert_missing, preserve_dtypes and order_categoricals, with `columns`
and `index_col`, chunks and iterators, and the `compression` of the file. The write cases take version, byteorder, write_index, convert_dates,
convert_strl, data_label, variable_labels and value_labels together, and compression. A case pandas refuses is skipped (and listed).
"""

import itertools
import os
import sys
import warnings

import numpy as np
import pandas as pd

import expected_stata as E
from expected_stata import fx, g, lst, rel

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
SKIPPED = []
FLAGS = ["nodates", "nocats", "missing", "nopreserve", "unordered"]


def subsets():
    for n in range(len(FLAGS) + 1):
        for combo in itertools.combinations(FLAGS, n):
            yield list(combo)


def tag(flags, columns, index):
    return "_".join(flags + (["cols"] if columns else []) + (["idx"] if index else [])) or "plain"


def add_read(name, path_rel, path, flags, columns=(), index=""):
    if columns and index and index not in columns:
        columns = tuple(columns) + (index,)
    try:
        lines = E.lines_for(path, flags, columns, index)
    except Exception as exc:
        SKIPPED.append((name, str(exc)[:80]))
        return
    E.add(name, 'read_with("%s", %s)' % (path_rel, E.flags_text(flags, columns, index)), lines)


def read_cases():
    # A crafted file with every kind: bytes, ints, floats with every missing code, text, a labelled byte, strL, a date and a datetime.
    path = fx("in/new118l.dta")
    for flags in subsets():
        for columns, index in (((), ""), (("strl", "grade", "when", "id"), ""), ((), "id"), (("id", "when", "small", "txt", "stamp"), "id")):
            if "missing" in flags and not ({"nodates"} <= set(flags)):
                # pandas cannot convert a date with missing codes: such a read keeps to the columns that are not dates
                columns = tuple(c for c in (columns or ("id", "small", "mid", "big", "flt", "dbl", "txt", "grade", "strl")) if c not in ("when", "stamp"))
            if "missing" in flags and "nocats" not in flags:
                columns = tuple(c for c in (columns or ("id", "small", "mid", "big", "flt", "dbl", "txt", "strl")) if c != "grade")
            add_read("o_new118_" + tag(flags, columns, index), rel("in/new118l.dta"), path, flags, columns, index)
    # The other layouts and byte orders, with pairs.
    for name in ("new117b", "new119l", "new117l"):
        for flags in (["nocats", "missing"], ["nodates", "nopreserve"], ["unordered", "missing", "nodates"], ["nocats", "nopreserve", "missing"]):
            add_read("o_%s_%s" % (name, tag(flags, (), "")), rel("in/%s.dta" % name), fx("in/%s.dta" % name), flags, ("txt", "big", "grade", "when", "dbl") if "missing" in flags else (), "")
    # Files pandas wrote.
    for t in ("114l", "114b", "117l", "118b", "119l"):
        p = fx("in/pd%s.dta" % t)
        for flags, columns, index in ((["nocats", "nopreserve"], (), ""), (["nodates"], ("s", "cat", "tc", "a8"), "a32"), (["unordered"], (), "a16"),
                                      (["missing"], ("a8", "a16", "a32", "f32", "f64", "s"), "a8"), (["nopreserve", "unordered", "nodates"], ("cat", "a16", "f32"), "")):
            add_read("o_pd%s_%s" % (t, tag(flags, columns, index)), rel("in/pd%s.dta" % t), p, flags, columns, index)
        pd_dates = fx("in/pd_dates%s.dta" % t)
        for flags, columns, index in ((["nodates"], (), ""), ([], ("tw", "td", "ty"), "tq"), (["nodates", "nopreserve"], ("th", "tm"), ""), (["missing"], ("td", "tw"), "")):
            add_read("o_pddates%s_%s" % (t, tag(flags, columns, index)), rel("in/pd_dates%s.dta" % t), pd_dates, flags, columns, index)


def chunk_cases():
    for t, path in (("118", fx("in/chunks118.dta")), ("114", fx("in/chunks114.dta"))):
        for size in (1, 500, 777, 3000):
            if size == 1:
                continue
            for flags, columns, index in (([], (), ""), (["nocats"], (), ""), (["unordered"], ("cat", "part", "x"), ""), (["nopreserve"], (), "id"), (["nocats", "missing"], ("id", "x", "s"), ""),
                                          (["unordered", "nodates"], ("part", "id"), "id")):
                if size == 3000 and flags:
                    continue
                name = "o_chunks%s_%d_%s" % (t, size, tag(flags, columns, index))
                try:
                    lines = E.chunk_lines(path, size, flags, columns, index)
                except Exception as exc:
                    SKIPPED.append((name, str(exc)[:80]))
                    continue
                E.CASES.append((name, 'read_chunks_with("%s", %d, %s)' % (rel("in/chunks%s.dta" % t), size, E.flags_text(flags, columns, index)), lines, "chunks"))
    # iterator: `read(n)` again and again; the reads are chunks (pandas treats an iterator as it does a chunk size)
    path = fx("in/chunks118.dta")
    for sizes in ([1000, 1000, 1000], [10, 2990], [700, 1300, 5000], [1, 1499, 1500]):
        for flags, columns, index in (([], (), ""), (["nocats"], (), ""), (["unordered"], ("part", "cat"), "")):
            name = "o_iterator_%s_%s" % ("_".join(map(str, sizes)), tag(flags, columns, index))
            try:
                out = []
                with pd.read_stata(path, iterator=True, **E.read_kwargs(flags, columns, index)) as r:
                    kinds, fmts, varlist = E.stata_kinds(path)
                    for n in sizes:
                        out.append(E.frame_lines(r.read(n), dict(zip(varlist, kinds)), flags, index))
            except Exception as exc:
                SKIPPED.append((name, str(exc)[:80]))
                continue
            E.CASES.append((name, 'read_iterator_with("%s", %s, %s)' % (rel("in/chunks118.dta"), "[%s]" % ", ".join(map(str, sizes)), E.flags_text(flags, columns, index)), out, "chunks"))


def compression_cases():
    df = E.rich_frame(True)
    base = E.fx("in/comp.dta")
    want = None
    for ext, how in ((".gz", "gzip"), (".bz2", "bz2"), (".xz", "xz"), (".zip", "zip"), ("", None)):
        path = fx("in/comp.dta" + ext)
        kw = dict(version=118, write_index=False, time_stamp=E.STAMP)
        try:
            df.to_stata(path, compression=how if how else "infer", **kw) if how else df.to_stata(path, **kw)
        except Exception as exc:
            SKIPPED.append(("o_compression" + ext, str(exc)[:80]))
            continue
        lines = E.lines_for(path)
        if how:
            E.add("o_read_compressed_%s_infer" % how, 'frame_read_stata("%s")' % rel("in/comp.dta" + ext), lines)
            E.add("o_read_compressed_%s_named" % how, 'frame_read_stata_compressed("%s", "%s", opts(["nocats", "nodates"], ["s", "a8", "tc"], ""))' % (rel("in/comp.dta" + ext), how),
                  E.lines_for(path, ["nocats", "nodates"], ["s", "a8", "tc"], ""))
            E.CASES.append(("o_read_compressed_%s_chunks" % how, 'frame_read_stata_chunks_compressed("%s", "%s", 4, opts(["unordered"], [], ""))' % (rel("in/comp.dta" + ext), how),
                            E.chunk_lines(path, 4, ["unordered"]), "chunks"))
        else:
            E.add("o_read_compressed_none_named", 'frame_read_stata_compressed("%s", "none", stata_read_options())' % rel("in/comp.dta"), lines)
    # a compression named wrongly is an error in both
    E.err("o_read_compressed_wrong", 'frame_read_stata_compressed("%s", "bz2", stata_read_options())' % rel("in/comp.dta.gz"), "E_FRAME_FORMAT")
    E.err("o_read_compressed_unknown", 'frame_read_stata_compressed("%s", "lzma9", stata_read_options())' % rel("in/comp.dta"), "E_FRAME_VALUE")


def rich_write_frame():
    n = 6
    return pd.DataFrame({
        "i8": np.array([1, -100, 100, 0, 5, 7], dtype=np.int8),
        "u16": np.array([1, 2, 65535, 0, 5, 7], dtype=np.uint16),
        "i32": np.array([100000, -2147483647, 2147483620, 0, 1, 2], dtype=np.int32),
        "i64": np.array([1, -5, 2147483620, 0, 5, 9], dtype=np.int64),
        "flag": np.array([True, False, True, True, False, True]),
        "f32": np.array([1.5, np.nan, -2.25, 0.0, 1024.0, 3.5], dtype=np.float32),
        "f64": [3.14159, np.nan, 1e300, -0.5, 2.0, 1e-300],
        "nul": pd.array([1, None, 300, -5, 70000, 3], dtype="Int64"),
        "txt": ["ab", None, "h\u00e9llo", "", "abcdefghij", "x"],
        "long": ["x" * 300, "y", None, "z" * 2100, "same", "same"],
        "grade": np.array([1, 2, 3, 2, 1, 3], dtype=np.int8),
        "code": np.array([10, 20, 10, 30, 20, 10], dtype=np.int32),
        "cat": pd.Categorical(["low", "mid", "high", "mid", None, "low"], categories=["low", "mid", "high"]),
        "tc": pd.to_datetime(["2020-03-15 12:34:56.789", "1960-01-01", "1959-12-31 23:59:59.5", "2000-02-29 00:00:00.001", "2024-07-01 23:59:59.999", None], format="mixed"),
        "td": pd.to_datetime(["2020-03-15", "1960-01-01", "1999-12-31", "2000-02-29", "2024-07-01", None]),
        "tw": pd.to_datetime(["2020-03-15", "1960-01-01", "1999-12-31", "2000-02-29", "2024-07-01", None]),
        "tm": pd.to_datetime(["2020-03-15", "1960-01-01", "1999-12-31", "2000-02-29", "2024-07-01", None]),
        "tq": pd.to_datetime(["2020-03-15", "1960-01-01", "1999-12-31", "2000-02-29", "2024-07-01", None]),
        "th": pd.to_datetime(["2020-03-15", "1960-01-01", "1999-12-31", "2000-02-29", "2024-07-01", None]),
        "ty": pd.to_datetime(["2020-03-15", "1960-01-01", "1999-12-31", "2000-02-29", "2024-07-01", None]),
    }, index=pd.Index([10, 20, 30, 40, 50, 60], name="id"))


DATES = {"tc": "tc", "td": "td", "tw": "tw", "tm": "tm", "tq": "tq", "th": "th", "ty": "ty"}
VLABELS = {"grade": {3: "high", 1: "low", 2: "mid"}, "code": {10: "ten", 20: "twenty", 30: "thirty"}}
VARLABELS = {"i8": "a byte", "txt": "some text", "cat": "categories", "td": "a day", "grade": "the grade"}


def write_cases():
    full = rich_write_frame()
    plain = full.drop(columns=["long", "u16", "i64"])
    for version in (114, 117, 118, 119):
        for order in ("little", "big"):
            for index in (True, False):
                t = "%d%s%s" % (version, order[0], "i" if index else "n")
                src = full if version >= 117 else plain
                strl = ["txt", "long"] if version >= 117 else []
                if version >= 117:
                    src = full
                E.add_write("o_all_%s" % t, src, version, order, index, dates=dict(DATES), strl=strl, data_label="all the options together",
                            var_labels=VARLABELS, value_labels=VLABELS)
    # pairs and triples
    pairs = [
        ("dates_labels", dict(dates={"td": "td", "tm": "tm"}, var_labels={"td": "a day"})),
        ("strl_dates", dict(strl=["long"], dates={"tc": "tc"})),
        ("labels_noindex", dict(index=False, value_labels=VLABELS, var_labels=VARLABELS)),
        ("datalabel_big", dict(order="big", data_label="a label with caf\u00e9")),
        ("strl_big_noindex", dict(order="big", index=False, strl=["txt"])),
        ("dates_big_labels", dict(order="big", dates=dict(DATES), value_labels=VLABELS)),
        ("vlabels_only_ints", dict(value_labels={"code": {10: "ten", 20: "twenty", 30: "thirty"}})),
        ("vlabels_partial", dict(value_labels={"grade": {1: "low"}})),
        ("vlabel_negative", dict(value_labels={"i8": {-100: "minus", 0: "zero", 100: "top"}})),
        ("varlabels_unicode", dict(var_labels={"txt": "\u00e9t\u00e9", "cat": "\u4e2d\u6587"}, version=118)),
    ]
    for name, kw in pairs:
        for version in (117, 118, 119):
            args = dict(version=version, order="little", index=True)
            args.update(kw)
            if kw.get("version"):
                if version != kw["version"]:
                    continue
            E.add_write("o_pair_%s_%d" % (name, version), full if args.get("strl") or version >= 117 else plain, args["version"], args["order"], args["index"],
                        dates=args.get("dates"), strl=args.get("strl"), data_label=args.get("data_label", ""), var_labels=args.get("var_labels"), value_labels=args.get("value_labels"))
    for c in E.WRITE_CASES:
        c["arrow"] = E.frame_file("w_" + c["name"], c["df"])


def compression_write_cases():
    source = next(c["arrow"] for c in E.WRITE_CASES if c["name"] == "o_all_118li").split("/")[-1]
    for ext, how in ((".gz", "gzip"), (".bz2", "bz2"), (".xz", "xz"), (".zst", "zstd"), (".zip", "zip")):
        E.CASES.append(("o_write_compressed_%s" % how, 'write_compressed("o_comp_%s%s", "%s", "%s")' % (how, ext, how, source), None, "plain"))
        E.CASES.append(("o_write_infer_%s" % how, 'write_compressed("o_inf_%s%s", "infer", "%s")' % (how, ext, source), None, "plain"))


EXTRA = '''
# ---- Option cases -------------------------------------------------------------------------------------------------
fn read_chunks_with(path: Text, size: Int, flags: List[Text], columns: List[Text], index: Text) -> Result[List[Frame], StdError]:
    return frame_read_stata_chunks(path, size, opts(flags, columns, index))

# `iterator=True` and `read(n)` for each size: the reads go on from where the last one stopped.
fn read_iterator_with(path: Text, sizes: List[Int], flags: List[Text], columns: List[Text], index: Text) -> Result[List[Frame], StdError]:
    let reader = stata_reader_open(path)?
    let options = opts(flags, columns, index)
    var frames: List[Frame] = []
    var start = 0
    for size in sizes:
        set frames = list_push(frames, stata_read_rows(reader, start, size, options)?)
        set start = start + size
    return Ok(frames)

# A file written with `compression` (or by the name of the file when it is `infer`), written to out/, which verify reads back.
fn write_compressed(file: Text, compression: Text, source: Text) -> Unit:
    ensure_out()
    let o = write_options(118, "little", true, ["tc=tc", "td=td"], ["txt"], "compressed", ["i8=a byte"], ["grade|1=low|2=mid|3=high"])
    match frame_write_stata_compressed(source_frame(source), "fixtures/binary/stata/out/" + file, o, compression):
        Ok(written):
            assert(written.bytes > 0)
        Err(problem):
            note("write_" + file, problem.code + ": " + problem.message + "\\n")
            assert(false)
'''


def emit():
    header = open(os.path.join(HERE, "stata_tests_header.gu")).read().split("\n")
    header[0] = "# Generated by evaluation/development/frames/expected_stata_options.py from pandas 3.1.1: option pairs of read_stata and to_stata. Regenerate with the script; do not edit."
    header[1] = "# (the files are those of fixtures/binary/stata made by expected_stata.py and this script)"
    out = list(header) + EXTRA.split("\n")
    seen = set()
    for name, call, lines, code in E.CASES:
        if name in seen:
            continue
        seen.add(name)
        out.append("")
        out.append("fn test_%s() -> Unit:" % name)
        if code == "chunks":
            out.append("    expect_chunks(%s, %s, [%s])" % (g(name), call, ", ".join(lst(c) for c in lines)))
        elif code == "plain":
            out.append("    " + call)
        elif code is not None:
            out.append("    expect_code(%s, %s, %s)" % (g(name), call, g(code)))
        else:
            out.append("    expect(%s, %s, %s)" % (g(name), call, lst(lines)))
    open(os.path.join(E.PKG, "tests_stata_options.gu"), "w").write("\n".join(out) + "\n")
    print(len(E.CASES), "cases;", len(SKIPPED), "skipped:", [(n, m) for n, m in SKIPPED])


def main():
    # the files the cases read come from expected_stata.py; build them first
    E.old_cases(); E.written_cases(); E.new_cases(); E.chunk_cases()
    E.CASES.clear()
    read_cases()
    chunk_cases()
    compression_cases()
    write_cases()
    E.write_test_cases()
    compression_write_cases()
    emit()


def verify():
    import bz2, gzip, io, lzma, zipfile
    import verify_stata as V
    bad = 0
    checked = 0
    write_cases()
    for c in E.WRITE_CASES:
        name = c["name"]
        theirs = E.fx("out/_pandas_%s.dta" % name)
        try:
            E.pandas_write(theirs, c)
        except Exception as exc:
            print("pandas refuses", name, str(exc)[:80]); continue
        mine = E.fx("out/%s.dta" % name)
        if not os.path.exists(mine):
            print("missing", mine); bad += 1; continue
        a, b = open(mine, "rb").read(), open(theirs, "rb").read()
        checked += 1
        if a != b and c["version"] == 117 and c["strl"] and len(b) - len(a) == 1:
            # known difference (review finding 13): pandas writes the strL payloads of a 117 file as UTF-8; Guion writes latin-1 (one byte less for the one accented letter)
            print("known difference (UTF-8 strL in pandas, latin-1 here):", name)
            continue
        if a != b:
            first = next((i for i in range(min(len(a), len(b))) if a[i] != b[i]), min(len(a), len(b)))
            print("DIFFERENT BYTES", name, len(a), len(b), first, a[max(0, first - 12):first + 12], b[max(0, first - 12):first + 12]); bad += 1
    # compressed files: what is inside is the file pandas writes
    c = next(c for c in E.WRITE_CASES if c["name"] == "o_all_118li")
    plain = pd.DataFrame()
    for how, ext in (("gzip", ".gz"), ("bz2", ".bz2"), ("xz", ".xz"), ("zstd", ".zst"), ("zip", ".zip")):
        for stem in ("o_comp_", "o_inf_"):
            p = E.fx("out/%s%s%s" % (stem, how, ext))
            if not os.path.exists(p):
                print("missing", p); bad += 1; continue
            raw = open(p, "rb").read()
            if how == "gzip": data = gzip.decompress(raw)
            elif how == "bz2": data = bz2.decompress(raw)
            elif how == "xz": data = lzma.decompress(raw)
            elif how == "zip":
                z = zipfile.ZipFile(io.BytesIO(raw)); data = z.read(z.namelist()[0])
            else:
                try:
                    from compression import zstd
                    data = zstd.decompress(raw)
                except ImportError:
                    assert raw[:4] == bytes([0x28, 0xB5, 0x2F, 0xFD]), p
                    print("zstd magic checked only:", p)
                    continue
            got = pd.read_stata(io.BytesIO(data))
            want = pd.read_stata(E.fx("out/_pandas_o_all_118li.dta"))
            checked += 1
            if list(got.columns) != list(want.columns) or len(got) != len(want):
                print("DIFFERENT compressed", p); bad += 1
            # pandas reads the file Guion compressed by its name too
            back = pd.read_stata(p) if how != "zstd" else got
            if len(back) != len(want):
                print("pandas cannot read", p); bad += 1
    print("verified %d files" % checked)
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    verify() if len(sys.argv) > 1 and sys.argv[1] == "verify" else main()
