#!/usr/bin/env python3
"""Writes the expected values of the std:formula function tables (fn_math.tsv, fn_info.tsv,
fn_text.tsv, fn_date.tsv, fn_stats.tsv, fn_finance.tsv, fn_lookup.tsv, fn_spec.tsv) from an
independent Python model of the rules in the header of language/stdlib/formula.gu ("The function set"):
Python's decimal module at the section 3 context (Context(prec=34, rounding=ROUND_HALF_EVEN,
Emin=-6143, Emax=6144)) for every exact function, and Python's math module for the Float64-computed
ones, through the same conversion path as the Guion code (Decimal -> float -> math -> repr -> Decimal).
The specification is OpenFormula 1.4 (OASIS Standard 2025-10-06, Errata 01); the section of each
function is cited in the header of formula.gu and in fn_spec.tsv. Run: python3 -I gen_functions.py
(from this directory). A case line is
    source TAB values TAB blocks TAB expected [TAB now_ms|zone [TAB citation]]
with the value notation of gen_cases.py.
"""
import math
import random
import re
import sys
import unicodedata
from decimal import (Decimal, Context, ROUND_HALF_EVEN, ROUND_HALF_UP, ROUND_FLOOR, ROUND_CEILING,
                     ROUND_DOWN, DivisionByZero, InvalidOperation, Overflow)
from datetime import date as pydate, datetime, timezone
from zoneinfo import ZoneInfo

CTX = Context(prec=34, rounding=ROUND_HALF_EVEN, Emin=-6143, Emax=6144)
BIG = Context(prec=2000, rounding=ROUND_HALF_EVEN, Emin=-999999, Emax=999999)
BIGP = Context(prec=60000, rounding=ROUND_HALF_EVEN, Emin=-999999, Emax=999999)

import decimal
decimal.setcontext(CTX)  # every implicit operation (unary minus, abs, plus) uses the section 3 context

src = open('../../../../../language/stdlib/currency_data.gu').read()
MINOR = {m.group(1): int(m.group(2)) for m in re.finditer(r'"([A-Z]{3})":\s*return Some\((\d+)\)', src)}
assert len(MINOR) == 165, len(MINOR)

PI = Decimal('3.141592653589793238462643383279503')
EPOCH = pydate(1970, 1, 1).toordinal()


class Block:
    def __init__(self, rows):
        self.rows = rows  # rows of value specs


def fmt(d):
    d = d.normalize(BIG) if d != 0 else Decimal(0)
    if d == 0:
        return '0'
    sign, digits, exp = d.as_tuple()
    ds = ''.join(map(str, digits))
    s = '-' if sign else ''
    if -40 <= exp <= 40:
        if exp >= 0:
            return s + ds + '0' * exp
        if len(ds) > -exp:
            return s + ds[:exp] + '.' + ds[exp:]
        return s + '0.' + '0' * (-exp - len(ds)) + ds
    adj = exp + len(ds) - 1
    body = ds[0] + ('.' + ds[1:] if len(ds) > 1 else '')
    return f"{s}{body}e{'+' if adj >= 0 else '-'}{abs(adj)}"


def parse(spec):
    k, _, rest = spec.partition(':')
    if spec == 'e':
        return ('e',)
    if k == 'n':
        return ('n', Decimal(rest))
    if k == 't':
        return ('t', rest)
    if k == 'b':
        return ('b', rest == 'true')
    if k == 'd':
        return ('d', Decimal(rest))
    if k == 'm':
        amt, _, code = rest.partition(':')
        return ('m', Decimal(amt), code)
    if k == 'er':
        return ('er', rest)
    raise ValueError(spec)


def show(v):
    k = v[0]
    if k == 'e':
        return 'e'
    if k == 'n':
        return 'n:' + fmt(v[1])
    if k == 't':
        return 't:' + v[1]
    if k == 'b':
        return 'b:' + ('true' if v[1] else 'false')
    if k == 'd':
        return 'd:' + fmt(v[1])
    if k == 'm':
        return 'm:' + fmt(v[1]) + ':' + v[2]
    if k == 'er':
        return 'er:' + v[1]


def err(c):
    return ('er', c)


def N(d):
    return ('n', d)


def I(i):
    return ('n', Decimal(i))


TYPE = err('R_FORMULA_TYPE')
NUM = err('R_FORMULA_NUM')
NA = err('R_FORMULA_NA')
CURR = err('R_FORMULA_CURRENCY')
DIVZ = err('R_DIV_ZERO')
OVF = err('R_DECIMAL_OVERFLOW')


class Fail(Exception):
    """An error value as an exception, to leave a computation early."""

    def __init__(self, v):
        self.v = v


def ck(f):
    """Runs a Decimal computation; an overflow or division by zero is the error value."""
    try:
        return f()
    except Overflow:
        raise Fail(OVF)
    except DivisionByZero:
        raise Fail(DIVZ)
    except InvalidOperation:
        raise Fail(DIVZ)


def add(a, b):
    return ck(lambda: CTX.add(a, b))


def sub(a, b):
    return ck(lambda: CTX.subtract(a, b))


def mul(a, b):
    return ck(lambda: CTX.multiply(a, b))


def div(a, b):
    if b == 0:
        raise Fail(DIVZ)
    return ck(lambda: CTX.divide(a, b))


def rem_floor(a, b):
    if b == 0:
        raise Fail(DIVZ)
    q = BIG.divide_int(a, b)
    r = BIG.subtract(a, BIG.multiply(q, b))
    if r != 0 and (r < 0) != (b < 0):
        q = BIG.subtract(q, 1)
        r = BIG.add(r, b)
    if len(q.as_tuple().digits) > 34 and q != 0:
        raise Fail(OVF)
    return CTX.plus(r)


def pw(x, n):
    """x to the integer power n, one rounding (a negative power is the reciprocal of the exact one)."""
    if x == 0:
        if n > 0:
            return Decimal(0)
        raise Fail(DIVZ)
    if n == 0:
        return Decimal(1)
    if n > 0:
        return ck(lambda: CTX.plus(BIGP.power(x, n)))
    return ck(lambda: CTX.divide(1, BIGP.power(x, -n)))


def isint(d):
    return d == d.to_integral_value()


def floor_int(d):
    return int(d.to_integral_value(rounding=ROUND_FLOOR))


def quant(d, places, rounding):
    if d == 0:
        return Decimal(0)
    return d.quantize(Decimal(1).scaleb(-places), rounding=rounding, context=BIG)


def from_float(x):
    if math.isinf(x) or math.isnan(x):
        raise Fail(NUM)
    return Decimal(repr(x))


def to_float(d):
    x = float(d)
    if math.isinf(x):
        return None
    return x


def numarg(v):
    if v[0] == 'n':
        return v[1]
    if v[0] == 'e':
        return Decimal(0)
    raise Fail(TYPE)


def textarg(v):
    if v[0] == 't':
        return v[1]
    if v[0] == 'e':
        return ''
    raise Fail(TYPE)


def intarg(v):
    return floor_int(numarg(v))


def money_round(d, code):
    q = Decimal(1).scaleb(-MINOR[code])
    return ('m', d.quantize(q, rounding=ROUND_HALF_EVEN, context=BIG), code)


def minor_ok(code):
    return code in MINOR


# ---- sequences --------------------------------------------------------------------------------------

def seq(args, mixed=False):
    """(err, items, mode, code, money_n): the numbers of the arguments (a Block is a range)."""
    groups = []
    for a in args:
        if isinstance(a, Block):
            groups.append((True, [c for row in a.rows for c in row]))
        else:
            groups.append((False, [a]))
    return seq_groups(groups, mixed)


def seq_groups(groups, mixed=False):
    items, has_num, has_money, code, money_n = [], False, False, '', 0
    for in_range, cells in groups:
        for x in cells:
            k = x[0]
            if k == 'n':
                if has_money and not mixed:
                    return (TYPE, [], 0, '', 0)
                has_num = True
                items.append(x[1])
            elif k == 'm':
                if has_num and not mixed:
                    return (TYPE, [], 0, '', 0)
                if not minor_ok(x[2]):
                    return (CURR, [], 0, '', 0)
                if has_money and code != x[2]:
                    return (CURR, [], 0, '', 0)
                has_money, code = True, x[2]
                money_n += 1
                items.append(x[1])
            elif k == 'er':
                return (x, [], 0, '', 0)
            elif not in_range and k != 'e':
                return (TYPE, [], 0, '', 0)
    mode = 2 if has_money else (1 if has_num else 0)
    return (None, items, mode, code, money_n)


def out(d, s):
    """A computed Decimal as the sequence's kind: money rounded to the minor units, or a number."""
    if s[2] == 2:
        return money_round(d, s[3])
    return N(d)


def sum_items(items):
    acc = Decimal(0)
    for x in items:
        acc = add(acc, x)
    return acc


def variance(items, sample):
    n = len(items)
    mean = div(sum_items(items), Decimal(n))
    acc = Decimal(0)
    for x in items:
        d = sub(x, mean)
        acc = add(acc, mul(d, d))
    return div(acc, Decimal(n - 1 if sample else n))


def fsqrt(d):
    if d == 0:
        return Decimal(0)
    x = to_float(d)
    if x is None:
        raise Fail(NUM)
    return from_float(math.sqrt(x))


def reduce_seq(op, s):
    if s[0] is not None:
        return s[0]
    items, n = s[1], len(s[1])
    if op in ('max', 'min'):
        if n == 0:
            return N(Decimal(0))
        best = items[0]
        for x in items:
            if (op == 'max' and x > best) or (op == 'min' and x < best):
                best = x
        return out(best, s)
    if op == 'product':
        if s[4] > 1:
            return TYPE
        if n == 0:
            return N(Decimal(0))
        acc = Decimal(1)
        for x in items:
            acc = mul(acc, x)
        return out(acc, s)
    if op == 'sum':
        return out(sum_items(items), s)
    if op == 'average':
        if n == 0:
            return DIVZ
        return out(div(sum_items(items), Decimal(n)), s)
    sample = op in ('stdev', 'var')
    if (sample and n < 2) or n < 1:
        return DIVZ
    if op in ('var', 'varp') and s[2] == 2:
        return TYPE
    v = variance(items, sample)
    if op in ('var', 'varp'):
        return N(v)
    return out(fsqrt(v), s)


# ---- criteria ---------------------------------------------------------------------------------------

def crit(c):
    """(op, kind, operand) for a criterion value."""
    k = c[0]
    if k == 'n':
        return ('=', 'number', c[1])
    if k == 'd':
        return ('=', 'date', c[1])
    if k == 'm':
        return ('=', 'money', (c[1], c[2]))
    if k == 'b':
        return ('=', 'bool', c[1])
    if k != 't':
        return ('=', 'number', Decimal(0))
    s = c[1]
    op = '='
    for p in ('<=', '>=', '<>', '<', '>', '='):
        if s.startswith(p):
            op, s2 = p, s[len(p):]
            prefixed = True
            break
    else:
        s2, prefixed = s, False
    if prefixed and s2 == '':
        if op == '=':
            return ('=', 'blank', None)
        if op == '<>':
            return ('<>', 'nonblank', None)
    if re.fullmatch(r'[+-]?(\d+\.?\d*|\.\d+)([eE][+-]?\d+)?', s2):
        return (op, 'number', Decimal(s2))
    return (op, 'text', s2)


def cmp_(a, b):
    return (a > b) - (a < b)


def crit_cmp(cr, cell):
    op, kind, operand = cr
    k = cell[0]
    if kind == 'number':
        if k in ('n', 'm'):
            return cmp_(cell[1], operand)
        return 2
    if kind == 'date':
        return cmp_(cell[1], operand) if k == 'd' else 2
    if kind == 'money':
        return cmp_(cell[1], operand[0]) if k == 'm' and cell[2] == operand[1] else 2
    if kind == 'bool':
        if k != 'b':
            return 2
        return 0 if cell[1] == operand else (-1 if operand else 1)
    if kind == 'text':
        return cmp_(cell[1], operand) if k == 't' else 2
    return 2


def crit_match(cr, cell):
    op, kind, _ = cr
    if kind == 'blank':
        return cell[0] == 'e'
    if kind == 'nonblank':
        return cell[0] != 'e'
    c = crit_cmp(cr, cell)
    if op == '=':
        return c == 0
    if op == '<>':
        return c != 0
    if c == 2:
        return False
    return {'<': c < 0, '<=': c <= 0, '>': c > 0, '>=': c >= 0}[op]


# ---- the model of each function ----------------------------------------------------------------------

M = {}
HANDLES = {'iserr', 'isna', 'islogical', 'isnontext', 'isnumber', 'istext', 'count', 'counta'}


def fn(name):
    def deco(f):
        M[name] = f
        return f
    return deco


def fcall(name, args):
    """The model of one call. A scalar error argument is the result (the leftmost) unless the function
    handles errors."""
    if name not in HANDLES:
        for a in args:
            if not isinstance(a, Block) and a[0] == 'er':
                return a
    try:
        return M[name](args)
    except Fail as f:
        return f.v


def float_fn(name, f, domain=None):
    def m(args):
        v = numarg(args[0])
        x = to_float(v)
        if x is None:
            return NUM
        if domain and not domain(x):
            return NUM
        return N(from_float(f(x)))
    M[name] = m


float_fn('acos', math.acos, lambda x: -1.0 <= x <= 1.0)
float_fn('asin', math.asin, lambda x: -1.0 <= x <= 1.0)
float_fn('atan', math.atan)
float_fn('cos', math.cos)
float_fn('sin', math.sin)
float_fn('tan', math.tan)
float_fn('exp', math.exp, lambda x: x <= 709.78)
float_fn('ln', math.log, lambda x: x > 0.0)
float_fn('log10', math.log10, lambda x: x > 0.0)


@fn('abs')
def _abs(a):
    v = a[0]
    if v[0] == 'm':
        return ('m', abs(v[1]), v[2])
    return N(abs(numarg(v)))


@fn('atan2')
def _atan2(a):
    x, y = to_float(numarg(a[0])), to_float(numarg(a[1]))
    if x is None or y is None:
        return NUM
    if x == 0.0 and y == 0.0:
        return NUM
    return N(from_float(math.atan2(y, x)))


@fn('log')
def _log(a):
    x = to_float(numarg(a[0]))
    if x is None or x <= 0.0:
        return NUM
    if len(a) == 1:
        return N(from_float(math.log10(x)))
    b = to_float(numarg(a[1]))
    if b is None or b <= 0.0 or b == 1.0:
        return NUM
    return N(from_float(math.log(x) / math.log(b)))


@fn('degrees')
def _degrees(a):
    return N(div(mul(numarg(a[0]), Decimal(180)), PI))


@fn('radians')
def _radians(a):
    return N(div(mul(numarg(a[0]), PI), Decimal(180)))


def parity(x, want_odd):
    n = int(abs(x).to_integral_value(rounding=ROUND_CEILING))
    if (n % 2 == 1) != want_odd:
        n += 1
    if x < 0:
        n = -n
    return N(ck(lambda: CTX.plus(Decimal(n))))


M['even'] = lambda a: parity(numarg(a[0]), False)
M['odd'] = lambda a: parity(numarg(a[0]), True)


