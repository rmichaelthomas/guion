#!/usr/bin/env python3
"""Cross-checks Guion's own zstd against libzstd 1.5.7 (the pinned `zstandard` package).

Run in a virtual environment holding requirements.txt of `evaluation/development/frames`
(`zstandard`, `pyarrow`, `duckdb`), with a release `guion` binary:

    python3 verify_zstd.py [--guion PATH] [--work DIR] [--report FILE] [--parquet-python PATH]
                           [--rows PATH] [--tar PATH] [--big-mb 200] [--skip-big]

Everything Guion does here goes through the `guion` binary running Guion programs that call
`std:compress`, so it exercises the same code a user's program does. Work files and the report
stay in the work directory, never the repository.

Sections (the letters follow the build specification):
  A  every libzstd fixture and golden file decodes through Guion to the expected bytes
  B  Guion's output, at every level, for 1,000 seeded inputs, decodes through libzstd (and the
     zstd command-line tool for a sample) to the input
  C  libzstd's output at every level, for the same inputs, decodes through Guion
  D  every corrupt, truncated, over-limit, dictionary and over-window case gives its exact code
  E  Guion's output is byte-identical across two runs
  G  dictionaries, both ways, and the size of Guion's trained dictionary against libzstd's
  H  parallel and long mode
  I  the file functions on a large file, with resident memory measured (under 64 MiB for
     levels 1 to 9; levels 10 to 19 hold the level's own match tables, under 100 MiB)
  F  Parquet: verify_parquet.py, all checks
"""

import argparse
import hashlib
import json
import os
import pathlib
import random
import re
import shutil
import subprocess
import sys
import time

import zstandard

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[2]
FIXTURES = ROOT / "crates" / "vm-core" / "tests" / "fixtures" / "zstd"
ZSTD_CLI = "/opt/homebrew/bin/zstd"

results = []


def record(section, name, ok, detail=""):
    results.append((section, name, bool(ok), detail))
    mark = "pass" if ok else "FAIL"
    print(f"{section} {name:<60} {mark} {detail if not ok else detail[:90]}", flush=True)


class Guion:
    def __init__(self, binary, root):
        self.binary = str(binary)
        self.root = pathlib.Path(root)

    def run(self, source, timeout=3600):
        (self.root / "main.gu").write_text(source)
        # Room for the 36 MB inputs of the parallel and long checks held in memory.
        (self.root / "guion.toml").write_text(
            "[runtime]\nmax_file_bytes = 2000000000\nallocation_limit_bytes = 4000000000\n"
            "decompress_limit_bytes = 4000000000\n")
        started = time.perf_counter()
        done = subprocess.run(
            [self.binary, "run", "--file-root", str(self.root), "main.gu"],
            cwd=self.root, capture_output=True, text=True, timeout=timeout,
        )
        if done.returncode != 0:
            raise RuntimeError(f"guion failed:\n{done.stdout[-2000:]}\n{done.stderr[-2000:]}")
        return done.stdout, time.perf_counter() - started


HEAD = 'import "std:compress"\nimport "std:fs"\nimport "std:text"\nimport "std:encoding"\n\n'


def program(body):
    return HEAD + "fn main() -> Int:\n" + body + "    return 0\n"


# ------------------------------------------------------------------------------------ inputs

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
    rng = random.Random(0x5EED0000 + index)
    kind = index % 10
    if kind == 0:
        size = 0
    elif kind == 1:
        size = 1
    elif kind == 2:
        size = rng.randrange(40)
    elif kind == 3:
        size = rng.randrange(2000)
    elif kind == 4:
        size = rng.randrange(20000)
    elif kind == 5:
        size = (128 << 10) - 3 + rng.randrange(7)
    elif kind == 6:
        size = (256 << 10) + rng.randrange(100000) if index % 40 == 6 else rng.randrange(70000)
    elif kind == 7:
        size = rng.randrange(9000)
    elif kind == 8:
        size = rng.randrange(300)
    else:
        size = rng.randrange(30000)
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


