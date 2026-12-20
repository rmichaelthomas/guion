"""Older Excel files and SAS files in `frames` against pandas: `.xls` (xlrd), `.xlsb` (pyxlsb) and `.sas7bdat`
(pandas' own reader, raw, RLE and RDC compressed).

    python3 bench_binary.py [path-to-pandas-python]     # default .venv/bin/python3

Needs a release build (`cargo build --release -p guion-cli`). Writes the files to `programs_binary/data` (a 40,000-row,
10-column workbook for each Excel format, written by xlwt and by `xlsbwriter.py`; a 150,000-row, 9-column data set
for SAS, written by `sasbdwriter.py`), then times each lane as the median of five calls inside one process after one
warm-up call, the whole run repeated 3 times. A lane's checksum (rows, sum and count of a column) must agree between
Guion and pandas or the run stops. Writes results_binary.json with every run, the machine and the versions.
"""

import datetime
import json
import os
import platform
import random
import statistics
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
PROGRAMS = os.path.join(HERE, "programs_binary")
DATA = os.path.join(PROGRAMS, "data")
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.environ.get("GUION", os.path.join(ROOT, "target", "release", "guion"))
PANDAS_PYTHON = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, ".venv", "bin", "python3")
RUNS = 3
LANES = {
    "read_xls": ("big.xls", "price"),
    "read_xlsb": ("big.xlsb", "price"),
    "read_sas7bdat_raw": ("sas_raw.sas7bdat", "a"),
    "read_sas7bdat_rle": ("sas_rle.sas7bdat", "a"),
    "read_sas7bdat_rdc": ("sas_rdc.sas7bdat", "a"),
}


def run(command):
    done = subprocess.run(command, cwd=PROGRAMS, capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"{command} failed: {done.stderr}")
    return done.stdout


def parse(output):
    lines = output.split()
    return {"samples_ms": [float(item) for item in lines[:5]], "median_ms": statistics.median(float(item) for item in lines[:5]),
            "checksum": {"rows": int(lines[5]), "sum": float(lines[6]), "count": int(lines[7])}}


def close(a, b):
    return abs(a - b) <= 1e-9 * max(1.0, abs(b))


def prepare():
    import xlwt
    from sasbdwriter import Column, Writer
    from xlsbwriter import boolean, isst, package, real, rk, sheet, styles
    os.makedirs(DATA, exist_ok=True)
    random.seed(1)
    words = ["alpha", "beta", "gamma", "delta", "epsilon", "zeta", "eta", "theta"]
    workbook = xlwt.Workbook()
    sheet_xls = workbook.add_sheet("Big")
    day = xlwt.easyxf(num_format_str="yyyy-mm-dd")
    names = ["id", "price", "qty", "name", "day", "flag", "note", "x", "y", "z"]
    for c, name in enumerate(names):
        sheet_xls.write(0, c, name)
    for r in range(1, 40001):
        sheet_xls.write(r, 0, r)
        sheet_xls.write(r, 1, round(random.random() * 1000, 2))
        sheet_xls.write(r, 2, random.randint(0, 50))
        sheet_xls.write(r, 3, random.choice(words) + str(random.randint(0, 500)))
        sheet_xls.write(r, 4, datetime.date(2000 + r % 20, 1 + r % 12, 1 + r % 28), day)
        sheet_xls.write(r, 5, bool(r % 2))
        sheet_xls.write(r, 6, "note %d" % (r % 977))
        sheet_xls.write(r, 7, random.random())
        sheet_xls.write(r, 8, r * 3)
        sheet_xls.write(r, 9, random.random() * 1e9)
    workbook.save(os.path.join(DATA, "big.xls"))
    random.seed(1)
    shared = names + [w + str(i) for w in words for i in range(500)] + ["note %d" % i for i in range(977)]
    rows = [(0, [isst(c, c) for c in range(10)])]
    for r in range(1, 40001):
        rows.append((r, [rk(0, r), real(1, round(random.random() * 1000, 2)), rk(2, random.randint(0, 50)), isst(3, 10 + random.randrange(4000)),
                         real(4, 36526 + r % 7000, 1), boolean(5, bool(r % 2)), isst(6, 4010 + r % 977), real(7, random.random()), rk(8, r * 3),
                         real(9, random.random() * 1e9)]))
    with open(os.path.join(DATA, "big.xlsb"), "wb") as f:
        f.write(package(["Big"], [sheet(rows, 10)], shared=shared, style_bytes=styles([(164, "yyyy-mm-dd")], [0, 164])))
    random.seed(3)
    columns = [Column("id", "n", 8), Column("a", "n", 8), Column("b", "n", 8), Column("c", "n", 5), Column("when", "n", 8, fmt="DATE"),
               Column("ts", "n", 8, fmt="DATETIME"), Column("city", "s", 16), Column("code", "s", 4), Column("note", "s", 24)]
    cities = ["Paris", "Berlin", "Madrid", "Rome", "Lisbon", "Oslo", "Vienna", "Prague"]
    table = []
    for i in range(150000):
        table.append([i, random.random() * 1000, None if i % 17 == 0 else random.gauss(0, 5), float(random.randint(0, 99999)), 15000 + i % 9000,
                      1.6e9 + i * 37.0, random.choice(cities), "C%03d" % (i % 300), "" if i % 11 == 0 else "note %d" % (i % 1000)])
    for name, kw in (("raw", {}), ("rle", {"compression": "RLE"}), ("rdc", {"compression": "RDC", "u64": True})):
        with open(os.path.join(DATA, "sas_%s.sas7bdat" % name), "wb") as f:
            f.write(Writer(columns, table, page_length=8192, **kw).build())


