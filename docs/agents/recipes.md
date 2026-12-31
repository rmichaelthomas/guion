# Guion recipes for agents

These programs are stored as runnable `.gu` files and compiled with the current Guion CLI; the HTTP server and its test script stand on this page in full, and a test runs them from here. Commands below use the source checkout from its root; with a built `guion` executable, remove `cargo run --locked -p guion-cli --`.

## Read a JSON file from a CLI argument

Source: [`file_data_cli.gu`](examples/file_data_cli.gu). Fixture: [`records.json`](examples/records.json).

```sh
cargo run --locked -p guion-cli -- run docs/agents/examples/file_data_cli.gu records.json
```

Expected output:

```text
3
```

The program reads the named file, parses its JSON array, reports the row count, and returns a nonzero status with an error code if reading or parsing fails. When the input is outside the source directory, pass a granted directory with `--file-root` and keep the guest path relative to that grant.

## Resolve a local time without hiding ambiguity

Source: [`native_temporal_resolution.gu`](examples/native_temporal_resolution.gu).

```sh
cargo run --locked -p guion-cli -- run docs/agents/examples/native_temporal_resolution.gu
```

The example reports the packaged timezone-data version, preserves the original local fields and timezone, and prints every matching UTC candidate. A daylight-saving gap has no candidate; a fold has two in chronological order. The example then demonstrates a caller-owned policy that chooses the earlier fold occurrence. Guion's resolver itself never chooses or shifts a time. An invalid calendar date returns the stable `E_DATE` code. The operation is pure and needs no clock, filesystem, or network grant.

## Make an HTTP request with a narrow grant

Source: [`http_request.gu`](examples/http_request.gu).

```sh
cargo run --locked -p guion-cli -- run --allow-http-host api.example.org docs/agents/examples/http_request.gu https://api.example.org/health
```

Replace the example hostname and URL with the service you intend to call. The hostname grant must exactly match the URL host. `http_request_bytes` returns a typed `HttpResponse` with status, headers, and the exact response bytes. Use `http_response_text` to decode checked UTF-8 or `std:http.http_response_json` to parse JSON directly from those bytes. Non-2xx statuses remain response values; invalid UTF-8 and malformed JSON are recoverable typed errors. Errors go to stderr, and network access remains denied if the grant is omitted.

## Write a small HTTP server and test it

Save this as `server.gu`. It is a whole server: it answers one request at a time until it is stopped.

```guion
import "std:http_server"
import "std:net"

fn respond_json(request: HttpServerRequest, status: Int, value: Json) -> Unit:
    # A client that has gone away is no reason to stop, so the result is not used.
    let _sent = http_server_respond(request, status, "application/json", bytes_from_text(json_stringify(value)))

fn answer(request: HttpServerRequest) -> Unit:
    if request.method == "GET" and request.path == "/health":
        respond_json(request, 200, json_set(json_object(), "status", json_text("ok")))
        return
    respond_json(request, 404, json_set(json_object(), "error", json_text("not found")))

fn main() -> Int:
    let listener = unwrap(http_server_listen("127.0.0.1", unwrap(text_parse_int(args()[0]))))
    print(f"listening on {unwrap(tcp_listener_port(listener))}")
    while true:
        match http_server_accept(listener, 60000):
            Ok(conn):
                match http_server_read_request(conn, 5000, 1048576):
                    Ok(request):
                        answer(request)
                    Err(_problem):
                        # This client sent nothing or something malformed. Go on with the next.
                        let _closed = tcp_close(conn)
            Err(problem):
                # Nobody came for a minute: wait again. Any other error would come back at once,
                # every time, so a loop that ignores it spins and never answers.
                if problem.code != "E_NET_TIMEOUT":
                    eprint(problem.code + " " + problem.message)
                    return 1
    return 0
```

Save this as `test_server.sh` beside it and run `sh test_server.sh`. Port 0 asks the system for a free port, and the server's first line says which one it got.

