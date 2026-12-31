# Guion host API contract

Status: executable contract for the current build. `print`, `args`, `args_from`, exact-grant environment reads, text and byte file operations, default-deny bounded HTTP requests, explicitly granted clock reads, packaged timezone resolution, `assert`, `len`, JSON operations, and the initial bounded `parallel_map` are implemented.

## Capabilities and policy

The runtime receives a `HostPolicy` when an artifact is loaded. It grants individual capabilities and resource ceilings. Guest source cannot expand those grants. The embedding API and CLI use the same host service implementations. The CLI reads optional ceilings from `[runtime]` in `guion.toml`; embedders can set the same fields in `HostPolicy`. The CLI's default file root is the project root; path checks are defense in depth and do not isolate a process from the operating system.

The runtime has a default cumulative allocation budget of 268435456 estimated bytes per invocation. The estimate is charged for input values, collection and record construction, text/byte/JSON values, file and Python return values, output rendering, and parallel work. Interpreter/JIT frames, operand stacks, and scalar arithmetic temporaries are excluded so backend selection does not change this limit. Integer growth is bounded separately by the digit ceiling. Nested functions share the invocation budget. Parallel workers share the same counter while preserving a quarter of the remaining allowance for the calling VM to receive and handle the group's result. Exhaustion reports `R_ALLOCATION_LIMIT`. This estimates language-level allocations; it is not exact allocator accounting, an RSS ceiling, or an operating-system sandbox. Output, source/artifact size, file size, collection count, integer digits, text size, call depth and instruction work keep their separate limits. When a program runs under the `guion` command line, the limit bounds the memory the program holds rather than the total it ever allocates: running out of the estimate makes the runtime measure the memory the process's allocator actually holds (small-object chunks plus live large blocks), refill the allowance to the limit minus that, and fail only when what is held reaches the limit, with the message `memory limit reached: N bytes in use of L allowed`. Embedders get the same behaviour by registering a probe with `guion_runtime::set_live_memory_probe`; without one the estimate stays a cumulative budget. The command line also sets no instruction limit unless `[runtime] instruction_limit` gives one; `HostPolicy::default()` keeps 2,000,000 for embedders, and an artifact built with a limit keeps it, since the runtime applies the stricter of artifact and host.

The CLI accepts positive integer ceilings under `[runtime]`:

```toml
[runtime]
instruction_limit = 2000000
allocation_limit_bytes = 268435456
call_depth_limit = 128
output_limit_bytes = 1000000
max_integer_digits = 4096
max_text_bytes = 16777216
max_collection_items = 1000000
max_parallelism = 8
max_file_bytes = 16777216
```

Unknown `[runtime]` fields are errors so spelling mistakes do not silently select defaults. These limits apply to `guion run` and discovered tests; compile-time source and artifact limits are enforced separately.

Environment reads are denied by default. A project opts in to individual variable names with `[environment].variables`; values remain process-provided at launch and are never copied into the project manifest or artifact.

```toml
[environment]
variables = ["API_TOKEN"]
```

Wall-clock access is denied by default. A project opts in with `[clock].enabled = true`, an embedding host uses `HostPolicy::with_clock_access()`, or a single CLI run uses `guion run --allow-clock`. Clock reads are nondeterministic and are reported as `clock.read` by `guion inspect --json`. `time_today_local()` follows the host process time zone; the time zone and daylight-saving database come from the host operating system.

Each operation has an explicit failure result. Host failures carry a stable code, message, and source trace. Partial writes or other completed external effects are reported as completed effects; errors do not imply rollback. A host call that blocks must have a deadline and a cancellation policy or be rejected by the current target.

## Public operations

