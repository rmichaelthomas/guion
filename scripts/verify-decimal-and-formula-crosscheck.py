"""Cross-checks of std:decimal and std:formula against independent implementations.

    python3 -I scripts/verify-decimal-and-formula-crosscheck.py SECTION [options]

Every section drives the built `guion` (target/release/guion by default): it writes a case file, runs
a generated Guion program that reads it and prints one result per line, and compares each line with
what an independent implementation gives.

Sections (later phases add more):

  decimal   Section A, oracle: Python's decimal module in Context(prec=34, rounding=ROUND_HALF_EVEN,
            Emin=-6143, Emax=6144). add, sub, mul, div, div_floor, rem, round (all six modes),
            pow_int, parse and to_text, 100,000 seeded random cases each, half of them near the
            limits; compare, neg, abs, is_integer, to_int and from_int as well.
  dectest   Section A, Mike Cowlishaw's General Decimal Arithmetic test cases (speleotrove.com),
            pinned by SHA-256: add, subtract, multiply, divide, divideint, remainder and quantize.
  float     Section A, decimal_to_float(decimal_from_float(x)) == x for 100,000 seeded Float64 values.
  elementary
            Section A, the correctly rounded elementary functions: sqrt, exp, ln, log10, log, pow, sin,
            cos, tan, asin, acos, atan and atan2, 100,000 seeded cases each (half near the hard
            regions: exact squares and powers, ties, the edges of the range, near 1, near multiples of
            pi/2, huge and tiny arguments), against Python's decimal at 60 to 800 digits (series for
            the trigonometric functions, computed twice at two ladders of precision), rounded once;
            and decimal_pi.
  a         the four sections above.
  guion     Section D, the formula language is Guion: seeded random formulas over numbers, text and
            booleans (operators, parentheses, if, abs, round, trunc, int, power, iserror and the
            function forms of and, or, not) are evaluated by formula_eval and, as the same expression
            written as an ordinary Guion program, by the compiled Guion (decimal_* calls for numbers;
            Guion's own +, comparisons, and, or, not for text and booleans; `?` for errors). Results
            (value or error code) must agree. Ill-typed formulas must be refused by formula_compile
            (E_FORMULA_TYPE) and by `guion check`; literals beyond the Decimal range (E_FORMULA_LIMIT)
            must be overflow or underflow for decimal_parse. --formulas N sets the well-typed count
            (default 20000), --ill-typed N the refused count (default 1000).

Options: --guion PATH, --out summary.json (default target/verify-decimal-and-formula/crosscheck.json;
the section's results are merged into it), --cases N (cases per operation, default 100000),
--seed N, --jobs N, --cache DIR (where the dectest archive is kept).

Exit status 1 on any disagreement, any failed case or any section that ran no cases.
"""

import argparse
import concurrent.futures
import decimal
import hashlib
import json
import os
import random
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import time
import urllib.request
import zipfile
from decimal import Decimal

sys.set_int_max_str_digits(0)  # exact powers and quotients have thousands of digits

REPO = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))

DECTEST_URL = "https://speleotrove.com/decimal/dectest.zip"
DECTEST_ARCHIVE_SHA256 = "b70a224cd52e82b7a8150aedac5efa2d0cb3941696fd829bdbe674f9f65c3926"
DECTEST_FILES = {
    "dqAdd.decTest": "17d0213375adc66241ddb6000ecdc124a892396b9d44fffd94207ec92697944f",
    "dqSubtract.decTest": "977398b439fc3014addfdff3427182fe85fd106b725bf723c6567f30dc158d06",
    "dqMultiply.decTest": "70f1f67c5bf8e0d89bd92c83d5ebebd15984bb746e33fca1afc7aff3585b476f",
    "dqDivide.decTest": "a9443f8ea566c61b7f6e2b55d44a242d9f46f98db9304ac2a649fb54b5b754da",
    "dqDivideInt.decTest": "7851069d9280546c14535c8c1f905e60d9433c8b0dc86f3cf50b7cd0a0fb411f",
    "dqRemainder.decTest": "74aa77ac7f72f90a230e6825d97c08028d214779d9c4f3a02409057618458d41",
    "dqQuantize.decTest": "871b9a96258ac09c876b7eff39f358dd74a6a962f88faaae3d3664b5f76ab104",
    "add.decTest": "a9473f47bb55954053583e71efa7e984ed897e75ad6bfbbe7aa603390becb264",
    "subtract.decTest": "bf4dcea54e8e41aec67f5e7e417b14f414fc0af2d6a47e8bd691914733ec5491",
    "multiply.decTest": "6695f743d315382059703303a2c48bb4b4d939a6e9e6e526faf7b0a7b6612c22",
    "divide.decTest": "03ace839ff3f861c0408e5322e46b4ef70c117f94f3aca29474d2038f9f6ec4e",
    "divideint.decTest": "c566a6e85517ceabb7a7d2662107e0f255b370995927133606aec306186f3d25",
    "remainder.decTest": "74b2c7428387d73ac3a83b513986d0d2fa90f9762f1f6ba2b4dcefbaea480d22",
    "quantize.decTest": "bf320e26d5dc7596a669c606389e2227520390b4ce7daddf73593431f366900c",
}

# ---- The oracle's contexts ----------------------------------------------------------------------

PREC, EMIN, EMAX = 34, -6143, 6144
ETINY = EMIN - PREC + 1  # -6176

CTX = decimal.Context(
    prec=PREC,
    rounding=decimal.ROUND_HALF_EVEN,
    Emin=EMIN,
    Emax=EMAX,
    traps=[decimal.Overflow, decimal.DivisionByZero, decimal.InvalidOperation],
    flags=[],
    clamp=0,
)
# Exact arithmetic: a precision and exponent range no operand here comes near, nothing trapped.
BIG = decimal.Context(
    prec=decimal.MAX_PREC // 4,
    rounding=decimal.ROUND_HALF_EVEN,
    Emin=decimal.MIN_EMIN,
    Emax=decimal.MAX_EMAX,
    traps=[],
    flags=[],
    clamp=0,
)
MODES = {
    "half_even": decimal.ROUND_HALF_EVEN,
    "half_up": decimal.ROUND_HALF_UP,
    "down": decimal.ROUND_DOWN,
    "up": decimal.ROUND_UP,
    "floor": decimal.ROUND_FLOOR,
    "ceiling": decimal.ROUND_CEILING,
}


def dec(c, e):
    """The exact Decimal c x 10^e (any number of digits)."""
    digits = tuple(int(ch) for ch in str(abs(c)))
    return Decimal((1 if c < 0 else 0, digits, e))


def parts(x):
    """The normalized (coefficient, exponent) of a finite Decimal: trailing zeros stripped, zero (0, 0)."""
    sign, digits, exp = x.as_tuple()
    c = int("".join(map(str, digits))) if digits else 0
    if c == 0:
        return 0, 0
    while c % 10 == 0:
        c //= 10
        exp += 1
    return (-c if sign else c), exp


def ok_line(x):
    c, e = parts(x)
    return f"ok {c} {e}"


def err_line(code):
    return f"err {code}"


def digits_of(c):
    return len(str(abs(c)))


# ---- Calling guion ------------------------------------------------------------------------------

DRIVER = r'''import "std:types"
import "std:decimal"
import "std:text"

fn int_of(t: Text) -> Int:
    match text_parse_int(t):
        Ok(value):
            return value
        Err(_):
            return 0

fn pair(t: Text) -> Decimal:
    let p = text_split(t, " ")
    return Decimal(int_of(p[0]), int_of(p[1]))

fn show(r: Result[Decimal, StdError]) -> Text:
    match r:
        Ok(d):
            return f"ok {d.coefficient} {d.exponent}"
        Err(e):
            return f"err {e.code}"

fn run_case(line: Text) -> Text:
    let f = text_split(line, "\t")
    let op = f[0]
    if op == "add":
        return show(decimal_add(pair(f[1]), pair(f[2])))
    if op == "sub":
        return show(decimal_sub(pair(f[1]), pair(f[2])))
    if op == "mul":
        return show(decimal_mul(pair(f[1]), pair(f[2])))
    if op == "div":
        return show(decimal_div(pair(f[1]), pair(f[2])))
    if op == "div_floor":
        return show(decimal_div_floor(pair(f[1]), pair(f[2])))
    if op == "rem":
        return show(decimal_rem(pair(f[1]), pair(f[2])))
    if op == "round":
        let x = text_split(f[3], " ")
        return show(decimal_round(pair(f[1]), int_of(x[0]), x[1]))
    if op == "pow_int":
        return show(decimal_pow_int(pair(f[1]), int_of(f[3])))
    if op == "parse":
        return show(decimal_parse(f[1]))
    if op == "to_text":
        return "text " + decimal_to_text(pair(f[1]))
    if op == "compare":
        return f"int {decimal_compare(pair(f[1]), pair(f[2]))}"
    if op == "neg":
        let d = decimal_neg(pair(f[1]))
        return f"ok {d.coefficient} {d.exponent}"
    if op == "abs":
        let d = decimal_abs(pair(f[1]))
        return f"ok {d.coefficient} {d.exponent}"
    if op == "is_integer":
        if decimal_is_integer(pair(f[1])):
            return "bool true"
        return "bool false"
    if op == "to_int":
        return f"int {decimal_to_int(pair(f[1]))}"
    if op == "from_int":
        return show(decimal_from_int(int_of(f[3])))
    if op == "sqrt":
        return show(decimal_sqrt(pair(f[1])))
    if op == "exp":
        return show(decimal_exp(pair(f[1])))
    if op == "ln":
        return show(decimal_ln(pair(f[1])))
    if op == "log10":
        return show(decimal_log10(pair(f[1])))
    if op == "pow":
        return show(decimal_pow(pair(f[1]), pair(f[2])))
    if op == "sin":
        return show(decimal_sin(pair(f[1])))
    if op == "cos":
        return show(decimal_cos(pair(f[1])))
    if op == "tan":
        return show(decimal_tan(pair(f[1])))
    if op == "asin":
        return show(decimal_asin(pair(f[1])))
    if op == "acos":
        return show(decimal_acos(pair(f[1])))
    if op == "atan":
        return show(decimal_atan(pair(f[1])))
    if op == "atan2":
        return show(decimal_atan2(pair(f[1]), pair(f[2])))
    if op == "log":
        return show(decimal_log(pair(f[1]), pair(f[2])))
    if op == "pi":
        return show(Ok(decimal_pi()))
    return "unknown op " + op

fn main() -> Int:
    match read_text("cases.txt"):
        Ok(text):
            for line in text_split(text, "\n"):
                if len(line) > 0:
                    print(run_case(line))
        Err(e):
            print("cannot read cases.txt")
    return 0
'''

FLOAT_DRIVER = r'''import "std:types"
import "std:decimal"
import "std:text"

fn run_case(line: Text) -> Text:
    match text_parse_float(line):
        Ok(x):
            match decimal_from_float(x):
                Ok(d):
                    match decimal_to_float(d):
                        Ok(y):
                            if y == x:
                                return f"{d.coefficient} {d.exponent} same"
                            return f"{d.coefficient} {d.exponent} different"
                        Err(e):
                            return f"{d.coefficient} {d.exponent} to_float {e.code}"
                Err(e):
                    return "from_float " + e.code
        Err(_):
            return "unparsable " + line

fn main() -> Int:
    match read_text("cases.txt"):
        Ok(text):
            for line in text_split(text, "\n"):
                if len(line) > 0:
                    print(run_case(line))
        Err(e):
            print("cannot read cases.txt")
    return 0
'''


class Guion:
    def __init__(self, binary, jobs):
        self.binary = binary
        self.jobs = jobs
        self.env = dict(os.environ)
        self.env["GUION_STDLIB_ROOT"] = os.path.join(REPO, "language", "stdlib")
        self.env["GUION_NO_PROMPT"] = "1"

    def version(self):
        out = subprocess.run([self.binary, "--version"], capture_output=True, text=True, env=self.env)
        return out.stdout.strip() or out.stderr.strip()

    def _run_chunk(self, driver, lines):
        work = tempfile.mkdtemp(prefix="guion-crosscheck-")
        try:
            with open(os.path.join(work, "main.gu"), "w", encoding="utf-8") as f:
                f.write(driver)
            with open(os.path.join(work, "cases.txt"), "w", encoding="utf-8", newline="\n") as f:
                f.write("\n".join(lines))
                f.write("\n")
            result = subprocess.run(
                [self.binary, "run", "--no-prompt", "main.gu"],
                cwd=work,
                capture_output=True,
                env=self.env,
            )
            if result.returncode != 0:
                raise RuntimeError(
                    f"guion failed ({result.returncode}): {result.stderr.decode(errors='replace')[:2000]}"
                )
            out = result.stdout.decode("utf-8").split("\n")
            if out and out[-1] == "":
                out.pop()
            if len(out) != len(lines):
                raise RuntimeError(f"guion printed {len(out)} lines for {len(lines)} cases")
            return out
        finally:
            shutil.rmtree(work, ignore_errors=True)

    def run(self, driver, lines, chunk=12500):
        chunks = [lines[i : i + chunk] for i in range(0, len(lines), chunk)]
        with concurrent.futures.ThreadPoolExecutor(max_workers=self.jobs) as pool:
            results = list(pool.map(lambda c: self._run_chunk(driver, c), chunks))
        merged = []
        for r in results:
            merged.extend(r)
        return merged


# ---- Random cases -------------------------------------------------------------------------------


def rnd_digits(r, n):
    if n <= 0:
        return 0
    return r.randint(10 ** (n - 1), 10**n - 1)


