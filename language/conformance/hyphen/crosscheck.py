#!/usr/bin/env python3
"""std:hyphen against pyphen, on the same pattern files (build prompt §3.6).

Usage: crosscheck.py <guion binary> <work directory> [count]
For each shipped language it writes `count` (default 10,000) seeded words made from the set's own
pattern letters, has std:hyphen print their break points (patterns only, the set's minimums) and
has pyphen hyphenate them from a .dic built from the same .pat.txt with the same minimums. Prints one
line per language and exits 1 on any difference. Needs pyphen (a verification tool, never vendored).
"""
import os, random, subprocess, sys, unicodedata
import pyphen

here = os.path.dirname(os.path.abspath(__file__))
pats = os.path.normpath(os.path.join(here, "../../stdlib/hyphen_patterns"))

def main():
    guion, work = sys.argv[1], os.path.abspath(sys.argv[2])
    count = int(sys.argv[3]) if len(sys.argv) > 3 else 10000
    os.makedirs(work, exist_ok=True)
    import shutil
    shutil.rmtree(os.path.join(work, "pats"), ignore_errors=True)
    shutil.copytree(pats, os.path.join(work, "pats"))
    langs = [l.split() for l in open(os.path.join(pats, "index.txt")) if l.strip()]
    for tag, left, right in langs:
        tokens = open(os.path.join(pats, f"hyph-{tag}.pat.txt"), encoding="utf-8").read().split()
        stems = sorted({"".join(c for c in t if not c.isdigit()).strip(".") for t in tokens} - {""})
        rng = random.Random(f"std:hyphen {tag}")
        words = set()
        while len(words) < count:
            w = ""
            while len(w) < rng.randint(3, 16):
                w += rng.choice(stems)
            if w.lower() == w and len(w.lower()) == len(w):
                words.add(w)
        words = sorted(words)
        with open(os.path.join(work, f"words-{tag}.txt"), "w", encoding="utf-8") as f:
            f.write("\n".join(words) + "\n")
        with open(os.path.join(work, f"hyph-{tag}.dic"), "w", encoding="utf-8") as f:
            f.write("UTF-8\n" + "\n".join(tokens) + "\n")
    subprocess.run([guion, "run", "--file-root", work, os.path.join(here, "points.gu"), "pats"] + [t for t, _, _ in langs],
                   check=True, cwd=work)
    bad = 0
    for tag, left, right in langs:
        dic = pyphen.Pyphen(filename=os.path.join(work, f"hyph-{tag}.dic"), left=int(left), right=int(right))
        diffs = 0
        n = 0
        for line in open(os.path.join(work, f"points-{tag}.txt"), encoding="utf-8"):
            w, _, ps = line.rstrip("\n").partition("\t")
            ours = [int(p) for p in ps.split(",") if p]
            theirs = list(dic.positions(w))
            n += 1
            if ours != theirs:
                diffs += 1
                if diffs <= 3:
                    print(f"  {tag} {w}: std:hyphen {ours} pyphen {theirs}")
        print(f"{tag}\t{n} words\t{'identical' if diffs == 0 else str(diffs) + ' differ'}")
        bad += diffs
    sys.exit(1 if bad else 0)

main()
