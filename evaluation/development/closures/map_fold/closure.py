from functools import reduce

n = 500000
xs = [(i * 7919) % 1000 for i in range(n)]
k = 3
total = 0
for r in range(5):
    ys = list(map(lambda x: x * x + k, xs))
    total += reduce(lambda a, b: a + b, ys, 0)
print(total)
