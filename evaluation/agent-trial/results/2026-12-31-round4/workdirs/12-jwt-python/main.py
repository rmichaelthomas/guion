"""HS256 JSON Web Token tool: sign claims or verify a token."""
import base64
import hashlib
import hmac
import json
import math
import re
import sys

HEADER = b'{"alg":"HS256","typ":"JWT"}'


def b64encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def b64decode(text):
    """Decode unpadded base64url, raising ValueError on anything else."""
    if not re.fullmatch(r"[A-Za-z0-9_-]*", text) or len(text) % 4 == 1:
        raise ValueError("not unpadded base64url")
    return base64.urlsafe_b64decode(text + "=" * (-len(text) % 4))


def finite_float(text):
    value = float(text)
    if not math.isfinite(value):
        raise ValueError("number out of range")
    return value


def reject_constant(text):
    raise ValueError("not JSON: " + text)


def parse_object(data):
    value = json.loads(data.decode("utf-8"), parse_float=finite_float,
                       parse_constant=reject_constant)
    if not isinstance(value, dict):
        raise ValueError("not a JSON object")
    return value


def serialise(claims):
    text = json.dumps(claims, ensure_ascii=False, sort_keys=True,
                      separators=(",", ":"))
    # A lone surrogate has no UTF-8 form, so it stays as a \uXXXX escape.
    return text.encode("utf-8", "backslashreplace")


def signature(signing_input, secret):
    return b64encode(hmac.new(secret, signing_input.encode("ascii"),
                              hashlib.sha256).digest())


def sign(claims, secret):
    signing_input = b64encode(HEADER) + "." + b64encode(serialise(claims))
    return signing_input + "." + signature(signing_input, secret)


def verify(token, secret, now):
    """Return the output line, as bytes, for a token given as bytes."""
    try:
        parts = token.decode("ascii").split(".")
        if len(parts) != 3:
            raise ValueError("not three parts")
        header_bytes, payload_bytes, _ = [b64decode(part) for part in parts]
        header = parse_object(header_bytes)
        claims = parse_object(payload_bytes)
        if header.get("alg") != "HS256":
            raise ValueError("wrong algorithm")
        output = serialise(claims)
    except (ValueError, RecursionError):
        return b"invalid: format"

    expected = signature(parts[0] + "." + parts[1], secret)
    if not hmac.compare_digest(expected, parts[2]):
        return b"invalid: signature"

    exp = claims.get("exp")
    if type(exp) is int and exp <= now:  # type() so that booleans do not count
        return b"invalid: expired"
    return b"valid " + output


def read_without_newlines(path):
    with open(path, "rb") as file:
        return file.read().rstrip(b"\r\n")


def main(args):
    if len(args) == 3 and args[0] == "sign":
        with open(args[1], "rb") as file:
            claims = parse_object(file.read())
        line = sign(claims, read_without_newlines(args[2])).encode("ascii")
    elif len(args) == 4 and args[0] == "verify":
        line = verify(read_without_newlines(args[1]),
                      read_without_newlines(args[2]), int(args[3]))
    else:
        sys.exit("usage: main.py sign CLAIMS SECRET | verify TOKEN SECRET NOW")
    sys.stdout.buffer.write(line + b"\n")


if __name__ == "__main__":
    main(sys.argv[1:])