```sh
guion run --no-prompt --allow-bind 127.0.0.1:0 server.gu 0 > server.log 2>&1 &
server=$!
trap 'kill $server 2>/dev/null' EXIT
tries=0
until grep -q "listening on" server.log; do
    tries=$((tries + 1))
    if [ $tries -gt 100 ]; then cat server.log; exit 1; fi
    sleep 0.1
done
port=$(sed -n 's/listening on //p' server.log)
curl -sS --max-time 5 "http://127.0.0.1:$port/health"; echo
curl -sS --max-time 5 "http://127.0.0.1:$port/other"; echo
```

Expected output:

```text
{"status":"ok"}
{"error":"not found"}
```

- Give every request in a test a short time limit (`--max-time 5`). A server that never answers then shows in seconds. The system accepts a connection as soon as the port is listening, so connecting proves nothing about the program: ask for a response.
- `kill` ends the server at once, also while it waits for a client, and the port can be used again straight away. A program that must finish something first calls `process_signal_poll()` once at its start and checks `process_stop_requested()` between requests; it then needs a short accept timeout, such as 200.
- A fixed port needs its own grant: `--allow-bind 127.0.0.1:8080`, or `bind = ["127.0.0.1:8080"]` under `[sockets]` in `guion.toml`. Without it, `http_server_listen` gives `E_NET_DENIED`.
- Here a client that connects and sends nothing holds up the others for up to 5 seconds. [`concurrent_server.gu`](examples/concurrent_server.gu) shares the listener between several workers, and the `web` package adds routing, sessions and templates.

## Read TOML and write a SQLite record

Source: [`sqlite_toml.gu`](examples/sqlite_toml.gu). Input: [`settings.toml`](examples/settings.toml).

```sh
mkdir -p /tmp/guion-agent-data
cargo run --locked -p guion-cli -- run --file-root /tmp/guion-agent-data docs/agents/examples/sqlite_toml.gu
```

Expected output:

```text
Guion agents
```

The program reads its adjacent TOML file with `fs_read_text`, creates or opens `agent-recipes.sqlite3` under the extra data root, inserts the configured name in a transaction, reads the latest row, and closes the database. Each run inserts another row. CLI reads search the project root before extra `--file-root` roots; writes resolve under the last granted root. With this command, the final root is `/tmp/guion-agent-data`; without an extra root, the project root is used.

The recipe uses `?` to return service errors to `main`, which prints the stable error code and message to stderr and exits nonzero. If a failure occurs after SQLite opens, the runtime closes the invocation-owned handles and rolls back the still-open transaction when the invocation ends.

## Run bounded concurrent work

Source: [`concurrent_task.gu`](examples/concurrent_task.gu).

```sh
cargo run --locked -p guion-cli -- run docs/agents/examples/concurrent_task.gu
```

Expected output:

```text
[1, 4, 9, 16]
```

`parallel_map` runs a named worker function with a limit of three workers, keeps results in input order, and returns a typed `Result`. The program prints the failure code and message if a worker fails.

## Check common failure paths

Source: [`failure_paths.gu`](examples/failure_paths.gu). It has four independent modes so each denial can be reproduced without an external service:

```sh
cargo run --locked -p guion-cli -- run docs/agents/examples/failure_paths.gu missing-file
cargo run --locked -p guion-cli -- run docs/agents/examples/failure_paths.gu denied-http
mkdir -p /tmp/guion-agent-data
cargo run --locked -p guion-cli -- run --file-root /tmp/guion-agent-data docs/agents/examples/failure_paths.gu sqlite-escape
cargo run --locked -p guion-cli -- run docs/agents/examples/failure_paths.gu worker-failure
```

Each command intentionally exits with status 1 and prints the failure code to stdout. The `sqlite-escape` mode prints `E_SQLITE_PATH` because `../outside.sqlite3` leaves every granted root. `denied-http` prints `R_NETWORK_DENIED` before any request reaches the local URL because no host grant is present. `worker-failure` prints three lines: zero-based input index `1`, `R_ASSERTION`, and the assertion message. Work already completed by another worker is not rolled back.

## API and test contracts

The language signatures used in these programs come from `language/builtin-signatures.json`, `language/stdlib/*.gu`, and `language/host-api.md`; this page does not duplicate those signatures. CLI JSON report envelopes are described in [`cli-reports.schema.json`](cli-reports.schema.json). Their emitters and integration tests are indexed in [`index.json`](index.json).
