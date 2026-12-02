import datetime
import time

texts = []
for k in range(1000):
    texts.append("2024-03-%02d %02d:%02d:%02d" % (k % 28 + 1, k % 24, k % 60, (k * 7) % 60))
n = 200000
runs = []
for _ in range(5):
    start = time.perf_counter()
    total = 0
    for i in range(n):
        datetime.datetime.strptime(texts[i % 1000], "%Y-%m-%d %H:%M:%S")
        total += 1
    runs.append(time.perf_counter() - start)
runs.sort()
median = runs[len(runs) // 2]
print(total, "median ms for", n, "calls:", round(median * 1000, 1), "ns/call", round(median / n * 1e9))
