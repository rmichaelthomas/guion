#!/usr/bin/env python3
"""Guion's zstd against libzstd 1.5.7 (the pinned `zstandard` package) on two inputs.

    python3 bench_zstd.py --work DIR --out results_zstd.json [--guion PATH] [--before-guion PATH]
                          [--rows PATH] [--parquet PATH] [--levels 1,3,9,19] [--all-levels]

Inputs: `rows.csv` (35.8 MB, from `evaluation/development/frames/generate.py`) and an
uncompressed Parquet file Guion writes from it (`frame_write_parquet_with(frame, path, "none")`,
about 30 MB; made here when `--parquet` is not given).

For each level, both sides compress the input three times and keep the best time, and both
decode libzstd's frame three times and keep the best time (so the decoders read the same bytes).
Guion's times are taken inside a Guion program with `unix_time_ms()`, so they cover the
`std:compress` call and nothing else. With `--before-guion` (a build of the previous release,
whose encoder is `ruzstd`'s only level) the same measurement is made with `zstd_compress`.
With `--all-levels` the size at every level 1 to 19 is recorded too (one run each).

Writes the sizes, times, ratios, versions, the machine and the load average to `--out`.
"""

import argparse
import json
import os
import pathlib
import platform
import shutil
import subprocess
import sys
import time

import zstandard

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def sh(command, **kw):
    done = subprocess.run(command, capture_output=True, text=True, **kw)
    if done.returncode != 0:
        raise SystemExit(f"{command} failed:\n{done.stdout}\n{done.stderr}")
    return done.stdout


def guion_program(call, lib_frames, name, levels):
    """One function times `call` (which uses `data` and `level`) and the decoders; main runs it
    per level on libzstd's frame for that level."""
    lines = [
        'import "std:compress"',
        'import "std:fs"',
        "",
        "fn measure(data: Bytes, lib: Bytes, level: Int) -> Text:",
        "    var best_c = 1000000000",
        "    var best_d = 1000000000",
        "    var best_o = 1000000000",
        "    var size = 0",
        "    var round = 0",
        "    while round < 3:",
        "        let start = unix_time_ms()",
        f"        let packed = {call}",
        "        let middle = unix_time_ms()",
        "        let back = unwrap(zstd_decompress(lib, 4000000000))",
        "        let end = unix_time_ms()",
        "        let own = unwrap(zstd_decompress(packed, 4000000000))",
        "        let last = unix_time_ms()",
        "        set size = len(packed)",
        "        if middle - start < best_c:",
        "            set best_c = middle - start",
        "        if end - middle < best_d:",
        "            set best_d = end - middle",
        "        if last - end < best_o:",
        "            set best_o = last - end",
        "        set round = round + 1",
        '    return int_to_text(level) + " " + int_to_text(size) + " " + int_to_text(best_c) + " " + int_to_text(best_d) + " " + int_to_text(best_o)',
        "",
        "fn main() -> Int:",
        f'    let data = unwrap(read_bytes("{name}"))',
    ]
    for level in levels:
        lines.append(f'    print(measure(data, unwrap(read_bytes("{lib_frames[level]}")), {level}))')
    lines.append("    return 0")
    return "\n".join(lines) + "\n"


def run_guion(binary, root, source):
    (root / "main.gu").write_text(source)
    (root / "guion.toml").write_text(
        "[runtime]\nmax_file_bytes = 2000000000\nallocation_limit_bytes = 4000000000\n"
        "decompress_limit_bytes = 4000000000\n")
    return sh([binary, "run", "--allow-clock", "--file-root", str(root), "main.gu"], cwd=root)


def libzstd_row(data, level):
    cctx = zstandard.ZstdCompressor(level=level)
    best_c = 1e9
    frame = b""
    for _ in range(3):
        started = time.perf_counter()
        frame = cctx.compress(data)
        best_c = min(best_c, time.perf_counter() - started)
    dctx = zstandard.ZstdDecompressor()
    best_d = 1e9
    for _ in range(3):
        started = time.perf_counter()
        dctx.decompress(frame)
        best_d = min(best_d, time.perf_counter() - started)
    return frame, len(frame), best_c * 1000, best_d * 1000


