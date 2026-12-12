"""Decodes the DAG-CBOR encodings that crates/crypto/tests/dagcbor_decode_vectors.rs writes (one
`hex<TAB>json` line each, json being what Guion's dagcbor_decode gave) with an independent
implementation, Python's `dag-cbor`, and checks that both decoders give the same value.

    python3 -I scripts/verify-seal-decode-didkey-merge-crosscheck.py DUMP

Values are compared exactly: integers by value, floats by their 64-bit pattern (so -0.0 is not 0.0),
byte strings by bytes and CID links by their base32 text. Prints one summary line; exits 1 on any
disagreement.
"""

import base64
import json
import struct
import sys

import dag_cbor


def from_python(value):
    """dag_cbor's value as a comparable tree."""
    if value is None or isinstance(value, bool):
        return ("simple", value)
    if isinstance(value, int):
        return ("int", value)
    if isinstance(value, float):
        return ("float", struct.pack(">d", value))
    if isinstance(value, str):
        return ("text", value)
    if isinstance(value, bytes):
        return ("bytes", value)
    if isinstance(value, list):
        return ("list", tuple(from_python(item) for item in value))
    if isinstance(value, dict):
        return ("map", tuple(sorted((key, from_python(item)) for key, item in value.items())))
    # A CID: dag_cbor gives a multiformats CID object, written in base32 with its "b" prefix.
    return ("cid", value.encode("base32"))


def from_guion(value):
    """Guion's Json form as the same tree."""
    if value is None or isinstance(value, bool):
        return ("simple", value)
    if isinstance(value, int):
        return ("int", value)
    if isinstance(value, float):
        return ("float", struct.pack(">d", value))
    if isinstance(value, str):
        return ("text", value)
    if isinstance(value, list):
        return ("list", tuple(from_guion(item) for item in value))
    if isinstance(value, dict):
        if list(value) == ["/"]:
            link = value["/"]
            if isinstance(link, str):
                return ("cid", link)
            return ("bytes", base64.b64decode(link["bytes"], validate=True))
        return ("map", tuple(sorted((key, from_guion(item)) for key, item in value.items())))
    raise ValueError(f"unexpected {value!r}")


def main(path):
    count = 0
    differ = []
    for line in open(path, encoding="utf-8"):
        encoded, decoded = line.rstrip("\n").split("\t", 1)
        count += 1
        theirs = from_python(dag_cbor.decode(bytes.fromhex(encoded)))
        ours = from_guion(json.loads(decoded))
        if theirs != ours:
            differ.append(encoded[:80])
    print(f"{count} encodings decoded by dag-cbor and by Guion; {len(differ)} disagree"
          + (f" (first: {differ[0]})" if differ else ""))
    return 0 if count > 0 and not differ else 1


if __name__ == "__main__":
    sys.exit(main(sys.argv[1]))