| Operation | Proposed signature | Capability and rules | Status |
|---|---|---|---|
| output | `print(value: Any) -> Unit` | UTF-8 text, bounded per invocation | Implemented |
| arguments | `args() -> List[Text]` | Read only process arguments after the source path | Implemented |
| argument suffix | `args_from(start: Int) -> List[Text]` | Zero-based suffix of process arguments; negative or past-end index returns `R_ARGUMENT_INDEX` | Implemented in artifact format 22 |
| standard input line | `stdin_read_line() -> Result[Option[Text], StdError]` | No grant; reported as the effect `process.stdin`; a line is bounded by `[runtime] stdin_line_limit_bytes`; unavailable in the browser VM (`R_HOST_UNSUPPORTED`) | Implemented in artifact format 77 |
| standard input remainder | `stdin_read_all() -> Result[Bytes, StdError]` | No grant; reported as the effect `process.stdin`; bounded by `max_file_bytes`; unavailable in the browser VM (`R_HOST_UNSUPPORTED`) | Implemented in artifact format 77 |
| environment | `env(name: Text) -> Option[Text]` | Exact variable-name grant in `[environment].variables`; unset values return `None`; ungranted names return `R_ENV_DENIED` | Implemented in artifact format 24 |
| read text | `read_text(path: Text) -> Result[Text, FileError]` | Read grant; relative path under root; bounded bytes; UTF-8 required | Implemented; policy size-limit failures remain runtime errors |
| write text | `write_text(path: Text, content: Text) -> Result[Unit, FileError]` | Write grant; relative path under root; bounded bytes | Implemented; uses direct filesystem write, so failure can leave a partial file |
| atomic text replace | `write_text_atomic(path: Text, content: Text) -> Result[Unit, FileError]` | Write grant; writes and syncs a temporary sibling, then renames it over the target; temporary file is removed on reported errors | Implemented in artifact format 21; atomic visibility does not serialize writers or guarantee directory-entry durability |
| read bytes | `read_bytes(path: Text) -> Result[Bytes, FileError]` | Same root and file-size policy as text; preserves all bytes, including invalid UTF-8 and NUL | Implemented |
| write bytes | `write_bytes(path: Text, content: Bytes) -> Result[Unit, FileError]` | Same root and file-size policy as text | Implemented; direct filesystem write can leave a partial file on OS failure |
| JSON decode | `json_parse(text: Text) -> Result[Json, JsonError]` | Depth and input byte limits; malformed syntax and duplicate object keys return `JsonError` with stable code, message, line, and byte column; resource-limit failures remain runtime errors | Implemented |
| JSON column extraction | `json_int_column(rows, field) -> List[Int]`, `json_text_categories(rows, field) -> Json`, `json_as_int_list(values) -> List[Int]` | Typed bulk extraction from row arrays; exact integers only; category codes follow first-seen label order; traced type/field errors and normal collection/allocation ceilings | Implemented in artifact format 29 |
| JSON projection | `json_project_columns(source, rows_path, field_names) -> Result[Json, JsonError]`, `json_text_categories_values(values) -> Json` | Streaming projection retains requested fields as columns; validates ignored JSON for syntax, duplicate keys, and limits; category codes follow first-seen label order | Implemented in artifact format 30 |
| JSON encode | `json_stringify(value: Json) -> Text` | Stable object key order; bounded output; encode failures are stable runtime errors | Implemented |
| text case | `text_lower(value: Text) -> Text`, `text_upper(value: Text) -> Text` | Unicode default case mapping, for display (`text_casefold` compares without case); no grant; a result over the text limit is `R_TEXT_LIMIT` | Implemented in artifact format 90 |
| JSON keys in document order | `json_keys_in_order(source: Text) -> Result[List[Text], JsonError]` | Top-level keys of the object a text writes, in the order the text writes them (a `Json` value keeps its keys sorted); the text is decoded as `json_parse` decodes it, so its errors and limits apply; text that is not an object is `Err` with code `R_JSON_TYPE`; bounded by the collection and allocation limits | Implemented in artifact format 93 |
| JSON keys | `json_keys(value: Json) -> Result[List[Text], JsonError]` | Top-level keys of an object in the order `json_stringify` writes them; a value that is not an object is `Err` with code `R_JSON_TYPE`; bounded by the collection and allocation limits | Implemented in artifact format 90 |
| JSON pretty encode | `json_stringify_pretty(value: Json, indent: Int) -> Text` | One member or element per line, `indent` spaces per level; `indent` is 0 to 16 or `R_JSON_INDENT`; no trailing newline; bounded output | Implemented in artifact format 90 |
| integer radix | `int_to_text_radix(value: Int, radix: Int) -> Text`, `text_parse_int_radix(text: Text, radix: Int) -> Result[Int, FileError]` | Radix 2 to 36 (else `R_RADIX_RANGE`); lowercase digits, `-` for negatives, no prefix or separators; parsing takes either case and one leading `-`, else `E_INT_PARSE`; a value over the digit limit is `R_INTEGER_LIMIT`; no grant | Implemented in artifact format 90 |
| file modes | `fs_set_mode(path: Text, mode: Int) -> Result[Unit, FileError]`, `fs_mode(path: Text) -> Result[Int, FileError]` | Permission bits as an `Int` (0 to 0o7777 to set), as `chmod`; path resolved against the file root like the other `std:fs` functions; write grant to set, read grant to read; `R_FILE_MODE_INVALID`, `R_FILE_UNSUPPORTED` (no permission bits) | Implemented in artifact format 90 |
| TOML text lists and keys | `toml_get_text_list(document: TomlDocument, path: List[Text]) -> Result[List[Text], StdError]`, `toml_keys(document: TomlDocument, path: List[Text]) -> Result[List[Text], StdError]` | The strings of an array in order, and a table's keys in document order (an empty path is the root table); a missing path, a wrong kind of value or a non-string element is `E_TOML_TYPE`; no grant; runs in the browser VM | Implemented in artifact format 91 |
| disk usage and links | `fs_disk_usage(path: Text) -> Result[Int, FileError]`, `fs_free_space(path: Text) -> Result[Int, FileError]`, `fs_is_link(path: Text) -> Result[Bool, FileError]` | Disk bytes of an entry (`st_blocks * 512`, a directory adds everything beneath it, never follows links, skips other devices, counts hard links once; `R_FILE_NOT_FOUND`, `R_FILE_PERMISSION` naming an unreadable directory beneath, vanished children skipped); bytes free to an unprivileged user on the volume of `path` (`statvfs`, follows links, `.` is the file root); whether the entry is a symbolic link (`Ok(true)` even if dangling, `Ok(false)` for anything else or a missing path); file-read grant only, effect `filesystem.read`; `fs_disk_usage` and `fs_is_link` search every read root and refuse a symlinked leading component with `R_HOST_DENIED`; on Windows the allocation size the file system reports and the space free to the user; `R_HOST_UNSUPPORTED` in the browser VM | Implemented in artifact format 91 |
| make link | `fs_make_link(target: Text, link: Text) -> Result[Unit, FileError]` | Symbolic link at `link` whose stored text is `target`, as `ln -s`; `target` is stored as is (relative, absolute, outside the root or dangling) and reads through the link stay confined; `link` is a new entry whose parent is inside the file root, an existing entry is `R_FILE_EXISTS`; file-write grant, effect `filesystem.write`; on Windows `/` in the target is stored as `\` and a user without the right to make links gets `R_FILE_PERMISSION`; `R_HOST_UNSUPPORTED` in the browser VM | Implemented in artifact format 91 |
| file writer | `fs_open_writer(path: Text) -> Result[FileWriter, FileError]`, `fs_write(writer: FileWriter, text: Text) -> Result[Unit, FileError]`, `fs_close_writer(writer: FileWriter) -> Result[Unit, FileError]` | Streams text into a file a piece at a time, the counterpart of the line reader: open creates or empties the file inside the file root, write appends in order through a 64 KiB buffer (charged to the allocation budget when the writer opens), close writes out the buffer and reports any error; one write over `max_file_bytes` is `R_FILE_LIMIT`, the file as a whole has no limit; a closed writer is `R_RESOURCE_CLOSED`; a writer left open when the program ends is flushed and closed; file-write grant, effect `filesystem.write`, `R_HOST_UNSUPPORTED` in the browser VM | Implemented in artifact format 94 |
| peer address | `tcp_peer(conn: TcpConn) -> Result[PeerAddress, StdError]`, `http_server_peer(request: HttpServerRequest) -> Result[PeerAddress, StdError]`, `Request.peer` | The remote end of a connected TCP or TLS socket as host and port (IPv6 without brackets, IPv4-mapped IPv6 as IPv4); `Request.peer` is `host:port` with IPv6 in brackets, empty when unknown; no grant beyond holding the connection; effect `network.socket`; `E_NET_HANDLE` for anything but a connected socket; `R_HOST_UNSUPPORTED` in the browser VM | Implemented in artifact format 90 |
| stop requested | `process_stop_requested() -> Bool` | True once an `INT`, `TERM` or `HUP` has arrived in a program that polls for signals (`process_signal_poll` called at least once); sticky, the same on every thread, does not clear the pending signal or change `process_signal_poll` or `sleep_ms`; no grant; effect `process.signals`; false in the browser VM; recorded on tapes like `process_signal_poll` | Implemented in artifact format 90 |
| JSON values | `json_null`, `json_bool`, `json_int`, `json_float`, `json_text`, `json_array`, `json_object` | Typed constructors; same JSON and allocation ceilings; artifact format 20 | Implemented |
| JSON updates | `json_push(array: Json, value: Json) -> Json`, `json_set(object: Json, key: Text, value: Json) -> Json` | Immutable updated copy; rejects the wrong container kind and enforces collection/text ceilings; artifact format 20 | Implemented |
| HTTP text GET | `http_get(url: Text) -> Result[Text, HttpError]` | Exact-host grant required; HTTP/HTTPS only; proxy auto-discovery disabled; time, redirect and streamed body limits; non-2xx status is `Err` | Implemented |
| General HTTP request | `http_request(method: Text, url: Text, headers: Map[Text], body: Text) -> Result[Json, HttpError]` | Exact-host grant; GET/POST/PUT/PATCH/DELETE/HEAD/OPTIONS; bounded UTF-8 request/response bodies; same-origin redirects; non-2xx status returned in JSON envelope | Implemented; text response decoding is checked UTF-8 |
| Byte HTTP request | `http_request_bytes(method: Text, url: Text, headers: Map[Text, Text], body: Bytes, timeout_ms: Int) -> Result[HttpResponse, HttpError]` | Exact-host grant; exact request/response bytes; bounded total deadline and body; redirects stay on the initial origin; cancellation interrupts in-flight reads | Implemented in artifact format 38 |
| HTTP response as it arrives | `http_request_stream(method: Text, url: Text, headers: Map[Text, Text], body: Bytes, timeout_ms: Int, extra_ca_pem: Text = "") -> Result[HttpStream, HttpError]`, `http_stream_read`, `http_stream_line`, `http_stream_close` | Exact-host grant, redirects and request limits as above; idle timeout for each read; one limit on the whole body as sent and as decoded; at most 64 open; format 119 | Implemented |
| HTTP response text | `http_response_text(response: HttpResponse) -> Result[Text, HttpError]` | Checks UTF-8, enforces `max_text_bytes`, and preserves non-2xx status as response data; invalid UTF-8 returns `R_HTTP_ENCODING` | Implemented in artifact format 45 |
| HTTP response JSON | `std:http.http_response_json(response: HttpResponse) -> Result[Json, StdError]` | Checks the response text ceiling and UTF-8, then parses JSON directly from the response bytes; preserves HTTP and JSON error codes and messages in `StdError` | Implemented in standard library; requires format 47 |
| UTC date formatting | `format_utc_date(value: Instant) -> Text` | Formats the instant's UTC calendar date as `YYYY-MM-DD`, without formatting a clock time | Implemented in standard library; requires format 48 |
| clock | `unix_time_ms() -> Int`, `time_today_local() -> Date` | Explicit clock grant; `unix_time_ms` is milliseconds since Unix epoch and local date follows the host process time zone | Implemented in artifact format 39 |
| sleep | `sleep_ms(ms: Int) -> Unit` | No grant; `ms` is 0 to 86400000 or `R_SLEEP_RANGE`; waits in slices of at most 10 ms and ends early when the task or run is stopped, a deadline passes or a polled signal arrives (each arrival ends one sleep on each thread, so every sleeping task wakes once; the signal stays pending for `process_signal_poll`); effect `clock.sleep`; not on a tape, and a replay returns at once; `R_HOST_UNSUPPORTED` in the browser | Implemented in artifact format 88 |
| local time resolution | `resolve_local(LocalDateTime, Text) -> Result[TemporalResolution, TimeError]`, `time_zone_data_version() -> Text` | Pure lookup using Guion's packaged IANA rules; returns every matching instant and makes no clock, file, or network call | Introduced in format 40; current format 42 uses opcode tags 161 and 162 to coexist with format 41 instructions; bundled timezone data is 2026c |
| structured work | `parallel_map(items: List[T], worker: fn(T)->U, limit: Int) -> Result[List[U], TaskError]` | Bounded workers, isolated VM state, ordered outputs, joined scope | Implemented in named-function form |

`HttpError` is an implemented structured error with stable code/message and a source span; inspect it with `http_error_code` and `http_error_message`. `std:http` exports `HttpResponse` and `StdError` through a small shared type module; `std:types` re-exports those same declarations for compatibility. Importing only `std:http` is enough to use the typed response and JSON helper. `HttpResponse` contains integer `status`, lowercase text `headers`, and a byte-preserving `body`. `http_response_text` returns the body as text after checking the text-size ceiling and UTF-8 encoding. `std:http.http_response_json` applies the same checks and parses directly from the response bytes, avoiding a temporary text copy while preserving the guest allocation charge. It maps HTTP decoding failures and JSON parse failures to `StdError` with their stable code and message. Both helpers treat status as data, so a non-2xx response can still be decoded. The legacy general HTTP API and both existing request signatures remain unchanged. `Bytes` is an immutable byte-preserving value introduced in artifact format 17. `len` accepts Bytes and returns the byte count. Foreign calls are recorded as opaque effects even when declarations include types.

CLI projects grant exact HTTP hostnames in `guion.toml` under `[network].hosts`. A one-run grant can be added with `guion run --allow-http-host api.example.test`; repeated options add multiple explicit hostnames. `guion inspect --json` reports whether the entry reaches HTTP and points to the manifest key and run option. Runtime URL hosts still require an explicit grant; no arbitrary host is granted automatically.

`Json`, `JsonError`, and `FileError` are implemented value types. `json_parse`, `read_text`, `write_text`, and `write_text_atomic` return typed Results for syntax/duplicate-key and filesystem access failures; `is_ok`, `unwrap`, and generic `error` inspect them. Missing files return `R_FILE_NOT_FOUND`; permission failures return `R_FILE_PERMISSION`; other read/write failures keep their operation code. `json_error_code/message/line/column` and `file_error_code/message/line/column` expose details. File error locations point to the source host call and survive `?` propagation. `json_get`, `json_index`, `json_has`, `json_len`, `json_as_text`, `json_as_int`, `json_as_bool`, and `json_is_null` access parsed values. Artifact format 20 adds typed JSON constructors and immutable `json_push`/`json_set` updates so programs can create and persist JSON state without a Python bridge. Format 21 adds atomic text replacement. Format 22 adds `args_from(start)` for subcommand-based CLI programs. It prevents readers from observing a partially written replacement but does not coordinate concurrent read-modify-write sequences; simultaneous writers remain last-complete-rename wins. A process crash can leave the sibling temporary file, and directory-entry crash durability is not promised. Missing-key, wrong-container, conversion, and resource-limit errors still fail the invocation.

## Embedder-provided functions

A program can call functions the embedding application provides (`extern host "namespace:function" fn ...`, artifact format 95; see `docs/host-functions.md`). The call is an effect, `EffectKind::HostCall`, with the effect string `host.call` and the target `namespace:function`. It is denied unless granted: `HostPolicy::with_host_function(name)` and `with_host_functions(names)` grant names, and the set is empty by default. `Instance::register_host_function(name, closure)` supplies a synchronous `FnMut(&[Value]) -> Result<Value, HostFunctionError> + Send + 'static` and returns an `Err` for a name that is not `namespace:function`; registering never grants. A later registration of a name replaces an earlier one.

