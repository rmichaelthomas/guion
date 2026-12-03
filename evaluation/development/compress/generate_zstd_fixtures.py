#!/usr/bin/env python3
"""Generates the zstd fixtures under crates/vm-core/tests/fixtures/zstd with libzstd (the pinned
`zstandard` package, which bundles libzstd 1.5.7).

Every fixture is a `.zst` file with its source as `.src`; `manifest.json` lists them with the
features each frame uses (read from the frame itself, not from how it was made), and the script
fails unless every block type, literal type and sequence mode of the format is covered.

Run: python3 generate_zstd_fixtures.py [output-directory]
"""

import json
import os
import random
import struct
import sys

import zstandard

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from zstd_frames import analyze  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))
DEFAULT_OUT = os.path.join(HERE, "..", "..", "..", "crates", "vm-core", "tests", "fixtures", "zstd")

WORDS = (
    "the of and to in is that for it as was with be by on not he this are or his from at which "
    "but have an had they you were their one all we can her has there been if more when will "
    "would who so no she other its may these two like him time into only do new some could "
    "them what than then now people state first over any work such our even most after also "
    "year make way down where many well back through much before good should system program "
    "value record column table index frame stream block window offset length literal match"
).split()


def text(rng, size):
    out = []
    total = 0
    while total < size:
        word = rng.choice(WORDS)
        out.append(word)
        total += len(word) + 1
        if rng.random() < 0.08:
            out.append("\n")
    return " ".join(out).encode()[:size]


def records(rng, count):
    rows = []
    for index in range(count):
        rows.append(
            '{"id":%d,"name":"user%d","score":%.3f,"tags":["%s","%s"],"active":%s}'
            % (index, rng.randrange(1000), rng.random() * 100, rng.choice(WORDS), rng.choice(WORDS), rng.choice(["true", "false"]))
        )
    return "\n".join(rows).encode()


def binary_ints(rng, count):
    value = 0
    out = bytearray()
    for _ in range(count):
        value += rng.randrange(0, 40)
        out += struct.pack("<IHB", value, rng.randrange(0, 7) * 100, rng.randrange(0, 4))
    return bytes(out)


def noise(rng, size):
    return bytes(rng.getrandbits(8) for _ in range(size))


def mixed(rng, size):
    out = bytearray()
    while len(out) < size:
        part = rng.randrange(4)
        if part == 0:
            out += text(rng, rng.randrange(50, 2000))
        elif part == 1:
            out += noise(rng, rng.randrange(20, 600))
        elif part == 2:
            out += bytes([rng.randrange(256)]) * rng.randrange(10, 3000)
        else:
            out += binary_ints(rng, rng.randrange(5, 80))
    return bytes(out[:size])


def far_repeat(rng, size):
    """Blocks that copy from far back: long matches, large offsets."""
    chunk = noise(rng, 20000)
    out = bytearray()
    while len(out) < size:
        out += chunk[rng.randrange(0, 10000) :][: rng.randrange(2000, 15000)]
        out += noise(rng, rng.randrange(10, 200))
    return bytes(out[:size])


def frame_skippable(index, payload):
    return struct.pack("<II", 0x184D2A50 + index, len(payload)) + payload


class Collector:
    def __init__(self, out):
        self.out = out
        self.entries = []
        self.covered = set()
        os.makedirs(out, exist_ok=True)

    def add(self, name, frame, source, note=""):
        tags = sorted(analyze(frame)) if frame[:4] != b"" else []
        with open(os.path.join(self.out, name + ".zst"), "wb") as handle:
            handle.write(frame)
        with open(os.path.join(self.out, name + ".src"), "wb") as handle:
            handle.write(source)
        self.entries.append({"name": name, "bytes": len(frame), "source_bytes": len(source), "features": tags, "note": note})
        self.covered.update(tags)


