#!/usr/bin/env python3
"""Writes the formula-1 conformance corpus: cases.jsonl and functions.txt.

Run from the repository root:   python3 -I language/conformance/formula-1/gen_corpus.py
Regenerating gives identical bytes (every random choice comes from random.Random with a fixed seed).

Nothing here is produced by the Guion implementation. The expected value of every case comes from
the independent Python models, written from the rules in the header of language/stdlib/formula.gu
and from the OpenFormula 1.4 text:
  crates/cli/tests/fixtures/formula/gen_cases.py      operators, kinds, money, dates, text, flow, limits
  crates/cli/tests/fixtures/formula/gen_functions.py  the functions, with the spec citations
The case tables those two write (the .tsv files beside them) are converted here case by case; the
"extra" cases of each function and the random expressions are computed here by calling the same
models (loaded from their source files) through a small expression evaluator that is also written
here. Python's decimal module (Context(prec=34, rounding=ROUND_HALF_EVEN, Emin=-6143, Emax=6144))
is the arithmetic oracle throughout.
"""
import json
import os
import random
import re
import sys
from decimal import Decimal as DEC
from pathlib import Path

SEED = 20261214
RANDOM_CASES = 2000
OUT_DIR = None
if len(sys.argv) > 1:
    # an audit run, not the corpus: --seed N --random N --out DIR writes a scratch corpus elsewhere
    a = sys.argv[1:]
    SEED = int(a[a.index('--seed') + 1])
    RANDOM_CASES = int(a[a.index('--random') + 1])
    OUT_DIR = Path(a[a.index('--out') + 1])
EXTRA_PER_FUNCTION = 8

ROOT = Path(__file__).resolve().parents[3]
OUT = Path(__file__).resolve().parent
FIX = ROOT / 'crates/cli/tests/fixtures/formula'
REGISTRY = ROOT / 'language/stdlib/formula_registry.gu'


def load_model(name):
    src = (FIX / name).read_text()
    src = re.sub(r'\nmain\(\)\s*$', '\n', src)  # the model's own table writer is not run
    ns = {'__name__': 'model_' + name[:-3], '__file__': str(FIX / name)}
    here = os.getcwd()
    os.chdir(FIX)  # the models read currency_data.gu by a path relative to this directory
    try:
        exec(compile(src, name, 'exec'), ns)
    finally:
        os.chdir(here)
    return ns


GC = load_model('gen_cases.py')
GF = load_model('gen_functions.py')
Block = GF['Block']
M = GF['M']
fcall = GF['fcall']
fmt = GF['fmt']
parse = GF['parse']

# ---- the registry (the version 1 function list) -------------------------------------------------------

FNS = {}
for m in re.finditer(r'^\s+return Some\(FnInfo\((\d+), "(\w+)", (\d+), (-?\d+), "(\w*)", "(\w)", (\d+), (-?\d+), (true|false)\)\)',
                     REGISTRY.read_text(), re.M):
    FNS[m.group(2)] = dict(id=int(m.group(1)), min=int(m.group(3)), max=int(m.group(4)), params=m.group(5), result=m.group(6),
                           lazy=int(m.group(7)), handles=m.group(9) == 'true')
assert len(FNS) == 110, len(FNS)
NAMES = sorted(FNS)

# ---- the core functions and the clock functions (modelled here; gen_functions has the rest) -----------------

ERR_REF = ('er', 'R_FORMULA_REF')
TYPE = ('er', 'R_FORMULA_TYPE')
NUM = ('er', 'R_FORMULA_NUM')


def cond(v):
    """A condition: bool or empty (false); an error passes through; anything else is a type error."""
    if v[0] == 'er':
        return v
    if v[0] == 'e':
        return ('b', False)
    if v[0] == 'b':
        return v
    return TYPE


def sum_model(args):
    """SUM (header: left to right, exact): the first error or type failure in argument order wins, a scalar
    error beside a range included; money of one currency sums to money, with no rounding."""
    s = GF['seq'](args)
    if s[0] is not None:
        return s[0]
    d = GF['sum_items'](s[1])
    return ('m', d, s[3]) if s[2] == 2 else ('n', d)


def eval_power(x, y):
    for v in (x, y):
        if v[0] == 'er':
            return v
    xs = []
    for v in (x, y):
        if v[0] == 'e':
            xs.append(DEC(0))
        elif v[0] == 'n':
            xs.append(v[1])
        else:
            return TYPE
    a, b = xs
    if b == b.to_integral_value():
        try:
            return ('n', GF['pw'](a, int(b)))
        except GF['Fail'] as f:
            return f.v
    try:  # a fractional exponent: decimal_pow, correctly rounded (the oracle of the cross-check script)
        return ('n', GF['elem']('pow', a, b))
    except GF['Fail'] as f:
        return f.v


