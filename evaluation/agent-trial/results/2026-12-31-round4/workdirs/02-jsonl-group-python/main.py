import json
import sys


def reject_constant(name):
    # NaN and Infinity are accepted by Python but are not valid JSON.
    raise ValueError(name)


def parse(line):
    """Return (user, action, ms), or None for a bad line."""
    try:
        record = json.loads(line.decode("utf-8"), parse_constant=reject_constant)
    except (ValueError, RecursionError):
        return None
    if not isinstance(record, dict):
        return None
    user, action, ms = (record.get(key) for key in ("user", "action", "ms"))
    # type() rather than isinstance(): true/false are not integers.
    if type(user) is not str or type(action) is not str or type(ms) is not int:
        return None
    return user, action, ms


def main():
    if hasattr(sys, "set_int_max_str_digits"):
        sys.set_int_max_str_digits(0)

    users = {}  # name -> [events, total_ms, set of actions]
    bad_lines = 0
    with open(sys.argv[1], "rb") as file:
        for line in file:
            line = line.rstrip(b"\r\n")
            if not line.strip(b" "):
                continue
            event = parse(line)
            if event is None:
                bad_lines += 1
                continue
            user, action, ms = event
            stats = users.setdefault(user, [0, 0, set()])
            stats[0] += 1
            stats[1] += ms
            stats[2].add(action)

    # Lone surrogates (e.g. "\ud800") cannot be encoded, so escape them.
    sys.stdout.reconfigure(encoding="utf-8", errors="backslashreplace", newline="\n")
    for user in sorted(users):
        events, total_ms, actions = users[user]
        print(f"{user} events={events} total_ms={total_ms} actions={'|'.join(sorted(actions))}")
    print(f"bad_lines={bad_lines}")


if __name__ == "__main__":
    main()