REQUIRED = {
    "block:raw", "block:rle", "block:compressed",
    "lit:raw", "lit:rle", "lit:huf-1x", "lit:huf-4x", "lit:treeless-1x", "lit:treeless-4x",
    "seq:none", "seq:count-long",
    "ll:predefined", "ll:rle", "ll:fse", "ll:repeat",
    "of:predefined", "of:rle", "of:fse", "of:repeat",
    "ml:predefined", "ml:rle", "ml:fse", "ml:repeat",
    "checksum", "no-checksum", "content-size", "no-content-size", "single-segment",
    "window:10", "window:27",
}


def main():
    out = sys.argv[1] if len(sys.argv) > 1 else DEFAULT_OUT
    out = os.path.abspath(out)
    # Start clean so a removed fixture does not linger.
    if os.path.isdir(out):
        for name in os.listdir(out):
            if name.endswith((".zst", ".src", ".json")):
                os.remove(os.path.join(out, name))
    collector = Collector(out)
    rng = random.Random(20261203)

    # One frame at every level, from a mixed 24 KiB input.
    source = mixed(rng, 24000)
    for level in range(1, 20):
        frame = zstandard.ZstdCompressor(level=level, write_checksum=False).compress(source)
        collector.add("level-%02d" % level, frame, source)
    # Levels with a checksum, and with the size absent.
    for level in (1, 3, 9, 19):
        frame = zstandard.ZstdCompressor(level=level, write_checksum=True).compress(source)
        collector.add("level-%02d-checksum" % level, frame, source)
        cobj = zstandard.ZstdCompressor(level=level, write_content_size=False).compressobj()
        frame = cobj.compress(source) + cobj.flush()
        collector.add("level-%02d-no-size" % level, frame, source)

    # Block types.
    empty = zstandard.ZstdCompressor(level=3).compress(b"")
    collector.add("empty", empty, b"")
    collector.add("one-byte", zstandard.ZstdCompressor(level=3).compress(b"x"), b"x")
    random_data = noise(rng, 3000)
    collector.add("block-raw", zstandard.ZstdCompressor(level=3).compress(random_data), random_data)
    run = bytes([7]) * 5000
    collector.add("block-rle", zstandard.ZstdCompressor(level=3).compress(run), run)
    big_run = bytes([0]) * (131072 + 5001)
    collector.add("block-rle-multi", zstandard.ZstdCompressor(level=3).compress(big_run), big_run)

    # A search for inputs that exercise each literal type and sequence mode.
    wanted = set(REQUIRED) - collector.covered
    candidates = []
    for seed in range(400):
        r = random.Random(seed)
        kind = seed % 7
        size = [800, 3000, 9000, 40000, 150000, 270000][r.randrange(6)]
        if kind == 0:
            data = text(r, size)
        elif kind == 1:
            data = records(r, max(5, size // 80))
        elif kind == 2:
            data = binary_ints(r, max(5, size // 7))
        elif kind == 3:
            data = mixed(r, size)
        elif kind == 4:
            data = far_repeat(r, size)
        elif kind == 5:
            data = (text(r, r.randrange(30, 300)) + b"\n") * r.randrange(3, 60)
        else:
            data = bytes(r.choice(b"ab") for _ in range(size))
        candidates.append((seed, data))
    kept = 0
    for level in (1, 3, 5, 9, 15, 19):
        for seed, data in candidates:
            if not wanted:
                break
            frame = zstandard.ZstdCompressor(level=level, write_checksum=(seed % 2 == 0)).compress(data)
            gained = set(analyze(frame)) & wanted
            if gained and len(frame) + len(data) < 400000 and kept < 24:
                collector.add("mode-l%02d-s%03d" % (level, seed), frame, data, "covers " + ",".join(sorted(gained)))
                wanted -= gained
                kept += 1
    # A long run of sequences (the three-byte count form) and a long literal/match lengths input.
    long_seq = b"".join(bytes([i % 251, (i * 7) % 253]) + b"ab" * (i % 3) for i in range(9000))
    for level in (1, 3, 19):
        collector.add("many-sequences-l%02d" % level, zstandard.ZstdCompressor(level=level).compress(long_seq), long_seq)
    big = noise(rng, 33000)
    large_lengths = big + big + b"tail"
    collector.add("large-lengths", zstandard.ZstdCompressor(level=19).compress(large_lengths), large_lengths)

    # Streams whose literal lengths and offsets are all one value: the RLE table modes.
    r = random.Random(1153)
    unit = bytes(r.randrange(256) for _ in range(r.randrange(2, 9)))
    sep = bytes([r.randrange(256)]) * r.randrange(0, 3)
    reps = r.randrange(2, 40)
    count = r.randrange(2, 60)
    rle_tables = b"".join(sep + unit * reps for _ in range(count))
    collector.add("tables-rle", zstandard.ZstdCompressor(level=1).compress(rle_tables), rle_tables)

    # Literals that are one byte repeated, beside matches: a short window makes short blocks.
    r = random.Random(0)
    noise_block = bytes(r.getrandbits(8) for _ in range(2048))
    rle_literals = bytearray(noise_block)
    for _ in range(80):
        length = r.randrange(14, 26)
        low = max(0, len(rle_literals) + 1 - 2040)
        start = r.randrange(low, 2048 - length + 1)
        rle_literals += b"a" + noise_block[start : start + length]
    rle_literals = bytes(rle_literals)
    params = zstandard.ZstdCompressionParameters.from_level(12, window_log=11)
    frame = zstandard.ZstdCompressor(compression_params=params).compress(rle_literals)
    collector.add("literals-rle", frame, rle_literals)

    # Windows from 1 KiB to 128 MiB: streaming frames carry the window descriptor.
    windows = bytearray()
    for log in (10, 12, 16, 20, 24, 27):
        params = zstandard.ZstdCompressionParameters.from_level(3, window_log=log, write_content_size=False)
        cobj = zstandard.ZstdCompressor(compression_params=params).compressobj()
        data = records(random.Random(log), 400)
        frame = cobj.compress(data) + cobj.flush()
        collector.add("window-%02d" % log, frame, data)
    # A frame whose content is larger than its 1 KiB window, with the size declared.
    params = zstandard.ZstdCompressionParameters.from_level(3, window_log=10)
    data = text(random.Random(5), 30000)
    frame = zstandard.ZstdCompressor(compression_params=params).compress(data)
    collector.add("window-10-sized", frame, data)

    # Several frames, and skippable frames between them.
    first = zstandard.ZstdCompressor(level=3).compress(b"first frame, ")
    second = zstandard.ZstdCompressor(level=9, write_checksum=True).compress(b"second frame, ")
    third = zstandard.ZstdCompressor(level=1).compress(b"")
    fourth = zstandard.ZstdCompressor(level=19).compress(text(random.Random(8), 5000))
    joined = first + second + third + fourth
    collector.add("multi-frame", joined, b"first frame, second frame, " + text(random.Random(8), 5000))
    skip = frame_skippable(0, b"metadata") + first + frame_skippable(15, b"") + second + frame_skippable(7, b"x" * 1000)
    collector.add("skippable", skip, b"first frame, second frame, ")

    manifest = {
        "generator": "evaluation/development/compress/generate_zstd_fixtures.py",
        "libzstd": ".".join(str(part) for part in zstandard.ZSTD_VERSION),
        "zstandard": zstandard.__version__,
        "fixtures": collector.entries,
    }
    with open(os.path.join(out, "manifest.json"), "w") as handle:
        json.dump(manifest, handle, indent=1)
        handle.write("\n")
    missing = REQUIRED - collector.covered
    total = sum(entry["bytes"] + entry["source_bytes"] for entry in collector.entries)
    print("%d fixtures, %d bytes (frames and sources)" % (len(collector.entries), total))
    if missing:
        print("NOT COVERED:", sorted(missing))
        sys.exit(1)
    print("covered:", ", ".join(sorted(collector.covered)))


if __name__ == "__main__":
    main()
