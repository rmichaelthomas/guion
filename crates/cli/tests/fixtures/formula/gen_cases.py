#!/usr/bin/env python3
"""Writes the expected values of the std:formula tests (ops.tsv, sums.tsv, flow.tsv, money.tsv) with
Python's decimal module as the arithmetic oracle (Context(prec=34, rounding=ROUND_HALF_EVEN,
Emin=-6143, Emax=6144)) and the kind rules of language/stdlib/formula.gu's header, written here
independently of the Guion code. The ISO 4217 minor units are read from language/stdlib/currency_data.gu
(generated from the pinned SIX list). Run: python3 -I gen_cases.py  (from this directory).

Value notation (inputs and expected): e (empty), n:2.5, t:text, b:true, d:100 (a date, in days),
m:12.5:USD (money), er:R_FORMULA_NA (an error). A case line is
source TAB values TAB blocks TAB expected, values being key=value;key=value and blocks being
row/row with cells separated by commas (a block per range, separated by |). A compile error is
expected as !CODE:start:end.
"""
import re
import sys
from decimal import Decimal, Context, ROUND_HALF_EVEN, ROUND_FLOOR, localcontext, DivisionByZero, InvalidOperation, Overflow

CTX = Context(prec=34, rounding=ROUND_HALF_EVEN, Emin=-6143, Emax=6144)
BIG = Context(prec=2000, rounding=ROUND_HALF_EVEN, Emin=-999999, Emax=999999)

src = open('../../../../../language/stdlib/currency_data.gu').read()
MINOR = {m.group(1): int(m.group(2)) for m in re.finditer(r'"([A-Z]{3})":\s*return Some\((\d+)\)', src)}
assert len(MINOR) == 165, len(MINOR)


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


def num_op(op, a, b):
    """+ - * / // % on two Decimals with the module's rules: one rounding to 34 digits."""
    try:
        if op == '+':
            return ('n', CTX.add(a, b))
        if op == '-':
            return ('n', CTX.subtract(a, b))
        if op == '*':
            return ('n', CTX.multiply(a, b))
        if b == 0:
            return err('R_DIV_ZERO')
        if op == '/':
            return ('n', CTX.divide(a, b))
        q = BIG.divide_int(a, b)
        r = BIG.subtract(a, BIG.multiply(q, b))
        if r != 0 and (r < 0) != (b < 0):
            q = BIG.subtract(q, 1)
            r = BIG.add(r, b)
        if len(q.as_tuple().digits) > 34 and q != 0:
            return err('R_DECIMAL_OVERFLOW')
        if op == '//':
            return ('n', CTX.plus(q))
        return ('n', CTX.plus(r))
    except Overflow:
        return err('R_DECIMAL_OVERFLOW')


def adopt_arith(v, other, op):
    if v[0] != 'e':
        return v
    if other[0] == 't' and op == '+':
        return ('t', '')
    if other[0] == 'm' and op in '+-' and op != '':
        return ('m', Decimal(0), other[2])
    return ('n', Decimal(0))


def round_money(d, code):
    q = Decimal(1).scaleb(-MINOR[code])
    return ('m', BIG.quantize(d, q) if False else d.quantize(q, rounding=ROUND_HALF_EVEN, context=BIG), code)


def arith(op, l0, r0):
    if l0[0] == 'er':
        return l0
    if r0[0] == 'er':
        return r0
    l = adopt_arith(l0, r0, op)
    r = adopt_arith(r0, l0, op)
    lk, rk = l[0], r[0]
    if lk == 'n' and rk == 'n':
        return num_op(op, l[1], r[1])
    if lk == 't' and rk == 't' and op == '+':
        return ('t', l[1] + r[1])
    if lk == 'm' or rk == 'm':
        for v in (l, r):
            if v[0] == 'm' and v[2] not in MINOR:
                return err('R_FORMULA_CURRENCY')
        if lk == 'm' and rk == 'm':
            if l[2] != r[2]:
                return err('R_FORMULA_CURRENCY')
            if op in '+-' and op in ('+', '-'):
                x = num_op(op, l[1], r[1])
                return ('m', x[1], l[2]) if x[0] == 'n' else x
            if op == '/':
                return num_op('/', l[1], r[1])
            return err('R_FORMULA_TYPE')
        if lk == 'm' and rk == 'n' and op in ('*', '/'):
            x = num_op(op, l[1], r[1])
            return round_money(x[1], l[2]) if x[0] == 'n' else x
        if lk == 'n' and rk == 'm' and op == '*':
            x = num_op(op, l[1], r[1])
            return round_money(x[1], r[2]) if x[0] == 'n' else x
        return err('R_FORMULA_TYPE')
    if lk == 'd' and rk == 'n' and op in ('+', '-'):
        if r[1] != r[1].to_integral_value():
            return err('R_FORMULA_NUM')
        x = num_op(op, l[1], r[1])
        return ('d', x[1])
    if lk == 'd' and rk == 'd' and op == '-':
        return num_op('-', l[1], r[1])
    return err('R_FORMULA_TYPE')


