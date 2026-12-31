"""Service list tool: python3 main.py --config FILE COMMAND [...]"""

import argparse
import sys
import tomllib


def parse_args(argv):
    parser = argparse.ArgumentParser(description="Service list tool")
    parser.add_argument("--config", required=True, metavar="FILE")
    commands = parser.add_subparsers(dest="command", required=True)
    commands.add_parser("list").add_argument("--tag")
    commands.add_parser("show").add_argument("name", metavar="NAME")
    commands.add_parser("total").add_argument("--enabled-only", action="store_true")
    return parser.parse_args(argv)


def main(argv=None):
    args = parse_args(argv)
    # The brief's output is exact, so do not depend on the locale's encoding.
    sys.stdout.reconfigure(encoding="utf-8", newline="\n")

    with open(args.config, "rb") as f:
        services = tomllib.load(f).get("service", [])

    if args.command == "list":
        for s in services:
            if args.tag is None or args.tag in s["tags"]:
                print(s["name"], s["port"], "on" if s["enabled"] else "off")
    elif args.command == "show":
        for s in services:
            if s["name"] == args.name:
                print(f"name={s['name']}")
                print(f"port={s['port']}")
                print(f"enabled={'true' if s['enabled'] else 'false'}")
                print(f"tags={','.join(s['tags'])}")
                print(f"cost_cents={s['cost_cents']}")
                break
        else:
            print(f"unknown service: {args.name}")
            return 2
    else:
        print(sum(s["cost_cents"] for s in services
                  if s["enabled"] or not args.enabled_only))
    return 0


if __name__ == "__main__":
    sys.exit(main())
