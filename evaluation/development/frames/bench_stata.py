"""Stata `.dta` files in `frames` against pandas on the seeded 1,000,000-row dataset of generate.py.

    python3 generate.py
    python3 bench_stata.py [path-to-pandas-python]     # default .venv/bin/python3

Needs a release build (`cargo build --release -p guion-cli`). Times, each as the median of 7 calls inside one process
after one warm-up call, the whole run repeated 3 times: `read_dta_114`, `read_dta_118` and the writes `write_dta_114` and
`write_dta_118` (`to_stata` with its defaults, `write_index=False`); each against `pandas.read_stata` / `DataFrame.to_stata`. Every
lane prints a checksum (rows, sum and count of `x`, sum of `id`) that must agree. Writes results_stata.json.
"""

import json
import os
import platform
import statistics
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PROGRAMS = os.path.join(HERE, "programs_stata")
DATA = os.path.join(PROGRAMS, "data")
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.environ.get("GUION") or os.path.join(ROOT, "target", "release", "guion")
PANDAS_PYTHON = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, ".venv", "bin", "python3")
RUNS = 3
READS = {
    "read_dta_114": ("rows114.dta", 'frame_read_stata("data/rows114.dta")'),
    "read_dta_118": ("rows118.dta", 'frame_read_stata("data/rows118.dta")'),
}
WRITES = {
    "write_dta_114": 'frame_write_stata_with(frame, "data/out_guion114.dta", stata_write_options())',
    "write_dta_118": 'frame_write_stata_with(frame, "data/out_guion118.dta", stata_write_with_version(stata_write_with_index(stata_write_options(), false), 118))',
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
    let id = unwrap(frame_column(frame, "id"))
    if column_kind(id) == "i64":
        print(array_sum(column_ints(id)))
    else:
        print(array_sum(narrow_ints(id)))
"""
    return 'import "pkg:frames/src/lib.gu"\n\nfn main() -> Unit:\n' + body + tail


PD = '''
import sys, time
import pandas as pd
lane = sys.argv[1]
def load():
    return pd.read_stata("data/rows114.dta" if lane == "read_dta_114" else "data/rows118.dta")
def store(frame):
    if lane == "write_dta_114": frame.to_stata("data/out_pandas114.dta", write_index=False)
    else: frame.to_stata("data/out_pandas118.dta", version=118, write_index=False)
if lane.startswith("write"):
    frame = pd.read_csv("data/rows.csv")
    store(frame)
    for _ in range(7):
        start = time.perf_counter(); store(frame); print(round((time.perf_counter() - start) * 1000))
else:
    frame = load()
    for _ in range(7):
        start = time.perf_counter(); frame = load(); print(round((time.perf_counter() - start) * 1000))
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
         "import pandas as pd\n"
         "f = pd.read_csv('data/rows.csv')\n"
         "f.to_stata('data/rows114.dta', write_index=False)\n"
         "f.to_stata('data/rows118.dta', version=118, write_index=False)\n"])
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
    out = {"rows": 1000000, "unit": "milliseconds per call: median of 7 calls after one warm-up, median of 3 runs",
           "machine": {"cpu": version(["sysctl", "-n", "machdep.cpu.brand_string"]), "os": platform.platform()},
           "versions": {"guion": version([GUION, "--version"]),
                        "pandas": version([PANDAS_PYTHON, "-I", "-c", "import pandas; print(pandas.__version__)"]),
                        },
           "lanes": results}
    with open(os.path.join(HERE, "results_stata.json"), "w") as handle:
        json.dump(out, handle, indent=2)
        handle.write("\n")


if __name__ == "__main__":
    main()
