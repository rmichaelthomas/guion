"""The heavier `frames` operations against pandas on 1,000,000 rows, output-checked.

    python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
    python3 bench_breadth.py [path-to-pandas-python]     # default .venv/bin/python3

Reads programs_breadth/data (a copy of programs/data/rows.csv and lookup.csv; `python3
generate.py` writes the originals). Each lane of programs_breadth/breadth.gu and
breadth_pd.py times one call in process, after one warm-up call: the median of seven calls
(three for `parse_timestamp`, which is slow). The two programs run three times each, in
turn, and the median of the three medians is kept. A Guion checksum must match pandas'
within a relative 1e-6 (sums of floats are added in different orders), and every
row of the JSONL file `frame_write_jsonl` writes must parse to the same object, with the keys in
the same order, as the row pandas writes, or the run stops (the text of a float under 1e-4
differs: `6.1e-05` against `0.000061`).
Writes results_breadth.json. `LANE=write_jsonl python3 bench_breadth.py ...` times only that
lane (both programs, three runs) and replaces its entry in the existing results file.
"""

import json
import os
import platform
import shutil
import statistics
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PROGRAMS = os.path.join(HERE, "programs_breadth")
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.environ.get("GUION") or os.path.join(ROOT, "target", "release", "guion")
PANDAS_PYTHON = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, ".venv", "bin", "python3")
RUNS = 3


def setup():
    data = os.path.join(PROGRAMS, "data")
    os.makedirs(data, exist_ok=True)
    for name in ("rows.csv", "lookup.csv"):
        source = os.path.join(HERE, "programs", "data", name)
        if not os.path.exists(source):
            raise SystemExit("run `python3 generate.py` first")
        if not os.path.exists(os.path.join(data, name)):
            shutil.copy(source, os.path.join(data, name))
    if not os.path.exists(os.path.join(PROGRAMS, "guion.lock")):
        package = os.path.join(ROOT, "packages", "frames")
        subprocess.run([GUION, "add", "frames", "--path", package, "--approve-capabilities"], cwd=PROGRAMS, check=True)
    else:
        subprocess.run([GUION, "update"], cwd=PROGRAMS, check=True, capture_output=True)


def run(command):
    done = subprocess.run(command, cwd=PROGRAMS, capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"{command} failed: {done.stderr}")
    found = {}
    for line in done.stdout.splitlines():
        label, ms, check = line.split()
        found[label] = (float(ms), float(check))
    return found


def check_jsonl():
    """Every line of the two JSONL files must parse to the same object. Returns how many lines
    differ as text: Guion writes a float under 1e-4 in exponent form (`6.1e-05`), pandas in
    full (`0.000061`), and both are the same JSON number."""
    differ = 0
    with open(os.path.join(PROGRAMS, "out_guion.jsonl")) as a, open(os.path.join(PROGRAMS, "out_pandas.jsonl")) as b:
        for line_a, line_b in zip(a, b):
            if line_a != line_b:
                differ += 1
                if json.loads(line_a) != json.loads(line_b) or list(json.loads(line_a)) != list(json.loads(line_b)):
                    raise SystemExit(f"frame_write_jsonl and pandas to_json wrote different rows: {line_a} vs {line_b}")
        if a.readline() or b.readline():
            raise SystemExit("the JSONL files have different lengths")
    return differ


def main():
    only = os.environ.get("LANE")
    setup()
    guion_runs, pandas_runs = [], []
    for _ in range(RUNS):
        guion_runs.append(run([GUION, "run", "--allow-clock", "breadth.gu"]))
        pandas_runs.append(run([PANDAS_PYTHON, "-I", "breadth_pd.py"]))
        print(f"run {len(guion_runs)}/{RUNS} done", file=sys.stderr)
    texts_differ = check_jsonl() if only in (None, "write_jsonl") else 0
    labels = list(guion_runs[0])
    summary = {}
    for label in labels:
        g = statistics.median(r[label][0] for r in guion_runs)
        p = statistics.median(r[label][0] for r in pandas_runs)
        a, b = guion_runs[0][label][1], pandas_runs[0][label][1]
        if abs(a - b) > 1e-6 * max(1.0, abs(b)):
            raise SystemExit(f"checksums differ for {label}: guion {a} pandas {b}")
        summary[label] = {
            "guion_ms": g,
            "pandas_ms": p,
            "guion_over_pandas": g / p,
            "checksum": b,
            "guion_runs_ms": [r[label][0] for r in guion_runs],
            "pandas_runs_ms": [r[label][0] for r in pandas_runs],
        }
    report = {
        "schema": "guion-frame-breadth-benchmarks/v1",
        "rows": 1000000,
        "unit": "milliseconds per call, in process: median of 7 calls (3 for parse_timestamp) after a warm-up, median of 3 runs",
        "machine": {"platform": platform.platform(), "processor": platform.processor()},
        "pandas": subprocess.run(
            [PANDAS_PYTHON, "-I", "-c", "import pandas, numpy; print(pandas.__version__, numpy.__version__)"],
            capture_output=True, text=True,
        ).stdout.strip(),
        "guion": subprocess.run([GUION, "--version"], capture_output=True, text=True).stdout.strip(),
        "jsonl_rows_equal_as_json": True,
        "jsonl_lines_differing_as_text": texts_differ,
        "summary": summary,
    }
    results = os.path.join(HERE, "results_breadth.json")
    if only:
        with open(results) as previous:
            merged = json.load(previous)
        merged["summary"].update(summary)
        if only == "write_jsonl":
            merged["jsonl_lines_differing_as_text"] = texts_differ
        merged.setdefault("remeasured", {})[only] = {"guion": report["guion"], "pandas": report["pandas"]}
        report = merged
        summary = report["summary"]
    with open(results, "w") as out:
        json.dump(report, out, indent=2)
        out.write("\n")
    for label, entry in summary.items():
        print(f"{label:<18} guion {entry['guion_ms']:>10.1f}  pandas {entry['pandas_ms']:>9.1f}  ratio {entry['guion_over_pandas']:>7.2f}")


if __name__ == "__main__":
    main()
