#!/usr/bin/env python3
"""Cross-checks Guion's own Brotli against the reference (the pinned `brotli` 1.2.1 package, which
wraps google/brotli v1.2.1), on the same inputs through every path Guion uses it.

Run in a virtual environment holding `brotli`, `zstandard`, `pyarrow`, `pandas` and `duckdb`
(requirements.txt of `evaluation/development/frames` plus `brotli`), with a release `guion` binary:

    python3 verify_brotli.py [--guion PATH] [--work DIR] [--report FILE] [--curl PATH]
                             [--inputs 1000] [--mutations 5000] [--skip-cargo]

Everything Guion does here goes through the `guion` binary running Guion programs, so it exercises
the same code a user's program does. Work files and the report stay in the work directory, never
the repository.

Sections (the letters follow the build specification):
  A  every google/brotli test file and every numbered variant decodes through Guion
  B  Guion's output, 1,000 seeded inputs at every quality (0 to 11) and window (10 to 24), is read
     by the reference decoder; sizes and byte equality against the reference encoder; large windows
     (25 to 30) round-trip through Guion's own decoder
  C  the reference encoder's output, at every quality and window for the same inputs, decodes
     through Guion
  D  every truncation of six streams and 5,000 seeded mutations of them agree with the reference
     decoder (success with the same bytes, or an error), every error code is produced, and resident
     memory stays bounded
  E  Guion's output is byte-identical across two runs, and the browser VM gives the same bytes as
     the native runtime (the vm-wasm tests)
  F  HTTP `br` responses from a local server: reference-made bodies decode, a bad body and an
     over-limit body give the documented errors
  G  the `web` package from a Guion server: br, zstd and gzip negotiation read by curl, Vary,
     precompressed siblings, pass-through of what must not change
  H  Parquet: Guion writes BROTLI pages that pyarrow, pandas and DuckDB read identically, Guion reads
     pyarrow's BROTLI files at several qualities, and verify_parquet.py passes
"""

import argparse
import concurrent.futures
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
import signal
import socket
import subprocess
import sys
import threading
import time
import urllib.request

import brotli
import zstandard

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[2]
FIXTURES = ROOT / "crates" / "vm-core" / "tests" / "fixtures" / "brotli"

results = []


def record(section, name, ok, detail=""):
    results.append((section, name, bool(ok), detail))
    mark = "pass" if ok else "FAIL"
    print(f"{section} {name:<66} {mark} {detail if not ok else detail[:100]}", flush=True)


class Guion:
    def __init__(self, binary, root):
        self.binary = str(binary)
        self.root = pathlib.Path(root)

    def run(self, source, timeout=7200, extra=()):
        (self.root / "main.gu").write_text(source)
        (self.root / "guion.toml").write_text(
            "[runtime]\nmax_file_bytes = 2000000000\nallocation_limit_bytes = 4000000000\n"
            "decompress_limit_bytes = 4000000000\ninstruction_limit = 100000000000\n")
        started = time.perf_counter()
        done = subprocess.run(
            [self.binary, "run", *extra, "--file-root", str(self.root), "main.gu"],
            cwd=self.root, capture_output=True, text=True, timeout=timeout)
        if done.returncode != 0:
            raise RuntimeError(f"guion failed:\n{done.stdout[-2000:]}\n{done.stderr[-2000:]}")
        return done.stdout, time.perf_counter() - started


HEAD = 'import "std:compress"\nimport "std:fs"\nimport "std:text"\nimport "std:encoding"\nimport "std:crypto"\n\n'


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
    rng = random.Random(0xB207_0000 + index)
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
        size = (64 << 10) - 3 + rng.randrange(7)
    elif kind == 6:
        size = (200 << 10) + rng.randrange(100000) if index % 40 == 6 else rng.randrange(70000)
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


