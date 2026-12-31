import json
import sys


def reject_constant(name):
    # NaN and Infinity are accepted by Python but are not valid JSON.
    raise ValueError(name)


def parse(raw):
    """Return (user, action, ms), or None if the line is bad."""
    try:
        event = json.loads(raw.decode("utf-8"), parse_constant=reject_constant)
    except (ValueError, RecursionError):
        return None
    if not isinstance(event, dict):
        return None
    user, action, ms = event.get("user"), event.get("action"), event.get("ms")
    # type() rather than isinstance(), so that true/false are not integers.
    if type(user) is not str or type(action) is not str or type(ms) is not int:
        return None
    return user, action, ms


def main():
    # Allow integers of any length.
    if hasattr(sys, "set_int_max_str_digits"):
        sys.set_int_max_str_digits(0)

    users = {}  # name -> [event count, total ms, set of actions]
    bad = 0
    with open(sys.argv[1], "rb") as f:
        for raw in f:
            if not raw.strip(b" \r\n"):
                continue
            event = parse(raw)
            if event is None:
                bad += 1
                continue
            user, action, ms = event
            stats = users.setdefault(user, [0, 0, set()])
            stats[0] += 1
            stats[1] += ms
            stats[2].add(action)

    lines = [
        f"{user} events={count} total_ms={total} actions={'|'.join(sorted(actions))}"
        for user, (count, total, actions) in sorted(users.items())
    ]
    lines.append(f"bad_lines={bad}")
    # surrogatepass: a JSON string may hold a lone surrogate such as "\ud800".
    output = "".join(line + "\n" for line in lines)
    sys.stdout.buffer.write(output.encode("utf-8", "surrogatepass"))


if __name__ == "__main__":
    main()
