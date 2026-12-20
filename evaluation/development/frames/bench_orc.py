"""ORC in `frames` against pandas (pyarrow under `read_orc` and `to_orc`) on the seeded 1,000,000-row dataset of generate.py.

    python3 generate.py
    python3 bench_orc.py [path-to-pandas-python]     # default .venv/bin/python3

Needs a release build (`cargo build --release -p guion-cli`; `GUION_BIN` names another binary) and pandas with pyarrow.
Converts `programs/data/rows.csv` to ORC files with pyarrow (zlib, zstd, uncompressed), then times, each as the median
of 7 calls inside one process after one warm-up call, the whole run repeated 3 times:

- `read_orc`, `read_orc_zstd`, `read_orc_none`: `frame_read_orc` against `pandas.read_orc` on the three files;
- `read_orc_filtered`: the rows with an id in a range of 10,000 (1% of the file), a filtered read against `pandas.read_orc` and a mask;
- `write_orc`, `write_orc_zstd`, `write_orc_none`: `frame_write_orc_with` against `DataFrame.to_orc`, same codec.

Every lane prints a checksum (rows, the sum and count of `x`, the sum of `id`); the Guion and pandas checksums must
agree to a relative 1e-9 or the run stops. Writes results_orc.json with every run, the machine and the versions.
"""

import json
import os
import platform
import shutil
import statistics
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PROGRAMS = os.path.join(HERE, "programs_orc")
DATA = os.path.join(PROGRAMS, "data")
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.environ.get("GUION_BIN", os.path.join(ROOT, "target", "release", "guion"))
PANDAS_PYTHON = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, ".venv", "bin", "python3")
RUNS = 3
LANES = {
    "read_orc": "read_orc.gu",
    "read_orc_filtered": "read_orc_filtered.gu",
    "read_orc_zstd": "read_orc_zstd.gu",
    "read_orc_none": "read_orc_none.gu",
    "write_orc": "write_orc.gu",
    "write_orc_zstd": "write_orc_zstd.gu",
    "write_orc_none": "write_orc_none.gu",
}


def run(command):
    done = subprocess.run(command, cwd=PROGRAMS, capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"{command} failed: {done.stderr}")
    return done.stdout


def parse(output):
    lines = output.split()
    samples = [float(item) for item in lines[:7]]
    rows, total, count, ids = lines[7:11]
    return {
        "samples_ms": samples,
        "median_ms": statistics.median(samples),
        "checksum": {"rows": int(rows), "x_sum": float(total), "x_count": int(count), "id_sum": int(ids)},
    }


def close(a, b):
    return abs(a - b) <= 1e-9 * max(1.0, abs(b))


def prepare():
    os.makedirs(DATA, exist_ok=True)
    source = os.path.join(HERE, "programs", "data", "rows.csv")
    if not os.path.exists(source):
        raise SystemExit("run generate.py first")
    shutil.copyfile(source, os.path.join(DATA, "rows.csv"))
    run([
        PANDAS_PYTHON, "-I", "-c",
        "import pandas as pd; frame = pd.read_csv('data/rows.csv'); [frame.to_orc(name, engine='pyarrow', index=False, engine_kwargs={'compression': codec}) for name, codec in (('data/rows.orc', 'zlib'), ('data/rows.zstd.orc', 'zstd'), ('data/rows.none.orc', 'uncompressed'))]",
    ])


def version(command):
    return subprocess.run(command, capture_output=True, text=True).stdout.strip()


def main():
    prepare()
    run([GUION, "update"])
    results = {}
    for lane, program in LANES.items():
        guion_runs = [parse(run([GUION, "run", "--allow-clock", program])) for _ in range(RUNS)]
        pandas_runs = [parse(run([PANDAS_PYTHON, "-I", "bench_pd.py", lane])) for _ in range(RUNS)]
        reference = pandas_runs[0]["checksum"]
        for single in guion_runs + pandas_runs:
            check = single["checksum"]
            if (check["rows"], check["x_count"], check["id_sum"]) != (reference["rows"], reference["x_count"], reference["id_sum"]) or not close(check["x_sum"], reference["x_sum"]):
                raise SystemExit(f"checksums differ for {lane}: {check} vs {reference}")
        results[lane] = {
            "guion_ms": statistics.median(run_["median_ms"] for run_ in guion_runs),
            "pandas_ms": statistics.median(run_["median_ms"] for run_ in pandas_runs),
            "guion_runs": guion_runs,
            "pandas_runs": pandas_runs,
        }
        results[lane]["guion_over_pandas"] = results[lane]["guion_ms"] / results[lane]["pandas_ms"]
    sizes = {name: os.path.getsize(os.path.join(DATA, name)) for name in sorted(os.listdir(DATA))}
    out = {
        "rows": 1000000,
        "unit": "milliseconds per call: median of 7 calls after one warm-up, median of 3 runs",
        "machine": {
            "cpu": version(["sysctl", "-n", "machdep.cpu.brand_string"]),
            "os": platform.platform(),
        },
        "versions": {
            "guion": version([GUION, "--version"]),
            "pandas": version([PANDAS_PYTHON, "-I", "-c", "import pandas; print(pandas.__version__)"]),
            "pyarrow": version([PANDAS_PYTHON, "-I", "-c", "import pyarrow; print(pyarrow.__version__)"]),
        },
        "file_bytes": sizes,
        "lanes": results,
    }
    with open(os.path.join(HERE, "results_orc.json"), "w") as handle:
        json.dump(out, handle, indent=2)
        handle.write("\n")
    for lane in LANES:
        data = results[lane]
        print(f"{lane:14} guion {data['guion_ms']:8.1f} ms   pandas {data['pandas_ms']:8.1f} ms   ratio {data['guion_over_pandas']:.2f}")
    worst = max(LANES, key=lambda lane: results[lane]["guion_over_pandas"])
    print(f"worst lane: {worst} at {results[worst]['guion_over_pandas']:.2f} of pandas time")


if __name__ == "__main__":
    main()