For a call the native host checks, in order: a name that is not registered is `R_HOST_CALL_UNAVAILABLE`; a registered name that is not granted is `R_HOST_CALL_DENIED`, with a grant hint naming `[capabilities] host = ["namespace:function"]`; otherwise it runs the closure. A `HostFunctionError` is `R_HOST_CALL_FAILED` with the message `host function `ns:fn` failed: ` and the closure's text. A value that is not of the declared result type, or breaks a limit, is `R_CALL_TYPE` or the limit's code, naming the function. The effect report records `Started` and then `Returned` or `ReturnedError`, or `Interrupted`, for the target, as for a Python call. The arguments and the answer are the same `Value`s a program passes to an exported function; a host function cannot receive or return a task, an error value of `std:json`, `std:fs` or `std:http`, or a native resource, and the compiler refuses such a declaration (`E_EXTERN_HOST_TYPE`).

Workers of `parallel_map` and `try_parallel_map` reach the same closure, one at a time. A function that contains a host call runs on the interpreter, not as machine code, with the same results. With a tape, each host call is recorded (name, argument hash, result or error) and a replay answers it from the tape without calling the closure. `Instance::steps_used()` is the instruction count of the latest invocation, and equals the count the browser VM reports for the same program and answers. There is no asynchronous API. `guion run` and `guion test` register no host functions. The browser VM answers host calls through the pause and resume exports of browser ABI 1.1 (`docs/browser-wasm-abi/SPEC.md`).

