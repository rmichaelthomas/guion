from dataclasses import dataclass
from functools import reduce


@dataclass
class P:
    x: int
    y: int


def build(n):
    return [P((i * 7919) % 1000003, (i * 31) % 17) for i in range(n)]


def work(xs):
    return reduce(lambda a, p: (a * 31 + p.x * 3 + p.y) % 1000003, xs, 0)


print(work(build(1000000)))
