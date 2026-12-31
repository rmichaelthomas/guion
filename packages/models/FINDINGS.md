# Findings in Guion while writing this package

## 1. A record tape keeps `x-api-key` (and any other key header) in the clear

Only `Authorization`, `Cookie` and `Proxy-Authorization` are left out
(`is_credential_header` in `crates/runtime/src/tape.rs`). `x-api-key` (Anthropic's older header),
`api-key` (Azure) and the like are written into the call's readable argument preview.

`guion.toml`: `[network]` `hosts = ["127.0.0.1"]`. With any server on port 8765:

```
fn main() -> Unit:
    let headers: Map[Text, Text] = {"x-api-key": "sk-SECRET-xkey"}
    match http_request("GET", "http://127.0.0.1:8765/", headers, ""):
        Ok(r):
            print("ok")
        Err(e):
            print(http_error_code(e))
```

`guion run --record tape probe.gu && grep -c sk-SECRET-xkey tape` finds it. The package avoids this
by sending `Authorization: Bearer`.

## 2. A bare `return` in a `Unit` function does not parse

The agent reference says a function returning `Unit` may use `return` with no value.

```
fn f(x: Bool) -> Unit:
    if x:
        return
    print("on")

fn main() -> Unit:
    f(false)
```

`error[E_SYNTAX]: expected an expression` at the end of the `return` line.

## 3. A library's network use is missed when it is only re-exported

`guion.toml` of a library: `exports = ["src/lib.gu"]`, `[capabilities] network = ["*"]`.
`src/lib.gu` is `pub import "net.gu"` plus any `pub fn`; `src/net.gu` is
`pub fn fetch(url: Text) -> Result[Text, HttpError]:` / `return http_get(url)`.
`guion check tests.gu` (importing `src/lib.gu`) warns "declares network hosts but the library never
uses the network". The package lists every module in `exports` instead.

## 4. `std:http` cannot read a response as it arrives

`http_request_bytes` returns only the whole body, so streaming here is a second HTTP client over
`std:net` (`src/http1.gu`, `src/stream.gu`): a different grant (`[sockets].connect`, not
`[network].hosts`), no connection reuse, no HTTP/2, no redirects. What would replace it: an
`http_request_stream(method, url, headers, body, timeout_ms)` giving status, headers and a handle,
with `http_stream_read(handle, max_bytes, idle_timeout_ms) -> Result[Bytes, HttpError]` (empty at the
end) and `http_stream_close(handle)`, under the `[network]` grant and on tapes like `http_request`.

## 5. A streamed request's replay depends on the key

A tape hashes the bytes given to `tcp_send`, the key among them. They are not written in the clear,
but replaying with another key diverges (`R_TAPE_DIVERGED`), which `http_request` avoids by leaving
`Authorization` out of the comparison. A request function as in 4 would fix it.

## 6. Defaults that are short for model calls

`[network].timeout_ms` is 15000 and `max_request_bytes` 1 MiB; `[sockets].timeout_ms` is 30000, and
asking `tcp_recv` for a longer wait is an error instead of being shortened. Each project that calls
a model has to raise them.
