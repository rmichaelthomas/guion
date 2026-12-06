"""Runs the Guion-level lanes (bench/*.gu and the frames CSV read) with a given guion binary and
prints the best of N for each lane as JSON.

usage: python3 run_lanes.py <guion-binary> <runs> > out.json
"""
import json
import os
import subprocess
import sys
import tempfile
import time

here = os.path.dirname(os.path.abspath(__file__))
binary = os.path.abspath(sys.argv[1])
runs = int(sys.argv[2])
best = {}


def note(name, ms):
    best[name] = min(best.get(name, 1e18), ms)


for program in ("text_lanes.gu", "regex_lanes.gu"):
    for _ in range(runs):
        out = subprocess.run(
            [binary, "run", "--allow-clock", program], cwd=here, capture_output=True, text=True, check=True,
            env={**os.environ, "GUION_NO_COLOR": "1"},
        ).stdout
        for line in out.splitlines():
            name, value = line.split()
            if name != "sink":
                note(program[:-3] + "." + name, float(value))

frames = os.path.join(here, "..", "..", "frames", "programs")
if os.path.exists(os.path.join(frames, "data", "rows.csv")):
    for _ in range(runs):
        start = time.perf_counter()
        subprocess.run([binary, "run", "read.gu"], cwd=frames, capture_output=True, check=True)
        note("frames.read_csv_wall", (time.perf_counter() - start) * 1000)
print(json.dumps(best, indent=2, sort_keys=True))
