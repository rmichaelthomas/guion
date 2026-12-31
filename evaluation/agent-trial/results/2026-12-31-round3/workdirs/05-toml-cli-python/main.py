"""Service list tool: main.py --config FILE {list,show,total} [...]"""

import argparse
import sys
import tomllib


def parse_args():
    parser = argparse.ArgumentParser()
    parser.add_argument("--config", required=True)
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list").add_argument("--tag")
    commands.add_parser("show").add_argument("name")
    commands.add_parser("total").add_argument("--enabled-only", action="store_true")
    return parser.parse_args()


def main():
    args = parse_args()
    # TOML is UTF-8, so write names back as UTF-8 whatever the locale is.
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")

    with open(args.config, "rb") as f:
        services = tomllib.load(f).get("service", [])

    if args.command == "list":
        for s in services:
            if args.tag is None or args.tag in s["tags"]:
                print(s["name"], s["port"], "on" if s["enabled"] else "off")
    elif args.command == "show":
        s = next((s for s in services if s["name"] == args.name), None)
        if s is None:
            print(f"unknown service: {args.name}")
            return 2
        print(f"name={s['name']}")
        print(f"port={s['port']}")
        print(f"enabled={'true' if s['enabled'] else 'false'}")
        print(f"tags={','.join(s['tags'])}")
        print(f"cost_cents={s['cost_cents']}")
    else:
        print(sum(s["cost_cents"] for s in services
                  if s["enabled"] or not args.enabled_only))
    return 0


if __name__ == "__main__":
    sys.exit(main())
