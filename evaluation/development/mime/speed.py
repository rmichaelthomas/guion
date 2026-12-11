"""Times std:mime's mime_parse against CPython's email.message_from_bytes over corpus/.

Usage: python3 -I speed.py GUION ROUNDS. A report, not a gate. CPython is timed two ways:
message_from_bytes alone (which leaves bodies encoded) and message_from_bytes plus decoding every
leaf part's payload (what mime_parse does).
"""

import email
import email.policy
import os
import subprocess
import sys
import time

HERE = os.path.dirname(os.path.abspath(__file__))


def run_guion(guion, rounds):
    start = time.perf_counter()
    subprocess.run([guion, "run", "speed.gu", str(rounds)], cwd=HERE, check=True, capture_output=True)
    return time.perf_counter() - start


def main():
    guion, rounds = sys.argv[1], int(sys.argv[2])
    corpus = os.path.join(HERE, "corpus")
    datas = [open(os.path.join(corpus, n), "rb").read() for n in sorted(os.listdir(corpus)) if n.endswith(".eml")]
    total_bytes = sum(len(d) for d in datas)
    base = min(run_guion(guion, 0) for _ in range(3))
    full = min(run_guion(guion, rounds) for _ in range(3))
    guion_per_round = (full - base) / rounds
    def parse_only():
        for d in datas:
            email.message_from_bytes(d, policy=email.policy.default)
    def parse_decode():
        for d in datas:
            m = email.message_from_bytes(d, policy=email.policy.default)
            for part in m.walk():
                if not part.is_multipart():
                    part.get_payload(decode=True)
    results = {}
    for name, fn in (("cpython_parse", parse_only), ("cpython_parse_decode", parse_decode)):
        best = None
        for _ in range(3):
            start = time.perf_counter()
            for _ in range(rounds):
                fn()
            elapsed = (time.perf_counter() - start) / rounds
            best = elapsed if best is None else min(best, elapsed)
        results[name] = best
    print("corpus: %d messages, %d bytes; %d rounds, best of 3" % (len(datas), total_bytes, rounds))
    print("guion mime_parse:                      %.1f ms per corpus pass (%.1f MB/s)" % (guion_per_round * 1000, total_bytes / guion_per_round / 1e6))
    print("cpython message_from_bytes:            %.1f ms per corpus pass (%.1f MB/s)" % (results["cpython_parse"] * 1000, total_bytes / results["cpython_parse"] / 1e6))
    print("cpython message_from_bytes + decoding: %.1f ms per corpus pass (%.1f MB/s)" % (results["cpython_parse_decode"] * 1000, total_bytes / results["cpython_parse_decode"] / 1e6))
    print("guion / cpython (parse + decoding): %.2fx the time" % (guion_per_round / results["cpython_parse_decode"]))


if __name__ == "__main__":
    main()
