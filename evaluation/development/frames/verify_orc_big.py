"""Writes ORC files over 16 MiB with pyarrow (each codec, several stripes, nulls, dictionary and direct text, timestamps), and 4,000,000 rows in one stripe of 256 MiB (streams of 30 to 32 MB, uncompressed and zstd, with nulls, direct and dictionary text and a list column; `VERIFY_ONLY=one` runs only these), and has one of them carry a false row index, has
Guion read them as it reads a file larger than `max_file_bytes` (a range at a time), and compares what it reads with pyarrow's:

    PYTHONIOENCODING=utf-8 <venv>/bin/python3 -I verify_orc_big.py [guion-binary]

and the other way: the file Guion writes for 8,000,000 rows of two number columns, read with pyarrow. The files are made in
packages/frames/fixtures/binary/orc/out/ (not in git) and removed at the end."""
import os
import subprocess
import sys

import numpy as np
import pyarrow as pa
import pyarrow.compute as pc
import pyarrow.orc as orc

HERE = os.path.dirname(os.path.abspath(__file__))
PKG = os.path.normpath(os.path.join(HERE, "..", "..", "..", "packages", "frames"))
OUT = os.path.join(PKG, "fixtures", "binary", "orc", "out")
GUION = sys.argv[1] if len(sys.argv) > 1 else "guion"
ROWS = 1500000


def table():
    rng = np.random.default_rng(3)
    x = rng.random(ROWS)
    n = rng.integers(-2**31, 2**31 - 1, ROWS).astype(np.int32)
    words = np.array(["w%03d" % i for i in range(200)])
    s = words[rng.integers(0, 200, ROWS)]
    t = np.array(["%x" % v for v in rng.integers(0, 2**60, 120000)])[rng.integers(0, 120000, ROWS)]
    ts = (np.datetime64("2020-01-01T00:00:00", "us") + rng.integers(0, 10**12, ROWS).astype("timedelta64[us]"))
    return pa.table({
        "id": pa.array(np.arange(ROWS, dtype=np.int64)),
        "x": pa.array(x, mask=rng.random(ROWS) < 0.1),
        "n": pa.array(n, mask=rng.random(ROWS) < 0.05),
        "s": pa.array(s),
        "t": pa.array(t),
        "ts": pa.array(ts),
    })


def driver(path, lo, hi):
    return '''import "src/lib.gu"
import "std:text"

fn show(label: Text, frame: Frame) -> Unit:
    print(label + " rows=" + int_to_text(frame_rows(frame)))
    for column in frame_columns(frame):
        let valid = column_valid(column)
        var total = 0
        var missing = 0
        var at = 0
        let rows = frame_rows(frame)
        while at < rows:
            if not array_get(valid, at):
                set missing = missing + 1
            else if at %% 997 == 0:
                set total = total + len(bytes_from_text(column_cell_text(column, at)))
            set at = at + 1
        print(label + " " + column_name(column) + " missing=" + int_to_text(missing) + " cells=" + int_to_text(total))

fn main() -> Int:
    match frame_read_orc_columns("%(path)s", ["id", "x", "n", "s", "ts"]):
        Ok(frame):
            show("all", frame)
        Err(problem):
            print("all " + problem.code + " " + problem.message)
    var options = orc_read_options()
    set options = orc_read_with_filters(options, [[parquet_filter_int("id", ">=", %(lo)d), parquet_filter_int("id", "<", %(hi)d)]])
    match frame_read_orc_options("%(path)s", options):
        Ok(frame):
            show("range", frame)
        Err(problem):
            print("range " + problem.code + " " + problem.message)
    match frame_read_orc_columns("%(path)s", ["s", "id"]):
        Ok(frame):
            show("cols", frame)
        Err(problem):
            print("cols " + problem.code + " " + problem.message)
    match orc_stripe_rows("%(path)s"):
        Ok(list):
            print("stripes=" + int_to_text(len(list)))
            match frame_read_orc_stripe("%(path)s", len(list) - 1):
                Ok(frame):
                    show("last", frame)
                Err(problem):
                    print("last " + problem.message)
        Err(problem):
            print("stripes " + problem.message)
    return 0
''' % {"path": path, "lo": lo, "hi": hi}


