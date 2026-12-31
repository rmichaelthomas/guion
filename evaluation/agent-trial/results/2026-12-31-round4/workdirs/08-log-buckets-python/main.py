import re
import sys
from datetime import datetime

LINE = re.compile(
    r"([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2})(?:\.[0-9]+)?Z "
    r"(INFO|WARN|ERROR) \[[a-z]+\] .+ took=([0-9]+)ms"
)


def parse(line):
    """Return (bucket start, level, ms), or None if the line is malformed."""
    match = LINE.fullmatch(line)
    if not match:
        return None
    stamp, level, ms = match.groups()
    try:
        when = datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%S")
    except ValueError:  # impossible date or time, e.g. month 13
        return None
    return when.replace(minute=when.minute // 15 * 15, second=0), level, int(ms)


def main():
    buckets = {}
    skipped = 0
    # Only "\n" ends a line; stray bytes must not crash the run.
    with open(sys.argv[1], encoding="utf-8", errors="replace", newline="\n") as log:
        for line in log:
            parsed = parse(line.removesuffix("\n").removesuffix("\r"))
            if parsed is None:
                skipped += 1
                continue
            start, level, ms = parsed
            bucket = buckets.setdefault(start, {"INFO": 0, "WARN": 0, "ERROR": 0, "max": 0})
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