def rnd_coef(r, kind=None):
    """A non-negative coefficient of one of several shapes."""
    kind = kind or r.choice(
        ["money", "money", "int", "mid", "mid", "edge", "nines", "half", "round", "trailing", "zero"]
    )
    if kind == "money":
        return r.randint(0, 10 ** r.randint(1, 9))
    if kind == "int":
        return rnd_digits(r, r.randint(1, 18))
    if kind == "mid":
        return rnd_digits(r, r.randint(1, 34))
    if kind == "edge":
        return rnd_digits(r, r.choice([33, 34, 34, 34, 35, 35, 36, 40, 68]))
    if kind == "nines":
        d = r.choice([1, 2, 17, 18, 19, 33, 34, 35, 36, 68])
        return 10**d - r.choice([1, 1, 1, 2, 3, 0, 5])
    if kind == "half":
        # a 35- or 36-digit coefficient ending in 5 or 5 followed by zeros, or just below or above
        head = rnd_digits(r, r.choice([33, 34]))
        tail = r.choice(["5", "50", "500", "49", "51", "4999", "5001"])
        return int(str(head) + tail)
    if kind == "round":
        return rnd_digits(r, r.randint(1, 12)) * 10 ** r.randint(1, 20)
    if kind == "trailing":
        return rnd_digits(r, r.randint(1, 20)) * 10 ** r.randint(0, 30)
    return 0


def rnd_exp(r, digits):
    """An exponent of one of several shapes, given the coefficient's digit count."""
    kind = r.choice(["small", "small", "money", "mid", "mid", "high", "low", "tiny", "zero"])
    if kind == "small":
        return r.randint(-8, 8)
    if kind == "money":
        return r.randint(-4, 0)
    if kind == "mid":
        return r.randint(-60, 60)
    if kind == "high":  # adjusted exponent near 6144
        return 6144 - (digits - 1) + r.randint(-4, 4)
    if kind == "low":  # adjusted exponent near -6143
        return -6143 - (digits - 1) + r.randint(-4, 4)
    if kind == "tiny":  # the exponent itself near the subnormal limit -6176, or below
        return ETINY + r.randint(-6, 6)
    return 0


def rnd_dec(r, coef_kind=None, exp_kind=None):
    c = rnd_coef(r, coef_kind)
    if r.random() < 0.5:
        c = -c
    d = digits_of(c) if c else 1
    if exp_kind == "small":
        e = r.randint(-6, 6)
    elif exp_kind == "money":
        e = r.randint(-4, 0)
    else:
        e = rnd_exp(r, d)
    return c, e


def fmt(d):
    return f"{d[0]} {d[1]}"


def half_tie_pair(r):
    """a with 34 or 35 digits and b a half unit (or a hair more or less) of the last digit of a's rounding."""
    d = r.choice([34, 34, 35])
    a = rnd_digits(r, d) * r.choice([1, -1])
    ae = r.randint(-40, 40)
    # a + b has d + 1 digits at exponent ae - 1 when b = 5 at ae - 1: a rounding tie when d == 34
    shift = r.choice([0, 1, 2])
    b = r.choice([5, 50, 49, 51, 4, 6]) * r.choice([1, -1]) * 10**shift
    be = ae - 1 - shift + (1 if r.random() < 0.1 else 0)
    if r.random() < 0.5:
        return (a, ae), (b, be)
    return (b, be), (a, ae)


def far_pair(r):
    a = rnd_dec(r)
    b = rnd_dec(r)
    shift = r.choice([50, 100, 399, 400, 401, 500, 1000, 3000, 6000, 12000])
    return (a[0], a[1]), (b[0], b[1] + shift * r.choice([1, -1]))


def gen_add(r):
    k = r.random()
    if k < 0.28:
        return rnd_dec(r, "money", "money"), rnd_dec(r, "money", "money")
    if k < 0.45:
        return rnd_dec(r), rnd_dec(r)
    if k < 0.58:
        return half_tie_pair(r)
    if k < 0.70:
        return far_pair(r)
    if k < 0.78:  # near cancellation
        a = rnd_dec(r, "mid", "small")
        return a, (-a[0] + r.choice([0, 0, 1, -1, 5]), a[1])
    if k < 0.86:
        return rnd_dec(r, "zero"), rnd_dec(r)
    if k < 0.92:
        return rnd_dec(r, "nines"), rnd_dec(r, "nines")
    return rnd_dec(r, "edge"), rnd_dec(r, "edge")


def gen_mul(r):
    k = r.random()
    if k < 0.30:
        return rnd_dec(r, "money", "money"), rnd_dec(r, "money", "money")
    if k < 0.50:
        return rnd_dec(r), rnd_dec(r)
    if k < 0.62:
        return rnd_dec(r, "edge", "small"), rnd_dec(r, "edge", "small")
    if k < 0.72:
        return rnd_dec(r, "nines", "small"), rnd_dec(r, "nines", "small")
    if k < 0.80:
        return rnd_dec(r, "zero"), rnd_dec(r)
    # exponents that make the product overflow or underflow
    a = rnd_dec(r, "mid", "high")
    b = rnd_dec(r, "mid", r.choice(["high", "low", "tiny", "small"]))
    return a, b


def gen_div(r):
    k = r.random()
    if k < 0.28:
        return rnd_dec(r, "money", "money"), rnd_dec(r, "money", "money")
    if k < 0.45:
        return rnd_dec(r), rnd_dec(r)
    if k < 0.55:  # exact quotients
        q = rnd_dec(r, "mid", "small")
        b = rnd_dec(r, "mid", "small")
        return (q[0] * b[0], q[1] + b[1]), b
    if k < 0.65:
        return rnd_dec(r, "edge", "small"), rnd_dec(r, "edge", "small")
    if k < 0.72:
        return rnd_dec(r, "nines", "small"), rnd_dec(r, "nines", "small")
    if k < 0.78:
        return rnd_dec(r), rnd_dec(r, "zero")
    if k < 0.82:
        return rnd_dec(r, "zero"), rnd_dec(r)
    a = rnd_dec(r, "mid", r.choice(["high", "low", "tiny"]))
    b = rnd_dec(r, "mid", r.choice(["high", "low", "tiny", "small"]))
    return a, b


def gen_divmod(r):
    k = r.random()
    if k < 0.25:
        return rnd_dec(r, "money", "money"), rnd_dec(r, "money", "money")
    if k < 0.45:
        return rnd_dec(r, "int", "small"), rnd_dec(r, "int", "small")
    if k < 0.60:
        return rnd_dec(r), rnd_dec(r)
    if k < 0.68:  # exact multiples and one off
        b = rnd_dec(r, "mid", "small")
        m = r.randint(-10**r.randint(1, 20), 10 ** r.randint(1, 20))
        return (b[0] * m + r.choice([0, 0, 1, -1]), b[1]), b
    if k < 0.76:  # quotient just around 34 digits
        b = rnd_dec(r, "mid", "small")
        a = (b[0] * rnd_digits(r, r.choice([33, 34, 35])) + r.choice([0, 1, -1, 5]), b[1] + r.choice([0, 1, -1]))
        return a, b
    if k < 0.82:
        return rnd_dec(r, "zero"), rnd_dec(r)
    if k < 0.86:
        return rnd_dec(r), rnd_dec(r, "zero")
    if k < 0.93:
        return far_pair(r)
    return rnd_dec(r, "edge", "small"), rnd_dec(r, "mid", "small")


def gen_round(r):
    mode = r.choice(list(MODES))
    k = r.random()
    if k < 0.3:
        v = rnd_dec(r, "money", "money")
        places = r.randint(-3, 4)
    elif k < 0.5:
        v = rnd_dec(r)
        places = r.randint(-45, 45)
    elif k < 0.75:
        # an exact half, a hair above or below, at the place rounded to
        head = rnd_digits(r, r.randint(1, 30))
        tail = r.choice(["5", "50", "5000", "4999", "5001", "49", "51", "0", "9", "99", "1"])
        c = int(str(head) + tail) * r.choice([1, -1])
        e = r.randint(-30, 30)
        v = (c, e)
        places = -(e + len(tail))
    elif k < 0.85:
        v = rnd_dec(r, "edge")
        places = r.choice([-6144, -6145, 6176, 6177, -10**6, 10**6, 0, r.randint(-40, 40), -r.randint(0, 6144)])
    elif k < 0.92:
        v = rnd_dec(r, "nines", "small")
        places = r.randint(-40, 40)
    else:
        v = rnd_dec(r, "zero")
        places = r.randint(-5, 5)
    return v, places, mode


def gen_pow(r):
    k = r.random()
    if k < 0.35:  # money-like base, exponent as in compound interest
        base = rnd_dec(r, "money", "money")
        return base, r.randint(-12, 40)
    if k < 0.50:
        return rnd_dec(r, "mid", "small"), r.randint(-6, 12)
    if k < 0.60:
        return rnd_dec(r, "int", "small"), r.randint(0, 50)
    if k < 0.68:  # a power of ten: any exponent
        return (r.choice([1, -1]) * 10 ** r.randint(0, 3), r.randint(-50, 50)), r.choice(
            [r.randint(-300, 300), r.randint(-10**9, 10**9), r.randint(-10**6, 10**6)]
        )
    if k < 0.76:  # results near the overflow and underflow limits
        b = r.choice([2, 3, 5, 7, 11, 13, 99, 999]) * r.choice([1, -1])
        e = r.choice([0, 0, 1, 2, 3, -1, -2])
        # |value| about 10^(adj); an exponent that puts the result near +-6144 or -6176
        n = r.randint(1, 120)
        return (b, e), n * r.choice([1, 20, 60, 100, 200, 400, 1000]) // r.choice([1, 2, 4]) * r.choice([1, -1])
    if k < 0.84:
        return rnd_dec(r, "zero"), r.choice([0, 1, 2, -1, -2, 7])
    if k < 0.90:  # 0.9999..., 1.0000...1: powers of numbers near one
        d = r.randint(1, 8)
        return (10**d + r.choice([1, -1, 3, -3]) , -d), r.randint(-3000, 3000)
    if k < 0.95:
        return rnd_dec(r, "edge", "small"), r.randint(-4, 6)
    return rnd_dec(r, "mid", "small"), r.randint(-10**9, 10**9)  # most of these overflow or underflow


PARSE_VALID = re.compile(r"^[+-]?([0-9]+\.?[0-9]*|\.[0-9]+)([eE][+-]?[0-9]+)?$", re.ASCII)


def gen_parse(r):
    k = r.random()
    if k < 0.55:
        s = r.choice(["", "", "+", "-"])
        ip = str(rnd_digits(r, r.randint(1, 40))) if r.random() < 0.9 else ""
        if r.random() < 0.15:
            ip = "0" * r.randint(1, 5) + ip
        s += ip
        if r.random() < 0.6:
            s += "."
            if r.random() < 0.85:
                s += "".join(r.choice("0123456789") for _ in range(r.randint(0, 40)))
        if r.random() < 0.4:
            s += r.choice("eE")
            s += r.choice(["", "+", "-"])
            s += str(r.choice([r.randint(0, 30), r.randint(0, 400), r.randint(6000, 6250), r.randint(0, 1000000)]))
        return s
    if k < 0.75:  # near the limits
        d = r.choice([33, 34, 35, 36])
        c = str(rnd_digits(r, d)) if r.random() < 0.7 else "9" * d
        if r.random() < 0.3:
            c = c[:-1] + "5"
        point = r.randint(0, d)
        s = c[:point] + "." + c[point:] if r.random() < 0.7 else c
        e = r.choice([6144 - 0, 6144 - d + 1, 6145, 6144 - d + 2, -6143, -6176, -6177, -6180, -6143 - d, 6200, -6300])
        e += r.randint(-3, 3)
        return ("-" if r.random() < 0.5 else "") + s + "e" + str(e)
    if k < 0.8:
        return r.choice(
            ["0", "-0", "0.000", "0e5", "0E-7000", "0e99999", "-0.0e-5", "00", "+0", "000.000e+000", "1e0", "1E1", ".5",
             "5.", "-.5e1", "+.5E+1", "9.99e6144", "1e6145", "1e-6176", "9e-6177", "5e-6177", "4e-6177", "1e-6177"]
        )
    # invalid or odd inputs
    base = rnd_digits(r, r.randint(1, 8))
    templates = [
        "", " ", "+", "-", ".", "+.", "e5", "1e", "1e+", "1e-", "1e5.5", "1.2.3", "--1", "+-1", "1 ", " 1", "1 ",
        "1_000", "0x10", "inf", "Infinity", "-inf", "nan", "NaN", "sNaN", "1,5", "1e5e5", "1ee5", "٣", "１２３",
        "1.5é", "e", "E", "1 2", "1d5", "1f", "0b1", "1/2", "(1)", "1+1", "1e+-5", "−" + str(base), "1\x00",
    ]
    if r.random() < 0.4:
        return r.choice(templates)
    s = str(base) + ("." + str(rnd_digits(r, 3)) if r.random() < 0.5 else "") + ("e" + str(r.randint(-5, 5)) if r.random() < 0.5 else "")
    i = r.randint(0, len(s))
    ch = r.choice(list("abcxyz+-.eE _,;/'\"") + ["é", "٣", "\t" if False else " "])
    mutate = r.choice(["insert", "replace", "delete", "double"])
    if mutate == "insert":
        return s[:i] + ch + s[i:]
    if mutate == "replace" and s:
        i = min(i, len(s) - 1)
        return s[:i] + ch + s[i + 1 :]
    if mutate == "delete" and s:
        i = min(i, len(s) - 1)
        return s[:i] + s[i + 1 :]
    return s + ch


def gen_to_text(r):
    k = r.random()
    if k < 0.2:
        return rnd_dec(r, "money", "money")
    if k < 0.45:
        return rnd_dec(r)
    if k < 0.65:  # the boundary of plain notation
        d = r.randint(1, 20)
        c = rnd_digits(r, d) * r.choice([1, -1])
        e = r.choice([-42, -41, -40, -39, -40 - d, -40 + d, 38, 39, 40, 41, 42, 40 - d + 1])
        return c, e + r.randint(-1, 1)
    if k < 0.8:
        return rnd_dec(r, "trailing")
    if k < 0.9:
        return rnd_dec(r, "zero")
    return rnd_dec(r, "edge")


