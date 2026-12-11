"""Parses every message roundtrip.gu wrote to out/ with CPython's email package (policy.default)
and fails if any message, part or header carries a defect.

Usage: python3 -I check_built.py OUT_DIR
"""

import email
import email.policy
import os
import sys


def defects_of(message):
    found = []
    for part in message.walk():
        found.extend(type(defect).__name__ for defect in part.defects)
        for name in part.keys():
            for value in part.get_all(name):
                found.extend("%s:%s" % (name, type(defect).__name__) for defect in getattr(value, "defects", ()))
    return found


def main():
    folder = sys.argv[1]
    names = sorted(name for name in os.listdir(folder) if name.endswith(".eml"))
    bad = 0
    for name in names:
        with open(os.path.join(folder, name), "rb") as handle:
            message = email.message_from_bytes(handle.read(), policy=email.policy.default)
        found = defects_of(message)
        if found:
            bad += 1
            print("%s: %s" % (name, ", ".join(sorted(set(found)))))
    print("built messages %d with a defect %d" % (len(names), bad))
    sys.exit(1 if bad or not names else 0)


if __name__ == "__main__":
    main()
