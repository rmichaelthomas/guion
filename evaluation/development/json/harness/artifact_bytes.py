#!/usr/bin/env python3
"""Compiles every tracked .gu source and project with two guion binaries and compares the artifact
bytes, ignoring the four-byte format version after the magic. Prints how many compiled, how many
are identical apart from that header, and the targets that differ (with whether they import
std:json).  Usage: artifact_bytes.py OLD_GUION NEW_GUION"""
import os, subprocess, sys, tempfile

old, new = [os.path.abspath(a) for a in sys.argv[1:3]]
root = subprocess.check_output(["git", "rev-parse", "--show-toplevel"], text=True).strip()
def tracked(pattern):
    out = subprocess.check_output(["git", "ls-files", "-z", pattern], cwd=root).decode()
    return sorted(p for p in out.split("\0") if p)
sources = [p for p in tracked("*.gu") if not p.startswith("language/self_host/")]
projects = sorted({os.path.dirname(p) for p in tracked("*guion.toml") if not p.startswith("language/self_host/")})

def build(binary, target, scratch, tag):
    out = os.path.join(scratch, tag + ".gub")
    r = subprocess.run([binary, "build", target, "-o", out], cwd=root, capture_output=True,
                       stdin=subprocess.DEVNULL, timeout=60)
    return open(out, "rb").read() if r.returncode == 0 and os.path.exists(out) else None

def imports_json(target):
    path = os.path.join(root, target)
    files = [path] if path.endswith(".gu") else [os.path.join(d, f) for d, _, fs in os.walk(path) for f in fs if f.endswith(".gu")]
    return any("std:json" in open(f, errors="ignore").read() for f in files)

compiled = same = 0
differ = []
with tempfile.TemporaryDirectory() as scratch:
    for index, target in enumerate(sources + projects):
        a = build(old, target, scratch, f"{index}a")
        b = build(new, target, scratch, f"{index}b")
        if a is None or b is None:
            if (a is None) != (b is None):
                differ.append((target, "compiles with only one"))
            continue
        compiled += 1
        if a[:4] == b[:4] and a[8:] == b[8:] and len(a) == len(b):
            same += 1
        else:
            differ.append((target, "imports std:json" if imports_json(target) else "no std:json"))
print(f"compiled {compiled}; identical apart from the format number {same}; different {len(differ)}")
for target, why in differ:
    print("DIFF", target, why)