def gen_misc(r):
    return rnd_dec(r)


def gen_to_int(r):
    while True:
        a = rnd_dec(r)
        if a[0] == 0 or digits_of(a[0]) + a[1] <= 4000:  # beyond Int's 4096 digits the runtime raises R_INTEGER_LIMIT
            return a


# ---- The oracle's answers ------------------------------------------------------------------------


def finish(ctx_fn):
    """Runs ctx_fn(); a trapped Overflow is R_DECIMAL_OVERFLOW; the result is normalized."""
    try:
        value = ctx_fn()
    except decimal.Overflow:
        return err_line("R_DECIMAL_OVERFLOW")
    return ok_line(value)


def o_add(a, b):
    return finish(lambda: CTX.add(dec(*a), dec(*b)))


def o_sub(a, b):
    return finish(lambda: CTX.subtract(dec(*a), dec(*b)))


def o_mul(a, b):
    return finish(lambda: CTX.multiply(dec(*a), dec(*b)))


def o_div(a, b):
    if b[0] == 0:
        return err_line("R_DIV_ZERO")  # DivisionByZero, and 0 / 0 (DivisionUndefined)
    return finish(lambda: CTX.divide(dec(*a), dec(*b)))


def trunc_quotient_ok(a, b):
    """Python's own rule: an integer quotient of more than 34 digits is InvalidOperation."""
    try:
        CTX.divide_int(dec(*a), dec(*b))
        return True
    except decimal.InvalidOperation:
        return False


def o_div_floor(a, b):
    if b[0] == 0:
        return err_line("R_DIV_ZERO")
    if not trunc_quotient_ok(a, b):
        return err_line("R_DECIMAL_OVERFLOW")
    da, db = dec(*a), dec(*b)
    q = BIG.divide_int(da, db)  # truncated, exact
    r = BIG.remainder(da, db)  # sign of the dividend, exact
    if r != 0 and ((r < 0) != (db < 0)):
        q = BIG.subtract(q, Decimal(1))
    return finish(lambda: CTX.plus(q))


def o_rem(a, b):
    if b[0] == 0:
        return err_line("R_DIV_ZERO")
    if not trunc_quotient_ok(a, b):
        return err_line("R_DECIMAL_OVERFLOW")
    da, db = dec(*a), dec(*b)
    r = BIG.remainder(da, db)
    if r != 0 and ((r < 0) != (db < 0)):
        r = BIG.add(r, db)
    return finish(lambda: CTX.plus(r))


def o_round(v, places, mode):
    x = dec(*v)
    target = -places
    if x.is_zero() or x.as_tuple().exponent >= target:
        y = x
    elif target > 10**15:
        # a multiple of a power of ten beyond Python's exponent range: zero, or (rounding away from
        # zero) a number that overflows
        away = mode == "up" or (mode == "floor" and x < 0) or (mode == "ceiling" and x > 0)
        return err_line("R_DECIMAL_OVERFLOW") if away else ok_line(Decimal(0))
    else:
        quantum = Decimal((0, (1,), target))
        y = x.quantize(quantum, rounding=MODES[mode], context=BIG)
    return finish(lambda: CTX.plus(y))


APPROX = decimal.Context(prec=60, rounding=decimal.ROUND_HALF_EVEN, Emin=decimal.MIN_EMIN, Emax=decimal.MAX_EMAX,
                         traps=[], flags=[])


def o_pow(base, n, limit=50000):
    """The exact power rounded once (call 4 of the plan). None when the exact power is too large for Python
    to form here and the approximate one does not decide the outcome."""
    c, e = base
    if c == 0:
        return err_line("R_DIV_ZERO") if n <= 0 else ok_line(Decimal(0))
    if n == 0:
        return ok_line(Decimal(1))
    nc, ne = parts(dec(c, e))
    m = abs(n)
    mag = abs(nc)
    sign = -1 if nc < 0 and m % 2 else 1
    if digits_of(mag) * m <= limit or mag == 1:
        power = dec(sign * mag**m, ne * m)  # exact
        if n > 0:
            return finish(lambda: CTX.plus(power))
        return finish(lambda: CTX.divide(Decimal(1), power))
    # Too large to form: the 60-digit approximation decides only when far from the limits.
    approx = APPROX.power(dec(nc, ne), m)
    adj = approx.adjusted()
    if n < 0:
        adj = -adj
    if adj > EMAX + 50:
        return err_line("R_DECIMAL_OVERFLOW")
    if adj < EMIN - 50 - PREC:
        return ok_line(Decimal(0))
    return None


def o_parse(text):
    if not PARSE_VALID.match(text):
        return err_line("E_DECIMAL_PARSE")
    return finish(lambda: CTX.create_decimal(text))


def display(c, e):
    """The display rule of decimal_to_text."""
    nc, ne = parts(dec(c, e))
    if nc == 0:
        return "0"
    sign = "-" if nc < 0 else ""
    digits = str(abs(nc))
    n = len(digits)
    if -40 <= ne <= 40:
        if ne >= 0:
            return sign + digits + "0" * ne
        places = -ne
        if n > places:
            return sign + digits[: n - places] + "." + digits[n - places :]
        return sign + "0." + "0" * (places - n) + digits
    adjusted = ne + n - 1
    body = digits[0] + ("." + digits[1:] if n > 1 else "")
    return sign + body + ("e-" if adjusted < 0 else "e+") + str(abs(adjusted))


def o_to_text(a):
    return "text " + display(*a)


def o_compare(a, b):
    x, y = dec(*a), dec(*b)
    return f"int {-1 if x < y else (1 if x > y else 0)}"


def o_neg(a):
    c, e = parts(dec(-a[0], a[1]))
    return f"ok {c} {e}"


def o_abs(a):
    c, e = parts(dec(abs(a[0]), a[1]))
    return f"ok {c} {e}"


def o_is_integer(a):
    x = dec(*a)
    return "bool true" if x == x.to_integral_value(context=BIG) else "bool false"


def o_to_int(a):
    return f"int {int(dec(*a).to_integral_value(rounding=decimal.ROUND_DOWN, context=BIG))}"


def o_from_int(n):
    return finish(lambda: CTX.plus(dec(n, 0)))


# ---- Section: decimal ----------------------------------------------------------------------------

OPS = [
    "add", "sub", "mul", "div", "div_floor", "rem", "round", "pow_int", "parse", "to_text",
    "compare", "neg", "abs", "is_integer", "to_int", "from_int",
]


def make_cases(op, r, count):
    """(case line, expected line) pairs."""
    cases = []
    for _ in range(count):
        if op in ("add", "sub", "mul", "div", "div_floor", "rem", "compare"):
            gen = {"add": gen_add, "sub": gen_add, "mul": gen_mul, "div": gen_div, "div_floor": gen_divmod,
                   "rem": gen_divmod, "compare": gen_add}[op]
            a, b = gen(r)
            line = f"{op}\t{fmt(a)}\t{fmt(b)}\t"
            expected = {"add": o_add, "sub": o_sub, "mul": o_mul, "div": o_div, "div_floor": o_div_floor,
                        "rem": o_rem, "compare": o_compare}[op](a, b)
        elif op == "round":
            v, places, mode = gen_round(r)
            line = f"round\t{fmt(v)}\t\t{places} {mode}"
            expected = o_round(v, places, mode)
        elif op == "pow_int":
            while True:
                base, n = gen_pow(r)
                expected = o_pow(base, n)
                if expected is not None:
                    break
            line = f"pow_int\t{fmt(base)}\t\t{n}"
        elif op == "parse":
            text = gen_parse(r)
            if "\n" in text or "\t" in text or "\r" in text:
                text = text.replace("\n", " ").replace("\t", " ").replace("\r", " ")
            line = f"parse\t{text}"
            expected = o_parse(text)
        elif op == "to_text":
            a = gen_to_text(r)
            line = f"to_text\t{fmt(a)}"
            expected = o_to_text(a)
        elif op == "from_int":
            n = r.choice([rnd_digits(r, r.randint(1, 40)), rnd_digits(r, r.randint(1, 8)), 10 ** r.randint(0, 3900),
                          10**r.randint(33, 36) - r.randint(0, 3), 0, 5 * 10 ** r.randint(34, 40) + r.choice([0, 1, 5]) * 10 ** 3])
            n *= r.choice([1, -1])
            line = f"from_int\t\t\t{n}"
            expected = o_from_int(n)
        else:
            a = gen_to_int(r) if op == "to_int" else gen_misc(r)
            line = f"{op}\t{fmt(a)}"
            expected = {"neg": o_neg, "abs": o_abs, "is_integer": o_is_integer, "to_int": o_to_int}[op](a)
        cases.append((line, expected))
    return cases


def section_decimal(args, guion, summary):
    started = time.time()
    results = {}
    total_cases = 0
    total_bad = 0
    for index, op in enumerate(OPS):
        r = random.Random(args.seed * 1000 + index)
        cases = make_cases(op, r, args.cases)
        lines = [c[0] for c in cases]
        got = guion.run(DRIVER, lines)
        bad = [(lines[i], cases[i][1], got[i]) for i in range(len(lines)) if got[i] != cases[i][1]]
        histogram = {}
        for _, expected in cases:
            key = expected.split(" ")[0] + (":" + expected.split(" ")[1] if expected.startswith("err") else "")
            histogram[key] = histogram.get(key, 0) + 1
        results[op] = {"cases": len(cases), "disagreements": len(bad), "results": histogram}
        total_cases += len(cases)
        total_bad += len(bad)
        print(f"  {op:<10} {len(cases):>7} cases  {len(bad)} disagreements   {histogram}")
        for line, expected, actual in bad[:8]:
            print(f"    DISAGREE {line!r}\n      python: {expected}\n      guion:  {actual}")
    out = {
        "seed": args.seed,
        "cases_per_operation": args.cases,
        "operations": results,
        "cases": total_cases,
        "disagreements": total_bad,
        "seconds": round(time.time() - started, 1),
    }
    summary["decimal"] = out
    print(f"decimal oracle: {total_cases} cases, {total_bad} disagreements ({out['seconds']} s)")
    return total_bad == 0 and total_cases > 0


# ---- Section: dectest ----------------------------------------------------------------------------

TOKEN = re.compile(r"'(?:[^']|'')*'|\"(?:[^\"]|\"\")*\"|\S+")
FINITE = re.compile(r"^[+-]?(\d+\.?\d*|\.\d+)(E[+-]?\d+)?$", re.IGNORECASE)
ARITH = {"add": "add", "subtract": "sub", "multiply": "mul", "divide": "div", "divideint": "div_floor",
         "remainder": "rem", "quantize": "round"}
ROUNDING_MODES = {"half_even": "half_even", "half_up": "half_up", "down": "down", "up": "up", "floor": "floor",
                  "ceiling": "ceiling"}


def unquote(t):
    if len(t) >= 2 and t[0] == t[-1] and t[0] in "'\"":
        q = t[0]
        return t[1:-1].replace(q + q, q)
    return t


def fetch_dectest(cache_dir):
    os.makedirs(cache_dir, exist_ok=True)
    path = os.path.join(cache_dir, "dectest.zip")
    if not os.path.exists(path) or hashlib.sha256(open(path, "rb").read()).hexdigest() != DECTEST_ARCHIVE_SHA256:
        with urllib.request.urlopen(DECTEST_URL, timeout=60) as response:
            data = response.read()
        if hashlib.sha256(data).hexdigest() != DECTEST_ARCHIVE_SHA256:
            raise RuntimeError(f"{DECTEST_URL}: SHA-256 {hashlib.sha256(data).hexdigest()} is not the pinned archive")
        with open(path, "wb") as f:
            f.write(data)
    return path


def is_zero_negative(s):
    return s.strip().startswith("-") and Decimal(s).is_zero()


def parse_decTest(text):
    """Yield ('directive', name, value) and ('test', id, op, operands, result, conditions)."""
    for raw in text.split("\n"):
        line = raw.strip()
        if not line or line.startswith("--"):
            continue
        tokens = []
        for m in TOKEN.finditer(line):
            if m.group(0).startswith("--"):
                break
            tokens.append(m.group(0))
        if "->" in tokens:
            i = tokens.index("->")
            head, tail = tokens[:i], tokens[i + 1 :]
            if len(head) >= 2 and tail:
                yield ("test", head[0], head[1].lower(), [unquote(t) for t in head[2:]], unquote(tail[0]), tail[1:])
        else:
            m = re.match(r"^(\w+):\s*(\S+)", line)
            if m:
                yield ("directive", m.group(1).lower(), m.group(2))


