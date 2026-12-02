n = 500000
xs = [(i * 7919) % 1000 for i in range(n)]
k = 5000
total = 0
for r in range(10):
    if any(map(lambda x: x > k + r, xs)):
        total += 1
    if all(map(lambda x: x >= 0 - r, xs)):
        total += 10
print(total)
