# Token tool (HS256 JSON Web Tokens)

Invocations:

- `PROGRAM sign claims.json secret.txt`
- `PROGRAM verify token.txt secret.txt NOW`

The secret is the content of `secret.txt` without trailing newlines. `NOW` is the current time in seconds; do not read the clock.

`sign` prints the token for the JSON object in `claims.json`. The header is exactly `{"alg":"HS256","typ":"JWT"}`. The payload is the claims serialised compactly (no spaces), object keys sorted at every level, non-ASCII characters written directly as UTF-8. The three parts are base64url without padding.

`verify` prints one line, checking in this order:

1. `invalid: format` if the token is not three dot-separated parts of unpadded base64url whose first two decode to JSON objects, or the header's `alg` is not `HS256`.
2. `invalid: signature` if the signature does not match.
3. `invalid: expired` if the claims have an integer `exp` that is less than or equal to `NOW`.
4. Otherwise `valid CLAIMS`, with the claims serialised as for `sign`.

Exit status is 0 in every one of these cases.

Sample cases are in `public/`: each folder has `case.json` (the arguments), `in/` (the files present when the program runs) and `expected/` (what a correct program produces; `stdout.txt` is its exact standard output). Your program is also run on other inputs of the same shape. Unless a case says otherwise it must exit with status 0. Every output line ends with a newline.