def classify_dectest(name, text):
    """Returns (cases, skipped): cases are dicts with the Guion case line and the expected line."""
    ctx = {"precision": 9, "rounding": "half_up", "maxexponent": 999, "minexponent": -999, "extended": 1, "clamp": 0}
    cases = []
    skipped = {}
    total = 0

    def skip(reason):
        skipped[reason] = skipped.get(reason, 0) + 1

    for item in parse_decTest(text):
        if item[0] == "directive":
            key, value = item[1], item[2]
            if key in ctx:
                ctx[key] = value.lower() if key == "rounding" else int(value)
            continue
        _, tid, op, operands, result, conditions = item
        if op not in ARITH:
            continue
        total += 1
        conds = {c.lower() for c in conditions}
        name_op = ARITH[op]
        if len(operands) != 2:
            skip("not two operands")
            continue
        if ctx["extended"] == 0:
            skip("extended: 0 (the subset arithmetic of the standard)")
            continue
        if not all(FINITE.match(o) for o in operands):
            skip("NaN or infinity operand")
            continue
        a, b = Decimal(operands[0]), Decimal(operands[1])
        in_range = ctx["precision"] == PREC and ctx["maxexponent"] == EMAX and ctx["minexponent"] == EMIN
        dq = in_range
        a_c, a_e = (int("".join(map(str, a.as_tuple().digits))) * (-1 if a.is_signed() else 1), a.as_tuple().exponent)
        b_c, b_e = (int("".join(map(str, b.as_tuple().digits))) * (-1 if b.is_signed() else 1), b.as_tuple().exponent)
        if is_zero_negative(operands[0]) or is_zero_negative(operands[1]):
            skip("signed zero (an operand is -0)")
            continue
        # the expected outcome
        expected = None
        if FINITE.match(result):
            r = Decimal(result)
            if is_zero_negative(result):
                skip("signed zero (the result is -0)")
                continue
            expected = ok_line(r)
        else:
            if name_op in ("div", "div_floor", "rem") and ("division_by_zero" in conds or "division_undefined" in conds):
                expected = err_line("R_DIV_ZERO")
            elif name_op in ("div_floor", "rem") and "division_impossible" in conds:
                if ctx["precision"] != PREC:
                    skip("Division_impossible at a precision other than 34")
                    continue
                expected = err_line("R_DECIMAL_OVERFLOW")
            elif "overflow" in conds and result.lstrip("+-").lower().startswith("inf"):
                if not dq or ctx["rounding"] != "half_even":
                    skip("Overflow in a context other than std:decimal's")
                    continue
                expected = err_line("R_DECIMAL_OVERFLOW")
            else:
                skip("NaN or infinity result")
                continue
        # context checks
        if "invalid_context" in conds:
            skip("Invalid_context")
            continue
        if name_op == "round":
            if ctx["rounding"] not in ROUNDING_MODES:
                skip("quantize with rounding half_down or 05up (std:decimal has no such mode)")
                continue
            if not dq and conds & {"subnormal", "underflow", "overflow", "clamped"}:
                skip("quantize result limited by the context's exponent range")
                continue
        else:
            if "inexact" in conds:
                if not dq:
                    skip("result rounded (Inexact) by a context other than std:decimal's (precision or exponent range differ)")
                    continue
                if ctx["rounding"] != "half_even":
                    skip("Inexact result under a rounding other than half_even (arithmetic rounds half to even)")
                    continue
            if not dq and ctx["precision"] > PREC:
                skip("precision above 34")
                continue
            if not dq and conds & {"overflow", "underflow"}:
                skip("Overflow or Underflow in a context other than std:decimal's")
                continue
        # exponent ranges outside std:decimal's
        def out_of_range(x):
            if x.is_zero():
                return False
            adj = x.adjusted()
            return adj > EMAX or adj < EMIN or x.as_tuple().exponent < ETINY

        if not dq and (out_of_range(a) or out_of_range(b) or (FINITE.match(result) and out_of_range(Decimal(result)))):
            skip("operand or result outside std:decimal's exponent range")
            continue
        # floor against truncation
        if name_op in ("div_floor", "rem") and expected.startswith("ok"):
            if not (b.is_zero() or a.is_zero()) and (a < 0) != (b < 0):
                rem = BIG.remainder(a, b)
                if rem != 0:
                    skip("divideint/remainder truncate toward zero, std:decimal floors (operands of different signs)")
                    continue
        if name_op in ("div_floor", "rem") and expected.startswith("err"):
            pass
        if name_op == "round":
            places = -b.as_tuple().exponent
            line = f"round\t{a_c} {a_e}\t\t{places} {ROUNDING_MODES[ctx['rounding']]}"
        else:
            line = f"{name_op}\t{a_c} {a_e}\t{b_c} {b_e}\t"
        cases.append({"id": tid, "line": line, "expected": expected, "text": f"{op} {operands[0]} {operands[1]} -> {result}"})
    return cases, skipped, total


def section_dectest(args, guion, summary):
    started = time.time()
    archive = fetch_dectest(args.cache)
    zf = zipfile.ZipFile(archive)
    files = {}
    all_cases = []
    total_skipped = {}
    for fname, want in DECTEST_FILES.items():
        data = zf.read(fname)
        digest = hashlib.sha256(data).hexdigest()
        if digest != want:
            raise RuntimeError(f"{fname}: SHA-256 {digest} is not the pinned {want}")
        cases, skipped, total = classify_dectest(fname, data.decode("utf-8"))
        files[fname] = {"sha256": digest, "cases": total, "run": len(cases), "skipped": sum(skipped.values()),
                        "skipped_by_reason": skipped}
        for c in cases:
            c["file"] = fname
        all_cases.extend(cases)
        for k, v in skipped.items():
            total_skipped[k] = total_skipped.get(k, 0) + v
    got = guion.run(DRIVER, [c["line"] for c in all_cases], chunk=4000)
    failures = []
    for c, g in zip(all_cases, got):
        if g == c["expected"]:
            files[c["file"]].setdefault("passed", 0)
            files[c["file"]]["passed"] += 1
        else:
            failures.append((c, g))
    for f in files.values():
        f.setdefault("passed", 0)
    total_cases = sum(f["cases"] for f in files.values())
    run = len(all_cases)
    out = {
        "source": DECTEST_URL,
        "archive_sha256": DECTEST_ARCHIVE_SHA256,
        "files": files,
        "cases": total_cases,
        "run": run,
        "passed": run - len(failures),
        "failed": len(failures),
        "skipped": sum(total_skipped.values()),
        "skipped_by_reason": dict(sorted(total_skipped.items(), key=lambda kv: -kv[1])),
        "seconds": round(time.time() - started, 1),
    }
    summary["dectest"] = out
    for fname, f in files.items():
        print(f"  {fname:<22} {f['cases']:>5} cases  {f['run']:>5} run  {f['passed']:>5} passed  {f['skipped']:>5} skipped")
    print("  skipped by reason:")
    for k, v in out["skipped_by_reason"].items():
        print(f"    {v:>6}  {k}")
    for c, g in failures[:20]:
        print(f"    FAIL {c['file']} {c['id']}: {c['text']}\n      line {c['line']!r}\n      expected {c['expected']}\n      guion    {g}")
    print(f"dectest: {total_cases} cases, {run} run, {out['passed']} passed, {len(failures)} failed, {out['skipped']} skipped")
    return not failures and run > 0


# ---- Section: float ------------------------------------------------------------------------------


def gen_floats(r, count):
    values = []
    while len(values) < count:
        k = r.random()
        if k < 0.30:  # any bit pattern that is a finite number
            x = struct.unpack("<d", struct.pack("<Q", r.getrandbits(64)))[0]
        elif k < 0.42:  # subnormals
            x = struct.unpack("<d", struct.pack("<Q", r.getrandbits(52) | (r.getrandbits(1) << 63)))[0]
        elif k < 0.50:  # the largest
            x = struct.unpack("<d", struct.pack("<Q", (0x7FEF_FFFF_FFFF_FFFF - r.randint(0, 2000)) | (r.getrandbits(1) << 63)))[0]
        elif k < 0.58:  # the smallest
            x = struct.unpack("<d", struct.pack("<Q", r.randint(1, 3000) | (r.getrandbits(1) << 63)))[0]
        elif k < 0.70:  # integers, including above 2^53
            x = float(r.randint(-10**r.randint(1, 22), 10 ** r.randint(1, 22)))
        elif k < 0.82:  # short decimals
            x = r.randint(-10**8, 10**8) / 10 ** r.randint(0, 8)
        elif k < 0.90:
            x = r.uniform(-1, 1) * 10 ** r.randint(-30, 30)
        elif k < 0.95:
            x = r.choice([0.0, -0.0, 1.0, -1.0, 0.1, 0.2, 0.3, 1e22, 1e23, 5e-324, 2.2250738585072014e-308,
                          1.7976931348623157e308, 9007199254740993.0, 4.35, 0.5, 123456789012345680.0])
        else:
            x = r.gauss(0, 1) * 2.0 ** r.randint(-1074, 1023)
        if x != x or x in (float("inf"), float("-inf")):
            continue
        values.append(x)
    return values


def section_float(args, guion, summary):
    started = time.time()
    r = random.Random(args.seed * 1000 + 99)
    values = gen_floats(r, args.cases)
    lines = [repr(x) for x in values]
    got = guion.run(FLOAT_DRIVER, lines)
    # Guion must report the round trip as exact, and the decimal it made must be (checked here, in Python)
    # a value that reads back as the same Float64 with no more significant digits than repr's shortest
    # text: where two shortest texts exist (a tie), either is accepted.
    bad = []
    for x, line, g in zip(values, lines, got):
        fields = g.split(" ")
        problem = None
        if len(fields) != 3 or fields[2] != "same":
            problem = "guion: " + g
        else:
            c, e = int(fields[0]), int(fields[1])
            shortest = len(str(abs(parts(Decimal(line))[0])))
            if float(f"{c}e{e}") != x:
                problem = f"decimal {c}e{e} does not read back as {line} in Python"
            elif (c, e) != parts(dec(c, e)):
                problem = f"decimal {c}e{e} is not normalized"
            elif c != 0 and len(str(abs(c))) > shortest:
                problem = f"decimal {c}e{e} has more digits than repr's {line}"
        if problem:
            bad.append((line, "a shortest exact decimal", problem))
    out = {"seed": args.seed, "cases": len(values), "disagreements": len(bad), "seconds": round(time.time() - started, 1)}
    summary["float"] = out
    for line, want, g in bad[:10]:
        print(f"    FAIL {line}: expected {want}, guion {g}")
    print(f"float round trip: {len(values)} Float64 values, {len(bad)} failures")
    return not bad and values


# ---- Section: guion (formulas against compiled Guion) --------------------------------------------

FORMULA_DRIVER = r'''import "std:types"
import "std:decimal"
import "std:text"
import "std:encoding"
import "std:formula"

fn show(v: FValue) -> Text:
    if v.kind == "number":
        return f"num {v.number.coefficient} {v.number.exponent}"
    if v.kind == "text":
        return "text " + hex_encode(encoding_utf8_encode(v.text))
    if v.kind == "bool":
        if v.flag:
            return "bool true"
        return "bool false"
    if v.kind == "error":
        return "err " + v.text
    return "other " + v.kind

fn run_case(line: Text) -> Text:
    match formula_compile(line, 1):
        Ok(f):
            return show(formula_eval(f, {}, [], 0, "UTC"))
        Err(e):
            return "refused " + e.code

fn main() -> Int:
    match read_text("cases.txt"):
        Ok(text):
            for line in text_split(text, "\n"):
                if len(line) > 0:
                    print(run_case(line))
        Err(e):
            print("cannot read cases.txt")
    return 0
'''

GUION_HEADER = 'import "std:types"\nimport "std:decimal"\nimport "std:encoding"\n\n'
GUION_TYPES = {"num": "Decimal", "text": "Text", "bool": "Bool"}

# Operators by precedence level: or 1, and 2, comparison 3, sum 4, product 5, prefix 6, atom 7.
CMP_OPS = ["==", "!=", "<", "<=", ">", ">="]
TEXT_POOL = ["", "a", "b", "A", "B", "ab", "abc", "Z", "z", "\u00e9", "e", "\u00fc", "\U0001F600", "\uffff", "\U00010000",
             "a b", "x\ty", "q\"q", "back\\slash", "line\nbreak", "cr\rr", "{}", "\u007f", "0", "10", "9", "~", " "]
TEXT_CHARS = list("abBzZ019 !#{}~_") + ["\n", "\t", "\r", '"', "\\", "\u00e9", "\u00fc", "\u4e2d", "\U0001F600",
                                         "\uffff", "\U00010000", "\u007f", "\u0001"]


class Ctx:
    """Helper functions (lazy forms, iserror) of one formula's Guion translation."""

    def __init__(self, index):
        self.index = index
        self.helpers = []

    def helper(self, kind, body_lines):
        name = f"h{self.index}_{len(self.helpers)}"
        self.helpers.append(f"fn {name}() -> Result[{GUION_TYPES[kind]}, StdError]:\n" + "\n".join("    " + l for l in body_lines) + "\n")
        return name


def lit_digits(r, n, underscore):
    ds = "".join(r.choice("0123456789") for _ in range(n))
    if underscore and n > 1:
        out = ds[0]
        for ch in ds[1:]:
            out += ("_" if r.random() < 0.25 else "") + ch
        return out
    return ds


def gen_number_text(r):
    """A number literal as written in a formula (in range; underscores allowed)."""
    u = r.random() < 0.3
    t = r.random()
    if t < 0.28:
        return str(r.choice([0, 0, 0, 1, 1, 2, 2, 3, 5, 7, 10, 12, 100, 255]))
    if t < 0.40:
        return lit_digits(r, r.randint(1, 8), u).lstrip("_") if r.random() < 0.5 else lit_digits(r, r.randint(2, 6), u)
    if t < 0.60:
        return f"{lit_digits(r, r.randint(1, 4), u)}.{lit_digits(r, r.randint(1, 5), u)}"
    if t < 0.74:
        mant = lit_digits(r, r.randint(1, 3), u)
        if r.random() < 0.5:
            mant += "." + lit_digits(r, r.randint(1, 3), u)
        sign = r.choice(["", "+", "-"])
        return f"{mant}{r.choice('eE')}{sign}{lit_digits(r, r.randint(1, 3), u)}"
    if t < 0.80:
        return lit_digits(r, r.randint(30, 44), u)
    if t < 0.84:
        return f"{lit_digits(r, r.randint(1, 20), u)}.{lit_digits(r, r.randint(20, 40), u)}"
    return r.choice(["1e6144", "9.99e6144", "5e6140", "1e3000", "1e-3000", "1e-6176", "1.5e-6176", "6e-6177",
                     "9_999_999_999_999_999_999_999_999_999_999_999e6111", "1e6143", "1e-6143", "4e6000", "3e-6000",
                     "0.000001", "0e999", "00.5", "007", "1.0", "2.50", "1_000_000_000"])


