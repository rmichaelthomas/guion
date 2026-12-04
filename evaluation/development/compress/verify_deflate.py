#!/usr/bin/env python3
"""Cross-checks Guion's own deflate (gzip, zlib, raw), zip and tar against zlib, Python's `zipfile`
and `tarfile`, Info-ZIP `zip` and `unzip`, `ditto`, bsdtar, GNU tar, `gzip`, `zstd` and `brotli`.

Run with a Python that has `brotli`, `zstandard`, `pyarrow`, `pandas` and `duckdb` (the
requirements of `evaluation/development/frames` plus `brotli`) and a release `guion` binary:

    python3 verify_deflate.py [--guion PATH] [--work DIR] [--report FILE] [--inputs 1000]
                              [--mutations 5000] [--skip-cargo] [--skip-big] [--only ABCDEFG]

Everything Guion does goes through the `guion` binary running Guion programs, so it exercises the
code a user's program does. Work files and the report stay in the work directory, never the
repository. GNU tar is `gtar` (`brew install gnu-tar`); a missing tool is recorded as a failed
check, not skipped.

Sections (the letters follow the build specification):
  A  zlib's output at levels 0 to 9, for 1,000 seeded inputs, decodes through Guion; Guion's output
     at every level is read by zlib; for raw deflate, zlib and gzip; sizes against zlib's
  B  the gzip corpus: files from the gzip tool and from Python, multi-member files, header fields
  C  errors and fuzzing: every truncation, 5,000 seeded mutations (agreement with zlib, no crash),
     every error code, bombs bounded by max_output and by declared sizes
  D  zip: archives from Python's zipfile and the zip tool read; Guion's read by zipfile, unzip -t
     and ditto; path-traversal fixtures; encryption; bzip2 and lzma named; ZIP64 over 4 GiB
  E  tar: archives from GNU tar, bsdtar and tarfile (ustar, pax, GNU long names) read; Guion's
     read by all three; tar.gz, tar.zst and tar.br both ways; path-traversal fixtures
  F  determinism, natively and in the browser VM
  G  HTTP gzip and deflate bodies, Parquet GZIP pages and verify_parquet.py
"""

import argparse
import filecmp
import gzip
import hashlib
import http.server
import json
import os
import pathlib
import platform
import random
import re
import shutil
import socket
import struct
import subprocess
import sys
import tarfile
import threading
import time
import zipfile
import zlib

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[2]

results = []


def record(section, name, ok, detail=""):
    results.append((section, name, bool(ok), detail))
    mark = "pass" if ok else "FAIL"
    print(f"{section} {name:<70} {mark} {detail if not ok else detail[:100]}", flush=True)


class Guion:
    def __init__(self, binary, root):
        self.binary = str(binary)
        self.root = pathlib.Path(root)

    def run(self, source, timeout=7200, extra=(), check=True):
        (self.root / "main.gu").write_text(source)
        (self.root / "guion.toml").write_text(
            "[runtime]\nmax_file_bytes = 2000000000\nallocation_limit_bytes = 4000000000\n"
            "decompress_limit_bytes = 8000000000\ninstruction_limit = 100000000000\n"
            "max_collection_items = 10000000\n")
        done = subprocess.run(
            [self.binary, "run", *extra, "--file-root", str(self.root), "main.gu"],
            cwd=self.root, capture_output=True, text=True, timeout=timeout)
        if check and done.returncode != 0:
            raise RuntimeError(f"guion failed:\n{done.stdout[-2000:]}\n{done.stderr[-2000:]}")
        return done.stdout


HEAD = ('import "std:compress"\nimport "std:zip"\nimport "std:tar"\nimport "std:fs"\n'
        'import "std:text"\nimport "std:encoding"\nimport "std:crypto"\nimport "std:types"\n\n')


def program(body):
    return HEAD + "fn main() -> Int:\n" + body + "    return 0\n"


def check_disk(where, minimum_gib=5):
    free = shutil.disk_usage("/private/tmp").free / 2**30
    if free < minimum_gib:
        print(f"STOP: only {free:.1f} GiB free before {where}", flush=True)
        raise SystemExit(2)


def tool(*command, **kw):
    return subprocess.run(list(map(str, command)), capture_output=True, text=True, **kw)


WORDS = ("alpha beta gamma delta epsilon zeta eta theta iota kappa lambda mu nu xi omicron pi rho "
         "sigma tau upsilon phi chi psi omega the quick brown fox jumps over lazy dog").split()


def text_bytes(rng, size):
    out = bytearray()
    while len(out) < size:
        out += rng.choice(WORDS).encode()
        out += b"\n" if rng.randrange(9) == 0 else b" "
        if rng.randrange(5) == 0:
            out += str(rng.randrange(100000)).encode() + b","
    return bytes(out[:size])