def settings_for(index, size):
    """(quality, window) pairs: every quality for a small input, two for a large one; the window
    walks 10 to 24 so the whole range is covered across the inputs."""
    if size <= 30000:
        return [(q, 10 + (index + q) % 15) for q in range(12)]
    return [(index % 12, 10 + index % 15), ((index // 12) % 12, 10 + (index // 3) % 15)]


# ------------------------------------------------------------------------------------ sections

def section_a(guion, work):
    base = work / "a"
    shutil.rmtree(base, ignore_errors=True)
    (base / "out").mkdir(parents=True)
    pairs = []
    for path in sorted(FIXTURES.iterdir()):
        name = path.name
        match = re.fullmatch(r"(.+)\.compressed(\.\d+)?", name)
        if match and (FIXTURES / match.group(1)).exists():
            pairs.append((name, match.group(1)))
            shutil.copy(path, base / name)
    (base / "names.txt").write_text("\n".join(n for n, _ in pairs))
    Guion(guion.binary, base).run(program(
        '    let names = text_split(unwrap(read_text("names.txt")), "\\n")\n'
        "    for name in names:\n"
        "        let packed = unwrap(read_bytes(name))\n"
        "        let plain = unwrap(brotli_decompress(packed, 4000000000))\n"
        '        let done = unwrap(write_bytes("out/" + name, plain))\n'))
    bad = [n for n, original in pairs if (base / "out" / n).read_bytes() != (FIXTURES / original).read_bytes()]
    ours_ref = [n for n, _ in pairs if brotli.decompress((base / n).read_bytes()) != (FIXTURES / dict(pairs)[n]).read_bytes()]
    record("A", f"{len(pairs)} google/brotli test streams decode to their originals", not bad, str(bad[:5]))
    record("A", "the reference decoder reads the same streams (the fixtures are sound)", not ours_ref, str(ours_ref[:5]))


def section_bc(guion, work, count):
    base = work / "bc"
    shutil.rmtree(base, ignore_errors=True)
    for sub in ("in", "mine", "lib", "back"):
        (base / sub).mkdir(parents=True)
    inputs, plan = {}, []
    for index in range(count):
        data = make_input(index)
        name = f"{index:04d}"
        inputs[name] = data
        (base / "in" / name).write_bytes(data)
        plan.append((name, settings_for(index, len(data))))
    (base / "names.txt").write_text("\n".join(
        f"{n}:{','.join(f'{q}.{w}' for q, w in s)}" for n, s in plan))
    g = Guion(guion.binary, base)
    program_b = program(
        '    let lines = text_split(unwrap(read_text("names.txt")), "\\n")\n'
        "    for line in lines:\n"
        '        let parts = text_split(line, ":")\n'
        '        let data = unwrap(read_bytes("in/" + parts[0]))\n'
        '        for setting in text_split(parts[1], ","):\n'
        '            let pair = text_split(setting, ".")\n'
        "            let packed = unwrap(brotli_compress_level(data, unwrap(text_parse_int(pair[0])), unwrap(text_parse_int(pair[1]))))\n"
        '            let done = unwrap(write_bytes("mine/" + parts[0] + "." + setting, packed))\n')
    _, seconds = g.run(program_b)
    bad, total = [], 0
    same = {q: [0, 0, 0, 0] for q in range(12)}  # identical, total, ours bytes, reference bytes
    for name, settings in plan:
        for q, w in settings:
            packed = (base / "mine" / f"{name}.{q}.{w}").read_bytes()
            total += 1
            try:
                back = brotli.decompress(packed)
            except Exception as error:  # noqa: BLE001
                bad.append(f"{name}.{q}.{w}: {error}")
                continue
            if back != inputs[name]:
                bad.append(f"{name}.{q}.{w}: output differs")
            reference = brotli.compress(inputs[name], quality=q, lgwin=w)
            row = same[q]
            row[0] += packed == reference
            row[1] += 1
            row[2] += len(packed)
            row[3] += len(reference)
    record("B", f"{count} inputs, {total} streams at qualities 0-11, windows 10-24 read by the reference",
           not bad, f"{bad[:3]} ({seconds:.0f}s in Guion)")
    worst = max((r[2] / r[3] for r in same.values() if r[3]), default=1)
    low_identical = all(same[q][0] == same[q][1] for q in range(10))
    record("B", "qualities 0-9 are byte-identical to the reference encoder", low_identical,
           ", ".join(f"q{q} {same[q][0]}/{same[q][1]}" for q in range(10) if same[q][0] != same[q][1]) or
           f"{sum(same[q][0] for q in range(10))} of {sum(same[q][1] for q in range(10))}")
    for q in (10, 11):
        row = same[q]
        record("B", f"quality {q}: total size within 0.5% of the reference", row[2] <= row[3] * 1.005,
               f"{row[2]} vs {row[3]} ({row[2] / max(row[3], 1):.5f}); identical {row[0]}/{row[1]}")
    sizes = {q: (same[q][2], same[q][3]) for q in range(12)}
    # The fixed grid: one input at every quality and every window.
    grid = text_bytes(random.Random(11), 6000) + random.Random(12).randbytes(900)
    (base / "grid.bin").write_bytes(grid)
    out, _ = g.run(program(
        '    let data = unwrap(read_bytes("grid.bin"))\n'
        "    var quality = 0\n"
        "    while quality < 12:\n"
        "        var window = 10\n"
        "        while window < 25:\n"
        "            let packed = unwrap(brotli_compress_level(data, quality, window))\n"
        '            let done = unwrap(write_bytes("mine/grid." + int_to_text(quality) + "." + int_to_text(window), packed))\n'
        "            set window = window + 1\n"
        "        set quality = quality + 1\n"))
    grid_bad = [(q, w) for q in range(12) for w in range(10, 25)
                if brotli.decompress((base / "mine" / f"grid.{q}.{w}").read_bytes()) != grid]
    record("B", "grid of every quality 0-11 and window 10-24 (180 streams) read by the reference",
           not grid_bad, str(grid_bad[:4]))
    # Large windows: the Python package cannot read them, so Guion's own decoder does, and a stream
    # that needs the extension is refused without it.
    wide_text = text_bytes(random.Random(13), 150000)
    (base / "wide.bin").write_bytes(wide_text)
    out, _ = g.run(HEAD + 'fn same(ok: Bool) -> Text:\n    if ok:\n        return "same"\n    return "DIFF"\n\n' + "fn main() -> Int:\n" + (
        '    let data = unwrap(read_bytes("wide.bin"))\n'
        "    var quality = 0\n"
        "    while quality < 12:\n"
        "        var window = 25\n"
        "        while window < 31:\n"
        "            let packed = unwrap(brotli_compress_level(data, quality, window))\n"
        "            let back = unwrap(brotli_decompress_window(packed, 4000000000, window))\n"
        '            let kept = unwrap(write_bytes("mine/wide." + int_to_text(quality) + "." + int_to_text(window), packed))\n'
        "            var refused = \"none\"\n"
        "            match brotli_decompress(packed, 4000000000):\n"
        "                Ok(plain):\n"
        '                    set refused = "accepted"\n'
        "                Err(problem):\n"
        "                    set refused = problem.code\n"
        '            print(int_to_text(quality) + " " + int_to_text(window) + " " + int_to_text(len(packed)) + " " + same(back == data) + " " + refused)\n'
        "            set window = window + 1\n"
        "        set quality = quality + 1\n"
        "    return 0\n"))
    rows = [line.split() for line in out.strip().splitlines()]
    wide_bad = [r for r in rows if r[3] != "same"]
    record("B", f"large windows 25-30 at every quality ({len(rows)} streams) round-trip through Guion", not wide_bad, str(wide_bad[:3]))
    tool = shutil.which("brotli") or "/opt/homebrew/bin/brotli"
    cli_bad = []
    cli_count = 0
    if not os.path.exists(tool):
        cli_bad.append("brotli command-line tool not found")
    else:
        for r in rows:
            q, w = r[0], r[1]
            done = subprocess.run([tool, "-d", "-c", "--large_window=30", str(base / "mine" / f"wide.{q}.{w}")], capture_output=True)
            cli_count += 1
            if done.returncode != 0 or done.stdout != wide_text:
                cli_bad.append(f"q{q} w{w}")
    record("B", f"every large-window stream ({cli_count}) is also decoded by the brotli command-line tool (--large_window=30)",
           not cli_bad and cli_count == len(rows) and cli_count > 0, str(cli_bad[:4]))
    over = [r for r in rows if r[4] != "E_COMPRESS_CORRUPT" and int(r[0]) > 2]
    record("B", "a large-window stream read without the window argument is E_COMPRESS_CORRUPT", not over, str(over[:3]))
    # C: the reference compresses at every quality and window; Guion reads it.
    lib_total = 0
    for name, settings in plan:
        for q, w in settings:
            (base / "lib" / f"{name}.{q}.{w}").write_bytes(brotli.compress(inputs[name], quality=q, lgwin=w))
            lib_total += 1
    g.run(program(
        '    let lines = text_split(unwrap(read_text("names.txt")), "\\n")\n'
        "    for line in lines:\n"
        '        let parts = text_split(line, ":")\n'
        '        for setting in text_split(parts[1], ","):\n'
        '            let packed = unwrap(read_bytes("lib/" + parts[0] + "." + setting))\n'
        "            let plain = unwrap(brotli_decompress(packed, 4000000000))\n"
        '            let done = unwrap(write_bytes("back/" + parts[0] + "." + setting, plain))\n'))
    bad = [f"{name}.{q}.{w}" for name, s in plan for q, w in s
           if (base / "back" / f"{name}.{q}.{w}").read_bytes() != inputs[name]]
    record("C", f"{lib_total} reference streams at qualities 0-11, windows 10-24 read by Guion", not bad, str(bad[:3]))
    # The reference's streaming interface, with different block sizes, still decodes.
    chunked_bad = []
    for name in list(inputs)[::50]:
        data = inputs[name]
        for q in (1, 5, 9):
            compressor = brotli.Compressor(quality=q, lgwin=18)
            blob = b""
            step = max(1, len(data) // 7)
            for at in range(0, len(data), step):
                blob += compressor.process(data[at:at + step])
                if at // step % 2 == 0:
                    blob += compressor.flush()
            blob += compressor.finish()
            (base / "lib" / f"stream.{name}.{q}").write_bytes(blob)
    names = sorted(p.name for p in (base / "lib").glob("stream.*"))
    (base / "stream_names.txt").write_text("\n".join(names))
    (base / "back2").mkdir(exist_ok=True)
    g.run(program(
        '    let names = text_split(unwrap(read_text("stream_names.txt")), "\\n")\n'
        "    for name in names:\n"
        '        let packed = unwrap(read_bytes("lib/" + name))\n'
        "        let plain = unwrap(brotli_decompress(packed, 4000000000))\n"
        '        let done = unwrap(write_bytes("back2/" + name, plain))\n'))
    for n in names:
        _, name, _ = n.split(".")
        if (base / "back2" / n).read_bytes() != inputs[name]:
            chunked_bad.append(n)
    record("C", f"{len(names)} streams from the reference's flush/process interface read by Guion", not chunked_bad, str(chunked_bad[:3]))
    return base, plan, inputs, sizes


def run_with_memory(command, **kw):
    flag = "-l" if sys.platform == "darwin" else "-v"
    done = subprocess.run(["/usr/bin/time", flag, *command], capture_output=True, text=True, **kw)
    if sys.platform == "darwin":
        match = re.search(r"(\d+)\s+maximum resident set size", done.stderr)
        peak = int(match.group(1)) if match else 0
    else:
        match = re.search(r"Maximum resident set size \(kbytes\): (\d+)", done.stderr)
        peak = int(match.group(1)) * 1024 if match else 0
    return done, peak


def section_d(guion, work, mutations):
    base = work / "d"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    rng = random.Random(2026)
    sample_text = text_bytes(rng, 9000)
    sample_bin = rng.randbytes(1500) + bytes(range(256)) * 4 + sample_text[:2000]
    streams = {
        "ref-q5-text": brotli.compress(sample_text, quality=5, lgwin=18),
        "ref-q11-text": brotli.compress(sample_text, quality=11, lgwin=22),
        "ref-q9-binary": brotli.compress(sample_bin, quality=9, lgwin=16),
        "fixture-10x10y": (FIXTURES / "10x10y.compressed").read_bytes(),
        "fixture-alice29": (FIXTURES / "alice29.txt.compressed").read_bytes(),
        "fixture-compressed_repeated": (FIXTURES / "compressed_repeated.compressed").read_bytes(),
    }
    cases = []  # (label, blob, ceiling)

    def add(label, blob, ceiling=64 << 20):
        cases.append((label, blob, ceiling))

    for label, stream in streams.items():
        add(f"{label}/whole", stream)
        step = 1 if len(stream) <= 3000 else max(1, len(stream) // 300)
        for cut in range(0, len(stream), step):
            add(f"{label}/cut{cut}", stream[:cut])
        random_state = random.Random(hashlib.sha256(label.encode()).digest())
        for _ in range(mutations // len(streams) + (1 if list(streams).index(label) < mutations % len(streams) else 0)):
            blob = bytearray(stream)
            how = random_state.randrange(5)
            if how == 0:
                blob[random_state.randrange(len(blob))] ^= 1 << random_state.randrange(8)
            elif how == 1:
                blob[random_state.randrange(len(blob))] = random_state.randrange(256)
            elif how == 2:
                at = random_state.randrange(len(blob))
                del blob[at:at + 1 + random_state.randrange(4)]
            elif how == 3:
                at = random_state.randrange(len(blob))
                blob[at:at] = random_state.randbytes(1 + random_state.randrange(4))
            else:
                for _ in range(1 + random_state.randrange(4)):
                    blob[random_state.randrange(len(blob))] ^= 1 << random_state.randrange(8)
            add(f"{label}/mutation", bytes(blob))
    # Named cases, one for each code and each rule.
    good = streams["ref-q5-text"]
    add("named/good", good)
    add("named/empty", b"")
    add("named/not brotli", b"this is not brotli data at all, just text")
    add("named/trailing byte", good + b"x")
    add("named/trailing stream", good + good)
    add("named/over the ceiling", good, 5000)
    add("named/exactly at the ceiling", good, len(sample_text))
    add("named/bomb", brotli.compress(bytes(300 << 20), quality=1, lgwin=24), 64 << 20)
    # A blob of every length, for the offsets file.
    packed = bytearray()
    index = []
    for label, blob, ceiling in cases:
        index.append(f"{len(packed)}:{len(blob)}:{ceiling}")
        packed += blob
    (base / "cases.bin").write_bytes(bytes(packed))
    (base / "index.txt").write_text("\n".join(index))
    g = Guion(guion.binary, base)
    (base / "main.gu").write_text(HEAD + (
        "fn main() -> Int:\n"
        '    let blob = unwrap(read_bytes("cases.bin"))\n'
        '    let lines = text_split(unwrap(read_text("index.txt")), "\\n")\n'
        "    for line in lines:\n"
        '        let parts = text_split(line, ":")\n'
        "        let start = unwrap(text_parse_int(parts[0]))\n"
        "        let size = unwrap(text_parse_int(parts[1]))\n"
        "        let piece = bytes_slice(blob, start, start + size)\n"
        "        match brotli_decompress(piece, unwrap(text_parse_int(parts[2]))):\n"
        "            Ok(plain):\n"
        '                print("ok " + int_to_text(len(plain)) + " " + hex_encode(crypto_sha256(plain)))\n'
        "            Err(problem):\n"
        "                print(problem.code)\n"
        "    return 0\n"))
    (base / "guion.toml").write_text(
        "[runtime]\nmax_file_bytes = 2000000000\nallocation_limit_bytes = 4000000000\n"
        "decompress_limit_bytes = 4000000000\ninstruction_limit = 100000000000\n")
    started = time.perf_counter()
    done, peak = run_with_memory([guion.binary, "run", "--file-root", str(base), "main.gu"], cwd=base, timeout=7200)
    seconds = time.perf_counter() - started
    if done.returncode != 0:
        record("D", "the cases run", False, done.stdout[-300:] + done.stderr[-300:])
        return
    lines = done.stdout.strip().splitlines()
    record("D", f"{len(cases)} cases answered ({seconds:.0f}s)", len(lines) == len(cases), f"{len(lines)} lines")
    codes = {}
    disagree, truncated_wrong, accepted_wrong, trailing_ok = [], [], [], 0
    for (label, blob, ceiling), line in zip(cases, lines):
        reference_ok, expected = True, None
        try:
            expected = brotli.decompress(blob)
        except brotli.error:
            reference_ok = False
        if len(expected or b"") > ceiling and reference_ok:
            reference_ok = None  # the ceiling decides, not the stream
        code = line.split()[0]
        codes[code] = codes.get(code, 0) + 1
        if reference_ok is None:
            if code != "E_COMPRESS_LIMIT":
                disagree.append((label, line[:60]))
        elif reference_ok:
            if code == "ok":
                if line.split()[2] != hashlib.sha256(expected).hexdigest():
                    disagree.append((label, "bytes differ"))
            elif code == "E_COMPRESS_TRAILING_DATA":
                trailing_ok += 1  # the reference binding ignores bytes after the stream
            else:
                disagree.append((label, line[:60]))
        else:
            if code == "ok":
                accepted_wrong.append(label)
            elif "/cut" in label and code != "E_COMPRESS_TRUNCATED":
                truncated_wrong.append((label, code))
    record("D", "every case agrees with the reference decoder (same bytes, or both refuse)", not disagree, str(disagree[:4]))
    record("D", "nothing the reference refuses is accepted", not accepted_wrong, str(accepted_wrong[:4]))
    record("D", "every truncation is E_COMPRESS_TRUNCATED", not truncated_wrong, str(truncated_wrong[:4]))
    wanted = {"E_COMPRESS_LIMIT", "E_COMPRESS_TRUNCATED", "E_COMPRESS_CORRUPT", "E_COMPRESS_TRAILING_DATA"}
    record("D", "every decoding error code was produced", wanted <= set(codes), json.dumps(codes))
    # E_COMPRESS_ARGUMENT (a negative ceiling, a quality or window out of range).
    out, _ = g.run(program(
        '    let data = bytes_from_text("hello")\n'
        "    let packed = brotli_compress(data)\n"
        "    match brotli_decompress(packed, -1):\n"
        "        Ok(plain):\n"
        '            print("ok")\n'
        "        Err(problem):\n"
        "            print(problem.code)\n"
        "    match brotli_compress_level(data, 12, 22):\n"
        "        Ok(plain):\n"
        '            print("ok")\n'
        "        Err(problem):\n"
        "            print(problem.code)\n"
        "    match brotli_compress_level(data, 5, 31):\n"
        "        Ok(plain):\n"
        '            print("ok")\n'
        "        Err(problem):\n"
        "            print(problem.code)\n"
        "    match brotli_decompress_window(packed, 100, 9):\n"
        "        Ok(plain):\n"
        '            print("ok")\n'
        "        Err(problem):\n"
        "            print(problem.code)\n"))
    record("D", "E_COMPRESS_ARGUMENT: negative ceiling, quality 12, window 31, limit window 9",
           out.split() == ["E_COMPRESS_ARGUMENT"] * 4, out.replace("\n", " "))
    record("D", f"resident memory over all cases stays under 256 MiB (peak {peak / 1e6:.0f} MB)", 0 < peak < (256 << 20))
    record("D", "the 300 MB bomb stops at its ceiling", codes.get("E_COMPRESS_LIMIT", 0) >= 2, f"{codes.get('E_COMPRESS_LIMIT', 0)} limit answers")
    if not os.environ.get("BROTLI_SKIP_CARGO"):
        done = subprocess.run(["cargo", "test", "-q", "-p", "guion-vm-core", "--test", "brotli_decode", "a_failing_reader"],
                              cwd=ROOT, capture_output=True, text=True)
        record("D", "E_COMPRESS_IO: a reader that fails mid-stream (unit test), error kept", done.returncode == 0, done.stdout[-200:] + done.stderr[-200:])
    named = {label: line.split()[0] for (label, _, _), line in zip(cases, lines) if label.startswith("named/")}
    record("D", "bytes after a complete stream are E_COMPRESS_TRAILING_DATA (one byte, a whole second stream)",
           named.get("named/trailing byte") == "E_COMPRESS_TRAILING_DATA" and named.get("named/trailing stream") == "E_COMPRESS_TRAILING_DATA",
           f"{named.get('named/trailing byte')}, {named.get('named/trailing stream')}; the reference binding ignores them in {trailing_ok} cases")
    record("D", "the ceiling: over is E_COMPRESS_LIMIT, exactly at is ok",
           named.get("named/over the ceiling") == "E_COMPRESS_LIMIT" and named.get("named/exactly at the ceiling") == "ok", str(named))


def section_e(guion, work, base, plan, skip_cargo):
    sample = [(n, s) for n, s in plan if len(s) == 12][::13][:25]
    (base / "again").mkdir(exist_ok=True)
    (base / "names2.txt").write_text("\n".join(f"{n}:0.18,1.20,2.22,4.22,5.22,9.22,10.22,11.22" for n, _ in sample))
    g = Guion(guion.binary, base)
    text = program(
        '    let lines = text_split(unwrap(read_text("names2.txt")), "\\n")\n'
        "    for line in lines:\n"
        '        let parts = text_split(line, ":")\n'
        '        let data = unwrap(read_bytes("in/" + parts[0]))\n'
        '        for setting in text_split(parts[1], ","):\n'
        '            let pair = text_split(setting, ".")\n'
        "            let packed = unwrap(brotli_compress_level(data, unwrap(text_parse_int(pair[0])), unwrap(text_parse_int(pair[1]))))\n"
        '            let done = unwrap(write_bytes("again/" + parts[0] + "." + setting, packed))\n')
    g.run(text)
    first = {p.name: p.read_bytes() for p in (base / "again").iterdir()}
    g.run(text)
    second = {p.name: p.read_bytes() for p in (base / "again").iterdir()}
    record("E", f"{len(first)} streams identical across two runs (native)", first == second and len(first) > 0)
    if skip_cargo:
        record("E", "browser VM and native runtime give the same bytes (vm-wasm tests)", False, "skipped with --skip-cargo")
        return
    done = subprocess.run(["cargo", "test", "-q", "-p", "guion-vm-wasm", "--test", "pure_ops", "brotli"],
                          cwd=ROOT, capture_output=True, text=True)
    passed = re.search(r"(\d+) passed", done.stdout)
    record("E", "browser VM and native runtime give the same bytes (vm-wasm pure_ops, brotli tests)",
           done.returncode == 0 and bool(passed) and int(passed.group(1)) >= 2, done.stdout[-200:] + done.stderr[-200:])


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


def section_f(guion, work):
    base = work / "f"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    rng = random.Random(77)
    page = text_bytes(rng, 300000)
    big = text_bytes(rng, 3_000_000)
    br = {"Content-Encoding": "br", "Content-Type": "text/plain; charset=utf-8"}
    Serve.routes = {
        "/small": (200, br, brotli.compress(b"hello", quality=5)),
        "/page": (200, br, brotli.compress(page, quality=11, lgwin=22)),
        "/big": (200, br, brotli.compress(big, quality=6, lgwin=22)),
        "/bomb": (200, br, brotli.compress(bytes(200 << 20), quality=1, lgwin=24)),
        "/corrupt": (200, br, b"\x0b\x02\x80\xff\xff"),
        "/garbage": (200, br, b"definitely not brotli"),
        "/cut": (200, br, brotli.compress(page, quality=5)[:-20]),
        "/plain": (200, {"Content-Type": "text/plain; charset=utf-8"}, b"no encoding"),
    }
    port = free_port()
    server = http.server.ThreadingHTTPServer(("127.0.0.1", port), Serve)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    cases = ["small", "page", "big", "bomb", "corrupt", "garbage", "cut", "plain"]
    body = ""
    for name in cases:
        body += (
            f'    match http_request_bytes("GET", "http://127.0.0.1:{port}/{name}", {{}}, bytes_from_text(""), 30000):\n'
            "        Ok(reply):\n"
            f'            print("{name} " + int_to_text(reply.status) + " " + int_to_text(len(reply.body)) + " " + hex_encode(crypto_sha256(reply.body)))\n'
            "        Err(problem):\n"
            f'            print("{name} " + http_error_code(problem) + " " + http_error_message(problem))\n')
    source = ('import "std:fs"\nimport "std:text"\nimport "std:encoding"\nimport "std:crypto"\nimport "std:types"\n\n'
              "fn main() -> Int:\n" + body + "    return 0\n")
    g = Guion(guion.binary, base)
    out, _ = g.run(source, extra=["--allow-http-host", "127.0.0.1"])
    server.shutdown()
    got = {line.split()[0]: line for line in out.strip().splitlines()}

    def sha(data):
        return hashlib.sha256(data).hexdigest()
    record("F", "br body of 5 bytes", got["small"].split()[1:] == ["200", "5", sha(b"hello")], got["small"])
    record("F", "br body of 300 KB (quality 11)", got["page"].split()[1:] == ["200", str(len(page)), sha(page)], got["page"][:100])
    record("F", "br body of 3 MB (quality 6)", got["big"].split()[1:] == ["200", str(len(big)), sha(big)], got["big"][:100])
    record("F", "a 200 MB expansion stops at the response limit", got["bomb"].split()[1] == "R_HTTP_LIMIT", got["bomb"][:140])
    for name in ("corrupt", "garbage", "cut"):
        record("F", f"a {name} br body is R_HTTP_ENCODING and names brotli", got[name].split()[1] == "R_HTTP_ENCODING" and "brotli" in got[name].lower(), got[name][:140])
    record("F", "a body with no encoding is untouched", got["plain"].split()[1:] == ["200", "11", sha(b"no encoding")], got["plain"])


def section_h(guion, work, parquet_python, skip_verify):
    import pandas
    import pyarrow
    import pyarrow.parquet as pq
    import duckdb
    base = work / "h"
    shutil.rmtree(base, ignore_errors=True)
    base.mkdir(parents=True)
    frames = ROOT / "packages" / "frames"
    # pyarrow writes BROTLI files at several qualities; Guion reads them and says what pyarrow reads.
    rng = random.Random(5)
    table = pyarrow.table({
        "id": list(range(20000)),
        "name": [f"user{rng.randrange(900)}" for _ in range(20000)],
        "score": [rng.random() * 100 for _ in range(20000)],
        "city": [rng.choice(["Paris", "Lima", "Oslo", "Kyoto", "Cairo"]) for _ in range(20000)],
    })
    written = []
    for level in (1, 4, 8, 11):
        path = base / f"arrow{level}.parquet"
        pq.write_table(table, path, compression="BROTLI", compression_level=level)
        written.append((level, path))
    project = base
    (project / "src").mkdir(parents=True)
    (project / "guion.toml").write_text('[project]\nname = "brotli-parquet"\nversion = "0.1.0"\nentry = "src/main.gu"\n')
    lines = ['import "pkg:frames/src/lib.gu"', "", "fn main() -> Unit:"]
    for level, path in written:
        lines.append(f'    let r{level} = unwrap(frame_read_parquet("{path.name}"))')
        lines.append(f'    let w{level} = unwrap(frame_write_parquet_with(r{level}, "guion{level}.parquet", "brotli"))')
        lines.append(f'    let c{level} = unwrap(frame_write_csv(r{level}, "guion{level}.csv"))')
    (project / "src" / "main.gu").write_text("\n".join(lines) + "\n")

    def run(*args):
        return subprocess.run([guion.binary, *args], cwd=project, capture_output=True, text=True)
    added = run("add", "frames", "--path", str(frames), "--approve-capabilities")
    if added.returncode != 0:
        record("H", "frames package added", False, added.stdout[-200:] + added.stderr[-200:])
        return
    ran = run("run", "src/main.gu")
    if ran.returncode != 0:
        record("H", "Guion reads pyarrow's BROTLI files and writes its own", False, ran.stdout[-300:] + ran.stderr[-300:])
        return
    expected = table.to_pandas()
    for level, path in written:
        mine = base / f"guion{level}.parquet"
        meta = pq.ParquetFile(mine).metadata
        codecs = {meta.row_group(g).column(c).compression for g in range(meta.num_row_groups) for c in range(meta.num_columns)}
        arrow_read = pq.read_table(mine).to_pandas()
        pandas_read = pandas.read_parquet(mine)
        duck_read = duckdb.connect().execute(f"select * from read_parquet('{mine}') order by id").fetchdf()
        ok_arrow = arrow_read.equals(expected)
        ok_pandas = pandas_read.equals(expected)
        ok_duck = duck_read.reset_index(drop=True).equals(expected.reset_index(drop=True))
        record("H", f"file made from pyarrow q{level}: Guion's BROTLI output read by pyarrow, pandas and DuckDB identically",
               codecs == {"BROTLI"} and ok_arrow and ok_pandas and ok_duck,
               f"codecs {codecs} arrow {ok_arrow} pandas {ok_pandas} duckdb {ok_duck}")
        csv = (base / f"guion{level}.csv").read_text().splitlines()
        record("H", f"pyarrow q{level} BROTLI file read by Guion has {len(expected)} rows", len(csv) == len(expected) + 1, f"{len(csv) - 1} rows")
    own = (base / "guion4.parquet").stat().st_size
    ref = {level: path.stat().st_size for level, path in written}
    record("H", "size of Guion's quality 4 file next to pyarrow's BROTLI files", True,
           f"Guion q4 {own} bytes; pyarrow q1 {ref[1]}, q4 {ref[4]}, q8 {ref[8]}, q11 {ref[11]}")
    if skip_verify:
        return
    verify = ROOT / "evaluation" / "development" / "frames" / "verify_parquet.py"
    done = subprocess.run([parquet_python, str(verify), "--guion", guion.binary, "--work", str(work / "pq"),
                           "--report", str(work / "parquet-verification.md")],
                          capture_output=True, text=True, timeout=3600)
    tail = done.stdout.strip().splitlines()[-1] if done.stdout.strip() else done.stderr[-300:]
    match = re.search(r"(\d+) of (\d+) checks pass", tail)
    record("H", "verify_parquet.py (brotli among its codecs)", bool(match) and match.group(1) == match.group(2), tail)


def section_g(guion, work, curl):
    base = work / "g"
    shutil.rmtree(base, ignore_errors=True)
    (base / "public").mkdir(parents=True)
    rng = random.Random(9)
    page = "".join(f"line {n}: the quick brown fox jumps over the lazy dog\n" for n in range(1500)).encode()
    (base / "public" / "page.txt").write_bytes(page)
    (base / "public" / "app.css").write_bytes(text_bytes(rng, 40000))
    (base / "public" / "app.css.br").write_bytes(brotli.compress((base / "public" / "app.css").read_bytes(), quality=11))
    (base / "public" / "app.css.gz").write_bytes(gzip.compress((base / "public" / "app.css").read_bytes()))
    (base / "public" / "only.css.br").write_bytes(b"orphan")
    (base / "public" / "logo.png").write_bytes(rng.randbytes(5000))
    project = base
    (project / "src").mkdir(parents=True)
    (project / "guion.toml").write_text('[project]\nname = "brotli-web"\nversion = "0.1.0"\nentry = "src/main.gu"\n')
    port = free_port()
    (project / "src" / "main.gu").write_text(f'''import "pkg:web/src/lib.gu"
import "std:process"
import "std:types"
import "std:compress"

fn page_bytes() -> Bytes:
    var parts: List[Bytes] = []
    var n = 0
    while n < 1500:
        set parts = list_push(parts, bytes_from_text("line " + int_to_text(n) + ": the quick brown fox jumps over the lazy dog\\n"))
        set n = n + 1
    return bytes_join(parts)

fn typed(request: Request) -> Result[Response, HttpFailure]:
    let reply = response_bytes(200, page_bytes())
    return response_add_header(reply, "Content-Type", "text/plain; charset=utf-8")

fn json_page(request: Request) -> Result[Response, HttpFailure]:
    let reply = response_bytes(200, page_bytes())
    return response_add_header(reply, "Content-Type", "application/json")

fn tiny(request: Request) -> Result[Response, HttpFailure]:
    return Ok(response_text(200, "short"))

fn already(request: Request) -> Result[Response, HttpFailure]:
    let reply = response_bytes(200, page_bytes())
    let typed = response_add_header(reply, "Content-Type", "text/plain")?
    return response_add_header(typed, "Content-Encoding", "identity")

fn partial(request: Request) -> Result[Response, HttpFailure]:
    return Ok(Response(206, [Header("Content-Type", "text/plain")], body_bytes(page_bytes())))

fn picture(request: Request) -> Result[Response, HttpFailure]:
    let reply = response_bytes(200, page_bytes())
    return response_add_header(reply, "Content-Type", "image/png")

fn main() -> Int:
    let signals = process_signal_poll()
    let table = unwrap(router([route("GET", "/typed", typed), route("GET", "/json", json_page), route("GET", "/tiny", tiny), route("GET", "/packed", already), route("GET", "/partial", partial), route("GET", "/picture", picture)]))
    let site = app_with(table, [compression(), static_files_precompressed("/assets", "public")])
    match serve_for("127.0.0.1", {port}, site, 4, 60000):
        Ok(done):
            return 0
        Err(failure):
            print(failure.code)
            return 1
''')

    def run(*args):
        return subprocess.run([guion.binary, *args], cwd=project, capture_output=True, text=True)
    added = run("add", "web", "--path", str(ROOT / "packages" / "web"), "--approve-capabilities")
    if added.returncode != 0:
        record("G", "web package added", False, added.stdout[-200:] + added.stderr[-200:])
        return
    server = subprocess.Popen([guion.binary, "run", "--allow-bind", f"127.0.0.1:{port}", "--file-root", str(base), "src/main.gu"],
                              cwd=project, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True)
    try:
        for _ in range(100):
            time.sleep(0.2)
            try:
                socket.create_connection(("127.0.0.1", port), timeout=0.5).close()
                break
            except OSError:
                if server.poll() is not None:
                    raise RuntimeError("server exited: " + (server.stderr.read() if server.stderr else ""))
        url = f"http://127.0.0.1:{port}"

        def fetch(path, encoding=None, method="GET", headers=()):
            command = [curl, "-s", "-D", "-", "-o", str(base / "body.bin"), "-X", method]
            if encoding and encoding.startswith("curl:"):
                command += ["--compressed", "-H", f"Accept-Encoding: {encoding[5:]}"]
            elif encoding:
                command += ["-H", f"Accept-Encoding: {encoding}"]
            for h in headers:
                command += ["-H", h]
            if method == "HEAD":
                command = [curl, "-s", "-I", "-D", "-", "-o", "/dev/null", *(["-H", f"Accept-Encoding: {encoding}"] if encoding else [])]
            done = subprocess.run([*command, url + path], capture_output=True)
            head = done.stdout.decode("latin-1")
            status = int(re.match(r"HTTP/1\.1 (\d+)", head).group(1))
            fields = {}
            for line in head.splitlines()[1:]:
                if ":" in line:
                    key, value = line.split(":", 1)
                    fields.setdefault(key.strip().lower(), value.strip())
            body = (base / "body.bin").read_bytes() if method == "GET" and (base / "body.bin").exists() else b""
            return status, fields, body

        decoders = {"br": brotli.decompress, "zstd": lambda d: zstandard.ZstdDecompressor().decompressobj().decompress(d), "gzip": gzip.decompress}
        for coding in ("br", "zstd", "gzip"):
            status, fields, body = fetch("/typed", coding)
            record("G", f"Accept-Encoding: {coding}: Content-Encoding, Vary, decoded body", status == 200
                   and fields.get("content-encoding") == coding and fields.get("vary") == "Accept-Encoding"
                   and "content-length" in fields and int(fields["content-length"]) == len(body)
                   and decoders[coding](body) == page and len(body) < len(page), f"{status} {fields.get('content-encoding')} {len(body)} of {len(page)}")
            status, fields, body = fetch("/typed", "curl:" + coding)
            record("G", f"curl --compressed (Accept-Encoding: {coding}) decodes the answer itself",
                   status == 200 and fields.get("content-encoding") == coding and body == page,
                   f"{status} {fields.get('content-encoding')} {len(body)}")
        status, fields, body = fetch("/typed", "br;q=0.4, gzip;q=0.9, zstd;q=0.9")
        record("G", "q-values: zstd and gzip tie at 0.9, zstd wins; br at 0.4 loses", fields.get("content-encoding") == "zstd", str(fields.get("content-encoding")))
        status, fields, body = fetch("/typed", "br;q=0, zstd;q=0, gzip")
        record("G", "q=0 refuses a coding", fields.get("content-encoding") == "gzip", str(fields.get("content-encoding")))
        status, fields, body = fetch("/typed", "*")
        record("G", "* accepts every coding (br is chosen)", fields.get("content-encoding") == "br", str(fields.get("content-encoding")))
        status, fields, body = fetch("/typed", "identity")
        record("G", "identity only: body untouched, Vary still set", "content-encoding" not in fields and body == page and fields.get("vary") == "Accept-Encoding", str(fields))
        status, fields, body = fetch("/typed")
        record("G", "no Accept-Encoding: body untouched", "content-encoding" not in fields and body == page)
        status, fields, body = fetch("/json", "br")
        record("G", "application/json is compressed", fields.get("content-encoding") == "br" and brotli.decompress(body) == page)
        status, fields, body = fetch("/tiny", "br")
        record("G", "a body under 1024 bytes is not compressed", "content-encoding" not in fields and body == b"short")
        status, fields, body = fetch("/picture", "br")
        record("G", "image/png is not compressed", "content-encoding" not in fields and body == page)
        status, fields, body = fetch("/packed", "br")
        record("G", "a response that already has Content-Encoding passes through", fields.get("content-encoding") == "identity" and body == page)
        status, fields, body = fetch("/partial", "br")
        record("G", "a 206 response passes through", status == 206 and "content-encoding" not in fields and body == page)
        status, fields, body = fetch("/assets/app.css", "br", method="HEAD")
        record("G", "HEAD of a precompressed file: Content-Encoding br, the sibling's length, no body",
               status == 200 and fields.get("content-encoding") == "br"
               and int(fields.get("content-length", -1)) == (base / "public" / "app.css.br").stat().st_size,
               f"{status} {fields.get('content-encoding')} {fields.get('content-length')}")
        css = (base / "public" / "app.css").read_bytes()
        status, fields, body = fetch("/assets/app.css", "br")
        record("G", "precompressed .br sibling served with the plain Content-Type", status == 200 and fields.get("content-encoding") == "br"
               and fields.get("content-type", "").startswith("text/css") and body == (base / "public" / "app.css.br").read_bytes()
               and brotli.decompress(body) == css and fields.get("vary") == "Accept-Encoding", f"{status} {fields}")
        status, fields, body = fetch("/assets/app.css", "zstd, gzip")
        record("G", "no .zst sibling, so the .gz sibling is served", fields.get("content-encoding") == "gzip" and gzip.decompress(body) == css, str(fields.get("content-encoding")))
        status, fields, body = fetch("/assets/app.css")
        record("G", "no Accept-Encoding gets the plain file", "content-encoding" not in fields and body == css)
        status, fields, body = fetch("/assets/only.css", "br")
        record("G", "a sibling without its plain file is a 404", status == 404, str(status))
        status, fields, body = fetch("/assets/app.css", "br", headers=["Range: bytes=0-9"])
        record("G", "a Range request is answered from the plain file", status == 206 and body == css[:10] and "content-encoding" not in fields, f"{status} {len(body)}")
        status, fields, body = fetch("/assets/logo.png", "br")
        record("G", "a file with no sibling and a compressed type is untouched", status == 200 and "content-encoding" not in fields)
    finally:
        server.send_signal(signal.SIGTERM)
        try:
            server.wait(timeout=10)
        except subprocess.TimeoutExpired:
            server.kill()


def versions(guion):
    out = subprocess.run([guion, "--version"], capture_output=True, text=True).stdout.strip()
    return {"guion": out, "brotli": getattr(brotli, "__version__", ""), "zstandard": zstandard.__version__,
            "python": platform.python_version(), "load_average": os.getloadavg(), "os": platform.platform()}


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--guion", default=str(ROOT / "target" / "release" / "guion"))
    parser.add_argument("--work", default="/tmp/brotli-verify")
    parser.add_argument("--report", default=None)
    parser.add_argument("--parquet-python", default=sys.executable)
    parser.add_argument("--curl", default="/opt/homebrew/opt/curl/bin/curl")
    parser.add_argument("--inputs", type=int, default=1000)
    parser.add_argument("--mutations", type=int, default=5000)
    parser.add_argument("--skip-cargo", action="store_true")
    parser.add_argument("--skip-parquet-verify", action="store_true")
    parser.add_argument("--only", default="ABCDEFGH")
    args = parser.parse_args()
    if args.skip_cargo:
        os.environ["BROTLI_SKIP_CARGO"] = "1"
    work = pathlib.Path(args.work)
    work.mkdir(parents=True, exist_ok=True)
    guion = Guion(args.guion, work)
    base = plan = inputs = sizes = None
    if "A" in args.only:
        section_a(guion, work)
    if "B" in args.only or "C" in args.only or "E" in args.only:
        base, plan, inputs, sizes = section_bc(guion, work, args.inputs)
    if "D" in args.only:
        section_d(guion, work, args.mutations)
    if "E" in args.only:
        section_e(guion, work, base, plan, args.skip_cargo)
    if "F" in args.only:
        section_f(guion, work)
    if "G" in args.only:
        section_g(guion, work, args.curl)
    if "H" in args.only:
        section_h(guion, work, args.parquet_python, args.skip_parquet_verify)
    failed = [r for r in results if not r[2]]
    print(f"\n{len(results) - len(failed)} of {len(results)} checks pass")
    report = pathlib.Path(args.report) if args.report else work / "brotli-verification.md"
    info = versions(args.guion)
    lines = ["# Brotli verification", "",
             f"reference: python `brotli` {info['brotli']} (google/brotli v1.2.1); `{args.guion}` ({info['guion']}); "
             f"load average at the end {', '.join(f'{x:.2f}' for x in info['load_average'])}", "",
             "| | check | result | detail |", "|---|---|---|---|"]
    for section, name, ok, detail in results:
        lines.append(f"| {section} | {name} | {'pass' if ok else 'FAIL'} | {detail[:160].replace('|', '/')} |")
    report.write_text("\n".join(lines) + "\n")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