## Temporal interpretation

`std:time.resolve_local(local, timezone)` uses Guion's packaged timezone rules to classify a valid local date and clock reading as `exact`, `gap`, or `fold`. The returned `TemporalResolution` preserves the original `LocalDateTime` fields and timezone name. `instants` contains one UTC candidate for an exact time, no candidates for a gap, and both ordered UTC candidates for a fold. The resolver never shifts a gap or chooses an occurrence in a fold; the calling program must apply and explain its own policy. The operation is pure: it does not read the current clock, filesystem, or network, so no capability grant is needed. Supported years are 1 through 2582. `TimeError.code` is stable and distinguishes invalid date/time fields (`E_DATE`, `E_TIME`), unknown timezone names (`E_TIMEZONE_UNKNOWN`), unavailable packaged rules (`E_TIMEZONE_DATA`), and rules too complex for the bounded resolver (`E_TIMEZONE_COMPLEX`). `time_zone_data_version()` reports the bundled IANA rule version, currently `2026c`; `guion --version` reports it too.

## File behavior

Paths are interpreted relative to a granted policy root. Absolute paths, parent components, non-UTF-8 names, and canonicalized symlink escapes are rejected. Read and write permissions are independent. Directories, metadata, deletion, and arbitrary file descriptors are not exposed in the first surface. The default CLI grants only the project root; `guion run --file-root DIRECTORY` adds a secondary root, with reads searching the project root first and writes directed to the last granted root. This protects against accidental path traversal; it is not a sandbox against malicious source or native code.

