#!/usr/bin/env python3
"""Copies the permitted hyph-utf8 pattern sets into language/stdlib/hyphen_patterns/.

Usage: import_patterns.py <tex-hyphen checkout> <guion repository>

Each language's licence is read from the YAML header of hyph-<tag>.tex and classified here, by
hand-checked rules (see ADMIT and EXCLUDE). Only admitted languages are copied: hyph-<tag>.pat.txt,
hyph-<tag>.hyp.txt (when present) and hyph-<tag>.lic.txt. README.md records every language checked,
its licence and the outcome; index.txt lists tag, left and right minimum for std:hyphen.
"""
import os, re, sys, shutil, subprocess

# Licence outcome per tag, decided by reading each header (2026-12-15, tex-hyphen main).
ADMIT = {
    "af": "MIT", "as": "MIT", "be": "MIT", "bg": "BSD-style (retain notice)", "bn": "MIT",
    "cop": "MIT", "cu": "MIT", "de-1901": "MIT", "de-1996": "MIT", "de-ch-1901": "MIT",
    "el-monoton": "MIT (any of LPPL or MIT; taken as MIT)", "el-polyton": "MIT (any of LPPL or MIT; taken as MIT)",
    "en-gb": "MIT", "en-us": "FSF all-permissive", "es": "MIT/X11", "et": "MIT", "eu": "MIT-style",
    "fa": "MIT", "fi-x-school": "MIT", "fr": "MIT", "fur": "MIT", "gl": "Unlicense",
    "grc": "MIT (any of LPPL or MIT; taken as MIT)", "gu": "MIT", "he": "MIT", "hi": "MIT", "ka": "MIT",
    "kk": "Public domain", "kn": "MIT", "la": "MIT", "la-x-classic": "MIT", "la-x-liturgic": "MIT",
    "lt": "MIT", "ml": "MIT", "mr": "MIT", "mul-ethi": "MIT", "nb": "FSF all-permissive", "nl": "MIT",
    "nn": "FSF all-permissive", "no": "FSF all-permissive", "oc": "MIT", "or": "MIT", "pa": "MIT",
    "pi": "MIT", "pl": "MIT", "pms": "MIT", "pt": "BSD-3-Clause", "rm": "MIT",
    "sa": "Permissive (use, copy, modify, distribute)", "sk": "MIT", "sq": "MIT", "ta": "MIT",
    "te": "MIT", "tk": "MIT", "uk": "MIT (any of MIT or LPPL; taken as MIT)", "vi": "MIT",
    "zh-latn-pinyin": "MIT", "ar": "MIT",
}
EXCLUDE = {
    "ca": "LPPL", "cy": "LPPL", "da": "LPPL", "eo": "LPPL", "grc-x-ibycus": "LPPL", "hr": "LPPL",
    "hsb": "LPPL", "ia": "LPPL", "is": "LPPL", "it": "LPPL", "kmr": "LPPL", "mn-cyrl": "LPPL",
    "ru": "LPPL", "sh-cyrl": "LPPL", "sh-latn": "LPPL", "sl": "LPPL", "sv": "LPPL", "th": "LPPL",
    "tr": "LPPL", "cs": "GPL-2.0-or-later", "ga": "GPL-2.0-or-later", "id": "GPL-2.0",
    "mk": "GPL", "sr-cyrl": "GPL", "hu": "MPL-1.1", "hy": "LGPL-3.0", "lv": "LGPL-2.1 or GPL-2.0",
    "fi": "Distribution only (no right to modify): not permissive",
    "mn-cyrl-x-lmc": "No licence stated", "ro": "No licence stated",
}

def mins(tex):
    m = re.search(r"% hyphenmins:\n(?:%.*\n)*?%\s+typesetting:\n%\s+left: (\d+)\n%\s+right: (\d+)", tex)
    if m:
        return int(m.group(1)), int(m.group(2))
    m = re.search(r"% hyphenmins:\n(?:%.*\n)*?%\s+generation:\n%\s+left: (\d+)\n%\s+right: (\d+)", tex)
    if m:
        return int(m.group(1)), int(m.group(2))
    return 2, 3

