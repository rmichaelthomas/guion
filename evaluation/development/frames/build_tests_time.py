"""Builds packages/frames/tests_time.gu from time_tests_header.gu, time_tests_manual.gu and every
expected_time_*.py module (each has a `cases()` giving (name, expression) pairs). Run, from this folder:
    PYTHONIOENCODING=utf-8 .venv/bin/python3 -W ignore build_tests_time.py
"""
import importlib
import os
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
MODULES = ["expected_time_tz", "expected_time_names", "expected_time_window", "expected_time_ewm", "expected_time_offsets", "expected_time_holidays", "expected_time_series"]

def main():
    out = open(os.path.join(HERE, "time_tests_header.gu"), encoding="utf-8").read()
    manual = os.path.join(HERE, "time_tests_manual.gu")
    if os.path.exists(manual):
        out += "\n" + open(manual, encoding="utf-8").read()
    for name in MODULES:
        if not os.path.exists(os.path.join(HERE, name + ".py")):
            continue
        module = importlib.import_module(name)
        for case, expr in module.cases():
            out += "\nfn test_%s_%s() -> Unit:\n    assert(%s)\n" % (name[len("expected_time_"):], case, expr)
    target = os.path.join(HERE, "..", "..", "..", "packages", "frames", "tests_time.gu")
    open(target, "w", encoding="utf-8").write(out)

main()
