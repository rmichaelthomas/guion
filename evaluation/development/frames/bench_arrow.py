"""Arrow IPC and Feather in `frames` against pandas/pyarrow on the seeded 1,000,000-row dataset of generate.py.

    python3 generate.py
    python3 bench_arrow.py [path-to-pandas-python]     # default .venv/bin/python3

Needs a release build (`cargo build --release -p guion-cli`). Times, each as the median of 7 calls inside one process
after one warm-up call, the whole run repeated 3 times: `read_feather` (LZ4 body, the Feather default),
`read_feather_zstd`, `read_feather_none`, `read_ipc_stream` and the writes `write_feather` (LZ4), `write_feather_none`
and `write_ipc_stream`; each against `pandas.read_feather` / `DataFrame.to_feather` (the comparison a user makes) and, listed separately, against pyarrow's own table functions. Every lane prints a
checksum (rows, sum and count of `x`, sum of `id`) that must agree. Writes results_arrow.json.
"""

import json
import os
import platform
import statistics
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PROGRAMS = os.path.join(HERE, "programs_arrow")
DATA = os.path.join(PROGRAMS, "data")
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.environ.get("GUION") or os.path.join(ROOT, "target", "release", "guion")
PANDAS_PYTHON = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, ".venv", "bin", "python3")
RUNS = 3
READS = {
    "read_feather": ("rows.lz4.feather", 'frame_read_feather("data/rows.lz4.feather")'),
    "read_feather_zstd": ("rows.zstd.feather", 'frame_read_feather("data/rows.zstd.feather")'),
    "read_feather_none": ("rows.none.feather", 'frame_read_feather("data/rows.none.feather")'),
    "read_ipc_stream": ("rows.arrows", 'frame_read_arrow_stream(unwrap(read_bytes("data/rows.arrows")))'),
}
WRITES = {
    "write_feather": 'frame_write_feather(frame, "data/out_guion.lz4.feather", "lz4")',
    "write_feather_none": 'frame_write_feather(frame, "data/out_guion.none.feather", "none")',
    "write_ipc_stream": 'write_bytes("data/out_guion.arrows", unwrap(frame_write_arrow_stream(frame)))',
}


def program(lane):
    if lane in READS:
        load = READS[lane][1]
        work = f"unwrap({load})"
        setup = ""
    else:
        work = "unwrap(" + WRITES[lane] + ")"
        setup = 'let frame = unwrap(frame_read_csv("data/rows.csv"))\n    '
    if lane in READS:
        body = f"""    var frame = {work}
    var round = 0
    while round < 7:
        let start = unix_time_ms()
        set frame = {work}
        print(unix_time_ms() - start)
        set round = round + 1
"""
    else:
        body = f"""    {setup}let warm = {work}
    var round = 0
    while round < 7:
        let start = unix_time_ms()
        let done = {work}
        print(unix_time_ms() - start)
        set round = round + 1
"""
        if lane == "write_ipc_stream":
            pass
    tail = """    let x = unwrap(frame_column(frame, "x"))
    print(frame_rows(frame))
    print(column_sum(x))
    print(column_count(x))
    print(array_sum(column_ints(unwrap(frame_column(frame, "id")))))
"""
    return 'import "pkg:frames/src/lib.gu"\n\nfn main() -> Unit:\n' + body + tail


