from dataclasses import dataclass
from functools import reduce


@dataclass
class P:
    x: int
    y: int


def build(n):
    return [P((i * 7919) % 1000003, (i * 31) % 17) for i in range(n)]


def work(xs):
    ys = [p.x * 3 + p.y for p in xs]
    return len(ys) * 1000 + ys[-1] % 1000


print(work(build(1000000)))
