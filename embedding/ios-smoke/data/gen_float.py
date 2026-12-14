#!/usr/bin/env python3
"""Writes float_cases.txt, the fixed inputs of row 10 of the iOS smoke test (seeded): 1,000 formulas
with their values and blocks (the columns of the fixture tables) over the std:formula functions that
use std:decimal's elementary functions or an iteration: sqrt ln log10 exp sin cos tan atan asin acos
atan2 log power (fractional exponent) stdev stdevp dstdev dstdevp nper rate irr. They are computed in
Decimal by Guion code, so every platform must give the Mac's answers byte for byte. (The file keeps
its name from when these functions went through Float64.)"""
import os, random
here = os.path.dirname(os.path.abspath(__file__))
# ---- decimal elementary functions for row 10 ----------------------------------------------------------
rng = random.Random(10)

def num(lo=-1e6, hi=1e6):
    kind = rng.random()
    if kind < 0.3:
        return str(rng.randint(-1000, 1000))
    if kind < 0.7:
        return "%.*f" % (rng.randint(1, 6), rng.uniform(lo, hi) / 10 ** rng.randint(0, 5))
    if kind < 0.9:
        return "%.17g" % (rng.uniform(0.001, 1000) * 10 ** rng.randint(-8, 8))
    return "%de%d" % (rng.randint(1, 9999), rng.randint(-30, 30))

def pos():
    return num(0.0001, 1e6).lstrip("-") or "1"

def unit():
    return "%.*f" % (rng.randint(1, 12), rng.uniform(-1, 1))

cases = []
def one(fn, gen, count):
    for _ in range(count):
        cases.append(('%s(ref("x0"))' % fn, "x0=n:" + gen(), ""))
one("sqrt", pos, 70); one("ln", pos, 70); one("log10", pos, 60)
one("exp", lambda: str(rng.uniform(-50, 50))[:12], 70)
for fn in ("sin", "cos", "tan", "atan"):
    one(fn, lambda: num(-100, 100), 60)
one("asin", unit, 50); one("acos", unit, 50)
for _ in range(50):
    cases.append(('atan2(ref("x0"), ref("x1"))', "x0=n:%s;x1=n:%s" % (num(-100, 100), num(-100, 100)), ""))
for _ in range(50):
    cases.append(('log(ref("x0"), ref("x1"))', "x0=n:%s;x1=n:%s" % (pos(), "%.*f" % (rng.randint(1, 4), rng.uniform(1.1, 20))), ""))
for _ in range(50):
    cases.append(('power(ref("x0"), ref("x1"))', "x0=n:%s;x1=n:%s" % (pos(), "%.*f" % (rng.randint(1, 5), rng.uniform(-5, 5))), ""))
def numblock():
    return ",".join("n:" + num(-1000, 1000) for _ in range(rng.randint(2, 20)))
for fn in ("stdev", "stdevp"):
    for _ in range(60):
        cases.append(('%s(range(ref("p0"), ref("q0")))' % fn, "", numblock()))
names = ["a", "b", "a", "c", "B", "a"]
def dbblock():
    rows = ["t:Name,t:Qty,t:Price,t:Date"]
    for i in range(rng.randint(5, 14)):
        rows.append("t:%s,n:%d,n:%s,d:%d" % (rng.choice(names), rng.randint(1, 9), num(1, 500), 100 + i))
    return "/".join(rows) + "|t:name/t:a"
for fn in ("dstdev", "dstdevp"):
    for _ in range(20):
        cases.append(('%s(range(ref("p0"), ref("q0")), ref("x1"), range(ref("p2"), ref("q2")))' % fn,
                      "x1=t:" + rng.choice(["Price", "price", "Qty"]), dbblock()))
for _ in range(25):
    cases.append(('nper(ref("x0"), ref("x1"), ref("x2"))', "x0=n:%s;x1=n:-%s;x2=n:%s" % ("%.3f" % rng.uniform(0.001, 0.2), rng.randint(10, 500), rng.randint(500, 20000)), ""))
for _ in range(25):
    cases.append(('rate(ref("x0"), ref("x1"), ref("x2"))', "x0=n:%d;x1=n:-%d;x2=n:%d" % (rng.randint(2, 60), rng.randint(10, 500), rng.randint(500, 20000)), ""))
for _ in range(25):
    flows = [-rng.randint(500, 5000)] + [rng.randint(100, 2000) for _ in range(rng.randint(3, 8))]
    cases.append(('irr(range(ref("p0"), ref("q0")))', "", ",".join("n:%d" % f for f in flows)))
cases = cases[:1000]
while len(cases) < 1000:
    cases.append(('sqrt(ref("x0"))', "x0=n:" + pos(), ""))
with open(os.path.join(here, "float_cases.txt"), "w") as f:
    for c in cases:
        f.write("\t".join(c) + "\n")
