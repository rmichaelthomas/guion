#!/usr/bin/env python3
"""Writes the spreadsheet-notation tables of the std:formula tests: sheet_random.tsv (seeded random
expressions, printed three independent ways from one syntax tree) and sheet_hand.tsv (hand cases for
each rule, errors with their spans). Nothing here calls the Guion code: the three printers below are
written from the rules in language/stdlib/formula_sheet.gu's header and OpenFormula 1.4 section 5.5
Table 1 and its Note 1 (prefix - binds tighter than ^, ^ is left-associative, postfix % binds tighter
than ^ and looser than a prefix operator, & sits between + - and the comparisons), and from the Guion
grammar in language/stdlib/formula.gu. Run: python3 -I gen_sheet.py  (from this directory).

A line of sheet_random.tsv: the canonical spreadsheet text with ",", the canonical text with ";", the
Guion source in canonical spelling, a noisy typed text with ",", a noisy typed text with ";", the
references as typed (distinct, first use first, the two ends of a range included) joined by |. The noise
is spaces, tabs and line breaks between tokens, lower and mixed case names, redundant parentheses, a
prefix +, x% for x / 100, POWER(a, b) for a^b and .5 for 0.5. Parentheses are part of the tree: a
typed parenthesis is a parenthesis of the Guion source, and the canonical texts show exactly the
tree's parentheses (autogroup adds the ones Guion's grouping needs and some it does not).

A line of sheet_hand.tsv: F, separator, typed text, expected (the source, or !CODE:start:end), then the
expected references joined by | for a success; T, separator, source, names (k=v;k=v), expected (the
text or !CODE:start:end); R, source, keys (k=v;k=v), expected. \\n, \\t and \\\\ stand for a line feed,
a tab and a backslash in every field.
"""
import random

SEED = 20261213
CASES = 3000


# ---- the syntax tree: ('num', text) ('str', value) ('ref', key) ('bool', 'true'|'false') ('call',
# name, args) ('range', first, last) ('neg', x) ('bin', op, l, r); a bool literal is the bare word
# TRUE or FALSE; call true() is the call.

def kind(n):
    """The static kind the compiler gives n: 0 unknown, 1 number, 2 text, 3 bool (formula_syntax.gu)."""
    t = n[0]
    if t == 'num':
        return 1
    if t == 'str':
        return 2
    if t == 'ref':
        return 0
    if t == 'bool':
        return 3
    if t == 'group':
        return kind(n[1])
    if t == 'neg':
        return 1 if kind(n[1]) == 1 else 0
    if t == 'bin':
        op, lk, rk = n[1], kind(n[2]), kind(n[3])
        if op in ('==', '!=', '<', '<=', '>', '>='):
            return 3
        if lk == 1 and rk == 1:
            return 1
        if op == '+' and lk == 2 and rk == 2:
            return 2
        return 0
    if t == 'call':
        return {'power': 1, 'not': 3, 'and': 3, 'or': 3, 'iserror': 3, 'isblank': 3, 'true': 3,
                'false': 3}.get(n[1], 0)
    return 0


def valid(op, lk, rk):
    if op in ('==', '!=', '<', '<=', '>', '>='):
        return lk == 0 or rk == 0 or lk == rk
    if op == '+':
        if lk == 3 or rk == 3:
            return False
        return not ((lk == 2 and rk == 1) or (lk == 1 and rk == 2))
    return lk not in (2, 3) and rk not in (2, 3)


NUMS = ['0', '1', '2', '10', '100', '100', '1.5', '0.25', '007', '1e3', '2.5E-2', '12.75', '3e+2', '1E-3']
STRS = ['', 'a', 'x y', 'a"b', 'back\\slash', 'line1\nline2', 'tab\there', '\u00e9', 'a;b', 'a,b', '1,5',
        '(x)', '""', '50%', 'x\r\ny']
REFS = ['A1', '$A$1', 'A$1', '$B2', 'AB12', 'ZZ99', 'c3', 'D$10', '$XFD$1048576', 'a1']
CMP = ['==', '!=', '<', '<=', '>', '>=']
ARITH = ['+', '-', '*', '/']


def leaf(rng):
    r = rng.random()
    if r < 0.35:
        return ('num', rng.choice(NUMS))
    if r < 0.5:
        return ('str', rng.choice(STRS))
    if r < 0.85:
        return ('ref', rng.choice(REFS))
    if r < 0.93:
        return ('bool', rng.choice(['true', 'false']))
    return ('call', rng.choice(['true', 'false']), [])


def num_ok(rng, x):
    """x if it can be an operand of arithmetic (no text, no bool), else a reference."""
    return x if kind(x) not in (2, 3) else ('ref', rng.choice(REFS))


def gen(rng, d):
    if d == 0 or rng.random() < 0.18:
        return leaf(rng)
    r = rng.random()
    if r < 0.55:
        op = rng.choice(CMP + ARITH + ARITH + ['+', '+'])
        l, r2 = gen(rng, d - 1), gen(rng, d - 1)
        if op == '/' and rng.random() < 0.3 and kind(l) in (0, 1):
            r2 = ('num', '100')
        if not valid(op, kind(l), kind(r2)):
            ops = [o for o in CMP + ARITH if valid(o, kind(l), kind(r2))]
            if ops:
                op = rng.choice(ops)
            else:
                r2 = ('ref', rng.choice(REFS))
                op = rng.choice(CMP)
        return ('bin', op, l, r2)
    if r < 0.65:
        return ('neg', num_ok(rng, gen(rng, d - 1)))
    if r < 0.75:
        return ('call', 'power', [num_ok(rng, gen(rng, d - 1)), num_ok(rng, gen(rng, d - 1))])
    if r < 0.85:
        args = []
        for _ in range(rng.randint(1, 3)):
            if rng.random() < 0.3:
                args.append(('range', rng.choice(REFS), rng.choice(REFS)))
            else:
                args.append(num_ok(rng, gen(rng, d - 1)))
        return ('call', 'sum', args)
    if r < 0.93:
        name = rng.choice(['not', 'and', 'or'])
        n = 1 if name == 'not' else rng.randint(1, 3)
        args = []
        for _ in range(n):
            a = gen(rng, d - 1)
            args.append(a if kind(a) in (0, 3) else ('call', 'true', []))
        return ('call', name, args)
    return ('call', rng.choice(['iserror', 'isblank']), [gen(rng, d - 1)])


