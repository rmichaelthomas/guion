import re
import sys
from datetime import datetime

LINE = re.compile(
    r"(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d)(?:\.\d+)?Z "
    r"(INFO|WARN|ERROR) \[[a-z]+\] .+ took=(\d+)ms",
    re.ASCII,
)


def parse(line):
    """Return (bucket_start, level, ms), or None if the line is malformed."""
    match = LINE.fullmatch(line)
    if not match:
        return None
    stamp, level, ms = match.groups()
    try:
        time = datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%S")
    except ValueError:  # impossible date or time
        return None
    bucket = time.replace(minute=time.minute - time.minute % 15, second=0)
    return bucket, level, int(ms)


def main():
    buckets = {}
    skipped = 0
    # newline="\n" keeps a stray "\r" inside a message from splitting the line.
    with open(sys.argv[1], encoding="utf-8", errors="replace", newline="\n") as log:
        for line in log:
            parsed = parse(line.removesuffix("\n").removesuffix("\r"))
            if parsed is None:
                skipped += 1
                continue
            bucket, level, ms = parsed
            stats = buckets.setdefault(
                bucket, {"INFO": 0, "WARN": 0, "ERROR": 0, "max": 0}
            )
            stats[level] += 1
            stats["max"] = max(stats["max"], ms)

    for bucket, s in sorted(buckets.items()):
        print(
            f"{bucket.isoformat(timespec='minutes')}Z info={s['INFO']} "
            f"warn={s['WARN']} error={s['ERROR']} max_ms={s['max']}"
        )
    print(f"skipped={skipped}")


if __name__ == "__main__":
    main()
