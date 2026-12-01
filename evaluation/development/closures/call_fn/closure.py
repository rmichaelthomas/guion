k = 5
f = lambda x: x * 3 + k
total = 0
for i in range(3000000):
    total = (total + f(i)) % 1000003
print(total)