def gen_text_value(r):
    if r.random() < 0.55:
        return r.choice(TEXT_POOL)
    return "".join(r.choice(TEXT_CHARS) for _ in range(r.randint(0, 5)))


def sp(r):
    return r.choice(["", "", " ", " ", "  ", "\t"])


def formula_text_literal(r, s):
    out = ['"']
    for ch in s:
        if ch == "\n":
            out.append("\\n")
        elif ch == "\r":
            out.append("\\r")
        elif ch == "\t":
            out.append("\\t")
        elif ch == '"':
            out.append('\\"')
        elif ch == "\\":
            out.append("\\\\")
        elif 0x20 <= ord(ch) < 0x7F and r.random() < 0.95:
            out.append(ch)
        elif ord(ch) >= 0x80 and r.random() < 0.5:
            out.append(ch)
        else:
            h = format(ord(ch), r.choice(["x", "X", "06x", "04x", "X"]))
            out.append("\\u{" + h + "}")
    out.append('"')
    return "".join(out)


def guion_text_literal(s):
    out = ['"']
    for ch in s:
        if ch == '"':
            out.append('\\"')
        elif ch == "\\":
            out.append("\\\\")
        elif 0x20 <= ord(ch) < 0x7F and ch not in "{}":
            out.append(ch)
        else:
            out.append("\\u{%x}" % ord(ch))
    out.append('"')
    return "".join(out)


# A tree node is a dict: k (result kind), op, and children in "a".
def lit_num(r):
    return {"k": "num", "op": "numlit", "text": gen_number_text(r)}


# While true, gen leaves out abs, round, trunc and int: the registry gives them the result kind "any" (money
# passes through them), so formula_compile cannot see a misuse of their result, and it is found when the
# formula runs (R_FORMULA_TYPE), or never when a lazy form skips it. Guion's types always know. Ill-typed
# formulas are built without them so that both compilers must refuse the formula as written.
NOFN = [False]


def gen(r, kind, depth, size):
    """A well-typed expression of the kind. `size` is a mutable budget."""
    size[0] -= 1
    leaf = depth <= 0 or size[0] <= 0 or r.random() < 0.18
    if kind == "num":
        if leaf:
            return lit_num(r)
        t = r.random()
        if NOFN[0] and 0.72 <= t < 0.92:
            t = 0.5
        if t < 0.10:
            return {"k": "num", "op": "neg", "a": [gen(r, "num", depth - 1, size)]}
        if t < 0.62:
            op = r.choice(["*", "/", "//", "%", "+", "-", "+", "-", "*", "/"])
            return {"k": "num", "op": "bin", "sym": op, "a": [gen(r, "num", depth - 1, size), gen(r, "num", depth - 1, size)]}
        if t < 0.72:
            return {"k": "num", "op": "if", "a": [gen(r, "bool", depth - 1, size), gen(r, "num", depth - 1, size), gen(r, "num", depth - 1, size)]}
        if t < 0.78:
            return {"k": "num", "op": "fn", "name": "abs", "a": [gen(r, "num", depth - 1, size)]}
        if t < 0.88:
            name = r.choice(["round", "trunc"])
            args = [gen(r, "num", depth - 1, size)]
            digits = r.choice([None, None, 0, 1, 2, 3, 6, -1, -2, 40, 8000, -8000])
            return {"k": "num", "op": "fn", "name": name, "a": args, "digits": digits}
        if t < 0.92:
            return {"k": "num", "op": "fn", "name": "int", "a": [gen(r, "num", depth - 1, size)]}
        if t < 0.97:
            return {"k": "num", "op": "power", "a": [gen(r, "num", depth - 1, size)], "n": r.choice([-4, -2, -1, 0, 1, 2, 3, 5, 8, 33, 100])}
        return {"k": "num", "op": "paren", "a": [gen(r, "num", depth - 1, size)]}
    if kind == "text":
        if leaf:
            return {"k": "text", "op": "textlit", "value": gen_text_value(r)}
        t = r.random()
        if t < 0.70:
            return {"k": "text", "op": "bin", "sym": "+", "a": [gen(r, "text", depth - 1, size), gen(r, "text", depth - 1, size)]}
        if t < 0.90:
            return {"k": "text", "op": "if", "a": [gen(r, "bool", depth - 1, size), gen(r, "text", depth - 1, size), gen(r, "text", depth - 1, size)]}
        return {"k": "text", "op": "paren", "a": [gen(r, "text", depth - 1, size)]}
    # bool
    if leaf:
        t = r.random()
        if t < 0.4:
            return {"k": "bool", "op": "boollit", "value": r.random() < 0.5, "call": r.random() < 0.2}
        # a leaf comparison of literals
        sub = r.choice(["num", "text"])
        return {"k": "bool", "op": "bin", "sym": r.choice(CMP_OPS), "a": [gen(r, sub, 0, size), gen(r, sub, 0, size)]}
    t = r.random()
    if t < 0.22:
        sub = r.choice(["num", "num", "text"])
        return {"k": "bool", "op": "bin", "sym": r.choice(CMP_OPS), "a": [gen(r, sub, depth - 1, size), gen(r, sub, depth - 1, size)]}
    if t < 0.28:
        return {"k": "bool", "op": "bin", "sym": r.choice(["==", "!="]), "a": [gen(r, "bool", depth - 1, size), gen(r, "bool", depth - 1, size)]}
    if t < 0.52:
        return {"k": "bool", "op": "bin", "sym": r.choice(["and", "or"]), "a": [gen(r, "bool", depth - 1, size), gen(r, "bool", depth - 1, size)]}
    if t < 0.60:
        return {"k": "bool", "op": "not", "a": [gen(r, "bool", depth - 1, size)], "call": r.random() < 0.3}
    if t < 0.70:
        n = r.choice([1, 2, 3, 4])
        return {"k": "bool", "op": "logic", "name": r.choice(["and", "or"]), "a": [gen(r, "bool", depth - 1, size) for _ in range(n)]}
    if t < 0.80:
        return {"k": "bool", "op": "iserror", "a": [gen(r, r.choice(["num", "num", "text", "bool"]), depth - 1, size)]}
    if t < 0.90:
        return {"k": "bool", "op": "if", "a": [gen(r, "bool", depth - 1, size), gen(r, "bool", depth - 1, size), gen(r, "bool", depth - 1, size)]}
    return {"k": "bool", "op": "paren", "a": [gen(r, "bool", depth - 1, size)]}


# ---- Formula text ---------------------------------------------------------------------------------

def prec_of(n):
    op = n["op"]
    if op == "bin":
        s = n["sym"]
        return {"or": 1, "and": 2, "==": 3, "!=": 3, "<": 3, "<=": 3, ">": 3, ">=": 3, "+": 4, "-": 4,
                "*": 5, "/": 5, "//": 5, "%": 5}[s]
    if op in ("neg",) or (op == "not" and not n.get("call")):
        return 6
    return 7


def render(r, n, need):
    """Formula text of the node where an operator of precedence `need` stands; add parentheses if lower."""
    s = render_inner(r, n)
    if prec_of(n) < need or (r.random() < 0.06 and n["op"] != "numlit"):
        return "(" + sp(r) + s + sp(r) + ")"
    return s


def render_inner(r, n):
    op = n["op"]
    if op == "numlit":
        return n["text"]
    if op == "textlit":
        return formula_text_literal(r, n["value"])
    if op == "boollit":
        v = "true" if n["value"] else "false"
        return v + "()" if n.get("call") else v
    if op == "paren":
        return "(" + sp(r) + render(r, n["a"][0], 0) + sp(r) + ")"
    if op == "neg":
        return "-" + sp(r) + render(r, n["a"][0], 6)
    if op == "not":
        if n.get("call"):
            return "not" + sp(r) + "(" + sp(r) + render(r, n["a"][0], 0) + sp(r) + ")"
        return "not " + render(r, n["a"][0], 6)
    if op == "bin":
        p = prec_of(n)
        sym = n["sym"]
        a = render(r, n["a"][0], p)
        b = render(r, n["a"][1], p + 1)
        if sym in ("and", "or"):
            # word operators need a separator unless a parenthesis or quote is adjacent
            return a + " " + sym + " " + b
        return a + sp(r) + sym + sp(r) + b
    if op == "if":
        return "if" + sp(r) + "(" + sp(r) + (sp(r) + "," + sp(r)).join(render(r, x, 0) for x in n["a"]) + sp(r) + ")"
    if op == "fn":
        args = [render(r, n["a"][0], 0)]
        if n.get("digits") is not None:
            args.append(str(n["digits"]) if n["digits"] >= 0 else "-" + sp(r) + str(-n["digits"]))
        return n["name"] + sp(r) + "(" + sp(r) + (sp(r) + "," + sp(r)).join(args) + sp(r) + ")"
    if op == "power":
        e = n["n"]
        ex = str(e) if e >= 0 else "-" + sp(r) + str(-e)
        return "power" + sp(r) + "(" + sp(r) + render(r, n["a"][0], 0) + sp(r) + "," + sp(r) + ex + sp(r) + ")"
    if op == "logic":
        return n["name"] + sp(r) + "(" + sp(r) + (sp(r) + "," + sp(r)).join(render(r, x, 0) for x in n["a"]) + sp(r) + ")"
    if op == "iserror":
        return "iserror" + sp(r) + "(" + sp(r) + render(r, n["a"][0], 0) + sp(r) + ")"
    raise ValueError(op)


# ---- Guion text -----------------------------------------------------------------------------------

def code_of(n, ctx):
    """Guion expression for the node, of the Guion type of its kind, using ? for failures."""
    op = n["op"]
    k = n["k"]
    if op == "numlit":
        return 'decimal_parse("%s")?' % n["text"].replace("_", "")
    if op == "textlit":
        return guion_text_literal(n["value"])
    if op == "boollit":
        return "true" if n["value"] else "false"
    if op == "paren":
        return code_of(n["a"][0], ctx)
    kinds = [c["k"] for c in n["a"]] if "a" in n else []
    if op == "neg":
        c = code_of(n["a"][0], ctx)
        return f"decimal_neg({c})" if kinds[0] == "num" else f"(-{c})"
    if op == "not":
        return f"(not {code_of(n['a'][0], ctx)})"
    if op == "bin":
        sym = n["sym"]
        a, b = (code_of(c, ctx) for c in n["a"])
        if sym in ("and", "or"):
            return f"({a} {sym} {b})"
        if sym in CMP_OPS:
            if kinds == ["num", "num"]:
                return f"(decimal_compare({a}, {b}) {sym} 0)"
            return f"({a} {sym} {b})"
        if kinds == ["num", "num"]:
            fn = {"*": "mul", "/": "div", "//": "div_floor", "%": "rem", "+": "add", "-": "sub"}[sym]
            return f"decimal_{fn}({a}, {b})?"
        if sym == "+" and kinds == ["text", "text"]:
            return f"({a} + {b})"
        # ill-typed: Guion's own operator on the operands as they are
        if "num" in kinds:
            fn = {"*": "mul", "/": "div", "//": "div_floor", "%": "rem", "+": "add", "-": "sub"}[sym]
            return f"decimal_{fn}({a}, {b})?"
        return f"({a} {sym} {b})"
    if op == "if":
        ct, tt, et = (code_of(c, ctx) for c in n["a"])
        return ctx.helper(k, [f"if {ct}:", f"    return Ok({tt})", f"return Ok({et})"]) + "()?"
    if op == "logic":
        return "(" + f" {n['name']} ".join(code_of(c, ctx) for c in n["a"]) + ")"
    if op == "iserror":
        inner = ctx.helper(n["a"][0]["k"], [f"return Ok({code_of(n['a'][0], ctx)})"])
        return ctx.helper("bool", [f"match {inner}():", "    Ok(_):", "        return Ok(false)", "    Err(_):", "        return Ok(true)"]) + "()?"
    if op == "fn":
        a = code_of(n["a"][0], ctx)
        name = n["name"]
        if name == "abs":
            return f"decimal_abs({a})"
        mode = {"round": "half_up", "trunc": "down", "int": "floor"}[name]
        d = n.get("digits")
        return f'decimal_round({a}, {0 if d is None else d}, "{mode}")?'
    if op == "power":
        return f"decimal_pow_int({code_of(n['a'][0], ctx)}, {n['n']})?"
    raise ValueError(op)


def guion_function(i, n):
    ctx = Ctx(i)
    body = code_of(n, ctx)
    k = n["k"]
    show = {"num": 'f"num {v.coefficient} {v.exponent}"',
            "text": '"text " + hex_encode(encoding_utf8_encode(v))',
            "bool": '"bool true" if v else "bool false"'}[k]
    if k == "bool":
        show_lines = ["            if v:", '                return "bool true"', '            return "bool false"']
    else:
        show_lines = [f"            return {show}"]
    out = "".join(ctx.helpers)
    out += f"fn e{i}() -> Result[{GUION_TYPES[k]}, StdError]:\n    return Ok({body})\n\n"
    out += f"fn r{i}() -> Text:\n    match e{i}():\n        Ok(v):\n" + "\n".join(show_lines) + "\n"
    out += '        Err(e):\n            return "err " + e.code\n\n'
    return out


def guion_program(items):
    """items: list of (i, node). A program printing one line per item."""
    parts = [GUION_HEADER]
    for i, n in items:
        parts.append(guion_function(i, n))
    parts.append("fn main() -> Int:\n")
    for i, _ in items:
        parts.append(f"    print(r{i}())\n")
    parts.append("    return 0\n")
    return "".join(parts)


# ---- Ill-typed formulas ---------------------------------------------------------------------------