def levels_for(index, size):
    if size <= 40000:
        return list(range(1, 20))
    return [index % 19 + 1, (index // 19) % 19 + 1]


def names(directory):
    return sorted(p.name for p in directory.iterdir())


# ------------------------------------------------------------------------------------ sections

def section_a(guion, work):
    base = work / "a"
    shutil.rmtree(base, ignore_errors=True)
    (base / "out").mkdir(parents=True)
    manifest = json.loads((FIXTURES / "manifest.json").read_text())["fixtures"]
    golden = json.loads((FIXTURES / "golden" / "expected.json").read_text())
    jobs = []
    for entry in manifest:
        n = entry["name"]
        shutil.copy(FIXTURES / f"{n}.zst", base / f"{n}.zst")
        jobs.append(n)
    for n in golden:
        shutil.copy(FIXTURES / "golden" / f"{n}.zst", base / f"golden-{n}.zst")
        jobs.append(f"golden-{n}")
    (base / "names.txt").write_text("\n".join(jobs))
    guion_root = Guion(guion.binary, base)
    guion_root.run(program(
        '    let names = text_split(unwrap(read_text("names.txt")), "\\n")\n'
        "    for name in names:\n"
        '        let packed = unwrap(read_bytes(name + ".zst"))\n'
        "        let plain = unwrap(zstd_decompress(packed, 4000000000))\n"
        '        let done = unwrap(write_bytes("out/" + name, plain))\n'
    ))
    bad = []
    for entry in manifest:
        n = entry["name"]
        if (base / "out" / n).read_bytes() != (FIXTURES / f"{n}.src").read_bytes():
            bad.append(n)
    for n, want in golden.items():
        data = (base / "out" / f"golden-{n}").read_bytes()
        if len(data) != want["bytes"] or hashlib.sha256(data).hexdigest() != want["sha256"]:
            bad.append(f"golden-{n}")
    record("A", f"{len(manifest)} fixtures and {len(golden)} golden files decode", not bad, str(bad[:5]))


def section_bc(guion, work, count):
    base = work / "bc"
    shutil.rmtree(base, ignore_errors=True)
    for sub in ("in", "mine", "lib", "back"):
        (base / sub).mkdir(parents=True)
    inputs = {}
    plan = []
    for index in range(count):
        data = make_input(index)
        name = f"{index:04d}"
        inputs[name] = data
        (base / "in" / name).write_bytes(data)
        plan.append((name, levels_for(index, len(data))))
    # B: Guion compresses at each level; libzstd reads it.
    (base / "names.txt").write_text("\n".join(f"{n}:{','.join(map(str, lv))}" for n, lv in plan))
    g = Guion(guion.binary, base)
    out, seconds = g.run(program(
        '    let lines = text_split(unwrap(read_text("names.txt")), "\\n")\n'
        "    for line in lines:\n"
        '        let parts = text_split(line, ":")\n'
        '        let data = unwrap(read_bytes("in/" + parts[0]))\n'
        '        for level in text_split(parts[1], ","):\n'
        "            let packed = unwrap(zstd_compress_level(data, unwrap(text_parse_int(level))))\n"
        '            let done = unwrap(write_bytes("mine/" + parts[0] + "." + level, packed))\n'
    ))
    dctx = zstandard.ZstdDecompressor()
    bad, sizes, total = [], {}, 0
    for name, lv in plan:
        for level in lv:
            packed = (base / "mine" / f"{name}.{level}").read_bytes()
            total += 1
            try:
                back = dctx.decompressobj().decompress(packed)
            except Exception as error:  # noqa: BLE001
                bad.append(f"{name}.{level}: {error}")
                continue
            if back != inputs[name]:
                bad.append(f"{name}.{level}: output differs")
            sizes[(name, level)] = len(packed)
    record("B", f"{count} inputs, {total} frames at levels 1-19 read by libzstd", not bad,
           f"{bad[:3]} ({seconds:.0f}s in Guion)")
    # The zstd command-line tool on a sample.
    sample = [(n, lv[0]) for n, lv in plan[::20]]
    cli_bad = []
    if os.path.exists(ZSTD_CLI):
        for name, level in sample:
            done = subprocess.run([ZSTD_CLI, "-d", "-c", "-q", str(base / "mine" / f"{name}.{level}")],
                                  capture_output=True)
            if done.returncode != 0 or done.stdout != inputs[name]:
                cli_bad.append(f"{name}.{level}")
        record("B", f"zstd CLI reads a sample of {len(sample)} frames", not cli_bad, str(cli_bad[:3]))
    else:
        record("B", "zstd CLI sample", False, f"{ZSTD_CLI} not found")
    # C: libzstd compresses at each level (with and without a checksum); Guion reads it.
    lib_total = 0
    for name, lv in plan:
        for level in lv:
            checksum = int(name) % 3 == 0
            frame = zstandard.ZstdCompressor(level=level, write_checksum=checksum).compress(inputs[name])
            (base / "lib" / f"{name}.{level}").write_bytes(frame)
            lib_total += 1
    g.run(program(
        '    let lines = text_split(unwrap(read_text("names.txt")), "\\n")\n'
        "    for line in lines:\n"
        '        let parts = text_split(line, ":")\n'
        '        for level in text_split(parts[1], ","):\n'
        '            let packed = unwrap(read_bytes("lib/" + parts[0] + "." + level))\n'
        "            let plain = unwrap(zstd_decompress(packed, 4000000000))\n"
        '            let done = unwrap(write_bytes("back/" + parts[0] + "." + level, plain))\n'
    ))
    bad = [f"{name}.{level}" for name, lv in plan for level in lv
           if (base / "back" / f"{name}.{level}").read_bytes() != inputs[name]]
    record("C", f"{lib_total} libzstd frames at levels 1-19 read by Guion", not bad, str(bad[:3]))
    return base, plan, inputs


def section_d(guion, work):
    base = work / "d"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    rng = random.Random(77)
    data = text_bytes(rng, 60000)
    good = zstandard.ZstdCompressor(level=3, write_checksum=True).compress(data)
    cases = []  # (name, bytes, mode, argument, expected)

    def add(name, blob, expected, mode="plain", argument="4000000000"):
        cases.append((name, blob, mode, argument, expected))

    flipped = bytearray(good)
    flipped[len(flipped) // 2] ^= 0xFF
    add("good frame", good, "ok")
    add("empty input", b"", "E_COMPRESS_TRUNCATED")
    add("three bytes of magic", good[:3], "E_COMPRESS_TRUNCATED")
    add("not a frame", b"this is not zstd data at all", "E_COMPRESS_CORRUPT")
    add("cut in the first block", good[:30], "E_COMPRESS_TRUNCATED")
    add("cut before the checksum", good[:-2], "E_COMPRESS_TRUNCATED")
    add("bad checksum", good[:-1] + bytes([good[-1] ^ 1]), "E_COMPRESS_CORRUPT")
    add("flipped byte inside", bytes(flipped), "E_COMPRESS_CORRUPT")
    add("trailing garbage", good + b"junk", "E_COMPRESS_TRAILING_DATA")
    add("two frames", good + good, "ok")
    add("skippable frame between", good + b"\x50\x2a\x4d\x18\x03\x00\x00\x00abc" + good, "ok")
    add("over the ceiling", good, "E_COMPRESS_LIMIT", argument="59999")
    add("exactly at the ceiling", good, "ok", argument="60000")
    add("negative ceiling", good, "E_COMPRESS_ARGUMENT", argument="-1")
    # A frame that names a dictionary, read without and with the wrong one.
    samples = [json.dumps({"id": n, "name": f"user{n % 97}", "tags": ["a", "b", "c"]}).encode()
               for n in range(2000)]
    zdict = zstandard.train_dictionary(2048, samples)
    other = zstandard.train_dictionary(1024, samples[:700])
    framed = zstandard.ZstdCompressor(level=3, dict_data=zdict).compress(samples[5])
    (base / "dict.bin").write_bytes(zdict.as_bytes())
    (base / "other.bin").write_bytes(other.as_bytes())
    add("frame names a dictionary, none given", framed, "E_COMPRESS_CORRUPT")
    add("frame read with the right dictionary", framed, "ok", mode="dict", argument="dict.bin")
    add("frame read with another dictionary", framed, "E_COMPRESS_CORRUPT", mode="dict", argument="other.bin")
    # A frame with a window of 2^30 (no content size, streamed), over the default limit of 2^27.
    params = zstandard.ZstdCompressionParameters.from_level(3, window_log=30, write_content_size=0)
    cobj = zstandard.ZstdCompressor(compression_params=params).compressobj()
    wide = cobj.compress(data) + cobj.flush()
    add("window 2^30 over the default limit", wide, "E_COMPRESS_CORRUPT")
    add("window 2^30 with the limit raised to 30", wide, "ok", mode="window", argument="30")
    add("window 2^30 with the limit at 29", wide, "E_COMPRESS_CORRUPT", mode="window", argument="29")
    lines = []
    for index, (name, blob, mode, argument, expected) in enumerate(cases):
        (base / f"case{index}.bin").write_bytes(blob)
        lines.append(f"case{index}:{mode}:{argument}")
    (base / "cases.txt").write_text("\n".join(lines))
    g = Guion(guion.binary, base)
    out, _ = g.run(program(
        '    let lines = text_split(unwrap(read_text("cases.txt")), "\\n")\n'
        "    for line in lines:\n"
        '        let parts = text_split(line, ":")\n'
        '        let blob = unwrap(read_bytes(parts[0] + ".bin"))\n'
        '        var result = zstd_decompress(blob, 4000000000)\n'
        '        if parts[1] == "plain":\n'
        "            set result = zstd_decompress(blob, unwrap(text_parse_int(parts[2])))\n"
        '        if parts[1] == "dict":\n'
        '            set result = zstd_decompress_with_dictionary(blob, unwrap(read_bytes(parts[2])), 4000000000)\n'
        '        if parts[1] == "window":\n'
        "            set result = zstd_decompress_window(blob, 4000000000, unwrap(text_parse_int(parts[2])))\n"
        "        match result:\n"
        "            Ok(plain):\n"
        '                print(parts[0] + " ok")\n'
        "            Err(problem):\n"
        '                print(parts[0] + " " + problem.code)\n'
    ))
    got = dict(line.split(" ", 1) for line in out.strip().splitlines())
    for index, (name, _, _, _, expected) in enumerate(cases):
        record("D", name, got.get(f"case{index}") == expected, f"wanted {expected}, got {got.get(f'case{index}')}")


def section_e(guion, work, base, plan):
    # Two separate runs of the same program give the same bytes.
    sample = [(n, lv) for n, lv in plan[1::25] if lv[0] == 1][:20]
    (base / "names.txt").write_text("\n".join(f"{n}:1,3,9,19" for n, _ in sample))
    g = Guion(guion.binary, base)
    program_text = program(
        '    let lines = text_split(unwrap(read_text("names.txt")), "\\n")\n'
        "    for line in lines:\n"
        '        let parts = text_split(line, ":")\n'
        '        let data = unwrap(read_bytes("in/" + parts[0]))\n'
        '        for level in text_split(parts[1], ","):\n'
        "            let packed = unwrap(zstd_compress_level(data, unwrap(text_parse_int(level))))\n"
        '            let done = unwrap(write_bytes("again/" + parts[0] + "." + level, packed))\n'
    )
    (base / "again").mkdir(exist_ok=True)
    g.run(program_text)
    first = {p.name: p.read_bytes() for p in (base / "again").iterdir()}
    g.run(program_text)
    second = {p.name: p.read_bytes() for p in (base / "again").iterdir()}
    record("E", f"{len(first)} frames identical across two runs", first == second and len(first) > 0)


def json_records(count, seed):
    rng = random.Random(seed)
    cities = ["Paris", "Lima", "Oslo", "Kyoto", "Cairo"]
    return [json.dumps({
        "id": n, "name": f"user{rng.randrange(5000)}", "email": f"user{rng.randrange(5000)}@example.com",
        "active": rng.randrange(2) == 0, "score": rng.randrange(1000),
        "tags": ["alpha", "beta", "gamma"], "city": rng.choice(cities)}, separators=(",", ":")).encode()
        for n in range(count)]


def section_g(guion, work):
    base = work / "g"
    shutil.rmtree(base, ignore_errors=True)
    (base / "rec").mkdir(parents=True)
    (base / "mine").mkdir()
    (base / "ref").mkdir()
    records = json_records(1000, 2024)
    for n, record_bytes in enumerate(records):
        (base / "rec" / f"{n:04d}").write_bytes(record_bytes)
    names_text = "\n".join(f"{n:04d}" for n in range(len(records)))
    (base / "names.txt").write_text(names_text)
    size = 4096
    level = 3
    lib_dict = zstandard.train_dictionary(size, records)
    (base / "libdict.bin").write_bytes(lib_dict.as_bytes())
    g = Guion(guion.binary, base)
    # Guion trains from the same records and compresses each with its own and with libzstd's.
    train = (
        '    let names = text_split(unwrap(read_text("names.txt")), "\\n")\n'
        "    var samples: List[Bytes] = []\n"
        "    for name in names:\n"
        '        set samples = list_concat(samples, [unwrap(read_bytes("rec/" + name))])\n'
        f"    let dictionary = unwrap(zstd_train_dictionary(samples, {size}))\n"
        '    let wrote = unwrap(write_bytes("mydict.bin", dictionary))\n'
        '    let libdict = unwrap(read_bytes("libdict.bin"))\n'
        "    for name in names:\n"
        '        let data = unwrap(read_bytes("rec/" + name))\n'
        f"        let a = unwrap(zstd_compress_with_dictionary(data, dictionary, {level}))\n"
        '        let w1 = unwrap(write_bytes("mine/" + name, a))\n'
        f"        let b = unwrap(zstd_compress_with_dictionary(data, libdict, {level}))\n"
        '        let w2 = unwrap(write_bytes("ref/" + name, b))\n'
        "        assert(unwrap(zstd_decompress_with_dictionary(a, dictionary, 100000)) == data)\n"
        "        assert(unwrap(zstd_decompress_with_dictionary(b, libdict, 100000)) == data)\n"
    )
    _, seconds = g.run(program(train))
    my_dict = zstandard.ZstdCompressionDict((base / "mydict.bin").read_bytes())
    # libzstd reads what Guion wrote with each dictionary.
    ok_mine = all(
        zstandard.ZstdDecompressor(dict_data=my_dict).decompressobj().decompress((base / "mine" / f"{n:04d}").read_bytes()) == r
        for n, r in enumerate(records))
    ok_ref = all(
        zstandard.ZstdDecompressor(dict_data=lib_dict).decompressobj().decompress((base / "ref" / f"{n:04d}").read_bytes()) == r
        for n, r in enumerate(records))
    record("G", "libzstd reads Guion's frames made with Guion's own dictionary", ok_mine)
    record("G", "libzstd reads Guion's frames made with libzstd's dictionary", ok_ref)
    # Guion reads frames libzstd made with its dictionary.
    (base / "libframes").mkdir()
    cctx = zstandard.ZstdCompressor(level=level, dict_data=lib_dict)
    for n, r in enumerate(records):
        (base / "libframes" / f"{n:04d}").write_bytes(cctx.compress(r))
    (base / "back").mkdir()
    g.run(program(
        '    let names = text_split(unwrap(read_text("names.txt")), "\\n")\n'
        '    let libdict = unwrap(read_bytes("libdict.bin"))\n'
        "    for name in names:\n"
        '        let packed = unwrap(read_bytes("libframes/" + name))\n'
        "        let plain = unwrap(zstd_decompress_with_dictionary(packed, libdict, 100000))\n"
        '        let done = unwrap(write_bytes("back/" + name, plain))\n'
    ))
    ok_back = all((base / "back" / f"{n:04d}").read_bytes() == r for n, r in enumerate(records))
    record("G", "Guion reads libzstd's frames made with libzstd's dictionary", ok_back)
    # Sizes: the same records at the same dictionary size and level.
    mine_total = sum((base / "mine" / f"{n:04d}").stat().st_size for n in range(len(records)))
    ref_total = sum(len(cctx.compress(r)) for r in records)
    plain_total = sum(len(zstandard.ZstdCompressor(level=level).compress(r)) for r in records)
    ratio = mine_total / ref_total
    record("G", f"Guion dictionary total {mine_total} vs libzstd's {ref_total} (no dictionary {plain_total})",
           ratio <= 1.05, f"ratio {ratio:.4f}; Guion trained in {seconds:.1f}s")
    return {"guion_dict_total": mine_total, "libzstd_dict_total": ref_total, "no_dictionary_total": plain_total,
            "ratio": ratio}


def section_h(guion, work, rows, tar):
    base = work / "h"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    shutil.copy(rows, base / "rows.csv")
    shutil.copy(tar, base / "src.tar")
    g = Guion(guion.binary, base)
    workers = [1, 2, 3, 8, 16]
    out, seconds = g.run(program(
        '    let data = unwrap(read_bytes("rows.csv"))\n'
        + "".join(
            f"    let p{w} = unwrap(zstd_compress_parallel(data, 3, {w}))\n"
            f'    let w{w} = unwrap(write_bytes("par{w}.zst", p{w}))\n' for w in workers)
        + "    let q = unwrap(zstd_compress_parallel(data, 12, 4))\n"
        '    let wq = unwrap(write_bytes("par12.zst", q))\n'
        '    let tar = unwrap(read_bytes("src.tar"))\n'
        "    let l = unwrap(zstd_compress_long(tar, 3, 27))\n"
        '    let wl = unwrap(write_bytes("long3.zst", l))\n'
        "    let l2 = unwrap(zstd_compress_long(tar, 9, 30))\n"
        '    let wl2 = unwrap(write_bytes("long9.zst", l2))\n'
    ))
    frames = [(base / f"par{w}.zst").read_bytes() for w in workers]
    record("H", "worker counts 1, 2, 3, 8, 16 give identical bytes", len(set(frames)) == 1,
           f"sizes {[len(f) for f in frames]}")
    rows_bytes = rows.read_bytes()
    dctx = zstandard.ZstdDecompressor(max_window_size=2 ** 31)
    record("H", "libzstd reads the parallel frames",
           dctx.decompressobj().decompress(frames[0]) == rows_bytes and
           dctx.decompressobj().decompress((base / "par12.zst").read_bytes()) == rows_bytes,
           f"level 3 {len(frames[0])} bytes in one run of {seconds:.0f}s with the long ones")
    tar_bytes = tar.read_bytes()
    record("H", "libzstd reads Guion's long frames (windows 2^27 and 2^30, max_window_size set)",
           dctx.decompressobj().decompress((base / "long3.zst").read_bytes()) == tar_bytes and
           dctx.decompressobj().decompress((base / "long9.zst").read_bytes()) == tar_bytes)
    # libzstd's long frames through Guion, with the window raised.
    params = zstandard.ZstdCompressionParameters.from_level(3, window_log=30, enable_ldm=True)
    lib_long = zstandard.ZstdCompressor(compression_params=params).compress(tar_bytes)
    (base / "libong.zst").write_bytes(lib_long)
    out, _ = g.run(program(
        '    let packed = unwrap(read_bytes("libong.zst"))\n'
        "    let plain = unwrap(zstd_decompress_window(packed, 4000000000, 30))\n"
        '    let done = unwrap(write_bytes("libong.out", plain))\n'
    ))
    record("H", "Guion reads libzstd's long frame with the window parameter",
           (base / "libong.out").read_bytes() == tar_bytes)
    both = zstandard.ZstdCompressor(compression_params=zstandard.ZstdCompressionParameters.from_level(
        3, window_log=27, enable_ldm=True)).compress(tar_bytes)
    ours = (base / "long3.zst").read_bytes()
    record("H", "Guion's long output at window 2^27 is the size libzstd's is", len(ours) == len(both),
           f"Guion {len(ours)}, libzstd {len(both)}")


def section_i(guion, work, megabytes, levels):
    base = work / "i"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    block = random.Random(5).randbytes(1 << 20)
    # A megabyte of text-like data repeated with changes, so it compresses like real files.
    text = text_bytes(random.Random(6), 1 << 20)
    with open(base / "big.bin", "wb") as handle:
        for n in range(megabytes):
            handle.write(text if n % 4 else block)
    flag = "-l" if sys.platform == "darwin" else "-v"
    for level in levels:
        source = program(
            f'    let packed = unwrap(zstd_compress_file("big.bin", "big.zst", {level}))\n'
            '    let unpacked = unwrap(zstd_decompress_file("big.zst", "big.out"))\n'
            '    print(int_to_text(packed) + " " + int_to_text(unpacked))\n')
        (base / "main.gu").write_text(source)
        started = time.perf_counter()
        done = subprocess.run(["/usr/bin/time", flag, guion.binary, "run", "--file-root", str(base), "main.gu"],
                              cwd=base, capture_output=True, text=True, timeout=7200)
        seconds = time.perf_counter() - started
        if sys.platform == "darwin":
            peak = next(int(m.group(1)) for m in [re.search(r"(\d+)\s+maximum resident set size", done.stderr)] if m)
        else:
            peak = int(re.search(r"Maximum resident set size \(kbytes\): (\d+)", done.stderr).group(1)) * 1024
        same = subprocess.run(["cmp", str(base / "big.bin"), str(base / "big.out")]).returncode == 0
        # The match tables of a level are fixed by libzstd's level table (level 12 holds 48 MB of
        # them, level 19 holds 80 MB), so 64 MB is the bound for the levels whose tables leave
        # room (1 to 9) and 100 MB for the rest, which the zstd command-line tool needs three
        # to four times as much memory for.
        bound = (64 if level <= 9 else 100) * 1024 * 1024
        record("I", f"{megabytes} MB round trip at level {level}: {peak / 1e6:.1f} MB resident, {seconds:.0f}s",
               done.returncode == 0 and same and peak < bound, f"{done.stdout.strip()} (bound {bound >> 20} MiB)")
        frame = base / "big.zst"
        if os.path.exists(ZSTD_CLI):
            cli = subprocess.run([ZSTD_CLI, "-d", "-c", "-q", str(frame)], capture_output=True)
            record("I", f"zstd CLI reads the level {level} file",
                   hashlib.sha256(cli.stdout).hexdigest() == hashlib.sha256((base / "big.bin").read_bytes()).hexdigest())
        os.remove(base / "big.zst")
        os.remove(base / "big.out")
    shutil.rmtree(base)


def section_f(parquet_python, work):
    verify = ROOT / "evaluation" / "development" / "frames" / "verify_parquet.py"
    done = subprocess.run([parquet_python, str(verify), "--guion", GUION_BINARY, "--work", str(work / "pq"),
                           "--report", str(work / "parquet-verification.md")],
                          capture_output=True, text=True, timeout=3600)
    tail = done.stdout.strip().splitlines()[-1] if done.stdout.strip() else done.stderr[-300:]
    match = re.search(r"(\d+) of (\d+) checks pass", tail)
    record("F", "verify_parquet.py", bool(match) and match.group(1) == match.group(2), tail)


GUION_BINARY = ""


def main():
    global GUION_BINARY
    parser = argparse.ArgumentParser()
    parser.add_argument("--guion", default=str(ROOT / "target" / "release" / "guion"))
    parser.add_argument("--work", default="/tmp/zstd-verify")
    parser.add_argument("--report", default=None)
    parser.add_argument("--parquet-python", default=None)
    parser.add_argument("--rows", default=None)
    parser.add_argument("--tar", default=None)
    parser.add_argument("--inputs", type=int, default=1000)
    parser.add_argument("--big-mb", type=int, default=200)
    parser.add_argument("--big-levels", default="3")
    parser.add_argument("--skip-big", action="store_true")
    args = parser.parse_args()
    GUION_BINARY = args.guion
    work = pathlib.Path(args.work)
    work.mkdir(parents=True, exist_ok=True)
    guion = Guion(args.guion, work)
    extra = {}
    section_a(guion, work)
    base, plan, _ = section_bc(guion, work, args.inputs)
    section_d(guion, work)
    section_e(guion, work, base, plan)
    extra["dictionary"] = section_g(guion, work)
    if args.rows and args.tar:
        section_h(guion, work, pathlib.Path(args.rows), pathlib.Path(args.tar))
    if not args.skip_big:
        section_i(guion, work, args.big_mb, [int(x) for x in args.big_levels.split(",")])
    if args.parquet_python:
        section_f(args.parquet_python, work)
    failed = [r for r in results if not r[2]]
    print(f"\n{len(results) - len(failed)} of {len(results)} checks pass")
    report = pathlib.Path(args.report) if args.report else work / "zstd-verification.md"
    lines = ["# zstd verification", "", f"libzstd (zstandard) {zstandard.__version__}; `{args.guion}`", "",
             "| | check | result | detail |", "|---|---|---|---|"]
    for section, name, ok, detail in results:
        lines.append(f"| {section} | {name} | {'pass' if ok else 'FAIL'} | {detail[:160]} |")
    report.write_text("\n".join(lines) + "\n")
    (work / "verify-extra.json").write_text(json.dumps(extra, indent=2))
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
