"""Sign and verify HS256 JSON Web Tokens. See brief.md."""

import base64
import hashlib
import hmac
import json
import re
import sys

HEADER = b'{"alg":"HS256","typ":"JWT"}'


def b64encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def b64decode(text):
    """Decode unpadded base64url, raising ValueError if it is malformed."""
    if not re.fullmatch(r"[A-Za-z0-9_-]*", text) or len(text) % 4 == 1:
        raise ValueError("not unpadded base64url")
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def reject_constant(name):
    raise ValueError(f"{name} is not valid JSON")


def parse_object(data):
    value = json.loads(data.decode("utf-8"), parse_constant=reject_constant)
    if not isinstance(value, dict):
        raise ValueError("not a JSON object")
    return value


def serialise(value):
    text = json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
    # Lone surrogates have no UTF-8 form, so they stay as \u escapes.
    return re.sub("[\ud800-\udfff]", lambda m: f"\\u{ord(m[0]):04x}", text)


def signature(signing_input, secret):
    return b64encode(hmac.new(secret, signing_input.encode("ascii"), hashlib.sha256).digest())


def sign(claims, secret):
    signing_input = f"{b64encode(HEADER)}.{b64encode(serialise(claims).encode('utf-8'))}"
    return f"{signing_input}.{signature(signing_input, secret)}"


def verify(token, secret, now):
    try:
        header_part, payload_part, signature_part = token.split(".")
        header = parse_object(b64decode(header_part))
        claims = parse_object(b64decode(payload_part))
        b64decode(signature_part)
        if header.get("alg") != "HS256":
            raise ValueError("unsupported alg")
    except (ValueError, RecursionError):
        return "invalid: format"

    expected = signature(f"{header_part}.{payload_part}", secret)
    if not hmac.compare_digest(expected, signature_part):
        return "invalid: signature"

    exp = claims.get("exp")
    # type() rather than isinstance(), so that true/false are not integers.
    if type(exp) is int and exp <= now:
        return "invalid: expired"

    return f"valid {serialise(claims)}"


def read_bytes(path):
    with open(path, "rb") as file:
        return file.read()


def main(args):
    # Claims may hold integers longer than Python's default conversion limit.
    if hasattr(sys, "set_int_max_str_digits"):
        sys.set_int_max_str_digits(0)

    if len(args) == 3 and args[0] == "sign":
        claims = parse_object(read_bytes(args[1]))
        output = sign(claims, read_bytes(args[2]).rstrip(b"\r\n"))
    elif len(args) == 4 and args[0] == "verify":
        # Undecodable bytes become U+FFFD, which fails the format check.
        token = read_bytes(args[1]).decode("utf-8", errors="replace").rstrip("\r\n")
        output = verify(token, read_bytes(args[2]).rstrip(b"\r\n"), int(args[3]))
    else:
        sys.exit("usage: main.py sign CLAIMS SECRET | verify TOKEN SECRET NOW")

    sys.stdout.buffer.write((output + "\n").encode("utf-8"))


if __name__ == "__main__":
    main(sys.argv[1:])