def top(rng, d):
    if d <= 1:
        return gen(rng, d)
    r = rng.random()
    if r < 0.1:
        c = gen(rng, d - 1)
        c = c if kind(c) in (0, 3) else ('call', 'true', [])
        return ('call', 'if', [c, gen(rng, d - 1), gen(rng, d - 1)])
    if r < 0.15:
        i = gen(rng, d - 1)
        i = i if kind(i) in (0, 1) else ('num', '2')
        return ('call', 'choose', [i, gen(rng, d - 1), gen(rng, d - 1), gen(rng, d - 1)])
    if r < 0.2:
        return ('call', 'iserror', [top(rng, d - 1)])
    return gen(rng, d)


# ---- printers ------------------------------------------------------------------------------------------

GLEVEL_OP = {'==': 1, '!=': 1, '<': 1, '<=': 1, '>': 1, '>=': 1, '+': 2, '-': 2, '*': 3, '/': 3}


def glevel(n):
    """The Guion level of n: 1 comparison, 2 + -, 3 * /, 4 prefix -, 5 an atom, a call or a group."""
    if n[0] == 'neg':
        return 4
    if n[0] == 'bin':
        return GLEVEL_OP[n[1]]
    return 5


def autogroup(n, rng, extra=0.12):
    """The same tree with a ('group', x) node wherever Guion's grouping needs parentheses, and at random
    elsewhere (parentheses a person typed that change nothing)."""
    t = n[0]
    if t == 'neg':
        x = autogroup(n[1], rng, extra)
        if glevel(x) < 4:
            x = ('group', x)
        n = ('neg', x)
    elif t == 'bin':
        lv = GLEVEL_OP[n[1]]
        l, r = autogroup(n[2], rng, extra), autogroup(n[3], rng, extra)
        if glevel(l) < lv:
            l = ('group', l)
        if glevel(r) <= lv:
            r = ('group', r)
        n = ('bin', n[1], l, r)
    elif t == 'call':
        n = ('call', n[1], [a if a[0] == 'range' else autogroup(a, rng, extra) for a in n[2]])
    return wrap_random(n, rng, extra)


def wrap_random(n, rng, extra):
    if n[0] not in ('range', 'group') and rng.random() < extra:
        return ('group', n)
    return n


def gquote(s):
    return '"' + s.replace('\\', '\\\\').replace('"', '\\"').replace('\n', '\\n').replace('\r', '\\r').replace('\t', '\\t') + '"'


def guion(n):
    """Guion source in canonical spelling (a group is its parentheses)."""
    t = n[0]
    if t == 'num':
        return n[1]
    if t == 'str':
        return gquote(n[1])
    if t == 'ref':
        return 'ref(' + gquote(n[1]) + ')'
    if t == 'bool':
        return n[1]
    if t == 'range':
        return 'range(ref(' + gquote(n[1]) + '), ref(' + gquote(n[2]) + '))'
    if t == 'call':
        return n[1] + '(' + ', '.join(guion(a) for a in n[2]) + ')'
    if t == 'group':
        return '(' + guion(n[1]) + ')'
    if t == 'neg':
        assert glevel(n[1]) >= 4
        return '-' + guion(n[1])
    lv = GLEVEL_OP[n[1]]
    assert glevel(n[2]) >= lv and glevel(n[3]) > lv, n
    return guion(n[2]) + ' ' + n[1] + ' ' + guion(n[3])


def squote(s):
    return '"' + s.replace('"', '""') + '"'


SHEET_OP = {'==': '=', '!=': '<>', '<': '<', '<=': '<=', '>': '>', '>=': '>=', '+': '+', '-': '-', '*': '*', '/': '/'}
SHEET_LV = {'=': 1, '<>': 1, '<': 1, '<=': 1, '>': 1, '>=': 1, '&': 2, '+': 3, '-': 3, '*': 4, '/': 4}


def num_text(s, sep):
    return s.replace('.', ',') if sep == ';' else s


class NoForm(Exception):
    pass


def pick(o, need):
    """The spelling of o (text, level, alt text, alt level) whose level is at least need, or None."""
    text, sl, alt, altsl = o
    if sl >= need:
        return text
    if alt is not None and altsl >= need:
        return alt
    return None


def fit(o, need):
    r = pick(o, need)
    if r is None:
        raise NoForm()
    return r


def sheet(n, sep):
    """The canonical spreadsheet text of a Guion tree, as the rules of formula_sheet.gu's header say:
    exactly the tree's parentheses, ^ and & only where they need no parenthesis the tree lacks.
    Returns (text, level, alt, alt level); levels 1 comparison, 2 &, 3 + -, 4 * /, 5 ^, 7 prefix -, 8 atom."""
    t = n[0]
    if t == 'num':
        return num_text(n[1], sep), 8, None, 0
    if t == 'str':
        return squote(n[1]), 8, None, 0
    if t == 'ref':
        return n[1], 8, None, 0
    if t == 'bool':
        return n[1].upper(), 8, None, 0
    if t == 'range':
        return n[1] + ':' + n[2], 8, None, 0
    if t == 'group':
        return '(' + sheet(n[1], sep)[0] + ')', 8, None, 0
    if t == 'call':
        args = [sheet(a, sep) for a in n[2]]
        if n[1] == 'power':
            form = 'POWER(' + sep.join(a[0] for a in args) + ')'
            l, r = pick(args[0], 5), pick(args[1], 6)
            if l is not None and r is not None:
                return l + '^' + r, 5, form, 8
            return form, 8, None, 0
        return n[1].upper() + '(' + sep.join(a[0] for a in args) + ')', 8, None, 0
    if t == 'neg':
        return '-' + fit(sheet(n[1], sep), 7), 7, None, 0
    l, r = sheet(n[2], sep), sheet(n[3], sep)
    if n[1] == '+' and (kind(n[2]) == 2 or kind(n[3]) == 2):
        alt = None
        lo, ro = pick(l, 3), pick(r, 4)
        if lo is not None and ro is not None:
            alt = lo + '+' + ro
        return fit(l, 2) + '&' + fit(r, 3), 2, alt, 3
    op = SHEET_OP[n[1]]
    lv = SHEET_LV[op]
    return fit(l, lv) + op + fit(r, lv + 1), lv, None, 0


