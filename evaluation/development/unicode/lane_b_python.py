#!/usr/bin/env python3
"""Lane B, the independent check: compare guion-unicode's character data with Python's `unicodedata`.

Python's unicodedata is Unicode 17.0.0 here (3.15.2), one version behind Guion's 18.0.0, so the comparison
covers every code point that exists in Unicode 17.0 or earlier (the dump says each character's age), and the
Unicode 18.0 additions are checked against the UCD files by crates/unicode/tests/properties.rs.

    GUION_UNICODE_DUMP=/tmp/dump.tsv cargo test -p guion-unicode --test dump_properties --release -- --ignored
    python3 evaluation/development/unicode/lane_b_python.py /tmp/dump.tsv
"""
import sys
import unicodedata

path = sys.argv[1]
version = tuple(int(part) for part in unicodedata.unidata_version.split("."))
checked = 0
failures = {}
fields = ("category", "combining class", "decomposition", "numeric value", "east asian width", "mirrored", "name")


# Python 3.15.2's unicodedata has no numeric value for these two ideographs of Unicode 17.0; the UCD's
# DerivedNumericValues.txt gives 50 and 200 (kPrimaryNumeric), which is what Guion has.
PYTHON_LACKS = {0x324DF, 0x32403}


def fail(kind, cp, ours, theirs):
    if kind == "numeric value" and cp in PYTHON_LACKS and theirs is None:
        print(f"  note: U+{cp:04X} has numeric value {ours} in DerivedNumericValues.txt; Python has none")
        return
    failures.setdefault(kind, []).append((cp, ours, theirs))


with open(path, encoding="utf-8") as handle:
    for line in handle:
        cp_text, category, ccc, decomposition, numeric, eaw, mirrored, age, *rest = line.rstrip("\n").split("\t")
        name = rest[0] if rest else ""
        cp = int(cp_text, 16)
        if age in ("Unassigned", "NA") or tuple(int(p) for p in age.split(".")) > version[:2]:
            continue
        c = chr(cp)
        checked += 1
        if category != unicodedata.category(c):
            fail("category", cp, category, unicodedata.category(c))
        if int(ccc) != unicodedata.combining(c):
            fail("combining class", cp, ccc, unicodedata.combining(c))
        if not 0xAC00 <= cp <= 0xD7A3 and decomposition != unicodedata.decomposition(c):
            fail("decomposition", cp, decomposition, unicodedata.decomposition(c))
        value = unicodedata.numeric(c, None)
        if numeric == "":
            if value is not None:
                fail("numeric value", cp, numeric, value)
        else:
            top, _, bottom = numeric.partition("/")
            ours = int(top) / int(bottom or 1)
            if value is None or abs(ours - value) > 1e-9:
                fail("numeric value", cp, numeric, value)
        # unicodedata.east_asian_width returns the short value
        if eaw != unicodedata.east_asian_width(c):
            fail("east asian width", cp, eaw, unicodedata.east_asian_width(c))
        if int(mirrored) != unicodedata.mirrored(c):
            fail("mirrored", cp, mirrored, unicodedata.mirrored(c))
        try:
            theirs = unicodedata.name(c)
        except ValueError:
            theirs = ""
        if category not in ("Cc",) and name != theirs and not (name == "" and theirs == ""):
            fail("name", cp, name, theirs)

print(f"unicodedata {unicodedata.unidata_version}: {checked} code points compared")
for kind in fields:
    bad = failures.get(kind, [])
    print(f"  {kind}: {len(bad)} differences")
    for cp, ours, theirs in bad[:5]:
        print(f"    U+{cp:04X} ours {ours!r} Python {theirs!r}")
sys.exit(1 if failures else 0)
