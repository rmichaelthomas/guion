#!/usr/bin/env python3
"""Cross-checks Guion's own bzip2 and xz/lzma against Python's `bz2` and `lzma` (libbz2 1.0.8,
liblzma 5.x), the `bzip2` and `xz` tools, GNU tar, bsdtar and Python's `zipfile` and `tarfile`.

    python3 verify_bzip2_xz.py [--report FILE] [--work DIR] [--inputs 1000] [--mutations 5000]
                               [--only ABCDEF] [--skip-cargo]

Builds `cargo build --release -p guion-vm-core --example codec_cli` (codec_cli reads stdin and
writes stdout, one codec call per run) and the release `guion` binary for the archive section.
Work files stay in the work directory and are deleted after each section.

  A  reference output (bz2 and lzma at every level and preset, bzip2 and xz tools, xz with each
     BCJ filter and delta) decodes through Guion to the input, for 1,000 seeded inputs
  B  Guion's output at every level, preset, filter and check decodes through the references
  C  official files: xz tests/files (vendored, 0BSD) good and bad, bzip2 sample files
  D  fuzzing: every truncation, 5,000 seeded mutations per format, no panic, memory bounded
  E  determinism, natively and in the browser VM (the vm-wasm test)
  F  archives: zip bzip2 and lzma entries both ways with Python zipfile and bsdtar, .tar.bz2 and
     .tar.xz with GNU tar, bsdtar and tarfile
"""

import argparse
import bz2
import hashlib
import lzma
import os
import pathlib
import random
import re
import shutil
import subprocess
import sys
import tarfile
import time
import zipfile

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[2]
FILES = HERE / "xz_test_files"
GO_BZIP2 = pathlib.Path("/opt/homebrew/Cellar/go/1.27.3/libexec/src/compress/bzip2/testdata")
GTAR = "/opt/homebrew/bin/gtar"
results = []
CODEC = None
GUION = None


def record(section, name, ok, detail=""):
    results.append((section, name, bool(ok), detail))
    print(f"{section} {name:<72} {'pass' if ok else 'FAIL'} {'' if ok else detail[:160]}", flush=True)


def codec(args, data, timeout=600):
    done = subprocess.run([str(CODEC), *map(str, args)], input=data, capture_output=True, timeout=timeout)
    err = done.stderr.decode(errors="replace").strip().splitlines()
    code = next((line for line in reversed(err) if line.startswith("E_")), "")
    return done.returncode, done.stdout, code


def ok_decode(args, data, want):
    rc, out, code = codec(args, data)
    return rc == 0 and out == want, f"rc={rc} {code}"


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
    rng = random.Random(0xB21F_0000 + index)
    kind = index % 10
    size = [0, 1, rng.randrange(40), rng.randrange(2000), rng.randrange(20000), 900_000 // 4 + rng.randrange(7)
            if index % 50 == 5 else rng.randrange(5000),
            (300 << 10) + rng.randrange(100000) if index % 100 == 6 else rng.randrange(70000),
            rng.randrange(9000), rng.randrange(300), rng.randrange(30000)][kind]
    shape = index % 8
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
    if shape == 6:  # machine-code-like: call/jump opcodes with small displacements
        out = bytearray()
        while len(out) < size:
            out += bytes([rng.choice([0xE8, 0xE9, 0x8B, 0x89, 0x0F]), *rng.randbytes(2), rng.choice([0, 0xFF])])
        return bytes(out[:size])
    return bytes(((n * n) % 253) for n in range(size))  # periodic with long runs


PY_FILTERS = {
    "x86": lzma.FILTER_X86, "powerpc": lzma.FILTER_POWERPC, "ia64": lzma.FILTER_IA64,
    "arm": lzma.FILTER_ARM, "armthumb": lzma.FILTER_ARMTHUMB, "sparc": lzma.FILTER_SPARC,
}
ALL_BCJ = ["x86", "powerpc", "ia64", "arm", "armthumb", "sparc", "arm64", "riscv"]
CHECKS = {"none": lzma.CHECK_NONE, "crc32": lzma.CHECK_CRC32, "crc64": lzma.CHECK_CRC64, "sha256": lzma.CHECK_SHA256}


