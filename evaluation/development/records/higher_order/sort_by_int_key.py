from dataclasses import dataclass
from functools import reduce


@dataclass
class P:
    x: int
    y: int


def build(n):
    return [P((i * 7919) % 1000003, (i * 31) % 17) for i in range(n)]


def work(xs):
    ys = sorted(xs, key=lambda p: p.y * 1000003 + p.x)
    return ys[0].x * 1000 + ys[len(ys) // 2].x % 1000 + ys[-1].y


print(work(build(1000000)))
