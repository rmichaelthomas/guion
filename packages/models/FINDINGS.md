# Findings in Guion while writing this package

Nothing found is open.

## Closed

All five were closed on 2026-12-31, for the release after 0.17.0.

### 1. A record tape kept `x-api-key` (and any other key header) in the clear

Only `Authorization`, `Cookie` and `Proxy-Authorization` were left out, so `x-api-key` (Anthropic's
older header), `api-key` (Azure) and the like were written into the call's readable argument preview.

Closed by a rule about names (`crates/url/src/secrets.rs`) in place of the list of three. It covers
request and response headers, query parameters, a user and password in a URL, and the values of
`Set-Cookie`; and it applies to tapes, refusals under data terms and download errors. A replay does
not depend on what was left out.

### 2. A library's network use was missed when it was only re-exported

`guion check` warned that a library "declares network hosts but the library never uses the network"
when the use was reached through `pub import`, and did not notice such a use when it was not declared.
Closed: it follows `pub import` through the library's own modules, for every kind of capability.

### 3. `std:http` could not read a response as it arrives

Streaming here was a second HTTP client over `std:net` with a grant of its own. Closed by
`http_request_stream`, `http_stream_read`, `http_stream_line` and `http_stream_close` in `std:http`.
`src/http1.gu` is gone, and streaming needs only `[network].hosts`. A Guion program's requests use no
proxy, streamed or not.

### 4. A streamed request's replay depended on the key

The tape hashed the bytes given to `tcp_send`, the key among them. Closed by 3: a stream is recorded
like any request, and `crates/cli/tests/models_package.rs` replays one with another key and no server.

### 5. Defaults that are short for model calls

The defaults are as they were: `[network].timeout_ms` is 15000 and `max_request_bytes` 1 MiB, and a
project that calls a model has to raise them (the README shows the lines). Closed as far as finding
that out goes: an error about a timeout or a size names the line of `guion.toml` that raises it, and a
socket call that asks for a longer wait than the project allows waits as long as it may, as an HTTP
request does, where it was an error.

## Seen in release 0.17.0

A bare `return` in a `Unit` function was `E_SYNTAX` in the installed 0.17.0 and runs when built from
the branch this package was written on.
