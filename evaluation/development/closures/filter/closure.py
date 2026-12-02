n = 500000
xs = [(i * 7919) % 1000 for i in range(n)]
m = 3
total = 0
for r in range(8):
    ys = list(filter(lambda x: x % 7 < m, xs))
    total += len(ys) + ys[-1]
print(total)