def version(command):
    return subprocess.run(command, capture_output=True, text=True).stdout.strip()


def main():
    prepare()
    run([GUION, "update"])
    results = {}
    for lane, (name, column) in LANES.items():
        path = os.path.join("data", name)
        guion_runs = [parse(run([GUION, "run", "--allow-clock", "read_binary.gu", path, column])) for _ in range(RUNS)]
        pandas_runs = [parse(run([PANDAS_PYTHON, "-I", "bench_pd.py", path, column])) for _ in range(RUNS)]
        reference = pandas_runs[0]["checksum"]
        for single in guion_runs + pandas_runs:
            check = single["checksum"]
            if (check["rows"], check["count"]) != (reference["rows"], reference["count"]) or not close(check["sum"], reference["sum"]):
                raise SystemExit(f"checksums differ for {lane}: {check} vs {reference}")
        results[lane] = {"guion_ms": statistics.median(r["median_ms"] for r in guion_runs), "pandas_ms": statistics.median(r["median_ms"] for r in pandas_runs),
                         "guion_runs": guion_runs, "pandas_runs": pandas_runs}
        results[lane]["pandas_over_guion"] = results[lane]["pandas_ms"] / results[lane]["guion_ms"]
    out = {"unit": "milliseconds per call: median of 5 calls after one warm-up, median of 3 runs",
           "machine": {"cpu": version(["sysctl", "-n", "machdep.cpu.brand_string"]), "os": platform.platform()},
           "versions": {"guion": version([GUION, "--version"]),
                        "pandas": version([PANDAS_PYTHON, "-I", "-c", "import pandas; print(pandas.__version__)"]),
                        "xlrd": version([PANDAS_PYTHON, "-I", "-c", "import xlrd; print(xlrd.__version__)"]),
                        "pyxlsb": version([PANDAS_PYTHON, "-I", "-c", "import pyxlsb; print(pyxlsb.__version__)"])},
           "file_bytes": {name: os.path.getsize(os.path.join(DATA, name)) for name in sorted(os.listdir(DATA))},
           "lanes": results}
    with open(os.path.join(HERE, "results_binary.json"), "w") as f:
        json.dump(out, f, indent=2)
    for lane, r in results.items():
        print("%-20s guion %8.1f ms  pandas %8.1f ms  pandas/guion %.2f" % (lane, r["guion_ms"], r["pandas_ms"], r["pandas_over_guion"]))


main()