@fn('fact')
def _fact(a):
    n = intarg(a[0])
    if n < 0:
        return NUM
    if n > 4000:
        return OVF
    return N(ck(lambda: CTX.plus(Decimal(math.factorial(n)))))


def rounding_fn(name, mode, default_digits=True):
    def m(a):
        v = a[0]
        p = 0
        if len(a) > 1:
            p = intarg(a[1])
        if mode is None:
            if v[0] == 'm':
                return ('m', quant(v[1], 0, ROUND_FLOOR), v[2])
            return N(quant(numarg(v), 0, ROUND_FLOOR))
        if v[0] == 'm':
            return ('m', quant(v[1], p, mode), v[2])
        return N(quant(numarg(v), p, mode))
    M[name] = m


rounding_fn('round', ROUND_HALF_UP)
rounding_fn('trunc', ROUND_DOWN)
rounding_fn('int', None)


@fn('mod')
def _mod(a):
    return N(rem_floor(numarg(a[0]), numarg(a[1])))


M['pi'] = lambda a: N(PI)


@fn('product')
def _product(a):
    return reduce_seq('product', seq(a, mixed=True))


@fn('sqrt')
def _sqrt(a):
    d = numarg(a[0])
    if d < 0:
        return NUM
    try:
        return N(fsqrt(d))
    except Fail:
        return NUM


# info
M['iserr'] = lambda a: ('b', a[0][0] == 'er' and a[0][1] != 'R_FORMULA_NA')
M['isna'] = lambda a: ('b', a[0][0] == 'er' and a[0][1] == 'R_FORMULA_NA')
M['islogical'] = lambda a: ('b', a[0][0] == 'b')
M['isnontext'] = lambda a: ('b', a[0][0] != 't')
M['isnumber'] = lambda a: ('b', a[0][0] in ('n', 'd', 'm'))
M['istext'] = lambda a: ('b', a[0][0] == 't')
M['na'] = lambda a: NA
M['t'] = lambda a: a[0] if a[0][0] == 't' else ('t', '')


@fn('n')
def _n(a):
    v = a[0]
    if v[0] in ('n', 'd', 'm'):
        return N(v[1])
    if v[0] == 'b':
        return I(1 if v[1] else 0)
    return I(0)


def civil_days(y, m, d):
    """Days since 1970-01-01 of a proleptic Gregorian date (any year), by the era arithmetic."""
    y -= m <= 2
    era = y // 400
    yoe = y - era * 400
    doy = (153 * (m + (-3 if m > 2 else 9)) + 2) // 5 + d - 1
    doe = yoe * 365 + yoe // 4 - yoe // 100 + doy
    return era * 146097 + doe - 719468


MONTHS = ['january', 'february', 'march', 'april', 'may', 'june', 'july', 'august', 'september', 'october',
          'november', 'december']


def month_of(name):
    k = name.lower()
    for i, full in enumerate(MONTHS):
        if k == full or (len(k) == 3 and full.startswith(k)):
            return i + 1
    return 0


def valid_date(y, m, mo_d):
    if not (1 <= m <= 12) or mo_d < 1:
        return None
    dim = civil_days(y + (m == 12), m % 12 + 1, 1) - civil_days(y, m, 1)
    return civil_days(y, m, mo_d) if mo_d <= dim else None


TIME_RE = r'(\d{1,2}):(\d{1,2})(?::(\d{1,2})(\.\d+)?)?'


def parse_time(s):
    m = re.fullmatch(TIME_RE, s)
    if not m:
        return None
    h, mi = int(m.group(1)), int(m.group(2))
    sec = Decimal(0)
    if m.group(3) is not None:
        if int(m.group(3)) > 59:
            return None
        sec = Decimal(m.group(3) + (m.group(4) or ''))
    if h > 23 or mi > 59:
        return None
    return div(add(Decimal(h * 3600 + mi * 60), sec), Decimal(86400))


def value_of(s):
    s = s.strip(' \t\r\n')
    if s == '':
        return None
    # a number, section 6.13.34's en_US expression, at least one digit
    m = re.fullmatch(r'([+-]?)\$?((?:[0-9]+(?:,[0-9]{3})*)?)((?:\.[0-9]+)?)(?:([eE][+-]?[0-9]+)|(%))?', s)
    if m and (m.group(2) or m.group(3)):
        body = (m.group(2).replace(',', '') or '0') + m.group(3)
        d = Decimal(m.group(1) + body + (m.group(4) or ''))
        d = CTX.plus(d)
        if m.group(5):
            d = div(d, Decimal(100))
        return d
    m = re.fullmatch(r'([+-]?)([0-9]+) ([0-9]+)/([1-9][0-9]?)', s)
    if m:
        total = add(Decimal(m.group(2)), div(Decimal(m.group(3)), Decimal(m.group(4))))
        return -total if m.group(1) == '-' else total
    t = parse_time(s)
    if t is not None:
        return t
    m = re.fullmatch(r'(\d{4})-(\d{2})-(\d{2})(?:[ T](.+))?', s)
    if m:
        days = valid_date(int(m.group(1)), int(m.group(2)), int(m.group(3)))
        if days is None:
            return None
        if m.group(4) is None:
            return Decimal(days)
        t = parse_time(m.group(4))
        return None if t is None else add(Decimal(days), t)
    m = re.fullmatch(r'(\d{1,2})/(\d{1,2})/(\d{4}|\d{2})', s)
    if m:
        y = int(m.group(3))
        if len(m.group(3)) == 2:
            y += 2000 if y < 30 else 1900
        days = valid_date(y, int(m.group(1)), int(m.group(2)))
        return None if days is None else Decimal(days)
    m = re.fullmatch(r'(\d{1,2})-(\d{1,2})-(\d{4})', s)
    if m:
        days = valid_date(int(m.group(3)), int(m.group(1)), int(m.group(2)))
        return None if days is None else Decimal(days)
    parts = [p for p in s.split(' ') if p]
    if len(parts) == 3:
        if parts[0][0].isdigit():
            day_s, mon, year_s = parts[0], month_of(parts[1]), parts[2]
        else:
            day_s, mon, year_s = parts[1].rstrip(',') if parts[1].endswith(',') else parts[1], month_of(parts[0]), parts[2]
        if mon and re.fullmatch(r'\d{1,2}', day_s) and re.fullmatch(r'\d{4}', year_s):
            days = valid_date(int(year_s), mon, int(day_s))
            return None if days is None else Decimal(days)
    return None


@fn('value')
def _value(a):
    v = a[0]
    if v[0] != 't':
        return TYPE
    d = value_of(v[1])
    return TYPE if d is None else N(d)


# text
M['exact'] = lambda a: ('b', textarg(a[0]) == textarg(a[1]))
M['len'] = lambda a: I(len(textarg(a[0])))
M['lower'] = lambda a: ('t', textarg(a[0]).lower())
M['upper'] = lambda a: ('t', textarg(a[0]).upper())


@fn('find')
def _find(a):
    t, u = textarg(a[0]), textarg(a[1])
    start = intarg(a[2]) if len(a) > 2 else 1
    if start < 1:
        return NUM
    if start - 1 > len(u):
        return NA
    p = u.find(t, start - 1)
    return NA if p < 0 else I(p + 1)


def lr(name):
    def m(a):
        t = textarg(a[0])
        n = intarg(a[1]) if len(a) > 1 else 1
        if n < 0:
            return NUM
        if name == 'left':
            return ('t', t[:n])
        return ('t', t[len(t) - n:] if n < len(t) else t)
    M[name] = m


lr('left')
lr('right')


@fn('mid')
def _mid(a):
    t, start, n = textarg(a[0]), intarg(a[1]), intarg(a[2])
    if start < 1 or n < 0:
        return NUM
    return ('t', t[start - 1:start - 1 + n])


@fn('replace')
def _replace(a):
    t, start, n, new = textarg(a[0]), intarg(a[1]), intarg(a[2]), textarg(a[3])
    if start < 1 or n < 0:
        return NUM
    return ('t', t[:start - 1] + new + t[start - 1 + n:])


@fn('rept')
def _rept(a):
    t, n = textarg(a[0]), intarg(a[1])
    if n < 0:
        return NUM
    if n == 0 or t == '':
        return ('t', '')
    if n > 1048576 or len(t) * n > 1048576:
        return NUM
    return ('t', t * n)


@fn('substitute')
def _substitute(a):
    t, old, new = textarg(a[0]), textarg(a[1]), textarg(a[2])
    which = 0
    if len(a) > 3:
        which = intarg(a[3])
        if which < 1:
            return NUM
    if old == '':
        return ('t', t)
    if which == 0:
        return ('t', t.replace(old, new))
    pos, count = 0, 0
    while True:
        p = t.find(old, pos)
        if p < 0:
            return ('t', t)
        count += 1
        if count == which:
            return ('t', t[:p] + new + t[p + len(old):])
        pos = p + len(old)


@fn('trim')
def _trim(a):
    t = textarg(a[0])
    sp = ' \t\n\r'
    t = t.strip(sp)
    return ('t', re.sub(r'[ \t\n\r]{2,}', ' ', t))


@fn('proper')
def _proper(a):
    t = textarg(a[0])
    outp, prev = [], False
    for c in t:
        if unicodedata.category(c).startswith('L'):
            outp.append(c.lower() if prev else c.upper())
            prev = True
        else:
            outp.append(c)
            prev = False
    return ('t', ''.join(outp))


# dates
def days_arg(v):
    if v[0] in ('d', 'n'):
        d = v[1]
    elif v[0] == 'e':
        d = Decimal(0)
    else:
        raise Fail(TYPE)
    n = floor_int(d)
    if abs(n) > 400000000:
        raise Fail(NUM)
    return n


class Civil:
    def __init__(self, year, month, day):
        self.year, self.month, self.day = year, month, day


