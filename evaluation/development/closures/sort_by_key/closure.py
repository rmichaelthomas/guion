from functools import cmp_to_key

n = 1000000
xs = [(i * 7919) % 100003 for i in range(n)]
ys = sorted(xs, key=lambda x: x % 1000)
check = 0
for v in ys:
    check = (check * 31 + v) % 1000000007
print(ys[0])
print(ys[n - 1])
print(check)
