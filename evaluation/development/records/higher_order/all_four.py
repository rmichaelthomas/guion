from dataclasses import dataclass
from functools import reduce


@dataclass
class P:
    x: int
    y: int


def build(n):
    return [P((i * 7919) % 1000003, (i * 31) % 17) for i in range(n)]


def work(xs):
    ys = [p for p in xs if p.y > 3]
    zs = [p.x * 3 + p.y for p in ys]
    ws = sorted(ys, key=lambda p: p.y * 1000003 + p.x)
    return reduce(lambda a, v: (a * 31 + v) % 1000003, zs, 0) + ws[0].x + len(ws)


print(work(build(1000000)))