def noisy(n, sep, rng, need=0):
    """A typed spelling with noise (spaces, odd case, a prefix +, x% and POWER(a, b) spellings) that
    reads back as the same Guion tree; the text stands where a level `need` is accepted."""
    ws = lambda: rng.choice(['', '', '', ' ', ' ', '\t', '\n', '  '])
    forms = noisy_forms(n, sep, rng, ws)
    rng.shuffle(forms)
    for sl, make in forms:
        if sl < need:
            continue
        try:
            out = make()
        except NoForm:
            continue
        if sl >= 7 and need <= 7 and rng.random() < 0.08:
            out = '+' + ws() + out
        return out
    raise NoForm()


def noisy_forms(n, sep, rng, ws):
    t = n[0]
    if t == 'num':
        s = num_text(n[1], sep)
        if n[1] == '0.25' and rng.random() < 0.5:
            s = s[1:]
        return [(8, lambda: s)]
    if t == 'str':
        return [(8, lambda: squote(n[1]))]
    if t == 'ref':
        return [(8, lambda: n[1])]
    if t == 'bool':
        return [(8, lambda: rng.choice([n[1].upper(), n[1].capitalize(), n[1]]))]
    if t == 'range':
        return [(8, lambda: n[1] + ws() + ':' + ws() + n[2])]
    if t == 'group':
        return [(8, lambda: '(' + ws() + noisy(n[1], sep, rng) + ws() + ')')]
    if t == 'neg':
        return [(7, lambda: '-' + ws() + noisy(n[1], sep, rng, 7))]
    if t == 'call':
        name = n[1]
        cased = rng.choice([name.upper(), name, name.capitalize(), name.upper()])
        args = lambda: (ws() + sep + ws()).join(
            noisy(a, sep, rng) if a[0] != 'range' else noisy_forms(a, sep, rng, ws)[0][1]() for a in n[2])
        forms = [(8, lambda: cased + ws() + '(' + ws() + args() + ws() + ')')]
        if name == 'power':
            forms.append((5, lambda: noisy(n[2][0], sep, rng, 5) + ws() + '^' + ws() + noisy(n[2][1], sep, rng, 6)))
        return forms
    forms = []
    ops = [SHEET_OP[n[1]]]
    if n[1] == '+' and (kind(n[2]) == 2 or kind(n[3]) == 2):
        ops = ['&', '+']
    for op in ops:
        lv = SHEET_LV[op]
        forms.append((lv, lambda op=op, lv=lv: noisy(n[2], sep, rng, lv) + ws() + op + ws() + noisy(n[3], sep, rng, lv + 1)))
    if n[1] == '/' and n[3] == ('num', '100'):
        forms.append((6, lambda: noisy(n[2], sep, rng, 7) + ws() + '%'))
    return forms


def refs_of(n, out):
    t = n[0]
    if t == 'ref':
        out.append(n[1])
    elif t == 'range':
        out.extend([n[1], n[2]])
    elif t == 'call':
        for a in n[2]:
            refs_of(a, out)
    elif t in ('neg', 'group'):
        refs_of(n[1], out)
    elif t == 'bin':
        refs_of(n[2], out)
        refs_of(n[3], out)
    return out


def distinct(items):
    seen = []
    for i in items:
        if i not in seen:
            seen.append(i)
    return seen


def esc(s):
    return s.replace('\\', '\\\\').replace('\n', '\\n').replace('\t', '\\t').replace('\r', '\\r')


