"""Records in machine code: `utc_datetime` (std:time) from an interpreter caller and a
machine-code caller, with CPython's datetime for reference.

Usage: python3 run.py [trials] [output.json]

Lanes (each calls utc_datetime 1,000,000 times and prints the same checksum):
  vm_caller      main stays on the interpreter, every call enters machine code
  native_caller  the loop and the call are both machine code
  cpython        datetime arithmetic in CPython (no record is built; this is the reference)
Each trial runs every lane once in a shuffled order (seed 2026) with `guion run --no-cache`
and records wall time. A startup baseline (the same program with 1 iteration) is measured
the same way, and ns per call is (median of full run - median of baseline) / 1,000,000.
Outputs must be equal across lanes or the run stops.
"""

import json
import os
import platform
import random
import re
import shutil
import statistics
import subprocess
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.path.join(ROOT, "target", "release", "guion")
CALLS = 1000000


def run(command, cwd):
    start = time.perf_counter()
    done = subprocess.run(command, cwd=cwd, capture_output=True, text=True)
    elapsed = time.perf_counter() - start
    if done.returncode != 0:
        raise SystemExit(f"{command} failed: {done.stderr}")
    return elapsed, done.stdout.split()


def find_python():
    done = subprocess.run(["uv", "python", "find", "3.14.7"], capture_output=True, text=True)
    if done.returncode == 0 and done.stdout.strip():
        return done.stdout.strip(), "uv python find 3.14.7"
    return shutil.which("python3"), "system python3 (uv could not find 3.14.7)"


def main():
    trials = int(sys.argv[1]) if len(sys.argv) > 1 else 9
    output = sys.argv[2] if len(sys.argv) > 2 else os.path.join(HERE, "results.json")
    python, python_source = find_python()
    scratch = tempfile.mkdtemp(prefix="records-bench-")
    commands = {}
    baseline = {}
    for lane, source in (("vm_caller", "vm_caller.gu"), ("native_caller", "native_caller.gu"),
                         ("cpython", "python_caller.py")):
        text = open(os.path.join(HERE, source)).read()
        tiny = re.sub(r"1000000\)|< 1000000|range\(1000000\)",
                      lambda m: m.group(0).replace("1000000", "1"), text)
        assert tiny != text
        name = source
        with open(os.path.join(scratch, name), "w") as handle:
            handle.write(tiny)
        full = ([python, "-I", source] if source.endswith(".py")
                else [GUION, "run", "--no-cache", source])
        commands[lane] = (full, HERE)
        baseline[lane] = (([python, "-I", name] if source.endswith(".py")
                           else [GUION, "run", "--no-cache", name]), scratch)
    samples = {lane: [] for lane in commands}
    base_samples = {lane: [] for lane in commands}
    rng = random.Random(2026)
    for trial in range(trials):
        order = [(lane, False) for lane in commands] + [(lane, True) for lane in commands]
        rng.shuffle(order)
        outputs = {}
        for lane, tiny in order:
            command, cwd = (baseline if tiny else commands)[lane]
            elapsed, values = run(command, cwd)
            (base_samples if tiny else samples)[lane].append(elapsed)
            if not tiny:
                outputs[lane] = values
        if len({tuple(v) for v in outputs.values()}) != 1:
            raise SystemExit(f"output mismatch: {outputs}")
        print(f"trial {trial + 1}/{trials} done", file=sys.stderr)
    shutil.rmtree(scratch)
    summary = {}
    for lane in commands:
        full = statistics.median(samples[lane])
        base = statistics.median(base_samples[lane])
        summary[lane] = {"median_seconds": full, "startup_seconds": base,
                         "ns_per_call": (full - base) / CALLS * 1e9}
    report = {
        "schema": "guion-records-benchmark/v1",
        "calls": CALLS,
        "trials": trials,
        "machine": {"platform": platform.platform(), "machine": platform.machine(),
                    "memory_bytes": int(subprocess.run(["sysctl", "-n", "hw.memsize"],
                                                       capture_output=True, text=True).stdout)},
        "guion": subprocess.run([GUION, "--version"], capture_output=True, text=True).stdout.strip(),
        "cpython": {"path": python, "found_with": python_source},
        "summary": summary,
        "samples_seconds": samples,
        "startup_samples_seconds": base_samples,
    }
    with open(output, "w") as handle:
        json.dump(report, handle, indent=2)
        handle.write("\n")
    for lane, entry in summary.items():
        print(f"{lane:<14} {entry['median_seconds']:.3f}s  startup {entry['startup_seconds']:.3f}s  "
              f"{entry['ns_per_call']:.0f} ns/call")


if __name__ == "__main__":
    main()
