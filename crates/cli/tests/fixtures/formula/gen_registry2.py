"""Writes language/stdlib/formula2_registry.gu and formula2_help.gu from functions2.txt."""
import json, pathlib, sys
here = pathlib.Path(__file__).resolve().parent
std = here.parents[4] / "language/stdlib"
LET = {"n": 1, "m": 2, "t": 3, "b": 4, "a": 5, "d": 6, "N": 10, "A": 11, "R": 12}
section, arms, helps, seen = "", [], [], set()
for line in (here / "functions2.txt").read_text().splitlines():
    if not line or line[0] == "#":
        continue
    if line[0] == "@":
        section = line[1:]
        continue
    head, args, words = [p.strip() for p in line.split("|", 2)]
    fid, name, params, low, flags = head.split()
    rep = 0
    if "*" in params:
        params, r = params.split("*")
        rep = int(r)
    if params == "-":
        params = ""
    key = name.lower().replace(".", "_")
    assert key not in seen, key
    seen.add(key)
    codes = ", ".join(str(LET[c]) for c in params)
    high = -1 if rep else len(params)
    b = lambda f: "true" if f in flags else "false"
    arms.append(f'        "{key}":\n            return Some(F2Info({fid}, {low}, {high}, [{codes}], {rep}, {b("e")}, {b("r")}, {b("u")}, {b("v")}, {b("s")}))')
    if section != "-":
        assert words.endswith("."), line
        helps.append("    " + ", ".join(json.dumps(x) for x in (name, args, words, section)) + ",")
reg = '''# std:formula2_registry: the functions of std:formula version 2. Written by
# crates/cli/tests/fixtures/formula/gen_registry2.py from functions2.txt: change that file, not this one.

# What a function takes: its number in the evaluator, the fewest and the most arguments (-1: no
# limit), a code for each parameter (1 number, 2 number or money, 3 text, 4 true or false, 5 any single
# value, 6 a day, 10 numbers from anywhere, 11 any value or range, 12 a range), how many of the last
# ones repeat, whether it takes error values itself, may give several values, reads plain amounts
# beside money as money, changes by itself, and has a form of its own in the compiler.
pub record F2Info:
    id: Int
    low: Int
    high: Int
    params: List[Int]
    repeats: Int
    errors: Bool
    several: Bool
    money: Bool
    changes: Bool
    special: Bool

pub fn f2_lookup(name: Text) -> Option[F2Info]:
    match name:
''' + "\n".join(arms) + "\n        _:\n            return None\n"
(std / "formula2_registry.gu").write_text(reg)
hel = '''# std:formula2_help: what std:formula says about its functions. Written by
# crates/cli/tests/fixtures/formula/gen_registry2.py from functions2.txt: change that file, not this one.

# One function: its name as people write it, its arguments ([..] may be left out), one line of help
# and the group it belongs to.
pub record FormulaHelp:
    name: Text
    arguments: Text
    help: Text
    group: Text

fn fh_words() -> List[Text]:
    return [
''' + "\n".join("    " + h for h in helps).rstrip(",") + '''
    ]

# Every function of version 2, group by group.
pub fn formula_functions() -> List[FormulaHelp]:
    let words = fh_words()
    var out: List[FormulaHelp] = []
    var i = 0
    while i < len(words):
        set out = list_push(out, FormulaHelp(words[i], words[i + 1], words[i + 2], words[i + 3]))
        set i = i + 4
    return out
'''
(std / "formula2_help.gu").write_text(hel)
print(len(seen), "functions")
