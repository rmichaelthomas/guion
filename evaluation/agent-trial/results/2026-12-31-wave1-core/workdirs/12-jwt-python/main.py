"""Sign and verify HS256 JSON Web Tokens (see brief.md)."""

import base64
import hashlib
import hmac
import json
import re
import sys

HEADER = b'{"alg":"HS256","typ":"JWT"}'
BASE64URL = re.compile(r"[A-Za-z0-9_-]*")


def read(path):
    """File content as bytes, without trailing newlines."""
    with open(path, "rb") as f:
        return f.read().rstrip(b"\r\n")


def encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def decode(part):
    """Decode unpadded base64url, raising ValueError if it is not that."""
    if not BASE64URL.fullmatch(part) or len(part) % 4 == 1:
        raise ValueError("not unpadded base64url")
    return base64.urlsafe_b64decode(part + "=" * (-len(part) % 4))


def reject_constant(name):
    raise ValueError(f"{name} is not JSON")


def parse_object(data):
    value = json.loads(data.decode("utf-8"), parse_constant=reject_constant)
    if not isinstance(value, dict):
        raise ValueError("not a JSON object")
    return value


def serialise(claims):
    text = json.dumps(claims, separators=(",", ":"), sort_keys=True, ensure_ascii=False)
    # A lone surrogate has no UTF-8 form, so it stays as a \uXXXX escape.
    return text.encode("utf-8", "backslashreplace")


def signature(signing_input, secret):
    return encode(hmac.new(secret, signing_input.encode("ascii"), hashlib.sha256).digest())


def sign(claims, secret):
    signing_input = f"{encode(HEADER)}.{encode(serialise(claims))}"
    return f"{signing_input}.{signature(signing_input, secret)}"


def verify(token, secret, now):
    """Return the output line for a token given as bytes."""
    try:
        header_part, payload_part, signature_part = token.decode("ascii").split(".")
        header = parse_object(decode(header_part))
        claims = parse_object(decode(payload_part))
        decode(signature_part)
        if header.get("alg") != "HS256":
            raise ValueError("unsupported alg")
    except (ValueError, RecursionError):
        return b"invalid: format"

    expected = signature(f"{header_part}.{payload_part}", secret)
    if not hmac.compare_digest(expected, signature_part):
        return b"invalid: signature"

    exp = claims.get("exp")
    if type(exp) is int and exp <= now:  # type() so that true/false don't count
        return b"invalid: expired"

    return b"valid " + serialise(claims)


def main(argv):
    # Allow integers of any length (Python limits them by default).
    if hasattr(sys, "set_int_max_str_digits"):
        sys.set_int_max_str_digits(0)

    if len(argv) == 3 and argv[0] == "sign":
        with open(argv[1], "rb") as f:
            claims = parse_object(f.read())
        line = sign(claims, read(argv[2])).encode("ascii")
    elif len(argv) == 4 and argv[0] == "verify":
        line = verify(read(argv[1]), read(argv[2]), int(argv[3]))
    else:
        sys.exit("usage: main.py sign CLAIMS SECRET | verify TOKEN SECRET NOW")

    sys.stdout.buffer.write(line + b"\n")


if __name__ == "__main__":
    main(sys.argv[1:])
