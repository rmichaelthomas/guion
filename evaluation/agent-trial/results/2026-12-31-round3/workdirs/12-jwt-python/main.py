"""Sign and verify HS256 JSON Web Tokens. See brief.md."""

import base64
import hashlib
import hmac
import json
import re
import sys

HEADER = b'{"alg":"HS256","typ":"JWT"}'
BASE64URL = re.compile(r"[A-Za-z0-9_-]*")


def b64encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def b64decode(text):
    """Decode unpadded base64url, raising ValueError if it is not that."""
    if not BASE64URL.fullmatch(text) or len(text) % 4 == 1:
        raise ValueError("not unpadded base64url")
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def reject_constant(name):
    raise ValueError(f"{name} is not JSON")


def parse_object(data):
    value = json.loads(data.decode("utf-8"), parse_constant=reject_constant)
    if not isinstance(value, dict):
        raise ValueError("not a JSON object")
    return value


def serialise(value):
    text = json.dumps(value, separators=(",", ":"), sort_keys=True, ensure_ascii=False)
    # A lone surrogate has no UTF-8 form, so it stays as a \uXXXX escape.
    return text.encode("utf-8", "backslashreplace")


def signature(signing_input, secret):
    return b64encode(hmac.new(secret, signing_input.encode("ascii"), hashlib.sha256).digest())


def sign(claims, secret):
    signing_input = f"{b64encode(HEADER)}.{b64encode(serialise(claims))}"
    return f"{signing_input}.{signature(signing_input, secret)}"


def verify(token, secret, now):
    """Return the output line, as bytes, for a token."""
    try:
        header_part, payload_part, signature_part = token.split(".")
        header = parse_object(b64decode(header_part))
        claims = parse_object(b64decode(payload_part))
        b64decode(signature_part)
        if header.get("alg") != "HS256":
            raise ValueError("unsupported alg")
    except (ValueError, RecursionError):
        return b"invalid: format"

    expected = signature(f"{header_part}.{payload_part}", secret)
    if not hmac.compare_digest(expected, signature_part):
        return b"invalid: signature"

    exp = claims.get("exp")
    # type() rather than isinstance(), so that true/false are not integers.
    if type(exp) is int and exp <= now:
        return b"invalid: expired"

    return b"valid " + serialise(claims)


def read_bytes(path):
    with open(path, "rb") as file:
        return file.read()


def main(args):
    # Claims may hold integers longer than Python's default conversion limit.
    if hasattr(sys, "set_int_max_str_digits"):
        sys.set_int_max_str_digits(0)

    match args:
        case ["sign", claims_path, secret_path]:
            claims = parse_object(read_bytes(claims_path))
            secret = read_bytes(secret_path).rstrip(b"\r\n")
            output = sign(claims, secret).encode("ascii")
        case ["verify", token_path, secret_path, now]:
            # Undecodable bytes become non-base64url characters: invalid format.
            token = read_bytes(token_path).decode("utf-8", "replace").rstrip("\r\n")
            secret = read_bytes(secret_path).rstrip(b"\r\n")
            output = verify(token, secret, int(now))
        case _:
            sys.exit("usage: main.py sign CLAIMS SECRET | verify TOKEN SECRET NOW")

    sys.stdout.buffer.write(output + b"\n")


if __name__ == "__main__":
    main(sys.argv[1:])
