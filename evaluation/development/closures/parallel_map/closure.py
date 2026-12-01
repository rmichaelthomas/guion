def work(seed):
    total = 0
    for i in range(1000000):
        total = (total + seed * i) % 1000003
    return total


outputs = [work(s) for s in range(1, 65)]
check = 0
for v in outputs:
    check = (check * 31 + v) % 1000000007
print(check)
