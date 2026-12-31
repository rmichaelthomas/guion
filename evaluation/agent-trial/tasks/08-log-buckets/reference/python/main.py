import re
import sys

LINE = re.compile(
    r"^(\d{4}-\d{2}-\d{2}T\d{2}):(\d{2}):\d{2}Z (INFO|WARN|ERROR) \[([a-z]+)\] .* took=(\d+)ms$"
)

buckets = {}
skipped = 0
with open(sys.argv[1], encoding="utf-8") as handle:
    for line in handle:
        match = LINE.match(line.rstrip("\n"))
        if match is None:
            skipped += 1
            continue
        hour, minute, level, _service, took = match.groups()
        key = f"{hour}:{int(minute) // 15 * 15:02d}Z"
        bucket = buckets.setdefault(key, {"INFO": 0, "WARN": 0, "ERROR": 0, "max": 0})
        bucket[level] += 1
        bucket["max"] = max(bucket["max"], int(took))

for key in sorted(buckets):
    b = buckets[key]
    print(f"{key} info={b['INFO']} warn={b['WARN']} error={b['ERROR']} max_ms={b['max']}")
print(f"skipped={skipped}")
