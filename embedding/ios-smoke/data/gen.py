#!/usr/bin/env python3
"""Writes the fixed inputs of rows 9 and 11 of the iOS smoke test (seeded; rerun gives identical files).

decimal_ops.txt: 1,000 lines `op|a|b|c`, every std:decimal function, edge cases first.
formulas.txt: 1,000 formulas of 20 to 200 characters, built from the sources of
crates/cli/tests/fixtures/formula/*.tsv (joined with the formula language's own operators).
"""
import glob, os, random

here = os.path.dirname(os.path.abspath(__file__))
fixtures = os.path.join(here, "../../../crates/cli/tests/fixtures/formula")

# ---- decimal operations ----------------------------------------------------------------------
rng = random.Random(20261213)
edge = ["0", "-0", "1", "-1", "0.1", "0.2", "0.3", "2.5", "-2.5", "3.5", "0.5", "1.5", "-0.5", "12.345",
        "1e6144", "9.999999999999999999999999999999999e6144", "1e-6176", "5e-6177", "1e-6177", "4e-6177",
        "1234567890123456789012345678901234", "12345678901234567890123456789012345",
        "0.1234567890123456789012345678901234567", "99999999999999999999999999999999995",
        "1e40", "1e41", "1e-40", "1e-41", "123456789e-50", "1E+3", ".5", "5.", "+7", "1_0", "abc", "", "1e", "1.2.3", " 1",
        "100", "1000000", "0.00042", "-123456.789", "9007199254740993", "1.7976931348623157e308",
        "5e-324", "1e-400", "340282366920938463463374607431768211456"]

def rand_dec():
    kind = rng.random()
    if kind < 0.5:
        digits = rng.randint(1, 8); exp = rng.randint(-6, 3)
    elif kind < 0.85:
        digits = rng.randint(9, 34); exp = rng.randint(-40, 40)
    elif kind < 0.95:
        digits = rng.randint(30, 40); exp = rng.randint(-60, 60)
    else:
        digits = rng.randint(1, 34); exp = rng.choice([-6170, -6150, 6100, 6140, -400, 400])
    c = rng.randint(10 ** (digits - 1), 10 ** digits - 1)
    s = ("-" if rng.random() < 0.4 else "") + str(c)
    return s + ("e%d" % exp if exp or rng.random() < 0.3 else "")

def pick():
    return rng.choice(edge) if rng.random() < 0.3 else rand_dec()

modes = ["half_even", "half_up", "down", "up", "floor", "ceiling"]
ops = []
# every function once with each edge value alone (single-argument ones)
for v in edge:
    ops.append(("parse", v, "", ""))
for v in edge[:12]:
    for op in ("neg", "abs", "is_integer", "to_int", "to_float", "text_round"):
        ops.append((op, v, "", ""))
for n in [0, 1, -1, 7, 34, 35, 4095, -4096, 10**20, -10**20]:
    ops.append(("from_int", str(n), "", ""))
for a, b in [("1", "0"), ("0", "0"), ("1", "3"), ("-1", "3"), ("7", "-2"), ("-7", "2"), ("1e6144", "1e-6144"),
             ("1e6144", "0.1"), ("5", "1e-6176"), ("12345678901234567890123456789012345678", "7")]:
    for op in ("add", "sub", "mul", "div", "div_floor", "rem", "compare"):
        ops.append((op, a, b, ""))
for a, p in [("2", "10"), ("2", "-10"), ("0", "0"), ("0", "-1"), ("1.0000001", "100000"), ("-3", "101"), ("10", "6144"),
             ("10", "-6176"), ("10", "6145"), ("1.5", "-1000"), ("0.999999", "123456"), ("7", "4096"), ("-1", "1000000001")]:
    ops.append(("pow", a, p, ""))
