"""Writes a Guion program that applies every bit operation to random operands, and the
transcript Python's own `int` gives for the same calls. Usage: gen_bits.py SEED PER_FUNCTION.
Prints one JSON object: {"program": ..., "expected": ...}."""
import json
import random
import sys

seed, per = int(sys.argv[1]), int(sys.argv[2])
rng = random.Random(seed)


def operand():
    kind = rng.randrange(8)
    if kind == 0:
        return rng.choice([0, 1, -1, 2, -2, 255, -256, 2**63 - 1, -(2**63), 2**63, -(2**63) - 1, 2**64 - 1, 2**64, -(2**64)])
    if kind == 1:
        k = rng.randrange(1, 600)
        return rng.choice([1, -1]) * (2**k + rng.choice([-1, 0, 1]))
    bits = rng.randrange(0, 600) if kind >= 4 else rng.randrange(0, 70)
    value = rng.getrandbits(bits) if bits else 0
    return value if rng.random() < 0.5 else -value


def lit(value):
    return str(value)


def width():
    return rng.choice([rng.randrange(1, 70), rng.randrange(1, 513), rng.randrange(60, 68), 1, 8, 16, 32, 64, 128, 256, 512])


def count():
    return rng.choice([rng.randrange(0, 70), rng.randrange(0, 700), rng.randrange(0, 5), 63, 64, 65, 127, 128, 129])


def unsigned(v, bits):
    return v % (1 << bits)


def to_signed(v, bits):
    u = unsigned(v, bits)
    return u - (1 << bits) if u >> (bits - 1) else u


def rotl(v, c, bits):
    u = unsigned(v, bits)
    k = c % bits
    return ((u << k) | (u >> (bits - k))) & ((1 << bits) - 1)


def rotr(v, c, bits):
    u = unsigned(v, bits)
    k = c % bits
    return ((u >> k) | (u << (bits - k))) & ((1 << bits) - 1)


functions = [
    ("int_and", 2, lambda a, b: a & b),
    ("int_or", 2, lambda a, b: a | b),
    ("int_xor", 2, lambda a, b: a ^ b),
    ("int_shift_left", 2, lambda a, c: a << c),
    ("int_shift_right", 2, lambda a, c: a >> c),
    ("int_not", 1, lambda a: ~a),
    ("int_bit_length", 1, lambda a: abs(a).bit_length()),
    ("int_bit_count", 1, lambda a: bin(abs(a)).count("1")),
    ("int_to_unsigned", 2, unsigned),
    ("int_to_signed", 2, to_signed),
    ("int_shift_right_logical", 3, lambda a, c, bits: unsigned(a, bits) >> c),
    ("int_rotate_left", 3, rotl),
    ("int_rotate_right", 3, rotr),
]

lines = []
expected = []
calls = []
for name, arity, fn in functions:
    for _ in range(per):
        a = operand()
        if name in ("int_and", "int_or", "int_xor"):
            args = (a, operand())
        elif name in ("int_shift_left", "int_shift_right"):
            args = (a, count())
        elif name in ("int_to_unsigned", "int_to_signed"):
            args = (a, width())
        elif arity == 3:
            args = (a, count(), width())
        else:
            args = (a,)
        calls.append((name, args))
        expected.append(str(fn(*args)))

chunk = 60
funcs = []
for i in range(0, len(calls), chunk):
    body = ["fn part_%d() -> Text:" % (i // chunk), '    var out = ""']
    for name, args in calls[i:i + chunk]:
        body.append('    set out = out + int_to_text(%s(%s)) + "\\n"' % (name, ", ".join(lit(x) for x in args)))
    body.append("    return out")
    funcs.append("\n".join(body))
main = ["fn transcript() -> Text:", '    var out = ""']
for index in range(len(funcs)):
    main.append("    set out = out + part_%d()" % index)
main.append("    return out")
program = "\n\n".join(funcs) + "\n\n" + "\n".join(main) + "\n\nfn main() -> Int:\n    print(transcript())\n    return 0\n"
print(json.dumps({"program": program, "expected": "\n".join(expected) + "\n", "cases": len(calls)}))
