"""A million-row frame with a column of distinct texts in `frames` against pandas.

    python3 bench_text_forms.py [path-to-pandas-python]     # default .venv/bin/python3

Needs a release build (`cargo build --release -p guion-cli`, or `GUION=/path/to/guion`). Each lane is the median of
five calls after one warm-up call inside one process. Writes results_text_forms.json.
"""

import json
import os
import platform
import random
import statistics
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PROGRAMS = os.path.join(HERE, "programs_text_forms")
DATA = os.path.join(PROGRAMS, "data")
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.environ.get("GUION") or os.path.join(ROOT, "target", "release", "guion")
PANDAS_PYTHON = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, ".venv", "bin", "python3")


def run(command):
    done = subprocess.run(command, cwd=PROGRAMS, capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"{command} failed: {done.stdout}{done.stderr}")
    return done.stdout


def medians(output):
    samples = {}
    for line in output.splitlines():
        parts = line.split()
        if len(parts) == 2:
            samples.setdefault(parts[0], []).append(float(parts[1]))
    return {lane: statistics.median(times) for lane, times in samples.items()}


def prepare():
    os.makedirs(DATA, exist_ok=True)
    random.seed(7)
    with open(os.path.join(DATA, "hi.csv"), "w") as out:
        out.write("id,name,group,x\n")
        for row in range(1_000_000):
            out.write(f"{row},user-{random.randrange(10**9):09d}-{row},g{random.randrange(1000)},{random.random():.6f}\n")
    run([GUION, "update"])
    run([GUION, "run", "--allow-clock", "prepare.gu"])


def main():
    prepare()
    guion = medians(run([GUION, "run", "--allow-clock", "text_forms.gu"]))
    pandas = medians(run([PANDAS_PYTHON, "-I", "bench_pd.py"]))
    out = {"unit": "milliseconds: median of 5 calls after one warm-up",
           "machine": {"os": platform.platform()},
           "versions": {"guion": run([GUION, "--version"]).strip(),
                        "pandas": run([PANDAS_PYTHON, "-I", "-c", "import pandas; print(pandas.__version__)"]).strip()},
           "lanes": {lane: {"guion_ms": ms, "pandas_ms": pandas.get(lane)} for lane, ms in guion.items()}}
    with open(os.path.join(HERE, "results_text_forms.json"), "w") as f:
        json.dump(out, f, indent=2)
    for lane, times in out["lanes"].items():
        print(f"{lane:20s} guion {times['guion_ms']:8.1f} ms  pandas {times['pandas_ms']}")


main()