## HTTP behavior

Network access is denied unless the exact hostname is granted. CLI projects configure this in `guion.toml`:

```toml
[network]
hosts = ["feeds.example.org"]
timeout_ms = 15000
max_response_bytes = 16777216
max_request_bytes = 1048576
max_stream_bytes = 67108864
max_redirects = 5
```

The default is no hosts, a 15-second total request timeout, a 1 MiB request limit, a 16 MiB response limit, a 64 MiB limit on a response read as it arrives (`max_http_stream_bytes`), and five redirects. Only HTTP/HTTPS URLs without embedded credentials are accepted. `http_get` follows redirects only to granted hosts and returns non-2xx statuses as typed errors. `http_request` restricts redirects to the initial host, caps request and response bodies while streaming, and returns non-2xx status, headers, and UTF-8 response text in its JSON envelope. `http_request_bytes` returns the status, headers, and exact body bytes as a `HttpResponse`; use `http_response_text` for a text body or `std:http.http_response_json` for JSON without an intermediate text copy. The client sends no `Accept-Encoding`; a body the host compresses anyway with `Content-Encoding` `zstd`, `br`, `gzip`, `x-gzip` or `deflate` is decoded within the response limit, and stacked or other encodings are `R_HTTP_ENCODING`. Proxies are disabled so ambient proxy settings cannot route a request outside the declared host policy. HTTP requests share one total deadline across connection and response-body reads, and poll both invocation cancellation and `parallel_map` worker cancellation while active. A worker failure interrupts in-flight HTTP requests, stops new work, and joins the remaining workers before returning. Completed external effects are not rolled back. DNS rebinding and network egress confinement require operating-system controls outside the language runtime. `http_request_stream` returns before the body, which `http_stream_read` and `http_stream_line` then give as it arrives, each waiting at most `http_timeout` for the next bytes; a stream has no total deadline. Cancellation interrupts a waiting read.

