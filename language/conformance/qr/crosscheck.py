#!/usr/bin/env python3
"""std:qr against zbarimg: every version 1-40 at every level L, M, Q, H, in byte and alphanumeric
mode, filled to capacity, must decode to the data it was made from.

Usage: crosscheck.py <guion> <work directory> [versions, e.g. 1-40]
Needs zbarimg (zbar) on PATH. Exits 1 on any difference.
"""
import os, shutil, subprocess, sys
from concurrent.futures import ThreadPoolExecutor

guion, work = sys.argv[1], sys.argv[2]
lo, hi = (int(x) for x in (sys.argv[3] if len(sys.argv) > 3 else "1-40").split("-"))
here = os.path.dirname(os.path.abspath(__file__))
os.makedirs(work, exist_ok=True)
shutil.copy(os.path.join(here, "symbols.gu"), os.path.join(work, "symbols.gu"))

def make(job):
    mode, version = job
    pairs = [f"{version}:{l}" for l in "LMQH"]
    out = subprocess.run([guion, "run", "--file-root", work, os.path.join(work, "symbols.gu"), ".", mode, *pairs],
                         capture_output=True, text=True)
    if out.returncode != 0:
        return [f"{mode} {version}: guion failed: {out.stderr.strip()}"], []
    return [], [line.split(" ") for line in out.stdout.split("\n") if line.strip()]

jobs = [(m, v) for m in ("byte", "alphanumeric") for v in range(lo, hi + 1)]
problems, made = [], []
with ThreadPoolExecutor(max_workers=os.cpu_count()) as pool:
    for p, rows in pool.map(make, jobs):
        problems += p
        made += rows

def decode(row):
    name, version, mask, data = row
    out = subprocess.run(["zbarimg", "--raw", "-q", "-Sbinary", os.path.join(work, name + ".pbm")], capture_output=True)
    got = out.stdout
    if got.endswith(b"\n"):
        got = got[:-1]
    if got != bytes.fromhex(data):
        return f"{name} (mask {mask}): zbarimg read {got[:40]!r}..., expected {bytes.fromhex(data)[:40]!r}..."
    return None

with ThreadPoolExecutor(max_workers=os.cpu_count()) as pool:
    problems += [p for p in pool.map(decode, made) if p]
masks = sorted({int(r[2]) for r in made})
print(f"{len(made)} symbols decoded by zbarimg, {len(problems)} differ; masks used: {masks}")
for p in problems:
    print(p)
sys.exit(1 if problems else 0)