def eval_call(name, node_args, env):
    """node_args are expression nodes: the lazy forms evaluate only what they need."""
    if name == 'if':
        c = cond(ev(node_args[0], env))
        if c[0] == 'er':
            return c
        if len(node_args) == 1:
            return c
        if c[1]:
            return ev(node_args[1], env)
        return ev(node_args[2], env) if len(node_args) == 3 else ('b', False)
    if name in ('and', 'or'):
        stop = name == 'or'
        for a in node_args:
            c = cond(ev(a, env))
            if c[0] == 'er':
                return c
            if c[1] == stop:
                return ('b', stop)
        return ('b', not stop)
    if name == 'choose':
        i = ev(node_args[0], env)
        if i[0] == 'er':
            return i
        if i[0] not in ('n', 'e'):
            return TYPE
        k = i[1] if i[0] == 'n' else DEC(0)
        if k != k.to_integral_value() or not (1 <= k <= len(node_args) - 1):
            return NUM
        return ev(node_args[int(k)], env)
    args = [ev(a, env) for a in node_args]
    if name == 'true':
        return ('b', True)
    if name == 'false':
        return ('b', False)
    if name == 'not':
        return GC['unary']('not', args[0])
    if name == 'iserror':
        return ('b', args[0][0] == 'er')
    if name == 'isblank':
        return ('b', args[0][0] == 'e')
    if name == 'power':
        return eval_power(args[0], args[1])
    if name in ('now', 'today'):
        try:
            return GF['now_value' if name == 'now' else 'today_value'](env['now_ms'], env['zone'])
        except Exception:
            return NUM
    if name == 'sum':
        try:
            return sum_model(args)
        except GF['Fail'] as f:
            return f.v
    return fcall(name, args)


def ev(node, env):
    t = node[0]
    if t == 'lit':
        return node[1]
    if t == 'ref':
        return env['values'].get(node[1], ERR_REF)
    if t == 'range':
        return Block(env['pool'][node[1]])
    if t == 'un':
        return GC['unary'](node[1], ev(node[2], env))
    if t == 'bin':
        return GC['binary'](node[1], ev(node[2], env), ev(node[3], env))
    return eval_call(node[1], node[2], env)


# ---- JSON for values -------------------------------------------------------------------------------------


def jv(v):
    k = v[0]
    if k == 'e':
        return {'kind': 'empty'}
    if k == 'n':
        return {'kind': 'number', 'number': fmt(v[1])}
    if k == 't':
        return {'kind': 'text', 'text': v[1]}
    if k == 'b':
        return {'kind': 'bool', 'flag': v[1]}
    if k == 'd':
        return {'kind': 'date', 'number': fmt(v[1])}
    if k == 'm':
        return {'kind': 'money', 'number': fmt(v[1]), 'text': v[2]}
    if k == 'er':
        return {'kind': 'error', 'text': v[1]}
    raise ValueError(v)


def jblock(b):
    return [[jv(c) for c in row] for row in b]


CASES = []
SEEN = set()
COUNTS = {}


def add_case(group, origin, source, values, blocks, now_ms, zone, expected=None, error=None, section=None, note=None,
            version=None):
    case = {'id': None, 'group': group, 'origin': origin}
    if section:
        case['section'] = section
    if note:
        case['note'] = note
    if version is not None:
        case['version'] = version
    case['source'] = source
    case['values'] = values
    case['blocks'] = blocks
    case['now_ms'] = now_ms
    case['zone'] = zone
    if error is not None:
        case['expected_error'] = error
    else:
        case['expected'] = expected
    key = json.dumps([source, values, blocks, now_ms, zone, version], sort_keys=True)
    if key in SEEN:
        return False
    SEEN.add(key)
    n = COUNTS.get(group, 0) + 1
    COUNTS[group] = n
    case['id'] = f'{group}-{n:05d}'
    CASES.append(case)
    return True


# ---- the tables of the two models -----------------------------------------------------------------------

CALL_RE = re.compile(r'\b([a-z][a-z0-9_]*)\(')


def lead_function(source):
    for m in CALL_RE.finditer(source):
        if m.group(1) in FNS and m.group(1) not in ('true', 'false'):
            return m.group(1)
    for m in CALL_RE.finditer(source):
        if m.group(1) in FNS:
            return m.group(1)
    return None


def value_json(spec):
    return jv(parse(spec))


def read_table(name):
    return [l for l in (FIX / f'{name}.tsv').read_text().split('\n') if l != '']


