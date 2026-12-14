#!/usr/bin/env python3
"""Writes the fixed inputs of rows 9 and 11 of the iOS smoke test (seeded; rerun gives identical files).

decimal_ops.txt: 1,000 lines `op|a|b|c`, every std:decimal function, edge cases first.
formulas.txt: 1,000 formulas of 20 to 200 characters drawn, with a fixed seed, from the sources of the
formula-1 conformance corpus (language/conformance/formula-1/cases.jsonl); the rule is above the code.
"""
import os, random

here = os.path.dirname(os.path.abspath(__file__))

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
# Drawn from the formula-1 conformance corpus (language/conformance/formula-1/cases.jsonl), never edited here.
# Eligible: version 1 (no `version` field), has an `expected` (so it compiles under version 1; compile_error
# cases carry `expected_error` and are not drawn), source of 20 to 200 characters, each distinct source once.
# Selection, fixed seed 20261213 (random.Random): shuffle every group's eligible sources;
#   1. take every eligible source of the groups spec, core, limit and operator (operator sources are short,
#      so few reach 20 characters);
#   2. take 250 from group `random`;
#   3. fill the rest of the 1,000 round-robin across the `function:*` groups (one source per group per round,
#      groups in shuffled order, a group dropping out when it has no source left).
# The chosen sources are then written in corpus order. All of them are compiled once with the release guion
# built from this tree and the script stops if any fails, so a timing row only ever times successes.
import json, subprocess, tempfile
corpus = os.path.join(here, "../../../language/conformance/formula-1/cases.jsonl")
by_group = {}
seen = set()
for line in open(corpus, encoding="utf-8"):
    case = json.loads(line)
    src = case["source"]
    if "version" in case or "expected" not in case or not (20 <= len(src) <= 200) or src in seen:
        continue
    seen.add(src)
    by_group.setdefault(case["group"], []).append(src)
rng = random.Random(20261213)
for g in sorted(by_group):
    rng.shuffle(by_group[g])
chosen = []
for g in ("spec", "core", "limit", "operator"):
    chosen += [(g, x) for x in by_group.get(g, [])]
chosen += [("random", x) for x in by_group["random"][:250]]
fn_groups = sorted(g for g in by_group if g.startswith("function:"))
rng.shuffle(fn_groups)
queues = {g: list(by_group[g]) for g in fn_groups}
while len(chosen) < 1000:
    for g in fn_groups:
        if len(chosen) < 1000 and queues[g]:
            chosen.append((g, queues[g].pop()))
assert len(chosen) == 1000 and len({x for _, x in chosen}) == 1000
order = {}
for n, line in enumerate(open(corpus, encoding="utf-8")):
    order.setdefault(json.loads(line)["source"], n)
out = [x for _, x in sorted(chosen, key=lambda t: order[t[1]])]

program = 'import "std:formula"\n\nfn main() -> Int:\n    let srcs = [' + ", ".join(json.dumps(c, ensure_ascii=False) for c in out) + ']\n' + \
    '    var bad = 0\n    var i = 0\n    while i < len(srcs):\n        match formula_compile(srcs[i], 1):\n            Ok(f):\n                set bad = bad\n            Err(e):\n                print(i)\n                set bad = bad + 1\n        set i = i + 1\n    return 0\n'
with tempfile.TemporaryDirectory() as d:
    path = os.path.join(d, "check.gu")
    open(path, "w", encoding="utf-8").write(program)
    guion = os.path.join(here, "../../../target/release/guion")
    result = subprocess.run([guion, "run", path], capture_output=True, text=True)
    assert result.returncode == 0, result.stderr[:2000]
assert result.stdout.split() == [], "formulas that do not compile: " + result.stdout
with open(os.path.join(here, "formulas.txt"), "w", encoding="utf-8") as f:
    for t in out:
        assert "\n" not in t
        f.write(t + "\n")