def bad_node(r, depth, size):
    """An ill-typed node whose children are well typed, and the kind it nominally yields."""
    num = lambda: gen(r, "num", depth, size)
    txt = lambda: gen(r, "text", depth, size)
    boo = lambda: gen(r, "bool", depth, size)
    gens = {"num": num, "text": txt, "bool": boo}
    t = r.random()
    if t < 0.28:
        sym = r.choice(["*", "/", "//", "%", "+", "-"])
        ka, kb = r.choice([("num", "text"), ("text", "num"), ("num", "bool"), ("bool", "num"), ("text", "bool"),
                           ("bool", "text"), ("bool", "bool"), ("text", "text"), ("num", "text")])
        if sym == "+" and (ka, kb) == ("text", "text"):
            ka, kb = "text", "num"
        return {"k": "num" if "num" in (ka, kb) else ka, "op": "bin", "sym": sym, "a": [gens[ka](), gens[kb]()]}
    if t < 0.38:
        ka = r.choice(["text", "bool"])
        return {"k": "num", "op": "neg", "a": [gens[ka]()]}
    if t < 0.50:
        ka = r.choice(["num", "text"])
        return {"k": "bool", "op": "not", "a": [gens[ka]()], "call": r.random() < 0.3}
    if t < 0.70:
        ka, kb = r.choice([("num", "text"), ("text", "num"), ("num", "bool"), ("bool", "num"), ("text", "bool"), ("bool", "text")])
        return {"k": "bool", "op": "bin", "sym": r.choice(CMP_OPS), "a": [gens[ka](), gens[kb]()]}
    if t < 0.84:
        ka, kb = r.choice([("num", "bool"), ("bool", "num"), ("text", "bool"), ("bool", "text"), ("num", "num"), ("text", "text")])
        return {"k": "bool", "op": "bin", "sym": r.choice(["and", "or"]), "a": [gens[ka](), gens[kb]()]}
    if t < 0.92:
        ka = r.choice(["num", "text"])
        return {"k": "num", "op": "if", "a": [gens[ka](), num(), num()]}
    ka = r.choice(["text", "bool"])
    return {"k": "num", "op": r.choice(["fn", "fn"]), "name": r.choice(["abs", "round", "int", "trunc"]), "a": [gens[ka]()]}


def walk(n, out):
    out.append(n)
    for c in n.get("a", []):
        walk(c, out)
    return out


def gen_ill_typed(r):
    NOFN[0] = True
    bad = bad_node(r, r.choice([0, 1, 2]), [r.randint(2, 12)])
    NOFN[0] = False
    if r.random() < 0.5:
        return bad
    host = gen(r, bad["k"], r.choice([1, 2, 3]), [r.randint(4, 14)])
    slots = [m for m in walk(host, []) if m["k"] == bad["k"] and m["op"] not in ("iserror",)]
    if not slots:
        return bad
    target = r.choice(slots)
    target.clear()
    target.update(bad)
    return host


# ---- Literals beyond the Decimal range --------------------------------------------------------------

LIMIT_LITERALS = ["1e6145", "1e99999", "9.99e6145", "1_0e6144", "1e-6177", "5e-6177", "1e-99999", "123e-6180", "1e100000000000",
                  "1e-100000000000", "9e6144", "1e6144", "1e-6176", "6e-6177", "5.1e-6177", "0e99999", "0e-99999", "1e6144_0"]


def section_guion(args, guion, summary):
    started = time.time()
    r = random.Random(args.seed * 1000 + 55)
    items = []  # (index, node)
    formulas = []  # (formula text, kind or None, category)
    for _ in range(args.formulas):
        depth = r.choice([1, 2, 2, 3, 3, 4, 5])
        node = gen(r, r.choice(["num", "num", "num", "text", "bool", "bool", "bool"]), depth, [r.randint(3, 40)])
        text = render(r, node, 0)
        formulas.append((sp(r) + text + sp(r), node, "well"))
    ill = []
    for _ in range(args.ill_typed):
        node = gen_ill_typed(r)
        ill.append((render(r, node, 0), node, "ill"))
    limit = []
    for lit in LIMIT_LITERALS:
        for form in ["{}", "-{}", "{} + 1", "1 + {}", "{}"]:
            limit.append((form.format(lit), lit, form))

    # Formula side: every formula text, one run.
    all_texts = [f[0] for f in formulas] + [f[0] for f in ill] + [f[0] for f in limit]
    got_formula = guion.run(FORMULA_DRIVER, all_texts, chunk=2500)
    f_well = got_formula[: len(formulas)]
    f_ill = got_formula[len(formulas): len(formulas) + len(ill)]
    f_limit = got_formula[len(formulas) + len(ill):]

    # Guion side: well-typed programs, in chunks.
    per_program = args.per_program
    programs = []
    for start in range(0, len(formulas), per_program):
        programs.append([(i, formulas[i][1]) for i in range(start, min(start + per_program, len(formulas)))])
    tmp_root = tempfile.mkdtemp(prefix="guion-crosscheck-d-")

    def run_program(src, tag):
        work = os.path.join(tmp_root, tag)
        os.makedirs(work)
        with open(os.path.join(work, "main.gu"), "w", encoding="utf-8") as f:
            f.write(src)
        res = subprocess.run([guion.binary, "run", "--no-prompt", "main.gu"], cwd=work, capture_output=True, env=guion.env)
        return res

    def run_item(args_):
        idx, chunk = args_
        res = run_program(guion_program(chunk), f"w{idx}")
        if res.returncode != 0:
            raise RuntimeError(f"guion failed on program {idx}: {res.stderr.decode(errors='replace')[:1500]}")
        out = res.stdout.decode("utf-8").split("\n")
        if out and out[-1] == "":
            out.pop()
        if len(out) != len(chunk):
            raise RuntimeError(f"program {idx} printed {len(out)} lines for {len(chunk)} formulas")
        return out

    t0 = time.time()
    with concurrent.futures.ThreadPoolExecutor(max_workers=guion.jobs) as pool:
        outs = list(pool.map(run_item, list(enumerate(programs))))
    g_well = [line for o in outs for line in o]
    guion_seconds = time.time() - t0

    def norm_num(c, e):
        c, e = int(c), int(e)
        if c == 0:
            return (0, 0)
        while c % 10 == 0:
            c //= 10
            e += 1
        return (c, e)

    def same(fl, gl):
        a, b = fl.split(" "), gl.split(" ")
        if a[0] == "num" and b[0] == "num":
            return norm_num(a[1], a[2]) == norm_num(b[1], b[2])
        return fl == gl

    bad = []
    by_code = {}
    kinds = {"num": 0, "text": 0, "bool": 0}
    for (text, node, _), fl, gl in zip(formulas, f_well, g_well):
        kinds[node["k"]] += 1
        key = fl.split(" ")[0] + (":" + fl.split(" ")[1] if fl.startswith("err") else "")
        by_code[key] = by_code.get(key, 0) + 1
        if not same(fl, gl):
            bad.append(("well-typed", text, fl, gl))

    # Ill-typed: formula_compile must refuse with E_FORMULA_TYPE and `guion check` must refuse the program.
    def check_ill(args_):
        i, (text, node, _) = args_
        work = os.path.join(tmp_root, f"i{i}")
        os.makedirs(work)
        with open(os.path.join(work, "main.gu"), "w", encoding="utf-8") as f:
            f.write(GUION_HEADER + guion_function(0, node) + "fn main() -> Int:\n    print(r0())\n    return 0\n")
        chk = subprocess.run([guion.binary, "check", "--json", "main.gu"], cwd=work, capture_output=True, env=guion.env)
        diag = (chk.stdout.decode() + chk.stderr.decode()).strip()
        code = None
        m = re.search(r'"code":"([A-Z_]+)"', diag)
        if m:
            code = m.group(1)
        return chk.returncode, code, diag[:300]

    t1 = time.time()
    with concurrent.futures.ThreadPoolExecutor(max_workers=guion.jobs) as pool:
        ill_results = list(pool.map(check_ill, list(enumerate(ill))))
    ill_seconds = time.time() - t1
    refused_codes = {}
    guion_refusal_codes = {}
    for (text, node, _), fl, (rc, code, diag) in zip(ill, f_ill, ill_results):
        refused_codes[fl] = refused_codes.get(fl, 0) + 1
        guion_refusal_codes[code or "none"] = guion_refusal_codes.get(code or "none", 0) + 1
        if fl != "refused E_FORMULA_TYPE":
            bad.append(("ill-typed", text, fl, "guion check: " + (code or "accepted")))
        elif rc == 0 or not (code or "").startswith("E_TYPE"):
            bad.append(("ill-typed", text, fl, f"guion check: rc {rc} {diag}"))

    # Literal limits: formula says E_FORMULA_LIMIT exactly when decimal_parse overflows or rounds a nonzero
    # literal to zero; every other literal is a number both ways.
    limit_items = []
    parse_driver = GUION_HEADER + 'import "std:text"\n\nfn run_case(line: Text) -> Text:\n    match decimal_parse(line):\n        Ok(d):\n            return f"num {d.coefficient} {d.exponent}"\n        Err(e):\n            return "err " + e.code\n\nfn main() -> Int:\n    match read_text("cases.txt"):\n        Ok(text):\n            for line in text_split(text, "\\n"):\n                if len(line) > 0:\n                    print(run_case(line))\n        Err(e):\n            print("cannot read cases.txt")\n    return 0\n'
    limit_lits = [lit for _, lit, _ in limit]
    g_limit_parse = guion.run(parse_driver, [lit.replace("_", "") for lit in limit_lits], chunk=2500)
    # And the whole-formula result in Guion for the compound forms: the literal is evaluated first.
    limit_nodes = []
    for (text, lit, form), gp in zip(limit, g_limit_parse):
        limit_nodes.append({"k": "num", "op": "numlit", "text": lit})
    expected_limit = 0
    limit_counts = {"formula_limit": 0, "formula_ok": 0}
    for (text, lit, form), fl, gp in zip(limit, f_limit, g_limit_parse):
        clean = lit.replace("_", "")
        mant = clean.lower().split("e")[0].replace(".", "")
        nonzero = mant.strip("0") != ""
        parse_out_of_range = gp == "err R_DECIMAL_OVERFLOW" or (gp == "num 0 0" and nonzero)
        if fl == "refused E_FORMULA_LIMIT":
            limit_counts["formula_limit"] += 1
            if not parse_out_of_range:
                bad.append(("literal-limit", text, fl, "decimal_parse: " + gp))
        else:
            limit_counts["formula_ok"] += 1
            if parse_out_of_range:
                bad.append(("literal-limit", text, fl, "decimal_parse: " + gp))
            elif form == "{}":
                if not same(fl, gp):
                    bad.append(("literal-limit", text, fl, "decimal_parse: " + gp))
    shutil.rmtree(tmp_root, ignore_errors=True)

    out = {
        "seed": args.seed,
        "formulas": len(formulas) + len(ill) + len(limit),
        "well_typed": len(formulas),
        "well_typed_by_kind": kinds,
        "well_typed_by_result": dict(sorted(by_code.items())),
        "ill_typed": len(ill),
        "ill_typed_formula_refusals": refused_codes,
        "ill_typed_guion_refusals": guion_refusal_codes,
        "literal_limit": len(limit),
        "literal_limit_outcomes": limit_counts,
        "refused": len(ill) + limit_counts["formula_limit"],
        "formulas_per_program": per_program,
        "guion_programs": len(programs),
        "excluded": ["Bool ordering (false < true): Guion's < <= > >= take no Bool operands (E_TYPE_OPERATOR)",
                     "if with branches of different kinds: formula_compile accepts it (the untaken branch is not read), Guion's types do not"],
        "disagreements": len(bad),
        "seconds": round(time.time() - started, 1),
        "guion_run_seconds": round(guion_seconds, 1),
        "ill_typed_check_seconds": round(ill_seconds, 1),
    }
    summary["guion"] = out
    print(f"guion cross-check: {out['formulas']} formulas ({len(formulas)} well-typed {kinds}, {len(ill)} ill-typed, "
          f"{len(limit)} literal-limit), {len(bad)} disagreements ({out['seconds']} s)")
    print(f"  well-typed results: {out['well_typed_by_result']}")
    print(f"  ill-typed: formula {refused_codes}, guion check {guion_refusal_codes}")
    print(f"  literal limits: {limit_counts}")
    for kind, text, fl, gl in bad[:12]:
        print(f"    DISAGREE ({kind}) {text!r}\n      formula: {fl}\n      guion:   {gl}")
    return not bad and len(formulas) > 0


# ---- Section: elementary -------------------------------------------------------------------------
#
# The oracle for sqrt, exp, ln, log10 and power is Python's decimal module at a working precision P
# (60, then 120, 300, 800 digits) in a context with no exponent limits; the value it gives is within
# one unit of its last place (correctly rounded for sqrt, exp, ln and log10; for power, which the
# module computes from exp and ln, a bound of two units is used). The answer is the CTX rounding of
# both ends of that bound when they agree, so every expected value is the exact value rounded once.
# Results the module flags exact are rounded directly. For the trigonometric functions there is no
# function in the module: they are computed here at the same precisions with series (Taylor for sin
# and cos after reducing x by a multiple of pi/2 taken from 7,400 digits of pi by Machin's formula;
# Euler's series for atan after one halving; asin x = 2 atan(x / (1 + sqrt(1 - x^2))), acos x =
# 2 atan(sqrt((1 - x) / (1 + x)))), with a bound of three units, and the whole computation is repeated
# at a second ladder of precisions (75, 150, 330, 830); the two must give the same answer.

ELEM_OPS = ["sqrt", "exp", "ln", "log10", "log", "pow", "sin", "cos", "tan", "asin", "acos", "atan", "atan2"]
ELEM_LADDER = (60, 120, 300, 800)
ELEM_LADDER_2 = (75, 150, 330, 830)
PI_DIGITS = 7400
_PI_INT = []