def cases_from_table(name, group_of):
    for line in read_table(name):
        cols = line.split('\t')
        while len(cols) < 6:
            cols.append('')
        source, vals, blocks, expected, nowzone, cite = cols[:6]
        values = {}
        if vals:
            for pair in vals.split(';'):
                k, _, spec = pair.partition('=')
                values[k] = value_json(spec)
        bl = []
        if blocks:
            for b in blocks.split('|'):
                bl.append([[value_json(c) for c in row.split(',')] for row in b.split('/')] if b else [])
        now_ms, zone = 0, 'UTC'
        if nowzone:
            a, _, z = nowzone.partition('|')
            now_ms, zone = int(a), z
        group, section, note = group_of(source, cite)
        if expected.startswith('!'):
            code, s, e = expected[1:].split(':')
            add_case(group, f'table:{name}', source, values, bl, now_ms, zone, error={'code': code, 'start': int(s), 'end': int(e)},
                     section=section, note=note)
        else:
            add_case(group, f'table:{name}', source, values, bl, now_ms, zone, expected=value_json(expected), section=section, note=note)


def fn_group(source, cite):
    f = lead_function(source)
    return (f'function:{f}' if f else 'core'), None, None


def spec_group(source, cite):
    m = re.match(r'(\d+(?:\.\d+)+)\s*(.*)', cite)
    assert m, cite
    return 'spec', m.group(1), m.group(2)


def fixed(group):
    return lambda source, cite: (group, None, None)


# Spec statements about a fraction or a rounding that a binary floating-point implementation holds only
# approximately; the case keeps the exact decimal answer (34 digits, half-even).
EXACT = {
    ('value("2:00")', '6.13.34'): 'the spec says VALUE("2:00") is 2/24; the exact decimal 1/12 to 34 digits is kept, binary64 holds 0.08333333333333333',
    ('value("2:00") == 2 / 24', '6.13.34'): 'the equality VALUE("2:00") = 2/24 holds exactly in decimal arithmetic, with no binary64 tolerance',
    ('time(36, 90, 120)', '6.10.18'): 'TIME is (h*3600 + m*60 + s)/86400; the exact decimal to 34 digits is kept, binary64 holds 1.5638888888888889',
}


def tables():
    cases_from_table('fn_spec', spec_group)
    for t in ['ops', 'numbers', 'money', 'dates', 'texts']:
        cases_from_table(t, fixed('operator'))
    cases_from_table('errors', fixed('compile_error'))
    cases_from_table('limits', fixed('limit'))
    for t in ['sums', 'flow', 'fn_math', 'fn_info', 'fn_text', 'fn_date', 'fn_stats', 'fn_finance', 'fn_lookup']:
        cases_from_table(t, fn_group)
    for c in CASES:
        if c['group'] == 'spec':
            why = EXACT.get((c['source'], c['section']))
            if why:
                c['exact_decimal'] = True
                c['note'] += ' [exact decimal: ' + why + ']'


# ---- extra cases for each function: empty, error and money inputs ---------------------------------------

STRESS = ['e', 'er:R_FORMULA_NA', 'm:12.50:USD', 'er:R_DIV_ZERO', 'm:5:JPY', 'm:1:XXX', 'd:100', 't:abc', 'b:false', 'n:0', 'n:-3', 'm:-2.005:EUR',
          'er:R_FORMULA_REF', 'm:7:BHD']
GOOD_N = ['n:7', 'n:2', 'n:-2.5', 'n:0.5', 'n:3', 'n:12']
GOOD_T = ['t:abc', 't:hello world', 't:b', 't:42']


def good_for(letter, rng):
    if letter in 'nN':
        return rng.choice(GOOD_N)
    if letter in 'tT':
        return rng.choice(GOOD_T)
    if letter in 'bB':
        return rng.choice(['b:true', 'b:false'])
    return rng.choice(GOOD_N + GOOD_T)


def good_block(rng, rows=2, cols=2):
    return Block([[rng.choice(['n:1', 'n:2.5', 'n:-4', 'n:10', 't:abc', 'e']) for _ in range(cols)] for _ in range(rows)])


def make_extra(name, rng, vari):
    info = FNS[name]
    lo, hi = info['min'], info['max']
    arities = list(range(lo, (lo + 3 if hi < 0 else min(hi, lo + 3)) + 1))
    arity = arities[vari % len(arities)] if vari < 3 else rng.choice(arities)
    letters = [info['params'][min(i, len(info['params']) - 1)] for i in range(arity)]
    args = []
    for L in letters:
        if L == 'R' or (L.isupper() and rng.random() < 0.4):
            args.append(good_block(rng))
        else:
            args.append(good_for(L, rng))
    if vari >= 1 and arity:
        pos = rng.randrange(arity)
        if isinstance(args[pos], Block):
            kind = rng.choice(['allempty', 'error', 'money', 'mixed'])
            b = args[pos]
            if kind == 'allempty':
                args[pos] = Block([['e' for _ in row] for row in b.rows])
            elif kind == 'error':
                b.rows[rng.randrange(len(b.rows))][0] = rng.choice(['er:R_FORMULA_NA', 'er:R_DIV_ZERO'])
            elif kind == 'money':
                args[pos] = Block([[rng.choice(['m:1.5:USD', 'm:2.25:USD', 'm:3:USD']) for _ in row] for row in b.rows])
            else:
                b.rows[rng.randrange(len(b.rows))][1] = rng.choice(STRESS)
        else:
            args[pos] = STRESS[(vari - 1 + rng.randrange(len(STRESS))) % len(STRESS)]
    return args


