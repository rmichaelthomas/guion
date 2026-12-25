"""Function arguments in `frames`: `column_map_f64` with a closure and `frame_apply_f64` against
pandas on 1,000,000 rows. Each lane is the best of five samples after a warm-up; the whole
program is run three times and the best time of the three is kept.

    python3 -m venv .venv && .venv/bin/pip install -r requirements.txt
    python3 bench_map.py [path-to-pandas-python]     # default .venv/bin/python3

Lanes: `closure` (`column_map_f64` with a closure that captures two values), `named` (the same
with a named function), `vector` (`column_mul_f64` then `column_add_f64`, the vectorized
`s * 2.0 + 1.0`), `apply` (`frame_apply_f64` over two columns, a closure capturing one value).
The pandas lanes are `Series.map(lambda)`, `s * 2.0 + 1.0` and `DataFrame.apply(axis=1)` (one
sample, it is slow). Writes results_map.json, with the `guion inspect --speed` lines that say
which of the functions run as machine code.
"""

import json
import os
import re
import subprocess
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
PROGRAMS = os.path.join(HERE, "programs_map")
ROOT = os.path.abspath(os.path.join(HERE, "..", "..", ".."))
GUION = os.environ.get("GUION") or os.path.join(ROOT, "target", "release", "guion")
PANDAS_PYTHON = sys.argv[1] if len(sys.argv) > 1 else os.path.join(HERE, ".venv", "bin", "python3")
RUNS = 3


def run(command):
    done = subprocess.run(command, cwd=PROGRAMS, capture_output=True, text=True)
    if done.returncode != 0:
        raise SystemExit(f"{command} failed: {done.stderr}")
    return done.stdout


def lanes(output):
    found = {}
    for line in output.splitlines():
        label, best, total = line.split()
        found[label] = (float(best), float(total))
    return found


def best_of(command):
    best = {}
    for _ in range(RUNS):
        for label, (ms, total) in lanes(run(command)).items():
            if label not in best or ms < best[label][0]:
                best[label] = (ms, total)
    return best


def machine_code_status():
    text = run([GUION, "inspect", "--speed", "map.gu"])
    keep = ("lambda@", "column_map_f64:", "map_f64s:", "apply_f64s:", "row_lists_f64:", "frame_apply_f64:", "closure_lane:", "apply_lane:")
    status = []
    lines = text.splitlines()
    for index, line in enumerate(lines):
        match = re.match(r"^  (\S+): (.*)$", line)
        if match and match.group(1) + ":" in keep or (match and match.group(1).startswith("lambda@")):
            status.append(line.strip())
            if "interpreter" in line and index + 1 < len(lines):
                status.append("  " + lines[index + 1].strip())
    return status


def main():
    run([GUION, "update"])
    guion = best_of([GUION, "run", "--allow-clock", "map.gu"])
    pandas = best_of([PANDAS_PYTHON, "-I", "map_pd.py"])
    for label in ("closure", "named", "vector"):
        a, b = guion[label][1], pandas["vector" if label == "named" else label][1]
        if abs(a - b) > 1e-6 * max(1.0, abs(b)):
            raise SystemExit(f"checksums differ for {label}: {a} vs {b}")
    if abs(guion["apply"][1] - pandas["apply"][1]) > 1e-6 * abs(pandas["apply"][1]):
        raise SystemExit("checksums differ for apply")
    result = {
        "rows": 1000000,
        "unit": "milliseconds per call, best of five samples, best of three runs",
        "guion_ms": {k: v[0] for k, v in guion.items()},
        "pandas_ms": {k: v[0] for k, v in pandas.items()},
        "closure_vs_pandas_map": pandas["closure"][0] / guion["closure"][0],
        "apply_vs_pandas_apply": pandas["apply"][0] / guion["apply"][0],
        "machine_code": machine_code_status(),
    }
    with open(os.path.join(HERE, "results_map.json"), "w") as out:
        json.dump(result, out, indent=2)
        out.write("\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