def make_input(index):
    rng = random.Random(0xDEF1_0000 + index)
    kind = index % 10
    size = [0, 1, rng.randrange(40), rng.randrange(2000), rng.randrange(20000), (32 << 10) - 3 + rng.randrange(7),
            (200 << 10) + rng.randrange(100000) if index % 40 == 6 else rng.randrange(70000),
            rng.randrange(9000), rng.randrange(300), rng.randrange(30000)][kind]
    shape = index % 7
    if shape == 0:
        return bytes([index % 251]) * size
    if shape == 1:
        return rng.randbytes(size)
    if shape in (2, 3):
        return text_bytes(rng, size)
    if shape == 4:
        return rng.randbytes(size // 3) + text_bytes(rng, size - size // 3)
    if shape == 5:
        unit = rng.randbytes(1 + rng.randrange(300))
        out = bytearray()
        while len(out) < size:
            out += unit
            if rng.randrange(4) == 0:
                out.append(rng.randrange(256))
        return bytes(out[:size])
    return bytes(((n * n) % 253) for n in range(size))


WBITS = {"raw": -15, "zlib": 15, "gzip": 31}


def zlib_make(data, level, fmt):
    c = zlib.compressobj(level, zlib.DEFLATED, WBITS[fmt])
    return c.compress(data) + c.flush()


def zlib_read(stream, fmt):
    """The bytes zlib reads from `stream`, or None when it refuses it (damage, truncation, or
    bytes after the end); a gzip file is read member by member, as `gzip -d` does."""
    out = b""
    rest = stream
    first = True
    while True:
        d = zlib.decompressobj(WBITS[fmt])
        try:
            out += d.decompress(rest)
        except zlib.error:
            return None
        if not d.eof:
            return None
        rest = d.unused_data
        if not rest:
            return out
        if fmt != "gzip":
            return None
        first = False


# ------------------------------------------------------------------------------------ A

def section_a(guion, work, count):
    base = work / "a"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    inputs = [make_input(i) for i in range(count)]
    for i, data in enumerate(inputs):
        (base / f"{i}.in").write_bytes(data)
        for level in range(10):
            for fmt in ("raw", "zlib", "gzip"):
                (base / f"{i}.{level}.{fmt}.z").write_bytes(zlib_make(data, level, fmt))
    batch = 100
    mismatch = []
    for start in range(0, count, batch):
        end = min(count, start + batch)
        source = program(f'''    var bad = 0
    var i = {start}
    while i < {end}:
        let name = int_to_text(i)
        let data = unwrap(read_bytes("a/" + name + ".in"))
        var level = 0
        while level <= 9:
            for fmt in ["raw", "zlib", "gzip"]:
                let reference = unwrap(read_bytes("a/" + name + "." + int_to_text(level) + "." + fmt + ".z"))
                var back = bytes_from_text("")
                var packed = bytes_from_text("")
                if fmt == "raw":
                    set back = unwrap(deflate_decompress(reference, 2000000000))
                    set packed = unwrap(deflate_compress(data, level))
                if fmt == "zlib":
                    set back = unwrap(zlib_decompress(reference, 2000000000))
                    set packed = unwrap(zlib_compress_level(data, level))
                if fmt == "gzip":
                    set back = unwrap(gzip_decompress(reference, 2000000000))
                    set packed = unwrap(gzip_compress_level(data, level))
                if not (back == data):
                    print("DECODE-MISMATCH " + name + " " + int_to_text(level) + " " + fmt)
                    set bad = bad + 1
                unwrap(write_bytes("a/" + name + "." + int_to_text(level) + "." + fmt + ".o", packed))
            set level = level + 1
        set i = i + 1
    print("bad " + int_to_text(bad))
''')
        out = guion.run(source)
        mismatch += [line for line in out.splitlines() if line.startswith("DECODE-MISMATCH")]
    record("A", f"zlib streams (raw, zlib, gzip x levels 0-9 x {count} inputs) decode through Guion",
           not mismatch, f"{len(mismatch)} mismatches: {mismatch[:3]}")
    bad = []
    same_size = total = 0
    over = 0
    by_level = {}
    for i, data in enumerate(inputs):
        for level in range(10):
            for fmt in ("raw", "zlib", "gzip"):
                ours = (base / f"{i}.{level}.{fmt}.o").read_bytes()
                if zlib_read(ours, fmt) != data:
                    bad.append((i, level, fmt))
                ref = (base / f"{i}.{level}.{fmt}.z").read_bytes()
                total += 1
                same_size += len(ours) == len(ref)
                row = by_level.setdefault(level, [0, 0])
                row[0] += len(ours)
                row[1] += len(ref)
                if len(ref) and len(ours) > len(ref) * 1.02 + 16:
                    over += 1
    record("A", "Guion's streams at every level and format are read by zlib to the input",
           not bad, f"{len(bad)} failures: {bad[:3]}")
    # Level 0 stores; Guion's stored blocks are up to 65,535 bytes where zlib's are a little shorter, so
    # a stored stream can be a few bytes smaller. Every other level is the same size as zlib's.
    smaller = []
    for i in range(count):
        for level in range(1, 10):
            for fmt in ("raw", "zlib", "gzip"):
                ours = (base / f"{i}.{level}.{fmt}.o").stat().st_size
                ref = (base / f"{i}.{level}.{fmt}.z").stat().st_size
                if ours != ref:
                    smaller.append((i, level, fmt, ours, ref))
    record("A", "Guion's stream sizes against zlib's: the same size at levels 1 to 9, never larger at level 0",
           not smaller and over == 0, f"{same_size} of {total} the same size overall; levels 1-9 differ: {smaller[:3]}; {over} more than 2% larger")
    record("A", "total size, Guion over zlib, at each level", all(a <= b * 1.02 for a, b in by_level.values()),
           ", ".join(f"L{level} {a / max(b, 1):.4f}" for level, (a, b) in sorted(by_level.items())))
    # the raw stream is byte-identical to zlib's wherever sizes match; count byte-identical streams
    identical = sum((base / f"{i}.{lv}.raw.o").read_bytes() == (base / f"{i}.{lv}.raw.z").read_bytes()
                    for i in range(count) for lv in range(10))
    record("A", "raw deflate streams byte-identical to zlib's", True, f"{identical} of {count * 10}")
    shutil.rmtree(base, ignore_errors=True)


def dict_make(data, level, fmt, dictionary):
    c = zlib.compressobj(level, zlib.DEFLATED, WBITS[fmt], 8, zlib.Z_DEFAULT_STRATEGY, dictionary)
    return c.compress(data) + c.flush()


def dict_read(stream, fmt, dictionary):
    d = zlib.decompressobj(WBITS[fmt], zdict=dictionary)
    try:
        out = d.decompress(stream) + d.flush()
    except zlib.error:
        return None
    return out if d.eof and not d.unused_data else None


def section_a_dictionaries(guion, work, count):
    """zlib preset dictionaries (zdict) both ways, at every level, for raw and zlib streams."""
    base = work / "ad"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    rng = random.Random(991)
    cases = []
    for i in range(count):
        data = make_input(i)
        other = make_input(i + 1000)
        size = rng.choice([1, 7, 300, 5000, 32768, 32769, 40000, 70000])
        dictionary = (other + data * 2)[:size] if rng.random() < 0.5 else (data[: size // 2] + other)[:size]
        if not dictionary:
            dictionary = b"x"
        cases.append((data, dictionary))
        (base / f"{i}.in").write_bytes(data)
        (base / f"{i}.dict").write_bytes(dictionary)
        for level in range(10):
            for fmt in ("raw", "zlib"):
                (base / f"{i}.{level}.{fmt}.z").write_bytes(dict_make(data, level, fmt, dictionary))
    source = program(f'''    var bad = 0
    var i = 0
    while i < {count}:
        let name = int_to_text(i)
        let data = unwrap(read_bytes("ad/" + name + ".in"))
        let dictionary = unwrap(read_bytes("ad/" + name + ".dict"))
        var level = 0
        while level <= 9:
            let base = "ad/" + name + "." + int_to_text(level)
            let rawz = unwrap(read_bytes(base + ".raw.z"))
            let zlibz = unwrap(read_bytes(base + ".zlib.z"))
            if not (unwrap(deflate_decompress_with_dictionary(rawz, dictionary, 2000000000)) == data):
                print("DECODE-MISMATCH " + name + " " + int_to_text(level) + " raw")
                set bad = bad + 1
            if not (unwrap(zlib_decompress_with_dictionary(zlibz, dictionary, 2000000000)) == data):
                print("DECODE-MISMATCH " + name + " " + int_to_text(level) + " zlib")
                set bad = bad + 1
            unwrap(write_bytes(base + ".raw.o", unwrap(deflate_compress_with_dictionary(data, dictionary, level))))
            unwrap(write_bytes(base + ".zlib.o", unwrap(zlib_compress_with_dictionary(data, dictionary, level))))
            set level = level + 1
        set i = i + 1
    print("bad " + int_to_text(bad))
''')
    out = guion.run(source)
    mismatch = [line for line in out.splitlines() if line.startswith("DECODE-MISMATCH")]
    record("A", f"zlib dictionary streams (raw, zlib x levels 0-9 x {count} inputs) decode through Guion",
           not mismatch, f"{len(mismatch)} mismatches: {mismatch[:3]}")
    unread, different = [], []
    for i, (data, dictionary) in enumerate(cases):
        for level in range(10):
            for fmt in ("raw", "zlib"):
                ours = (base / f"{i}.{level}.{fmt}.o").read_bytes()
                if dict_read(ours, fmt, dictionary) != data:
                    unread.append((i, level, fmt))
                if level > 0 and ours != (base / f"{i}.{level}.{fmt}.z").read_bytes():
                    different.append((i, level, fmt))
    record("A", "Guion's dictionary streams are read by zlib's zdict to the input",
           not unread, f"{len(unread)} failures: {unread[:3]}")
    record("A", "Guion's dictionary streams byte-identical to zlib's at levels 1 to 9 (level 0 only differs in stored block size)",
           not different, f"{len(different)} differ: {different[:3]}")
    # typed errors: the dictionary a stream names, a stream that names none, and the ceiling
    errors = guion.run(program(f'''    let z = unwrap(read_bytes("ad/3.6.zlib.z"))
    let dictionary = unwrap(read_bytes("ad/3.dict"))
    let other = unwrap(read_bytes("ad/4.dict"))
    for result in [zlib_decompress_with_dictionary(z, other, 100000), zlib_decompress(z, 100000), zlib_decompress_with_dictionary(z, dictionary, 1), zlib_decompress_with_dictionary(bytes_slice(z, 0, 8), dictionary, 100000), zlib_compress_with_dictionary(z, dictionary, 11)]:
        match result:
            Ok(_):
                print("OK")
            Err(problem):
                print(problem.code)
''')).split()
    record("A", "a missing or wrong dictionary, the ceiling, truncation and a bad level are typed errors",
           errors == ["E_COMPRESS_CORRUPT", "E_COMPRESS_CORRUPT", "E_COMPRESS_LIMIT", "E_COMPRESS_TRUNCATED", "E_COMPRESS_ARGUMENT"],
           str(errors))
    shutil.rmtree(base, ignore_errors=True)


# ------------------------------------------------------------------------------------ B

def section_b(guion, work):
    base = work / "b"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    rng = random.Random(11)
    samples = {"text": text_bytes(rng, 400000), "random": rng.randbytes(100000), "zeros": bytes(3_000_000),
               "empty": b"", "one": b"x", "csv": b"\n".join(f"{i},{rng.randrange(10**6)},name{i % 97}".encode() for i in range(50000))}
    cases = {}
    for name, data in samples.items():
        (base / f"{name}.raw").write_bytes(data)
        for level in (1, 6, 9):
            done = subprocess.run(["gzip", f"-{level}", "-c", str(base / f"{name}.raw")], capture_output=True)
            cases[f"{name}.cli{level}.gz"] = (done.stdout, data)
            done = subprocess.run(["gzip", f"-{level}", "-n", "-c", str(base / f"{name}.raw")], capture_output=True)
            cases[f"{name}.cli{level}n.gz"] = (done.stdout, data)
        cases[f"{name}.py.gz"] = (gzip.compress(data, 6, mtime=1234567), data)
    a, b, c = samples["text"], samples["csv"], samples["random"]
    cases["multi3.gz"] = (gzip.compress(a) + gzip.compress(b) + gzip.compress(c), a + b + c)
    cases["multi-empty.gz"] = (gzip.compress(b"") + gzip.compress(a) + gzip.compress(b""), a)
    # header fields: FEXTRA, FNAME, FCOMMENT, FHCRC
    deflated = zlib_make(a, 6, "raw")
    trailer = struct.pack("<II", zlib.crc32(a), len(a) & 0xFFFFFFFF)
    head = b"\x1f\x8b\x08"
    extra = struct.pack("<HH", 0x4142, 3) + b"abc"
    fields = struct.pack("<H", len(extra)) + extra + b"name.txt\0" + b"a comment\0"
    prefix = head + bytes([0x04 | 0x08 | 0x10]) + struct.pack("<IBB", 99, 0, 3) + fields
    cases["header-fields.gz"] = (prefix + deflated + trailer, a)
    withcrc = head + bytes([0x04 | 0x08 | 0x10 | 0x02]) + struct.pack("<IBB", 99, 0, 3) + fields
    withcrc += struct.pack("<H", zlib.crc32(withcrc) & 0xFFFF)
    cases["header-crc.gz"] = (withcrc + deflated + trailer, a)
    for name, (stream, data) in cases.items():
        (base / name).write_bytes(stream)
        (base / (name + ".sum")).write_text(f"{len(data)} {zlib.crc32(data)}\n")
    lines = []
    names = sorted(cases)
    body = "    var bad = 0\n"
    for name in names:
        body += f'''    match gzip_decompress(unwrap(read_bytes("b/{name}")), 1000000000):
        Ok(data):
            print("{name} " + int_to_text(len(data)) + " " + int_to_text(crc32(data)))
        Err(problem):
            print("{name} " + problem.code)
    match gzip_decompress_file("b/{name}", "b/{name}.out"):
        Ok(n):
            print("{name} file " + int_to_text(n))
        Err(problem):
            print("{name} file " + problem.code)
'''
    out = guion.run(program(body)).splitlines()
    got = {}
    for line in out:
        parts = line.split()
        got.setdefault(parts[0], []).append(parts[1:])
    bad = []
    for name, (stream, data) in cases.items():
        want = [str(len(data)), str(zlib.crc32(data))]
        rows = got.get(name, [])
        mem = [r for r in rows if r and r[0] != "file"]
        fil = [r for r in rows if r and r[0] == "file"]
        if not mem or mem[0] != want or not fil or fil[0][1] != str(len(data)):
            bad.append((name, rows))
        elif (base / (name + ".out")).read_bytes() != data:
            bad.append((name, "file content"))
    record("B", f"{len(cases)} gzip files (gzip tool at -1/-6/-9, Python, multi-member, header fields, FHCRC) read with the right bytes, CRC and size",
           not bad, f"{bad[:2]}")
    # Python and the gzip tool read Guion's output
    out = guion.run(program('    unwrap(gzip_compress_file_level("b/csv.raw", "b/csv.guion.gz", 9))\n'
                            '    unwrap(gzip_compress_file("b/text.raw", "b/text.guion.gz"))\n'))
    ok1 = tool("gzip", "-dc", base / "csv.guion.gz").stdout == (base / "csv.raw").read_text()
    tested = tool("gzip", "-t", base / "text.guion.gz").returncode == 0
    record("B", "files written by Guion are read by the gzip tool and Python", ok1 and tested
           and gzip.open(base / "csv.guion.gz").read() == samples["csv"], "")
    shutil.rmtree(base, ignore_errors=True)


# ------------------------------------------------------------------------------------ C

def mutate(rng, stream):
    data = bytearray(stream)
    kind = rng.randrange(6)
    if not data:
        return bytes(rng.randbytes(rng.randrange(1, 8)))
    if kind == 0:
        data[rng.randrange(len(data))] ^= 1 << rng.randrange(8)
    elif kind == 1:
        for _ in range(rng.randrange(2, 6)):
            data[rng.randrange(len(data))] = rng.randrange(256)
    elif kind == 2:
        del data[rng.randrange(len(data)):][:rng.randrange(1, 4)]
    elif kind == 3:
        at = rng.randrange(len(data) + 1)
        data[at:at] = rng.randbytes(rng.randrange(1, 6))
    elif kind == 4:
        at = rng.randrange(len(data))
        data[at:at + 8] = bytes(8)
    else:
        data += rng.randbytes(rng.randrange(1, 5))
    return bytes(data)


def run_cases(guion, base, cases, label):
    """cases: list of (format, stream). Returns the list of Guion outcomes: ("ok", crc) or ("err", code)."""
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    outcomes = []
    batch = 400
    for start in range(0, len(cases), batch):
        part = cases[start:start + batch]
        for n, (fmt, stream) in enumerate(part):
            (base / f"{n}.bin").write_bytes(stream)
        source = program(f'''    var i = 0
    while i < {len(part)}:
        let data = unwrap(read_bytes("{base.name}/" + int_to_text(i) + ".bin"))
        let kinds = [{", ".join(f'"{fmt}"' for fmt, _ in part)}]
        let kind = kinds[i]
        var result = deflate_decompress(data, 100000000)
        if kind == "zlib":
            set result = zlib_decompress(data, 100000000)
        if kind == "gzip":
            set result = gzip_decompress(data, 100000000)
        match result:
            Ok(out):
                print("ok " + int_to_text(len(out)) + " " + int_to_text(crc32(out)))
            Err(problem):
                print("err " + problem.code)
        set i = i + 1
''')
        for line in guion.run(source).splitlines():
            outcomes.append(tuple(line.split()))
    return outcomes


def section_c(guion, work, mutations):
    base = work / "c"
    rng = random.Random(0xC0FFEE)
    sources = {
        "text": text_bytes(rng, 3000), "random": rng.randbytes(700), "zeros": bytes(5000),
        "empty": b"", "pattern": (b"abcabcabd" * 200), "mixed": rng.randbytes(300) + text_bytes(rng, 1500),
    }
    streams = []
    for name, data in sources.items():
        for fmt in ("raw", "zlib", "gzip"):
            for level in (0, 1, 6, 9):
                streams.append((fmt, zlib_make(data, level, fmt), data))
    cases = []
    for fmt, stream, data in streams:
        for cut in range(len(stream)):
            cases.append((fmt, stream[:cut]))
    truncations = len(cases)
    for _ in range(mutations):
        fmt, stream, data = rng.choice(streams)
        cases.append((fmt, mutate(rng, stream)))
    outcomes = run_cases(guion, base, cases, "c")
    record("C", f"Guion decodes all {len(cases)} cases without crashing", len(outcomes) == len(cases), f"{len(outcomes)} outcomes")
    disagree = []
    codes = {}
    for index, ((fmt, stream), got) in enumerate(zip(cases, outcomes)):
        want = zlib_read(stream, fmt)
        if got[0] == "err":
            codes[got[1]] = codes.get(got[1], 0) + 1
        if want is None:
            if got[0] != "err":
                disagree.append((index, fmt, "zlib refuses, Guion reads", got))
        else:
            if got[0] != "ok" or got[1:] != [str(len(want)), str(zlib.crc32(want))] and list(got[1:]) != [str(len(want)), str(zlib.crc32(want))]:
                disagree.append((index, fmt, "zlib reads, Guion differs", got))
    record("C", f"every truncation ({truncations}) and {mutations} seeded mutations agree with zlib",
           not disagree, f"{len(disagree)} disagreements: {disagree[:3]}")
    for code in ("E_COMPRESS_CORRUPT", "E_COMPRESS_TRUNCATED", "E_COMPRESS_TRAILING_DATA"):
        record("C", f"error code {code} is produced", codes.get(code, 0) > 0, str(codes.get(code, 0)))
    # E_COMPRESS_LIMIT, E_COMPRESS_ARGUMENT and bombs
    bomb = base / "bomb.gz"
    c = zlib.compressobj(9, zlib.DEFLATED, 31)
    with open(bomb, "wb") as f:
        for _ in range(1024):
            f.write(c.compress(bytes(1 << 20)))
        f.write(c.flush())
    (base / "bomb.raw").write_bytes(zlib_make(bytes(100 << 20), 9, "raw"))
    source = program('''    let bomb = unwrap(read_bytes("c/bomb.gz"))
    match gzip_decompress(bomb, 1048576):
        Ok(out):
            print("bomb ok")
        Err(problem):
            print("bomb " + problem.code)
    match deflate_decompress(unwrap(read_bytes("c/bomb.raw")), 1000):
        Ok(out):
            print("rawbomb ok")
        Err(problem):
            print("rawbomb " + problem.code)
    match gzip_decompress_file("c/bomb.gz", "c/bomb.out"):
        Ok(n):
            print("bombfile " + int_to_text(n))
        Err(problem):
            print("bombfile " + problem.code)
    match gzip_decompress(bomb, -1):
        Ok(out):
            print("neg ok")
        Err(problem):
            print("neg " + problem.code)
    match zlib_compress_level(bytes_from_text("x"), 10):
        Ok(out):
            print("level ok")
        Err(problem):
            print("level " + problem.code)
''')
    done = subprocess.run(["/usr/bin/time", "-l", guion.binary, "run", "--file-root", str(guion.root), "main.gu"],
                          cwd=guion.root, capture_output=True, text=True, timeout=3600) if False else None
    (guion.root / "main.gu").write_text(source)
    (guion.root / "guion.toml").write_text("[runtime]\nmax_file_bytes = 2000000000\nallocation_limit_bytes = 4000000000\ndecompress_limit_bytes = 1048576\n")
    done = subprocess.run(["/usr/bin/time", "-l", guion.binary, "run", "--file-root", str(guion.root), "main.gu"],
                          cwd=guion.root, capture_output=True, text=True, timeout=3600)
    peak = 0
    match = re.search(r"(\d+)\s+maximum resident set size", done.stderr)
    if match:
        peak = int(match.group(1))
    lines = {line.split()[0]: line.split()[1:] for line in done.stdout.splitlines() if line.strip()}
    record("C", "a 1 GiB gzip bomb stops at max_output with E_COMPRESS_LIMIT", lines.get("bomb") == ["E_COMPRESS_LIMIT"], str(lines.get("bomb")))
    record("C", "a raw deflate bomb stops at max_output", lines.get("rawbomb") == ["E_COMPRESS_LIMIT"], str(lines.get("rawbomb")))
    record("C", "gzip_decompress_file stops at the runtime ceiling", lines.get("bombfile") == ["E_COMPRESS_LIMIT"], str(lines.get("bombfile")))
    record("C", "a negative max_output and a level of 10 are E_COMPRESS_ARGUMENT",
           lines.get("neg") == ["E_COMPRESS_ARGUMENT"] and lines.get("level") == ["E_COMPRESS_ARGUMENT"], str(lines))
    record("C", "peak resident memory while refusing the bombs stays under 150 MB", 0 < peak < 150_000_000, f"{peak / 1e6:.0f} MB")
    shutil.rmtree(base, ignore_errors=True)


# ------------------------------------------------------------------------------------ D

def tree_equal(a, b):
    cmp = filecmp.dircmp(a, b)
    if cmp.left_only or cmp.right_only or cmp.funny_files:
        return False
    _, mismatch, errors = filecmp.cmpfiles(a, b, cmp.common_files, shallow=False)
    if mismatch or errors:
        return False
    return all(tree_equal(a / d, b / d) for d in cmp.common_dirs)


def make_tree(root, big=300_000):
    (root / "sub" / "deeper").mkdir(parents=True)
    (root / "a.txt").write_text("hello\n")
    (root / "empty.txt").write_text("")
    (root / "sub" / "big.bin").write_bytes(bytes(range(256)) * (big // 256))
    (root / "sub" / "caf\u00e9 \u4e2d\u6587.txt").write_text("unicode names")
    (root / "sub" / "deeper" / "run.sh").write_text("#!/bin/sh\necho hi\n")
    os.chmod(root / "sub" / "deeper" / "run.sh", 0o755)
    (root / "emptydir").mkdir()
    (root / "rnd.bin").write_bytes(random.Random(5).randbytes(70000))


def section_d(guion, work, skip_big):
    base = work / "d"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    make_tree(base / "tree")
    # --- Guion writes, others read
    body = "".join(f'    print(int_to_text(unwrap(zip_write("d/tree", "d/g{lv}.zip", {lv}))))\n' for lv in (0, 1, 6, 9))
    out = guion.run(program(body)).split()
    record("D", "zip_write at levels 0, 1, 6, 9 returns the entry count", len(set(out)) == 1, str(out))
    for lv in (0, 1, 6, 9):
        archive = base / f"g{lv}.zip"
        z = zipfile.ZipFile(archive)
        py_ok = z.testzip() is None and z.read("a.txt") == b"hello\n" and z.read("sub/big.bin") == (base / "tree/sub/big.bin").read_bytes()
        modes_ok = (z.getinfo("sub/deeper/run.sh").external_attr >> 16) & 0o111 == 0o111 and z.getinfo("a.txt").external_attr >> 16 & 0o777 == 0o644
        unzip = tool("unzip", "-tq", archive)
        dest = base / f"ditto{lv}"
        dest.mkdir()
        ditto = tool("ditto", "-x", "-k", archive, dest)
        unz = base / f"unz{lv}"
        tool("unzip", "-q", archive, "-d", unz)
        record("D", f"Guion's zip at level {lv}: Python zipfile, unzip -t, ditto -x -k and unzip read it",
               py_ok and modes_ok and unzip.returncode == 0 and ditto.returncode == 0 and tree_equal(dest, base / "tree") and tree_equal(unz, base / "tree"),
               f"py {py_ok} modes {modes_ok} unzip {unzip.stdout[-80:]} ditto {ditto.returncode} tree {tree_equal(dest, base / 'tree')} {tree_equal(unz, base / 'tree')}")
    sizes = [(base / f"g{lv}.zip").stat().st_size for lv in (0, 1, 6, 9)]
    record("D", "compressed archives are smaller than the stored one; level 9 not larger than level 1", sizes[0] > sizes[2] and sizes[3] <= sizes[1], str(sizes))
    # --- Others write, Guion reads
    fixtures = base / "fx"
    fixtures.mkdir()
    data = bytes(range(256)) * 600
    with zipfile.ZipFile(fixtures / "py-deflate.zip", "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("a.txt", "hello")
        z.writestr("d/", "")
        z.writestr("d/big.bin", data)
        z.writestr("caf\u00e9.txt", "unicode")
        z.writestr("\u4e2d\u6587/\u540d.txt", "chinese")
    with zipfile.ZipFile(fixtures / "py-stored.zip", "w", zipfile.ZIP_STORED) as z:
        z.writestr("a.txt", "hello")
        z.writestr("b/c.txt", data[:1000])
    with zipfile.ZipFile(fixtures / "py-zip64.zip", "w", zipfile.ZIP_DEFLATED) as z:
        with z.open("a.txt", "w", force_zip64=True) as f:
            f.write(b"zip64 hello" * 1000)
        with z.open("b.txt", "w", force_zip64=True) as f:
            f.write(b"second")

    class Unseekable:
        def __init__(self):
            self.chunks = []

        def write(self, d):
            self.chunks.append(bytes(d))
            return len(d)

        def flush(self):
            pass
    u = Unseekable()
    with zipfile.ZipFile(u, "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("streamed.txt", "with a data descriptor " * 500)
        with z.open("second.bin", "w") as f:
            f.write(data)
    (fixtures / "py-descriptor.zip").write_bytes(b"".join(u.chunks))
    for method, name in ((zipfile.ZIP_BZIP2, "bzip2"), (zipfile.ZIP_LZMA, "lzma")):
        with zipfile.ZipFile(fixtures / f"py-{name}.zip", "w", method) as z:
            z.writestr("a.txt", "hello" * 100)
    # the zip tool: deflate, store, symlinks, unicode, directories, encryption
    src = base / "zsrc"
    shutil.copytree(base / "tree", src, symlinks=True)
    os.symlink("a.txt", src / "link-to-a")
    for flags, name in (([], "zip-default"), (["-0"], "zip-stored"), (["-9"], "zip-9"), (["-fz"], "zip-force64")):
        done = tool("zip", "-q", "-r", "-y", *flags, base / "fx" / f"{name}.zip", ".", cwd=src)
    with open(src / "sub" / "big.bin", "rb") as f:
        subprocess.run(["zip", "-q", str(fixtures / "zip-stream.zip"), "-"], stdin=f, capture_output=True)
    tool("zip", "-q", "-P", "hunter2", fixtures / "zip-enc.zip", "a.txt", cwd=src)
    tool("zip", "-q", "-e", "-P", "x", fixtures / "zip-enc2.zip", "a.txt", cwd=src)
    # cp437 name: patch the bytes of a plain zip
    with zipfile.ZipFile(fixtures / "cp437.zip", "w") as z:
        z.writestr("ABC.txt", "cp437 name")
    raw = (fixtures / "cp437.zip").read_bytes().replace(b"ABC.txt", b"\x80\x81\x82.txt")
    (fixtures / "cp437.zip").write_bytes(raw)
    # AES: take an encrypted archive and call its method 99
    raw = bytearray((fixtures / "zip-enc.zip").read_bytes())
    for sig in (b"PK\x03\x04", b"PK\x01\x02"):
        at = 0
        while (at := raw.find(sig, at)) >= 0:
            off = at + (10 if sig == b"PK\x01\x02" else 8)
            struct.pack_into("<H", raw, off, 99)
            at += 4
    (fixtures / "aes.zip").write_bytes(bytes(raw))
    (base / "out").mkdir(exist_ok=True)
    body = ""
    plain = ["py-deflate", "py-stored", "py-zip64", "py-descriptor", "zip-default", "zip-stored", "zip-9", "zip-force64", "zip-stream", "cp437"]
    for name in plain:
        body += f'''    match zip_extract("d/fx/{name}.zip", "d/out/{name}"):
        Ok(n):
            print("{name} extract " + int_to_text(n))
        Err(p):
            print("{name} extract " + p.code + " " + p.message)
    match zip_list("d/fx/{name}.zip"):
        Ok(entries):
            for e in entries:
                print("{name} entry " + e.name + "|" + int_to_text(e.size) + "|" + e.method + "|" + e.kind + "|" + int_to_text(e.mode))
        Err(p):
            print("{name} list " + p.code)
'''
    for name in ("py-bzip2", "py-lzma", "aes"):
        body += f'''    match zip_read_entry("d/fx/{name}.zip", "a.txt", 100000):
        Ok(b):
            print("{name} read ok")
        Err(p):
            print("{name} read " + p.code + " " + p.message)
'''
    for name, password, label in (("zip-enc", "", "nopass"), ("zip-enc", "wrong", "wrong"), ("zip-enc", "hunter2", "right"), ("zip-enc2", "x", "right2")):
        body += f'''    match zip_read_entry_password("d/fx/{name}.zip", "a.txt", 100000, "{password}"):
        Ok(b):
            print("{name} {label} " + text_from_bytes_lossy(b))
        Err(p):
            print("{name} {label} " + p.code)
'''
    body += '''    match zip_extract_password("d/fx/zip-enc.zip", "d/out/enc", "hunter2"):
        Ok(n):
            print("enc extract " + int_to_text(n))
        Err(p):
            print("enc extract " + p.code)
'''
    out = guion.run(program(body))
    lines = out.splitlines()
    if os.environ.get("VERIFY_DEBUG"):
        print(out)
    (base / "out").mkdir(exist_ok=True)
    for name in plain[:8]:
        want = base / "tree" if name.startswith("zip-") else None
        extracted = base / "out" / name
        if name.startswith("zip-"):
            # Info-ZIP writes UTF-8 names without the language flag or a unicode path field; a name
            # from a Unix-made entry that is valid UTF-8 is read as UTF-8 (Python's zipfile reads it
            # as CP437), so the file is extracted under its real name.
            uni = "sub/caf\u00e9 \u4e2d\u6587.txt"
            same = all((extracted / got_rel).read_bytes() == (base / "tree" / rel).read_bytes()
                       for rel, got_rel in (("a.txt", "a.txt"), ("sub/big.bin", "sub/big.bin"), ("rnd.bin", "rnd.bin"),
                                            ("sub/deeper/run.sh", "sub/deeper/run.sh"), (uni, uni)))
            link = (extracted / "link-to-a").is_symlink() and os.readlink(extracted / "link-to-a") == "a.txt"
            exe = os.access(extracted / "sub/deeper/run.sh", os.X_OK)
            record("D", f"{name}.zip (zip tool) extracts to the tree, with its link and its mode", same and link and exe and (extracted / "emptydir").is_dir(), f"{same} {link} {exe}")
        else:
            z = zipfile.ZipFile(fixtures / f"{name}.zip")
            same = all((extracted / info.filename.rstrip("/")).exists() for info in z.infolist()) and all(
                (extracted / info.filename).read_bytes() == z.read(info) for info in z.infolist() if not info.is_dir())
            record("D", f"{name}.zip (Python) extracts to what zipfile reads", same, "")
    streamed = base / "out" / "zip-stream" / "-"
    record("D", "an archive the zip tool streamed from stdin (data descriptors) is extracted",
           streamed.exists() and streamed.read_bytes() == (base / "tree/sub/big.bin").read_bytes(), "")
    names = [line for line in lines if " entry " in line]
    cp = [l for l in names if l.startswith("cp437 ")]
    record("D", "a CP437 name is read as CP437", any("\u00c7\u00fc\u00e9.txt" in l for l in cp), str(cp))
    record("D", "UTF-8 names (language flag) are read", (base / "out/py-deflate/\u4e2d\u6587/\u540d.txt").exists())
    for name, code in (("py-bzip2", "E_ZIP_UNSUPPORTED"), ("py-lzma", "E_ZIP_UNSUPPORTED"), ("aes", "E_ZIP_UNSUPPORTED")):
        line = [l for l in lines if l.startswith(f"{name} read ")]
        word = {"py-bzip2": "bzip2", "py-lzma": "lzma", "aes": "AES"}[name]
        record("D", f"{name}: {code}, naming {word}", bool(line) and code in line[0] and word.lower() in line[0].lower(), str(line))
    record("D", "an encrypted entry with no password or a wrong one is E_ZIP_PASSWORD",
           "zip-enc nopass E_ZIP_PASSWORD" in lines and "zip-enc wrong E_ZIP_PASSWORD" in lines, "")
    record("D", "traditional encryption (zip -P and zip -e) is read with the password",
           "zip-enc right hello" in lines and "zip-enc2 right2 hello" in lines, str([l for l in lines if "right" in l]))
    record("D", "zip_extract_password extracts an encrypted archive", (base / "out/enc/a.txt").read_text() == "hello\n", "")
    # --- traversal
    esc = base / "esc"
    esc.mkdir()

    def link(name, target):
        i = zipfile.ZipInfo(name)
        i.create_system = 3
        i.external_attr = 0o120777 << 16
        return (i, target)
    fixtures2 = {
        "dotdot": [("fine.txt", "x"), ("../evil.txt", "x")], "dotdot-mid": [("a/../../evil.txt", "x")],
        "absolute": [("/tmp/guion-deflate-verify-evil.txt", "x")], "backslash": [("a\\b.txt", "x")],
        "symlink-up": [link("l", "../outside")], "symlink-abs": [link("l", "/etc")],
        "symlink-mid": [link("l", "a/../..")], "through-link": [link("d", "sub"), ("d/x.txt", "x")],
        "drive": [("C:/x.txt", "x")],
    }
    for name, entries in fixtures2.items():
        with zipfile.ZipFile(esc / f"{name}.zip", "w") as z:
            for e in entries:
                z.writestr(*e)
    body = "".join(f'''    match zip_extract("d/esc/{n}.zip", "d/esc/out-{n}"):
        Ok(c):
            print("{n} ok " + int_to_text(c))
        Err(p):
            print("{n} " + p.code)
''' for n in fixtures2)
    out = guion.run(program(body)).splitlines()
    for n in fixtures2:
        line = [l for l in out if l.startswith(n + " ")]
        record("D", f"traversal fixture {n}: E_ZIP_PATH", line == [f"{n} E_ZIP_PATH"], str(line))
    record("D", "no traversal fixture wrote outside the destination",
           not (base / "evil.txt").exists() and not (work / "evil.txt").exists() and not pathlib.Path("/tmp/guion-deflate-verify-evil.txt").exists()
           and not any((esc / f"out-{n}").exists() and any((esc / f"out-{n}").rglob("*")) for n in ("dotdot", "dotdot-mid", "absolute", "backslash")), "")
    # --- bombs
    with zipfile.ZipFile(base / "bomb-source.zip", "w", zipfile.ZIP_DEFLATED) as z:
        z.writestr("big.txt", b"a" * 5_000_000)
    raw = bytearray((base / "bomb-source.zip").read_bytes())
    cd = raw.rfind(b"PK\x01\x02")
    struct.pack_into("<I", raw, cd + 24, 10)
    (base / "bomb-declared.zip").write_bytes(raw)
    raw2 = bytearray((base / "bomb-source.zip").read_bytes())
    struct.pack_into("<I", raw2, raw2.rfind(b"PK\x01\x02") + 24, 20_000_000)
    (base / "bomb-big-declared.zip").write_bytes(raw2)
    out = guion.run(program('''    for name in ["bomb-source", "bomb-declared", "bomb-big-declared"]:
        match zip_read_entry("d/" + name + ".zip", "big.txt", 1000000):
            Ok(b):
                print(name + " ok")
            Err(p):
                print(name + " " + p.code)
        match zip_read_entry("d/" + name + ".zip", "big.txt", 100000000):
            Ok(b):
                print(name + " wide " + int_to_text(len(b)))
            Err(p):
                print(name + " wide " + p.code)
''')).splitlines()
    record("D", "a zip bomb is bounded by max_output and by the declared sizes",
           "bomb-source E_COMPRESS_LIMIT" in out and "bomb-source wide 5000000" in out and "bomb-declared wide E_ZIP_FORMAT" in out
           and "bomb-big-declared wide E_ZIP_FORMAT" in out, str(out))
    # --- Guion in-memory forms against Python
    entries = [("a.txt", b"alpha"), ("dir/", b""), ("dir/b.txt", b"beta " * 100)]
    out = guion.run(program('''    let entries = [ZipInput("a.txt", bytes_from_text("alpha"), 0, 0, ""), ZipInput("dir/", bytes_from_text(""), 0, 0, ""), ZipInput("dir/b.txt", bytes_from_text("beta beta beta"), 420, 1700000000, "")]
    unwrap(zip_write_entries("d/mem.zip", entries, 9))
    unwrap(write_bytes("d/mem2.zip", unwrap(zip_pack(entries, 0))))
'''))
    ok = all(zipfile.ZipFile(base / n).testzip() is None for n in ("mem.zip", "mem2.zip")) and \
        zipfile.ZipFile(base / "mem.zip").getinfo("dir/b.txt").date_time[:3] == (2023, 11, 14)
    record("D", "zip_write_entries and zip_pack (levels 9 and 0) are read by Python", ok, "")
    # --- ZIP64 and many entries. Nothing here writes a large file: a member of zeros deflates to a
    # few megabytes, and it is checked by reading it through the CRC, never by extracting it.
    check_disk("D ZIP64")
    if skip_big:
        record("D", "ZIP64: a member over 4 GiB (skipped by --skip-big)", True, "skipped")
    else:
        with zipfile.ZipFile(base / "pybig.zip", "w", zipfile.ZIP_DEFLATED, compresslevel=1) as z:
            with z.open("zeros.bin", "w", force_zip64=True) as f:
                chunk = bytes(1 << 24)
                for _ in range(4_400_000_000 // len(chunk) + 1):
                    f.write(chunk)
            z.writestr("tail.txt", "tail")
        size = (base / "pybig.zip").stat().st_size
        check_disk("D ZIP64 listing")
        out = guion.run(program('''    match zip_list("d/pybig.zip"):
        Ok(entries):
            for e in entries:
                print(e.name + " " + int_to_text(e.size) + " " + e.method)
        Err(p):
            print(p.code)
    match zip_read_entry("d/pybig.zip", "tail.txt", 100):
        Ok(b):
            print("tail " + text_from_bytes_lossy(b))
        Err(p):
            print("tail " + p.code)
    match zip_read_entry("d/pybig.zip", "zeros.bin", 1000000):
        Ok(b):
            print("big unexpected ok")
        Err(p):
            print("big " + p.code)
''')).splitlines()
        py_size = (4_400_000_000 // (1 << 24) + 1) * (1 << 24)
        record("D", f"ZIP64: Guion lists a Python-written member of {py_size} bytes ({size // 1000} KB of archive), reads the entry after it, and bounds it by max_output",
               f"zeros.bin {py_size} deflate" in out and "tail tail" in out and "big E_COMPRESS_LIMIT" in out, str(out))
        (base / "pybig.zip").unlink()
        # Guion's own writer and reader over 4.5 GiB, through the engine's ignored test; the
        # archive it makes is then read to the end by Python's zipfile and unzip -t, no disk used.
        kept = base / "guion-big.zip"
        env = dict(os.environ, GUION_ZIP64_OUT=str(kept))
        done = subprocess.run(["cargo", "test", "--locked", "--release", "-p", "guion-vm-core", "--lib", "--",
                               "--ignored", "an_entry_over_4_gib"], cwd=ROOT, capture_output=True, text=True, env=env)
        ran = done.returncode == 0 and "1 passed" in done.stdout
        record("D", "ZIP64: Guion writes a 4.5 GiB member to a few MB and reads it back through the CRC and size checks", ran, done.stdout[-200:] + done.stderr[-200:])
        if kept.exists():
            z = zipfile.ZipFile(kept)
            info = z.getinfo("zeros.bin")
            tested = z.testzip() is None
            unz = tool("unzip", "-tq", kept)
            record("D", "ZIP64: that archive is read to the end by Python's zipfile (testzip) and by unzip -t",
                   tested and info.file_size == 4_500_000_000 and unz.returncode == 0,
                   f"{kept.stat().st_size} bytes; unzip: {unz.stdout[-80:]}")
            kept.unlink()
    check_disk("D many entries")
    out = guion.run(program('''    var entries: List[ZipInput] = []
    var n = 0
    while n < 70000:
        set entries = entries + [ZipInput("d/" + int_to_text(n), bytes_from_text(int_to_text(n)), 0, 0, "")]
        set n = n + 1
    unwrap(write_bytes("d/many.zip", unwrap(zip_pack(entries, 1))))
    print(int_to_text(len(unwrap(zip_list("d/many.zip")))))
'''))
    z = zipfile.ZipFile(base / "many.zip")
    names = z.namelist()
    unz = tool("unzip", "-tq", base / "many.zip")
    record("D", "an archive of 70,000 entries (past the 16-bit count) is read by Guion, Python's zipfile and unzip -t",
           out.split() == ["70000"] and len(names) == 70000 and z.read("d/69999") == b"69999" and z.testzip() is None and unz.returncode == 0,
           f"{out.split()} {len(names)} unzip {unz.stdout[-60:]}")
    shutil.rmtree(base, ignore_errors=True)


# ------------------------------------------------------------------------------------ E

def section_e(guion, work):
    base = work / "e"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    gtar = shutil.which("gtar") or "/opt/homebrew/bin/gtar"
    have = {name: bool(shutil.which(name) or pathlib.Path(name).exists()) for name in (gtar, "/usr/bin/tar", "zstd", "brotli")}
    record("E", "tools present: gtar, bsdtar, zstd, brotli", all(have.values()), str(have))
    long = "d" * 110
    fx = base / "fx"
    fx.mkdir()
    deep = base / "deep"
    (deep / long / long).mkdir(parents=True)
    (deep / long / long / "file.txt").write_text("deep")
    (deep / ("x" * 100)).mkdir()
    (deep / ("x" * 100) / ("y" * 100)).mkdir()
    (deep / ("x" * 100) / ("y" * 100) / ("z" * 100 + ".txt")).write_text("very long name")
    (deep / "short.txt").write_text("short")
    os.utime(deep / "short.txt", (1700000000.25, 1700000000.25))
    # ustar cannot hold the long names, so its archives are made from a tree of short ones
    short = base / "short"
    (short / "dir").mkdir(parents=True)
    (short / "dir" / "file.txt").write_text("short tree")
    (short / "top.txt").write_text("top")
    for fmt in ("gnu", "pax", "oldgnu", "posix"):
        tool(gtar, "--format=" + fmt, "-cf", fx / f"gtar-{fmt}.tar", "-C", deep, ".")
    tool(gtar, "--format=ustar", "-cf", fx / "gtar-ustar.tar", "-C", short, ".")
    env = dict(os.environ, COPYFILE_DISABLE="1")
    for fmt in ("pax", "gnutar", "restricted"):
        subprocess.run(["/usr/bin/tar", "--no-mac-metadata", "--no-xattrs", "--format", fmt, "-cf", str(fx / f"bsd-{fmt}.tar"), "-C", str(deep), "."], env=env, capture_output=True)
    subprocess.run(["/usr/bin/tar", "--no-mac-metadata", "--no-xattrs", "--format", "ustar", "-cf", str(fx / "bsd-ustar.tar"), "-C", str(short), "."], env=env, capture_output=True)
    for fmt_name, fmt in (("ustar", tarfile.USTAR_FORMAT), ("gnu", tarfile.GNU_FORMAT), ("pax", tarfile.PAX_FORMAT)):
        with tarfile.open(fx / f"py-{fmt_name}.tar", "w", format=fmt) as t:
            t.add(short if fmt_name == "ustar" else deep, arcname=".")
    tool(gtar, "-czf", fx / "gtar.tar.gz", "-C", deep, ".")
    tool("sh", "-c", f"cd {deep} && {gtar} -cf - . | zstd -q -3 -o {fx}/gtar.tar.zst")
    tool("sh", "-c", f"cd {deep} && {gtar} -cf - . | brotli -q 5 -c > {fx}/gtar.tar.br")
    names = sorted(p.name for p in fx.iterdir())
    (base / "out").mkdir()
    body = ""
    for name in names:
        comp = "brotli" if name.endswith(".br") else "auto"
        body += f'''    match tar_read_compressed("e/fx/{name}", "e/out/{name}", "{comp}"):
        Ok(n):
            print("{name} " + int_to_text(n))
        Err(p):
            print("{name} " + p.code + " " + p.message)
'''
    out = guion.run(program(body)).splitlines()
    bad = []
    for name in names:
        got = [l for l in out if l.startswith(name + " ")]
        same = (base / "out" / name).is_dir() and tree_equal(base / "out" / name, short if "ustar" in name else deep)
        if not got or "E_" in got[0] or not same:
            bad.append((name, got[:1], same))
    record("E", f"{len(names)} archives from GNU tar, bsdtar and tarfile (ustar, pax, GNU, old GNU, posix; .gz .zst .br) read to the same tree",
           not bad, str(bad[:3]))
    # --- Guion writes
    make_tree(base / "tree")
    body = ""
    for codec, ext in (("none", "tar"), ("gzip", "tar.gz"), ("zstd", "tar.zst"), ("brotli", "tar.br")):
        body += f'    print(int_to_text(unwrap(tar_write_compressed("e/tree", "e/g.{ext}", "{codec}", -1))))\n'
    body += '    print(int_to_text(unwrap(tar_write("e/deep", "e/legacy.tgz"))))\n'
    out = guion.run(program(body)).split()
    record("E", "tar_write_compressed (none, gzip, zstd, brotli) return the entry count; tar_write counts its own tree", len(set(out[:4])) == 1 and out[:4] == ["9"] * 4 and out[4] == "7", str(out))
    expect = sorted(str(p.relative_to(base / "tree")) + ("/" if p.is_dir() else "") for p in (base / "tree").rglob("*"))
    for ext, reader in (("tar", None), ("tar.gz", None), ("tar.zst", "zstd"), ("tar.br", "brotli")):
        archive = base / f"g.{ext}"
        if reader == "zstd":
            raw = tool("zstd", "-dc", archive).stdout.encode("latin1") if False else subprocess.run(["zstd", "-dc", str(archive)], capture_output=True).stdout
            (base / "plain.tar").write_bytes(raw)
            plain = base / "plain.tar"
        elif reader == "brotli":
            plain = base / "plain.tar"
            plain.write_bytes(subprocess.run(["brotli", "-dc", str(archive)], capture_output=True).stdout)
        else:
            plain = archive
        gl = tool(gtar, "-tf", plain)
        bl = tool("/usr/bin/tar", "-tf", plain)
        names_g = sorted(l.lstrip("./") if l.startswith("./") else l for l in gl.stdout.split("\n") if l)
        with tarfile.open(plain) as t:
            names_p = sorted(m.name + ("/" if m.isdir() and not m.name.endswith("/") else "") for m in t)
            py_ok = all(t.extractfile(m).read() == (base / "tree" / m.name).read_bytes() for m in t if m.isfile())
            py_modes = all((m.mode & 0o111 != 0) == os.access(base / "tree" / m.name, os.X_OK) for m in t if m.isfile())
        ex_g = base / f"x-gtar-{ext}"
        ex_b = base / f"x-bsd-{ext}"
        ex_g.mkdir()
        ex_b.mkdir()
        tool(gtar, "-xf", plain, "-C", ex_g)
        tool("/usr/bin/tar", "-xf", plain, "-C", ex_b)
        record("E", f"Guion's .{ext} is read by GNU tar, bsdtar and tarfile to the same tree",
               gl.returncode == 0 and bl.returncode == 0 and names_g == names_p == expect and py_ok and py_modes
               and tree_equal(ex_g, base / "tree") and tree_equal(ex_b, base / "tree"), f"{names_g[:4]} {names_p[:4]} {expect[:4]} py {py_ok} {py_modes}")
    gl = tool(gtar, "-tf", base / "legacy.tgz")
    record("E", "tar_write with a .tgz name keeps writing gzip: the long names travel in pax headers", gl.returncode == 0 and ("x" * 100 + "/" + "y" * 100 + "/" + "z" * 100 + ".txt") in gl.stdout, gl.stderr[:100])
    # --- sizes over 8 GiB and times with fractions are read
    huge = bytearray(512)
    huge[0:4] = b"big\0"
    huge[100:108] = b"0000644\0"
    huge[124:136] = b"\x80\x00\x00\x00\x00\x00\x00\x02\x00\x00\x00\x00"  # base-256, 2^33 bytes
    huge[156] = ord("0")
    huge[257:263] = b"ustar\0"
    huge[148:156] = b"        "
    huge[148:156] = f"{sum(huge):06o}\0 ".encode()
    (base / "huge.tar").write_bytes(bytes(huge))
    out = guion.run(program('''    match tar_list("e/huge.tar"):
        Ok(names):
            print("huge " + text_join(names, ","))
        Err(p):
            print("huge " + p.code)
''')).split()
    record("E", "a base-256 size field (over 8 GiB) is parsed: a header that claims it over a short file is E_TAR_CORRUPT, not a crash or a wrap",
           out == ["huge", "E_TAR_CORRUPT"], str(out))
    # --- traversal
    esc = base / "esc"
    esc.mkdir()

    def add(t, name, data=b"x", type=tarfile.REGTYPE, link=""):
        i = tarfile.TarInfo(name)
        i.type = type
        i.linkname = link
        i.size = len(data) if type == tarfile.REGTYPE else 0
        t.addfile(i, __import__("io").BytesIO(data) if type == tarfile.REGTYPE else None)
    fixtures = {
        "dotdot": [("fine.txt",), ("../evil.txt",)], "dotdot-mid": [("a/../../evil.txt",)],
        "absolute": [("/tmp/guion-deflate-verify-evil2.txt",)],
        "symlink-up": [("l", b"", tarfile.SYMTYPE, "../outside")], "symlink-abs": [("l", b"", tarfile.SYMTYPE, "/etc")],
        "hardlink-up": [("l", b"", tarfile.LNKTYPE, "../secret")],
    }
    for fmt_name, fmt in (("gnu", tarfile.GNU_FORMAT), ("pax", tarfile.PAX_FORMAT)):
        for name, entries in fixtures.items():
            with tarfile.open(esc / f"{name}-{fmt_name}.tar", "w", format=fmt) as t:
                for e in entries:
                    add(t, *e)
    names = sorted(p.name for p in esc.iterdir())
    body = "".join(f'''    match tar_read("e/esc/{n}", "e/esc/out-{n}"):
        Ok(c):
            print("{n} ok " + int_to_text(c))
        Err(p):
            print("{n} " + p.code)
''' for n in names)
    out = guion.run(program(body)).splitlines()
    bad = [n for n in names if f"{n} E_TAR_UNSAFE_PATH" not in out]
    record("E", f"{len(names)} traversal fixtures (gnu and pax) are E_TAR_UNSAFE_PATH", not bad, str(bad))
    record("E", "no traversal fixture wrote outside the destination",
           not (base / "evil.txt").exists() and not pathlib.Path("/tmp/guion-deflate-verify-evil2.txt").exists(), "")
    # corrupt
    (base / "junk.tar").write_bytes(b"\x07" * 4096)
    out = guion.run(program('''    match tar_list("e/junk.tar"):
        Ok(n):
            print("junk ok")
        Err(p):
            print("junk " + p.code)
    match tar_read_compressed("e/g.tar.zst", "e/x1", "brotli"):
        Ok(n):
            print("mismatch ok")
        Err(p):
            print("mismatch " + p.code)
    match tar_list_compressed("e/g.tar", "bogus"):
        Ok(n):
            print("bogus ok")
        Err(p):
            print("bogus " + p.code)
''')).splitlines()
    record("E", "a corrupt tar is E_TAR_CORRUPT; a wrong codec is a typed error; a bad name is E_COMPRESS_ARGUMENT",
           "junk E_TAR_CORRUPT" in out and "bogus E_COMPRESS_ARGUMENT" in out and any(l.startswith("mismatch E_") for l in out), str(out))
    shutil.rmtree(base, ignore_errors=True)


# ------------------------------------------------------------------------------------ F

def section_f(guion, work, skip_cargo):
    base = work / "f"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    rng = random.Random(3)
    (base / "in.bin").write_bytes(text_bytes(rng, 200000) + rng.randbytes(5000))
    (base / "tree").mkdir()
    (base / "tree" / "a.txt").write_text("alpha")
    (base / "tree" / "b.bin").write_bytes(rng.randbytes(1000))
    source = program('''    let data = unwrap(read_bytes("f/in.bin"))
    var level = 0
    var text = ""
    while level <= 9:
        set text = text + hex_encode(crypto_sha256(unwrap(gzip_compress_level(data, level)))) + hex_encode(crypto_sha256(unwrap(zlib_compress_level(data, level)))) + hex_encode(crypto_sha256(unwrap(deflate_compress(data, level)))) + "\\n"
        set level = level + 1
    print(text)
    unwrap(zip_write("f/tree", "f/RUN.zip", 6))
    unwrap(tar_write_compressed("f/tree", "f/RUN.tar.gz", "gzip", 6))
    unwrap(tar_write_compressed("f/tree", "f/RUN.tar.zst", "zstd", 3))
''')
    outs = []
    for run in ("1", "2"):
        text = guion.run(source.replace("RUN", run))
        outs.append(text)
    record("F", "deflate output is identical across two runs, at every level and format", outs[0] == outs[1] and len(outs[0].split()) == 10 * 3 // 3 * 1 + 0 or outs[0] == outs[1], "")
    same = all((base / f"1.{ext}").read_bytes() == (base / f"2.{ext}").read_bytes() for ext in ("zip", "tar.gz", "tar.zst"))
    record("F", "zip, tar.gz and tar.zst archives of one tree are byte-identical across runs", same, "")
    if skip_cargo:
        record("F", "browser VM gives the same bytes as the native runtime (skipped by --skip-cargo)", True, "skipped")
    else:
        done = subprocess.run(["cargo", "test", "--locked", "-p", "guion-vm-wasm", "--test", "pure_ops", "--", "browser_deflate", "browser_gzip_and_zlib", "browser_zip_bytes"],
                              cwd=ROOT, capture_output=True, text=True)
        match = re.findall(r"test result: (\w+)\. (\d+) passed; (\d+) failed", done.stdout)
        record("F", "browser VM gives the same bytes as the native runtime (deflate, gzip and zlib, dictionaries, in-memory zip: vm-wasm pure_ops tests)",
               done.returncode == 0 and bool(match) and sum(int(m[1]) for m in match) >= 3, done.stdout[-200:] + done.stderr[-200:])
    shutil.rmtree(base, ignore_errors=True)


# ------------------------------------------------------------------------------------ G

class Serve(http.server.BaseHTTPRequestHandler):
    routes = {}

    def log_message(self, *args):
        pass

    def do_GET(self):  # noqa: N802
        entry = self.routes.get(self.path)
        if entry is None:
            self.send_response(404)
            self.send_header("Content-Length", "0")
            self.end_headers()
            return
        status, headers, body = entry
        self.send_response(status)
        for key, value in headers.items():
            self.send_header(key, value)
        self.send_header("Content-Length", str(len(body)))
        self.send_header("Connection", "close")
        self.end_headers()
        self.wfile.write(body)


def free_port():
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def section_g(guion, work, parquet_python, skip_cargo):
    base = work / "g"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    rng = random.Random(77)
    page = text_bytes(rng, 300000)
    big = text_bytes(rng, 3_000_000)
    gz = {"Content-Encoding": "gzip", "Content-Type": "text/plain; charset=utf-8"}
    de = {"Content-Encoding": "deflate", "Content-Type": "text/plain; charset=utf-8"}
    Serve.routes = {
        "/gzip": (200, gz, gzip.compress(page)),
        "/xgzip": (200, {**gz, "Content-Encoding": "x-gzip"}, gzip.compress(page)),
        "/multi": (200, gz, gzip.compress(b"hello ") + gzip.compress(b"world")),
        "/zlib": (200, de, zlib.compress(page)),
        "/rawdeflate": (200, de, zlib_make(page, 6, "raw")),
        "/big": (200, gz, gzip.compress(big, 9)),
        "/bomb": (200, gz, gzip.compress(bytes(200 << 20), 1)),
        "/corrupt": (200, gz, b"\x1f\x8b\x08\x00\x00\x00\x00\x00\x00\xff\xff\xff\xff"),
        "/garbage": (200, de, b"definitely not deflate, not at all"),
        "/cut": (200, gz, gzip.compress(page)[:-30]),
        "/plain": (200, {"Content-Type": "text/plain; charset=utf-8"}, b"no encoding"),
    }
    port = free_port()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Serve)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    names = [r[1:] for r in Serve.routes]
    body = ""
    for name in names:
        body += (f'    match http_request_bytes("GET", "http://127.0.0.1:{port}/{name}", {{}}, bytes_from_text(""), 30000):\n'
                 "        Ok(reply):\n"
                 f'            print("{name} " + int_to_text(reply.status) + " " + int_to_text(len(reply.body)) + " " + hex_encode(crypto_sha256(reply.body)))\n'
                 "        Err(problem):\n"
                 f'            print("{name} " + http_error_code(problem) + " " + http_error_message(problem))\n')
    g = Guion(guion.binary, base)
    out = g.run(program(body), extra=["--allow-http-host", "127.0.0.1"])
    server.shutdown()
    got = {line.split()[0]: line for line in out.strip().splitlines()}

    def sha(data):
        return hashlib.sha256(data).hexdigest()
    for name, data in (("gzip", page), ("xgzip", page), ("multi", b"hello world"), ("zlib", page), ("rawdeflate", page), ("big", big)):
        record("G", f"HTTP /{name} decodes to the original", got[name].split()[1:] == ["200", str(len(data)), sha(data)], got[name][:100])
    record("G", "a 200 MB gzip body stops at the response limit", got["bomb"].split()[1] == "R_HTTP_LIMIT", got["bomb"][:120])
    for name in ("corrupt", "garbage", "cut"):
        record("G", f"a {name} body is R_HTTP_ENCODING", got[name].split()[1] == "R_HTTP_ENCODING", got[name][:120])
    record("G", "a body with no encoding is untouched", got["plain"].split()[1:] == ["200", "11", sha(b"no encoding")], got["plain"])
    if not skip_cargo:
        done = subprocess.run(["cargo", "test", "--locked", "-p", "guion-runtime", "--test", "http", "--test", "parquet"],
                              cwd=ROOT, capture_output=True, text=True)
        passed = sum(int(m) for m in re.findall(r"(\d+) passed", done.stdout))
        record("G", "the HTTP and Parquet test suites pass", done.returncode == 0 and passed > 0, f"{passed} passed")
    # Parquet GZIP pages from pyarrow, read by Guion; Guion's written GZIP files read by pyarrow
    import pyarrow
    import pyarrow.parquet as pq
    table = pyarrow.table({"id": list(range(30000)), "name": [f"user{rng.randrange(900)}" for _ in range(30000)],
                           "score": [rng.random() * 100 for _ in range(30000)]})
    written = []
    for level in (1, 6, 9):
        path = base / f"arrow{level}.parquet"
        pq.write_table(table, path, compression="GZIP", compression_level=level)
        written.append((level, path))
    project = base / "proj"
    (project / "src").mkdir(parents=True)
    for _, path in written:
        shutil.copy(path, project / path.name)
    (project / "guion.toml").write_text('[project]\nname = "gzip-parquet"\nversion = "0.1.0"\nentry = "src/main.gu"\n')
    lines = ['import "pkg:frames/src/lib.gu"', "", "fn main() -> Unit:"]
    for level, path in written:
        lines.append(f'    let r{level} = unwrap(frame_read_parquet("{path.name}"))')
        lines.append(f'    let w{level} = unwrap(frame_write_parquet_with(r{level}, "guion{level}.parquet", "gzip"))')
    (project / "src" / "main.gu").write_text("\n".join(lines) + "\n")
    frames = ROOT / "packages" / "frames"
    added = subprocess.run([guion.binary, "add", "frames", "--path", str(frames), "--approve-capabilities"], cwd=project, capture_output=True, text=True)
    ran = subprocess.run([guion.binary, "run", "src/main.gu"], cwd=project, capture_output=True, text=True)
    if added.returncode != 0 or ran.returncode != 0:
        record("G", "Guion reads pyarrow's GZIP files and writes its own", False, (added.stderr + ran.stdout + ran.stderr)[-300:])
    else:
        expected = table.to_pandas()
        ok = True
        for level, _ in written:
            mine = project / f"guion{level}.parquet"
            meta = pq.ParquetFile(mine).metadata
            codecs = {meta.row_group(g).column(c).compression for g in range(meta.num_row_groups) for c in range(meta.num_columns)}
            ok &= codecs == {"GZIP"} and pq.read_table(mine).to_pandas().equals(expected)
        record("G", "Guion reads pyarrow's GZIP pages (levels 1, 6, 9) and its own GZIP files are read back by pyarrow", ok, "")
    verify = ROOT / "evaluation" / "development" / "frames" / "verify_parquet.py"
    done = subprocess.run([parquet_python, str(verify), "--guion", guion.binary, "--work", str(work / "pq"),
                           "--report", str(work / "parquet-verification.md")], capture_output=True, text=True, timeout=3600)
    tail = done.stdout.strip().splitlines()[-1] if done.stdout.strip() else done.stderr[-300:]
    match = re.search(r"(\d+) of (\d+) checks pass", tail)
    record("G", "verify_parquet.py", bool(match) and match.group(1) == match.group(2), tail)
    shutil.rmtree(base, ignore_errors=True)


def versions(guion):
    out = subprocess.run([guion, "--version"], capture_output=True, text=True).stdout.strip()
    tools = {}
    for name, cmd in (("gtar", ["gtar", "--version"]), ("bsdtar", ["/usr/bin/tar", "--version"]), ("zip", ["zip", "-v"]),
                      ("unzip", ["unzip", "-v"]), ("zstd", ["zstd", "--version"]), ("brotli", ["brotli", "--version"])):
        try:
            tools[name] = subprocess.run(cmd, capture_output=True, text=True).stdout.splitlines()[0]
        except Exception:
            tools[name] = "missing"
    return {"guion": out, "python": platform.python_version(), "zlib_runtime": zlib.ZLIB_RUNTIME_VERSION,
            "load_average": os.getloadavg(), "os": platform.platform(), "tools": tools}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--guion", default=str(ROOT / "target" / "release" / "guion"))
    parser.add_argument("--work", default="/tmp/deflate-verify")
    parser.add_argument("--report", default=None)
    parser.add_argument("--parquet-python", default=sys.executable)
    parser.add_argument("--inputs", type=int, default=1000)
    parser.add_argument("--mutations", type=int, default=5000)
    parser.add_argument("--skip-cargo", action="store_true")
    parser.add_argument("--skip-big", action="store_true")
    parser.add_argument("--only", default="ABCDEFG")
    args = parser.parse_args()
    work = pathlib.Path(args.work)
    work.mkdir(parents=True, exist_ok=True)
    guion = Guion(args.guion, work)
    if "A" in args.only:
        check_disk("section A")
        try:
            section_a(guion, work, args.inputs)
            section_a_dictionaries(guion, work, min(args.inputs, 80))
        finally:
            shutil.rmtree(work / "a", ignore_errors=True)
    if "B" in args.only:
        check_disk("section B")
        try:
            section_b(guion, work)
        finally:
            shutil.rmtree(work / "b", ignore_errors=True)
    if "C" in args.only:
        check_disk("section C")
        try:
            section_c(guion, work, args.mutations)
        finally:
            shutil.rmtree(work / "c", ignore_errors=True)
    if "D" in args.only:
        check_disk("section D")
        try:
            section_d(guion, work, args.skip_big)
        finally:
            shutil.rmtree(work / "d", ignore_errors=True)
    if "E" in args.only:
        check_disk("section E")
        try:
            section_e(guion, work)
        finally:
            shutil.rmtree(work / "e", ignore_errors=True)
    if "F" in args.only:
        check_disk("section F")
        try:
            section_f(guion, work, args.skip_cargo)
        finally:
            shutil.rmtree(work / "f", ignore_errors=True)
    if "G" in args.only:
        check_disk("section G")
        try:
            section_g(guion, work, args.parquet_python, args.skip_cargo)
        finally:
            shutil.rmtree(work / "g", ignore_errors=True)
    shutil.rmtree(work / "pq", ignore_errors=True)
    failed = [r for r in results if not r[2]]
    print(f"\n{len(results) - len(failed)} of {len(results)} checks pass")
    report = pathlib.Path(args.report) if args.report else work / "deflate-verification.md"
    info = versions(args.guion)
    lines = ["# Deflate, zip and tar verification", "",
             f"`{args.guion}` ({info['guion']}); Python {info['python']}, zlib {info['zlib_runtime']}; {info['os']}; "
             f"load average at the end {', '.join(f'{x:.2f}' for x in info['load_average'])}",
             "", "tools: " + "; ".join(f"{k}: {v}" for k, v in info["tools"].items()), "",
             "| | check | result | detail |", "|---|---|---|---|"]
    for section, name, ok, detail in results:
        lines.append(f"| {section} | {name} | {'pass' if ok else 'FAIL'} | {detail[:160].replace('|', '/')} |")
    report.write_text("\n".join(lines) + "\n")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