for v in ["2.5", "-2.5", "3.5", "0.125", "-0.125", "1234.5678", "9.995", "-9.995", "5", "1e6144", "9.99e6144", "1e-30"]:
    for mode in modes:
        for places in (0, 2, -1):
            ops.append(("round", v, str(places), mode))
ops.append(("round", "1", "2", "sideways"))
for f in ["0.1", "0.30000000000000004", "1e22", "1e23", "5e-324", "1.7976931348623157e308", "123456789.123456789", "-0.0", "1e-320",
          "9007199254740993", "NaN", "inf", "2.2250738585072014e-308"]:
    ops.append(("from_float", f, "", ""))
# fill with random operations to 1,000
kinds = ["parse", "add", "sub", "mul", "div", "div_floor", "rem", "compare", "neg", "abs", "round", "pow", "is_integer",
         "to_int", "to_float", "from_float", "text_round", "from_int"]
while len(ops) < 1000:
    k = rng.choice(kinds)
    if k in ("add", "sub", "mul", "div", "div_floor", "rem", "compare"):
        ops.append((k, pick(), pick(), ""))
    elif k == "round":
        ops.append((k, pick(), str(rng.randint(-8, 40)), rng.choice(modes)))
    elif k == "pow":
        ops.append((k, str(rng.randint(-30, 30)) + rng.choice(["", ".5", ".25", "e-3"]), str(rng.randint(-40, 60)), ""))
    elif k == "from_float":
        ops.append((k, repr(rng.uniform(-1e6, 1e6) * 10 ** rng.randint(-30, 30)), "", ""))
    elif k == "from_int":
        ops.append((k, str(rng.randint(-10 ** 40, 10 ** 40)), "", ""))
    elif k == "to_int":
        ops.append((k, str(rng.randint(-10**12, 10**12)) + "." + str(rng.randint(0, 999)), "", ""))
    else:
        ops.append((k, pick(), "", ""))
ops = ops[:1000]
assert len(ops) == 1000
with open(os.path.join(here, "decimal_ops.txt"), "w") as f:
    for o in ops:
        f.write("|".join(o) + "\n")

# ---- formulas for row 11 ------------------------------------------------------------------------
sources = set()
for path in sorted(glob.glob(os.path.join(fixtures, "*.tsv"))):
    for line in open(path, encoding="utf-8"):
        cols = line.rstrip("\n").split("\t")
        s = cols[0].strip()
        if s and not cols[-1].startswith("!"):
            sources.add(s)
sources = sorted(sources)
glue = [" + ", " - ", " * ", " and ", " or ", " == ", " < "]
rng = random.Random(11)
cands = []
while len(cands) < 3000:
    target = rng.randint(20, 200)
    parts = [rng.choice(sources)]
    while len("".join(parts)) < target - 40:
        parts.append(rng.choice(glue)); parts.append("(" + rng.choice(sources) + ")")
    text = parts[0] + "".join(parts[1:])
    if 20 <= len(text) <= 200:
        cands.append(text)

# Keep the ones that compile (the guion built from this tree decides); a timing row must time successes.
import subprocess, tempfile, json
program = 'import "std:formula"\n\nfn main() -> Int:\n    let srcs = [' + ", ".join(json.dumps(c) for c in cands) + ']\n' + \
    '    var i = 0\n    while i < len(srcs):\n        match formula_compile(srcs[i], 1):\n            Ok(f):\n                print(i)\n            Err(e):\n                set i = i\n        set i = i + 1\n    return 0\n'
with tempfile.TemporaryDirectory() as d:
    path = os.path.join(d, "check.gu")
    open(path, "w").write(program)
    guion = os.path.join(here, "../../../target/release/guion")
    result = subprocess.run([guion, "run", path], capture_output=True, text=True, check=True)
good = [cands[int(x)] for x in result.stdout.split()]
out = good[:1000]
assert len(out) == 1000, len(good)
with open(os.path.join(here, "formulas.txt"), "w") as f:
    for t in out:
        assert "\n" not in t
        f.write(t + "\n")