def adopt_cmp(v, other):
    if v[0] != 'e':
        return v
    k = other[0]
    if k == 't':
        return ('t', '')
    if k == 'b':
        return ('b', False)
    if k == 'm':
        return ('m', Decimal(0), other[2])
    if k == 'd':
        return ('d', Decimal(0))
    return ('n', Decimal(0))


def compare(op, l0, r0):
    if l0[0] == 'er':
        return l0
    if r0[0] == 'er':
        return r0
    l = adopt_cmp(l0, r0)
    r = adopt_cmp(r0, l0)
    if l[0] != r[0]:
        return err('R_FORMULA_TYPE')
    k = l[0]
    if k in ('n', 'd'):
        a, b = l[1], r[1]
    elif k == 't':
        a, b = [ord(c) for c in l[1]], [ord(c) for c in r[1]]
    elif k == 'b':
        a, b = int(l[1]), int(r[1])
    elif k == 'm':
        if l[2] not in MINOR or r[2] not in MINOR or l[2] != r[2]:
            return err('R_FORMULA_CURRENCY')
        a, b = l[1], r[1]
    else:
        a, b = 0, 0
    res = {'==': a == b, '!=': a != b, '<': a < b, '<=': a <= b, '>': a > b, '>=': a >= b}[op]
    return ('b', res)


def logic(op, l, r):
    def side(v):
        if v[0] == 'er':
            return v
        if v[0] == 'e':
            return ('b', False)
        if v[0] == 'b':
            return v
        return err('R_FORMULA_TYPE')
    a = side(l)
    if a[0] == 'er':
        return a
    if op == 'and' and not a[1]:
        return ('b', False)
    if op == 'or' and a[1]:
        return ('b', True)
    b = side(r)
    if b[0] == 'er':
        return b
    return ('b', b[1])


def binary(op, l, r):
    if op in ('and', 'or'):
        return logic(op, l, r)
    if op in ('==', '!=', '<', '<=', '>', '>='):
        return compare(op, l, r)
    return arith(op, l, r)


def unary(op, v):
    if v[0] == 'er':
        return v
    if op == '-':
        if v[0] == 'n':
            return ('n', -v[1])
        if v[0] == 'e':
            return ('n', Decimal(0))
        if v[0] == 'm':
            return err('R_FORMULA_CURRENCY') if v[2] not in MINOR else ('m', -v[1], v[2])
        return err('R_FORMULA_TYPE')
    if v[0] == 'b':
        return ('b', not v[1])
    if v[0] == 'e':
        return ('b', True)
    return err('R_FORMULA_TYPE')


def enc(spec):
    return spec


SAMPLES = ['e', 'n:7', 'n:2.5', 'n:0', 't:ab', 't:b', 'b:true', 'b:false', 'd:100', 'd:50',
           'm:12.50:USD', 'm:3:EUR', 'm:7:USD', 'm:5:JPY', 'm:1:XXX', 'er:R_FORMULA_NA']


def line(source, values, blocks, expected):
    vs = ';'.join(f'{k}={v}' for k, v in values)
    return '\t'.join([source, vs, blocks, expected])


def write(name, lines):
    with open(name, 'w') as f:
        f.write('\n'.join(lines) + '\n')
    print(name, len(lines), file=sys.stderr)


