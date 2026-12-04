#!/usr/bin/env python3
"""Guion's own deflate against zlib (through Python's `zlib` module) and against the flate2 build
it replaces.

    python3 bench_deflate.py --work DIR --out results_deflate.json [--guion PATH] [--rows PATH]
                             [--site DIR] [--levels 0,1,...,9] [--rounds 3]
                             [--before-guion PATH] [--flate2-bench PATH]

Inputs:
  rows.csv      35.8 MB, from `evaluation/development/frames/generate.py`.
  web corpus    the built site's HTML, CSS and JavaScript (every `.html`, `.css`, `.js` and `.mjs`
                file under `site/public`, in sorted path order) concatenated into one file.

For each level both sides compress the input `--rounds` times and keep the best time, and both
decode the zlib stream the reference made the same number of times (so the decoders read the same
bytes). Guion's times are taken inside a Guion program with `unix_time_ms()`, so they cover the
`std:compress` call and nothing else. The reference is called through `zlib.compress` and
`zlib.decompress`, which do not copy the data more than once. `zlib.ZLIB_RUNTIME_VERSION` is the
library Python links and is recorded.

`--before-guion` is a `guion` binary of the build before this one (flate2 inside); it runs the same
level-6 program through `zlib_compress` and `zlib_decompress`, the only level that build offers.
`--flate2-bench` is the small program in this directory's notes that times flate2 itself at every
level (`flate2bench FILE ROUNDS` prints `level size compress_ms decode_ms`).

Writes sizes, times, ratios, versions, the machine and the load average (before and after each
input) to `--out`. A row whose load average at the start was above 6 is marked `"load_high": true`
and should be run again.
"""

import argparse
import hashlib
import json
import os
import pathlib
import platform
import shutil
import subprocess
import time
import zlib

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[2]


def sh(command, **kw):
    done = subprocess.run(command, capture_output=True, text=True, **kw)
    if done.returncode != 0:
        raise SystemExit(f"{command} failed:\n{done.stdout}\n{done.stderr}")
    return done.stdout


