import base64
import binascii
import hashlib
import hmac
import json
import sys


def encode(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode("ascii")


def decode(text):
    if "=" in text:
        raise ValueError("padding")
    return base64.b64decode(text + "=" * (-len(text) % 4), altchars=b"-_", validate=True)


def compact(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def verify(token, secret, now):
    parts = token.split(".")
    if len(parts) != 3:
        return "invalid: format"
    try:
        header = json.loads(decode(parts[0]))
        claims = json.loads(decode(parts[1]))
        signature = decode(parts[2])
    except (ValueError, binascii.Error):
        return "invalid: format"
    if not isinstance(header, dict) or not isinstance(claims, dict) or header.get("alg") != "HS256":
        return "invalid: format"
    expected = hmac.new(secret, f"{parts[0]}.{parts[1]}".encode("ascii"), hashlib.sha256).digest()
    if not hmac.compare_digest(expected, signature):
        return "invalid: signature"
    if "exp" in claims and claims["exp"] <= now:
        return "invalid: expired"
    return "valid " + compact(claims)


command = sys.argv[1]
with open(sys.argv[3], "rb") as handle:
    secret = handle.read().rstrip(b"\n")
with open(sys.argv[2], encoding="utf-8") as handle:
    content = handle.read()
if command == "sign":
    head = encode(b'{"alg":"HS256","typ":"JWT"}')
    body = encode(compact(json.loads(content)).encode("utf-8"))
    signing = f"{head}.{body}"
    print(signing + "." + encode(hmac.new(secret, signing.encode("ascii"), hashlib.sha256).digest()))
else:
    print(verify(content.strip(), secret, int(sys.argv[4])))