def main():
    ops = []
    for op in ['+', '-', '*', '/', '//', '%', '==', '!=', '<', '<=', '>', '>=', 'and', 'or']:
        for a in SAMPLES:
            for b in SAMPLES:
                r = binary(op, parse(a), parse(b))
                ops.append(line(f'ref("l") {op} ref("r")', [('l', a), ('r', b)], '', show(r)))
    for a in SAMPLES:
        ops.append(line('-ref("v")', [('v', a)], '', show(unary('-', parse(a)))))
        ops.append(line('not ref("v")', [('v', a)], '', show(unary('not', parse(a)))))
        ops.append(line('not(ref("v"))', [('v', a)], '', show(unary('not', parse(a)))))
    write('ops.tsv', ops)

    # arithmetic values at the edges of the context, through the same operators
    nums = ['0', '1', '-1', '0.1', '0.2', '3', '7', '12.5', '100', '1e3', '1e-5', '123456789012345678901234567890123',
            '9999999999999999999999999999999999', '1234567890123456789012345678901234', '0.0000000000000000000000000000000001',
            '-17', '17', '5', '-5', '1e6144', '9.999999999999999999999999999999999e6144', '1e-6143']
    nops = []
    for op in ['+', '-', '*', '/', '//', '%']:
        for a in nums:
            for b in nums:
                if op in ('//', '%') and ('6144' in a + b or '6143' in a + b):
                    continue  # quotients beyond the oracle's exact context; covered by the decimal tests
                r = num_op(op, Decimal(a), Decimal(b))
                nops.append(line(f'ref("l") {op} ref("r")', [('l', 'n:' + a), ('r', 'n:' + b)], '', show(r)))
    for op in ['==', '!=', '<', '<=', '>', '>=']:
        for a in nums:
            for b in nums:
                x, y = Decimal(a), Decimal(b)
                r = {'==': x == y, '!=': x != y, '<': x < y, '<=': x <= y, '>': x > y, '>=': x >= y}[op]
                nops.append(line(f'ref("l") {op} ref("r")', [('l', 'n:' + a), ('r', 'n:' + b)], '', show(('b', r))))
    write('numbers.tsv', nops)

    # money
    mops = []
    amounts = ['0', '10', '10.005', '12.345', '0.125', '99.99', '1234.5678', '-3.5', '-0.005', '2.675']
    factors = ['3', '0.1', '1.005', '-2', '0.333333333333', '1e3', '0.5', '1.5', '2.5', '7']
    for code in ['USD', 'JPY', 'BHD', 'EUR']:
        for a in amounts:
            for f in factors:
                for op in ['*', '/']:
                    r = arith(op, ('m', Decimal(a), code), ('n', Decimal(f)))
                    mops.append(line(f'ref("m") {op} ref("n")', [('m', f'm:{a}:{code}'), ('n', 'n:' + f)], '', show(r)))
                r = arith('*', ('n', Decimal(f)), ('m', Decimal(a), code))
                mops.append(line('ref("n") * ref("m")', [('m', f'm:{a}:{code}'), ('n', 'n:' + f)], '', show(r)))
        for a in amounts:
            for b in amounts:
                for op in ['+', '-', '/']:
                    r = arith(op, ('m', Decimal(a), code), ('m', Decimal(b), code))
                    mops.append(line(f'ref("l") {op} ref("r")', [('l', f'm:{a}:{code}'), ('r', f'm:{b}:{code}')], '', show(r)))
    write('money.tsv', mops)

    # dates
    dops = []
    for a in ['0', '19000', '-5', '100']:
        for b in ['0', '1', '30', '-7', '2.5', '19000']:
            for op in ['+', '-']:
                r = arith(op, ('d', Decimal(a)), ('n', Decimal(b)))
                dops.append(line(f'ref("l") {op} ref("r")', [('l', 'd:' + a), ('r', 'n:' + b)], '', show(r)))
        for b in ['0', '100', '-3', '19000']:
            r = arith('-', ('d', Decimal(a)), ('d', Decimal(b)))
            dops.append(line('ref("l") - ref("r")', [('l', 'd:' + a), ('r', 'd:' + b)], '', show(r)))
            for op in ['<', '<=', '>', '>=', '==', '!=']:
                r = compare(op, ('d', Decimal(a)), ('d', Decimal(b)))
                dops.append(line(f'ref("l") {op} ref("r")', [('l', 'd:' + a), ('r', 'd:' + b)], '', show(r)))
    write('dates.tsv', dops)

    # text: scalar-value order, case sensitivity
    texts = ['', 'a', 'A', 'ab', 'b', 'B', 'abc', 'é', 'z', 'Z', 'éa']
    tops = []
    for a in ['a', 'A', 'ab', 'b', 'B', 'abc', 'z', 'Z']:
        for b in ['a', 'A', 'ab', 'b', 'B', 'abc', 'z', 'Z']:
            for op in ['==', '!=', '<', '<=', '>', '>=']:
                r = compare(op, ('t', a), ('t', b))
                tops.append(line(f'ref("l") {op} ref("r")', [('l', 't:' + a), ('r', 't:' + b)], '', show(r)))
            tops.append(line('ref("l") + ref("r")', [('l', 't:' + a), ('r', 't:' + b)], '', show(('t', a + b))))
    write('texts.tsv', tops)

    # sum over ranges and scalars
    sops = []
    cases = [
        ('sum(range(ref("a"), ref("b")))', [], 'n:1,n:2.5/n:3,n:4', 'n:10.5'),
        ('sum(range(ref("a"), ref("b")))', [], 'n:1,e/t:x,b:true/d:5', 'n:1'),
        ('sum(range(ref("a"), ref("b")))', [], '', 'er:R_FORMULA_REF'),
        ('sum(range(ref("a"), ref("b")))', [], 'e,e', 'n:0'),
        ('sum(range(ref("a"), ref("b")))', [], 'n:1,er:R_FORMULA_NA/er:R_DIV_ZERO', 'er:R_FORMULA_NA'),
        ('sum(range(ref("a"), ref("b")))', [], 'm:1.5:USD,m:2.25:USD', 'm:3.75:USD'),
        ('sum(range(ref("a"), ref("b")))', [], 'm:1.5:USD,n:2', 'er:R_FORMULA_TYPE'),
        ('sum(range(ref("a"), ref("b")))', [], 'm:1.5:USD,m:2:EUR', 'er:R_FORMULA_CURRENCY'),
        ('sum(range(ref("a"), ref("b")))', [], 'm:1.5:XXX', 'er:R_FORMULA_CURRENCY'),
        ('sum(1, 2, 3.5)', [], '', 'n:6.5'),
        ('sum(ref("x"), ref("y"))', [('x', 'n:1'), ('y', 'e')], '', 'n:1'),
        ('sum(ref("x"), ref("y"))', [('x', 'n:1'), ('y', 't:a')], '', 'er:R_FORMULA_TYPE'),
        ('sum(ref("x"), ref("y"))', [('x', 'n:1'), ('y', 'b:true')], '', 'er:R_FORMULA_TYPE'),
        ('sum(ref("x"), ref("y"))', [('x', 'n:1'), ('y', 'd:5')], '', 'er:R_FORMULA_TYPE'),
        ('sum(ref("x"), ref("y"))', [('x', 'er:R_FORMULA_NA'), ('y', 'er:R_DIV_ZERO')], '', 'er:R_FORMULA_NA'),
        ('sum(ref("x"), ref("y"))', [('x', 'n:1')], '', 'er:R_FORMULA_REF'),
        ('sum(range(ref("a"), ref("b")), ref("x"))', [('x', 'n:100')], 'n:1,n:2', 'n:103'),
        ('sum(range(ref("a"), ref("b")), range(ref("c"), ref("d")))', [], 'n:1,n:2|n:10,n:20', 'n:33'),
        ('sum(range(ref("a"), ref("b")), range(ref("a"), ref("b")))', [], 'n:1,n:2', 'n:6'),
        ('sum(ref("x"), ref("y"))', [('x', 'n:9999999999999999999999999999999999'), ('y', 'n:1')], '', 'n:1.000000000000000000000000000000000e+34'),
        ('sum(ref("x"), ref("y"), ref("z"))', [('x', 'n:9999999999999999999999999999999999'), ('y', 'n:1'), ('z', 'n:-9999999999999999999999999999999999')], '', None),
    ]
    for source, values, blocks, expected in cases:
        if expected is None:
            xs = [Decimal('9999999999999999999999999999999999'), Decimal('1'), Decimal('-9999999999999999999999999999999999')]
            acc = Decimal(0)
            for x in xs:
                acc = CTX.add(acc, x)
            expected = show(('n', acc))
        if source.startswith('sum(ref("x"), ref("y"))') and values and values[0][1] == 'n:9999999999999999999999999999999999':
            expected = show(('n', CTX.add(Decimal('9999999999999999999999999999999999'), Decimal(1))))
        sops.append(line(source, values, blocks, expected))
    write('sums.tsv', sops)

    # control flow and the logical functions
    fops = []
    cond = [('b:true', 'true'), ('b:false', 'false'), ('e', 'empty'), ('n:1', 'num'), ('t:a', 'text'), ('er:R_FORMULA_NA', 'err')]
    for c, _ in cond:
        for form, exp in [
            ('if(ref("c"), ref("t"), ref("f"))', lambda v: {'b:true': 'n:10', 'b:false': 'n:20', 'e': 'n:20', 'n:1': 'er:R_FORMULA_TYPE', 't:a': 'er:R_FORMULA_TYPE', 'er:R_FORMULA_NA': 'er:R_FORMULA_NA'}[v]),
            ('if(ref("c"), ref("t"))', lambda v: {'b:true': 'n:10', 'b:false': 'b:false', 'e': 'b:false', 'n:1': 'er:R_FORMULA_TYPE', 't:a': 'er:R_FORMULA_TYPE', 'er:R_FORMULA_NA': 'er:R_FORMULA_NA'}[v]),
            ('if(ref("c"))', lambda v: {'b:true': 'b:true', 'b:false': 'b:false', 'e': 'b:false', 'n:1': 'er:R_FORMULA_TYPE', 't:a': 'er:R_FORMULA_TYPE', 'er:R_FORMULA_NA': 'er:R_FORMULA_NA'}[v]),
            ('and(ref("c"), true)', lambda v: show(logic('and', parse(v), ('b', True)))),
            ('or(ref("c"), false)', lambda v: show(logic('or', parse(v), ('b', False)))),
            ('and(ref("c"), ref("missing"))', lambda v: {'b:true': 'er:R_FORMULA_REF', 'b:false': 'b:false', 'e': 'b:false', 'n:1': 'er:R_FORMULA_TYPE', 't:a': 'er:R_FORMULA_TYPE', 'er:R_FORMULA_NA': 'er:R_FORMULA_NA'}[v]),
            ('or(ref("c"), ref("missing"))', lambda v: {'b:true': 'b:true', 'b:false': 'er:R_FORMULA_REF', 'e': 'er:R_FORMULA_REF', 'n:1': 'er:R_FORMULA_TYPE', 't:a': 'er:R_FORMULA_TYPE', 'er:R_FORMULA_NA': 'er:R_FORMULA_NA'}[v]),
            ('iserror(ref("c"))', lambda v: 'b:true' if v.startswith('er') else 'b:false'),
            ('isblank(ref("c"))', lambda v: 'b:true' if v == 'e' else 'b:false'),
        ]:
            fops.append(line(form, [('c', c), ('t', 'n:10'), ('f', 'n:20')], '', exp(c)))
    # the branch not taken is never read
    fops.append(line('if(true, 1, ref("nope") + "x" * 2)'.replace(' + "x" * 2', ''), [], '', 'n:1'))
    fops.append(line('if(false, ref("nope"), 2)', [], '', 'n:2'))
    fops.append(line('true or ref("nope")', [], '', 'b:true'))
    fops.append(line('false and ref("nope")', [], '', 'b:false'))
    fops.append(line('true and ref("nope")', [], '', 'er:R_FORMULA_REF'))
    fops.append(line('false or ref("nope")', [], '', 'er:R_FORMULA_REF'))
    fops.append(line('iserror(ref("nope"))', [], '', 'b:true'))
    fops.append(line('isblank(ref("nope"))', [], '', 'b:false'))
    for idx in ['n:1', 'n:2', 'n:3', 'n:0', 'n:4', 'n:-1', 'n:1.5', 'e', 't:a', 'b:true', 'er:R_FORMULA_NA']:
        k = parse(idx)
        if k[0] == 'n' and k[1] == k[1].to_integral_value() and 1 <= k[1] <= 3:
            exp = ['t:one', 't:two', 'n:3'][int(k[1]) - 1]
        elif k[0] in ('n', 'e'):
            exp = 'er:R_FORMULA_NUM'
        elif k[0] == 'er':
            exp = idx
        else:
            exp = 'er:R_FORMULA_TYPE'
        fops.append(line('choose(ref("i"), "one", "two", 3)', [('i', idx)], '', exp))
    fops.append(line('choose(2, ref("nope"), "two")', [], '', 't:two'))
    fops.append(line('choose(1, "one", ref("nope"))', [], '', 't:one'))
    # power
    for a, b in [('2', '10'), ('2', '-2'), ('0', '0'), ('0', '-1'), ('0', '3'), ('-2', '3'), ('-2', '2'), ('1.5', '2'), ('10', '34'), ('10', '6144'), ('10', '6145'), ('7', '0'), ('-8', '0.5'), ('0', '0.5'), ('0', '-0.5')]:
        x, y = Decimal(a), Decimal(b)
        if y == y.to_integral_value():
            if x == 0 and y <= 0:
                exp = 'er:R_DIV_ZERO'
            else:
                try:
                    exp = show(('n', CTX.power(x, int(y)))) if y >= 0 else show(('n', CTX.divide(1, BIG.power(x, int(-y)))))
                    if y >= 0:
                        exp = show(('n', CTX.plus(BIG.power(x, int(y)))))
                except Overflow:
                    exp = 'er:R_DECIMAL_OVERFLOW'
        else:
            exp = None
        if exp is not None:
            fops.append(line('power(ref("a"), ref("b"))', [('a', 'n:' + a), ('b', 'n:' + b)], '', exp))
    fops.append(line('power(ref("a"), ref("b"))', [('a', 't:x'), ('b', 'n:2')], '', 'er:R_FORMULA_TYPE'))
    fops.append(line('power(ref("a"), ref("b"))', [('a', 'e'), ('b', 'n:2')], '', 'n:0'))
    fops.append(line('power(ref("a"), ref("b"))', [('a', 'er:R_FORMULA_NA'), ('b', 'er:R_DIV_ZERO')], '', 'er:R_FORMULA_NA'))
    fops.append(line('power(ref("a"), ref("b"))', [('a', 'n:-8'), ('b', 'n:0.5')], '', 'er:R_FORMULA_NUM'))
    fops.append(line('power(ref("a"), ref("b"))', [('a', 'n:0'), ('b', 'n:0.5')], '', 'n:0'))
    fops.append(line('power(ref("a"), ref("b"))', [('a', 'n:0'), ('b', 'n:-0.5')], '', 'er:R_DIV_ZERO'))
    write('flow.tsv', fops)

    # limits (spec: source 8192 bytes, nesting 64, numbers inside Decimal's range)
    lim = []

    def lcase(src, exp):
        lim.append(f"{src}\t\t\t{exp}")
    lcase('1' + ' +1' * 2730, 'n:' + str(1 + 2730))  # 8191 bytes
    body = '"' + 'a' * 8190 + '"'
    lcase(body, 't:' + 'a' * 8190)  # exactly 8192 bytes
    lcase(body + '"', '!E_FORMULA_LIMIT:8192:8193')
    mixed = '"\u00e9" + "' + '\u00e9' * 4100 + '"'
    first_out = 7 + (8192 - 8) // 2  # scalars before the first one that does not fit
    lcase(mixed, f'!E_FORMULA_LIMIT:{first_out}:{len(mixed)}')
    lcase('(' * 64 + '1' + ')' * 64, 'n:1')
    lcase('(' * 65 + '1' + ')' * 65, '!E_FORMULA_LIMIT:64:65')
    lcase('-' * 64 + '7', 'n:7')
    lcase('-' * 65 + '7', '!E_FORMULA_LIMIT:64:65')
    lcase('1e6144', 'n:' + fmt(Decimal('1e6144')))
    lcase('1e6145', '!E_FORMULA_LIMIT:0:6')
    lcase('0.' + '0' * 6200 + '1', '!E_FORMULA_LIMIT:0:6203')
    lcase('ref("a")' + '+ref("a")' * 908, 'er:R_FORMULA_REF')  # 910 uses in 8190 bytes: the use limit (1024) cannot be reached inside 8192 bytes
    with open('limits.tsv', 'w') as f:
        f.write('\n'.join(lim) + '\n')


main()
