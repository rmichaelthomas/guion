import re
import sys
from datetime import datetime

LINE = re.compile(
    r"(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.\d+)?Z "
    r"(INFO|WARN|ERROR) \[[a-z]+\] .+ took=(\d+)ms",
    re.ASCII,
)


def parse(line):
    """Return (bucket_start, level, ms), or None if the line is malformed."""
    match = LINE.fullmatch(line)
    if not match:
        return None
    try:
        when = datetime.strptime(match[1], "%Y-%m-%dT%H:%M:%S")
    except ValueError:  # impossible date or time, e.g. month 13
        return None
    start = when.replace(minute=when.minute - when.minute % 15, second=0)
    return start, match[2], int(match[3])


def main():
    buckets = {}
    skipped = 0
    with open(sys.argv[1], encoding="utf-8", errors="replace", newline="\n") as log:
        for line in log:
            record = parse(line.removesuffix("\n").removesuffix("\r"))
            if record is None:
                skipped += 1
                continue
            start, level, ms = record
            bucket = buckets.setdefault(
                start, {"INFO": 0, "WARN": 0, "ERROR": 0, "max": 0}
            )
            bucket[level] += 1
            bucket["max"] = max(bucket["max"], ms)

    for start, b in sorted(buckets.items()):
        print(
            f"{start.isoformat(timespec='minutes')}Z info={b['INFO']} "
            f"warn={b['WARN']} error={b['ERROR']} max_ms={b['max']}"
        )
    print(f"skipped={skipped}")


if __name__ == "__main__":
    main()
