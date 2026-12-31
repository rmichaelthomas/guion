import json
import sys

users = {}
bad = 0
with open(sys.argv[1], encoding="utf-8") as handle:
    for line in handle:
        if not line.strip():
            continue
        try:
            event = json.loads(line)
            user = event["user"]
            action = event["action"]
            ms = event["ms"]
            if not isinstance(user, str) or not isinstance(action, str) or type(ms) is not int:
                raise ValueError
        except (ValueError, KeyError, TypeError):
            bad += 1
            continue
        entry = users.setdefault(user, [0, 0, set()])
        entry[0] += 1
        entry[1] += ms
        entry[2].add(action)

for user in sorted(users):
    count, total, actions = users[user]
    print(f"{user} events={count} total_ms={total} actions={'|'.join(sorted(actions))}")
print(f"bad_lines={bad}")