def extras():
    rng = random.Random(SEED)
    now_ms = 1710054000000
    for name in NAMES:
        got = 0
        tries = 0
        if FNS[name]['max'] == 0:
            zero_arity_extras(name, rng)
            continue
        while got < EXTRA_PER_FUNCTION and tries < 400:
            tries += 1
            args = make_extra(name, rng, tries - 1)
            parts, vals, blocks, pool, values = [], {}, [], {}, {}
            for i, a in enumerate(args):
                if isinstance(a, Block):
                    parts.append(f'range(ref("p{i}"), ref("q{i}"))')
                    blocks.append([[value_json(c) for c in row] for row in a.rows])
                    pool[i] = [[parse(c) for c in row] for row in a.rows]
                else:
                    parts.append(f'ref("x{i}")')
                    vals[f'x{i}'] = value_json(a)
                    values[f'x{i}'] = parse(a)
            source = f'{name}({", ".join(parts)})'
            node = ('call', name, [('range', i) if isinstance(a, Block) else ('ref', f'x{i}') for i, a in enumerate(args)])
            try:
                r = ev(node, dict(values=values, pool=pool, now_ms=now_ms, zone='UTC'))
            except Exception:
                continue
            if add_case(f'function:{name}', 'extra', source, vals, blocks, now_ms, 'UTC', expected=jv(r)):
                got += 1
        assert got >= 5, (name, got)


def zero_arity_extras(name, rng):
    """A function with no argument has one call; its further cases put it beside an empty, error and money
    value, and (for the clock functions) at other instants and zones."""
    F = ('call', name, [])
    X = ('ref', 'x0')
    res = FNS[name]['result']
    shapes = [('bin', '==', F, X), ('bin', '==', X, F), ('call', 'iserror', [F]), ('call', 'isblank', [F]),
              ('call', 'if', [X, F, X]), ('call', 'if', [X, F]), ('call', 'if', [('lit', ('b', True), 'b', 'true'), F, X]),
              ('call', 'choose', [('lit', ('n', DEC(1)), 'n', '1'), F, X])]
    if res in ('n', 'a'):
        shapes += [('bin', '+', F, X), ('bin', '*', X, F), ('bin', '-', F, X)]
    got = 0
    for i in range(200):
        node = shapes[i % len(shapes)]
        x = rng.choice(STRESS + ['n:7', 'n:2.5', 'b:true', 'd:19000'])
        now_ms = rng.choice([0, 1710054000000, 1730613600000, 1700000000123, -86400000]) if name in ('now', 'today') else 1710054000000
        zone = rng.choice(['UTC', 'America/New_York', 'Asia/Kolkata', 'Pacific/Auckland', 'Europe/Paris']) if name in ('now', 'today') else 'UTC'
        uses = []
        source = render(node, rng, uses)
        env = dict(values={'x0': parse(x)}, pool={}, now_ms=now_ms, zone=zone)
        try:
            r = ev(node, env)
        except Exception:
            continue
        vals = {'x0': value_json(x)} if 'ref("x0")' in source else {}
        if add_case(f'function:{name}', 'extra', source, vals, [], now_ms, zone, expected=jv(r)):
            got += 1
            if got >= EXTRA_PER_FUNCTION:
                break
    assert got >= 5, (name, got)


# ---- extra compile errors -----------------------------------------------------------------------------------


