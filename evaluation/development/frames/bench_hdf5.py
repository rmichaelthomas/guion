"""HDF5 files in `frames` against pandas (PyTables) on the seeded 1,000,000-row dataset of generate.py.

    python3 generate.py
    python3 bench_hdf5.py [path-to-pandas-python]     # default .venv/bin/python3
    GUION=/path/to/guion python3 bench_hdf5.py        # default: target/release/guion of the repository

Needs a release build (`cargo build --release -p guion-cli`) and programs/data/rows.csv copied to programs_hdf5/data. Times, each as the
median of 7 calls inside one process after one warm-up call, the whole run repeated 3 times: the reads `read_fixed`, `read_table`,
`read_table_zlib` (compression level 5) and `read_where` (a table with data columns, 1% of the rows by `id`), and the writes
`write_fixed`, `write_table` (pandas with its default `index=True`, which makes PyTables' own column index), `write_table_noindex`
(`index=False`) and `write_table_zlib`; each against `pandas.read_hdf` / `DataFrame.to_hdf`. Every lane prints a checksum (rows, sum and
count of `x`, sum of `id`) that must agree. Writes results_hdf5.json, and the report names the worst lane.
"""

import json
import os
import platform
import statistics
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PROGRAMS = os.path.join(HERE, "programs_hdf5")
DATA = os.path.join(PROGRAMS, "data")
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.environ.get("GUION", os.path.join(ROOT, "target", "release", "guion"))
PANDAS_PYTHON = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, ".venv", "bin", "python3")
RUNS = 3
OPTS = 'HdfWriteOptions("{fmt}", "w", false, {dc}, {level}, "zlib", hdf_write_options().min_itemsize, "", false, true, "UTF-8", "strict", false)'
READS = {
    "read_fixed": 'frame_read_hdf("data/fixed.h5", "rows")',
    "read_table": 'frame_read_hdf("data/table.h5", "rows")',
    "read_table_zlib": 'frame_read_hdf("data/table_zlib.h5", "rows")',
    "read_where": 'frame_read_hdf_where("data/table_dc.h5", "rows", "id >= 400000 & id < 410000")',
}
WRITES = {
    "write_fixed": 'frame_write_hdf_with(frame, "data/out_guion_fixed.h5", "rows", ' + OPTS.format(fmt="fixed", dc="[]", level=0) + ")",
    "write_table": 'frame_write_hdf_with(frame, "data/out_guion_table.h5", "rows", ' + OPTS.format(fmt="table", dc="[]", level=0) + ")",
    "write_table_noindex": 'frame_write_hdf_with(frame, "data/out_guion_table2.h5", "rows", ' + OPTS.format(fmt="table", dc="[]", level=0) + ")",
    "write_table_zlib": 'frame_write_hdf_with(frame, "data/out_guion_zlib.h5", "rows", ' + OPTS.format(fmt="table", dc="[]", level=5) + ")",
}


def program(lane):
    if lane in READS:
        work = f"unwrap({READS[lane]})"
        body = f"""    var frame = {work}
    var round = 0
    while round < 7:
        let start = unix_time_ms()
        set frame = {work}
        print(unix_time_ms() - start)
        set round = round + 1
"""
    else:
        work = "unwrap(" + WRITES[lane] + ")"
        body = f"""    let frame = unwrap(frame_read_csv("data/rows.csv"))
    let warm = {work}
    var round = 0
    while round < 7:
        let start = unix_time_ms()
        let done = {work}
        print(unix_time_ms() - start)
        set round = round + 1
"""
    tail = """    let x = unwrap(frame_column(frame, "x"))
    print(frame_rows(frame))
    print(column_sum(x))
    print(column_count(x))
    let id = unwrap(frame_column(frame, "id"))
    print(array_sum(column_ints(id)))
"""
    return 'import "pkg:frames/src/lib.gu"\n\nfn main() -> Unit:\n' + body + tail


PD = '''
import sys, time, warnings
import pandas as pd
warnings.simplefilter("ignore")
lane = sys.argv[1]
READ = {
    "read_fixed": lambda: pd.read_hdf("data/fixed.h5", "rows"),
    "read_table": lambda: pd.read_hdf("data/table.h5", "rows"),
    "read_table_zlib": lambda: pd.read_hdf("data/table_zlib.h5", "rows"),
    "read_where": lambda: pd.read_hdf("data/table_dc.h5", "rows", where="id >= 400000 & id < 410000"),
}
WRITE = {
    "write_fixed": lambda f: f.to_hdf("data/out_pandas_fixed.h5", key="rows", mode="w", format="fixed"),
    "write_table": lambda f: f.to_hdf("data/out_pandas_table.h5", key="rows", mode="w", format="table"),
    "write_table_noindex": lambda f: f.to_hdf("data/out_pandas_table2.h5", key="rows", mode="w", format="table", index=False),
    "write_table_zlib": lambda f: f.to_hdf("data/out_pandas_zlib.h5", key="rows", mode="w", format="table", complevel=5, complib="zlib"),
}
if lane in WRITE:
    frame = pd.read_csv("data/rows.csv")
    WRITE[lane](frame)
    for _ in range(7):
        start = time.perf_counter(); WRITE[lane](frame); print(round((time.perf_counter() - start) * 1000))
else:
    frame = READ[lane]()
    for _ in range(7):
        start = time.perf_counter(); frame = READ[lane](); print(round((time.perf_counter() - start) * 1000))
print(len(frame)); print(repr(float(frame["x"].sum()))); print(int(frame["x"].count())); print(int(frame["id"].sum()))
'''


