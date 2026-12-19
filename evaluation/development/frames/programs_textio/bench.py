"""Runs textio.gu and textio_pd.py alternately (three rounds each) and prints the median of the medians per lane.
    python3 bench.py [lane ...]     # uses ../.venv for pandas and ../../../../target/release/guion
"""
import os, statistics, subprocess, sys
HERE = os.path.dirname(os.path.abspath(__file__))
GUION = os.path.join(HERE, "..", "..", "..", "..", "target", "release", "guion")
PY = os.path.join(HERE, "..", ".venv", "bin", "python3")
lanes = sys.argv[1:] or [None]
def run(cmd, lane):
    env = dict(os.environ)
    if lane: env["LANE"] = lane
    r = subprocess.run(cmd, cwd=HERE, capture_output=True, text=True, env=env)
    if r.returncode: raise SystemExit(r.stderr)
    out = {}
    for line in r.stdout.splitlines():
        label, ms, check = line.split()
        out[label] = (float(ms), float(check))
    return out
for lane in lanes:
    g, p = {}, {}
    for _ in range(3):
        for k, v in run([GUION, "run", "textio.gu"], lane).items(): g.setdefault(k, []).append(v)
        for k, v in run([PY, "-W", "ignore", "textio_pd.py"], lane).items(): p.setdefault(k, []).append(v)
    for k in g:
        gm = statistics.median(x[0] for x in g[k]); pm = statistics.median(x[0] for x in p[k])
        print("%-20s guion %9.1f ms  pandas %9.1f ms  ratio %5.2f  checks %.6g / %.6g" % (k, gm, pm, gm / pm, g[k][0][1], p[k][0][1]))