def compile_extras():
    def A(s, code, a, b, **kw):
        add_case('compile_error', 'hand', s, {}, [], 0, 'UTC', error={'code': code, 'start': a, 'end': b}, **kw)
    for v in (98, 0, -1, 99, 1000000):
        A('1 + 1', 'E_FORMULA_VERSION', 0, 0, version=v)
    A('', 'E_FORMULA_VERSION', 0, 0, version=98)
    A('1 +', 'E_FORMULA_VERSION', 0, 0, version=3)
    A('nosuchfunction(', 'E_FORMULA_VERSION', 0, 0, version=7)

    def at(src, code, needle, nth=0):
        """The span is the needle's place in the source (offsets in scalars): the span rule of the header
        names what the needle is (the function name, the whole call, the argument, the token)."""
        i = -1
        for _ in range(nth + 1):
            i = src.index(needle, i + 1)
        A(src, code, i, i + len(needle))
    # E_FORMULA_FUNCTION: the function name (names are lowercase and case-sensitive)
    for src, name in [('foo(1) + bar(2)', 'foo'), ('Sum(1)', 'Sum'), ('sum_(1)', 'sum_'), ('if(foo(), 1, 2)', 'foo'), ('sin2(1)', 'sin2'),
                      ('1 + exp2(3)', 'exp2'), ('SUM(1, 2)', 'SUM'), ('abs(nope(1))', 'nope'), ('"é" + zzz(2)', 'zzz'), ('x(1)', 'x')]:
        at(src, 'E_FORMULA_FUNCTION', name)
    # E_FORMULA_ARITY: the whole call (for too many arguments, the call up to its closing parenthesis)
    for src, call in [('sum()', 'sum()'), ('abs()', 'abs()'), ('abs(1, 2)', 'abs(1, 2)'), ('1 + if(true, 1, 2, 3)', 'if(true, 1, 2, 3)'),
                      ('mid("a")', 'mid("a")'), ('power(1, 2, 3)', 'power(1, 2, 3)'), ('abs(abs())', 'abs()'), ('not()', 'not()'),
                      ('pi(1)', 'pi(1)'), ('iserror()', 'iserror()'), ('choose(1)', 'choose(1)'), ('left()', 'left()'),
                      ('len("a", "b")', 'len("a", "b")'), ('if(1 > 0, "a") + now(2)', 'now(2)'), ('round(1, 2, 3)', 'round(1, 2, 3)')]:
        at(src, 'E_FORMULA_ARITY', call)
    # E_FORMULA_RANGE: the range(...) call, or the argument that cannot be a range
    for src, part in [('abs(range(ref("a"), ref("b")))', 'range(ref("a"), ref("b"))'), ('1 + range(ref("a"), ref("b"))', 'range(ref("a"), ref("b"))'),
                      ('len(range(ref("a"), ref("b")))', 'range(ref("a"), ref("b"))'), ('and(range(ref("a"), ref("b")), true)', 'range(ref("a"), ref("b"))'),
                      ('if(range(ref("a"), ref("b")), 1, 2)', 'range(ref("a"), ref("b"))'), ('sum(range(ref("a"), 1))', 'range(ref("a"), 1)'),
                      ('sum(range())', 'range()'), ('sum(range(ref("a"), ref("b"), ref("c")))', 'range(ref("a"), ref("b"), ref("c"))'),
                      ('round(range(ref("a"), ref("b")), 2)', 'range(ref("a"), ref("b"))'), ('not range(ref("a"), ref("b"))', 'range(ref("a"), ref("b"))')]:
        at(src, 'E_FORMULA_RANGE', part)
    # E_FORMULA_TYPE: an operand or argument whose kind is known and can never be valid
    for src, part in [('"a" + 1', '"a" + 1'), ('1 + true', '1 + true'), ('"a" * "b"', '"a" * "b"'), ('true - 1', 'true - 1'), ('"a" < 1', '"a" < 1'),
                      ('true == "x"', 'true == "x"'), ('1 // "a"', '1 // "a"'), ('-true', '-true'), ('not "a"', 'not "a"'), ('true and 1', '1'),
                      ('false or "a"', '"a"'), ('abs("x")', '"x"'), ('len(5)', '5'), ('upper(true)', 'true'), ('round(1, "a")', '"a"'),
                      ('if(1, 2, 3)', '1'), ('1 + len("a") + "b"', '1 + len("a") + "b"'), ('left("a", true)', 'true')]:
        at(src, 'E_FORMULA_TYPE', part)
    # E_FORMULA_SYNTAX: the offending token or character
    for src, part, *nth in [('1 +* 2', '*'), ('(1))', ')', 1), ('"a" "b"', '"b"'), ('sum(1,)', ')'), ('if(,1)', ','), ('ref("a"', '('), ('"a\\u{110000}"', '\\u{110000}'),
                      ('"a\\u{}"', '\\u{}'), ('1e+', '1e+'), ('1 + + 2', '+', 1), ('a b', 'a'), ('1 ? 2', '?'), ('true()()', '(', 1)]:
        at(src, 'E_FORMULA_SYNTAX', part, *nth)
    # E_FORMULA_LIMIT: a number literal that does not fit
    for src in ['1e-6200', '1e99999', '5e6145 + 1', '0.' + '0' * 6300 + '5']:
        at(src, 'E_FORMULA_LIMIT', src.split(' ')[0])