def run(command):
    done = subprocess.run(command, cwd=PROGRAMS, capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"{command} failed: {done.stderr}")
    return done.stdout


def parse(output):
    lines = output.split()
    samples = [float(item) for item in lines[:7]]
    rows, total, count, ids = lines[7:11]
    return {"samples_ms": samples, "median_ms": statistics.median(samples),
            "checksum": {"rows": int(rows), "x_sum": float(total), "x_count": int(count), "id_sum": int(ids)}}


def close(a, b):
    return abs(a - b) <= 1e-9 * max(1.0, abs(b))


def version(command):
    return subprocess.run(command, capture_output=True, text=True).stdout.strip()


def main():
    os.makedirs(DATA, exist_ok=True)
    if not os.path.exists(os.path.join(DATA, "rows.csv")):
        raise SystemExit("copy programs/data/rows.csv into programs_hdf5/data first")
    run([PANDAS_PYTHON, "-I", "-c",
         "import pandas as pd\n"
         "f = pd.read_csv('data/rows.csv')\n"
         "f.to_hdf('data/fixed.h5', key='rows', mode='w', format='fixed')\n"
         "f.to_hdf('data/table.h5', key='rows', mode='w', format='table', index=False)\n"
         "f.to_hdf('data/table_zlib.h5', key='rows', mode='w', format='table', index=False, complevel=5, complib='zlib')\n"
         "f.to_hdf('data/table_dc.h5', key='rows', mode='w', format='table', index=False, data_columns=['id'])\n"])
    with open(os.path.join(PROGRAMS, "bench_pd.py"), "w") as handle:
        handle.write(PD)
    lanes = list(READS) + list(WRITES)
    for lane in lanes:
        with open(os.path.join(PROGRAMS, lane + ".gu"), "w") as handle:
            handle.write(program(lane))
    run([GUION, "update"])
    results = {}
    for lane in lanes:
        guion_runs = [parse(run([GUION, "run", "--allow-clock", lane + ".gu"])) for _ in range(RUNS)]
        pandas_runs = [parse(run([PANDAS_PYTHON, "-I", "bench_pd.py", lane])) for _ in range(RUNS)]
        reference = pandas_runs[0]["checksum"]
        for single in guion_runs + pandas_runs:
            check = single["checksum"]
            if (check["rows"], check["x_count"], check["id_sum"]) != (reference["rows"], reference["x_count"], reference["id_sum"]) or not close(check["x_sum"], reference["x_sum"]):
                raise SystemExit(f"checksums differ for {lane}: {check} vs {reference}")
        results[lane] = {"guion_ms": statistics.median(r["median_ms"] for r in guion_runs),
                         "pandas_ms": statistics.median(r["median_ms"] for r in pandas_runs),
                         "guion_runs": guion_runs, "pandas_runs": pandas_runs}
        results[lane]["guion_over_pandas"] = results[lane]["guion_ms"] / results[lane]["pandas_ms"]
        print(f"{lane:20} guion {results[lane]['guion_ms']:8.1f} ms   pandas {results[lane]['pandas_ms']:8.1f} ms   ratio {results[lane]['guion_over_pandas']:.2f}", flush=True)
    worst = max(results, key=lambda lane: results[lane]["guion_over_pandas"])
    print(f"worst lane: {worst} at {results[worst]['guion_over_pandas']:.2f} times pandas")
    out = {"rows": 1000000, "unit": "milliseconds per call: median of 7 calls after one warm-up, median of 3 runs",
           "machine": {"cpu": version(["sysctl", "-n", "machdep.cpu.brand_string"]), "os": platform.platform()},
           "versions": {"guion": version([GUION, "--version"]),
                        "pandas": version([PANDAS_PYTHON, "-I", "-c", "import pandas; print(pandas.__version__)"]),
                        "tables": version([PANDAS_PYTHON, "-I", "-c", "import tables; print(tables.__version__)"])},
           "worst_lane": worst, "lanes": results}
    with open(os.path.join(HERE, "results_hdf5.json"), "w") as handle:
        json.dump(out, handle, indent=2)
        handle.write("\n")


if __name__ == "__main__":
    main()
