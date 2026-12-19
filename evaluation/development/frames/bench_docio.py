"""The document formats of `frames` against pandas: xlsx, SQL, XML, HTML and filtered Parquet, output-checked.

    python3 bench_docio.py [path-to-pandas-python]     # default .venv/bin/python3

Needs the release CLI (target/release/guion) and the files programs/data/rows.csv writes (`python3 generate.py`).
setup() writes programs_docio/data: a 100,000-row, 10-column table as xlsx, XML, HTML and Parquet, and the
1,000,000-row benchmark CSV as SQLite and Parquet. The two programs run three times each, in turn; the median of
the three medians is kept. The checksums must match within a relative 1e-6 or the run stops.
Writes results_docio.json.
"""

import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import warnings

import numpy as np
import pandas as pd

warnings.filterwarnings("ignore")
HERE = os.path.dirname(os.path.abspath(__file__))
PROGRAMS = os.path.join(HERE, "programs_docio")
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.environ.get("GUION") or os.path.join(ROOT, "target", "release", "guion")
PANDAS_PYTHON = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, ".venv", "bin", "python3")
RUNS = 3


def setup():
    data = os.path.join(PROGRAMS, "data")
    os.makedirs(data, exist_ok=True)
    if not os.path.exists(os.path.join(data, "wide.xlsx")):
        rng = np.random.default_rng(7)
        n = 100_000
        wide = pd.DataFrame({f"c{i}": rng.integers(0, 1_000_000, n) for i in range(4)})
        for i in range(4):
            wide[f"f{i}"] = np.round(rng.normal(size=n) * 1000, 3)
        wide["s0"] = ["name%d" % v for v in rng.integers(0, 5000, n)]
        wide["s1"] = ["g%d" % v for v in rng.integers(0, 50, n)]
        wide.to_parquet(os.path.join(data, "wide.parquet"))
        wide.to_excel(os.path.join(data, "wide.xlsx"), index=False)
        wide.to_xml(os.path.join(data, "wide.xml"), index=False)
        wide.to_html(os.path.join(data, "wide.html"), index=False)
    if not os.path.exists(os.path.join(data, "rows.sqlite")):
        source = os.path.join(HERE, "programs", "data", "rows.csv")
        if not os.path.exists(source):
            raise SystemExit("run `python3 generate.py` first")
        rows = pd.read_csv(source)
        rows.to_parquet(os.path.join(data, "rows.parquet"))
        import sqlite3

        con = sqlite3.connect(os.path.join(data, "rows.sqlite"))
        rows.to_sql("rows", con, index=False)
        con.close()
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


def main():
    setup()
    guion_runs, pandas_runs = [], []
    for _ in range(RUNS):
        guion_runs.append(run([GUION, "run", "--allow-clock", "docio.gu"]))
        pandas_runs.append(run([PANDAS_PYTHON, "-I", "docio_pd.py"]))
        print(f"run {len(guion_runs)}/{RUNS} done", file=sys.stderr)
    summary = {}
    for label in guion_runs[0]:
        g = statistics.median(r[label][0] for r in guion_runs)
        p = statistics.median(r[label][0] for r in pandas_runs)
        a, b = guion_runs[0][label][1], pandas_runs[0][label][1]
        if abs(a - b) > 1e-6 * max(1.0, abs(b)):
            raise SystemExit(f"checksums differ for {label}: guion {a} pandas {b}")
        summary[label] = {"guion_ms": g, "pandas_ms": p, "guion_over_pandas": g / p, "checksum": b}
        print(f"{label:18s} guion {g:10.1f} ms   pandas {p:10.1f} ms   x{g / p:.2f}")
    with open(os.path.join(HERE, "results_docio.json"), "w") as out:
        json.dump({"platform": platform.platform(), "runs": RUNS, "lanes": summary}, out, indent=2)


main()
