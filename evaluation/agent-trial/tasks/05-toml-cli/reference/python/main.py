import sys
import tomllib


def main(argv):
    if len(argv) < 3 or argv[0] != "--config":
        print("usage: --config FILE COMMAND")
        return 2
    with open(argv[1], "rb") as handle:
        services = tomllib.load(handle).get("service", [])
    command, rest = argv[2], argv[3:]
    if command == "list":
        tag = rest[1] if rest[:1] == ["--tag"] else None
        for service in services:
            if tag is None or tag in service["tags"]:
                state = "on" if service["enabled"] else "off"
                print(f"{service['name']} {service['port']} {state}")
        return 0
    if command == "show":
        for service in services:
            if service["name"] == rest[0]:
                print(f"name={service['name']}")
                print(f"port={service['port']}")
                print(f"enabled={'true' if service['enabled'] else 'false'}")
                print(f"tags={','.join(service['tags'])}")
                print(f"cost_cents={service['cost_cents']}")
                return 0
        print(f"unknown service: {rest[0]}")
        return 2
    if command == "total":
        only = "--enabled-only" in rest
        print(sum(s["cost_cents"] for s in services if s["enabled"] or not only))
        return 0
    print(f"unknown command: {command}")
    return 2


sys.exit(main(sys.argv[1:]))