## Structured concurrency behavior

`parallel_map` runs a named unary function in one worker-local VM per task. It shares immutable input values by copy. Results are returned in input order. The group does not return until workers stop. On failure it stops assigning pending items, sets a cancellation flag that the VM checks between instructions, joins workers, preserves completed output in input-index order, and returns a `TaskError` with the selected input index, original stable runtime code/message, and source trace. Work already completed and host side effects are not rolled back. Nested parallel groups consume the invoking group's budget and worker ceiling.

The current API rejects a zero or over-policy worker count. Worker count reports OS worker IDs observed, not guaranteed CPU speedup. A future async I/O API must have separate documented scheduling and cancellation semantics; this operation is not presented as a general async runtime.

`try_parallel_map` returns one result per item and takes `Workers(at_once=50, each_ms=5000, all_ms=30000)`: an item past `each_ms`, or running or unstarted when `all_ms` passes, is `R_DEADLINE`, and a blocking host call inside an item waits no longer than the time left. A `together:` block runs tasks that end with the block; tasks have exactly the parent's grants, share its budgets, and have their choices (`wait_within`, `first_ready`, `first_value`, `send`, `receive`) recorded so a replay repeats them.

## Durable storage and interoperability services

The `std:types` module exports `StdError`, `SqlValue`, `SqlRow`, `CalendarEvent`, and their typed constructors. `StdError` and `HttpResponse` come from a small shared type module that `std:http` also re-exports. The `std:sqlite`, `std:toml`, `std:crypto`, `std:text`, and `std:calendar` modules expose the service operations below. Native resources are invocation-owned, opaque, non-serializable, and cannot cross `parallel_map` worker boundaries. The runtime closes outstanding handles at invocation completion, rolls back open SQLite transactions, and rejects stale or foreign handles with typed errors.

The public signatures are:

```text
text_casefold(Text) -> Text
text_collapse_whitespace(Text) -> Text
text_normalize(Text, Text) -> Result[Text, StdError]
text_lower(Text) -> Text
text_upper(Text) -> Text
int_to_text_radix(Int, Int) -> Text
text_parse_int_radix(Text, Int) -> Result[Int, FileError]
fs_set_mode(Text, Int) -> Result[Unit, FileError]
fs_mode(Text) -> Result[Int, FileError]
fs_disk_usage(Text) -> Result[Int, FileError]
fs_free_space(Text) -> Result[Int, FileError]
fs_is_link(Text) -> Result[Bool, FileError]
fs_make_link(Text, Text) -> Result[Unit, FileError]
fs_open_writer(Text) -> Result[FileWriter, FileError]
fs_write(FileWriter, Text) -> Result[Unit, FileError]
fs_close_writer(FileWriter) -> Result[Unit, FileError]
tcp_peer(TcpConn) -> Result[PeerAddress, StdError]
process_stop_requested() -> Bool
crypto_hmac_sha256(Bytes, Bytes) -> Bytes
crypto_verify_hmac_sha256(Bytes, Bytes, Bytes) -> Bool
sqlite_open(Text) -> Result[Db, StdError]
sqlite_begin(Db) -> Result[Transaction, StdError]
sqlite_begin_read(Db) -> Result[Transaction, StdError]
sqlite_execute(Transaction, Text, List[SqlValue]) -> Result[Int, StdError]
sqlite_query(Transaction, Text, List[SqlValue]) -> Result[List[SqlRow], StdError]
sqlite_commit(Transaction) -> Result[Unit, StdError]
sqlite_rollback(Transaction) -> Result[Unit, StdError]
sqlite_close(Db) -> Result[Unit, StdError]
toml_parse(Text) -> Result[TomlDocument, StdError]
toml_has(TomlDocument, List[Text]) -> Bool
toml_get_text/int/bool(TomlDocument, List[Text]) -> Result[Text/Int/Bool, StdError]
toml_put_text/int/bool(TomlDocument, List[Text], Text/Int/Bool) -> Result[Unit, StdError]
toml_get_text_list(TomlDocument, List[Text]) -> Result[List[Text], StdError]
toml_keys(TomlDocument, List[Text]) -> Result[List[Text], StdError]
toml_render(TomlDocument) -> Text
toml_parse_version(Text, Text) -> Result[TomlDocument, StdError]
toml_version(TomlDocument) -> Text
toml_kind/len(TomlDocument, List[Text]) -> Result[Text/Int, StdError]
toml_get_float/datetime/instant(TomlDocument, List[Text]) -> Result[Float64/Text/Instant, StdError]
toml_get(TomlDocument, List[Text]) -> Result[TomlValue, StdError]
toml_get_array_of_tables(TomlDocument, List[Text]) -> Result[List[TomlValue], StdError]
toml_get_json/get_tagged_json(TomlDocument, List[Text]) -> Result[Json, StdError]
toml_to_json/to_tagged_json(TomlDocument) -> Result[Json, StdError]
toml_from_json/from_tagged_json(Json) -> Result[TomlDocument, StdError]
toml_put_json/put_json_inline/put_tagged_json/put_tagged_json_inline(TomlDocument, List[Text], Json) -> Result[Unit, StdError]
toml_put_float/put_datetime(TomlDocument, List[Text], Float64/Text) -> Result[Unit, StdError]
toml_remove(TomlDocument, List[Text]) -> Result[Bool, StdError]
calendar_parse(Text) -> Result[List[CalendarEvent], StdError]
```

SQLite paths must be relative to an explicitly granted file root; absolute paths and parent-directory traversal are rejected. For an installed app, `GUION_FILE_ROOT` selects an additional caller-owned data directory, and the SQLite path can be a filename such as `field.sqlite3`. SQLite opens only read-write databases, loads no extensions, and rejects `ATTACH`, `DETACH`, `VACUUM`, `PRAGMA`, and extension-loading SQL. `sqlite_begin` opens one `BEGIN IMMEDIATE` transaction per database and `sqlite_begin_read` opens one `BEGIN DEFERRED` read transaction; nested transactions of either kind are rejected with `E_SQLITE_NESTED_TRANSACTION`. Query parameters are bound values, result rows and bytes are bounded, and each operation uses a finite busy deadline and cancellation/progress checks. Dropping or closing a database with an open transaction rolls it back. The standard module provides `sqlite_open`, `sqlite_begin`, `sqlite_begin_read`, `sqlite_execute`, `sqlite_query`, `sqlite_commit`, `sqlite_rollback`, and `sqlite_close`.

### SQLite locking and the busy deadline

The runtime waits for a SQLite lock for a busy deadline of 2000 ms (`SQLITE_BUSY_DEADLINE_MS` in `crates/runtime`). The deadline applies per attempt: each `sqlite_begin`, `sqlite_execute`, `sqlite_query`, `sqlite_commit` waits up to that long on its own, and when a single attempt has waited that long it fails (`sqlite_begin` with `E_SQLITE_BEGIN`). A program cannot lengthen or shorten it: `PRAGMA` is rejected with `E_SQLITE_POLICY`, so `PRAGMA busy_timeout` and `PRAGMA journal_mode` are not available.