def hand_cases():
    """Cases for boundaries that the random audit found (see the README): the order in which SUM meets its
    errors, SUM of money that is not on the minor unit, and a time of day of a number beyond 1e200."""
    def put(node, values, pool):
        uses = []
        source = render(node, random.Random(0), uses)
        order = []
        for u in uses:
            if u not in order:
                order.append(u)
        env = dict(values={k: parse(v) for k, v in values.items()}, pool={k: [[parse(c) for c in row] for row in rows] for k, rows in pool.items()},
                   now_ms=0, zone='UTC')
        r = ev(node, env)
        name = node[1] if node[0] == 'call' else 'sum'
        add_case(f'function:{name}', 'hand', source, {k: value_json(v) for k, v in values.items() if f'ref("{k}")' in source},
                 [[[value_json(c) for c in row] for row in pool[u]] for u in order], 0, 'UTC', expected=jv(r))
    X0, X1, R0 = ('ref', 'x0'), ('ref', 'x1'), ('range', 0)
    S = lambda *a: ('call', 'sum', list(a))
    mixed = {0: [['n:1', 'm:1:USD']]}
    put(S(R0, X0), {'x0': 'er:R_FORMULA_NA'}, mixed)
    put(S(X0, R0), {'x0': 'er:R_FORMULA_NA'}, mixed)
    put(S(X0, R0), {'x0': 'n:5'}, {0: [['er:R_DIV_ZERO', 'er:R_FORMULA_NA']]})
    put(S(R0, X0), {'x0': 'er:R_FORMULA_NA'}, {0: [['er:R_DIV_ZERO', 'n:1']]})
    put(S(X0, X1), {'x0': 'm:17.581:USD', 'x1': 'm:0.001:USD'}, {})
    put(S(X0), {'x0': 'm:10.005:USD'}, {})
    put(S(X0, R0), {'x0': 'm:1.0049:EUR'}, {0: [['m:2.0051:EUR', 'e']]})
    put(S(X0, X1), {'x0': 'm:1:USD', 'x1': 'n:1'}, {})
    put(S(X0, X1), {'x0': 'er:R_FORMULA_NA', 'x1': 'er:R_DIV_ZERO'}, {})
    for t in ['1.234567890123456789012345678901234e50', '1.234567890123456789012345678901234e234', '1.234567890123456789012345678901234e300',
              '1.234567890123456789012345678901237e700', '9.87654321098765432109876543210987e1000', '1e201']:
        for f in ['hour', 'minute', 'second']:
            for sign in ['', '-']:
                put(('call', f, [X0]), {'x0': f'n:{sign}{t}'}, {})


# ---- random expressions ---------------------------------------------------------------------------------------

RANDOM_FNS = list(NAMES)
HEAVY_SHAPE = {n for n in NAMES if FNS[n]['params'] in ('RaR', 'RAR')} | {'vlookup', 'hlookup', 'match', 'index'}
TEXT_POOL = ['', 'a', 'abc', 'hello world', 'Hello', 'x y', '42', '1/2', '2024-03-05', '5/21/2006', '3:00', '  pad  ', 'é', '😀a', 'b', 'ABC',
             '50%', "it's", '3.5', 'a,b']
CODES = ['USD', 'EUR', 'JPY', 'BHD', 'GBP']
ERRS = ['R_FORMULA_NA', 'R_DIV_ZERO', 'R_FORMULA_TYPE', 'R_FORMULA_NUM', 'R_FORMULA_REF', 'R_FORMULA_CURRENCY', 'R_DECIMAL_OVERFLOW']
ZONES = ['UTC', 'America/New_York', 'Asia/Kolkata', 'Europe/Paris', 'Pacific/Auckland']


def rnum(rng):
    r = rng.random()
    if r < 0.55:
        return DEC(rng.randint(-30, 300))
    if r < 0.96:
        return DEC(rng.randint(-5000, 50000)).scaleb(-rng.randint(1, 3))
    if r < 0.98:
        return DEC(rng.randint(1, 99)).scaleb(rng.randint(10, 30))
    return DEC(0)


def rmoney(rng):
    code = rng.choice(CODES + ['USD', 'USD'])
    return ('m', DEC(rng.randint(-20000, 200000)).scaleb(-rng.randint(0, 3)), code)


def rvalue(rng, hint):
    kind = {'n': 'n', 'N': 'n', 't': 't', 'T': 't', 'b': 'b', 'B': 'b'}.get(hint, 'any')
    if kind == 'any' or rng.random() >= 0.88:
        kind = rng.choice(['n', 'n', 'n', 't', 'b', 'd', 'm', 'm', 'e', 'er'])
    if kind == 'n':
        return ('n', rnum(rng))
    if kind == 't':
        return ('t', rng.choice(TEXT_POOL))
    if kind == 'b':
        return ('b', rng.random() < 0.5)
    if kind == 'd':
        return ('d', DEC(rng.randint(-800, 30000)))
    if kind == 'm':
        return rmoney(rng)
    if kind == 'e':
        return ('e',)
    return ('er', rng.choice(ERRS))


