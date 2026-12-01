"""Function values and higher-order operations: closure, loop and CPython lanes.

Usage: python3 run.py [trials] [output.json]

Each workload directory holds `closure.gu` (function values / higher-order operations),
`loop.gu` (the same result from hand-written `while` loops) and `closure.py` (idiomatic
CPython). Protocol as in the interpreters kit: every trial runs each lane of each workload
once, in a shuffled order (seed 2026), and records end-to-end wall time with
`guion run --no-cache`. Every lane's output must equal the CPython lane's exactly or the run
stops. CPython is found with `uv python find 3.14.7`; if uv cannot find it the system
`python3` is used and that is recorded. Nothing is installed here.
"""

import importlib.util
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
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.path.join(ROOT, "target", "release", "guion")
ARRAYS = os.path.join(HERE, "..", "arrays")
WORKLOADS = ["map_fold", "filter", "any_all", "call_fn", "sort_by_key", "sort_by",
             "parallel_map"]
LANES = ["closure", "loop", "cpython"]


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


bootstrap_median_ci = load("arrays_run", os.path.join(ARRAYS, "run.py")).bootstrap_median_ci


def find_python():
    done = subprocess.run(["uv", "python", "find", "3.14.7"], capture_output=True, text=True)
    if done.returncode == 0 and done.stdout.strip():
        return done.stdout.strip(), "uv python find 3.14.7"
    return shutil.which("python3"), "system python3 (uv could not find 3.14.7)"


def run(command, cwd):
    start = time.perf_counter()
    done = subprocess.run(command, cwd=cwd, capture_output=True, text=True)
    elapsed = time.perf_counter() - start
    if done.returncode != 0:
        raise SystemExit(f"{command} failed: {done.stderr}")
    return elapsed, done.stdout.split()


def main():
    trials = int(sys.argv[1]) if len(sys.argv) > 1 else 7
    output = sys.argv[2] if len(sys.argv) > 2 else os.path.join(HERE, "results.json")
    python, python_source = find_python()
    python_version = subprocess.run([python, "-c", "import sys; print(sys.version)"],
                                    capture_output=True, text=True).stdout.strip()
    commands = {}
    for w in WORKLOADS:
        d = os.path.join(HERE, w)
        commands[w] = {"closure": ([GUION, "run", "--no-cache", "closure.gu"], d),
                       "loop": ([GUION, "run", "--no-cache", "loop.gu"], d),
                       "cpython": ([python, "-I", "closure.py"], d)}
    samples = {w: {lane: [] for lane in LANES} for w in WORKLOADS}
    order_rng = random.Random(2026)
    for trial in range(trials):
        order = [(w, lane) for w in WORKLOADS for lane in LANES]
        order_rng.shuffle(order)
        outputs = {}
        for w, lane in order:
            command, cwd = commands[w][lane]
            elapsed, values = run(command, cwd)
            samples[w][lane].append(elapsed)
            outputs[(w, lane)] = values
        for w in WORKLOADS:
            for lane in ("closure", "loop"):
                if outputs[(w, lane)] != outputs[(w, "cpython")]:
                    raise SystemExit(f"output mismatch in {w}/{lane}: "
                                     f"{outputs[(w, lane)]} vs cpython {outputs[(w, 'cpython')]}")
        print(f"trial {trial + 1}/{trials} done", file=sys.stderr)

    summary = {}
    for w, lane_samples in samples.items():
        entry = {"median_seconds": {l: statistics.median(v) for l, v in lane_samples.items()}}
        for other in ("loop", "cpython"):
            ratios = [c / o for c, o in zip(lane_samples["closure"], lane_samples[other])]
            low, high = bootstrap_median_ci(ratios)
            entry[f"closure_over_{other}"] = {"median": statistics.median(ratios),
                                              "ci95": [low, high]}
        summary[w] = entry

    report = {
        "schema": "guion-closures-comparison/v1",
        "trials": trials,
        "machine": {"platform": platform.platform(), "processor": platform.processor(),
                    "machine": platform.machine(),
                    "memory_bytes": int(subprocess.run(["sysctl", "-n", "hw.memsize"],
                                                       capture_output=True, text=True).stdout)},
        "guion": subprocess.run([GUION, "--version"], capture_output=True, text=True)
        .stdout.strip(),
        "cpython": {"path": python, "found_with": python_source, "version": python_version},
        "summary": summary,
        "samples_seconds": samples,
    }
    with open(output, "w") as handle:
        json.dump(report, handle, indent=2)
        handle.write("\n")
    for w, entry in summary.items():
        line = f"{w:<12}"
        for lane, sec in entry["median_seconds"].items():
            line += f" {lane} {sec:.3f}"
        for key in ("closure_over_loop", "closure_over_cpython"):
            v = entry[key]
            line += f"  {key[8:]} {v['median']:.2f} ({v['ci95'][0]:.2f}-{v['ci95'][1]:.2f})"
        print(line)


if __name__ == "__main__":
    main()
