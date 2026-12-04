#!/usr/bin/env python3
"""Guion's own bzip2 and xz against Python's `bz2` (libbz2) and `lzma` (liblzma).

    python3 bench_bzip2_xz.py --rows PATH --out results_bzip2_xz.json [--web PATH] [--rounds 3]
                              [--only bzip2,xz] [--levels ...]

Inputs: rows.csv (35.8 MB, `evaluation/development/frames/generate.py`) and the web corpus (every
`.html`, `.css`, `.js` and `.mjs` file under `site/public`, in sorted path order, concatenated; or
`--web PATH`). Guion's times are the codec call measured inside `codec_cli` (the example in
`crates/vm-core/examples`, a release build), which excludes reading and writing the pipes; the
reference times are `bz2.compress`, `lzma.compress` and the matching decompress calls. Each side
runs `--rounds` times and keeps the best; decoding reads the stream the reference wrote. A run whose
load average at the start is above 6 waits (up to 10 minutes) and is repeated; the load average
before and after each row is recorded.

Targets: bzip2 decode at most 1.5x, encode size at most 1% larger and time at most 2x; xz decode at
most 2x, encode size at most 2% larger and time at most 2x.
"""

import argparse
import bz2
import hashlib
import json
import lzma
import os
import pathlib
import platform
import subprocess
import time

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[2]
CODEC = ROOT / "target/release/examples/codec_cli"


def load():
    return round(os.getloadavg()[0], 2)


def quiet():
    for _ in range(120):
        if os.getloadavg()[0] <= 6:
            return
        time.sleep(5)


def ours(args, data):
    done = subprocess.run([str(CODEC), *map(str, args)], input=data, capture_output=True)
    ms = next(float(l.split()[1]) for l in done.stderr.decode().splitlines() if l.startswith("ms "))
    assert done.returncode == 0, done.stderr
    return done.stdout, ms


def best(fn, rounds):
    times = []
    value = None
    for _ in range(rounds):
        started = time.perf_counter()
        value = fn()
        times.append((time.perf_counter() - started) * 1000)
    return value, min(times)


def best_ours(args, data, rounds):
    runs = [ours(args, data) for _ in range(rounds)]
    return runs[0][0], min(ms for _, ms in runs)


def row(name, ref_size, ref_ms, our_size, our_ms, before, after, extra=None):
    out = {"case": name, "ref_size": ref_size, "our_size": our_size,
           "size_ratio": round(our_size / ref_size, 5) if ref_size else None,
           "ref_ms": round(ref_ms, 2), "our_ms": round(our_ms, 2),
           "time_ratio": round(our_ms / ref_ms, 3) if ref_ms else None,
           "load_before": before, "load_after": after, "load_high": max(before, after) > 6}
    out.update(extra or {})
    return out


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--rows", required=True)
    parser.add_argument("--web")
    parser.add_argument("--out", default=str(HERE / "results_bzip2_xz.json"))
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--big-rounds", type=int, default=1)
    parser.add_argument("--only", default="bzip2,xz")
    args = parser.parse_args()
    if args.web:
        web = pathlib.Path(args.web).read_bytes()
    else:
        files = sorted(p for p in (ROOT / "site/public").rglob("*") if p.suffix in (".html", ".css", ".js", ".mjs"))
        web = b"".join(p.read_bytes() for p in files)
    corpora = {"rows.csv": (pathlib.Path(args.rows).read_bytes(), args.big_rounds), "web": (web, args.rounds)}
    result = {
        "machine": platform.platform(), "python": platform.python_version(),
        "libbz2": bz2.__doc__ and subprocess.run(["bzip2", "--help"], capture_output=True, text=True).stderr.splitlines()[0],
        "liblzma": lzma.__name__ + " " + subprocess.run(["xz", "--version"], capture_output=True, text=True).stdout.splitlines()[-1],
        "inputs": {name: {"bytes": len(d), "sha256": hashlib.sha256(d).hexdigest()} for name, (d, _) in corpora.items()},
        "rounds": {"rows.csv": args.big_rounds, "web": args.rounds},
        "rows": [],
    }
    for name, (data, rounds) in corpora.items():
        if "bzip2" in args.only:
            for level in range(1, 10):
                quiet()
                before = load()
                ref, ref_ms = best(lambda: bz2.compress(data, level), rounds)
                mine, our_ms = best_ours(["bz-enc", level], data, rounds)
                assert bz2.decompress(mine) == data
                result["rows"].append(row(f"bzip2 encode level {level} {name}", len(ref), ref_ms, len(mine), our_ms, before, load()))
                print(result["rows"][-1], flush=True)
            quiet()
            before = load()
            ref = bz2.compress(data, 9)
            _, ref_ms = best(lambda: bz2.decompress(ref), rounds)
            out, our_ms = best_ours(["bz-dec"], ref, rounds)
            assert out == data
            result["rows"].append(row(f"bzip2 decode {name}", len(ref), ref_ms, len(ref), our_ms, before, load()))
            print(result["rows"][-1], flush=True)
        if "xz" in args.only:
            for preset in [f"{p}{e}" for e in ("", "e") for p in range(10)]:
                quiet()
                before = load()
                number = int(preset.rstrip("e"))
                flags = number | (lzma.PRESET_EXTREME if preset.endswith("e") else 0)
                ref, ref_ms = best(lambda: lzma.compress(data, format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC64, preset=flags), 1 if len(data) > 5e6 else rounds)
                mine, our_ms = best_ours(["xz-enc", preset, "crc64"], data, 1 if len(data) > 5e6 else rounds)
                assert lzma.decompress(mine) == data
                result["rows"].append(row(f"xz encode preset {preset} {name}", len(ref), ref_ms, len(mine), our_ms, before, load()))
                print(result["rows"][-1], flush=True)
            for preset in (0, 6, 9):
                quiet()
                before = load()
                ref = lzma.compress(data, format=lzma.FORMAT_XZ, check=lzma.CHECK_CRC64, preset=preset)
                _, ref_ms = best(lambda: lzma.decompress(ref), rounds)
                out, our_ms = best_ours(["xz-dec"], ref, rounds)
                assert out == data
                result["rows"].append(row(f"xz decode of preset {preset} stream {name}", len(ref), ref_ms, len(ref), our_ms, before, load()))
                print(result["rows"][-1], flush=True)
    rows = result["rows"]
    result["summary"] = {
        "bzip2_worst_size_ratio": max((r["size_ratio"] for r in rows if r["case"].startswith("bzip2 encode")), default=None),
        "bzip2_worst_encode_time_ratio": max((r["time_ratio"] for r in rows if r["case"].startswith("bzip2 encode")), default=None),
        "bzip2_worst_decode_time_ratio": max((r["time_ratio"] for r in rows if r["case"].startswith("bzip2 decode")), default=None),
        "xz_worst_size_ratio": max((r["size_ratio"] for r in rows if r["case"].startswith("xz encode")), default=None),
        "xz_worst_encode_time_ratio": max((r["time_ratio"] for r in rows if r["case"].startswith("xz encode")), default=None),
        "xz_worst_decode_time_ratio": max((r["time_ratio"] for r in rows if r["case"].startswith("xz decode")), default=None),
        "rows_with_load_above_6": [r["case"] for r in rows if r["load_high"]],
    }
    pathlib.Path(args.out).write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result["summary"], indent=2))


if __name__ == "__main__":
    main()