def main():
    rng = random.Random(SEED)
    lines = []
    seen = set()
    while len(lines) < CASES:
        n = autogroup(top(rng, rng.randint(1, 6)), rng)
        g = guion(n)
        if g in seen:
            continue
        seen.add(g)
        lines.append('\t'.join(esc(x) for x in [
            '=' + sheet(n, ',')[0], '=' + sheet(n, ';')[0], g,
            '=' + noisy(n, ',', rng), '=' + noisy(n, ';', rng), '|'.join(distinct(refs_of(n, [])))]))
    open('sheet_random.tsv', 'w').write('\n'.join(lines) + '\n')

    hand = []

    def span(text, needle, nth=0):
        i = -1
        for _ in range(nth + 1):
            i = text.index(needle, i + 1)
        return i, i + len(needle)

    def F(sep, typed, expected, refs=''):
        hand.append(['F', sep, typed, expected, refs])

    def Fe(sep, typed, code, needle, nth=0, whole=False, at=None):
        s, e = span(typed, needle, nth) if at is None else at
        hand.append(['F', sep, typed, '!%s:%d:%d' % (code, s, e), ''])

    def T(sep, src, names, expected):
        hand.append(['T', sep, src, names, expected])

    def Te(sep, src, names, code, needle, nth=0):
        s, e = span(src, needle, nth)
        hand.append(['T', sep, src, names, '!%s:%d:%d' % (code, s, e)])

    def R(src, keys, expected):
        hand.append(['R', src, keys, expected])

    # reading: each rule
    F(',', '=A1+B2', 'ref("A1") + ref("B2")', 'A1|B2')
    F(',', '  =  a1 + $b$2 + C$3 + $D4 + ab12 ', 'ref("a1") + ref("$b$2") + ref("C$3") + ref("$D4") + ref("ab12")', 'a1|$b$2|C$3|$D4|ab12')
    F(',', '=SUM(A1:B9)', 'sum(range(ref("A1"), ref("B9")))', 'A1|B9')
    F(',', '=sum($A$1:$B$9, A1)', 'sum(range(ref("$A$1"), ref("$B$9")), ref("A1"))', '$A$1|$B$9|A1')
    F(',', '=SuM(1,2;', None)
    F(';', '=SUM(1;2;3)', 'sum(1, 2, 3)')
    F(';', '=SUM(1,5;2,25)', 'sum(1.5, 2.25)')
    F(',', '=SUM(1.5,2.25)', 'sum(1.5, 2.25)')
    F(';', '=,5+1', '0.5 + 1')
    F(',', '=.5+1', '0.5 + 1')
    F(',', '=1e3+2E-2+3e+1', '1e3 + 2E-2 + 3e+1')
    F(';', '=1,5e3', '1.5e3')
    F(',', '="a"&A1', '"a" + ref("A1")', 'A1')
    F(',', '="a"&A1+B1', '"a" + (ref("A1") + ref("B1"))', 'A1|B1')
    F(',', '=A1+B1&"a"', 'ref("A1") + ref("B1") + "a"', 'A1|B1')
    F(',', '=A1&B1&C1', 'ref("A1") + ref("B1") + ref("C1")', 'A1|B1|C1')
    F(',', '=A1&(B1&C1)', 'ref("A1") + (ref("B1") + ref("C1"))', 'A1|B1|C1')
    F(',', '=A1-B1&C1', 'ref("A1") - ref("B1") + ref("C1")', 'A1|B1|C1')
    F(',', '=A1&B1-C1', 'ref("A1") + (ref("B1") - ref("C1"))', 'A1|B1|C1')
    F(',', '=A1&B1=C1', 'ref("A1") + ref("B1") == ref("C1")', 'A1|B1|C1')
    F(',', '=A1=B1', 'ref("A1") == ref("B1")', 'A1|B1')
    F(',', '=A1<>B1', 'ref("A1") != ref("B1")', 'A1|B1')
    F(',', '=A1<=B1', 'ref("A1") <= ref("B1")', 'A1|B1')
    F(',', '=A1>=B1', 'ref("A1") >= ref("B1")', 'A1|B1')
    F(',', '=A1<B1', 'ref("A1") < ref("B1")', 'A1|B1')
    F(',', '=A1>B1', 'ref("A1") > ref("B1")', 'A1|B1')
    F(',', '=A1=B1=C1', 'ref("A1") == ref("B1") == ref("C1")', 'A1|B1|C1')
    F(',', '=A1=(B1=C1)', 'ref("A1") == (ref("B1") == ref("C1"))', 'A1|B1|C1')
    F(',', '=2^3', 'power(2, 3)')
    F(',', '=2^3^2', 'power(power(2, 3), 2)')
    F(',', '=2^(3^2)', 'power(2, (power(3, 2)))')
    F(',', '=-2^2', 'power(-2, 2)')
    F(',', '=-(2^2)', '-(power(2, 2))')
    F(',', '=-POWER(2,2)', '-power(2, 2)')
    F(',', '=POWER(A1*B1,2)', 'power(ref("A1") * ref("B1"), 2)', 'A1|B1')
    F(',', '=(A1*B1)^2', 'power((ref("A1") * ref("B1")), 2)', 'A1|B1')
    F(',', '=(A1*B1)+C1', '(ref("A1") * ref("B1")) + ref("C1")', 'A1|B1|C1')
    F(',', '=(A1)', '(ref("A1"))', 'A1')
    F(',', '=SUM((A1),(2))', 'sum((ref("A1")), (2))', 'A1')
    F(',', '=A1*(B1)', 'ref("A1") * (ref("B1"))', 'A1|B1')
    F(',', '=((1))', '((1))')
    F(',', '=-(1)', '-(1)')
    F(',', '=+(1)', '(1)')
    F(',', '="a"&(A1+B1)', '"a" + (ref("A1") + ref("B1"))', 'A1|B1')
    F(',', '=A1*(10/100)', 'ref("A1") * (10 / 100)', 'A1')
    F(',', '=2^-2', 'power(2, -2)')
    F(',', '=2*3^2', '2 * power(3, 2)')
    F(',', '=(2*3)^2', 'power((2 * 3), 2)')
    F(',', '=A1^B1^C1', 'power(power(ref("A1"), ref("B1")), ref("C1"))', 'A1|B1|C1')
    F(',', '=POWER(2,3)', 'power(2, 3)')
    F(',', '=50%', '50 / 100')
    F(',', '=A1*10%', 'ref("A1") * (10 / 100)', 'A1')
    F(',', '=A1/10%', 'ref("A1") / (10 / 100)', 'A1')
    F(',', '=A1+10%', 'ref("A1") + 10 / 100', 'A1')
    F(',', '=-5%', '-5 / 100')
    F(',', '=(1+2)%', '(1 + 2) / 100')
    F(',', '=2^50%', 'power(2, 50 / 100)')
    F(',', '=A1%%', 'ref("A1") / 100 / 100', 'A1')
    F(',', '=-A1%', '-ref("A1") / 100', 'A1')
    F(',', '=-(A1%)', '-(ref("A1") / 100)', 'A1')
    F(',', '=+A1', 'ref("A1")', 'A1')
    F(',', '=+-+A1', '-ref("A1")', 'A1')
    F(',', '=--A1', '--ref("A1")', 'A1')
    F(',', '=-(A1+B1)', '-(ref("A1") + ref("B1"))', 'A1|B1')
    F(',', '=A1-(B1-C1)', 'ref("A1") - (ref("B1") - ref("C1"))', 'A1|B1|C1')
    F(',', '=A1-B1-C1', 'ref("A1") - ref("B1") - ref("C1")', 'A1|B1|C1')
    F(',', '=((A1+B1))*2', '((ref("A1") + ref("B1"))) * 2', 'A1|B1')
    F(',', '=A1*(B1+C1)', 'ref("A1") * (ref("B1") + ref("C1"))', 'A1|B1|C1')
    F(',', '=A1/B1*C1', 'ref("A1") / ref("B1") * ref("C1")', 'A1|B1|C1')
    F(',', '=TRUE', 'true')
    F(',', '=false', 'false')
    F(',', '=TRUE()', 'true()')
    F(',', '=False()', 'false()')
    F(',', '=IF(TRUE,1,2)', 'if(true, 1, 2)')
    F(',', '=IF(A1>1,"y","n")', 'if(ref("A1") > 1, "y", "n")', 'A1')
    F(',', '=NOT(TRUE)', 'not(true)')
    F(',', '=AND(TRUE,FALSE)', 'and(true, false)')
    F(',', '=Or(TRUE)', 'or(true)')
    F(',', '="say ""hi"""', '"say \\"hi\\""')
    F(',', '="a""b\\c"', '"a\\"b\\\\c"')
    F(',', '="line1\nline2"&A1', '"line1\\nline2" + ref("A1")', 'A1')
    F(',', '="tab\there\rcr"&A1', '"tab\\there\\rcr" + ref("A1")', 'A1')
    F(',', '="\u00e9\u4e2d"&A1', '"\u00e9\u4e2d" + ref("A1")', 'A1')
    F(',', '="a;b,c"&A1', '"a;b,c" + ref("A1")', 'A1')
    F(',', '=ISERROR(A1)', 'iserror(ref("A1"))', 'A1')
    F(',', '=LOG10(2)', None)
    F(',', '=A1\n+\tB1', 'ref("A1") + ref("B1")', 'A1|B1')
    F(',', '=A1 &"b"&A1', 'ref("A1") + "b" + ref("A1")', 'A1')
    F(',', '=A1:B2', None)
    # canonical form: the typed text comes back in canonical form from formula_to_spreadsheet
    # reading errors and their spans
    Fe(',', 'A1+1', 'E_FORMULA_SYNTAX', '', at=(0, 1))
    Fe(',', '', 'E_FORMULA_SYNTAX', '', at=(0, 0))
    Fe(',', '   ', 'E_FORMULA_SYNTAX', '', at=(3, 3))
    Fe(',', ' \u00e9+1', 'E_FORMULA_SYNTAX', '\u00e9')
    Fe(',', '==1', 'E_FORMULA_SYNTAX', '=', 1)
    Fe(',', '=1+', 'E_FORMULA_SYNTAX', '', at=(3, 3))
    Fe(',', '=1+*2', 'E_FORMULA_SYNTAX', '*')
    Fe(',', '=(1+2', 'E_FORMULA_SYNTAX', '(')
    Fe(',', '=1+2)', 'E_FORMULA_SYNTAX', ')')
    Fe(',', '=SUM(1,2', 'E_FORMULA_SYNTAX', '(')
    Fe(',', '=SUM(1 2)', 'E_FORMULA_SYNTAX', '2')
    Fe(',', '=1 2', 'E_FORMULA_SYNTAX', '2')
    Fe(',', '=foo', 'E_FORMULA_SYNTAX', 'foo')
    Fe(',', '=Total+1', 'E_FORMULA_SYNTAX', 'Total')
    Fe(',', '=A1B+1', 'E_FORMULA_SYNTAX', 'A1B')
    Fe(',', '=ABCD1+1', 'E_FORMULA_SYNTAX', 'ABCD1')
    Fe(',', '=A0+1', 'E_FORMULA_SYNTAX', 'A0')
    Fe(',', '=$+1', 'E_FORMULA_SYNTAX', '$')
    Fe(',', '=$1+1', 'E_FORMULA_SYNTAX', '$')
    Fe(',', '=A1:5', 'E_FORMULA_SYNTAX', '5')
    Fe(',', '=A1:', 'E_FORMULA_SYNTAX', '', at=(4, 4))
    Fe(',', '=1;2', 'E_FORMULA_SYNTAX', ';')
    Fe(';', '=1.5', 'E_FORMULA_SYNTAX', '.')
    Fe(';', '=SUM(A1,B1)', 'E_FORMULA_SYNTAX', ',')
    F(';', '=SUM(1,2)', 'sum(1.2)')
    Fe(',', '=1.', 'E_FORMULA_SYNTAX', '1.')
    Fe(';', '=1,', 'E_FORMULA_SYNTAX', '1,')
    Fe(',', '=1e', 'E_FORMULA_SYNTAX', '1e')
    Fe(',', '=1e+', 'E_FORMULA_SYNTAX', '1e+')
    Fe(',', '=1_000', 'E_FORMULA_SYNTAX', '1_000')
    Fe(',', '=0x1F', 'E_FORMULA_SYNTAX', '0x1F')
    Fe(',', '=12abc', 'E_FORMULA_SYNTAX', '12abc')
    Fe(',', '="abc', 'E_FORMULA_SYNTAX', '"abc')
    Fe(',', '=A1 & "ab', 'E_FORMULA_SYNTAX', '"ab')
    Fe(',', '=A1!B1', 'E_FORMULA_SYNTAX', '!')
    Fe(',', '=[.A1]', 'E_FORMULA_SYNTAX', '[')
    Fe(',', '=Sheet1.A1', 'E_FORMULA_SYNTAX', 'Sheet1')
    Fe(',', '=NOPE(1)', 'E_FORMULA_FUNCTION', 'NOPE')
    Fe(',', '=1+nope(1)', 'E_FORMULA_FUNCTION', 'nope')
    Fe(',', '=REF(1)', 'E_FORMULA_FUNCTION', 'REF')
    Fe(',', '=Range(A1,B1)', 'E_FORMULA_FUNCTION', 'Range')
    Fe(',', '=POWER(2)', 'E_FORMULA_ARITY', 'POWER(2)')
    Fe(',', '=IF()', 'E_FORMULA_ARITY', 'IF()')
    Fe(',', '=NOT(TRUE,FALSE)', 'E_FORMULA_ARITY', 'NOT(TRUE,FALSE)')
    Fe(',', '=A1:B2+1', 'E_FORMULA_RANGE', 'A1:B2')
    Fe(',', '=IF(A1:B2,1,2)', 'E_FORMULA_RANGE', 'A1:B2')
    Fe(',', '="a"+1', 'E_FORMULA_TYPE', '"a"+1')
    Fe(',', '="a"&1', 'E_FORMULA_TYPE', '"a"&1')
    Fe(',', '=1+TRUE', 'E_FORMULA_TYPE', '1+TRUE')
    Fe(',', '=A1+1&"a"+TRUE', 'E_FORMULA_TYPE', '"a"+TRUE')
    Fe(',', '=-"a"', 'E_FORMULA_TYPE', '-"a"')
    Fe(',', '="a"^2', 'E_FORMULA_TYPE', '"a"')
    Fe(',', '=2^"a"', 'E_FORMULA_TYPE', '"a"')
    Fe(',', '="a"%', 'E_FORMULA_TYPE', '"a"%')
    Fe(',', '=1="a"', 'E_FORMULA_TYPE', '1="a"')
    Fe(',', '=5%+"x"', 'E_FORMULA_TYPE', '5%+"x"')
    Fe(',', '="\u00e9\u4e2d"&1', 'E_FORMULA_TYPE', '"\u00e9\u4e2d"&1')
    Fe(',', '=SUM("\u00e9",1)+nope(1)', 'E_FORMULA_FUNCTION', 'nope')
    Fe(',', '=1+1e999999', 'E_FORMULA_LIMIT', '1e999999')
    Fe(',', '=' + '(' * 65 + '1' + ')' * 65, 'E_FORMULA_LIMIT', '(', 64)
    Fe(',', '=' + '-' * 65 + '1', 'E_FORMULA_LIMIT', '-', 64)
    Fe(',', '=' + 'SUM(' * 65 + '1' + ')' * 65, 'E_FORMULA_LIMIT', 'SUM', 64)
    big = '=' + '1+' * 4096 + '1'
    hand.append(['F', ',', big, '!E_FORMULA_LIMIT:%d:%d' % (8192, len(big)), ''])
    # the deepest nesting the core allows, 64 levels, in every kind
    F(',', '=' + '(' * 64 + '1' + ')' * 64, '(' * 64 + '1' + ')' * 64)
    F(',', '=' + 'SUM(' * 64 + '1' + ')' * 64, 'sum(' * 64 + '1' + ')' * 64)
    F(',', '=' + '-' * 64 + '1', '-' * 64 + '1')
    F(',', '=' + '1+(' * 59 + '1+1' + ')' * 59, '1 + (' * 59 + '1 + 1' + ')' * 59)
    F(',', '=' + 'A1*(B1+' * 30 + '1' + ')' * 30, 'ref("A1") * (ref("B1") + ' * 30 + '1' + ')' * 30, 'A1|B1')
    T(',', 'sum(' * 64 + '1' + ')' * 64, '', '=' + 'SUM(' * 64 + '1' + ')' * 64)
    T(',', '-' * 64 + '1', '', '=' + '-' * 64 + '1')
    T(',', '1 + (' * 59 + '1 + 1' + ')' * 59, '', '=' + '1+(' * 59 + '1+1' + ')' * 59)
    T(';', 'ref("A1") * (ref("B1") + ' * 30 + '1' + ')' * 30, '', '=' + 'A1*(B1+' * 30 + '1' + ')' * 30)
    # separators and versions
    hand.append(['F', ':', '=1', '!E_FORMULA_SEPARATOR:0:0', ''])
    hand.append(['F', '', '=1', '!E_FORMULA_SEPARATOR:0:0', ''])
    hand.append(['F', ' ,', '=1', '!E_FORMULA_SEPARATOR:0:0', ''])
    hand.append(['V', '=1', '', '99', '!E_FORMULA_VERSION:0:0'])
    hand.append(['V', '=1', '', '0', '!E_FORMULA_VERSION:0:0'])
    hand.append(['W', 'if(true, 1, 2)', '', '99', '!E_FORMULA_VERSION:0:0'])

    # writing
    T(',', 'ref("A1") + ref("B2")', '', '=A1+B2')
    T(',', 'ref("a1") + ref("$b$2") + ref("C$3") + ref("$D4") + ref("ab12")', '', '=a1+$b$2+C$3+$D4+ab12')
    T(',', 'sum(range(ref("A1"), ref("B9")))', '', '=SUM(A1:B9)')
    T(',', 'sum(range(ref("price"), ref("tax")), ref("x1"))', 'price=$A$1;tax=B$9;x1=C3', '=SUM($A$1:B$9,C3)')
    T(';', 'sum(range(ref("price"), ref("tax")), ref("x1"))', 'price=$A$1;tax=B$9;x1=C3', '=SUM($A$1:B$9;C3)')
    T(',', 'ref("A1") + ref("b")', 'b=Z9', '=A1+Z9')
    T(',', 'ref("A1") + ref("b")', 'A1=Q7;b=Z9', '=Q7+Z9')
    T(';', 'sum(1.5, 2.25, 1e3, 2.5E-2)', '', '=SUM(1,5;2,25;1e3;2,5E-2)')
    T(',', 'sum(1.5, 2.25)', '', '=SUM(1.5,2.25)')
    T(',', '"a" + ref("A1")', '', '="a"&A1')
    T(',', 'ref("A1") + "a"', '', '=A1&"a"')
    T(',', 'ref("A1") + ref("B1")', '', '=A1+B1')
    T(',', '"a" + "b" + ref("A1")', '', '="a"&"b"&A1')
    T(',', '"a" + (ref("A1") + ref("B1"))', '', '="a"&(A1+B1)')
    T(',', 'ref("A1") + (ref("B1") + ref("C1"))', '', '=A1+(B1+C1)')
    T(',', '"a" + ref("A1") - ref("B1")', '', '="a"+A1-B1')
    T(',', 'ref("A1") + "a" + ref("B1")', '', '=A1+"a"+B1')
    T(',', '"a" + ref("A1") + "b"', '', '="a"&A1&"b"')
    T(',', '"a" + ref("A1") * ref("B1")', '', '="a"&A1*B1')
    T(',', '"a" + ref("A1") < ref("B1")', '', '="a"&A1<B1')
    T(',', 'ref("B1") - ref("C1") + "a" + ref("B1")', '', '=B1-C1+"a"+B1')
    T(',', '("a" + ref("A1")) * 2', '', '=("a"&A1)*2')
    T(',', 'ref("A1") + ref("B1") + "a"', '', '=A1+B1&"a"')
    T(',', 'ref("A1") == ref("B1")', '', '=A1=B1')
    T(',', 'ref("A1") != ref("B1")', '', '=A1<>B1')
    T(',', 'ref("A1") <= ref("B1")', '', '=A1<=B1')
    T(',', 'ref("A1") >= ref("B1")', '', '=A1>=B1')
    T(',', 'ref("A1") < ref("B1")', '', '=A1<B1')
    T(',', 'ref("A1") > ref("B1")', '', '=A1>B1')
    T(',', 'ref("A1") == ref("B1") == ref("C1")', '', '=A1=B1=C1')
    T(',', 'ref("A1") == (ref("B1") == ref("C1"))', '', '=A1=(B1=C1)')
    T(',', '"a" + ref("A1") == "b"', '', '="a"&A1="b"')
    T(',', 'power(2, 3)', '', '=2^3')
    T(',', 'power(power(2, 3), 2)', '', '=2^3^2')
    T(',', 'power(-2, 2)', '', '=-2^2')
    T(',', '-power(2, 2)', '', '=-POWER(2,2)')
    T(',', '-(power(2, 2))', '', '=-(2^2)')
    T(',', '--power(2, 2)', '', '=--POWER(2,2)')
    T(',', 'power(2, 2) * 3', '', '=2^2*3')
    T(',', 'ref("A1") - power(2, 2)', '', '=A1-2^2')
    T(',', 'power(2, -2)', '', '=2^-2')
    T(',', '2 * power(3, 2)', '', '=2*3^2')
    T(',', 'power(2 * 3, 2)', '', '=POWER(2*3,2)')
    T(';', 'power(2 * 3, 2)', '', '=POWER(2*3;2)')
    T(',', 'power((2 * 3), 2)', '', '=(2*3)^2')
    T(',', 'power(ref("A1") + 1, 2)', '', '=POWER(A1+1,2)')
    T(',', 'power(2, ref("A1") * 2)', '', '=POWER(2,A1*2)')
    T(',', 'power(2, power(3, 2))', '', '=2^POWER(3,2)')
    T(',', 'power(power(2, 3), power(4, 5))', '', '=2^3^POWER(4,5)')
    T(',', 'power(2, (power(3, 2)))', '', '=2^(3^2)')
    T(',', 'power(ref("A1"), -ref("B1"))', '', '=A1^-B1')
    T(',', 'power(-ref("A1"), 2)', '', '=-A1^2')
    T(',', 'power("a" + ref("A1"), 2)', '', '=POWER("a"&A1,2)')
    T(',', 'power(power(2, 3) * 2, 2)', '', '=POWER(2^3*2,2)')
    T(',', 'power(2, if(true, 1, 2))', '', '=2^IF(TRUE,1,2)')
    T(',', 'power(2, 3 / 100)', '', '=POWER(2,3/100)')
    T(',', 'power(2, (3 / 100))', '', '=2^(3/100)')
    T(',', 'power(1 + 2, ref("A1") - 1)', '', '=POWER(1+2,A1-1)')
    T(',', 'ref("A1") * (10 / 100)', '', '=A1*(10/100)')
    T(',', 'ref("A1") / 100', '', '=A1/100')
    T(',', '-ref("A1") / 100', '', '=-A1/100')
    T(',', '-(ref("A1") / 100)', '', '=-(A1/100)')
    T(',', '(ref("A1") + 1) / 100', '', '=(A1+1)/100')
    T(',', '-ref("A1")', '', '=-A1')
    T(',', '--ref("A1")', '', '=--A1')
    T(',', '-(ref("A1") + ref("B1"))', '', '=-(A1+B1)')
    T(',', 'ref("A1") - -ref("B1")', '', '=A1--B1')
    T(',', 'ref("A1") * -ref("B1")', '', '=A1*-B1')
    T(',', 'ref("A1") < -ref("B1")', '', '=A1<-B1')
    T(',', 'ref("A1") - (ref("B1") - ref("C1"))', '', '=A1-(B1-C1)')
    T(',', 'ref("A1") - ref("B1") - ref("C1")', '', '=A1-B1-C1')
    T(',', '(ref("A1") + ref("B1")) * 2', '', '=(A1+B1)*2')
    T(',', 'true', '', '=TRUE')
    T(',', 'false', '', '=FALSE')
    T(',', 'true()', '', '=TRUE()')
    T(',', 'false()', '', '=FALSE()')
    T(',', 'if(true, 1, 2)', '', '=IF(TRUE,1,2)')
    T(',', 'if(ref("A1") > 1, "y", "n")', '', '=IF(A1>1,"y","n")')
    T(';', 'if(ref("A1") > 1, "y;n", "n")', '', '=IF(A1>1;"y;n";"n")')
    T(',', 'not(true)', '', '=NOT(TRUE)')
    T(',', 'and(true, false)', '', '=AND(TRUE,FALSE)')
    T(',', 'or(true)', '', '=OR(TRUE)')
    T(',', '"say \\"hi\\""', '', '="say ""hi"""')
    T(',', '"a\\"b\\\\c" + ref("A1")', '', '="a""b\\c"&A1')
    T(',', '"line1\\nline2" + ref("A1")', '', '="line1\nline2"&A1')
    T(',', '"tab\\there\\rcr" + ref("A1")', '', '="tab\there\rcr"&A1')
    T(',', '"\u00e9\u4e2d" + ref("A1")', '', '="\u00e9\u4e2d"&A1')
    T(',', 'iserror(ref("A1"))', '', '=ISERROR(A1)')
    T(',', '0.5 + 1e3', '', '=0.5+1e3')
    T(';', '0.5 + 1e3', '', '=0,5+1e3')
    T(',', '007', '', '=007')
    T(',', '1 * (2 * 3)', '', '=1*(2*3)')
    T(',', 'ref("A1") +\n\t 1', '', '=A1+1')
    T(',', 'ref("\u00e9")', '\u00e9=A1', '=A1')
    # writing: errors
    Te(',', 'ref("A1") and ref("B1")', '', 'E_FORMULA_SHEET_OPERATOR', 'and')
    Te(',', 'ref("A1") or ref("B1")', '', 'E_FORMULA_SHEET_OPERATOR', 'or')
    Te(',', 'not ref("A1")', '', 'E_FORMULA_SHEET_OPERATOR', 'not')
    Te(',', 'ref("A1") // 2', '', 'E_FORMULA_SHEET_OPERATOR', '//')
    Te(',', 'ref("A1") % 2', '', 'E_FORMULA_SHEET_OPERATOR', '%')
    Te(',', 'if(ref("A1") // 2 > 1, 1, 2)', '', 'E_FORMULA_SHEET_OPERATOR', '//')
    Te(',', '1 + ref("A1") % 2 // 3', '', 'E_FORMULA_SHEET_OPERATOR', '%')
    Te(',', 'ref("A1") == 1 and ref("B1") == 2', '', 'E_FORMULA_SHEET_OPERATOR', 'and')
    Te(',', '1_000 + ref("A1")', '', 'E_FORMULA_SHEET_LITERAL', '1_000')
    Te(',', 'ref("A1") + 1.5_5', '', 'E_FORMULA_SHEET_LITERAL', '1.5_5')
    Te(',', '"\\u{e9}" + ref("A1")', '', 'E_FORMULA_SHEET_LITERAL', '"\\u{e9}"')
    Te(',', 'ref("A1") + "\\u{41}"', '', 'E_FORMULA_SHEET_LITERAL', '"\\u{41}"')
    Te(',', 'ref("price") + 1', '', 'E_FORMULA_SHEET_REF', 'ref("price")')
    Te(',', 'ref("A1") + ref("total")', 'total=Total', 'E_FORMULA_SHEET_REF', 'ref("total")')
    Te(',', 'ref("A1") + ref("total")', 'total=A1:B2', 'E_FORMULA_SHEET_REF', 'ref("total")')
    Te(',', 'ref("A1") + ref("A$")', '', 'E_FORMULA_SHEET_REF', 'ref("A$")')
    Te(',', 'ref("A0") + 1', '', 'E_FORMULA_SHEET_REF', 'ref("A0")')
    Te(',', 'ref("ABCD1") + 1', '', 'E_FORMULA_SHEET_REF', 'ref("ABCD1")')
    Te(',', 'sum(range(ref("A1"), ref("b")))', '', 'E_FORMULA_SHEET_REF', 'ref("b")')
    Te(',', 'sum(range(ref("a"), ref("B1")))', '', 'E_FORMULA_SHEET_REF', 'ref("a")')
    T(',', '(1 + 2) + 3', '', '=(1+2)+3')
    T(',', '((1 + 2)) * 3', '', '=((1+2))*3')
    T(',', '(ref("A1"))', '', '=(A1)')
    T(',', '1 + (ref("A1"))', '', '=1+(A1)')
    T(',', 'sum((1 + 2), 3)', '', '=SUM((1+2),3)')
    T(',', 'power((1 + 2), 3)', '', '=(1+2)^3')
    T(',', '(1 * 2) * 3', '', '=(1*2)*3')
    T(',', '1 - (2 * 3)', '', '=1-(2*3)')
    T(',', '-(ref("A1"))', '', '=-(A1)')
    T(',', '(ref("A1") == ref("B1")) == ref("C1")', '', '=(A1=B1)=C1')
    T(',', '((((ref("A1")))))', '', '=((((A1))))')
    T(',', '(ref("A1") * ref("B1")) + ref("C1")', '', '=(A1*B1)+C1')
    # two errors in one source: the leftmost is reported
    Te(',', 'ref("x") == 1_000 and ref("y")', '', 'E_FORMULA_SHEET_REF', 'ref("x")')
    Te(',', '1_000 + ref("x") // 2', '', 'E_FORMULA_SHEET_LITERAL', '1_000')
    Te(',', 'ref("A1") // 2 + 1_000', '', 'E_FORMULA_SHEET_OPERATOR', '//')
    Te(',', '(ref("A1") + 1) // 2 and ref("x")', '', 'E_FORMULA_SHEET_OPERATOR', '//')
    Te(',', 'ref("A1") + "\\u{41}" + ref("x")', '', 'E_FORMULA_SHEET_LITERAL', '"\\u{41}"')
    Te(',', 'sum(range(ref("A1"), ref("b")), ref("x"))', '', 'E_FORMULA_SHEET_REF', 'ref("b")')
    Te(',', 'ref("A1") + ref("A1") and not ref("x")', '', 'E_FORMULA_SHEET_OPERATOR', 'and')
    Te(',', 'not ref("A1") == ref("B1") + 1_000', '', 'E_FORMULA_SHEET_OPERATOR', 'not')
    # writing: errors of the core, with the core's spans
    hand.append(['T', ',', 'ref("A1") +', '', '!E_FORMULA_SYNTAX:11:11'])
    hand.append(['T', ',', '"a" + 1', '', '!E_FORMULA_TYPE:0:7'])
    hand.append(['T', ',', 'nope(1)', '', '!E_FORMULA_FUNCTION:0:4'])
    hand.append(['W', 'ref("A1")', '', '99', '!E_FORMULA_VERSION:0:0'])
    hand.append(['S', 'ref("A1")', '', ':', '!E_FORMULA_SEPARATOR:0:0'])
    hand.append(['S', 'ref("A1")', '', '', '!E_FORMULA_SEPARATOR:0:0'])

    # renaming
    R('ref("$A$1") + ref("B2")', '$A$1=price;B2=tax', 'ref("price") + ref("tax")')
    R('ref("$A$1") + ref("B2")', '$A$1=price', 'ref("price") + ref("B2")')
    R('ref("A1") + ref("A1")', 'A1=x', 'ref("x") + ref("x")')
    R('sum(range(ref("A1"), ref("B9")), ref("C1"))', 'A1=a;B9=b;C1=c', 'sum(range(ref("a"), ref("b")), ref("c"))')
    R('  ref( "A1" )  +   1', 'A1=a', '  ref( "a" )  +   1')
    R('ref("A1") + "ref(\\"A1\\")"', 'A1=a', 'ref("a") + "ref(\\"A1\\")"')
    R('ref("A1")', 'A1=say "hi"', 'ref("say \\"hi\\"")')
    R('ref("\\u{41}1")', 'A1=k', 'ref("k")')
    R('ref("A1")', 'A1=\u00e9\\\\', 'ref("\u00e9\\\\\\\\")')
    R('1 + 2', 'A1=a', '1 + 2')
    R('ref("A1")', '', 'ref("A1")')
    R('ref("A1")  +  ref("B1")', 'A1=B1;B1=A1', 'ref("B1")  +  ref("A1")')
    hand.append(['R', 'ref(', '', '!E_FORMULA_SYNTAX:3:4'])
    hand.append(['R', 'ref("A1") + nope(1)', 'A1=x', '!E_FORMULA_FUNCTION:%d:%d' % span('ref("A1") + nope(1)', 'nope')])
    hand.append(['RV', 'ref("A1")', 'A1=x', '!E_FORMULA_VERSION:0:0'])

    out = []
    for row in hand:
        if row[0] in ('F',) and row[3] is None:
            continue
        out.append('\t'.join(esc(x) for x in row))
    open('sheet_hand.tsv', 'w').write('\n'.join(out) + '\n')
    print(len(lines), 'random cases,', len(out), 'hand cases')


main()
