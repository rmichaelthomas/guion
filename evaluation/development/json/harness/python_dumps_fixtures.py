#!/usr/bin/env python3
"""Writes evaluation/development/json/fixtures/python-dumps.json: for a varied set of documents and
every combination of Python's json.dumps options that Guion offers, the text Python writes.
The documents avoid what Python rewrites on its own (exponent and trailing-zero floats, `-0`),
because Guion keeps a number's text."""
import itertools, json, os

docs = [
    "null", "true", "false", "0", "-12", "123456789012345678901234567890", "1.5", "-0.25",
    '""', '"plain"', '"café"', '"\U0001F600 astral \U0001D11E"', '"  "',
    '"tab\\t nl\\n cr\\r bs\\b ff\\f quote\\" slash\\\\ solidus\\/ del\x7f"',
    '"\\u0000\\u001f\\u007f\\u0080\\u00ff\\u0100\\ud7ff\\ue000\\uffff"',
    '"\\ud83d\\ude00 pair"', "[]", "{}", "[[]]", "[{}]", '{"a":[]}', '{"a":{}}',
    "[1,2,3]", '[1,[2,[3,[4]]]]', '{"b":1,"a":2,"c":3}',
    '{"z":{"y":{"x":1,"a":2},"b":[1,{"d":4,"c":3}]},"a":null}',
    '{"é":1,"e":2,"\U0001F600":3,"ÿ":4}',
    '{"key with \\"quotes\\"":"v","k\\n":[true,false,null]}',
    '[{"id":1,"name":"aé","tags":["x","y"],"nested":{"p":1.5,"q":[]}},{"id":2,"name":"","tags":[],"nested":{}}]',
    '{"list":[1,2,3,4,5,6,7,8,9,10],"text":"The quick brown fox über 世界","n":null,"t":true}',
    '{"deep":' + '[' * 20 + '1' + ']' * 20 + '}',
]
indents = [None, 0, 1, 2, 4, 16]
asciis = [False, True]
sorts = [False, True]
separators = [(",", ":"), (", ", ": "), (",", ": "), (" , ", " : "), ("", ""), (";", "=")]

cases = []
for doc in docs:
    obj = json.loads(doc)
    for indent, ascii_only, sort_keys, (item, key) in itertools.product(indents, asciis, sorts, separators):
        cases.append({
            "source": doc,
            "indent": indent,
            "ascii_only": ascii_only,
            "sort_keys": sort_keys,
            "item_separator": item,
            "key_separator": key,
            "expected": json.dumps(obj, indent=indent, ensure_ascii=ascii_only, sort_keys=sort_keys,
                                   separators=(item, key)),
        })

out = os.path.join(os.path.dirname(__file__), "..", "fixtures", "python-dumps.json")
with open(out, "w") as handle:
    json.dump({"python": __import__("sys").version.split()[0], "cases": cases}, handle,
              ensure_ascii=True, indent=0)
    handle.write("\n")
print(len(cases), "cases")