def _arctan_inv(x, scale):
    total = term = scale // x
    x2 = x * x
    n = 1
    sign = -1
    while term:
        term //= x2
        total += sign * (term // (2 * n + 1))
        sign = -sign
        n += 1
    return total


def pi_int():
    """floor(pi x 10^PI_DIGITS), from Machin's formula with 30 guard digits."""
    if not _PI_INT:
        scale = 10 ** (PI_DIGITS + 30)
        _PI_INT.append((4 * (4 * _arctan_inv(5, scale) - _arctan_inv(239, scale))) // 10**30)
    return _PI_INT[0]


def wide(prec):
    return decimal.Context(prec=prec, rounding=decimal.ROUND_HALF_EVEN, Emin=decimal.MIN_EMIN,
                           Emax=decimal.MAX_EMAX, traps=[], flags=[], clamp=0)


def pi_at(ctx):
    n = ctx.prec + 10
    return ctx.plus(dec(pi_int() // 10 ** (PI_DIGITS - n), -n))


def settle(compute, ladder, tol, tie=0):
    """The expected line: compute(ctx) at each precision of the ladder until both ends of the bound round
    alike in CTX. compute returns a Decimal or an error line.

    tie: when no precision decides, the value is within a few units of the 800th digit of a halfway
    point. For power that means an exact value (tie=0: rounded as it is). For sin, tan, atan and asin of
    a tiny argument it means the argument itself is halfway (a 35-digit argument, or the quotient of
    atan2), and the cubic term of the series, whose sign is known, decides: sin x and atan x lie below x
    in magnitude (tie=-1), tan x and asin x above it (tie=+1)."""
    last = None
    for p in ladder:
        ctx = wide(p)
        value = compute(ctx)
        if isinstance(value, str):
            return value
        if value.is_nan():
            return err_line("R_DECIMAL_DOMAIN")
        if value.is_infinite():
            return err_line("R_DECIMAL_OVERFLOW")
        if not ctx.flags[decimal.Inexact]:
            return finish(lambda: CTX.plus(value))
        if value == 0:
            # Below the context's own exponent limit (about 10^-10^18): far below CTX's range.
            return ok_line(Decimal(0))
        unit = dec(tol, value.adjusted() - p + 1)
        lo = finish(lambda: CTX.plus(BIG.subtract(value, unit)))
        hi = finish(lambda: CTX.plus(BIG.add(value, unit)))
        if lo == hi:
            return lo
        last = value
    if tie != 0 and last is not None and last != 0:
        nudged = BIG.multiply(last, BIG.add(Decimal(1), dec(tie, -1000)))
        return finish(lambda: CTX.plus(nudged))
    # Undecided at every precision: an exact value the module flagged inexact shows as a short
    # coefficient followed by zeros at 800 digits.
    if last is not None and last != 0:
        c, e = parts(last)
        if digits_of(c) <= 120:
            return finish(lambda: CTX.plus(dec(c, e)))
    return None


def t_series_sin_cos(x, ctx):
    """(sin x, cos x) at ctx.prec digits (ctx.prec + 20 inside)."""
    w = wide(ctx.prec + 20)
    c, e = parts(x)
    if x.adjusted() < 0:
        k = 0
        r = x
    else:
        n = x.adjusted() + w.prec + 60
        big_pi = pi_int() // 10 ** (PI_DIGITS - n)
        x2 = 2 * c * 10 ** (e + n)
        k = (2 * x2 + big_pi) // (2 * big_pi)
        r = w.divide(Decimal(x2 - k * big_pi), dec(2, n))
    r2 = w.multiply(r, r)
    s = term = r
    i = 1
    while True:
        term = w.divide(w.multiply(term, w.minus(r2)), Decimal((2 * i) * (2 * i + 1)))
        if term == 0 or term.adjusted() < s.adjusted() - w.prec - 2:
            break
        s = w.add(s, term)
        i += 1
    co = term = Decimal(1)
    i = 1
    while True:
        term = w.divide(w.multiply(term, w.minus(r2)), Decimal((2 * i - 1) * (2 * i)))
        if term == 0 or term.adjusted() < -w.prec - 2:
            break
        co = w.add(co, term)
        i += 1
    q = k % 4
    sin_x, cos_x = [(s, co), (co, w.minus(s)), (w.minus(s), w.minus(co)), (w.minus(co), s)][q]
    ctx.flags[decimal.Inexact] = True
    return ctx.plus(sin_x), ctx.plus(cos_x)


def t_atan(x, ctx):
    """atan x at ctx.prec digits: pi/2 - atan(1/x) above 1; one halving, then Euler's series."""
    w = wide(ctx.prec + 20)
    if x == 0:
        return Decimal(0)
    if x.copy_abs() > 1:
        half = w.divide(pi_at(w), 2)
        inner = t_atan(w.divide(Decimal(1), x), w)
        return ctx.plus(w.subtract(half, inner) if x > 0 else w.subtract(w.minus(half), inner))
    t = w.divide(x, w.add(1, w.sqrt(w.add(1, w.multiply(x, x)))))
    t2 = w.multiply(t, t)
    one_t2 = w.add(1, t2)
    y = w.divide(t2, one_t2)
    term = w.divide(t, one_t2)
    total = term
    n = 0
    while True:
        n += 1
        term = w.divide(w.multiply(w.multiply(term, y), 2 * n), 2 * n + 1)
        if term == 0 or term.adjusted() < total.adjusted() - w.prec - 2:
            break
        total = w.add(total, term)
    ctx.flags[decimal.Inexact] = True
    return ctx.plus(w.multiply(2, total))


def o_elem(op, a, b, ladder):
    x = dec(*a)
    y = dec(*b) if b is not None else None
    if op == "sqrt":
        if x < 0:
            return err_line("R_DECIMAL_DOMAIN")
        return settle(lambda c: c.sqrt(x), ladder, 1)
    if op == "exp":
        return settle(lambda c: c.exp(x), ladder, 1)
    if op == "ln":
        if x <= 0:
            return err_line("R_DECIMAL_DOMAIN")
        return settle(lambda c: c.ln(x), ladder, 1)
    if op == "log10":
        if x <= 0:
            return err_line("R_DECIMAL_DOMAIN")
        return settle(lambda c: c.log10(x), ladder, 1)
    if op == "log":
        if x <= 0 or y <= 0 or y == 1:
            return err_line("R_DECIMAL_DOMAIN")
        if x == 1:
            return ok_line(Decimal(0))
        return settle(lambda c: c.divide(c.ln(x), c.ln(y)), ladder, 3)
    if op == "pow":
        if y == 0:
            return err_line("R_DIV_ZERO") if x == 0 else ok_line(Decimal(1))
        if x == 0:
            return ok_line(Decimal(0)) if y > 0 else err_line("R_DIV_ZERO")
        if x < 0 and y != y.to_integral_value(context=BIG):
            return err_line("R_DECIMAL_DOMAIN")
        return settle(lambda c: c.power(x, y), ladder, 2)
    if op in ("sin", "cos", "tan"):
        if x.adjusted() > EMAX:
            return err_line("R_DECIMAL_OVERFLOW")
        if x == 0:
            return ok_line(Decimal(1 if op == "cos" else 0))
        def f(c):
            s, co = t_series_sin_cos(x, c)
            return {"sin": s, "cos": co, "tan": c.divide(s, co) if op == "tan" else None}[op]
        return settle(f, ladder, 3, {"sin": -1, "cos": 0, "tan": 1}[op])
    if op == "atan":
        if x == 0:
            return ok_line(Decimal(0))
        return settle(lambda c: t_atan(x, c), ladder, 3, -1)
    if op in ("asin", "acos"):
        if x.copy_abs() > 1:
            return err_line("R_DECIMAL_DOMAIN")
        if op == "asin" and x == 0:
            return ok_line(Decimal(0))
        if op == "acos" and x == 1:
            return ok_line(Decimal(0))
        def f(c):
            w = wide(c.prec + 20)
            if op == "asin":
                if x.copy_abs() == 1:
                    v = w.divide(pi_at(w), 2 if x > 0 else -2)
                else:
                    inner = w.divide(x, w.add(1, w.sqrt(w.multiply(w.subtract(1, x), w.add(1, x)))))
                    v = w.multiply(2, t_atan(inner, w))
            else:
                if x == -1:
                    v = pi_at(w)
                else:
                    v = w.multiply(2, t_atan(w.sqrt(w.divide(w.subtract(1, x), w.add(1, x))), w))
            c.flags[decimal.Inexact] = True
            return c.plus(v)
        return settle(f, ladder, 3, 1 if op == "asin" else 0)
    if op == "atan2":
        if x == 0 and y == 0:
            return err_line("R_DECIMAL_DOMAIN")
        if x == 0:
            return ok_line(Decimal(0)) if y > 0 else settle(lambda c: c.plus(pi_at(c)), ladder, 3)
        def f(c):
            w = wide(c.prec + 20)
            pi = pi_at(w)
            if y == 0:
                v = w.divide(pi, 2 if x > 0 else -2)
            else:
                v = t_atan(w.divide(x, y), w)
                if y < 0:
                    v = w.add(v, pi) if x >= 0 else w.subtract(v, pi)
            c.flags[decimal.Inexact] = True
            return c.plus(v)
        return settle(f, ladder, 3, -1 if y > 0 else 0)
    raise ValueError(op)


def o_elem_checked(op, a, b):
    first = o_elem(op, a, b, ELEM_LADDER)
    if op in ("sin", "cos", "tan", "asin", "acos", "atan", "atan2"):
        second = o_elem(op, a, b, ELEM_LADDER_2)
        if first != second:
            return None
    return first


def e_num(r, lo, hi, digits=None, sign=None):
    """A value with the given digit count (random 1 to 34 by default) and adjusted exponent in lo..hi."""
    d = digits or r.choice([1, 2, 3, 5, 8, 12, 17, 20, 25, 30, 33, 34, 34, 34])
    c = rnd_digits(r, d)
    adj = r.randint(lo, hi)
    if sign is None:
        sign = r.choice([1, -1])
    return sign * c, adj - d + 1


def e_round34(value, sign=1):
    """The 34-digit rounding of a positive exact Decimal, as (coefficient, exponent)."""
    v = CTX.plus(value)
    c, e = parts(v)
    return sign * c, e


def e_near_one(r):
    j = r.randint(1, 34)
    k = rnd_digits(r, r.randint(1, max(1, 34 - j)))
    v = BIG.add(Decimal(1), dec(r.choice([1, -1]) * k, -j - digits_of(k) + 1))
    return e_round34(v) if v > 0 else (1, 0)


def e_pi_multiple(r):
    k = r.choice([r.randint(1, 40), r.randint(1, 10**4), r.randint(1, 10**8), r.randint(1, 10**30)])
    n = 120
    v = dec(k * (pi_int() // 10 ** (PI_DIGITS - n)), -n - 1)  # k pi / 2, to 120 places
    v = BIG.multiply(v, Decimal(5))  # k pi/2 = k pi x 5 x 10^-1
    c, e = e_round34(v)
    if r.random() < 0.5:
        c += r.choice([-1, 1, -2, 2, 0])
    return c * r.choice([1, -1]), e


def gen_elem(op, r):
    hard = r.random() < 0.5
    if op == "sqrt":
        if not hard:
            return (e_num(r, -6176, 6144, sign=1) if r.random() < 0.8 else rnd_dec(r)), None
        k = r.random()
        if k < 0.3:
            root = rnd_digits(r, r.randint(1, 17))
            return (root * root + r.choice([0, 0, 0, 1, -1]), 2 * r.randint(-3000, 3000) + r.choice([0, 0, 1])), None
        if k < 0.5:
            head = rnd_digits(r, 34)
            return ((10 * head + 5) ** 2, 2 * r.randint(-60, 20)), None  # a 70-digit square: sqrt is a tie
        if k < 0.6:
            return (r.choice([1, 4, 9, 2, 10]), r.choice([-6176, -6175, 6144, 0, 1])), None
        if k < 0.8:
            return e_num(r, -6176, -6100, sign=1), None
        return e_num(r, 6100, 6144, digits=34, sign=1), None
    if op == "exp":
        if not hard:
            return e_num(r, -40, 3), None
        k = r.random()
        if k < 0.2:
            return e_num(r, 4, 4, digits=r.choice([5, 10, 34]), sign=r.choice([1, -1])), None
        if k < 0.35:
            v = BIG.add(Decimal("14149.72"), dec(r.randint(-30000, 30000), -5))  # near the overflow edge
            return e_round34(v), None
        if k < 0.5:
            v = BIG.add(Decimal("-14220"), dec(r.randint(-150000, 150000), -4))  # subnormal results
            return e_round34(v, 1) if v > 0 else (lambda p: (-p[0], p[1]))(e_round34(-v)), None
        if k < 0.65:
            return e_num(r, -6176, -35), None
        if k < 0.75:
            return e_num(r, 5, 6144), None
        if k < 0.85:
            return (r.randint(-300, 300), 0), None
        # near k ln 10: results near a power of ten
        kk = r.randint(-6000, 6000)
        v = BIG.multiply(Decimal(kk), wide(80).ln(Decimal(10)))
        c, e = e_round34(abs(v))
        return ((c if v > 0 else -c) + r.choice([0, 1, -1]), e), None
    if op in ("ln", "log10"):
        if not hard:
            return (e_num(r, -6176, 6144, sign=1) if r.random() < 0.9 else rnd_dec(r)), None
        k = r.random()
        if k < 0.4:
            return e_near_one(r), None
        if k < 0.55:
            return (r.choice([1, 1, 1, 2, 5]) * (1 if r.random() < 0.7 else 10**r.randint(0, 3)), r.randint(-6176, 6144)), None
        if k < 0.7:
            # 10^k (1 +- tiny): log10 near a whole number
            return (10**33 + r.choice([1, -1]) * rnd_digits(r, r.randint(1, 5)), r.randint(-6000, 6000)), None
        if k < 0.8:
            return r.choice([(14142136, -7), (1414213562373095048801688724209698, -33),
                             (7071067811865475244008443621048490, -34), (28284271, -7), (56568542, -7),
                             (70710678, -8), (70710678, -7)]), None
        if k < 0.9:
            return e_num(r, -6176, -6143, sign=1), None
        return (r.choice([0, -1, -5]) * rnd_digits(r, 3), 0), None
    if op == "log":
        if not hard:
            return e_num(r, -6176, 6144, sign=1), e_num(r, -40, 40, sign=1)
        k = r.random()
        if k < 0.35:
            g = r.choice([2, 3, 5, 7, 2, 4, 6, 12])
            s_, t_ = r.randint(-40, 40), r.choice([1, 2, 3, 4, 5, 8, 10, 16, 20, 25])
            t_ *= r.choice([1, -1])
            def gpow(n):  # g^n exactly; a negative n only for g of the form 2^a 5^b
                if n >= 0:
                    return parts(dec(g**n, 0))
                inv = {2: (5, 1), 4: (25, 2), 5: (2, 1)}.get(g)
                if inv is None:
                    return parts(dec(g ** (-n), 0))
                return parts(dec(inv[0] ** (-n), -inv[1] * (-n)))
            xv = gpow(s_)
            bv = gpow(t_)
            if digits_of(xv[0]) > 34 or digits_of(bv[0]) > 34 or bv == (1, 0):
                return (8, 0), (2, 0)
            return xv, bv
        if k < 0.5:
            return (1, r.randint(-6176, 6144)), (1, r.choice([1, -1]) * r.randint(1, 200))
        if k < 0.65:
            return e_num(r, -6176, 6144, sign=1), e_near_one(r)
        if k < 0.8:
            return e_near_one(r), e_num(r, -10, 10, sign=1)
        if k < 0.9:
            return (r.choice([0, 1, -3, 5]), r.randint(-3, 3)), (r.choice([0, 1, -2, 10, 2]), r.choice([0, 0, -1]))
        return e_num(r, -6176, 6144, sign=1), e_num(r, -6176, 6144, sign=1)
    if op == "pow":
        return gen_pow_elem(r, hard)
    if op in ("sin", "cos", "tan"):
        if not hard:
            return e_num(r, -12, 3), None
        k = r.random()
        if k < 0.45:
            return e_pi_multiple(r), None
        if k < 0.7:
            return e_num(r, 4, 6144), None
        if k < 0.8:
            return e_num(r, -6176, -13), None
        if k < 0.85:
            # a 35-digit argument ending in 5 (built directly; a tie if the function were the identity)
            return ((10 * rnd_digits(r, 34) + 5) * r.choice([1, -1]), r.randint(-6000, -100)), None
        return (r.randint(-1000, 1000), 0), None
    if op in ("asin", "acos"):
        if not hard:
            return e_num(r, -12, -1), None
        k = r.random()
        if k < 0.4:
            c, e = e_near_one(r)
            if BIG.compare(dec(c, e), Decimal(1)) > 0:
                c, e = parts(BIG.subtract(Decimal(2), dec(c, e)))
            return (c * r.choice([1, -1]), e), None
        if k < 0.55:
            return e_num(r, -6176, -13), None
        if k < 0.6:
            return ((10 * rnd_digits(r, 34) + 5) * r.choice([1, -1]), r.randint(-6000, -100)), None
        if k < 0.75:
            return (r.choice([1, -1, 5, -5, 0, 7071067811865475244008443621048490]), r.choice([0, -1, -34])), None
        if k < 0.85:
            return e_num(r, 0, 3), None  # beyond 1 (or exactly 1)
        return (r.choice([1, -1]) * (10**34 - r.randint(1, 1000)), -34), None
    if op == "atan":
        if not hard:
            return e_num(r, -12, 12), None
        k = r.random()
        if k < 0.3:
            c, e = e_near_one(r)
            return (c * r.choice([1, -1]), e), None
        if k < 0.6:
            return e_num(r, 13, 6144), None
        if k < 0.85:
            return e_num(r, -6176, -13), None
        if k < 0.9:
            return ((10 * rnd_digits(r, 34) + 5) * r.choice([1, -1]), r.randint(-6000, -100)), None
        return (r.choice([1, -1]) * r.choice([1, 2, 3, 10, 999]), 0), None
    if op == "atan2":
        if not hard:
            return e_num(r, -12, 12), e_num(r, -12, 12)
        k = r.random()
        if k < 0.25:
            return e_num(r, -6176, 6144), e_num(r, -6176, 6144)
        if k < 0.35:
            # y / x a 35-digit number ending in 5, tiny: a tie if atan were the identity
            e2 = r.randint(-3000, 3000)
            return ((2 * rnd_digits(r, 34) + 1) * r.choice([1, -1]), e2 - r.randint(100, 3000)), (2 * r.choice([1, -1]), e2)
        if k < 0.5:
            y = e_num(r, -6176, -40)
            return y, e_num(r, -5, 5, sign=-1)  # near +-pi
        if k < 0.65:
            c = rnd_digits(r, r.randint(1, 34))
            e = r.randint(-50, 50)
            return (c * r.choice([1, -1]), e), (c * r.choice([1, -1]) + r.choice([0, 0, 1, -1]), e)
        if k < 0.8:
            return (r.choice([0, 0, 1, -1]) * rnd_digits(r, 3), r.randint(-10, 10)), (r.choice([0, 1, -1]) * rnd_digits(r, 3), r.randint(-10, 10))
        return e_num(r, -40, 40), e_num(r, -40, 40)
    raise ValueError(op)


def gen_pow_elem(r, hard):
    if not hard:
        return e_num(r, -30, 30, sign=1), e_num(r, -8, 1)
    k = r.random()
    if k < 0.2:
        # exact: x = root^q x 10^(q k), y = p / q
        q = r.choice([2, 2, 2, 4, 5, 8, 10, 16, 20, 25, 40, 50])
        root = r.randint(2, 10 ** max(1, 34 // q))
        while root % 10 == 0:
            root += 1
        xc = root**q
        if digits_of(xc) > 34:
            xc = root * root
            q = 2
        xe = q * r.randint(-200 // q, 200 // q)
        p = r.choice([1, -1]) * r.randint(1, 3 * q)
        yv = BIG.divide(Decimal(p), Decimal(q))
        return (xc, xe), parts(yv)
    if k < 0.3:
        n = r.randint(-6000, 6000)
        yv = BIG.divide(Decimal(r.randint(-40, 40)), Decimal(r.choice([2, 4, 5, 8, 16, 3125])))
        if yv == 0:
            yv = Decimal("0.5")
        return (1, n), parts(yv)
    if k < 0.4:
        # negative base: integer exponents (small, huge) and fractional ones
        x = e_num(r, -5, 5, sign=-1)
        y = r.choice([(r.randint(-50, 50) or 3, 0), (rnd_digits(r, r.randint(10, 20)), 0),
                      (rnd_digits(r, 3), r.randint(1, 5)), e_num(r, -3, 2)])
        return x, y
    if k < 0.5:
        return e_near_one(r), e_num(r, 10, 40)
    if k < 0.6:
        # near the range's edges
        return (r.choice([10, 2, 3, 7, 9999]), r.choice([0, -1, -2, 0])), e_num(r, 3, 4, digits=34)
    if k < 0.7:
        return ((r.choice([0, 0, 1, 5]) * rnd_digits(r, 2)), r.randint(-3, 3)), (r.choice([0, 1, -1]) * rnd_digits(r, 2), r.randint(-2, 1))
    if k < 0.8:
        head = rnd_digits(r, 34)
        return ((10 * head + 5) ** 2, 2 * r.randint(-60, 0)), (r.choice([5, 15, 25]), -1)  # a tie at 0.5
    if k < 0.9:
        return e_num(r, -6176, 6144, sign=1), e_num(r, -40, 0)
    return e_num(r, -30, 30, sign=1), (r.choice([1, -1]) * rnd_digits(r, r.randint(1, 12)), 0)


def elem_chunk(job):
    op, seed, count = job
    r = random.Random(seed)
    out = []
    undecided = 0
    while len(out) < count:
        a, b = gen_elem(op, r)
        expected = o_elem_checked(op, a, b)
        if expected is None:
            undecided += 1
            continue
        bpart = fmt(b) if b is not None else ""
        out.append((f"{op}\t{fmt(a)}\t{bpart}\t", expected))
    return out, undecided


def section_elementary(args, guion, summary):
    started = time.time()
    results = {}
    total_cases = 0
    total_bad = 0
    total_undecided = 0
    chunk = 1000
    for index, op in enumerate(ELEM_OPS):
        op_started = time.time()
        jobs = []
        left = args.cases
        n = 0
        while left > 0:
            jobs.append((op, args.seed * 1000003 + index * 10007 + n, min(chunk, left)))
            left -= chunk
            n += 1
        with concurrent.futures.ProcessPoolExecutor(max_workers=args.jobs) as pool:
            parts_ = list(pool.map(elem_chunk, jobs))
        cases = [c for p, _ in parts_ for c in p]
        undecided = sum(u for _, u in parts_)
        oracle_seconds = time.time() - op_started
        lines = [c[0] for c in cases]
        guion_started = time.time()
        got = guion.run(DRIVER, lines, chunk=2000)
        guion_seconds = time.time() - guion_started
        bad = [(lines[i], cases[i][1], got[i]) for i in range(len(lines)) if got[i] != cases[i][1]]
        histogram = {}
        for _, expected in cases:
            key = expected.split(" ")[0] + (":" + expected.split(" ")[1] if expected.startswith("err") else "")
            histogram[key] = histogram.get(key, 0) + 1
        results[op] = {"cases": len(cases), "disagreements": len(bad), "results": histogram,
                       "oracle_undecided_skipped": undecided, "oracle_seconds": round(oracle_seconds, 1),
                       "guion_seconds": round(guion_seconds, 1)}
        total_cases += len(cases)
        total_bad += len(bad)
        total_undecided += undecided
        print(f"  {op:<6} {len(cases):>7} cases  {len(bad)} disagreements  ({undecided} oracle-undecided redrawn; "
              f"oracle {oracle_seconds:.0f} s, guion {guion_seconds:.0f} s)  {histogram}")
        for line, expected, actual in bad[:8]:
            print(f"    DISAGREE {line!r}\n      python: {expected}\n      guion:  {actual}")
    pi_got = guion.run(DRIVER, ["pi\t\t\t"])[0]
    pi_expected = finish(lambda: CTX.plus(dec(pi_int() // 10 ** (PI_DIGITS - 60), -60)))
    pi_ok = pi_got == pi_expected
    print(f"  pi     {pi_got} ({'agrees' if pi_ok else 'DISAGREES: ' + pi_expected})")
    out = {
        "seed": args.seed,
        "cases_per_function": args.cases,
        "functions": results,
        "cases": total_cases,
        "disagreements": total_bad + (0 if pi_ok else 1),
        "oracle_undecided_redrawn": total_undecided,
        "pi": {"guion": pi_got, "python": pi_expected},
        "ladders": {"first": list(ELEM_LADDER), "second_for_trigonometry": list(ELEM_LADDER_2)},
        "seconds": round(time.time() - started, 1),
    }
    summary["elementary"] = out
    print(f"elementary oracle: {total_cases} cases, {out['disagreements']} disagreements ({out['seconds']} s)")
    return out["disagreements"] == 0 and total_cases > 0


SECTIONS = {"decimal": section_decimal, "elementary": section_elementary, "dectest": section_dectest, "float": section_float, "guion": section_guion}


def main(argv):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("section", choices=["decimal", "dectest", "float", "elementary", "a", "guion"])
    p.add_argument("--guion", default=os.path.join(REPO, "target", "release", "guion"))
    p.add_argument("--out", default=os.path.join(REPO, "target", "verify-decimal-and-formula", "crosscheck.json"))
    p.add_argument("--cases", type=int, default=100000)
    p.add_argument("--formulas", type=int, default=20000, help="well-typed formulas for the guion section")
    p.add_argument("--ill-typed", type=int, default=1000, help="ill-typed formulas for the guion section")
    p.add_argument("--per-program", type=int, default=1000, help="formulas per generated Guion program")
    p.add_argument("--seed", type=int, default=20261213)
    p.add_argument("--jobs", type=int, default=max(1, (os.cpu_count() or 2) - 1))
    p.add_argument("--cache", default=os.path.join(REPO, "target", "verify-decimal-and-formula", "dectest"))
    args = p.parse_args(argv)

    guion = Guion(args.guion, args.jobs)
    summary = {}
    try:
        with open(args.out) as f:
            summary = json.load(f)
    except (OSError, ValueError):
        summary = {}
    summary["python_version"] = sys.version.split()[0]
    summary["python_implementation"] = sys.implementation.name
    summary["python_decimal"] = {
        "implementation": "_decimal (libmpdec)" if hasattr(decimal, "__libmpdec_version__") else "_pydecimal",
        "libmpdec_version": getattr(decimal, "__libmpdec_version__", "n/a"),
        "context": f"Context(prec={PREC}, rounding=ROUND_HALF_EVEN, Emin={EMIN}, Emax={EMAX})",
    }
    summary["guion_version"] = guion.version()
    print(f"python {sys.version.split()[0]} ({sys.implementation.name}), "
          f"libmpdec {getattr(decimal, '__libmpdec_version__', 'n/a')}; guion {summary['guion_version']}")
    names = ["decimal", "dectest", "float", "elementary"] if args.section == "a" else [args.section]
    ok = True
    for name in names:
        print(f"== {name}")
        passed = SECTIONS[name](args, guion, summary)
        ok = bool(passed) and ok
        os.makedirs(os.path.dirname(args.out), exist_ok=True)
        with open(args.out, "w") as f:
            json.dump(summary, f, indent=2, sort_keys=True)
            f.write("\n")
    print(("PASS" if ok else "FAIL") + f" (summary: {args.out})")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
