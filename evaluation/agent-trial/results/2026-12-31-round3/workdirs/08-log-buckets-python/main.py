import re
import sys
from datetime import datetime

LINE = re.compile(
    r"([0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2})Z "
    r"(INFO|WARN|ERROR) \[[a-z]+\] (?:.* )?took=([0-9]+)ms"
)


def main():
    buckets = {}
    skipped = 0
    # newline="\n" keeps a stray "\r" inside a line from splitting it.
    with open(sys.argv[1], encoding="utf-8", errors="replace", newline="\n") as log:
        for line in log:
            match = LINE.fullmatch(line.removesuffix("\n").removesuffix("\r"))
            if not match:
                skipped += 1
                continue
            stamp, level, took = match.groups()
            try:
                when = datetime.strptime(stamp, "%Y-%m-%dT%H:%M:%S")
            except ValueError:  # impossible date or time, e.g. month 13
                skipped += 1
                continue
            start = when.replace(minute=when.minute - when.minute % 15, second=0)
            bucket = buckets.setdefault(
                start, {"INFO": 0, "WARN": 0, "ERROR": 0, "max": 0}
            )
            bucket[level] += 1
            bucket["max"] = max(bucket["max"], int(took))

    for start, b in sorted(buckets.items()):
        # isoformat pads years below 1000, unlike strftime("%Y") on some systems.
        print(
            f"{start.isoformat(timespec='minutes')}Z info={b['INFO']} "
            f"warn={b['WARN']} error={b['ERROR']} max_ms={b['max']}"
        )
    print(f"skipped={skipped}")


if __name__ == "__main__":
    main()
