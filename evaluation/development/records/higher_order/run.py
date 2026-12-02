"""Higher-order operations and sorts over 1,000,000 records of scalars: Guion against CPython.

Usage: python3 run.py [trials] [output.json]
       GUION=/path/to/guion python3 run.py 7 results_before.json   (another build of the CLI)

Every workload builds 1,000,000 records `P(x, y)` and runs one operation (or four together) over
them; the Guion program (`<name>.gu`) and the CPython program (`<name>.py`, a list of dataclasses
and the usual comprehensions, `functools.reduce` and `sorted(key=...)`) print the same checksum,
and the run stops if they differ. `build` only builds the list, so (a workload's time - the `build`
time) is what its operation costs, building included in both languages.

Each trial runs every lane of every workload once, in a shuffled order (seed 2026), with
`guion run --no-cache` (compilation included) or `python3 -I`, and records wall time. The report
holds the median of each lane and the paired ratio guion / cpython (the median of the per-trial
ratios), with a 95% bootstrap interval of that median.
"""

import json
import os
import platform
import random
import shutil
import statistics
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", "..", ".."))
GUION = os.environ.get("GUION", os.path.join(ROOT, "target", "release", "guion"))
WORKLOADS = ["build", "map", "filter", "fold", "sort_by_key", "sort_by_int_key", "all_four"]


def run(command):
    start = time.perf_counter()
    done = subprocess.run(command, cwd=HERE, capture_output=True, text=True)
    elapsed = time.perf_counter() - start
    if done.returncode != 0:
        raise SystemExit(f"{command} failed: {done.stderr}")
    return elapsed, done.stdout.split()


def find_python():
    done = subprocess.run(["uv", "python", "find", "3.14.7"], capture_output=True, text=True)
    if done.returncode == 0 and done.stdout.strip():
        return done.stdout.strip(), "uv python find 3.14.7"
    return shutil.which("python3"), "system python3 (uv could not find 3.14.7)"


def bootstrap_median(values, rng, rounds=2000):
    medians = sorted(
        statistics.median(rng.choices(values, k=len(values))) for _ in range(rounds)
    )
    return medians[int(rounds * 0.025)], medians[int(rounds * 0.975)]


def main():
    trials = int(sys.argv[1]) if len(sys.argv) > 1 else 7
    output = sys.argv[2] if len(sys.argv) > 2 else os.path.join(HERE, "results.json")
    python, python_source = find_python()
    lanes = {}
    for name in WORKLOADS:
        lanes[(name, "guion")] = [GUION, "run", "--no-cache", f"{name}.gu"]
        lanes[(name, "cpython")] = [python, "-I", f"{name}.py"]
    samples = {lane: [] for lane in lanes}
    rng = random.Random(2026)
    for trial in range(trials):
        order = list(lanes)
        rng.shuffle(order)
        outputs = {}
        for lane in order:
            elapsed, values = run(lanes[lane])
            samples[lane].append(elapsed)
            outputs.setdefault(lane[0], {})[lane[1]] = values
        for name, by_lane in outputs.items():
            if by_lane["guion"] != by_lane["cpython"]:
                raise SystemExit(f"output mismatch in {name}: {by_lane}")
        print(f"trial {trial + 1}/{trials} done", file=sys.stderr)
    summary = {}
    for name in WORKLOADS:
        guion, cpython = samples[(name, "guion")], samples[(name, "cpython")]
        ratios = [g / c for g, c in zip(guion, cpython)]
        low, high = bootstrap_median(ratios, rng)
        summary[name] = {
            "guion_median_seconds": statistics.median(guion),
            "cpython_median_seconds": statistics.median(cpython),
            "ratio_guion_over_cpython": statistics.median(ratios),
            "ratio_ci95": [low, high],
        }
    report = {
        "schema": "guion-records-higher-order-benchmark/v1",
        "records": 1000000,
        "trials": trials,
        "machine": {
            "platform": platform.platform(),
            "machine": platform.machine(),
            "memory_bytes": int(subprocess.run(["sysctl", "-n", "hw.memsize"],
                                               capture_output=True, text=True).stdout),
        },
        "guion": subprocess.run([GUION, "--version"], capture_output=True, text=True).stdout.strip(),
        "cpython": {"path": python, "found_with": python_source},
        "summary": summary,
        "samples_seconds": {f"{name}/{kind}": values for (name, kind), values in samples.items()},
    }
    with open(output, "w") as handle:
        json.dump(report, handle, indent=2)
        handle.write("\n")
    for name, entry in summary.items():
        print(f"{name:<16} guion {entry['guion_median_seconds']:.3f}s  "
              f"cpython {entry['cpython_median_seconds']:.3f}s  "
              f"ratio {entry['ratio_guion_over_cpython']:.2f} "
              f"[{entry['ratio_ci95'][0]:.2f}, {entry['ratio_ci95'][1]:.2f}]")


if __name__ == "__main__":
    main()