def main():
    src, repo = sys.argv[1], sys.argv[2]
    base = os.path.join(src, "hyph-utf8/tex/generic/hyph-utf8/patterns")
    commit = subprocess.check_output(["git", "-C", src, "rev-parse", "HEAD"], text=True).strip()
    out = os.path.join(repo, "language/stdlib/hyphen_patterns")
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    tags = sorted(f[5:-4] for f in os.listdir(os.path.join(base, "tex")) if f.startswith("hyph-") and f.endswith(".tex"))
    rows, index = [], []
    for tag in tags:
        tex = open(os.path.join(base, "tex", f"hyph-{tag}.tex"), encoding="utf-8").read()
        if tag in ADMIT:
            pat = os.path.join(base, "txt", f"hyph-{tag}.pat.txt")
            if not os.path.exists(pat) or not open(pat, encoding="utf-8").read().strip():
                rows.append((tag, ADMIT[tag], "not shipped: the set has no patterns"))
                continue
            for kind in ("pat", "hyp"):
                p = os.path.join(base, "txt", f"hyph-{tag}.{kind}.txt")
                if os.path.exists(p):
                    shutil.copyfile(p, os.path.join(out, f"hyph-{tag}.{kind}.txt"))
            # The licence: the metadata header of hyph-<tag>.tex (title, copyright, authors and the
            # licence name and text), verbatim without its comment marks.
            header = []
            for line in tex.split("\n"):
                if not line.startswith("%") or line.startswith("% ====="):
                    break
                header.append(line[2:] if line.startswith("% ") else line[1:])
            with open(os.path.join(out, f"hyph-{tag}.lic.txt"), "w", encoding="utf-8") as f:
                f.write(f"From hyph-utf8, hyph-{tag}.tex (https://github.com/hyphenation/tex-hyphen, commit {commit}).\n\n")
                f.write("\n".join(header).rstrip() + "\n")
            left, right = mins(tex)
            index.append(f"{tag} {left} {right}")
            rows.append((tag, ADMIT[tag], f"shipped (left {left}, right {right})"))
        elif tag in EXCLUDE:
            rows.append((tag, EXCLUDE[tag], "excluded"))
        else:
            raise SystemExit(f"unclassified language {tag}: read its licence and classify it")
    with open(os.path.join(out, "index.txt"), "w") as f:
        f.write("\n".join(index) + "\n")
    with open(os.path.join(out, "README.md"), "w") as f:
        f.write("# Hyphenation patterns for std:hyphen\n\n")
        f.write(f"From hyph-utf8 (https://github.com/hyphenation/tex-hyphen, commit `{commit}`), the plain-text\n")
        f.write("forms under `hyph-utf8/tex/generic/hyph-utf8/patterns/txt/`. Only sets whose licence is permissive\n")
        f.write("are copied (Guion admits permissive dependencies only: no GPL, LGPL, AGPL, MPL or LPPL). A set offered\n")
        f.write("under a choice of licences that includes MIT is taken under MIT. Each shipped set keeps its licence\n")
        f.write("beside it as `hyph-<tag>.lic.txt`. `index.txt` lists each shipped tag with its typesetting left and\n")
        f.write("right minimums from the set's header. Regenerate with\n")
        f.write("`evaluation/development/hyphen/import_patterns.py <tex-hyphen> <guion>`.\n\n")
        f.write("| Language tag | Licence | Outcome |\n| --- | --- | --- |\n")
        for tag, lic, outcome in rows:
            f.write(f"| {tag} | {lic} | {outcome} |\n")
    print(f"{len(index)} shipped, {len(rows) - len(index)} not shipped")

main()
