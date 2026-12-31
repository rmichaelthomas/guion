import json
import sys


def reject_constant(name):
    # NaN and Infinity are accepted by Python but are not valid JSON.
    raise ValueError(name)


def parse(line):
    """Return (user, action, ms), or None if the line is bad."""
    try:
        record = json.loads(line.decode("utf-8"), parse_constant=reject_constant)
    except (ValueError, RecursionError):
        return None
    if not isinstance(record, dict):
        return None
    user, action, ms = (record.get(key) for key in ("user", "action", "ms"))
    # type() rather than isinstance(): true/false are not integers here.
    if type(user) is not str or type(action) is not str or type(ms) is not int:
        return None
    return user, action, ms


def main():
    if hasattr(sys, "set_int_max_str_digits"):
        sys.set_int_max_str_digits(0)

    users = {}  # name -> [events, total_ms, actions]
    bad = 0
    with open(sys.argv[1], "rb") as file:
        for line in file:
            line = line.rstrip(b"\r\n")
            if not line.strip(b" "):
                continue
            event = parse(line)
            if event is None:
                bad += 1
                continue
            user, action, ms = event
            stats = users.setdefault(user, [0, 0, set()])
            stats[0] += 1
            stats[1] += ms
            stats[2].add(action)

    out = [
        f"{name} events={count} total_ms={total} actions={'|'.join(sorted(actions))}\n"
        for name, (count, total, actions) in sorted(users.items())
    ]
    out.append(f"bad_lines={bad}\n")
    # JSON can encode lone surrogates, which strict UTF-8 cannot write.
    sys.stdout.buffer.write("".join(out).encode("utf-8", "backslashreplace"))


if __name__ == "__main__":
    main()