def run_a(n):
    s = "A"
    bad = {"bz2": 0, "lzma": 0, "xzcli": 0, "bzcli": 0, "bcj": 0, "alone": 0, "raw": 0}
    first = {}
    for i in range(n):
        data = make_input(i)
        level = 1 + i % 9
        packed = bz2.compress(data, level)
        good, why = ok_decode(["bz-dec"], packed, data)
        if not good:
            bad["bz2"] += 1
            first.setdefault("bz2", (i, why))
        if i % 10 == 0:  # the bzip2 tool
            packed = subprocess.run(["bzip2", f"-{level}", "-c"], input=data, capture_output=True).stdout
            good, why = ok_decode(["bz-dec"], packed, data)
            if not good:
                bad["bzcli"] += 1
                first.setdefault("bzcli", (i, why))
        preset = i % 10
        extreme = i % 3 == 0
        check = list(CHECKS)[i % 4]
        flags = preset | (lzma.PRESET_EXTREME if extreme else 0)
        packed = lzma.compress(data, format=lzma.FORMAT_XZ, check=CHECKS[check], preset=flags)
        good, why = ok_decode(["xz-dec"], packed, data)
        if not good:
            bad["lzma"] += 1
            first.setdefault("lzma", (i, why))
        if i % 10 == 1:
            args = ["xz", f"-{preset}" + ("e" if extreme else ""), "-c", f"--check={check}"]
            packed = subprocess.run(args, input=data, capture_output=True).stdout
            good, why = ok_decode(["xz-dec"], packed, data)
            if not good:
                bad["xzcli"] += 1
                first.setdefault("xzcli", (i, why))
        if i % 5 == 2:  # a BCJ or delta filter in front, as Python builds it
            name = list(PY_FILTERS)[i % 6]
            chain = [{"id": PY_FILTERS[name], "start_offset": 0} if False else {"id": PY_FILTERS[name]},
                     {"id": lzma.FILTER_LZMA2, "preset": preset}]
            if i % 2:
                chain = [{"id": lzma.FILTER_DELTA, "dist": 1 + i % 8}, {"id": lzma.FILTER_LZMA2, "preset": preset}]
            packed = lzma.compress(data, format=lzma.FORMAT_XZ, filters=chain)
            good, why = ok_decode(["xz-dec"], packed, data)
            if not good:
                bad["bcj"] += 1
                first.setdefault("bcj", (i, why))
        if i % 10 == 3:  # arm64 and riscv through the xz tool
            name = ["arm64", "riscv"][i // 10 % 2]
            packed = subprocess.run(["xz", f"--{name}", "--lzma2=preset=3", "-c"], input=data, capture_output=True).stdout
            good, why = ok_decode(["xz-dec"], packed, data)
            if not good:
                bad["bcj"] += 1
                first.setdefault("bcj", (i, why))
        if i % 10 == 4:
            packed = lzma.compress(data, format=lzma.FORMAT_ALONE, preset=preset)
            good, why = ok_decode(["alone-dec"], packed, data)
            if not good:
                bad["alone"] += 1
                first.setdefault("alone", (i, why))
        if i % 10 == 5:
            chain = [{"id": lzma.FILTER_LZMA2, "preset": preset}]
            packed = lzma.compress(data, format=lzma.FORMAT_RAW, filters=chain)
            good, why = ok_decode(["raw-dec", f"lzma2:preset={preset}"], packed, data)
            if not good:
                bad["raw"] += 1
                first.setdefault("raw", (i, why))
    for name, count in bad.items():
        record(s, f"reference {name} output decodes through Guion ({n} inputs)", count == 0, str(first.get(name)))


def run_b(n):
    s = "B"
    sample = [make_input(i) for i in range(0, n, max(1, n // 100))]
    big = open(os.environ.get("BZXZ_CORPUS", "/dev/null"), "rb").read(3_000_000) if os.environ.get("BZXZ_CORPUS") else b""
    if big:
        sample.append(big)
    for level in range(1, 10):
        bad = 0
        for data in sample:
            rc, packed, code = codec(["bz-enc", level], data)
            ref = bz2.decompress(packed) if rc == 0 else None
            bad += ref != data
            if level in (1, 9):
                tool = subprocess.run(["bzip2", "-dc"], input=packed, capture_output=True)
                bad += tool.stdout != data
        record(s, f"bzip2 level {level} output decodes through bz2 (and bzip2 at 1, 9)", bad == 0, f"{bad} bad")
    for preset in [f"{p}{e}" for p in range(10) for e in ("", "e")]:
        bad = 0
        for index, data in enumerate(sample):
            check = list(CHECKS)[index % 4]
            rc, packed, code = codec(["xz-enc", preset, check], data)
            try:
                bad += lzma.decompress(packed) != data
            except lzma.LZMAError:
                bad += 1
            if index % 10 == 0:
                bad += subprocess.run(["xz", "-dc"], input=packed, capture_output=True).stdout != data
        record(s, f"xz preset {preset} output decodes through lzma and xz (all checks)", bad == 0, f"{bad} bad")
    for name in ALL_BCJ + ["delta:dist=1", "delta:dist=7", "delta:dist=256"]:
        bad = 0
        for index, data in enumerate(sample[:40]):
            filt = f"{name},lzma2:preset=2" if not name.startswith("delta") else f"{name},lzma2:preset=2"
            rc, packed, code = codec(["xz-filters", filt, "crc32"], data)
            ref = subprocess.run(["xz", "-dc"], input=packed, capture_output=True)
            bad += ref.stdout != data
            if name in PY_FILTERS:
                try:
                    bad += lzma.decompress(packed) != data
                except lzma.LZMAError:
                    bad += 1
        record(s, f"xz with filter {name} decodes through the xz tool (and lzma)", bad == 0, f"{bad} bad")
    bad = 0
    for index, data in enumerate(sample):
        rc, packed, code = codec(["alone-enc", f"{index % 10}"], data)
        try:
            bad += lzma.decompress(packed, format=lzma.FORMAT_ALONE) != data
        except lzma.LZMAError:
            bad += 1
        rc, packed, code = codec(["raw-enc", "lzma2:preset=3"], data)
        try:
            bad += lzma.decompress(packed, format=lzma.FORMAT_RAW, filters=[{"id": lzma.FILTER_LZMA2, "preset": 3}]) != data
        except lzma.LZMAError:
            bad += 1
    record(s, "lzma_alone and raw LZMA2 output decodes through lzma", bad == 0, f"{bad} bad")
    bad = 0
    for index, data in enumerate(sample[:30]):
        rc, packed, code = codec(["xz-filters", "lzma2:preset=1:dict=65536:lc=1:lp=2:pb=1:mf=bt3:nice=40:mode=normal", "crc64"], data)
        bad += rc != 0 or lzma.decompress(packed) != data
    record(s, "xz with explicit lc, lp, pb, mf, nice and dict decodes through lzma", bad == 0, f"{bad} bad")


def bzip2_crc(data):
    crc = 0xFFFFFFFF
    for byte in data:
        crc ^= byte << 24
        for _ in range(8):
            crc = ((crc << 1) ^ 0x04C11DB7) & 0xFFFFFFFF if crc & 0x80000000 else (crc << 1) & 0xFFFFFFFF
    return crc ^ 0xFFFFFFFF


def rle1_encode(data):
    out = bytearray()
    i = 0
    while i < len(data):
        run = 1
        while i + run < len(data) and data[i + run] == data[i] and run < 255:
            run += 1
        if run >= 4:
            out += bytes([data[i]]) * 4 + bytes([run - 4])
        else:
            out += bytes([data[i]]) * run
        i += run
    return bytes(out)


def rle1_decode(data):
    out = bytearray()
    i = 0
    same = 0
    last = -1
    while i < len(data):
        b = data[i]
        i += 1
        if same == 4:
            out += bytes([last]) * b
            same = 0
            last = -1
            continue
        same = same + 1 if b == last else 1
        last = b
        out.append(b)
    return bytes(out)


def rand_numbers():
    text = (ROOT / "crates/vm-core/src/bzip2/rand_table.rs").read_text()
    numbers = [int(n) for n in re.findall(r"\b\d+\b", text.split("=", 1)[1])]
    return numbers[:512]


def randomised_block_check():
    table = rand_numbers()
    if len(table) != 512:
        return False, f"rand table has {len(table)} entries"
    failures = []
    for index, plain in enumerate([b"hello randomised world, " * 40 + b"x" * 300 + bytes(range(256)) * 3,
                                   (lambda r: bytes(r.randrange(4) for _ in range(5000)))(random.Random(5)),
                                   b"a" * 1000 + b"b" * 7 + b"abc" * 100 + b"z" * 70000 + bytes(range(256)) * 9]):
        stream = bz2.compress(plain, 9)
        rle = rle1_encode(plain)
        to_go, at, masked = 0, 0, bytearray()
        for byte in rle:
            if to_go == 0:
                to_go = table[at]
                at = (at + 1) % 512
            to_go -= 1
            masked.append(byte ^ (1 if to_go == 1 else 0))
        out = rle1_decode(bytes(masked))
        crc = bzip2_crc(out)
        bits = int.from_bytes(stream, "big")
        total = len(stream) * 8
        def get(pos, count):
            return (bits >> (total - pos - count)) & ((1 << count) - 1)
        def put(pos, count, value):
            nonlocal bits
            shift = total - pos - count
            bits = (bits & ~(((1 << count) - 1) << shift)) | (value << shift)
        if get(32, 48) != 0x314159265359 or get(80, 32) != bzip2_crc(plain) or get(112, 1) != 0:
            failures.append(f"case {index}: unexpected block header")
            continue
        end = next((pos for pos in range(total - 80, total - 80 - 8, -1) if get(pos, 48) == 0x177245385090), None)
        if end is None:
            failures.append(f"case {index}: no end-of-stream marker")
            continue
        put(80, 32, crc)
        put(112, 1, 1)
        put(end + 48, 32, crc)
        patched = bits.to_bytes(len(stream), "big")
        try:
            want = bz2.decompress(patched)
        except (OSError, ValueError) as error:
            failures.append(f"case {index}: libbz2 refused the built stream: {error}")
            continue
        rc, got, code = codec(["bz-dec"], patched)
        if rc != 0 or got != want or want != out:
            failures.append(f"case {index}: ours rc={rc} {code}, equal to libbz2: {got == want}")
        if want == plain:
            failures.append(f"case {index}: the randomised stream decoded to the unmasked plaintext")
    return not failures, "; ".join(failures)


def run_c():
    s = "C"
    good = bad = 0
    detail = []
    for path in sorted(FILES.glob("*.xz")) + sorted(FILES.glob("*.lzma")):
        data = path.read_bytes()
        name = path.name
        if path.suffix == ".lzma":
            mode = ["alone-dec"]
        else:
            mode = ["xz-dec"]
        rc, out, code = codec(mode, data)
        if name.startswith("good-"):
            want = None
            try:
                want = lzma.decompress(data, format=lzma.FORMAT_ALONE if path.suffix == ".lzma" else lzma.FORMAT_AUTO)
            except lzma.LZMAError:
                pass
            if not (rc == 0 and (want is None or out == want)):
                detail.append(f"{name}: rc={rc} {code}")
            else:
                good += 1
        elif name.startswith("bad-") or name.startswith("unsupported-"):
            if rc == 1 and code.startswith("E_COMPRESS_"):
                bad += 1
                if name.startswith("unsupported-") and code != "E_COMPRESS_UNSUPPORTED":
                    detail.append(f"{name}: {code} (expected E_COMPRESS_UNSUPPORTED)")
            else:
                detail.append(f"{name}: rc={rc} {code} (expected a typed error)")
    record(s, f"xz tests/files: {good} good decode, {bad} bad or unsupported give a typed error", not detail, "; ".join(detail[:6]))
    # bzip2 samples
    samples = []
    if GO_BZIP2.is_dir():
        samples += sorted(GO_BZIP2.glob("*.bz2"))
    detail = []
    count = 0
    for path in samples:
        data = path.read_bytes()
        rc, out, code = codec(["bz-dec"], data)
        try:
            want = bz2.decompress(data)
        except (OSError, ValueError):
            want = None
        if want is None:
            if rc != 1 or not code.startswith("E_COMPRESS_"):
                detail.append(f"{path.name}: rc={rc} {code}")
        elif rc != 0 or out != want:
            detail.append(f"{path.name}: rc={rc} {code}")
        count += 1
    record(s, f"bzip2 sample files (Go testdata, {count} files) agree with bz2", count > 0 and not detail, "; ".join(detail[:6]))
    # Randomised blocks (written by bzip2 0.9.0 and earlier; libbz2 still reads them). No public
    # test corpus with one was found, so one is built from a real libbz2 stream: the block's
    # randomised bit is set, the plaintext it now decodes to is worked out from libbz2's rule
    # (the 512-entry table of the bzip2 source, applied to the bytes before the run-length stage),
    # and the block and stream CRCs are patched to match. libbz2 itself is the oracle: it checks
    # both CRCs, so if `bz2` decodes the stream, the stream is a valid randomised one.
    rand_ok, rand_why = randomised_block_check()
    record(s, "bzip2 randomised-block streams (built from a libbz2 stream, libbz2 as the oracle) agree with bz2", rand_ok, rand_why)
    # multi-stream and concatenation
    data = make_input(2)
    cat = bz2.compress(data, 3) + bz2.compress(data, 9) + bz2.compress(b"", 1)
    good, why = ok_decode(["bz-dec"], cat, data + data)
    record(s, "bzip2 files of several streams decode (bzip2 tool semantics)", good, why)
    cat = lzma.compress(data) + b"\0" * 8 + lzma.compress(data, check=lzma.CHECK_CRC32)
    good, why = ok_decode(["xz-dec"], cat, data + data)
    record(s, "xz files of several streams with padding decode", good, why)


def run_d(mutations):
    s = "D"
    rng = random.Random(0xD00D)
    base = text_bytes(rng, 3000) + rng.randbytes(500)
    formats = {
        "bzip2": (["bz-dec"], bz2.compress(base, 1)),
        "xz": (["xz-dec"], lzma.compress(base, preset=1, check=lzma.CHECK_SHA256)),
        "lzma-alone": (["alone-dec"], lzma.compress(base, format=lzma.FORMAT_ALONE, preset=1)),
        "raw-lzma2": (["raw-dec", "lzma2:preset=1"], lzma.compress(base, format=lzma.FORMAT_RAW, filters=[{"id": lzma.FILTER_LZMA2, "preset": 1}])),
    }
    for name, (args, packed) in formats.items():
        panics = 0
        for cut in range(len(packed)):
            rc, _, _ = codec(args, packed[:cut])
            panics += rc not in (0, 1)
        record(s, f"{name}: every truncation ({len(packed)}) gives a result or a typed error, no panic", panics == 0, f"{panics} panics")
        panics = untyped = 0
        rng = random.Random(0xF00D ^ len(name))
        for _ in range(mutations):
            m = bytearray(packed)
            for _ in range(1 + rng.randrange(4)):
                m[rng.randrange(len(m))] = rng.randrange(256) if rng.randrange(3) else m[rng.randrange(len(m))] ^ (1 << rng.randrange(8))
            rc, out, code = codec(args, bytes(m))
            panics += rc not in (0, 1)
            untyped += rc == 1 and not code.startswith("E_COMPRESS_")
        record(s, f"{name}: {mutations} mutations, no panic, every refusal typed", panics == 0 and untyped == 0, f"{panics} panics {untyped} untyped")
    # memory: an xz stream asking for a 1.5 GiB dictionary must be refused by a memory limit, and a
    # bomb must stop at the output ceiling without large allocation.
    big = lzma.compress(b"x" * 1000, format=lzma.FORMAT_XZ, filters=[{"id": lzma.FILTER_LZMA2, "dict_size": 1 << 30}])
    rc, _, code = codec(["xz-dec", 1 << 20], big)
    record(s, "xz: a 1 GiB dictionary is refused under a 1 MiB memlimit (E_COMPRESS_MEMLIMIT)", rc == 1 and code == "E_COMPRESS_MEMLIMIT", f"rc={rc} {code}")
    done = subprocess.run(["/usr/bin/time", "-l", str(CODEC), "xz-dec"], input=big, capture_output=True)
    rss = next((int(l.split()[0]) for l in done.stderr.decode().splitlines() if "maximum resident" in l), 0)
    record(s, "xz: decoding that stream stays far below the declared dictionary", done.returncode == 0 and rss < 256 << 20, f"rss={rss >> 20} MiB")
    bomb = bz2.compress(bytes(200_000_000), 9)
    done = subprocess.run(["/usr/bin/time", "-l", str(CODEC), "bz-dec"], input=bomb, capture_output=True)
    rss = next((int(l.split()[0]) for l in done.stderr.decode().splitlines() if "maximum resident" in l), 0)
    record(s, "bzip2: a 200 MB bomb decodes within bounded memory (the ceiling is the caller's)", done.returncode in (0, 1) and rss < 1500 << 20, f"rss={rss >> 20} MiB")


def run_d_files(work):
    """The file forms keep memory constant: 200 MB of incompressible data goes through every
    compress and decompress file function and the peak resident size stays far below the size."""
    s = "D"
    size = 200 * 1024 * 1024
    source = work / "big.bin"
    with open(source, "wb") as f:
        rng = random.Random(11)
        for _ in range(size // (1 << 20)):
            f.write(rng.randbytes(1 << 20))
    cases = [
        ("bzip2", 'bzip2_compress_file("big.bin", "big.z", 9)', 'bzip2_decompress_file("big.z", "big.out")'),
        ("xz", 'xz_compress_file("big.bin", "big.z", 3, false)', 'xz_decompress_file("big.z", "big.out")'),
        ("lzma_alone", 'lzma_alone_compress_file("big.bin", "big.z", 3, false)', 'lzma_alone_decompress_file("big.z", "big.out")'),
        ("lzma_raw lzma1", 'lzma_raw_compress_file("big.bin", "big.z", "lzma1:preset=3")', 'lzma_raw_decompress_file("big.z", "big.out", "lzma1:preset=3")'),
        ("lzma_raw lzma2", 'lzma_raw_compress_file("big.bin", "big.z", "delta:dist=2,lzma2:preset=3")', 'lzma_raw_decompress_file("big.z", "big.out", "delta:dist=2,lzma2:preset=3")'),
    ]
    (work / "guion.toml").write_text("[runtime]\nmax_file_bytes = 2000000000\nallocation_limit_bytes = 4000000000\n"
                                     "decompress_limit_bytes = 8000000000\ninstruction_limit = 100000000000\nmax_collection_items = 10000000\n")
    for name, compress, decompress in cases:
        peaks = []
        ok = True
        for label, call in (("compress", compress), ("decompress", decompress)):
            (work / "main.gu").write_text(HEAD + "fn main() -> Int:\n    unwrap(" + call + ")\n    return 0\n")
            done = subprocess.run(["/usr/bin/time", "-l", str(GUION), "run", "--file-root", str(work), "main.gu"],
                                  cwd=work, capture_output=True, text=True, timeout=3600)
            rss = next((int(l.split()[0]) for l in done.stderr.splitlines() if "maximum resident" in l), 1 << 40)
            peaks.append(f"{label} {rss >> 20} MiB")
            ok = ok and done.returncode == 0 and rss < 160 << 20
        same = False
        if ok:
            a, b = hashlib_file(source), hashlib_file(work / "big.out")
            same = a == b
        record(s, f"file forms keep constant memory: {name} on 200 MB ({', '.join(peaks)})", ok and same, "")
        for f in ("big.z", "big.out"):
            (work / f).unlink(missing_ok=True)


def hashlib_file(path):
    h = hashlib.sha256()
    with open(path, "rb") as f:
        while chunk := f.read(1 << 22):
            h.update(chunk)
    return h.hexdigest()


def run_e(skip_cargo):
    s = "E"
    data = make_input(2) + make_input(3)
    for args in (["bz-enc", 9], ["xz-enc", "6", "crc64"], ["xz-enc", "9e", "sha256"], ["alone-enc", "5"], ["raw-enc", "delta:dist=3,lzma2:preset=4"]):
        a = codec(args, data)[1]
        b = codec(args, data)[1]
        record(s, f"native: {' '.join(map(str, args))} gives the same bytes twice", a == b and a, hashlib.sha256(a).hexdigest()[:12])
    if skip_cargo:
        record(s, "browser VM matches native (skipped by --skip-cargo)", True)
        return
    done = subprocess.run(["cargo", "test", "--locked", "--release", "-p", "guion-vm-wasm", "--test", "pure_ops", "bzip2_and_xz"],
                          cwd=ROOT, capture_output=True, text=True)
    record(s, "browser VM bytes equal native bytes (vm-wasm test)", done.returncode == 0, done.stdout[-300:] + done.stderr[-300:])


HEAD = ('import "std:compress"\nimport "std:zip"\nimport "std:tar"\nimport "std:fs"\nimport "std:text"\n'
        'import "std:encoding"\nimport "std:types"\n\n')


def guion_run(work, body):
    (work / "main.gu").write_text(HEAD + "fn main() -> Int:\n" + body + "    return 0\n")
    (work / "guion.toml").write_text("[runtime]\nmax_file_bytes = 2000000000\nallocation_limit_bytes = 4000000000\n"
                                     "decompress_limit_bytes = 8000000000\ninstruction_limit = 100000000000\nmax_collection_items = 10000000\n")
    done = subprocess.run([str(GUION), "run", "--file-root", str(work), "main.gu"], cwd=work, capture_output=True, text=True, timeout=1800)
    return done.returncode, done.stdout + done.stderr


def run_f(work):
    s = "F"
    tree = work / "tree"
    (tree / "sub").mkdir(parents=True)
    (tree / "a.txt").write_text("hello\n")
    rng = random.Random(7)
    (tree / "sub" / "big.txt").write_bytes(text_bytes(rng, 400_000))
    (tree / "sub" / "rand.bin").write_bytes(rng.randbytes(50_000))
    (tree / "sub" / "café.txt").write_text("unicode")
    (tree / "empty.txt").write_bytes(b"")
    expect = {p.relative_to(tree).as_posix(): p.read_bytes() for p in tree.rglob("*") if p.is_file()}
    # zip: Python writes bzip2 and lzma, Guion reads
    for name, method in (("bzip2", zipfile.ZIP_BZIP2), ("lzma", zipfile.ZIP_LZMA)):
        archive = work / f"py-{name}.zip"
        with zipfile.ZipFile(archive, "w", method) as z:
            for rel, data in expect.items():
                z.writestr(rel, data)
        rc, out = guion_run(work, f'    unwrap(zip_extract("py-{name}.zip", "x-py-{name}"))\n')
        got = {p.relative_to(work / f"x-py-{name}").as_posix(): p.read_bytes() for p in (work / f"x-py-{name}").rglob("*") if p.is_file()} if rc == 0 else {}
        record(s, f"zip: Python zipfile {name} entries are read by Guion", rc == 0 and got == expect, out[-200:])
    for method in ("deflate", "bzip2", "lzma"):
        for level in (1, 5, 9):
            rc, out = guion_run(work, f'    unwrap(zip_write_method("tree", "g-{method}-{level}.zip", "{method}", {level}, "c"))\n')
            archive = work / f"g-{method}-{level}.zip"
            good = False
            if rc == 0:
                with zipfile.ZipFile(archive) as z:
                    good = z.testzip() is None and {n: z.read(n) for n in z.namelist() if not n.endswith("/")} == expect
                if method != "deflate":
                    t = subprocess.run(["bsdtar", "-xOf", str(archive), "a.txt"], capture_output=True)
                    good = good and t.stdout == b"hello\n"
            record(s, f"zip: Guion {method} level {level} is read by zipfile (and bsdtar)", good, out[-200:])
    # tar.bz2 and tar.xz
    for codec_name, ext, levels in (("bzip2", "bz2", (1, 5, 9)), ("xz", "xz", (0, 6, 9, 16))):
        for level in levels:
            archive = work / f"t{level}.tar.{ext}"
            rc, out = guion_run(work, f'    unwrap(tar_write_compressed("tree", "{archive.name}", "{codec_name}", {level}))\n')
            ok = rc == 0
            if ok:
                with tarfile.open(archive) as t:
                    got = {m.name: t.extractfile(m).read() for m in t if m.isfile()}
                ok = got == expect
                g = subprocess.run([GTAR, "-tf", str(archive)], capture_output=True)
                b = subprocess.run(["/usr/bin/bsdtar", "-tf", str(archive)], capture_output=True)
                ok = ok and g.returncode == 0 and b.returncode == 0
            record(s, f"tar.{ext}: Guion {codec_name} level {level} is read by tarfile, GNU tar and bsdtar", ok, out[-200:])
    # other tools write, Guion reads (auto-detect and named)
    for tool_name, ext, cmd in (
        ("GNU tar -j", "bz2", [GTAR, "-cjf"]), ("GNU tar -J", "xz", [GTAR, "-cJf"]),
        ("bsdtar -j", "bz2", ["/usr/bin/bsdtar", "-cjf"]), ("bsdtar -J", "xz", ["/usr/bin/bsdtar", "-cJf"]),
    ):
        archive = work / f"ext-{tool_name.replace(' ', '')}.tar.{ext}"
        subprocess.run([*cmd, str(archive), "-C", str(tree), "."], capture_output=True, env={**os.environ, "COPYFILE_DISABLE": "1"})
        for mode in ("auto", "bzip2" if ext == "bz2" else "xz"):
            dest = work / f"d-{archive.stem}-{mode}"
            rc, out = guion_run(work, f'    unwrap(tar_read_compressed("{archive.name}", "{dest.name}", "{mode}"))\n')
            got = {p.relative_to(dest).as_posix(): p.read_bytes() for p in dest.rglob("*") if p.is_file()} if rc == 0 else {}
            record(s, f"tar.{ext}: {tool_name} archive is read by Guion ({mode})", rc == 0 and got == expect, out[-200:])
    tb = work / "py.tar.bz2"
    with tarfile.open(tb, "w:bz2") as t:
        t.add(tree, arcname=".")
    rc, out = guion_run(work, '    print(int_to_text(len(unwrap(tar_list_compressed("py.tar.bz2", "auto")))))\n')
    record(s, "tar.bz2: Python tarfile archive is listed by Guion", rc == 0 and out.strip().isdigit(), out[-200:])
    # the compress file functions against the tools
    src = work / "big.bin"
    src.write_bytes(text_bytes(random.Random(3), 2_000_000))
    rc, out = guion_run(work, '    unwrap(bzip2_compress_file("big.bin", "big.bz2", 9))\n    unwrap(xz_compress_file("big.bin", "big.xz", 6, false))\n'
                              '    unwrap(bzip2_decompress_file("big.bz2", "big.b.out"))\n    unwrap(xz_decompress_file("big.xz", "big.x.out"))\n')
    ok = rc == 0 and bz2.decompress((work / "big.bz2").read_bytes()) == src.read_bytes() and lzma.decompress((work / "big.xz").read_bytes()) == src.read_bytes() \
        and (work / "big.b.out").read_bytes() == src.read_bytes() and (work / "big.x.out").read_bytes() == src.read_bytes()
    record(s, "file functions: bzip2 and xz files round trip and read through bz2 and lzma", ok, out[-200:])


def main():
    global CODEC, GUION
    parser = argparse.ArgumentParser()
    parser.add_argument("--report", default="/private/tmp/claude-501/s/160172409335/scratchpad/bzxz/report_verify_bzip2_xz.txt")
    parser.add_argument("--work", default="/private/tmp/claude-501/s/160172409335/scratchpad/bzxz/verify_work")
    parser.add_argument("--inputs", type=int, default=1000)
    parser.add_argument("--mutations", type=int, default=5000)
    parser.add_argument("--only", default="ABCDEF")
    parser.add_argument("--skip-cargo", action="store_true")
    args = parser.parse_args()
    if not args.skip_cargo:
        for cmd in (["cargo", "build", "--locked", "--release", "-p", "guion-vm-core", "--example", "codec_cli"],
                    ["cargo", "build", "--locked", "--release", "-p", "guion-cli"]):
            subprocess.run(cmd, cwd=ROOT, check=True)
    CODEC = ROOT / "target/release/examples/codec_cli"
    GUION = ROOT / "target/release/guion"
    work = pathlib.Path(args.work)
    started = time.time()
    for section in args.only:
        free = shutil.disk_usage("/private/tmp").free / 2**30
        if free < 5:
            print(f"STOP: only {free:.1f} GiB free", flush=True)
            sys.exit(2)
        shutil.rmtree(work, ignore_errors=True)
        work.mkdir(parents=True)
        {"A": lambda: run_a(args.inputs), "B": lambda: run_b(args.inputs), "C": run_c,
         "D": lambda: (run_d(args.mutations), run_d_files(work)), "E": lambda: run_e(args.skip_cargo), "F": lambda: run_f(work)}[section]()
        shutil.rmtree(work, ignore_errors=True)
    failed = [r for r in results if not r[2]]
    lines = [f"{sec} {name}: {'pass' if ok else 'FAIL'} {'' if ok else detail}" for sec, name, ok, detail in results]
    lines.append(f"{len(results) - len(failed)} passed, {len(failed)} failed, {time.time() - started:.0f} s; liblzma {lzma.__doc__ and ''}"
                 f"{subprocess.run(['xz', '--version'], capture_output=True, text=True).stdout.splitlines()[-1]}; {bz2.__name__} via libbz2")
    pathlib.Path(args.report).write_text("\n".join(lines) + "\n")
    print(lines[-1])
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