def from_days(n):
    z = n + 719468
    era = z // 146097
    doe = z - era * 146097
    yoe = (doe - doe // 1460 + doe // 36524 - doe // 146096) // 365
    y = yoe + era * 400
    doy = doe - (365 * yoe + yoe // 4 - yoe // 100)
    mp = (5 * doy + 2) // 153
    d = doy - (153 * mp + 2) // 5 + 1
    m = mp + (3 if mp < 10 else -9)
    return Civil(y + (m <= 2), m, d)


def weekday_sun0(n):
    return (n + 4) % 7


# the era arithmetic agrees with Python's calendar over its whole range
for _n in range(-719162, 2932897, 997):
    _d = pydate.fromordinal(_n + EPOCH)
    _c = from_days(_n)
    assert (_c.year, _c.month, _c.day) == (_d.year, _d.month, _d.day) and civil_days(_d.year, _d.month, _d.day) == _n
    assert weekday_sun0(_n) == (_d.weekday() + 1) % 7


@fn('date')
def _date(a):
    y, m, d = [int(numarg(x).to_integral_value(rounding=ROUND_DOWN)) for x in a]
    big = 10 ** 10
    if max(abs(y), abs(m), abs(d)) > big:
        return NUM
    months = y * 12 + (m - 1)
    yy, mm = months // 12, months % 12 + 1
    days = civil_days(yy, mm, 1) + d - 1
    if abs(days) > 400000000:
        return NUM
    return ('d', Decimal(days))


M['year'] = lambda a: I(from_days(days_arg(a[0])).year)
M['month'] = lambda a: I(from_days(days_arg(a[0])).month)
M['day'] = lambda a: I(from_days(days_arg(a[0])).day)


@fn('weekday')
def _weekday(a):
    n = days_arg(a[0])
    t = intarg(a[1]) if len(a) > 1 else 1
    sun0 = weekday_sun0(n)
    if t == 1:
        return I(sun0 + 1)
    if t == 2:
        return I((sun0 + 6) % 7 + 1)
    if t == 3:
        return I((sun0 + 6) % 7)
    if 11 <= t <= 17:
        first = (t - 10) % 7
        return I((sun0 - first + 7) % 7 + 1)
    return NUM


def timearg(v):
    if v[0] in ('d', 'n'):
        return v[1]
    if v[0] == 'e':
        return Decimal(0)
    raise Fail(TYPE)


@fn('hour')
def _hour(a):
    t = timearg(a[0])
    whole = t.to_integral_value(rounding=ROUND_FLOOR)
    frac = sub(t, whole)
    return I(floor_int(mul(frac, Decimal(24))))


def secs_of(t):
    return int(quant(mul(t, Decimal(86400)), 0, ROUND_HALF_UP))


M['second'] = lambda a: I(secs_of(timearg(a[0])) % 60)
M['minute'] = lambda a: I((secs_of(timearg(a[0])) % 3600 - secs_of(timearg(a[0])) % 60) // 60)


@fn('time')
def _time(a):
    h, m, s = numarg(a[0]), numarg(a[1]), numarg(a[2])
    return N(div(add(add(mul(h, Decimal(3600)), mul(m, Decimal(60))), s), Decimal(86400)))


def local_ms(now_ms, zone):
    t = datetime.fromtimestamp(now_ms / 1000, tz=timezone.utc).astimezone(ZoneInfo(zone))
    return now_ms + int(t.utcoffset().total_seconds() * 1000)


def now_value(now_ms, zone):
    return N(div(Decimal(local_ms(now_ms, zone)), Decimal(86400000)))


def today_value(now_ms, zone):
    return ('d', Decimal(local_ms(now_ms, zone) // 86400000))


# stats
M['average'] = lambda a: reduce_seq('average', seq(a))
M['max'] = lambda a: reduce_seq('max', seq(a))
M['min'] = lambda a: reduce_seq('min', seq(a))
M['stdev'] = lambda a: reduce_seq('stdev', seq(a))
M['stdevp'] = lambda a: reduce_seq('stdevp', seq(a))
M['var'] = lambda a: reduce_seq('var', seq(a))
M['varp'] = lambda a: reduce_seq('varp', seq(a))


@fn('count')
def _count(a):
    n = 0
    for x in a:
        if isinstance(x, Block):
            n += sum(1 for row in x.rows for c in row if c[0] in ('n', 'm'))
        elif x[0] == 'er' and x[1] == 'R_FORMULA_REF':
            return x
        elif x[0] in ('n', 'm'):
            n += 1
    return I(n)


@fn('counta')
def _counta(a):
    n = 0
    for x in a:
        if isinstance(x, Block):
            n += sum(1 for row in x.rows for c in row if c[0] != 'e')
        elif x[0] == 'er' and x[1] == 'R_FORMULA_REF':
            return x
        elif x[0] != 'e':
            n += 1
    return I(n)


@fn('countblank')
def _countblank(a):
    return I(sum(1 for b in a for row in b.rows for c in row if c[0] == 'e'))


@fn('countif')
def _countif(a):
    cr = crit(a[1])
    return I(sum(1 for row in a[0].rows for c in row if crit_match(cr, c)))


def if_cells(a):
    cr = crit(a[1])
    rows = a[0].rows
    sums = a[2].rows if len(a) > 2 else None
    cells = []
    for i, row in enumerate(rows):
        for j, c in enumerate(row):
            if crit_match(cr, c):
                if sums is None:
                    cells.append(c)
                elif i < len(sums) and j < len(sums[i]):
                    cells.append(sums[i][j])
    return cells


M['sumif'] = lambda a: reduce_seq('sum', seq_groups([(True, if_cells(a))]))
M['averageif'] = lambda a: reduce_seq('average', seq_groups([(True, if_cells(a))]))


def folded(s):
    return s.casefold()


def field_named(header, name):
    for j, h in enumerate(header):
        if h[0] == 't' and folded(h[1]) == folded(name):
            return j
    return -1


def d_select(a):
    db, crits = a[0].rows, a[-1].rows
    if len(db) == 0 or len(crits) < 2 or len(crits[0]) == 0:
        raise Fail(TYPE)
    header = db[0]
    field, has_field = -1, False
    if len(a) == 3:
        if isinstance(a[1], Block):
            raise Fail(TYPE)
        has_field = True
        f = a[1]
        if f[0] == 't':
            field = field_named(header, f[1])
        elif f[0] == 'n' and isint(f[1]) and 1 <= f[1] <= len(header):
            field = int(f[1]) - 1
        if field < 0:
            raise Fail(NUM)
    cfields = []
    for h in crits[0]:
        if h[0] == 'e':
            cfields.append(-1)
        elif h[0] == 't':
            at = field_named(header, h[1])
            if at < 0:
                raise Fail(NUM)
            cfields.append(at)
        else:
            raise Fail(NUM)
    matched, vals = 0, []

    def cell(row, j):
        return row[j] if j < len(row) else ('e',)
    for rec in db[1:]:
        ok = False
        for q in crits[1:]:
            if all(crit_match(crit(cell(q, c)), cell(rec, cfields[c])) for c in range(len(cfields)) if cfields[c] >= 0):
                ok = True
                break
        if ok:
            matched += 1
            if has_field:
                vals.append(cell(rec, field))
    return matched, vals


def dfn(name, op):
    def m(a):
        matched, vals = d_select(a)
        return reduce_seq(op, seq_groups([(True, vals)], mixed=(op == 'product')))
    M[name] = m


for nm, op in [('daverage', 'average'), ('dmax', 'max'), ('dmin', 'min'), ('dproduct', 'product'), ('dstdev', 'stdev'),
               ('dstdevp', 'stdevp'), ('dsum', 'sum'), ('dvar', 'var'), ('dvarp', 'varp')]:
    dfn(nm, op)


@fn('dcount')
def _dcount(a):
    matched, vals = d_select(a)
    if len(a) < 3:
        return I(matched)
    return I(sum(1 for x in vals if x[0] in ('n', 'm')))


@fn('dcounta')
def _dcounta(a):
    matched, vals = d_select(a)
    if len(a) < 3:
        return I(matched)
    return I(sum(1 for x in vals if x[0] != 'e'))


@fn('dget')
def _dget(a):
    matched, vals = d_select(a)
    if matched != 1:
        return NUM
    return vals[0]


# finance
def fo_pow(base, n):
    if isint(n):
        return pw(base, int(n))
    if base <= 0:
        raise Fail(NUM)
    b, e = to_float(base), to_float(n)
    if b is None or e is None:
        raise Fail(NUM)
    if math.log(b) * e > 700.0:
        raise Fail(NUM)
    return from_float(math.pow(b, e))


def amts(args, idxs):
    code, has_money, plain, vals = '', False, False, []
    for i in idxs:
        if i >= len(args):
            vals.append(Decimal(0))
            continue
        v = args[i]
        if v[0] == 'n':
            if v[1] != 0:
                plain = True
            vals.append(v[1])
        elif v[0] == 'e':
            vals.append(Decimal(0))
        elif v[0] == 'm':
            if not minor_ok(v[2]):
                raise Fail(CURR)
            if has_money and code != v[2]:
                raise Fail(CURR)
            has_money, code = True, v[2]
            vals.append(v[1])
        else:
            raise Fail(TYPE)
    if has_money and plain:
        raise Fail(TYPE)
    return code, vals


def plain(args, i, dflt):
    if i >= len(args):
        return Decimal(dflt)
    return numarg(args[i])


def ptype(args, i):
    t = plain(args, i, 0)
    if t not in (0, 1):
        raise Fail(NUM)
    return t


def fout(code, d):
    return money_round(d, code) if code else N(d)


@fn('fv')
def _fv(a):
    rate = plain(a, 0, 0)
    code, (pmt, pv) = amts(a, [2, 3])
    t = ptype(a, 4)
    n = plain(a, 1, 0)
    if rate == 0:
        return fout(code, -add(pv, mul(pmt, n)))
    q = fo_pow(add(Decimal(1), rate), n)
    k = add(Decimal(1), mul(rate, t))
    annuity = div(mul(mul(pmt, k), sub(q, Decimal(1))), rate)
    return fout(code, -add(mul(pv, q), annuity))


@fn('pv')
def _pv(a):
    rate = plain(a, 0, 0)
    code, (pmt, fv) = amts(a, [2, 3])
    t = ptype(a, 4)
    n = plain(a, 1, 0)
    if rate == 0:
        return fout(code, -add(fv, mul(pmt, n)))
    q = fo_pow(add(Decimal(1), rate), n)
    k = add(Decimal(1), mul(rate, t))
    annuity = div(mul(mul(pmt, k), sub(q, Decimal(1))), rate)
    return fout(code, -div(add(fv, annuity), q))


@fn('pmt')
def _pmt(a):
    rate = plain(a, 0, 0)
    code, (pv, fv) = amts(a, [2, 3])
    t = ptype(a, 4)
    n = plain(a, 1, 0)
    if n <= 0:
        return NUM
    if rate == 0:
        return fout(code, -div(add(pv, fv), n))
    q = fo_pow(add(Decimal(1), rate), n)
    k = add(Decimal(1), mul(rate, t))
    top = mul(add(fv, mul(pv, q)), rate)
    return fout(code, -div(top, mul(k, sub(q, Decimal(1)))))


@fn('nper')
def _nper(a):
    rate = plain(a, 0, 0)
    code, (pmt, pv, fv) = amts(a, [1, 2, 3])
    t = ptype(a, 4)
    if rate == 0:
        return N(div(-add(pv, fv), pmt))
    k = add(Decimal(1), mul(rate, t))
    pk = mul(pmt, k)
    ratio = div(sub(pk, mul(fv, rate)), add(pk, mul(pv, rate)))
    base = add(Decimal(1), rate)
    if ratio <= 0 or base <= 0:
        return NUM
    rf, bf = to_float(ratio), to_float(base)
    if rf is None or bf is None:
        return NUM
    lb = math.log(bf)
    if lb == 0.0:
        return NUM
    return N(from_float(math.log(rf) / lb))


def step(r, f, df):
    if df == 0.0 or abs(df) < 1.0e-200 or abs(f) > 1.0e250 or abs(df) > 1.0e250:
        return None
    rn = r - f / df
    if rn < -0.999999999:
        rn = (r + -0.999999999) / 2.0
    return rn


def fbig(x):
    return x > 1.0e100 or x < -1.0e100


def ffl(d):
    x = to_float(d)
    return 1.0e300 if x is None else x


def rate_iter(n, pmt, pv, fv, t, guess):
    if any(fbig(x) for x in (n, pmt, pv, fv, guess)) or n > 1000000.0:
        raise Fail(NUM)
    r = guess
    for _ in range(100):
        if -1.0e-9 < r < 1.0e-9:
            r = 1.0e-9
        if r < -0.999999999 or r > 1.0e9:
            raise Fail(NUM)
        e = n * math.log(1.0 + r)
        if e > 150.0 or e < -150.0:
            raise Fail(NUM)
        y = math.pow(1.0 + r, n)
        s = (y - 1.0) / r
        g = (1.0 + r * t) * s
        f = fv + pv * y + pmt * g
        dy = n * y / (1.0 + r)
        ds = (dy - s) / r
        dg = t * s + (1.0 + r * t) * ds
        df = pv * dy + pmt * dg
        rn = step(r, f, df)
        if rn is None:
            raise Fail(NUM)
        if abs(rn - r) <= 1.0e-12:
            return rn
        r = rn
    raise Fail(NUM)


@fn('rate')
def _rate(a):
    n = plain(a, 0, 0)
    code, (pmt, pv, fv) = amts(a, [1, 2, 3])
    t = ptype(a, 4)
    g = plain(a, 5, 0)
    if n <= 0:
        return NUM
    guess = ffl(g) if len(a) > 5 else 0.1
    return N(from_float(rate_iter(ffl(n), ffl(pmt), ffl(pv), ffl(fv), ffl(t), guess)))


@fn('npv')
def _npv(a):
    rate = numarg(a[0])
    s = seq(a[1:])
    if s[0] is not None:
        return s[0]
    base = add(Decimal(1), rate)
    acc = Decimal(0)
    for i, v in enumerate(s[1], start=1):
        acc = add(acc, div(v, fo_pow(base, Decimal(i))))
    return money_round(acc, s[3]) if s[2] == 2 else N(acc)


@fn('irr')
def _irr(a):
    guess = 0.1
    vals = a
    if len(a) > 1:
        guess = ffl(numarg(a[1]))
        vals = a[:1]
    s = seq(vals)
    if s[0] is not None:
        return s[0]
    vs = []
    pos = neg = False
    for v in s[1]:
        pos = pos or v > 0
        neg = neg or v < 0
        x = to_float(v)
        if x is None:
            return NUM
        vs.append(x)
    if not pos or not neg:
        return NUM
    if fbig(guess) or len(vs) > 100000:
        return NUM
    r = guess
    for _ in range(100):
        if r < -0.999999999 or r > 1.0e9:
            return NUM
        d = 1.0 / (1.0 + r)
        p, f, df = 1.0, 0.0, 0.0
        for i, v in enumerate(vs):
            if p > 1.0e150 or p < -1.0e150:
                return NUM
            term = v * p
            f = f + term
            df = df - (float(i) * term) * d
            p = p * d
        rn = step(r, f, df)
        if rn is None:
            return NUM
        if abs(rn - r) <= 1.0e-12:
            return N(from_float(rn))
        r = rn
    return NUM


@fn('ddb')
def _ddb(a):
    code, (cost, salvage) = amts(a, [0, 1])
    life, period, factor = plain(a, 2, 0), plain(a, 3, 0), plain(a, 4, 2)
    if cost < 0 or salvage < 0 or salvage > cost:
        return NUM
    if period < 1 or period > life or factor <= 0:
        return NUM
    rate = div(factor, life)
    old = newv = Decimal(0)
    if rate >= 1:
        if period == 1:
            old = cost
    else:
        keep = sub(Decimal(1), rate)
        old = mul(cost, fo_pow(keep, sub(period, Decimal(1))))
        newv = mul(cost, fo_pow(keep, period))
    result = sub(old, newv)
    if newv < salvage:
        result = sub(old, salvage)
    if result < 0:
        result = Decimal(0)
    return fout(code, result)


@fn('sln')
def _sln(a):
    code, (cost, salvage) = amts(a, [0, 1])
    life = plain(a, 2, 0)
    return fout(code, div(sub(cost, salvage), life))


@fn('syd')
def _syd(a):
    code, (cost, salvage) = amts(a, [0, 1])
    life, period = plain(a, 2, 0), plain(a, 3, 0)
    l1 = add(life, Decimal(1))
    top = mul(mul(sub(cost, salvage), sub(l1, period)), Decimal(2))
    return fout(code, div(top, mul(l1, life)))


# lookup
def lcmp(search, cell, fold):
    if search[0] != cell[0]:
        return 2
    k = search[0]
    if k in ('n', 'd'):
        return cmp_(cell[1], search[1])
    if k == 'm':
        return 2 if cell[2] != search[2] else cmp_(cell[1], search[1])
    if k == 't':
        a, b = cell[1], search[1]
        if fold:
            a, b = a.casefold(), b.casefold()
        return cmp_(a, b)
    if k == 'b':
        return 0 if cell[1] == search[1] else (-1 if search[1] else 1)
    return 2


def lfind(search, cells, mode, fold):
    found = -1
    for i, c in enumerate(cells):
        r = lcmp(search, c, fold)
        if r == 2:
            continue
        if mode == 0:
            if r == 0:
                return i
        elif mode == 1:
            if r <= 0:
                found = i
        else:
            if r >= 0:
                found = i
    return found


def lsearch(v):
    return ('n', Decimal(0)) if v[0] == 'e' else v


M['rows'] = lambda a: I(len(a[0].rows))
M['columns'] = lambda a: I(len(a[0].rows[0]) if a[0].rows else 0)


def lookup(vertical, a):
    rows = a[1].rows
    n = intarg(a[2])
    ranged = True
    if len(a) > 3:
        v = a[3]
        if v[0] == 'b':
            ranged = v[1]
        elif v[0] == 'n':
            ranged = v[1] != 0
        elif v[0] == 'e':
            ranged = False
        else:
            return TYPE
    if n < 1:
        return NUM
    if vertical:
        if n > (len(rows[0]) if rows else 0):
            return NUM
        cells = [row[0] if row else ('e',) for row in rows]
    else:
        if n > len(rows):
            return NUM
        cells = rows[0] if rows else []
    at = lfind(lsearch(a[0]), cells, 1 if ranged else 0, False)
    if at < 0:
        return NA
    r, c = (at, n - 1) if vertical else (n - 1, at)
    if r < len(rows) and c < len(rows[r]):
        return rows[r][c]
    return ('e',)


M['vlookup'] = lambda a: lookup(True, a)
M['hlookup'] = lambda a: lookup(False, a)


@fn('match')
def _match(a):
    rows = a[1].rows
    mode = 1
    if len(a) > 2:
        mode = intarg(a[2])
        if mode < -1 or mode > 1:
            return NUM
    if len(rows) == 1:
        cells = rows[0]
    elif rows and len(rows[0]) == 1:
        cells = [row[0] for row in rows]
    elif rows:
        return TYPE
    else:
        cells = []
    at = lfind(lsearch(a[0]), cells, mode, True)
    return NA if at < 0 else I(at + 1)


@fn('index')
def _index(a):
    rows = a[0].rows
    nr, nc = len(rows), (len(rows[0]) if rows else 0)
    r = intarg(a[1]) if len(a) > 1 else 0
    c = intarg(a[2]) if len(a) > 2 else 0
    if len(a) > 3 and intarg(a[3]) != 1:
        return NUM
    if r < 0 or c < 0:
        return NUM
    if len(a) == 2:
        if nc == 1:
            c = 1
        elif nr == 1:
            c, r = r, 1
    if r > nr or c > nc:
        return NUM
    cells = (nr if r == 0 else 1) * (nc if c == 0 else 1)
    if cells != 1:
        return TYPE
    rr, cc = (r - 1 if r else 0), (c - 1 if c else 0)
    if rr < len(rows) and cc < len(rows[rr]):
        return rows[rr][cc]
    return NUM


# ---- case building -----------------------------------------------------------------------------------

TABLES = {}
SKIPPED = []


def enc_block(b):
    return '/'.join(','.join(row) for row in b.rows)


def build(name, args):
    parts, vals, blocks = [], [], []
    for i, a in enumerate(args):
        if isinstance(a, Block):
            parts.append(f'range(ref("p{i}"), ref("q{i}"))')
            blocks.append(enc_block(a))
        else:
            parts.append(f'ref("x{i}")')
            vals.append(f'x{i}={a}')
    return f'{name}({", ".join(parts)})', ';'.join(vals), '|'.join(blocks)


def parse_arg(a):
    if isinstance(a, Block):
        return Block([[parse(c) for c in row] for row in a.rows])
    return parse(a)


def case(table, name, args, cite=None, now=None, expect=None, source=None):
    """One call of `name` with the argument specs `args` (a Block is a range); the expected value is the model's
    unless `expect` is given (a value spec)."""
    s, vals, blocks = build(name, args)
    if source:
        s = source
    try:
        exp = expect if expect is not None else show(fcall(name, [parse_arg(a) for a in args]))
    except AttributeError:
        # a scalar where the function needs a range is a compile error, which the tables spell out by hand
        SKIPPED.append(s)
        return
    cols = [s, vals, blocks, exp]
    if now is not None or cite:
        cols.append(now or '')
    if cite:
        cols.append(cite)
    TABLES.setdefault(table, []).append('\t'.join(cols))


def raw(table, source, values, blocks, expected, cite=None, now=None):
    if expected.startswith('!E_FORMULA_ARITY:0:'):
        expected = f'!E_FORMULA_ARITY:0:{len(source)}'  # an arity error spans the whole call
    cols = [source, values, blocks, expected]
    if now is not None or cite:
        cols.append(now or '')
    if cite:
        cols.append(cite)
    TABLES.setdefault(table, []).append('\t'.join(cols))


rng = random.Random(20261213)


def rnd_num(digits=6, scale=3):
    mant = rng.randint(-10 ** digits, 10 ** digits)
    return str(Decimal(mant).scaleb(-rng.randint(0, scale)))


SAMPLE_SCALARS = ['e', 'n:7', 'n:-2.5', 'n:0', 't:ab', 'b:true', 'd:100', 'm:12.50:USD', 'm:3:EUR', 'm:1:XXX', 'er:R_FORMULA_NA',
                  'er:R_DIV_ZERO']


def kinds_cases(table, name, arity, good, extra=()):
    """The function over every kind of value at each argument position (the others set to a good
    value): normal, empty, error, money and wrong-kind inputs."""
    for pos in range(arity):
        for s in SAMPLE_SCALARS + list(extra):
            args = list(good)
            args[pos] = s
            case(table, name, args)


# --- fn_math -------------------------------------------------------------------------------------------
def build_math():
    T = 'fn_math'
    nums = ['0', '1', '-1', '0.5', '-0.5', '2', '3.7', '-3.7', '2.5', '-2.5', '10', '100', '1e-5', '123456.789', '-0.001',
            '1e30', '9999999999999999999999999999999999', '0.1', '45', '1.5', '7', '-7']
    for name in ['abs', 'acos', 'asin', 'atan', 'cos', 'sin', 'tan', 'degrees', 'radians', 'even', 'odd', 'exp', 'fact', 'int', 'ln',
                 'log10', 'sqrt', 'round', 'trunc']:
        for x in nums:
            case(T, name, ['n:' + x])
        for _ in range(25):
            case(T, name, ['n:' + rnd_num()])
        kinds_cases(T, name, 1, ['n:5'])
    for x in ['1e400', '-1e400', '1e-400', '709', '709.78', '709.79', '710', '-800', '-1e5', '1e100', '170', '171', '3000', '3300', '4000',
              '4001', '1e6144']:
        for name in ['exp', 'fact', 'sqrt', 'ln', 'sin', 'even', 'odd', 'degrees']:
            case(T, name, ['n:' + x])
    for x in ['0.5', '1', '-1', '1.0000001', '-1.0000001', '0']:
        for name in ['acos', 'asin']:
            case(T, name, ['n:' + x])
    for a, b in [('1', '1'), ('-1', '1'), ('1', '-1'), ('-1', '-1'), ('0', '1'), ('1', '0'), ('0', '0'), ('-0', '0'), ('2.5', '-7'),
                 ('1e10', '3'), ('0.000001', '0.000002')]:
        case(T, 'atan2', ['n:' + a, 'n:' + b])
    for _ in range(25):
        case(T, 'atan2', ['n:' + rnd_num(), 'n:' + rnd_num()])
    kinds_cases(T, 'atan2', 2, ['n:3', 'n:4'])
    for x, b in [('8', '2'), ('100', '10'), ('0.5', '2'), ('1', '5'), ('0', '10'), ('-1', '10'), ('5', '1'), ('5', '0'), ('5', '-2'), ('5', '0.5'),
                 ('1000', '10'), ('2', '3'), ('1e100', '10'), ('7.5', '1.0000000000000001')]:
        case(T, 'log', ['n:' + x, 'n:' + b])
        case(T, 'log', ['n:' + x])
    for _ in range(20):
        case(T, 'log', ['n:' + str(abs(Decimal(rnd_num())) + 1), 'n:' + str(abs(Decimal(rnd_num())) + 2)])
    kinds_cases(T, 'log', 2, ['n:8', 'n:2'])
    for a, b in [('7', '3'), ('-7', '3'), ('7', '-3'), ('-7', '-3'), ('5.5', '2'), ('-5.5', '2'), ('0', '5'), ('5', '0'), ('1e20', '7'),
                 ('1e40', '3'), ('3', '1e-5'), ('2.5', '0.5'), ('10', '3.3')]:
        case(T, 'mod', ['n:' + a, 'n:' + b])
    for _ in range(20):
        case(T, 'mod', ['n:' + rnd_num(), 'n:' + rnd_num()])
    kinds_cases(T, 'mod', 2, ['n:7', 'n:3'])
    case(T, 'pi', [])
    for n in list(range(0, 60)) + list(range(60, 1000, 3)) + list(range(1000, 1130)) + list(range(1130, 2118, 13)) + list(range(2118, 2131)) + list(range(2131, 3300, 37)) + [999, 1000, 1001, 1002, 1100, 1200, 1500, 2000, 2500, 3000, 3200, 3240, 3248, 3249, 3250, 3251, 3260, 3500, 4000, 4001]:
        case(T, 'fact', ['n:' + str(n)])
    for x in ['2.567', '-2.567', '2.5', '-2.5', '0.5', '-0.5', '1234.5678', '999.9995', '0', '1e-10', '5e-3', '1.005', '2.675']:
        for p in ['0', '1', '2', '3', '-1', '-2', '1.9', '-0.5', '40', '-40', '2e0']:
            case(T, 'round', ['n:' + x, 'n:' + p])
            case(T, 'trunc', ['n:' + x, 'n:' + p])
        case(T, 'round', ['n:' + x])
        case(T, 'trunc', ['n:' + x])
        case(T, 'int', ['n:' + x])
    for x in ['m:2.567:USD', 'm:-2.567:EUR', 'm:1234.5:JPY', 'm:0.0005:BHD', 'm:-2.5:USD', 'm:5:XXX']:
        for p in ['0', '1', '2', '-1']:
            case(T, 'round', [x, 'n:' + p])
            case(T, 'trunc', [x, 'n:' + p])
        case(T, 'int', [x])
        case(T, 'abs', [x])
        for name in ['even', 'odd', 'sqrt', 'degrees', 'mod', 'acos', 'fact', 'ln']:
            case(T, name, [x] if name != 'mod' else [x, 'n:2'])
    kinds_cases(T, 'round', 2, ['n:2.567', 'n:2'])
    kinds_cases(T, 'trunc', 2, ['n:2.567', 'n:2'])
    # product
    blocks = [Block([['n:1', 'n:2.5'], ['n:3', 't:x']]), Block([['e', 'e']]), Block([['n:2', 'm:3:USD'], ['b:true', 'm:4:USD']]),
              Block([['m:2.50:USD', 'm:1.25:USD']]), Block([['m:2:USD', 'm:2:EUR']]), Block([['n:2', 'er:R_DIV_ZERO']]),
              Block([['d:5', 'n:3']]), Block([['m:2:USD', 'n:3', 'n:0.333']])]
    for b in blocks:
        case(T, 'product', [b])
        case(T, 'product', [b, 'n:2'])
        case(T, 'product', ['n:2', b])
        case(T, 'product', [b, 'm:2:USD'])
    for args in [['n:2', 'n:3', 'n:4'], ['n:2', 'm:3:USD'], ['m:2:USD', 'm:3:USD'], ['e'], ['e', 'n:5'], ['t:a'], ['b:true'], ['d:5'],
                 ['n:1e3000', 'n:1e3000'], ['n:0.1', 'n:0.1', 'n:0.1'], ['m:10.55:USD', 'n:0.5'], ['m:7:JPY', 'n:0.4'], ['n:3', 'm:2.5:JPY'],
                 ['m:10:USD', 'er:R_FORMULA_NA'], ['er:R_FORMULA_NA', 'er:R_DIV_ZERO'], ['n:2', 'm:3:XXX'], ['m:1:ZZZ', 'n:2']]:
        case(T, 'product', args)
    for _ in range(25):
        case(T, 'product', ['n:' + rnd_num(), 'n:' + rnd_num(), 'n:' + rnd_num(4, 5)])
    # not given a range
    raw(T, 'product(range(ref("a"), ref("b")))', '', '', 'er:R_FORMULA_REF')
    raw(T, 'abs("x")', '', '', '!E_FORMULA_TYPE:4:7')
    raw(T, 'abs()', '', '', '!E_FORMULA_ARITY:0:5')
    raw(T, 'abs(1, 2)', '', '', '!E_FORMULA_ARITY:0:9')
    raw(T, 'pi(1)', '', '', '!E_FORMULA_ARITY:0:5')
    raw(T, 'round(1, 2, 3)', '', '', '!E_FORMULA_ARITY:0:14')
    raw(T, 'abs(range(ref("a"), ref("b")))', '', '', '!E_FORMULA_RANGE:4:29')
    raw(T, 'sqrt(true)', '', '', '!E_FORMULA_TYPE:5:9')


# --- fn_info -------------------------------------------------------------------------------------------
def build_info():
    T = 'fn_info'
    vals = SAMPLE_SCALARS + ['n:0', 'n:1', 'b:false', 'd:0', 't:', 'm:0:USD', 'er:R_FORMULA_REF', 'er:R_FORMULA_TYPE', 'er:R_DECIMAL_OVERFLOW']
    for name in ['iserr', 'isna', 'islogical', 'isnontext', 'isnumber', 'istext', 'n', 't']:
        for v in vals:
            case(T, name, [v])
    case(T, 'na', [])
    # value: the texts
    texts = ['0', '12', '-12', '+12', '12.5', '.5', '5.', '1e3', '1E-2', '1e', '$12', '$1,234.50', '1,234', '1,23', '12,345,678.9', '1,2345', '50%',
             '-5%', '1.5e2%', '+$5', '$-5', '1 1/2', '-1 1/2', '0 3/4', '1 1/0', '1 1/100', '1 1/10', '12:30', '2:00', '23:59:59', '24:00', '1:5', '12:30:45.5',
             '12:30:60', '12:60', '2006-10-29', '2006-02-29', '2008-02-29', '0001-01-01', '1970-01-01', '2006-10-29 14:30', '2006-10-29T14:30:05',
             '2006-10-29T25:00', '2006-1-29', '5/21/2006', '5/21/06', '5/21/30', '5/21/29', '13/21/2006', '5-21-2006', '5-21-06', 'Oct 29, 2006',
             'October 29, 2006', '29 Oct 2006', '29 October 2006', 'oct 29 2006', 'Sept 29, 2006', 'Feb 30, 2006', 'abc', '', '  7  ', '1 2', '--5', '1.2.3',
             '1,000,000', '0.0000001', '123456789012345678901234567890123456789', '1e400', '1e-400', '1/2', '-', '+', '.', '$', '%']
    for t in texts:
        case(T, 'value', ['t:' + t]) if ',' not in t and ';' not in t and '=' not in t and '|' not in t and '/' not in t else \
            raw(T, 'value("' + t + '")', '', '', show(fcall('value', [('t', t)])))
    for v in ['e', 'n:5', 'b:true', 'd:5', 'm:5:USD', 'er:R_FORMULA_NA']:
        case(T, 'value', [v])
    raw(T, 'value(5)', '', '', '!E_FORMULA_TYPE:6:7')
    raw(T, 'isnumber(range(ref("a"), ref("b")))', '', '', '!E_FORMULA_RANGE:9:34')
    raw(T, 'na(1)', '', '', '!E_FORMULA_ARITY:0:5')
    raw(T, 'iserr()', '', '', '!E_FORMULA_ARITY:0:7')
    raw(T, 'iserr(ref("nope"))', '', '', 'b:true')
    raw(T, 'isna(ref("nope"))', '', '', 'b:false')
    raw(T, 'isnumber(ref("nope"))', '', '', 'b:false')
    raw(T, 'isnontext(ref("nope"))', '', '', 'b:true')
    raw(T, 'n(ref("nope"))', '', '', 'er:R_FORMULA_REF')
    raw(T, 't(ref("nope"))', '', '', 'er:R_FORMULA_REF')


# --- fn_text -------------------------------------------------------------------------------------------
TEXTS = ['', 'a', 'hello', 'Hello World', 'héllo wörld', 'straße', '😀a😀', 'ABC abc', '  a   b  ', '\\t', 'x', 'aaa', 'abcabc', 'it\'s a MiXeD wOrLd',
         '12abc 3d', 'ǆ', 'İstanbul', 'one-two_three four']


def lit(t):
    """A text as a formula text literal."""
    return '"' + t.replace('\\', '\\\\').replace('"', '\\"').replace('\n', '\\n').replace('\r', '\\r').replace('\t', '\\t') + '"'


def build_text():
    T = 'fn_text'
    # texts come in as literals (the value notation cannot carry every character); numbers as values
    def tcase(name, targs, nargs=(), expect_args=None):
        """targs: a list of python values, text or 'n:..' spec strings; text ones are literals."""
        parts, vals = [], []
        model = []
        for i, a in enumerate(targs):
            if isinstance(a, str) and (a == 'e' or re.match(r'(n|b|d|m|er):', a)):
                parts.append(f'ref("x{i}")')
                vals.append(f'x{i}={a}')
                model.append(parse(a))
            elif isinstance(a, tuple):
                parts.append(f'ref("x{i}")')
                vals.append(f'x{i}=t:{a[0]}')
                model.append(('t', a[0]))
            else:
                parts.append(lit(a))
                model.append(('t', a))
        src_ = f'{name}({", ".join(parts)})'
        res = fcall(name, model)
        if res[0] == 't' and any(c in res[1] for c in '\t\n\r'):
            # a tab or a line break cannot sit in a table cell: compare against the same text as a literal
            raw(T, f'exact({src_}, {lit(res[1])})', ';'.join(vals), '', 'b:true')
        else:
            raw(T, src_, ';'.join(vals), '', show(res))
    for name in ['lower', 'upper', 'len', 'trim', 'proper']:
        for t in TEXTS + ['  \\t x \\n  y\\r\\n', 'a  b', 'a b', ' \\t ', 'a\\t\\tb']:
            tcase(name, [t.replace('\\t', '\t').replace('\\n', '\n').replace('\\r', '\r')])
        for v in ['e', 'n:5', 'b:true', 'd:5', 'm:5:USD', 'er:R_FORMULA_NA', 'er:R_DIV_ZERO']:
            tcase(name, [v])
    for t in TEXTS:
        for u in ['', 'a', 'A', 'hello', 'Hello', 'bc']:
            tcase('exact', [t, u])
            tcase('find', [u, t])
            tcase('find', [u, t, 'n:2'])
            tcase('find', [u, t, 'n:0'])
            tcase('find', [u, t, 'n:' + str(len(t) + 1)])
            tcase('find', [u, t, 'n:' + str(len(t) + 2)])
    for t in TEXTS:
        for n in ['n:0', 'n:1', 'n:2', 'n:3', 'n:10', 'n:-1', 'n:1.9', 'n:-0.5', 'e']:
            tcase('left', [t, n])
            tcase('right', [t, n])
        tcase('left', [t])
        tcase('right', [t])
        for s in ['n:1', 'n:2', 'n:0', 'n:-1', 'n:4', 'n:10', 'n:2.7']:
            for n in ['n:0', 'n:1', 'n:3', 'n:-1', 'n:100']:
                tcase('mid', [t, s, n])
        for s in ['n:1', 'n:2', 'n:0', 'n:4', 'n:20']:
            for n in ['n:0', 'n:1', 'n:3', 'n:-1', 'n:50']:
                tcase('replace', [t, s, n, 'XY'])
                tcase('replace', [t, s, n, ''])
        for n in ['n:0', 'n:1', 'n:3', 'n:-1', 'n:1.5']:
            tcase('rept', [t, n])
        for old in ['a', 'abc', '', 'l', 'ß']:
            for new in ['', 'X', 'xyz']:
                tcase('substitute', [t, old, new])
                for w in ['n:1', 'n:2', 'n:3', 'n:0', 'n:-1', 'n:1.5']:
                    tcase('substitute', [t, old, new, w])
    for name, args in [('left', ['hello', 'e']), ('mid', ['hello', 'e', 'n:2']), ('mid', ['hello', 'n:2', 'e']), ('rept', ['ab', 'n:1048576']),
                       ('rept', ['ab', 'n:524288']), ('rept', ['ab', 'n:524289']), ('rept', ['', 'n:100000000']), ('rept', ['a', 'n:1048576']),
                       ('rept', ['a', 'n:1048577']), ('rept', ['a', 'n:1e30']), ('replace', ['hello', 'e', 'e', 'X']), ('substitute', ['aaa', 'a', 'b', 'n:2'])]:
        tcase(name, args)
    for pos in range(2):
        for v in ['n:5', 'b:true', 'd:5', 'm:5:USD', 'er:R_FORMULA_NA', 'e']:
            a = ['ab', 'cd']
            a[pos] = v
            tcase('exact', a)
            tcase('find', a)
    for pos in (1, 2):
        for v in [('x',), 'b:true', 'er:R_FORMULA_NA', 'e', 'd:5', 'm:5:USD']:
            a = ['hello', 'n:2', 'n:2']
            a[pos] = v
            tcase('mid', a)
    # compile-time kind errors and arity
    for s, e in [('len(5)', '!E_FORMULA_TYPE:4:5'), ('len(true)', '!E_FORMULA_TYPE:4:8'), ('left("a", "b")', '!E_FORMULA_TYPE:10:13'),
                 ('exact("a", 1)', '!E_FORMULA_TYPE:11:12'), ('find("a")', '!E_FORMULA_ARITY:0:9'), ('mid("a", 1)', '!E_FORMULA_ARITY:0:11'),
                 ('trim()', '!E_FORMULA_ARITY:0:6'), ('upper("a", "b")', '!E_FORMULA_ARITY:0:15'), ('replace("a", 1, 1)', '!E_FORMULA_ARITY:0:18'),
                 ('substitute("a", "b")', '!E_FORMULA_ARITY:0:20'), ('rept("a", 1, 2)', '!E_FORMULA_ARITY:0:15'),
                 ('lower(range(ref("a"), ref("b")))', '!E_FORMULA_RANGE:6:31')]:
        raw(T, s, '', '', e)


# --- fn_date -------------------------------------------------------------------------------------------
def build_date():
    T = 'fn_date'
    ymds = [(2024, 1, 1), (2024, 2, 29), (2023, 2, 29), (2024, 12, 31), (1970, 1, 1), (1969, 12, 31), (1900, 1, 1), (1900, 2, 28), (1900, 3, 1),
            (2000, 2, 29), (2100, 2, 29), (1, 1, 1), (9999, 12, 31), (2024, 14, 31), (2024, 0, 0), (2024, -1, 1), (2024, 1, 0), (2024, 1, -1),
            (2024, 13, 1), (2024, 25, 40), (1969, 24, -400), (2024.9, 1.9, 1.9), (2024.5, 2.5, 3.5), (-5, 3, 4), (0, 1, 1), (10000, 1, 1),
            (2024, 1e3, 1e3), (1e10, 1, 1), (1e11, 1, 1), (2024, 1e11, 1), (2024, 1, 1e9), (2024, 1, 1e10), (1600, 2, 29), (-4, 2, 29)]
    for y, m, d in ymds:
        case(T, 'date', ['n:' + format(Decimal(str(y)), 'f'), 'n:' + format(Decimal(str(m)), 'f'), 'n:' + format(Decimal(str(d)), 'f')])
    for _ in range(40):
        case(T, 'date', ['n:' + str(rng.randint(1, 9999)), 'n:' + str(rng.randint(-30, 40)), 'n:' + str(rng.randint(-400, 800))])
    kinds_cases(T, 'date', 3, ['n:2024', 'n:1', 'n:1'])
    days = [0, 1, -1, 19792, 20150, -719162, 2932896, -25567, 11016, 11017, 59, 60, 365, 366, 10957, 3000000, 400000000, 400000001, -400000000,
            -400000001]
    for n in days:
        for name in ['year', 'month', 'day', 'weekday']:
            if abs(n) <= 400000000 and not (-719162 > n or n > 2932896):
                case(T, name, ['d:' + str(n)])
                case(T, name, ['n:' + str(n)])
            else:
                case(T, name, ['n:' + str(n)], expect=show(fcall(name, [('n', Decimal(n))]))) if -719162 <= n <= 2932896 or abs(n) > 400000000 else None
    for x in ['0.5', '-0.5', '19792.99', '-1.5']:
        for name in ['year', 'month', 'day', 'weekday']:
            case(T, name, ['n:' + x])
    for name in ['year', 'month', 'day', 'weekday', 'hour', 'minute', 'second']:
        kinds_cases(T, name, 1, ['d:19792'])
    for n in range(0, 10):
        for t in [1, 2, 3, 11, 12, 13, 14, 15, 16, 17, 0, 4, 10, 18, -1, 1.5, 2.9]:
            case(T, 'weekday', ['d:' + str(19800 + n), 'n:' + str(t)])
    kinds_cases(T, 'weekday', 2, ['d:19792', 'n:2'])
    ts = ['0', '0.25', '0.5', '0.75', '0.999999', '0.9999999', '0.99999999', '1', '1.5', '19792.5', '19792.7543', '-0.25', '-1.75', '0.0001', '0.00001', '0.000005',
          '0.0416666666666666666666666666666667', '0.5000057870370370370370370370370370', '0.3', '0.123456789', '1e10', '0.999994212962963']
    for t in ts:
        for name in ['hour', 'minute', 'second']:
            case(T, name, ['n:' + t])
        case(T, 'hour', ['d:' + str(int(Decimal(t))) if isint(Decimal(t)) else 'n:' + t])
    for _ in range(40):
        t = str(Decimal(rng.randint(-10 ** 9, 10 ** 9)).scaleb(-rng.randint(2, 9)))
        for name in ['hour', 'minute', 'second']:
            case(T, name, ['n:' + t])
    for h, m, s in [(0, 0, 0), (1, 0, 0), (12, 0, 0), (23, 59, 59), (24, 0, 0), (25, 0, 0), (0, 90, 0), (0, 0, 3600), (-1, 0, 0), (1.5, 0, 0), (0, 0, 0.5),
                    (2, 0, 0), (1, 2, 3), (0, 0, 1), (1e10, 0, 0)]:
        case(T, 'time', ['n:' + format(Decimal(str(h)), 'f'), 'n:' + format(Decimal(str(m)), 'f'), 'n:' + format(Decimal(str(s)), 'f')])
    case(T, 'time', ['n:1e3000', 'n:0', 'n:0'])
    kinds_cases(T, 'time', 3, ['n:1', 'n:2', 'n:3'])
    instants = [0, 1710053999000, 1710054000000, 1710054001000, 1730613599000, 1730613600000, 1730617200000, 1704067199000, 1704067200000,
                1719791999000, 1719792000000, -86400000, -1, 4102444800000, 1609459200000, 1700000000123]
    zones = ['UTC', 'America/New_York', 'Asia/Kolkata', 'Pacific/Auckland', 'Europe/Paris', 'Australia/Lord_Howe', 'Asia/Kathmandu', 'America/St_Johns',
             'Pacific/Apia', 'Etc/GMT+12', 'Pacific/Kiritimati', 'America/Los_Angeles']
    for z in zones:
        for ms in instants:
            for name, f in [('today', today_value), ('now', now_value)]:
                raw(T, f'{name}()', '', '', show(f(ms, z)), None, f'{ms}|{z}')
    raw(T, 'today()', '', '', 'er:R_FORMULA_NUM', None, '0|Nowhere/Land')
    raw(T, 'now()', '', '', 'er:R_FORMULA_NUM', None, '0|Nowhere/Land')
    raw(T, 'year(today())', '', '', 'n:' + str(from_days(int(today_value(1710054000000, 'Asia/Kolkata')[1])).year), None, '1710054000000|Asia/Kolkata')
    raw(T, 'now() % 1', '', '', 'n:' + fmt(rem_floor(now_value(1710054000000, 'America/New_York')[1], Decimal(1))), None,
        '1710054000000|America/New_York')
    raw(T, 'today() + 1', '', '', 'd:' + str(int(today_value(1710054000000, 'UTC')[1]) + 1), None, '1710054000000|UTC')
    raw(T, 'hour(now())', '', '', 'n:' + str(floor_int(mul(sub(now_value(1710054000000, 'America/New_York')[1], Decimal(floor_int(now_value(1710054000000, 'America/New_York')[1]))), Decimal(24)))), None,
        '1710054000000|America/New_York')
    raw(T, 'now(1)', '', '', '!E_FORMULA_ARITY:0:6')
    raw(T, 'date(1, 2)', '', '', '!E_FORMULA_ARITY:0:10')
    raw(T, 'date("a", 1, 1)', '', '', '!E_FORMULA_TYPE:5:8')
    raw(T, 'weekday(1, 2, 3)', '', '', '!E_FORMULA_ARITY:0:16')
    raw(T, 'year()', '', '', '!E_FORMULA_ARITY:0:6')
    raw(T, 'year(range(ref("a"), ref("b")))', '', '', '!E_FORMULA_RANGE:5:30')


# --- fn_stats ------------------------------------------------------------------------------------------
def blk(*rows):
    return Block([list(r) for r in rows])


def build_stats():
    T = 'fn_stats'
    seqs = [blk(['n:1', 'n:2', 'n:3', 'n:4']), blk(['n:1', 'n:2.5'], ['n:3', 't:x']), blk(['e', 'e']), blk(['n:5']), blk(['n:1', 'er:R_FORMULA_NA']),
            blk(['m:1.50:USD', 'm:2.25:USD'], ['t:a', 'e']), blk(['m:1:USD', 'm:2:EUR']), blk(['m:1:USD', 'n:2']), blk(['b:true', 'd:5', 't:q']),
            blk(['n:0.1', 'n:0.2', 'n:0.3']), blk(['n:1e30', 'n:-1e30', 'n:1']), blk(['m:1:JPY', 'm:2:JPY', 'm:4:JPY']), blk(['m:1:XXX']),
            blk(['n:10', 'n:20'], ['n:30', 'n:40'], ['n:50', 'n:60']), blk(['n:-3', 'n:7', 'n:7.5', 'n:0']), blk(['n:2', 'n:2', 'n:2']),
            blk(['n:9999999999999999999999999999999999', 'n:1']), blk(['m:0.01:USD', 'm:0.02:USD', 'm:0.02:USD'])]
    for name in ['average', 'max', 'min', 'stdev', 'stdevp', 'var', 'varp', 'count', 'counta']:
        for b in seqs:
            case(T, name, [b])
            case(T, name, [b, 'n:2'])
            case(T, name, ['n:2', b])
        for args in [['n:1', 'n:2', 'n:3'], ['n:1'], ['e'], ['e', 'e'], ['t:a'], ['b:true'], ['d:5'], ['m:1:USD'], ['m:1:USD', 'm:3:USD'], ['m:1:USD', 'n:2'],
                     ['m:1:USD', 'm:3:EUR'], ['n:1', 'er:R_FORMULA_NA'], ['er:R_DIV_ZERO', 'er:R_FORMULA_NA'], ['n:1', 'e', 'n:3'], ['m:1:XXX'],
                     ['n:1e3000', 'n:1e3000'], ['n:5', 'n:5', 'n:5', 'n:5']]:
            case(T, name, args)
        raw(T, f'{name}(range(ref("a"), ref("b")))', '', '', show(fcall(name, [Block([[('er', 'R_FORMULA_REF')]])])) if name in ('average', 'max', 'min', 'stdev', 'stdevp', 'var', 'varp') else 'er:R_FORMULA_REF')
    for _ in range(30):
        vs = ['n:' + rnd_num(8, 4) for _ in range(rng.randint(1, 9))]
        for name in ['average', 'max', 'min', 'stdev', 'stdevp', 'var', 'varp']:
            case(T, name, vs)
            case(T, name, [blk(vs)])
    # count / counta / countblank
    for b in seqs + [blk(['e', 't:', 'n:0']), blk(['er:R_FORMULA_NA', 'er:R_DIV_ZERO', 'e']), blk(['e'], ['e'], ['e'])]:
        case(T, 'countblank', [b])
        case(T, 'countblank', [b, b])
    raw(T, 'countblank(range(ref("a"), ref("b")))', '', '', 'er:R_FORMULA_REF')
    raw(T, 'count(ref("nope"))', '', '', 'er:R_FORMULA_REF')
    raw(T, 'counta(ref("nope"), 1)', '', '', 'er:R_FORMULA_REF')
    raw(T, 'counta(range(ref("a"), ref("b")))', '', '', 'er:R_FORMULA_REF')
    raw(T, 'count(1, ref("nope"))', '', '', 'er:R_FORMULA_REF')
    raw(T, 'count(range(ref("a"), ref("b")), "x")', '', 'n:1,n:2', 'n:2')
    # criteria
    cells = blk(['n:1', 'n:2', 'n:3', 'n:2.5'], ['t:apple', 't:Apple', 't:banana', 't:'], ['e', 'b:true', 'b:false', 'd:5'],
                ['m:10:USD', 'm:20:USD', 'm:10:EUR', 'er:R_FORMULA_NA'], ['t:>5', 't:=5', 't:a b', 't:2'])
    crits = ['n:2', 'n:0', 'n:2.5', 't:2', 't:=2', 't:<>2', 't:>2', 't:>=2', 't:<2', 't:<=2', 't:2.50', 't:+2', 't:2e0', 't:apple', 't:Apple', 't:=apple',
             't:<>apple', 't:>apple', 't:<=banana', 't:a', 't:=', 't:<>', 't:', 't:>', 't:<', 't:<>5', 't:>=1000', 't:>5', 't:a b', 'e', 'b:true', 'b:false', 'd:5',
             'd:6', 'm:10:USD', 'm:10:EUR', 'm:20:USD', 't:>9', 't:>=10', 't:<=10', 't:=0', 't:<>0', 't:5', 'er:R_FORMULA_NA', 't:apple*', 't:?pple', 't:app',
             't:.*', 't:~a']
    for cr in crits:
        case(T, 'countif', [cells, cr])
        case(T, 'sumif', [cells, cr])
        case(T, 'averageif', [cells, cr])
        case(T, 'sumif', [cells, cr, blk(['n:100', 'n:200', 'n:300', 'n:400'], ['n:1', 'n:2', 'n:3', 'n:4'])])
        case(T, 'averageif', [cells, cr, blk(['n:100', 'n:200', 'n:300', 'n:400'], ['n:1', 'n:2', 'n:3', 'n:4'], ['n:1', 'n:1', 'n:1', 'n:1'], ['n:5', 'n:5', 'n:5', 'n:5'],
                                            ['n:7', 'n:7', 'n:7', 'n:7'])])
    nb = blk(['n:5', 'n:15', 'n:25'], ['n:35', 'n:45', 'n:55'])
    sb = blk(['n:1', 'n:2'], ['n:3', 'n:4'])
    mb = blk(['m:5:USD', 'm:15:USD'], ['m:25:USD', 'm:35:USD'])
    for cr in ['t:>10', 't:<=15', 'n:5', 't:<>5', 't:>100', 't:=25']:
        case(T, 'sumif', [nb, cr, sb])
        case(T, 'sumif', [nb, cr, mb])
        case(T, 'averageif', [nb, cr, mb])
        case(T, 'averageif', [nb, cr, sb])
        case(T, 'sumif', [mb, cr, nb])
        case(T, 'countif', [mb, cr])
    case(T, 'sumif', [nb, 't:>10', blk(['m:1:USD', 'n:2'], ['m:1:USD', 'm:5:EUR'])])
    case(T, 'sumif', [nb, 't:>10', blk(['m:1:USD', 'm:2:USD', 'm:5:USD'], ['m:1:USD', 'm:5:USD', 'er:R_DIV_ZERO'])])
    for pos, bad in [(0, 'n:1'), (1, 'er:R_FORMULA_NA')]:
        args = [cells, 'n:2']
        args[pos] = bad
        for nm in ['countif', 'sumif', 'averageif']:
            case(T, nm, args)
    raw(T, 'countif(ref("a"), 1)', 'a=n:1', '', '!E_FORMULA_RANGE:0:0') if False else None
    raw(T, 'countif(1, 2)', '', '', '!E_FORMULA_RANGE:8:9')
    raw(T, 'sumif(range(ref("a"), ref("b")), 1, 5)', '', 'n:1', '!E_FORMULA_RANGE:36:37')
    raw(T, 'countif(range(ref("a"), ref("b")))', '', '', '!E_FORMULA_ARITY:0:34')
    raw(T, 'countblank(1)', '', '', '!E_FORMULA_RANGE:11:12')
    raw(T, 'average()', '', '', '!E_FORMULA_ARITY:0:9')
    raw(T, 'sumif(range(ref("a"), ref("b")), range(ref("c"), ref("d")))', '', 'n:1|n:2', '!E_FORMULA_RANGE:33:58')
    raw(T, 'countif(range(ref("a"), ref("b")), range(ref("c"), ref("d")))', '', 'n:1|n:2', '!E_FORMULA_RANGE:0:0') if False else None
    # databases
    db = blk(['t:Name', 't:Qty', 't:Price', 't:Date'], ['t:a', 'n:1', 'n:10', 'd:100'], ['t:b', 'n:2', 'n:20', 'd:101'], ['t:a', 'n:3', 'n:30', 'e'],
             ['t:c', 't:x', 'n:40', 'd:103'], ['t:B', 'n:5', 'm:50:USD', 'd:104'], ['t:a', 'n:6', 'n:60', 'd:105'])
    crits_ = [blk(['t:name'], ['t:a']), blk(['t:NAME', 't:qty'], ['t:a', 't:>1']), blk(['t:name'], ['t:a'], ['t:b']), blk(['t:name', 't:qty'], ['t:a', 't:>1'], ['t:b', 't:<3']),
              blk(['t:qty'], ['t:>=2']), blk(['t:qty'], ['t:']), blk(['t:price'], ['t:>25']), blk(['t:name', 'e'], ['t:a', 'n:99']), blk(['e'], ['n:1']),
              blk(['t:nope'], ['n:1']), blk(['n:1'], ['n:1']), blk(['t:name']), blk(['t:name'], ['e']), blk(['t:qty'], ['t:<>']), blk(['t:date'], ['t:='])]
    for cb in crits_:
        for f in ['t:Price', 't:price', 'n:3', 'n:2', 'n:1', 't:nope', 'n:0', 'n:5', 'n:2.5', 'e']:
            for nm in ['dsum', 'daverage', 'dcount', 'dcounta', 'dget', 'dmax', 'dmin', 'dproduct', 'dstdev', 'dstdevp', 'dvar', 'dvarp']:
                case(T, nm, [db, f, cb])
        for nm in ['dcount', 'dcounta']:
            case(T, nm, [db, cb])
    mdb = blk(['t:k', 't:v'], ['t:a', 'm:1.5:USD'], ['t:b', 'm:2.5:USD'], ['t:c', 'm:1:EUR'], ['t:d', 'n:4'], ['t:e', 'e'])
    for cb in [blk(['t:k'], ['t:a'], ['t:b']), blk(['t:k'], ['t:a'], ['t:c']), blk(['t:k'], ['t:a'], ['t:d']), blk(['t:k'], ['t:a'], ['t:e']), blk(['t:k'], ['t:b'])]:
        for nm in ['dsum', 'daverage', 'dmax', 'dmin', 'dproduct', 'dstdev', 'dstdevp', 'dvar', 'dvarp', 'dget', 'dcount', 'dcounta']:
            case(T, nm, [mdb, 't:v', cb])
    for pos, bad in [(1, 'er:R_FORMULA_NA'), (1, 'b:true'), (1, 'd:5')]:
        args = [db, 'n:2', crits_[0]]
        args[pos] = bad
        case(T, 'dsum', args)
    case(T, 'dsum', [db, 't:qty', 'n:1'])
    case(T, 'dsum', ['n:1', 't:qty', crits_[0]])
    raw(T, 'dsum(range(ref("a"), ref("b")), "x", range(ref("c"), ref("d")))', '', '', 'er:R_FORMULA_REF')
    raw(T, 'dsum(range(ref("a"), ref("b")), "x")', '', '', '!E_FORMULA_ARITY:0:36')
    raw(T, 'dcount(range(ref("a"), ref("b")))', '', '', '!E_FORMULA_ARITY:0:34')
    raw(T, 'dget(range(ref("a"), ref("b")), "x", 5)', '', '', '!E_FORMULA_RANGE:37:38')
    raw(T, 'dsum(1, "x", 2)', '', '', '!E_FORMULA_RANGE:5:6')


# --- fn_finance ----------------------------------------------------------------------------------------
def build_finance():
    T = 'fn_finance'
    rates = ['0.05', '0.08', '0.1', '0', '-0.05', '0.0075', '1', '-1', '-0.999', '2.5', '1e-10', '0.000001', '0.12']
    ns = ['10', '1', '0', '-3', '12', '30', '2.5', '0.5', '360', '120.25', '1e3', '1e6']
    for r in rates:
        for n in ns:
            case(T, 'fv', ['n:' + r, 'n:' + n, 'n:-100', 'n:1000', 'n:0'])
            case(T, 'fv', ['n:' + r, 'n:' + n, 'n:-100'])
            case(T, 'pv', ['n:' + r, 'n:' + n, 'n:-100', 'n:1000', 'n:1'])
            case(T, 'pv', ['n:' + r, 'n:' + n, 'n:500'])
            case(T, 'pmt', ['n:' + r, 'n:' + n, 'n:10000'])
            case(T, 'pmt', ['n:' + r, 'n:' + n, 'n:10000', 'n:-500', 'n:1'])
    for r in rates:
        for pmt, pv, fv in [('-100', '1000', '0'), ('-100', '800', '500'), ('100', '-1000', '0'), ('-50', '1000', '0'), ('0', '-1000', '2000'), ('-10', '-100', '0'),
                            ('100', '100', '0'), ('-100', '2000', '3000')]:
            for t in ['0', '1']:
                case(T, 'nper', ['n:' + r, 'n:' + pmt, 'n:' + pv, 'n:' + fv, 'n:' + t])
            case(T, 'nper', ['n:' + r, 'n:' + pmt, 'n:' + pv])
    for n, pmt, pv, fv, t, g in [('10', '-100', '700', '0', '0', None), ('10', '-100', '700', '0', '0', '0.05'), ('12', '-100', '1000', '0', '1', None),
                                 ('5', '0', '-1000', '1500', '0', None), ('360', '-1000', '150000', '0', '0', '0.01'), ('4', '-250', '800', '0', '0', None),
                                 ('3', '300', '-1000', '0', '0', None), ('1', '0', '-100', '110', '0', None), ('10', '100', '-1000', '0', '0', '-0.5'),
                                 ('2', '0', '-100', '121', '0', None), ('0', '-100', '700', '0', '0', None), ('-5', '-100', '700', '0', '0', None),
                                 ('10', '-100', '700', '0', '2', None), ('2.5', '0', '-100', '121', '0', None), ('100', '-10', '1000', '0', '0', '0.1'),
                                 ('30', '-0.01', '1', '0', '0', '0'), ('1e7', '-1', '1000', '0', '0', None), ('10', '100', '1000', '0', '0', None)]:
        args = ['n:' + n, 'n:' + pmt, 'n:' + pv, 'n:' + fv, 'n:' + t]
        if g is not None:
            args.append('n:' + g)
        case(T, 'rate', args)
        if g is None:
            case(T, 'rate', args[:3])
    flows = [['-1000', '300', '400', '500'], ['-100', '50', '60'], ['-1000', '100', '100', '100', '1200'], ['100', '-50', '-60'], ['-100', '-200'], ['100', '200'],
             ['-1000', '2000'], ['-500', '100', '100', '100', '100', '100', '100'], ['-1', '1e-5'], ['-100', '0', '0', '121'], ['0', '-100', '110'],
             ['-1000', '-1000', '3000'], ['1000', '-3000', '2500'], ['-70000', '12000', '15000', '18000', '21000', '26000']]
    for f in flows:
        case(T, 'irr', [blk(['n:' + x for x in f])])
        case(T, 'irr', [blk(['n:' + x for x in f]), 'n:0.2'])
        case(T, 'irr', [blk(['n:' + x for x in f]), 'n:-0.3'])
        case(T, 'irr', [blk(['m:' + x + ':USD' for x in f])])
        case(T, 'npv', ['n:0.1'] + ['n:' + x for x in f])
        case(T, 'npv', ['n:0.05', blk(['n:' + x for x in f])])
        case(T, 'npv', ['n:-0.5', blk(['n:' + x for x in f])])
        case(T, 'npv', ['n:0', blk(['n:' + x for x in f])])
        case(T, 'npv', ['n:0.0725', blk(['m:' + str(Decimal(x) + Decimal('0.55')) + ':USD' for x in f])])
        case(T, 'npv', ['n:0.0725', blk(['m:' + x + ':JPY' for x in f])])
    case(T, 'irr', [blk(['n:-100', 't:x', 'n:110'])])
    case(T, 'irr', [blk(['n:-100', 'e', 'n:110'])])
    case(T, 'irr', [blk(['n:-100', 'er:R_FORMULA_NA', 'n:110'])])
    case(T, 'irr', [blk(['m:-100:USD', 'n:110'])])
    case(T, 'irr', [blk(['m:-100:USD', 'm:110:EUR'])])
    case(T, 'irr', [blk(['n:-100', 'n:110']), 't:x'])
    case(T, 'irr', [blk(['n:-100', 'n:110']), 'n:1e200'])
    case(T, 'npv', ['n:-1', 'n:10', 'n:10'])
    for cost, salv, life, per, fac in [('2400', '300', '10', '1', None), ('2400', '300', '10', '2', None), ('2400', '300', '10', '10', None), ('2400', '300', '10', '3', '1.5'),
                                       ('2400', '300', '10', '2.5', None), ('2400', '300', '10', '1', '2'), ('1000', '0', '5', '1', '5'), ('1000', '0', '5', '2', '5'),
                                       ('1000', '0', '5', '1', '6'), ('1000', '100', '5', '3', '1'), ('1000', '1000', '5', '1', None), ('1000', '1500', '5', '1', None),
                                       ('-1000', '0', '5', '1', None), ('1000', '-1', '5', '1', None), ('1000', '0', '5', '0', None), ('1000', '0', '5', '6', None),
                                       ('1000', '0', '5', '0.99', None), ('1000', '0', '0', '1', None), ('1000', '0', '5', '1', '0'), ('1000', '0', '5', '1', '-2'),
                                       ('1000', '0', '1', '1', None), ('1000', '900', '3', '3', '2'), ('1000', '0', '12.5', '12.5', None), ('1e10', '1e5', '40', '17', '2.2')]:
        args = ['n:' + cost, 'n:' + salv, 'n:' + life, 'n:' + per]
        if fac:
            args.append('n:' + fac)
        case(T, 'ddb', args)
    for cost, salv, life, per in [('30000', '7500', '10', '1'), ('30000', '7500', '10', '10'), ('30000', '7500', '10', '11'), ('30000', '7500', '10', '0'), ('30000', '7500', '10', '2.5'),
                                  ('30000', '7500', '0', '1'), ('30000', '7500', '-1', '1'), ('1000', '0', '3', '1'), ('1000', '0', '3', '3'), ('0', '0', '5', '1'),
                                  ('1', '0', '3', '2')]:
        case(T, 'sln', ['n:' + cost, 'n:' + salv, 'n:' + life])
        case(T, 'syd', ['n:' + cost, 'n:' + salv, 'n:' + life, 'n:' + per])
    # money
    mons = ['m:-100:USD', 'm:1000:USD', 'm:-100.55:USD', 'm:5000:JPY', 'm:12.345:BHD', 'm:1:XXX', 'm:1:EUR', 'm:0:USD']
    for m1 in mons:
        for m2 in mons:
            case(T, 'fv', ['n:0.05', 'n:10', m1, m2])
            case(T, 'pv', ['n:0.05', 'n:10', m1, m2])
            case(T, 'pmt', ['n:0.05', 'n:10', m1, m2])
            case(T, 'nper', ['n:0.05', m1, m2, 'm:50:USD'])
            case(T, 'rate', ['n:10', m1, m2])
            case(T, 'sln', [m1, m2, 'n:5'])
            case(T, 'syd', [m1, m2, 'n:5', 'n:2'])
            case(T, 'ddb', [m1, m2, 'n:5', 'n:2'])
    for name, base in [('fv', ['n:0.05', 'n:10', 'n:-100']), ('pv', ['n:0.05', 'n:10', 'n:-100']), ('pmt', ['n:0.05', 'n:10', 'n:1000']),
                       ('nper', ['n:0.05', 'n:-100', 'n:1000']), ('rate', ['n:10', 'n:-100', 'n:700']), ('sln', ['n:1000', 'n:100', 'n:5']),
                       ('syd', ['n:1000', 'n:100', 'n:5', 'n:2']), ('ddb', ['n:1000', 'n:100', 'n:5', 'n:2'])]:
        kinds_cases(T, name, len(base), base)
    for name, base in [('fv', ['n:0.05', 'n:10', 'n:-100', 'n:0', 'n:0']), ('nper', ['n:0.05', 'n:-100', 'n:1000', 'n:0', 'n:0']), ('rate', ['n:10', 'n:-100', 'n:700', 'n:0', 'n:0', 'n:0.1'])]:
        for t in ['n:2', 'n:-1', 'n:0.5', 'e', 't:a', 'b:true']:
            a = list(base)
            a[4] = t
            case(T, name, a)
    raw(T, 'fv(0.05, 10)', '', '', '!E_FORMULA_ARITY:0:12')
    raw(T, 'npv(0.1)', '', '', '!E_FORMULA_ARITY:0:8')
    raw(T, 'irr()', '', '', '!E_FORMULA_ARITY:0:5')
    raw(T, 'sln(1, 2)', '', '', '!E_FORMULA_ARITY:0:9')
    raw(T, 'ddb(1, 2, 3, 4, 5, 6)', '', '', '!E_FORMULA_ARITY:0:21')
    raw(T, 'rate(1, 2, 3, 4, 5, 6, 7)', '', '', '!E_FORMULA_ARITY:0:25')
    raw(T, 'pmt("a", 1, 1)', '', '', '!E_FORMULA_TYPE:4:7')
    raw(T, 'npv(range(ref("a"), ref("b")), 1)', '', '', '!E_FORMULA_RANGE:4:29')
    raw(T, 'pv(range(ref("a"), ref("b")), 1, 1)', '', '', '!E_FORMULA_RANGE:3:28')


# --- fn_lookup -----------------------------------------------------------------------------------------
def build_lookup():
    T = 'fn_lookup'
    tab = blk(['n:1', 't:one', 'n:10'], ['n:3', 't:three', 'n:30'], ['n:5', 't:Five', 'n:50'], ['n:5', 't:five2', 'n:55'], ['n:9', 'e', 'n:90'])
    searches = ['n:0', 'n:1', 'n:2', 'n:3', 'n:4', 'n:5', 'n:6', 'n:9', 'n:10', 'e', 't:five', 't:x', 'b:true', 'd:3', 'm:5:USD', 'n:5.0', 'er:R_FORMULA_NA']
    for s in searches:
        for c in ['n:1', 'n:2', 'n:3', 'n:0', 'n:4', 'n:-1', 'n:1.5', 'e', 't:x']:
            case(T, 'vlookup', [s, tab, c])
            case(T, 'vlookup', [s, tab, c, 'b:false'])
            case(T, 'vlookup', [s, tab, c, 'b:true'])
            case(T, 'vlookup', [s, tab, c, 'n:0'])
            case(T, 'vlookup', [s, tab, c, 'n:2'])
    txt = blk(['t:apple', 't:Banana', 't:cherry', 't:date'], ['n:1', 'n:2', 'n:3', 'n:4'], ['t:w', 't:x', 't:y', 't:z'])
    for s in ['t:apple', 't:APPLE', 't:banana', 't:Banana', 't:c', 't:cherry', 't:zzz', 't:Aardvark', 't:', 'e', 'n:1']:
        for r in ['n:1', 'n:2', 'n:3', 'n:4']:
            case(T, 'hlookup', [s, txt, r])
            case(T, 'hlookup', [s, txt, r, 'b:false'])
            case(T, 'hlookup', [s, txt, r, 'e'])
    col = blk(['n:30'], ['n:20'], ['n:10'], ['n:10'], ['n:5'])
    row = blk(['n:1', 'n:3', 'n:3', 'n:7', 'n:9'])
    tcol = blk(['t:Apple'], ['t:banana'], ['t:Cherry'], ['n:5'], ['e'], ['er:R_FORMULA_NA'])
    for s in searches + ['t:APPLE', 't:b', 't:cherry', 't:zz']:
        for mt in ['n:1', 'n:0', 'n:-1', 'n:2', 'n:-2', 'n:0.5', 'e', 't:a']:
            case(T, 'match', [s, col, mt])
            case(T, 'match', [s, row, mt])
            case(T, 'match', [s, tcol, mt])
        case(T, 'match', [s, row])
        case(T, 'match', [s, col])
        case(T, 'match', [s, blk(['n:3'])])
        case(T, 'match', [s, tab, 'n:0'])
    for r in ['e', 'n:0', 'n:1', 'n:2', 'n:5', 'n:6', 'n:-1', 'n:1.9', 't:x', 'b:true', 'er:R_FORMULA_NA']:
        for c in ['e', 'n:0', 'n:1', 'n:2', 'n:3', 'n:4', 'n:-1']:
            for blk_ in [tab, col, row, blk(['n:7'])]:
                case(T, 'index', [blk_, r, c])
            case(T, 'index', [tab, r, c, 'n:1'])
            case(T, 'index', [tab, r, c, 'n:2'])
            case(T, 'index', [tab, r, c, 'n:0'])
        for blk_ in [tab, col, row, blk(['n:7'])]:
            case(T, 'index', [blk_, r])
    for blk_ in [tab, col, row, blk(['n:7'])]:
        case(T, 'index', [blk_])
        case(T, 'rows', [blk_])
        case(T, 'columns', [blk_])
    case(T, 'rows', [blk(['n:1', 'n:2'], ['n:3'])])
    case(T, 'columns', [blk(['n:1', 'n:2'], ['n:3'])])
    case(T, 'index', [blk(['n:1', 'n:2'], ['n:3']), 'n:2', 'n:2'])
    case(T, 'index', [blk(['n:1', 'n:2'], ['n:3']), 'n:2', 'n:1'])
    raw(T, 'vlookup(1, range(ref("a"), ref("b")), 1)', '', '', 'er:R_FORMULA_REF')
    raw(T, 'match(1, range(ref("a"), ref("b")))', '', '', 'er:R_FORMULA_REF')
    raw(T, 'index(range(ref("a"), ref("b")), 1, 1)', '', '', 'er:R_FORMULA_REF')
    raw(T, 'rows(range(ref("a"), ref("b")))', '', '', 'er:R_FORMULA_REF')
    raw(T, 'columns(range(ref("a"), ref("b")))', '', '', 'er:R_FORMULA_REF')
    raw(T, 'columns(1)', '', '', '!E_FORMULA_RANGE:8:9')
    raw(T, 'rows()', '', '', '!E_FORMULA_ARITY:0:6')
    raw(T, 'vlookup(1, 2, 3)', '', '', '!E_FORMULA_RANGE:11:12')
    raw(T, 'match(1, range(ref("a"), ref("b")), "x")', '', '', '!E_FORMULA_TYPE:0:0') if False else None
    raw(T, 'index(range(ref("a"), ref("b")), "x")', '', '', '!E_FORMULA_TYPE:0:0') if False else None
    raw(T, 'vlookup(range(ref("a"), ref("b")), range(ref("c"), ref("d")), 1)', '', 'n:1|n:2', 'er:R_FORMULA_TYPE') if False else None
    raw(T, 'match(1, range(ref("a"), ref("b")), 1, 1)', '', '', '!E_FORMULA_ARITY:0:0') if False else None
    raw(T, 'index(range(ref("a"), ref("b")), 1, 1, 1, 1)', '', '', '!E_FORMULA_ARITY:0:46')
    raw(T, 'hlookup(1, range(ref("a"), ref("b")))', '', '', '!E_FORMULA_ARITY:0:37')


# --- fn_spec: the worked examples of the specification text ------------------------------------------
def build_spec():
    T = 'fn_spec'
    S = lambda sec, fnname, src_, values, blocks, expected, note='': raw(T, src_, values, blocks, expected, f'6.{sec} {fnname}{": " + note if note else ""}')
    # 6.13.34 VALUE: "VALUE("2:00") is the same as 2/24"
    raw(T, 'value("2:00")', '', '', 'n:' + fmt(div(Decimal(2), Decimal(24))), '6.13.34 VALUE: VALUE("2:00") is the same as 2/24')
    raw(T, 'value("2:00") == 2 / 24', '', '', 'b:true', '6.13.34 VALUE: VALUE("2:00") is the same as 2/24')
    # Table 20: accepted en_US formats (the inputs the table lists; the serial numbers are days since 1970-01-01)
    for t, y, m, d in [('5/21/2006', 2006, 5, 21), ('5/21/06', 2006, 5, 21), ('5-21-2006', 2006, 5, 21), ('Oct 29, 2006', 2006, 10, 29),
                       ('29 Oct 2006', 2006, 10, 29), ('October 29, 2006', 2006, 10, 29), ('29 October 2006', 2006, 10, 29)]:
        raw(T, f'value({lit(t)})', '', '', f'n:{civil_days(y, m, d)}', f'6.13.34 VALUE Table 20: {t} (the table gives the format, the number is days since 1970-01-01)')
    # ODD(0) is 1 by definition
    raw(T, 'odd(0)', '', '', 'n:1', '6.16.44 ODD: By definition, ODD(0) is 1')
    # FACT: F(0) = F(1) = 1
    raw(T, 'fact(0)', '', '', 'n:1', '6.16.32 FACT: F(0) = F(1) = 1')
    raw(T, 'fact(1)', '', '', 'n:1', '6.16.32 FACT: F(0) = F(1) = 1')
    # T(5) produces an empty string, not "5"
    raw(T, 't(5)', '', '', 't:', '6.20.22 T: T(5) produces an empty string, not "5"')
    # VARP: if only one number is provided, returns 0
    raw(T, 'varp(5)', '', '', 'n:0', '6.18.84 VARP: If only one number is provided, returns 0')
    # COUNTBLANK: a cell with numeric value zero is not blank
    raw(T, 'countblank(range(ref("a"), ref("b")))', '', 'n:0,e', 'n:1', '6.13.8 COUNTBLANK: A cell with numeric value zero (0) is not blank')
    # ISERR / ISERROR / ISNA with #N/A; ISERR(X) is IF(ISNA(X), FALSE(), ISERROR(X)); ISNONTEXT(X) is NOT(ISTEXT(X))
    for v in ['er:R_FORMULA_NA', 'er:R_DIV_ZERO', 'n:1', 't:x', 'e']:
        raw(T, 'iserr(ref("x"))', f'x={v}', '', show(('b', v.startswith('er') and v != 'er:R_FORMULA_NA')), '6.13.15 ISERR: returns FALSE if given #N/A')
        raw(T, 'iserr(ref("x")) == if(isna(ref("x")), false, iserror(ref("x")))', f'x={v}', '', 'b:true', '6.13.15 ISERR( X ) is the same as IF(ISNA(X), FALSE(), ISERROR(X))')
        raw(T, 'iserror(ref("x"))', f'x={v}', '', show(('b', v.startswith('er'))), '6.13.16 ISERROR: returns TRUE if given #N/A')
        raw(T, 'isnontext(ref("x")) == not istext(ref("x"))', f'x={v}', '', 'b:true', '6.13.21 ISNONTEXT( X ) is equivalent to NOT(ISTEXT( X ))')
    # ISNUMBER(TRUE()): the specification allows an evaluator without a distinct Logical type to return TRUE; version 1 has one
    raw(T, 'isnumber(true())', '', '', 'b:false', '6.15.9 TRUE: if ISNUMBER(TRUE()) is TRUE then TRUE shall have the value 1; version 1 has a distinct Logical type, so ISNUMBER(TRUE()) is FALSE (6.13.22 allows it)')
    # AND(12;10) produces TRUE, not 8 (6.15.1): a number is not a condition in version 1
    raw(T, 'and(12, 10)', '', '', '!E_FORMULA_TYPE:4:6', '6.15.1 Logical Functions: AND(12;10) produces TRUE; version 1 takes bools only, so R_FORMULA_TYPE (variance)')
    # MID(T;1;Length) is LEFT(T;Length); LEFT of "" or with Length 0 is ""; REPLACE equals LEFT & New & MID
    for t in ['', 'hello', 'héllo wörld']:
        for n in [0, 1, 3, 20]:
            raw(T, f'mid({lit(t)}, 1, {n}) == left({lit(t)}, {n})', '', '', 'b:true', '6.20.15 MID: MID(T;1;Length) produces the same results as LEFT(T;Length)')
        raw(T, f'left({lit(t)}, 0)', '', '', 't:', '6.20.12 LEFT: if T is empty or Length is 0, LEFT returns the empty string')
    for t, s, n in [('abcdef', 2, 3), ('abcdef', 1, 0), ('abcdef', 7, 2), ('abcdef', 3, 100), ('', 1, 1), ('héllo', 2, 1)]:
        raw(T, f'replace({lit(t)}, {s}, {n}, "XY") == left({lit(t)}, {s} - 1) + "XY" + mid({lit(t)}, {s} + {n}, len({lit(t)}))', '', '', 'b:true',
            '6.20.17 REPLACE: REPLACE(T;Start;Len;New) is the same as LEFT(T;Start-1) & New & MID(T;Start+Len;LEN(T))')
    # WEEKDAY Table 6: the ten numberings of the seven days. 2024-01-07 is a Sunday.
    table6 = {1: [1, 2, 3, 4, 5, 6, 7], 2: [7, 1, 2, 3, 4, 5, 6], 3: [6, 0, 1, 2, 3, 4, 5], 11: [7, 1, 2, 3, 4, 5, 6], 12: [6, 7, 1, 2, 3, 4, 5],
              13: [5, 6, 7, 1, 2, 3, 4], 14: [4, 5, 6, 7, 1, 2, 3], 15: [3, 4, 5, 6, 7, 1, 2], 16: [2, 3, 4, 5, 6, 7, 1], 17: [1, 2, 3, 4, 5, 6, 7]}
    days_ = ['Sunday', 'Monday', 'Tuesday', 'Wednesday', 'Thursday', 'Friday', 'Saturday']
    sunday = civil_days(2024, 1, 7)
    for t, vals_ in table6.items():
        for i, dname in enumerate(days_):
            raw(T, f'weekday(ref("d"), {t})', f'd=d:{sunday + i}', '', f'n:{vals_[i]}', f'6.10.21 WEEKDAY Table 6: type {t}, {dname}')
    # DATE: fractional values are truncated; month > 12 and day > days of month roll over
    raw(T, 'date(2024.9, 1.9, 1.9)', '', '', f'd:{civil_days(2024, 1, 1)}', '6.10.2 DATE: Fractional values are truncated')
    raw(T, 'date(2024, 14, 1)', '', '', f'd:{civil_days(2025, 2, 1)}', '6.10.2 DATE: Month > 12 rolls over the date')
    raw(T, 'date(2024, 2, 31)', '', '', f'd:{civil_days(2024, 3, 2)}', '6.10.2 DATE: Day > days of Month rolls over the date')
    # TIME: (Hours*3600 + Minutes*60 + Seconds) / 86400; the parameters are not limited to 0..24, 0..59, 0..60
    raw(T, 'time(36, 90, 120)', '', '', 'n:' + fmt(div(Decimal(36 * 3600 + 90 * 60 + 120), Decimal(86400))), '6.10.18 TIME: Hours, Minutes and Seconds may be any number')
    # HOUR/MINUTE/SECOND equations
    raw(T, 'hour(0.75)', '', '', 'n:18', '6.10.11 HOUR: Hour = INT(DayFraction * 24)')
    raw(T, 'minute(0.76)', '', '', 'n:' + str((secs_of(Decimal('0.76')) % 3600 - secs_of(Decimal('0.76')) % 60) // 60), '6.10.13 MINUTE: Minute = (MOD(ROUND(T * 86400); 3600) - Second) / 60')
    raw(T, 'second(0.7600001)', '', '', 'n:' + str(secs_of(Decimal('0.7600001')) % 60), '6.10.17 SECOND: Second = MOD(ROUND(T * 86400); 60) (rounds to the nearest second)')
    # MIN with no numbers is zero; AVERAGE and STDEV with too few numbers are errors; MAX of non-numbers
    raw(T, 'min(range(ref("a"), ref("b")))', '', 't:x,e', 'n:0', '6.18.48 MIN: Returns zero if no numbers are provided in the list')
    raw(T, 'average(range(ref("a"), ref("b")))', '', 't:x,e', 'er:R_DIV_ZERO', '6.18.3 AVERAGE: Constraints: at least one Number; returns an Error if no Numbers provided')
    raw(T, 'stdev(1)', '', '', 'er:R_DIV_ZERO', '6.18.72 STDEV: Returns an Error if less than two Numbers are provided')
    raw(T, 'var(1)', '', '', 'er:R_DIV_ZERO', '6.18.82 VAR: Returns an Error if less than two Numbers are provided')
    raw(T, 'stdevp(range(ref("a"), ref("b")))', '', 't:x', 'er:R_DIV_ZERO', '6.18.74 STDEVP: COUNT(N) >= 1')
    # COUNT/COUNTA: counts, errors are not propagated; an empty string is not blank
    raw(T, 'count(range(ref("a"), ref("b")))', '', 'n:1,er:R_FORMULA_NA,t:x,e', 'n:1', '6.13.6 COUNT: Only numbers in references are counted; does not propagate Error values')
    raw(T, 'counta(range(ref("a"), ref("b")))', '', 'n:1,er:R_FORMULA_NA,t:,e', 'n:3', '6.13.7 COUNTA: Errors and the empty string are not blank')
    # criteria: "=0" does not match empty cells; "<>" matches empty cells; "=" matches empty cells
    raw(T, 'countif(range(ref("a"), ref("b")), "=0")', '', 'n:0,e,n:1', 'n:1', '4.11.8 Criterion: Note: "=0" does not match empty cells')
    raw(T, 'countif(range(ref("a"), ref("b")), "<>1")', '', 'n:0,e,n:1', 'n:2', '4.11.8 Criterion: <> with a value matches any cell content except the value, including empty cells')
    raw(T, 'countif(range(ref("a"), ref("b")), "=")', '', 'n:0,e,n:1', 'n:1', '4.11.8 Criterion: = with an empty value matches empty cells')
    raw(T, 'countif(range(ref("a"), ref("b")), "<>")', '', 'n:0,e,n:1', 'n:2', '4.11.8 Criterion: <> with an empty value matches non-empty cells')
    # case sensitivity and whole-cell matching of criteria (HOST-CASE-SENSITIVE, HOST-SEARCH-CRITERIA-MUST-APPLY-TO-WHOLE-CELL)
    raw(T, 'countif(range(ref("a"), ref("b")), "apple")', '', 't:apple,t:Apple,t:pineapple', 'n:1', '3.4 HOST settings: case-sensitive, whole cell, no wildcards')
    # DCOUNT without a field counts the records
    raw(T, 'dcount(range(ref("a"), ref("b")), range(ref("c"), ref("d")))', '', 't:k,t:v/t:a,n:1/t:b,t:x/t:a,n:2|t:k/t:a', 'n:2', '6.9.3 DCOUNT: If the Field argument is omitted, DCOUNT returns the count of all records that satisfy the criteria')
    # CHOOSE-like INDEX: 2-D
    raw(T, 'index(range(ref("a"), ref("b")), 2, 1)', '', 'n:1,n:2/n:3,n:4', 'n:3', '6.14.6 INDEX: the value at the given Row and Column, numbered from 1')
    raw(T, 'index(range(ref("a"), ref("b")), 3, 1)', '', 'n:1,n:2/n:3,n:4', 'er:R_FORMULA_NUM', '6.14.6 INDEX: a Row greater than the dimension is an Error')
    raw(T, 'match(5, range(ref("a"), ref("b")), 1)', '', 'n:1,n:3,n:5,n:5,n:9', 'n:4', '6.14.9 MATCH: MatchType 1: from a sequence of identical values <= Search the last value is taken')
    raw(T, 'match(5, range(ref("a"), ref("b")), -1)', '', 'n:9,n:5,n:5,n:3,n:1', 'n:3', '6.14.9 MATCH: MatchType -1: from a sequence of identical values >= Search the last value is taken')
    raw(T, 'match(1, range(ref("a"), ref("b")), 0)', '', 't:x,t:1', 'er:R_FORMULA_NA', '6.14.9 MATCH: If Search is of type Number and the value found is of type Text, the #N/A Error is returned')
    raw(T, 'vlookup("x", range(ref("a"), ref("b")), 2)', '', 'n:1,n:2/n:3,n:4', 'er:R_FORMULA_NA', '6.14.12 VLOOKUP: If Lookup is of type Text and the value found is of type Number, the #N/A Error is returned')
    raw(T, 'vlookup(4, range(ref("a"), ref("b")), 2)', '', 'n:1,t:a/n:3,t:b/n:5,t:c', 't:b', '6.14.12 VLOOKUP: if none is found the largest entry less than Lookup is taken as a match')
    raw(T, 'vlookup(0, range(ref("a"), ref("b")), 2)', '', 'n:1,t:a/n:3,t:b', 'er:R_FORMULA_NA', '6.14.12 VLOOKUP: if there is no data less than or equal to Lookup, #N/A')
    raw(T, 'hlookup(4, range(ref("a"), ref("b")), 2)', '', 'n:1,n:3,n:5/t:a,t:b,t:c', 't:b', '6.14.5 HLOOKUP: the same rule over the first row')
    raw(T, 'match("b", range(ref("a"), ref("b")), 0)', '', 't:A,t:B,t:C', 'n:2', '6.14.9 MATCH: For Text the comparison is case-insensitive')
    raw(T, 'vlookup("b", range(ref("a"), ref("b")), 2, false)', '', 't:A,n:1/t:B,n:2', 'er:R_FORMULA_NA', '6.14.12 VLOOKUP: silent on case; HOST-CASE-SENSITIVE is true (variance from MATCH)')
    # DDB / SLN / SYD / NPV: the formulas of the specification
    raw(T, 'sln(30000, 7500, 10)', '', '', 'n:2250', '6.12.45 SLN: straight-line depreciation; the section gives no equation, (Cost - Salvage) / LifeTime is the definition (not a stated example)')
    raw(T, 'syd(30000, 7500, 10, 1)', '', '', 'n:' + fmt(div(mul(mul(Decimal(22500), Decimal(10)), Decimal(2)), Decimal(110))), '6.12.46 SYD: (Cost - Salvage) * (LifeTime + 1 - Period) * 2 / ((LifeTime + 1) * LifeTime)')
    raw(T, 'ddb(2400, 300, 10, 1)', '', '', 'n:480', '6.12.14 DDB: the algorithm for non-integer Period, first period: oldValue = Cost, newValue = Cost * (1 - rate), rate = DeclinationFactor / LifeTime')
    raw(T, 'npv(0.1, 110)', '', '', 'n:100', '6.12.30 NPV: sum of Values(i) / (1 + Rate)^i')
    raw(T, 'fv(0, 10, -100)', '', '', 'n:1000', '6.12.20 FV: solves the equation of 6.12.41 PV; with Rate 0 that is Fv = -Pv - Payment * Nper')
    raw(T, 'pv(0, 10, -100, 50)', '', '', 'n:950', '6.12.41 PV: If Rate is 0, PV = -Fv - Payment * Nper')
    raw(T, 'pmt(0, 10, 1000)', '', '', 'n:-100', '6.12.36 PMT: If Rate is 0, Pv = -Fv - PMT * Nper')
    raw(T, 'nper(0, -100, 1000)', '', '', 'n:10', '6.12.29 NPER: If Rate is 0, Pv = -Fv - Payment * NPER')
    # DEGREES / RADIANS equations
    raw(T, 'degrees(pi())', '', '', 'n:180', '6.16.25 DEGREES: N * 180 / pi')
    raw(T, 'radians(180)', '', '', 'n:' + fmt(div(mul(Decimal(180), PI), Decimal(180))), '6.16.49 RADIANS: N * PI() / 180')
    # EVEN / ODD signs; ROUND away from zero; TRUNC toward zero; INT toward minus infinity
    raw(T, 'even(-1.5)', '', '', 'n:-2', '6.16.30 EVEN: the even integer whose sign is the same as N and whose absolute value is >= |N|')
    raw(T, 'odd(-1.5)', '', '', 'n:-3', '6.16.44 ODD: the odd integer whose sign is the same as N and whose absolute value is >= |N|')
    raw(T, 'round(2.5)', '', '', 'n:3', '6.17.5 ROUND: If X is halfway between the two nearest values, the result rounds away from zero')
    raw(T, 'round(-2.5)', '', '', 'n:-3', '6.17.5 ROUND: halfway rounds away from zero')
    raw(T, 'round(1234.5678, -2)', '', '', 'n:1200', '6.17.5 ROUND: If Digits is negative, round to the left of the decimal point by -Digits places')
    raw(T, 'int(-2.5)', '', '', 'n:-3', '6.17.2 INT: Rounding is towards negative infinity')
    raw(T, 'trunc(-2.5)', '', '', 'n:-2', '6.17.8 TRUNC: If B is zero, or absent, truncate to an integer')
    raw(T, 'mod(-7, 3)', '', '', 'n:2', '6.16.42 MOD: The remainder has the same sign as B')
    raw(T, 'mod(7, -3)', '', '', 'n:-2', '6.16.42 MOD: The remainder has the same sign as B')
    raw(T, 'log(100)', '', '', 'n:2', '6.16.40 LOG: if the base is not specified, the logarithm base 10 is returned')
    raw(T, 'proper("hello wORLD")', '', '', 't:Hello World', '6.20.16 PROPER: a letter preceded by a non-letter (or first) is uppercased, a letter preceded by a letter is lowercased')
    raw(T, 'trim("  a   b  ")', '', '', 't:a b', '6.20.24 TRIM: remove leading and trailing spaces, replace internal multiple spaces with a single space')
    raw(T, 'upper("abc xyz")', '', '', 't:ABC XYZ', '6.20.27 UPPER: All Evaluators shall convert a-z to A-Z')
    raw(T, 'lower("ABC XYZ")', '', '', 't:abc xyz', '6.20.14 LOWER: All Evaluators shall convert A-Z to a-z')
    raw(T, 'exact("a", "A")', '', '', 'b:false', '6.20.8 EXACT: equal, including case')
    raw(T, 'substitute("aXbXc", "X", "-", 2)', '', '', 't:aXb-c', '6.20.21 SUBSTITUTE: only the Which-th occurrence is replaced')
    raw(T, 'substitute("abc", "", "-")', '', '', 't:abc', '6.20.21 SUBSTITUTE: if Old has length 0, the value of T is returned')
    raw(T, 'rept("ab", 0)', '', '', 't:', '6.20.18 REPT: if Count is zero, an empty string is returned')
    raw(T, 'rept("ab", -1)', '', '', 'er:R_FORMULA_NUM', '6.20.18 REPT: If Count < 0, the result is Error')
    raw(T, 'left("abc", -1)', '', '', 'er:R_FORMULA_NUM', '6.20.12 LEFT: if Length < 0, an Error is returned')
    raw(T, 'find("c", "abc")', '', '', 'n:3', '6.20.9 FIND: the character position where Search is first found, from 1')
    raw(T, 'find("C", "abc")', '', '', 'er:R_FORMULA_NA', '6.20.9 FIND: case-sensitive; an Error if the text is not found')
    raw(T, 'len("héllo")', '', '', 'n:5', '6.20.13 LEN: the number of characters (not bytes)')
    raw(T, 'sqrt(-1)', '', '', 'er:R_FORMULA_NUM', '6.16.58 SQRT: an Error if given a negative number')
    raw(T, 'ln(0)', '', '', 'er:R_FORMULA_NUM', '6.16.39 LN: X > 0')
    raw(T, 'mod(5, 0)', '', '', 'er:R_DIV_ZERO', '6.16.42 MOD: B != 0')
    raw(T, 'acos(2)', '', '', 'er:R_FORMULA_NUM', '6.16.3 ACOS: -1 <= N <= 1')
    raw(T, 'fact(-1)', '', '', 'er:R_FORMULA_NUM', '6.16.32 FACT: F >= 0')
    raw(T, 'atan2(0, 0)', '', '', 'er:R_FORMULA_NUM', '6.16.10 ATAN2: ATAN2(0;0) is implementation-defined (Error)')
    raw(T, 'na()', '', '', 'er:R_FORMULA_NA', '6.13.27 NA: returns the Error #N/A')
    raw(T, 'n(true)', '', '', 'n:1', '6.13.26 N: If X is of type Logical, 1 is returned if TRUE else 0')
    raw(T, 'n(false)', '', '', 'n:0', '6.13.26 N: If X is of type Logical, 1 is returned if TRUE else 0')
    raw(T, 'product(range(ref("a"), ref("b")))', '', 'n:2,t:x,n:3', 'n:6', '6.16.47 PRODUCT: the product of the Numbers (and only the Numbers, i.e., not Text inside ranges)')
    raw(T, 'sum(range(ref("a"), ref("b")), 1)', '', 'n:2,t:x,n:3', 'n:6', '6.16.61 SUM: Adds Numbers (and only Numbers) together')
    raw(T, 'columns(range(ref("a"), ref("b")))', '', 'n:1,n:2,n:3/n:4,n:5,n:6', 'n:3', '6.13.5 COLUMNS: the number of columns in the range')
    raw(T, 'rows(range(ref("a"), ref("b")))', '', 'n:1,n:2,n:3/n:4,n:5,n:6', 'n:2', '6.13.30 ROWS: the number of rows in the range')


def main():
    build_math()
    build_info()
    build_text()
    build_date()
    build_stats()
    build_finance()
    build_lookup()
    build_spec()
    for name, lines in TABLES.items():
        with open(name + '.tsv', 'w') as f:
            f.write('\n'.join(lines) + '\n')
        print(name, len(lines), file=sys.stderr)
    print('skipped (scalar where a range is required):', len(SKIPPED), file=sys.stderr)


main()