def lit_text(s):
    return '"' + s.replace('\\', '\\\\').replace('"', '\\"') + '"'


class Gen:
    """Builds a typed expression tree. A node's static kind is n, t, b or u (unknown, as a ref is), and
    an operand is always of the kind its position wants or unknown, so a generated formula has no
    compile error: every error in a result is a run-time one."""

    def __init__(self, rng):
        self.rng = rng
        self.values = {}
        self.pool = {}

    def new_ref(self, hint):
        key = f'k{len(self.values)}'
        if hint == 'n' and self.rng.random() < 0.12:
            self.values[key] = rmoney(self.rng)
        else:
            self.values[key] = None if self.rng.random() < 0.02 else rvalue(self.rng, hint)
        return ('ref', key)

    def reuse_or_new_ref(self, hint):
        if self.values and self.rng.random() < 0.25:
            return ('ref', self.rng.choice(sorted(self.values)))
        return self.new_ref(hint)

    def new_range(self):
        slot = self.rng.randrange(3)
        if slot not in self.pool:
            rows, cols = self.rng.randint(1, 4), self.rng.randint(1, 3)
            self.pool[slot] = [[rvalue(self.rng, self.rng.choice(['n', 'n', 'n', 'any'])) for _ in range(cols)] for _ in range(rows)]
        return ('range', slot)

    def literal(self, kind):
        r = self.rng
        if kind == 'n':
            if r.random() < 0.2:
                s = r.choice(['1e3', '2.50', '1_000', '0.5', '7', '100', '3.14159', '2E2', '0', '12', '365', '24', '1'])
            else:
                s = str(r.randint(0, 400)) if r.random() < 0.6 else f'{r.randint(0, 99)}.{r.randint(0, 99):02d}'
            return ('lit', ('n', DEC(s.replace('_', ''))), 'n', s)
        if kind == 't':
            t = r.choice(TEXT_POOL)
            return ('lit', ('t', t), 't', lit_text(t))
        b = r.random() < 0.5
        return ('lit', ('b', b), 'b', 'true' if b else 'false')

    def operand(self, want, depth):
        r = self.rng.random()
        if depth <= 0 or r < 0.3:
            if r < 0.15:
                return self.literal(want)
            return self.reuse_or_new_ref(want)
        return self.expr(want, depth - 1)

    def expr(self, want, depth):
        r = self.rng
        p = r.random()
        if want == 'n':
            if p < 0.40:
                return ('bin', r.choice(['+', '-', '*', '/', '//', '%', '+', '-', '*']), self.operand('n', depth), self.operand('n', depth))
            if p < 0.48:
                return ('un', '-', self.operand('n', depth))
        elif want == 't':
            if p < 0.25:
                return ('bin', '+', self.operand('t', depth), self.operand('t', depth))
        elif want == 'b':
            if p < 0.30:
                k = r.choice(['n', 'n', 't', 'b'])
                return ('bin', r.choice(['==', '!=', '<', '<=', '>', '>=']), self.operand(k, depth), self.operand(k, depth))
            if p < 0.42:
                return ('bin', r.choice(['and', 'or']), self.operand('b', depth), self.operand('b', depth))
            if p < 0.48:
                return ('un', 'not', self.operand('b', depth))
        return self.call(want, depth)

    def call(self, want, depth):
        r = self.rng
        cands = [n for n in RANDOM_FNS + ['power'] if want == 'u' or FNS[n]['result'] in (want, 'a')]
        name = r.choice(cands)
        if name in HEAVY_SHAPE and r.random() < 0.7:
            name = r.choice(cands)  # database and lookup calls need ranges of the right shape: fewer of them
        info = FNS[name]
        if name == 'if':
            # the compiler reads the kind of if(c) (a bool) and of the branches, so the branches are of the wanted kind
            k = want if want in 'ntb' else r.choice(['n', 't', 'b'])
            c = self.operand('b', depth - 1)
            if k == 'b' and r.random() < 0.4:
                return ('call', name, [c] if r.random() < 0.5 else [c, self.operand('b', depth - 1)])
            return ('call', name, [c, self.operand(k, depth - 1), self.operand(k, depth - 1)])
        if name == 'choose':
            k = want if want in 'ntb' else r.choice(['n', 't', 'b'])
            n = r.randint(1, 3)
            idx = self.literal_int(r.randint(1, n)) if r.random() < 0.7 else self.operand('n', depth - 1)
            return ('call', name, [idx] + [self.operand(k, depth - 1) for _ in range(n)])
        if name == 'power':
            return ('call', name, [self.operand('n', depth - 1), self.literal_int(r.randint(0, 4))])
        lo, hi = info['min'], info['max']
        arity = r.randint(lo, lo + 2 if hi < 0 else min(hi, lo + 2))
        letters = [info['params'][min(i, len(info['params']) - 1)] for i in range(arity)]
        return ('call', name, [self.arg(L, depth) for L in letters])

    def literal_int(self, n):
        return ('lit', ('n', DEC(n)), 'n', str(n))

    def arg(self, L, depth):
        r = self.rng
        if L == 'R' or (L.isupper() and r.random() < 0.45):
            return self.new_range()
        kind = {'n': 'n', 'N': 'n', 't': 't', 'T': 't', 'b': 'b', 'B': 'b'}.get(L, 'u')
        if kind == 'u':
            kind = r.choice(['n', 'n', 't', 'u', 'b'])
            if kind == 'u':
                return self.reuse_or_new_ref('any')
        return self.operand(kind, depth - 1)


