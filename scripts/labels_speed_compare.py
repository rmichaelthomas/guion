#!/usr/bin/env python3
"""Compare two builds of crates/runtime/examples/labels_speed.rs, run in turn.

    labels_speed_compare.py BEFORE AFTER [ROUNDS]

Prints one line for each row of docs/terms.md's promise: `row|text|PASS or FAIL`.
Every round runs both builds once in each mode, in the other order each time. A program's figure is
the median over the rounds of its median run; the allowance for noise is the one of
`cargo xtask outside-check`.

A program that runs in under SHORT milliseconds is timed again on its own, in LONG_ROUNDS rounds of
about WINDOW milliseconds a build: what a thread takes to start moves one build's median by more than
the allowance from one run of this script to the next, and that many rounds settle it to about 1%.
The figure is still the median of the medians, and the allowance is the same.
"""
import statistics
import subprocess
import sys

ALLOWANCE = 5.0
SHORT = 5.0
LONG_ROUNDS = 40
WINDOW = 400.0


def run(binary, mode, runs, *only):
    out = subprocess.run(
        [binary, mode, str(runs), *only], capture_output=True, text=True, check=True
    )
    return {
        name: float(median)
        for name, _, median in (line.split("\t") for line in out.stdout.splitlines())
    }


def main():
    before, after = sys.argv[1:3]
    rounds = int(sys.argv[3]) if len(sys.argv) > 3 else 5
    found = {}
    for index in range(rounds):
        order = [("before", before), ("after", after)]
        for side, binary in order if index % 2 else order[::-1]:
            for mode in ("vm", "native"):
                for name, value in run(binary, mode, 3).items():
                    found.setdefault((mode, name, side), []).append(value)
        for name, value in run(after, "terms", 3).items():
            found.setdefault(("terms", name, "after"), []).append(value)
    for mode, name, _ in [key for key in found if key[2] == "before"]:
        rough = statistics.median(found[mode, name, "before"])
        if rough >= SHORT:
            continue
        sides = [("before", before), ("after", after)]
        for side, _ in sides:
            found[mode, name, side] = []
        for index in range(LONG_ROUNDS):
            for side, binary in sides if index % 2 else sides[::-1]:
                value = run(binary, mode, max(3, int(WINDOW / rough)), name)[name]
                found[mode, name, side].append(value)
    middle = {key: statistics.median(values) for key, values in found.items()}
    for mode, words in (("vm", "interpreter"), ("native", "machine code")):
        for name in dict.fromkeys(key[1] for key in found if key[0] == mode):
            old, new = middle[mode, name, "before"], middle[mode, name, "after"]
            change = (new / old - 1) * 100
            row = "L2" if name == "labelled" else "L1"
            print(
                f"{row}|{name}, {words}, no terms: {new:.2f} ms against {old:.2f} ms before "
                f"({change:+.1f}%, allowance {ALLOWANCE:.0f}%)|{'PASS' if change <= ALLOWANCE else 'FAIL'}"
            )
    plain, under = middle["vm", "labelled", "after"], middle["terms", "labelled", "after"]
    print(
        f"L3|labelled, under terms: {under:.1f} ms against {plain:.1f} ms in the interpreter "
        f"without ({under / plain:.2f}x, goal under 2x)|{'PASS' if under < 2 * plain else 'FAIL'}"
    )


main()