Writes serialize. `sqlite_begin` takes the database's write lock at once (`BEGIN IMMEDIATE`), so only one write transaction per database file is open at a time, across every worker and process. Another `sqlite_begin` waits for it and fails with `E_SQLITE_BEGIN` after 2000 ms if the holder has not committed or rolled back by then. Writers of one process begin in the order they asked, so none is passed over while others commit and begin again. Measured with the probe `std:sqlite` programs on one machine: a reader that used `sqlite_begin` while a writer held its transaction for about 2.1 s waited 1.7 s for the commit, and with a holder that kept the lock for longer than the deadline every attempt failed after about 2.1 s.

Readers should use `sqlite_begin_read`. It opens `BEGIN DEFERRED`, which takes no write lock, so a reader does not queue behind writers and does not fail with `E_SQLITE_BEGIN` while a writer holds its transaction. A write statement (`INSERT`, `UPDATE`, `DELETE`, DDL) or a transaction-control statement (`BEGIN`, `COMMIT`, `ROLLBACK`, `SAVEPOINT`, `RELEASE`) inside a read transaction returns `E_SQLITE_READ_ONLY`; nothing is changed and the transaction stays usable until `sqlite_commit` or `sqlite_rollback`. A read transaction sees the data committed when its first statement ran. While a read transaction holds its shared lock, a writer's commit waits for it, up to the same deadline, so end read transactions promptly. Leaving one open at worker exit or at the end of the program rolls it back and releases the lock.


HMAC operations consume exact `Bytes` without text conversion. `crypto_hmac_sha256(key, body)` returns a 32-byte digest; `crypto_verify_hmac_sha256(key, body, expected)` returns false for any digest whose length is not 32 and uses the crypto library's verification routine for a candidate digest. Secret material is not included in service errors. Unicode operations use ICU4X full locale-independent case folding and its Unicode `White_Space` property; whitespace collapse trims the ends and replaces each internal run with one ASCII space. Neither operation normalizes text. `text_normalize(text, form)` accepts only `NFC`, `NFD`, `NFKC`, and `NFKD`. The shipped Unicode data version is 18.0.0. Python comparisons record `unicodedata.unidata_version`; differences caused by Unicode data releases are reported separately from case-folding algorithm mismatches.

TOML parsing preserves the original source bytes for an unedited document. Typed `toml_get_*` and `toml_put_*` operations reject missing paths, invalid keys, and mismatched scalar types. Edits are reparsed and checked before publication; targeted scalar replacements preserve surrounding source formatting. Unknown TOML values remain intact. `toml_render` returns the original bytes for a no-op and the validated edited document otherwise.

`calendar_parse` returns each `VEVENT` with UID, summary, status, recurrence rule, and either explicit all-day dates or timed `TemporalResolution` values. Timed endpoints preserve their original local values and timezone, and classify gaps and folds without selecting an instant. Embedded `VTIMEZONE` rules take precedence over a same-named IANA zone; floating times and unknown zones are errors. Event RRULE text is retained without expanding events, in a canonical order (FREQ, then INTERVAL and WKST when not the default, the BY parts, then UNTIL or COUNT).

Both `calendar_parse` and `resolve_local` run on Guion's own code, with nothing read from the system at run time. `resolve_local` uses `guion-tz` (`crates/tz`): the IANA time zone database 2026c (`time_zone_data_version()`), compiled into the runtime, exact for the years 1 to 2582. It accepts every zone and link name of the database's default build (the main data with `backward` and `factory`, as `zic` builds it; `backzone` is not included). That includes 106 names the previous library listed but could not load (`E_TIMEZONE_DATA`), such as `Etc/GMT`, `Canada/Eastern` and `EST5EDT`. `calendar_parse` uses `guion-ical` (`crates/ical`), an RFC 5545 reader. It reads content lines, `VCALENDAR`, `VEVENT` and `VTIMEZONE` with `STANDARD` and `DAYLIGHT` observances (`DTSTART`, `TZOFFSETFROM`, `TZOFFSETTO`, `RDATE`, and `RRULE` with `FREQ=YEARLY` or `MONTHLY`, `BYMONTH`, `BYDAY` with ordinals, `BYMONTHDAY`, `BYYEARDAY`, `BYSETPOS`, `UNTIL` and `COUNT`). A `TZID` is looked up in the calendar's own `VTIMEZONE`s first, then among the IANA names, then with the prefixes `/freeassociation.sourceforge.net/` (and `.../Tzfile/`) and `/citadel.org/<version>/` removed. An all-day `DATE` must name a day its month has (RFC 5545 section 3.3.4). The limits are 16 MiB of input and 100,000 events, and a calendar's own zones may be expanded over at most 2,000,000 years and months in all. Past any of them, the error is `E_ICAL_LIMIT`.