def guion_program(name, frames, levels, rounds, reps, default_level_only=False):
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
        f"    while round < {rounds}:",
        "        var packed = data",
        "        let start = unix_time_ms()",
        "        var rep = 0",
        f"        while rep < {reps}:",
    ]
    if default_level_only:
        lines.append("            set packed = zlib_compress(data)")
    else:
        lines.append("            set packed = unwrap(zlib_compress_level(data, level))")
    lines += [
        "            set rep = rep + 1",
        "        let middle = unix_time_ms()",
        "        set rep = 0",
        f"        while rep < {reps}:",
        "            let back = unwrap(zlib_decompress(lib, 4000000000))",
        "            set rep = rep + 1",
        "        let end = unix_time_ms()",
        "        set rep = 0",
        f"        while rep < {reps}:",
        "            let own = unwrap(zlib_decompress(packed, 4000000000))",
        "            set rep = rep + 1",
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
        lines.append(f'    print(measure(data, unwrap(read_bytes("{frames[level]}")), {level}))')
    lines.append("    return 0")
    return "\n".join(lines) + "\n"


def run_guion(binary, root, source, env=None):
    (root / "main.gu").write_text(source)
    (root / "guion.toml").write_text(
        "[runtime]\nmax_file_bytes = 2000000000\nallocation_limit_bytes = 4000000000\n"
        "decompress_limit_bytes = 4000000000\n")
    return sh([binary, "run", "--allow-clock", "--file-root", str(root), "main.gu"], cwd=root, env=env)


def reference_row(data, level, rounds, reps):
    best_c = 1e9
    frame = b""
    for _ in range(rounds):
        started = time.perf_counter()
        for _ in range(reps):
            frame = zlib.compress(data, level)
        best_c = min(best_c, time.perf_counter() - started)
    best_d = 1e9
    for _ in range(rounds):
        started = time.perf_counter()
        for _ in range(reps):
            zlib.decompress(frame)
        best_d = min(best_d, time.perf_counter() - started)
    return frame, len(frame), best_c * 1000 / reps, best_d * 1000 / reps


def machine():
    def out(command):
        try:
            return subprocess.run(command, capture_output=True, text=True).stdout.strip()
        except OSError:
            return ""
    return {
        "cpu": out(["sysctl", "-n", "machdep.cpu.brand_string"]),
        "memory_bytes": out(["sysctl", "-n", "hw.memsize"]),
        "os": platform.platform(),
        "python": platform.python_version(),
        "zlib_runtime_version": zlib.ZLIB_RUNTIME_VERSION,
        "zlib_compiled_version": zlib.ZLIB_VERSION,
    }


def web_corpus(site, destination):
    files = sorted(p for p in site.rglob("*") if p.is_file() and p.suffix in (".html", ".css", ".js", ".mjs"))
    with open(destination, "wb") as out:
        for path in files:
            out.write(path.read_bytes())
    return [str(p.relative_to(site)) for p in files]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--work", required=True)
    parser.add_argument("--out", required=True)
    parser.add_argument("--guion", default=str(ROOT / "target" / "release" / "guion"))
    parser.add_argument("--rows", default=str(ROOT / "evaluation" / "development" / "frames" / "programs" / "data" / "rows.csv"))
    parser.add_argument("--site", default=str(ROOT / "site" / "public"))
    parser.add_argument("--levels", default="0,1,2,3,4,5,6,7,8,9")
    parser.add_argument("--rounds", type=int, default=3)
    parser.add_argument("--inputs", default="rows.csv,web.txt")
    parser.add_argument("--merge", action="store_true",
                        help="keep the inputs already in --out and replace only those named by --inputs")
    parser.add_argument("--small-reps", type=int, default=40,
                        help="a file under 5 MB is compressed and decoded this many times per round, so the 1 ms clock is enough")
    parser.add_argument("--before-guion", default="", help="the guion binary of the build with flate2")
    parser.add_argument("--before-stdlib", default="",
                        help="the language/stdlib directory of the build with flate2 (the binary otherwise reads the "
                             "standard library path it was built from, which is this tree's)")
    parser.add_argument("--flate2-bench", default="", help="flate2bench binary: times flate2 at every level")
    args = parser.parse_args()

    work = pathlib.Path(args.work)
    if work.exists():
        shutil.rmtree(work)
    work.mkdir(parents=True)
    levels = [int(x) for x in args.levels.split(",")]
    shutil.copy(args.rows, work / "rows.csv")
    members = web_corpus(pathlib.Path(args.site), work / "web.txt")
    corpus = (work / "web.txt").read_bytes()
    results = {"machine": machine(), "rounds": args.rounds,
               "web_corpus": {"directory": "site/public", "files": members, "bytes": len(corpus),
                              "sha256": hashlib.sha256(corpus).hexdigest()},
               "inputs": {}}
    if args.merge and pathlib.Path(args.out).exists():
        previous = json.loads(pathlib.Path(args.out).read_text())
        results["inputs"] = previous.get("inputs", {})
        results["machine"] = previous.get("machine", results["machine"])
    for name in args.inputs.split(","):
        data = (work / name).read_bytes()
        reps = args.small_reps if len(data) < 5_000_000 else 1
        entry = {"bytes": len(data), "repetitions_per_round": reps, "levels": {}, "load_average_start": os.getloadavg()}
        frames = {}
        for level in levels:
            load = os.getloadavg()
            frame, size, c_ms, d_ms = reference_row(data, level, args.rounds, reps)
            (work / f"{name}.{level}.z").write_bytes(frame)
            frames[level] = f"{name}.{level}.z"
            entry["levels"][level] = {"reference_bytes": size, "reference_compress_ms": c_ms,
                                      "reference_decode_ms": d_ms, "reference_load_1m": load[0]}
        started_load = os.getloadavg()
        after = run_guion(args.guion, work, guion_program(name, frames, levels, args.rounds, reps))
        for line in after.strip().splitlines():
            level, size, c_ms, d_ms, own_ms = line.split()
            row = entry["levels"][int(level)]
            row.update({"guion_bytes": int(size), "guion_compress_ms": int(c_ms) / reps,
                        "guion_decode_of_reference_stream_ms": int(d_ms) / reps,
                        "guion_decode_of_own_stream_ms": int(own_ms) / reps})
            row["size_ratio"] = row["guion_bytes"] / row["reference_bytes"]
            row["compress_time_ratio"] = row["guion_compress_ms"] / max(row["reference_compress_ms"], 0.001)
            row["decode_time_ratio"] = row["guion_decode_of_reference_stream_ms"] / max(row["reference_decode_ms"], 0.001)
        entry["load_average_guion_start"] = started_load
        entry["load_average_end"] = os.getloadavg()
        entry["load_high"] = max(entry["load_average_start"][0], started_load[0], entry["load_average_end"][0]) > 6
        if args.before_guion:
            before = run_guion(args.before_guion, work,
                               guion_program(name, {6: frames[6]}, [6], args.rounds, reps, default_level_only=True),
                               env=dict(os.environ, GUION_STDLIB_ROOT=args.before_stdlib) if args.before_stdlib else None)
            level, size, c_ms, d_ms, own_ms = before.strip().split()
            entry["before_flate2_guion_level_6"] = {
                "bytes": int(size), "compress_ms": int(c_ms) / reps,
                "decode_of_reference_stream_ms": int(d_ms) / reps, "decode_of_own_stream_ms": int(own_ms) / reps}
        if args.flate2_bench:
            lines = sh([args.flate2_bench, str(work / name), str(args.rounds)]).strip().splitlines()
            entry["before_flate2_native"] = {
                int(a): {"bytes": int(b), "compress_ms": float(c), "decode_ms": float(d)}
                for a, b, c, d in (line.split() for line in lines)}
        results["inputs"][name] = entry
    results["guion_version"] = sh([args.guion, "--version"]).strip()
    pathlib.Path(args.out).write_text(json.dumps(results, indent=2) + "\n")
    for name, entry in results["inputs"].items():
        print(name, entry["bytes"], "load", [round(x, 2) for x in entry["load_average_start"]], "high" if entry["load_high"] else "")
        for level, row in entry["levels"].items():
            print(f"  L{level}: size {row['guion_bytes']} vs {row['reference_bytes']} ({row['size_ratio']:.4f}); "
                  f"compress {row['guion_compress_ms']:.1f} vs {row['reference_compress_ms']:.1f} ms ({row['compress_time_ratio']:.2f}x); "
                  f"decode {row['guion_decode_of_reference_stream_ms']:.1f} vs {row['reference_decode_ms']:.1f} ms ({row['decode_time_ratio']:.2f}x)")


if __name__ == "__main__":
    main()
