"""Builds packages/frames/tests_time.gu from time_tests_header.gu, time_tests_manual.gu and every
expected_time_*.py module (each has a `cases()` giving (name, expression) pairs). Run, from this folder:
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore build_tests_time.py
"""
import importlib
import re
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
CHUNK = 30
MODULES = ["expected_time_tz", "expected_time_names", "expected_time_window", "expected_time_ewm", "expected_time_offsets", "expected_time_holidays", "expected_time_series", "expected_time_groups", "expected_time_weights"]

def main():
    only = sys.argv[1] if len(sys.argv) > 1 else ""
    out = open(os.path.join(HERE, "time_tests_header.gu"), encoding="utf-8").read()
    manual = os.path.join(HERE, "time_tests_manual.gu")
    if os.path.exists(manual):
        out += "\n" + open(manual, encoding="utf-8").read()
    for name in MODULES:
        if not os.path.exists(os.path.join(HERE, name + ".py")):
            continue
        module = importlib.import_module(name)
        cases = module.cases()
        for start in range(0, len(cases), CHUNK):
            chunk = cases[start:start + CHUNK]
            out += "\n# %s\nfn test_%s_%s_x%d() -> Unit:\n" % (", ".join(c[0] for c in chunk[:3]) + (", ..." if len(chunk) > 3 else ""), name[len("expected_time_"):], re.sub(r"[^A-Za-z0-9_]", "_", chunk[0][0]), len(chunk))
            for case, expr in chunk:
                out += "    assert(%s)\n" % expr
    scratch = out.replace("fn main() -> Int:\n    return 0\n", "")
    scratch += "\nfn main() -> Int:\n    var bad = 0\n"
    for name in MODULES:
        if os.path.exists(os.path.join(HERE, name + ".py")):
            for case, expr in importlib.import_module(name).cases():
                if only and only not in case:
                    continue
                scratch += '    if not (%s):\n        print("FAIL %s")\n        set bad = bad + 1\n' % (expr, case)
    scratch += '    print("failures: " + int_to_text(bad))\n    return 0\n'
    scratch = scratch.replace("\nfn test_", "\nfn old_test_")
    open(os.path.join(HERE, "..", "..", "..", "packages", "frames", "scratch_cases.gu"), "w", encoding="utf-8").write(scratch)
    target = os.path.join(HERE, "..", "..", "..", "packages", "frames", "tests_time.gu")
    open(target, "w", encoding="utf-8").write(out)

main()
