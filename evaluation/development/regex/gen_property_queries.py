"""Lists every property query the regex-syntax crate accepts (as `\\p{query}`), from its own name
tables, so the harness can dump the class each one gives.

usage: python3 gen_property_queries.py <regex-syntax-src-dir> <out.txt>
"""
import re
import sys

src, out = sys.argv[1], sys.argv[2]
names = open(f"{src}/unicode_tables/property_names.rs").read()
values = open(f"{src}/unicode_tables/property_values.rs").read()

name_map = dict(re.findall(r'\("([^"]+)", "([^"]+)"\)', names))
canon_to_aliases = {}
for alias, canon in name_map.items():
    canon_to_aliases.setdefault(canon, []).append(alias)

queries = set()
# Binary properties and every other property name alone.
for alias in name_map:
    queries.add(alias)
for alias in ("any", "assigned", "ascii"):
    queries.add(alias)

# Property values: parse blocks ("Prop", &[ (alias, canon), ... ]).
blocks = re.findall(r'\(\s*"([A-Za-z_]+)",\s*&\[(.*?)\],\s*\)', values, re.S)
for prop, body in blocks:
    pairs = re.findall(r'\("([^"]+)", "([^"]+)"\)', body)
    for alias, _canon in pairs:
        if prop in ("General_Category", "Script"):
            queries.add(alias)
        for pname in canon_to_aliases.get(prop, []):
            queries.add(f"{pname}={alias}")
            queries.add(f"{pname}:{alias}")
with open(out, "w") as f:
    for q in sorted(queries):
        f.write(q + "\n")
print(len(queries), "queries")