PD = '''
import sys, time
import pandas as pd
import pyarrow as pa
import pyarrow.feather as feather
import pyarrow.ipc as ipc
lane, mode = sys.argv[1], sys.argv[2]   # mode: pandas (the comparison a user makes) or pyarrow (tables, no pandas)
PATH = {"read_feather": "data/rows.lz4.feather", "read_feather_zstd": "data/rows.zstd.feather", "read_feather_none": "data/rows.none.feather"}
def load():
    if lane in PATH:
        return pd.read_feather(PATH[lane]) if mode == "pandas" else feather.read_table(PATH[lane])
    table = ipc.open_stream("data/rows.arrows").read_all()
    return table.to_pandas() if mode == "pandas" else table
def store(frame):
    if mode == "pyarrow":
        if lane == "write_feather": feather.write_feather(frame, "data/out_pandas.lz4.feather")
        elif lane == "write_feather_none": feather.write_feather(frame, "data/out_pandas.none.feather", compression="uncompressed")
        else:
            with pa.OSFile("data/out_pandas.arrows", "wb") as sink:
                w = ipc.new_stream(sink, frame.schema); w.write_table(frame); w.close()
    elif lane == "write_feather": frame.to_feather("data/out_pandas.lz4.feather")
    elif lane == "write_feather_none": frame.to_feather("data/out_pandas.none.feather", compression="uncompressed")
    else:
        table = pa.Table.from_pandas(frame)
        with pa.OSFile("data/out_pandas.arrows", "wb") as sink:
            w = ipc.new_stream(sink, table.schema); w.write_table(table); w.close()
if lane.startswith("write"):
    frame = pd.read_csv("data/rows.csv")
    if mode == "pyarrow": frame = pa.Table.from_pandas(frame)
    store(frame)
    for _ in range(7):
        start = time.perf_counter(); store(frame); print(round((time.perf_counter() - start) * 1000))
    frame = pd.read_csv("data/rows.csv")
else:
    frame = load()
    for _ in range(7):
        start = time.perf_counter(); frame = load(); print(round((time.perf_counter() - start) * 1000))
    if mode == "pyarrow": frame = frame.to_pandas()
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
        raise SystemExit("copy programs/data/rows.csv into programs_arrow/data first")
    run([PANDAS_PYTHON, "-I", "-c",
         "import pandas as pd, pyarrow as pa, pyarrow.ipc as ipc\n"
         "f = pd.read_csv('data/rows.csv')\n"
         "f.to_feather('data/rows.lz4.feather')\n"
         "f.to_feather('data/rows.zstd.feather', compression='zstd')\n"
         "f.to_feather('data/rows.none.feather', compression='uncompressed')\n"
         "t = pa.Table.from_pandas(f)\n"
         "w = ipc.new_stream('data/rows.arrows', t.schema); w.write_table(t); w.close()\n"])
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
        pandas_runs = [parse(run([PANDAS_PYTHON, "-I", "bench_pd.py", lane, "pandas"])) for _ in range(RUNS)]
        pyarrow_runs = [parse(run([PANDAS_PYTHON, "-I", "bench_pd.py", lane, "pyarrow"])) for _ in range(RUNS)]
        reference = pandas_runs[0]["checksum"]
        for single in guion_runs + pandas_runs:
            check = single["checksum"]
            if (check["rows"], check["x_count"], check["id_sum"]) != (reference["rows"], reference["x_count"], reference["id_sum"]) or not close(check["x_sum"], reference["x_sum"]):
                raise SystemExit(f"checksums differ for {lane}: {check} vs {reference}")
        results[lane] = {"guion_ms": statistics.median(r["median_ms"] for r in guion_runs),
                         "pandas_ms": statistics.median(r["median_ms"] for r in pandas_runs),
                         "pyarrow_ms": statistics.median(r["median_ms"] for r in pyarrow_runs),
                         "guion_runs": guion_runs, "pandas_runs": pandas_runs, "pyarrow_runs": pyarrow_runs}
        results[lane]["guion_over_pandas"] = results[lane]["guion_ms"] / results[lane]["pandas_ms"]
        results[lane]["guion_over_pyarrow"] = results[lane]["guion_ms"] / results[lane]["pyarrow_ms"]
        print(f"{lane:20} guion {results[lane]['guion_ms']:8.1f} ms   pandas {results[lane]['pandas_ms']:8.1f} ms   ratio {results[lane]['guion_over_pandas']:.2f}   pyarrow {results[lane]['pyarrow_ms']:8.1f} ms   ratio {results[lane]['guion_over_pyarrow']:.2f}", flush=True)
    out = {"rows": 1000000, "unit": "milliseconds per call: median of 7 calls after one warm-up, median of 3 runs",
           "machine": {"cpu": version(["sysctl", "-n", "machdep.cpu.brand_string"]), "os": platform.platform()},
           "versions": {"guion": version([GUION, "--version"]),
                        "pandas": version([PANDAS_PYTHON, "-I", "-c", "import pandas; print(pandas.__version__)"]),
                        "pyarrow": version([PANDAS_PYTHON, "-I", "-c", "import pyarrow; print(pyarrow.__version__)"])},
           "lanes": results}
    with open(os.path.join(HERE, "results_arrow.json"), "w") as handle:
        json.dump(out, handle, indent=2)
        handle.write("\n")


if __name__ == "__main__":
    main()
