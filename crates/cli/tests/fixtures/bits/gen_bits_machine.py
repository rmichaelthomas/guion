"""Writes a Guion program whose bit-operation loops are Int-only (so they compile to machine code)
and the totals Python's own integers give for them.

usage: gen_bits_machine.py SEED ITERATIONS   (prints JSON: program, expected, functions)
"""
import json
import sys

seed = int(sys.argv[1])
iterations = int(sys.argv[2])


def unsigned(a, bits):
    return a & ((1 << bits) - 1)


def to_signed(a, bits):
    a = unsigned(a, bits)
    return a - (1 << bits) if a >> (bits - 1) else a


def rotl(a, c, bits):
    a = unsigned(a, bits)
    c %= bits
    return unsigned((a << c) | (a >> (bits - c)), bits)


def rotr(a, c, bits):
    return rotl(a, (bits - c % bits) % bits, bits)


# name, arguments it takes from (a, c, w), Python's answer
functions = [
    ("int_and", "a, b", lambda a, b, c, w: a & b),
    ("int_or", "a, b", lambda a, b, c, w: a | b),
    ("int_xor", "a, b", lambda a, b, c, w: a ^ b),
    ("int_shift_left", "a, c", lambda a, b, c, w: a << c),
    ("int_shift_right", "a, c", lambda a, b, c, w: a >> c),
    ("int_not", "a", lambda a, b, c, w: ~a),
    ("int_bit_length", "a", lambda a, b, c, w: abs(a).bit_length()),
    ("int_bit_count", "a", lambda a, b, c, w: bin(abs(a)).count("1")),
    ("int_to_unsigned", "a, w", lambda a, b, c, w: unsigned(a, w)),
    ("int_to_signed", "a, w", lambda a, b, c, w: to_signed(a, w)),
    ("int_shift_right_logical", "a, c, w", lambda a, b, c, w: unsigned(a, w) >> c),
    ("int_rotate_left", "a, c, w", lambda a, b, c, w: rotl(a, c, w)),
    ("int_rotate_right", "a, c, w", lambda a, b, c, w: rotr(a, c, w)),
]


def operands(x):
    """The same draw as the Guion loop: a, b of mixed sizes, a count of 0 to 79, a width of 1 to 70."""
    divisor = (1, 1 + (x // 7) % 1000, 1 + x // 7)[x % 3]
    a = ((x * 2654435761) % (1 << 62)) // divisor
    if (x // 3) % 2:
        a = -a
    b = (x * 40503) % 1000003 - 500000
    c = (x // 8) % 80
    w = 1 + (x // 5) % 70
    return a, b, c, w


def lcg(x):
    return (x * 1103515245 + 12345) % 2147483648


functions_text = []
expected = []
for name, params, answer in functions:
    functions_text.append(
        "fn sweep_%s(seed: Int, count: Int) -> Int:\n"
        "    var x = seed\n    var total = 0\n    var i = 0\n    while i < count:\n"
        "        set x = (x * 1103515245 + 12345) %% 2147483648\n"
        "        var divisor = 1\n"
        "        if x %% 3 == 1:\n            set divisor = 1 + (x / 7) %% 1000\n"
        "        if x %% 3 == 2:\n            set divisor = 1 + x / 7\n"
        "        var a = ((x * 2654435761) %% 4611686018427387904) / divisor\n"
        "        if (x / 3) %% 2 == 1:\n            set a = 0 - a\n"
        "        let b = (x * 40503) %% 1000003 - 500000\n"
        "        let c = (x / 8) %% 80\n"
        "        let w = 1 + (x / 5) %% 70\n"
        "        set total = total + %s(%s)\n"
        "        set i = i + 1\n    return total\n" % (name, name, params)
    )
    x = seed
    total = 0
    for _ in range(iterations):
        x = lcg(x)
        a, b, c, w = operands(x)
        total += answer(a, b, c, w)
    expected.append(str(total))
main = ["fn main() -> Unit:"]
for name, _, _ in functions:
    main.append("    print(sweep_%s(%d, %d))" % (name, seed, iterations))
print(json.dumps({
    "program": "\n".join(functions_text) + "\n" + "\n".join(main) + "\n",
    "expected": "\n".join(expected) + "\n",
    "functions": ["sweep_" + name for name, _, _ in functions],
}))