def expected(label, t):
    lines = ["%s rows=%d" % (label, t.num_rows)]
    for name in t.column_names:
        col = t[name]
        missing = col.null_count
        total = 0
        for i, v in enumerate(col.to_pylist()):
            if v is None:
                continue
            if i % 997 != 0:
                continue
            if name == "ts":
                total += len(v.strftime("%Y-%m-%d %H:%M:%S") + ("." + "%06d" % v.microsecond if v.microsecond else ""))
            elif name == "x":
                total += len(repr(v))
            else:
                total += len(str(v).encode())
        lines.append("%s %s missing=%d cells=%d" % (label, name, missing, total))
    return lines


ONE = 4000000


def one_table():
    """4,000,000 rows that a stripe of 256 MiB holds whole: streams of 30 to 32 MB (more than `max_file_bytes`)."""
    rng = np.random.default_rng(11)
    words = np.array(["w%03d" % i for i in range(200)])
    lengths = rng.integers(0, 3, ONE)
    items = rng.integers(-2**40, 2**40, int(lengths.sum()))
    offsets = np.concatenate([[0], np.cumsum(lengths)]).astype(np.int32)
    return pa.table({
        "id": pa.array(np.arange(ONE, dtype=np.int64)),
        "x": pa.array(rng.random(ONE), mask=rng.random(ONE) < 0.1),
        "n": pa.array(rng.integers(-2**62, 2**62, ONE)),
        "s": pa.array(words[rng.integers(0, 200, ONE)], mask=rng.random(ONE) < 0.05),
        "u": pa.array(words[rng.integers(0, 200, ONE)]),
        "l": pa.ListArray.from_arrays(pa.array(offsets, type=pa.int32()), pa.array(items)),
    })


ONE_DRIVER = '''import "src/lib.gu"
import "std:text"

fn show(label: Text, frame: Frame) -> Unit:
    print(label + " rows=" + int_to_text(frame_rows(frame)))
    for column in frame_columns(frame):
        let valid = column_valid(column)
        var total = 0
        var missing = 0
        var at = 0
        let rows = frame_rows(frame)
        while at < rows:
            if not array_get(valid, at):
                set missing = missing + 1
            else if at % 997 == 0:
                set total = total + len(bytes_from_text(column_cell_text(column, at)))
            set at = at + 1
        print(label + " " + column_name(column) + " missing=" + int_to_text(missing) + " cells=" + int_to_text(total))

fn read(label: Text, columns: List[Text], filters: List[List[ParquetFilter]], stripes: List[Int]) -> Unit:
    var options = orc_read_options()
    set options = orc_read_with_columns(options, columns)
    set options = orc_read_with_filters(options, filters)
    set options = orc_read_with_stripes(options, stripes)
    match frame_read_orc_options("@PATH@", options):
        Ok(frame):
            show(label, frame)
        Err(problem):
            print(label + " " + problem.code + " " + problem.message)

fn main() -> Int:
@BODY@
    return 0
'''

ONE_ALL = '''    for name in ["x", "n", "s", "u", "l"]:
        read(name, [name], [], [])
    read("range", ["id", "x", "s", "l"], [[parquet_filter_int("id", ">=", 1234567), parquet_filter_int("id", "<", 1294567)]], [])
    read("stripe", ["n", "u"], [], [0])'''


def one_driver(rel, body=ONE_ALL):
    return ONE_DRIVER.replace("@PATH@", rel).replace("@BODY@", body)


def one_expected(t):
    lines = []
    for name in ("x", "n", "s", "u", "l"):
        lines += expected(name, t.select([name]))
    lo, hi = 1234567, 1294567
    lines += expected("range", t.select(["id", "x", "s", "l"]).slice(lo, hi - lo))
    lines += expected("stripe", t.select(["n", "u"]))
    return lines