PREC = {'or': 1, 'and': 2, '==': 3, '!=': 3, '<': 3, '<=': 3, '>': 3, '>=': 3, '+': 4, '-': 4, '*': 5, '/': 5, '//': 5, '%': 5}


def render(node, rng, uses, parent=0, right=False):
    t = node[0]
    if t == 'lit':
        return node[3]
    if t == 'ref':
        return f'ref("{node[1]}")'
    if t == 'range':
        uses.append(node[1])
        return f'range(ref("p{node[1]}"), ref("q{node[1]}"))'
    if t == 'un':
        inner = render(node[2], rng, uses, 99)
        if node[1] == '-':
            return '-' + ('(' + inner + ')' if inner.startswith('-') else inner)
        return 'not ' + inner if rng.random() < 0.5 else 'not(' + inner + ')'
    if t == 'bin':
        op = node[1]
        p = PREC[op]
        s = f'{render(node[2], rng, uses, p, False)} {op} {render(node[3], rng, uses, p, True)}'
        if p < parent or (p == parent and (right or p == 3)) or parent == 99 or (parent and rng.random() < 0.15):
            s = f'({s})'
        return s
    return f'{node[1]}({", ".join(render(a, rng, uses, 0) for a in node[2])})'


def random_cases():
    rng = random.Random(SEED + 1)
    made = 0
    while made < RANDOM_CASES:
        g = Gen(rng)
        top = rng.choice(['n', 'n', 'n', 't', 'b', 'u'])
        depth = rng.randint(1, 4)
        root = g.expr(top, depth) if top != 'u' else g.call('u', depth)
        if root[0] == 'lit':
            continue
        uses = []
        source = render(root, rng, uses)
        order = []
        for s in uses:
            if s not in order:
                order.append(s)  # the k-th distinct range of the source is the k-th block
        values = {k: v for k, v in g.values.items() if v is not None}
        timed = 'now()' in source or 'today()' in source
        now_ms = rng.randint(0, 2000000000000) if timed else 0
        zone = rng.choice(ZONES) if timed else 'UTC'
        env = dict(values=values, pool=g.pool, now_ms=now_ms, zone=zone)
        try:
            r = ev(root, env)
        except Exception:
            continue
        if r is None or r[0] not in ('n', 't', 'b', 'd', 'm', 'e', 'er') or (r[0] == 't' and len(r[1]) > 4000):
            continue
        vj = {k: jv(v) for k, v in sorted(values.items()) if f'ref("{k}")' in source}
        bl = [jblock(g.pool[s]) for s in order]
        if add_case('random', 'random', source, vj, bl, now_ms, zone, expected=jv(r)):
            made += 1


def main():
    global OUT
    if OUT_DIR is not None:
        OUT = OUT_DIR
        OUT.mkdir(parents=True, exist_ok=True)
    tables()
    extras()
    compile_extras()
    hand_cases()
    random_cases()
    with open(OUT / 'cases.jsonl', 'w', newline='\n') as f:
        for c in CASES:
            f.write(json.dumps(c, ensure_ascii=True, separators=(',', ':')) + '\n')
    with open(OUT / 'functions.txt', 'w', newline='\n') as f:
        f.write('\n'.join(NAMES) + '\n')
    print(f'cases {len(CASES)}', file=sys.stderr)
    for g in sorted(COUNTS):
        if not g.startswith('function:'):
            print(f'  {g}: {COUNTS[g]}', file=sys.stderr)
    fc = {n: COUNTS.get(f'function:{n}', 0) for n in NAMES}
    print('  function cases:', sum(fc.values()), 'fewest:', min(fc.values()), min(fc, key=fc.get), file=sys.stderr)


main()