def machine():
    def out(command):
        try:
            return subprocess.run(command, capture_output=True, text=True).stdout.strip()
        except OSError:
            return ""
    return {
        "cpu": out(["sysctl", "-n", "machdep.cpu.brand_string"]),
        "os": platform.platform(),
        "load_average": os.getloadavg(),
        "zstandard": zstandard.__version__,
        "libzstd": ".".join(map(str, zstandard.ZSTD_VERSION)),
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--work", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--guion", default=str(ROOT / "target" / "release" / "guion"))
    parser.add_argument("--before-guion", default=None)
    parser.add_argument("--rows", default=str(ROOT / "evaluation" / "development" / "frames" / "programs" / "data" / "rows.csv"))
    parser.add_argument("--parquet", default=None)
    parser.add_argument("--levels", default="1,3,9,19")
    parser.add_argument("--all-levels", action="store_true")
    args = parser.parse_args()
    work = pathlib.Path(args.work)
    shutil.rmtree(work, ignore_errors=True)
    work.mkdir(parents=True)
    levels = [int(x) for x in args.levels.split(",")]
    shutil.copy(args.rows, work / "rows.csv")
    if args.parquet:
        shutil.copy(args.parquet, work / "rows.parquet")
    else:
        # The frames package is read from its directory; the program writes the file.
        pkg = ROOT / "packages" / "frames"
        (work / "mk").mkdir()
        relative = os.path.relpath(pkg, work / "mk")
        (work / "mk" / "guion.toml").write_text(
            '[approved-capabilities.frames]\nfiles = ["read", "write"]\n\n'
            f'[dependencies.frames]\npath = "{relative}"\nversion = "0.3.0"\n\n'
            '[project]\nentry = "main.gu"\nname = "zstd-bench-input"\nversion = "0.1.0"\n\n'
            '[runtime]\nallocation_limit_bytes = 2000000000\ninstruction_limit = 100000000000\n'
            'max_file_bytes = 200000000\n')
        shutil.copy(args.rows, work / "mk" / "rows.csv")
        (work / "mk" / "main.gu").write_text(
            'import "pkg:frames/src/lib.gu"\n\nfn main() -> Unit:\n'
            '    let frame = unwrap(frame_read_csv("rows.csv"))\n'
            '    let rows = unwrap(frame_write_parquet_with(frame, "rows.parquet", "none"))\n')
        sh([args.guion, "update"], cwd=work / "mk")
        sh([args.guion, "run", "--allow-clock", "main.gu"], cwd=work / "mk")
        shutil.move(work / "mk" / "rows.parquet", work / "rows.parquet")
    results = {"machine": machine(), "inputs": {}}
    for name in ("rows.csv", "rows.parquet"):
        data = (work / name).read_bytes()
        entry = {"bytes": len(data), "levels": {}}
        frames = {}
        for level in levels:
            frame, size, c_ms, d_ms = libzstd_row(data, level)
            (work / f"{name}.{level}.zst").write_bytes(frame)
            frames[level] = f"{name}.{level}.zst"
            entry["levels"][level] = {"libzstd_bytes": size, "libzstd_compress_ms": c_ms, "libzstd_decode_ms": d_ms}
        after = run_guion(args.guion, work, guion_program(
            "unwrap(zstd_compress_level(data, level))", frames, name, levels))
        for line in after.strip().splitlines():
            level, size, c_ms, d_ms, own_ms = line.split()
            row = entry["levels"][int(level)]
            row.update({"guion_bytes": int(size), "guion_compress_ms": int(c_ms),
                        "guion_decode_of_libzstd_frame_ms": int(d_ms), "guion_decode_of_own_frame_ms": int(own_ms)})
            row["size_ratio"] = row["guion_bytes"] / row["libzstd_bytes"]
            row["compress_time_ratio"] = row["guion_compress_ms"] / row["libzstd_compress_ms"]
            row["decode_time_ratio"] = row["guion_decode_of_libzstd_frame_ms"] / row["libzstd_decode_ms"]
        if args.before_guion:
            before = run_guion(args.before_guion, work, guion_program(
                "zstd_compress(data)", {1: frames[levels[0]]}, name, [1]))
            _, size, c_ms, d_ms, own_ms = before.strip().split()
            entry["before_ruzstd"] = {"bytes": int(size), "compress_ms": int(c_ms),
                                      "decode_of_libzstd_level1_frame_ms": int(d_ms), "decode_of_own_frame_ms": int(own_ms),
                                      "libzstd_level1_bytes": entry["levels"][levels[0]]["libzstd_bytes"],
                                      "libzstd_level1_compress_ms": entry["levels"][levels[0]]["libzstd_compress_ms"],
                                      "libzstd_level1_decode_ms": entry["levels"][levels[0]]["libzstd_decode_ms"]}
        if args.all_levels:
            table = {}
            for level in range(1, 20):
                lib = len(zstandard.ZstdCompressor(level=level).compress(data))
                table[level] = {"libzstd_bytes": lib}
                (work / f"all.{level}.sizes").write_text("")
            lines = [
                'import "std:compress"', 'import "std:fs"', "", "fn main() -> Int:",
                f'    let data = unwrap(read_bytes("{name}"))',
            ]
            for level in range(1, 20):
                lines.append(f'    print("{level} " + int_to_text(len(unwrap(zstd_compress_level(data, {level})))))')
            lines.append("    return 0")
            for line in run_guion(args.guion, work, "\n".join(lines) + "\n").strip().splitlines():
                level, size = line.split()
                table[int(level)]["guion_bytes"] = int(size)
                table[int(level)]["size_ratio"] = int(size) / table[int(level)]["libzstd_bytes"]
            entry["all_levels"] = table
        results["inputs"][name] = entry
    results["guion_version"] = sh([args.guion, "--version"]).strip()
    pathlib.Path(args.out).write_text(json.dumps(results, indent=2) + "\n")
    for name, entry in results["inputs"].items():
        print(name, entry["bytes"])
        for level, row in entry["levels"].items():
            print(f"  L{level}: size {row['guion_bytes']} vs {row['libzstd_bytes']} ({row['size_ratio']:.4f}); "
                  f"compress {row['guion_compress_ms']} vs {row['libzstd_compress_ms']:.0f} ms ({row['compress_time_ratio']:.2f}x); "
                  f"decode {row['guion_decode_of_libzstd_frame_ms']} vs {row['libzstd_decode_ms']:.0f} ms ({row['decode_time_ratio']:.2f}x)")
        if "before_ruzstd" in entry:
            print("  before:", entry["before_ruzstd"])


if __name__ == "__main__":
    main()