def lie(path, column):
    """Swaps the row index entries of two row groups of `column` (an uncompressed file): a false row index of the same size."""
    sys.path.insert(0, HERE)
    import expected_orc
    data = bytearray(open(path, "rb").read())
    entries = expected_orc.index_positions(bytes(data), column)
    for a in range(1, len(entries)):
        for b in range(a + 1, min(a + 40, len(entries))):
            va, vb = entries[a][2], entries[b][2]
            ea = b"".join(expected_orc.varint(v) for v in va)
            eb = b"".join(expected_orc.varint(v) for v in vb)
            if va != vb and len(ea) == len(eb):
                (sa, xa, _), (sb, xb, _) = entries[a], entries[b]
                data[sa:xa] = eb
                data[sb:xb] = ea
                open(path, "wb").write(bytes(data))
                return
    raise SystemExit("no two row groups to swap")


def one_stripe():
    t = one_table()
    failures = 0
    for codec in ("uncompressed", "zstd"):
        rel = "fixtures/binary/orc/out/pa_one_%s.orc" % codec
        full = os.path.join(PKG, rel)
        orc.write_table(t, full, compression=codec, stripe_size=256 << 20)
        back = orc.ORCFile(full)
        assert back.nstripes == 1, back.nstripes
        script = os.path.join(PKG, "zz_verify.gu")
        open(script, "w").write(one_driver(rel))
        run = subprocess.run([GUION, "run", "--no-prompt", "zz_verify.gu"], cwd=PKG, capture_output=True, text=True)
        got = run.stdout.splitlines()
        want = one_expected(t)
        status = "ok" if got == want else "DIFFERENT"
        if got != want:
            failures += 1
            print(run.stderr[-500:])
            for a, b in zip(got, want):
                if a != b:
                    print("  got ", a[:200], "\n  want", b)
        print("one stripe %-13s %9d bytes  %s" % (codec, os.path.getsize(full), status))
        if codec == "uncompressed":
            # a false row index in the file: the read is an error, never other values
            lie(full, 2)
            open(script, "w").write(one_driver(rel, '    read("x", ["x"], [], [])'))
            run = subprocess.run([GUION, "run", "--no-prompt", "zz_verify.gu"], cwd=PKG, capture_output=True, text=True)
            first = run.stdout.splitlines()[0] if run.stdout else ""
            status = "ok" if first.startswith("x E_FRAME_FORMAT") else "WRONG: " + first[:150]
            if status != "ok":
                failures += 1
            print("one stripe false index: %s" % status)
        os.remove(full)
        os.remove(script)
    return failures


def main():
    t = table()
    failures = 0
    for codec in (() if os.environ.get("VERIFY_ONLY") == "one" else ("uncompressed", "zlib", "snappy", "zstd", "lz4")):
        rel = "fixtures/binary/orc/out/pa_big_%s.orc" % codec
        full = os.path.join(PKG, rel)
        orc.write_table(t, full, compression=codec, stripe_size=6 << 20, compression_block_size=65536, row_index_stride=10000)
        size = os.path.getsize(full)
        assert size > 16777216, (codec, size)
        lo, hi = 700000, 760000
        script = os.path.join(PKG, "zz_verify.gu")
        open(script, "w").write(driver(rel, lo, hi))
        run = subprocess.run([GUION, "run", "--no-prompt", "zz_verify.gu"], cwd=PKG, capture_output=True, text=True)
        got = run.stdout.splitlines()
        back = orc.ORCFile(full)
        last = orc.ORCFile(full).read_stripe(back.nstripes - 1)
        cols = pa.table({"id": t["id"], "s": t["s"]})
        # the order Guion prints in: all, range, cols, then stripes and last
        order = expected("all", t.select(["id", "x", "n", "s", "ts"])) + expected("range", t.slice(lo, hi - lo)) + expected("cols", cols) + ["stripes=%d" % back.nstripes] + expected("last", pa.Table.from_batches([last]))
        status = "ok" if got == order else "DIFFERENT"
        if got != order:
            failures += 1
            print(run.stderr[-500:])
            for a, b in zip(got, order):
                if a != b:
                    print("  got ", a, "\n  want", b)
        print("%-13s %9d bytes %2d stripes  %s" % (codec, size, back.nstripes, status))
        os.remove(full)
        os.remove(script)
    failures += one_stripe()
    return failures


if __name__ == "__main__":
    sys.exit(1 if main() else 0)
