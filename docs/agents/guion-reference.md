# Guion reference for agents

Generated from the current Guion language contract, builtin signature catalog, standard library, host API, diagnostics, and runnable examples. Use this file as a compact entry point; the linked contracts remain authoritative.

## Syntax summary

## Source and declarations

- Source is UTF-8. Newlines separate statements. Four spaces define one indentation level; tabs and mixed indentation are errors. `#` begins a line comment.
- Inside `(`, `[` and `{` a line break is only space: the lines that follow may be indented any way and may hold comments or nothing, and no block starts there. A comma may follow the last item of a list or map literal, a call, a parameter list or a type list. A bracket that is never closed, or that is still open where a line begins a new statement, is `E_BRACKET_UNCLOSED`, and one closed by the wrong bracket is `E_BRACKET_MISMATCH`; both are reported at the bracket that opens.
- A source file is a module. It contains one or more `fn name(parameter: Type, ...) -> Type:` declarations and may declare records with `record Name:` followed by indented `field: Type` declarations. `import "relative-path.gu"` loads another source file; `pub import "relative-path.gu"` also re-exports that module's public declarations to downstream importers. The imported module's `pub fn` and `pub record` declarations become available by their declared names. Private declarations remain local to their module. Imports are resolved from the importing file and must stay inside the project root. The graph is limited to 512 files, 128 import levels, 8 MiB per source file, and 64 MiB total source text. Duplicate declaration names and cycles are errors. Types in this executable subset are `Int`, `Float64`, `Bool`, `Text`, `Bytes`, `Unit`, `Json`, `JsonError`, `FileError`, `HttpError`, `TaskError`, `List[T]`, `Map[Text, T]`, `Option[T]`, `Result[T, E]`, `Array[e]` (artifact format 62; see Runtime rules), and declared record names.
- `let NAME = value` or `let NAME: Type = value` at the top level declares a constant, and `pub let` exports it, as functions are exported and imported. The value is a literal, or an operation, list, map, record or variant made of literals and earlier constants, with no function calls (`E_CONST_VALUE`, `E_CONST_ORDER`). It is worked out when the program is built: a failure in it is an error of the build, and every use shares the one value. A constant is not assigned, and `var` at the top level is `E_VAR_TOP_LEVEL`. See `docs/reference.md`.
- A parameter of a top-level `fn` may have a default, `name: Type = value`, with the value rule of constants; parameters with defaults come last (`E_DEFAULT_ARGUMENT`, `E_DEFAULT_ORDER`). A call by name may give arguments positionally and then as `name=value` in any order, evaluated in the order written (`E_CALL_KEYWORD`, `E_CALL_ARITY`). A function value keeps its full type: no names, no defaults.
- The entry point is `fn main() -> Int:` or `fn main() -> Unit:` in the project entry module. Calls resolve statically to local declarations, explicitly imported public declarations, or host functions such as `print(value)`. A single source file can be compiled without a project only when it has no imports.
- `extern host "namespace:function" fn alias(parameter: Type, ...) -> Type` (artifact format 95) declares a function the application embedding Guion provides. The target is a quoted `namespace:function`; each part matches `[a-z][a-z0-9_]*` and the namespace may join such parts with `.`. The signature may use `Int`, `Float64`, `Bool`, `Text`, `Bytes`, `Unit`, `List`, `Map`, records, `Option`, `Result` and `Json`; any other type (a task, `JsonError`, `FileError`, `HttpError`, `TaskError`, a native resource, a function value, an array, a `Map` with `Int` keys) is `E_EXTERN_HOST_TYPE`. A call passes every declared argument positionally; a keyword argument is `E_EXTERN_HOST_KEYWORD`, and arity and argument types are checked as for any call. A malformed target is `E_EXTERN_TARGET`, a language other than `python` or `host` is `E_EXTERN_LANGUAGE`, and `pub extern` is `E_EXTERN_PUBLIC`. The call compiles to `HostCall`, which counts as an outside effect wherever the compiler or runtime asks whether a function is pure (for example a sort key function). A native embedder registers a closure for each name on the runtime instance and grants the names in its `HostPolicy`; a call to a name that is not registered is `R_HOST_CALL_UNAVAILABLE`, and to a registered name that is not granted `R_HOST_CALL_DENIED`. A closure's error is `R_HOST_CALL_FAILED`, and a value of the wrong type is `R_CALL_TYPE`. The browser VM pauses at a call to a name the page listed in `capabilities` (ABI 1.1) and resumes with the page's answer; a pending call from inside a callback is `R_HOST_CALL_NESTED`. `guion run` and `guion test` provide no host functions. [host-functions.md](../docs/host-functions.md) describes how an embedder grants and answers them.
- Data labels (artifact format 106): `label NAME` on a top-level line of its own declares a data label, and a record field written `field: Type labelled NAME` (or `labelled NAME, OTHER`) carries labels. Both words are contextual, like `priv`: `label` and `labelled` remain ordinary names for variables, parameters, functions and fields. A `labelled` name must be a label the module declares or imports; every label a module declares is exported to its direct importers, and `pub import` re-exports them. An unknown name is `E_LABEL_UNKNOWN`, and a label declared twice in one module, or repeated on one field, is `E_LABEL_DUPLICATE`. Labels are written into the artifact's record definitions for `guion inspect --flows` and `guion terms check`. They have no effect on a run unless it is given terms: `guion run --terms terms.toml FILE` (or `guion test --terms`) stops the program with `R_LABEL_DENIED` before labelled data reaches an effect the terms do not permit, and the program cannot catch it (see [docs/terms.md](../docs/terms.md)), and the frozen self-hosted compiler does not read them.
- Function parameters and results are annotated. Local types are inferred unless an optional local annotation is supplied, as in `let pending: List[Int] = []`. `let` creates an immutable local; `var` creates a mutable local; `set name = expression` changes only a mutable local. An annotation supplies context for empty collection literals and must exactly match the initializer type.
- Checked templates (a `guion` command line pre-pass; no artifact or runtime change): a `NAME.gut` file below the project entry's directory compiles to `NAME.gut.gu`, a module whose `render_NAME(parameters) -> Rendered` builds markup only from escaped parts, with the context of every `{{ }}` checked (`TEMPLATE_*` errors carry a file, line and column) and no way to switch escaping off. Templates have `{% params %}`, `{% import %}`, `{% for %}`, `{% if %}`, inheritance (`{% extends "base.gut" %}` with `{% block name %}...{% end %}` overrides), typed macros (`{% macro name(a: Text) %}`, called with `{{ embed name(...) }}`), the fixed filters `upper`, `lower`, `trim`, `truncate(n)`, `default("text")`, `join(", ")`, `int` and `float(places)` applied before escaping, and whitespace control (`{%-`, `-%}`, `{{-`, `-}}`). See `docs/templates.md`.

## Statements and expressions

Statements: `let`, `var`, `set`, `return`, `if`/`else`, `while`, `for name in list`, exhaustive `match` statements for `Option`, `Result` and enums, and a call expression as a statement, which may end in `?` (`save(row)?` returns the failure and drops the value). A `match` arm may nest patterns inside `Some`, `Ok` and `Err` (no new artifact format: the compiler lowers them to single-level matches): `Ok(Some(x))`, `Ok(None)`, `Err(e)`, `Some(Red)` with an enum variant. A bare name inside a pattern binds the value (`_` binds nothing) unless it is a declared enum variant, which it then means (`Some(Red)` matches `Red`; before 0.8.0 it bound a local named `Red`). An enum variant pattern on a value of another type, such as `Err(Red)` where the `Err` holds `Text`, is `E_MATCH_TYPE`. Every value must match exactly one arm: a combination no arm covers is `E_MATCH_NONEXHAUSTIVE` (`E_MATCH_MISSING_VARIANT` for an enum) naming it, such as `Ok(None)`, and two arms that match the same value, including a name beside a variant at the same place, are `E_MATCH_DUPLICATE`. Enum variant values are scalars or lists, so they take names only. An arm may also be an `Int` (any base, `_` separators, `-` for a negative), `Text` or `Bool` literal, at the top or inside `Some`, `Ok` and `Err`, with `_` or a name as the catch-all: the compiler lowers the arms to an `if` / `else` chain of `==` (no new artifact format). `Int` and `Text` matches need the `_` arm (`E_MATCH_NONEXHAUSTIVE` names it); `Bool` with `true` and `false` is complete; a repeated literal or an arm after the catch-all is `E_MATCH_DUPLICATE`; a literal of the wrong type is `E_MATCH_TYPE`. `if` and `while` conditions must be `Bool`. `break` leaves the innermost enclosing `while` or `for` loop, and `continue` skips the rest of the loop body (in a `for`, it advances to the next item; in a `while`, it re-tests the condition). Each is a statement on its own line, valid only inside a loop body, including inside `if` and `match` arms nested in that loop; in a function with its own loops (such as a `parallel_map` worker) it binds to that function's loop. Outside any loop, `break` and `continue` are rejected with `E_NO_LOOP` ("`break` outside a loop" / "`continue` outside a loop"). `break` and `continue` are reserved words at the start of a statement. `pass` on a line of its own is a statement that does nothing, so a `match` arm (or any block) can be empty on purpose: `None:` then an indented `pass`. A block with no statement is `E_BLOCK_EMPTY`, and its message names `pass`. `pass` is recognised only as the whole line, so it stays usable as a name. Resource handles such as a `FileReader` are not tied to a loop: leaving a loop early does not close one, and the runtime closes any handle still open at the end of the invocation. A function body is indented under its declaration. `else` aligns with `if`.

Everyday forms: see `docs/reference.md`.

- Expressions: arbitrary-precision integer literals (decimal, or `0x`/`0X` hexadecimal, `0o`/`0O` octal and `0b`/`0B` binary, with `_` allowed between any two digits as in `1_000_000` and `0xFF_FF`; a misplaced `_`, a prefix with no digits or a digit outside the base is `E_NUMBER_LITERAL` at that character; a negative value is the unary `-`; `007` is 7), finite `Float64` literals with a decimal point or exponent (digits may be separated with `_` too), booleans (`true`, `false`), double-quoted UTF-8 text with `\u{H...}` Unicode scalar escapes (one to six hexadecimal digits; surrogate values and values above U+10FFFF are invalid), local/function names, calls, record construction/access, list literals, map literals with unique text keys, list/map/text/bytes indexing, parentheses, unary `-` and `not`, and binary `*`, `/`, `//`, `%`, `+`, `-`, comparisons `== != < <= > >=`, and short-circuit `and` / `or`. `Float64` is IEEE 754 binary64; its arithmetic and comparisons require two `Float64` values, reject non-finite literals/results, and never convert `Int` implicitly. `sqrt(Float64)` returns the non-negative square root; a negative input raises `R_MATH_DOMAIN`. Float division by zero raises `R_DIV_ZERO`. Integer `/` truncates toward zero; `//` rounds down; `%` follows the divisor's sign, so `a == (a // b) * b + (a % b)`. All three integer division operators raise `R_DIV_ZERO` on a zero divisor. Map literals infer one homogeneous value type; an empty map needs a `Map[Text, T]` annotation or other expected type, and keys must be text literals. Empty list literals likewise need an expected `List[T]` type. `list_push(List[T], T)` appends and `list_set(List[T], Int, T)` replaces an existing zero-based index; both return immutable copies, and the compiler may use copy-on-write for updates assigned back to the same mutable local while preserving aliases; out-of-range replacement raises `R_LIST_INDEX`. `Map[Text, T]` is immutable, `map_set` returns an updated copy, `map_has` tests membership, keys iterate and display in Unicode scalar lexicographic order, lookup of an absent key raises `R_MAP_KEY_MISSING`, and `len` supports lists, maps, Bytes (byte count), and Text (Unicode scalar count). Text indexing is zero-based by Unicode scalar and out-of-range access is a runtime error. `Bytes` indexing (artifact format 89) `data[i]` gives the byte at zero-based `i` as an `Int` from 0 to 255; an index outside `0` to `len(data) - 1` raises `R_INDEX_BOUNDS` and a negative one `R_INDEX_INVALID`. `text_slice(text, start, end)` returns a copied half-open range by Unicode scalar index, with a non-negative start, an exclusive end, and `0 <= start <= end <= len(text)`; an invalid range raises `R_INDEX_BOUNDS`. Types include `List[T]`, `Map[Text, T]`, `Option[T]`, and `Result[T, E]`; `Some(value)`, `None`, `Ok(value)` and `Err(error)` build a value wherever its type is known from where it goes: a return, an annotated `let`, a `set`, an argument, a record field, a list or map element, or another constructor (`return Ok(None)` in a function returning `Result[Option[T], E]`, `Some(Ok(x))`). `Some(x)` with nothing else to go on takes the type of `x`; where the type cannot be known (`let v = None`) or another type is expected, it is `E_OPTION_CONSTRUCTOR_CONTEXT` or `E_RESULT_CONSTRUCTOR_CONTEXT`, and the fix is to write the type: `let v: Option[Int] = None`. Precedence from low to high: `or`, `and`, comparisons, `+ -`, `* / // %`, unary, calls/indexing/field access/atoms. `+` accepts two Ints, two Float64 values, two Text values, or two lists of one type.

## Runtime rules

### Typed map-record access and updates

`map_record_get(map, key, "field")` reads a statically checked field from a `Map[Text, Record]`; `map_record_set(map, key, "field", value)` returns an updated map after replacing that field. For a nested `Map[Text, Map[Text, Record]]`, pass both keys before the field name: `map_record_get(map, outer_key, inner_key, "field")` and `map_record_set(map, outer_key, inner_key, "field", value)`. The field name must be a text literal, and the compiler checks the map's record type, field existence, and value type. Missing keys fail with `R_MAP_KEY`. These expressions preserve map and record value semantics: assigning an update back to the same mutable local may reuse uniquely owned storage; any shared outer map, nested map, or record fields are copied as needed so aliases keep their previous values.

- `Int` is arbitrary precision subject to the configured digit ceiling. Integer `/` truncates toward zero, `//` rounds down, and `%` follows the divisor sign so `a == (a // b) * b + (a % b)`; all report `R_DIV_ZERO` for a zero divisor. `Float64` stores finite IEEE 754 binary64 values. Operations that overflow to infinity or NaN fail with `R_FLOAT_NONFINITE`; division by either signed zero fails with `R_DIV_ZERO`; `sqrt` of a negative value fails with `R_MATH_DOMAIN`. Python interop transports Float64 through round-trippable decimal strings and rejects non-finite values. Lists are homogeneous, immutable value sequences; indexing is zero-based and out-of-range access is a runtime error. `list_push` and `list_set` return immutable lists, and `list_set` requires an existing index. When `set name = list_push(name, value)` or `set name = list_set(name, index, value)` updates a mutable local, the compiler may reuse uniquely owned storage and copies if any alias exists; this is unobservable and preserves immutable value behavior. Maps are immutable `Map[Text, T]` values with unique literal keys, homogeneous values, deterministic key iteration, immutable `map_set` updates, membership checks via `map_has`, and traced errors for missing keys. Map values may be passed between functions, serialized in versioned artifacts, and crossed through the Python bridge as string-keyed dictionaries when `T` is bridge-supported. Empty lists and maps use their expected type from annotations, function results or parameters, enclosing collections, and typed operations; uncontextualized empty literals produce a diagnostic. `Json` is a bounded JSON tree; object keys are text, duplicate keys are rejected, and object encoding sorts keys. JSON values require explicit accessors and do not silently coerce to source types. Records are immutable ordered named fields, constructed positionally (for example, `Point(3, 4)`) and accessed by field name (`point.x`). Construction requires every field with its exact declared type; record and field names are unique; equality is structural for the same record type. Unknown fields/types and malformed schemas are rejected. Records serialize in compiled artifacts, but are not supported through the Python bridge yet. First-class functions remain for subsequent implementation steps. `Option[T]` supports `Some(value)` and `None` inside functions declared to return `Option[T]`; `is_some(option)` tests presence and `unwrap(option)` returns the value or raises `R_OPTION_UNWRAP`. `Result[T, E]` is available for file operations, JSON parsing, and `parallel_map`; inspect results with `is_ok`, `unwrap`, and `error`. `Ok`, `Err`, postfix `?`, and exhaustive `match` statements are available for `Result[T, E]`.
- Integers compare by mathematical value. Text is Unicode scalar sequence data; `+` concatenates text. Equality requires equal runtime types. `< <= > >=` order two `Int`, two `Float64`, two `Text` or two `Bool` values (artifact format 108); `false` is less than `true`, so `false < true` is `true`, and a mixed pair such as `true < 1` is `E_TYPE_OPERATOR`.
- Locals are frame-owned values. `let` cannot be assigned; `var` can. Each invocation owns its locals. Calls have a bounded stack depth, instructions consume a configurable budget, and output is captured per instance. A shared cumulative estimated guest-data allocation budget covers input values, collection and record construction, text/byte/JSON values, host results, and output rendering across nested calls and parallel workers; exhaustion reports `R_ALLOCATION_LIMIT`. The default is 256 MiB. Under the `guion` command line the limit bounds memory the program holds rather than memory ever allocated, and there is no instruction limit unless `[runtime] instruction_limit` sets one (see `host-api.md`). Interpreter/JIT frames, operand stacks, and scalar arithmetic temporaries are excluded so changing execution backend does not change this limit. Integer growth is bounded separately by `max_integer_digits`. This is language-level estimate accounting, not an exact process-memory ceiling; limits for output, file bytes, text size, collection size, integer digits, and source/artifact size are separate.
- `print(value)` writes its display form plus one newline to the instance output buffer; under plain `guion run` (and `HostPolicy::with_streaming_output(true)`) it is instead written to stdout and flushed at once (native code batches its prints in 2 ms steps, at loop back-edges once a held line is 2 ms old and at function end; a fallback to the VM never repeats a line), still counted against `output_limit_bytes`, and a closed pipe is `R_OUTPUT_CLOSED`. `guion run --json` keeps buffering. `args()` returns all CLI arguments as `List[Text]`; `args_from(start)` returns the suffix beginning at a zero-based index and reports `R_ARGUMENT_INDEX` for a negative or past-end index. `env(name) -> Option[Text]` reads one environment variable only when its exact name is granted in `[environment].variables` in `guion.toml` (or by an embedding `HostPolicy`); an ungranted name raises `R_ENV_DENIED`, and an unset granted name returns `None`. `read_text(path) -> Result[Text, FileError]`, `write_text(path, content) -> Result[Unit, FileError]`, `read_bytes(path) -> Result[Bytes, FileError]`, and `write_bytes(path, content) -> Result[Unit, FileError]` are host operations; runtime embedders grant a project root and read/write rights in `HostPolicy`. The CLI grants the source or artifact directory; `guion run --file-root DIRECTORY` adds a further root. Reads search roots in grant order; writes use the last granted root. Relative paths only are accepted, parent traversal is rejected, and canonicalized symlink targets must remain under one granted root. Access/path/filesystem failures return `FileError`; configured size-limit failures remain runtime errors. This is a path policy, not an OS security sandbox. Bytes preserve arbitrary byte sequences and are limited by `max_file_bytes`.
- `http_get(url) -> Result[Text, HttpError]` performs a bounded GET for HTTP or HTTPS text. Network is denied by default. Embedders explicitly grant exact hostnames through `HostPolicy`; CLI projects list them under `[network].hosts` in `guion.toml`. A redirect is followed only when its destination hostname is also granted. The client sends no `Accept-Encoding`; a response sent with `Content-Encoding` `zstd`, `br`, `gzip`, `x-gzip` or `deflate` is decoded within the byte ceiling, and stacked or other encodings are `R_HTTP_ENCODING`. Timeouts, response byte ceilings, and redirect counts are configurable; non-2xx statuses and transport/encoding failures return `HttpError`, inspectable through `http_error_code` and `http_error_message`. Host allowlists do not prevent DNS rebinding or provide OS-level egress confinement.
- `http_request(method, url, headers, body) -> Result[Json, HttpError]` supports GET, POST, PUT, PATCH, DELETE, HEAD, and OPTIONS with `Map[Text]` headers and a UTF-8 text body. Its JSON envelope contains integer `status`, text `body`, and lowercase response headers. `http_request_bytes(method, url, headers, body, timeout_ms) -> Result[HttpResponse, HttpError]` preserves arbitrary request and response bytes; `HttpResponse` has `status: Int`, `headers: Map[Text, Text]`, and `body: Bytes`. Importing `std:http` provides the response type and typed JSON helper; `std:types` re-exports the same type for compatibility. Non-2xx responses remain values. `http_response_text(response) -> Result[Text, HttpError]` checks the body's UTF-8 encoding and text-size limit; `std:http.http_response_json(response) -> Result[Json, StdError]` performs the same checks and parses JSON directly from the response bytes, without an intermediate `Text` allocation. It preserves the stable HTTP and JSON error codes and messages. A shared host client enforces one monotonic deadline through connection and body reads, bounds response accumulation, refuses cross-origin redirects, and interrupts in-flight reads on cancellation. Runtime URL hosts require exact grants in `[network].hosts` or `guion run --allow-http-host HOST`; network remains denied by default.
- `unix_time_ms() -> Int` returns wall-clock milliseconds since the Unix epoch, and `today_local() -> Date` returns the current date in the host process time zone. `format_utc_date(instant) -> Text` formats an `Instant` as its `YYYY-MM-DD` UTC calendar date without formatting the time of day. Clock access is denied unless `[clock].enabled = true` or the caller uses `guion run --allow-clock` / an embedding `HostPolicy` grant. The host supplies local-time and daylight-saving rules; tests and embedders can pin the clock through `HostPolicy::with_clock_unix_time_ms`.
- `sleep_ms(ms: Int) -> Unit` (artifact format 88) blocks the calling thread for at least `ms` milliseconds; `ms` outside 0 to 86400000 (one day) is the runtime fault `R_SLEEP_RANGE`. It needs no grant and is reported as the effect `clock.sleep`. It waits in slices of at most 10 ms, so a task that reaches its `wait_within` deadline or is stopped, and Ctrl-C, end it promptly; in a program that polls for signals with `process_signal_poll`, a signal that arrives ends one sleep early on each thread, so `main` and every sleeping task wake once for it (later sleeps on the same thread run their full time), and stays pending for the next poll. A tape does not record it, and a replay returns at once. In the browser it is `R_HOST_UNSUPPORTED`. A function that calls it runs in the VM, not as machine code.
- `text_lower(value: Text) -> Text` and `text_upper(value: Text) -> Text` in `std:text` (artifact format 90) change case with the Unicode default case mapping, for display: `Straße` uppercases to `STRASSE`, a capital sigma ending a word lowercases to the final form `ς`, and `İ` lowercases to `i` followed by a combining dot, so the result can be longer than the input (a result over the text limit is `R_TEXT_LIMIT`). To compare text without regard to case, use `text_casefold`. They need no grant and run in the browser VM.
- `bytes_find(data: Bytes, needle: Bytes, start: Int) -> Int`, `bytes_find_last(data: Bytes, needle: Bytes, end: Int) -> Int`, `bytes_find_any(data: Bytes, set: Bytes, start: Int) -> Int` and `bytes_count(data: Bytes, needle: Bytes) -> Int` (built-ins, artifact format 109) search a `Bytes` value by byte offset, natively, at one instruction each. A miss is `-1`. `bytes_find` is the first match at or after `start`; `bytes_find_last` is the last match that ends at or before `end`; `bytes_find_any` is the first byte at or after `start` that is any byte of `set` (an empty set never matches); `bytes_count` counts non-overlapping matches from the left. `start` and `end` run from 0 to `len(data)` inclusive, as `text_find`'s `start` does: past the end is `R_INDEX_BOUNDS`, negative is `R_INDEX_INVALID`, checked before the needle. An empty needle matches at `start` (at `end` for `bytes_find_last`) and `bytes_count` returns `len(data) + 1` for it. `std:bytes` adds `bytes_contains`, `bytes_index_of` (`Option[Int]`), `bytes_starts_with`, `bytes_ends_with`, `bytes_split` and `bytes_replace`, which behave as the `std:text` functions of the same names do, counting bytes. They need no grant and run in the browser VM.
- `text_starts_with(value: Text, prefix: Text) -> Bool` and `text_ends_with(value: Text, suffix: Text) -> Bool` in `std:text` test whether a `Text` begins or ends with another, comparing Unicode scalar values as `len` and `text_slice` count them. An empty prefix or suffix is `true`, and one longer than the value is `false`, never an error: `text_starts_with("/Users/x/target/a", "/Users/x/target/")` is `true`, `text_starts_with("/", "/Users/x/target/")` is `false` and `text_ends_with("a.tar.gz", ".gz")` is `true`. They are written in Guion in `std:text`, need no grant and no artifact format change, and run in the browser VM.
- The list toolkit (artifact format 92): `list_slice(xs, start, end)` (as `text_slice`), `list_concat(a, b)`, `a + b`, `list_reverse`, `list_contains`, `list_index_of` (`Option[Int]`) and `list_count` (the equality of `==`; `E_FN_COMPARE` for function values), `list_range(start, end)` and `list_range_step(start, end, step)` (the numbers `for i in range(...)` visits; step 0 is `R_RANGE_STEP`), `list_sum` (`Int` exact, `Float64` left to right), `list_min` and `list_max` (`Option`; first of equal `Float64` wins), `list_argsort` (`sort`'s order, as indices) and `list_take` (a gather; `R_LIST_INDEX`). Results are new lists. Details: `docs/reference.md`.
- Collections (artifact format 117): `list_insert`, `list_remove`, `map_remove`, `map_keys`, `map_values`; `set` on indexes and paths (`set xs[i] = v` needs the index, `set m[k] = v` inserts or replaces, an index is evaluated once); slices `xs[a:b]` of `List`, `Text` and `Bytes` with the bounds of `list_slice`; `in` and `not in` at the precedence of the comparisons; `Set[Int]` and `Set[Text]` in ascending key order; tuples of two or more values, `let a, b = t`, `for a, b in ...`, `for k, v in m`, `for i, x in enumerate(xs)` and tuple patterns in `match`. Details: `docs/reference.md`.
- `json_keys(value: Json) -> Result[List[Text], JsonError]` in `std:json` (artifact format 90) lists an object's top-level keys in the order `json_stringify` writes them, which is ascending byte order of the key text; a value that is not an object is `Err` with code `R_JSON_TYPE`. It needs no grant and runs in the browser VM.
- `json_keys_in_order(source: Text) -> Result[List[Text], JsonError]` in `std:json` (artifact format 93) lists the top-level keys of the JSON object a text writes in the order the text writes them (a `Json` value keeps its keys sorted, so the order is read from the text). The text is decoded as `json_parse` decodes it, with the same errors and limits; text that is not an object is `Err` with code `R_JSON_TYPE`. It needs no grant and runs in the browser VM.
- `json_stringify_ascii(value)` (`std:json`) is `json_stringify` with every character outside ASCII written as `\uXXXX` (a pair above U+FFFF, lowercase hex; DEL too, as Python writes it), as Python's `json.dumps` writes by default. `json_stringify_with(value, indent, ascii_only, sort_keys, item_separator, key_separator)` takes the options of `json.dumps`: `indent` is `None` for one line or `Some(width)` for the layout of `json_stringify_pretty` (0 to 16, otherwise `R_JSON_INDENT`), `ascii_only` is `ensure_ascii`, and the separators are written between members and between a key and its value (Python's one-line defaults are `", "` and `": "`; with an indent they are `","` and `": "`). `sort_keys` true writes every object's keys in ascending order (what `json_stringify` writes); false writes them in the order they were inserted in: a parsed object in the order its text has them, a key added with `json_set` after the keys it already had, a replaced key in the place it had, as Python's `json.dumps` writes a dict. `json_keys_ordered(value)` lists an object's keys in that order (`Err` with code `R_JSON_TYPE` for any other kind of JSON). Iteration, equality, `json_keys`, `json_stringify`, the DAG-CBOR encoding and every other output stay in ascending key order, and two objects with the same members are equal whatever order they were built in. `json_reformat(text, indent, ascii_only, sort_keys, item_separator, key_separator)` reads JSON text as `json_parse` does (same errors, limits and `R_JSON_DUPLICATE_KEY`) and writes it with the same options; with `sort_keys` false every object keeps its members in the order the text has them, as Python's `json.dumps(json.loads(text))` writes a dict. All four are built-ins of artifact format 101, are pure, and run in the browser VM; numbers keep the text they were read with, so `2.50` stays `2.50` where Python writes `2.5`.
- `json_stringify_pretty(value: Json, indent: Int) -> Text` in `std:json` (artifact format 90) writes the value with each array element and object member on its own line, indented by `indent` spaces per level (0 to 16, else the runtime fault `R_JSON_INDENT`; 0 puts the lines at the left edge), `": "` after a key, `,` at the end of every line but the last of a container, `{}` and `[]` for empty containers, no trailing newline, non-ASCII text as is, and strings and numbers written as `json_stringify` writes them. It needs no grant and runs in the browser VM.
- `int_to_text_radix(value: Int, radix: Int) -> Text` and `text_parse_int_radix(text: Text, radix: Int) -> Result[Int, FileError]` in `std:text` (artifact format 90) write and read an `Int` of any size in radix 2 to 36: lowercase digits, a leading `-` for a negative value, no prefix, no separators; parsing accepts either case and one optional leading `-` and gives `Err` with code `E_INT_PARSE` for anything else. A radix outside 2 to 36 is `R_RADIX_RANGE`, a parsed value over the digit limit `R_INTEGER_LIMIT`. Pure, no grant; the browser VM runs them.
- `fs_set_mode(path: Text, mode: Int) -> Result[Unit, FileError]` and `fs_mode(path: Text) -> Result[Int, FileError]` in `std:fs` (artifact format 90) set and read permission bits as an `Int`, as `chmod` does and following symlinks. `mode` is 0 to `0o7777` (`0o600`, `0o755`, `0o4755`); anything else is `R_FILE_MODE_INVALID`. `fs_mode` returns the bits as an `Int` (`0o600` is 384), so `int_to_text_radix(mode, 8)` shows `"600"`. The path resolves against the granted file root like every other `std:fs` function, never the working directory, so it cannot leave the root; `fs_set_mode` needs the file-write grant and is reported as `filesystem.write`, `fs_mode` needs the file-read grant and is reported as `filesystem.read`. A missing path is `R_FILE_NOT_FOUND` and a refusal by the operating system is `R_FILE_PERMISSION`. Where the host has no permission bits (Windows) both are `R_FILE_UNSUPPORTED`, and the browser VM refuses them with `R_HOST_UNSUPPORTED`. A recording keeps them on the tape like the other file operations.
- `toml_get_text_list(document, path) -> Result[List[Text], StdError]` and `toml_keys(document, path) -> Result[List[Text], StdError]` in `std:toml` (artifact format 91) return an array's strings in order and a table's keys in document order (an empty `path` is the root table). A missing path, a wrong kind of value or a non-string element is `Err` with code `E_TOML_TYPE`. No grant; they run in the browser VM.
- The complete `std:toml` (format 102) adds `toml_parse_version(source, "1.0")` (strict 1.0; `toml_parse` reads 1.1), typed getters, JSON both ways, `toml_put_json` and variants, and `toml_remove`; a decimal path segment is an array position. See `docs/reference.md`.
- The complete `std:unicode` (format 103) adds case mapping with languages, simple and Turkic folding, segmentation by kind, terminal width, character properties and names, and locale collation (`unicode_compare`, `unicode_sort_key`) on Unicode 18.0.0 and CLDR 49. See `docs/reference.md`.
- `fs_disk_usage(path: Text) -> Result[Int, FileError]`, `fs_free_space(path: Text) -> Result[Int, FileError]` and `fs_is_link(path: Text) -> Result[Bool, FileError]` in `std:fs` (artifact format 91) report disk use, free space and symbolic links. `fs_disk_usage` returns the bytes the named entry occupies on disk (`st_blocks * 512`, like `du -k` times 1024, so a sparse file counts only its allocated blocks); for a directory it adds every entry beneath it. It never follows symbolic links (a link counts its own blocks only, and a link at `path` is measured, not followed), skips entries on a different device from `path` (like `du -x`) and counts each hard-linked file once per call. A missing path is `R_FILE_NOT_FOUND`, a directory beneath that cannot be read is `R_FILE_PERMISSION` naming its path relative to `path`, and a child that disappears during the walk is skipped. `fs_free_space` returns the bytes available to an unprivileged user on the volume that holds `path` (`statvfs` `f_bavail * f_frsize`); it follows symbolic links and is confined to the file root, and `"."` is the file root. `fs_is_link` is `Ok(true)` when the named entry is a symbolic link, dangling or not, and `Ok(false)` for anything else and for a missing path (as `fs_exists` gives `false`); the link is not followed, so its parent must be inside the root but its target need not be. All three need only the file-read grant and are reported as `filesystem.read`. `fs_disk_usage` and `fs_is_link` search every read root and, like `fs_walk`, refuse a path that passes through a symbolic link in a leading component with `R_HOST_DENIED`. Windows gives `R_FILE_UNSUPPORTED` for `fs_disk_usage` and `fs_free_space` (`fs_is_link` works there) and the browser VM `R_HOST_UNSUPPORTED` for all three. A recording keeps them on the tape like the other file operations.
- `fs_open_writer(path: Text) -> Result[FileWriter, FileError]`, `fs_write(writer: FileWriter, text: Text) -> Result[Unit, FileError]` and `fs_close_writer(writer: FileWriter) -> Result[Unit, FileError]` in `std:fs` (artifact format 94) stream text into a file a piece at a time, as `fs_open_lines` streams one out. `fs_open_writer` creates the file or empties it, the path resolving inside the file root like every other write; `fs_write` appends in order; `fs_close_writer` writes out what is buffered and reports an error, and a call on a closed writer is `R_RESOURCE_CLOSED`. A writer holds a 64 KiB buffer, charged to the allocation budget when it opens. One `fs_write` over `max_file_bytes` is the runtime fault `R_FILE_LIMIT`, as a whole-file write is; the file as a whole has no limit, so a file larger than `max_text_bytes` can be written. A writer left open when the program ends is flushed and closed without a report. It needs the file-write grant (`filesystem.write`), and the browser VM gives `R_HOST_UNSUPPORTED`. A recording keeps the three on the tape like the other file operations.
- `fs_make_link(target: Text, link: Text) -> Result[Unit, FileError]` in `std:fs` (artifact format 91) creates a symbolic link at `link` whose stored text is `target`, as `ln -s target link` does. The target is stored as is: it is not resolved or checked and may be relative, absolute, outside the file root or dangling, and reads through the link stay confined to the file root like every other path. `link` is a new entry whose parent must lie inside the file root, as for `fs_make_dir` and the write functions; an existing entry at `link` is `R_FILE_EXISTS`. It needs the file-write grant (`filesystem.write`). Windows gives `R_FILE_UNSUPPORTED` and the browser VM `R_HOST_UNSUPPORTED`. A recording keeps it on the tape like the other file operations.
- `parallel_map(items, worker, limit)` calls a unary function value on immutable list items in worker-local VM instances and returns `Result[List[U], TaskError]`. `is_ok(result)` tests the variant; `unwrap(result)` returns the list from `Ok`; `error(result)` returns the `TaskError` from `Err`. `task_index`, `task_code`, and `task_message` read its failed input index and failure details. Workers preserve result order and merge completed output by input index. The allocation and instruction limits count the items in index order, as if they had run one after the other: each item is charged against what the items before it left of the call's allowance (at most three quarters of what was left when the call began, so the caller keeps a quarter to handle the result), the first item that does not fit, or that fails on its own, is the failure, with the numbers a sequential run would report, and items after it are discarded and not counted. The outcome, the output, the error and the charges are therefore the same on every run, with any worker count, in machine code and on the interpreter. An item whose function can reach something outside the program (a file written, a request or message sent, a command started, input read, a database or log written, a task started) is never run twice, so it is not given less than the call may use while it runs; when it is done, it is charged against what the items before it left, and if it used more than that it fails at item level with the same code (`R_ALLOCATION_LIMIT` or `R_STEP_LIMIT`), a message that names the item and what was left for it, and a trace that holds the item function's entry, the same for every worker count. An item that cannot reach such an operation fails exactly where a sequential run would stop it. Items after the failing one may already have done their outside effects when the failure is known; those are not undone, and no item's effect happens twice. While items run they may hold more memory at once than the limit allows (up to the worker count less one times the call's allowance); the limit bounds what the items are charged for, in order, not memory in use during the call. Deadlines of `try_parallel_map` depend on the clock, and a limit that bounds live memory (the `guion` command line's memory limit) on how much memory the process holds, so those stay scheduling-dependent. An instruction-limit failure inside a worker is a `TaskError`; host setup errors still fail the invocation.
- Numeric conversion and math (artifact format 52): `int_to_float(Int) -> Float64`, `float_to_int(Float64) -> Int` (truncates toward zero), `int_to_text(Int) -> Text`, and `float_to_text(Float64) -> Text` (the same shortest round-trip text `print` shows). `std:math` provides `math_sin`, `math_cos`, `math_tan`, `math_asin`, `math_acos`, `math_atan`, `math_atan2`, `math_sinh`, `math_cosh`, `math_tanh`, `math_exp`, `math_ln`, `math_log10`, `math_log2`, `math_log`, `math_pow`, `math_hypot`, `math_abs`, `math_floor`, `math_ceil`, `math_round` (half away from zero), `math_floor_int`, `math_ceil_int`, `math_round_int`, `math_radians`, `math_degrees`, and the constants `math_pi()`, `math_tau()`, `math_e()`. A domain error raises `R_MATH_DOMAIN`, zero to a negative power raises `R_DIV_ZERO`, and a non-finite result raises `R_FLOAT_NONFINITE`. Results use the platform's IEEE 754 libm, so they can differ in the last digit between targets. `std:random` is a deterministic SplitMix64 generator over immutable `Rng` values: `random_new(seed)`, `random_next_u64` (in `[0, 2^64)`), `random_next_i64` (the same 64 bits read as a signed integer), `random_next_float` (in `[0, 1)`), and `random_next_range(rng, low, high)` (uniform over `low <= value < high`, by rejection sampling; a range of more than 2^64 values raises `R_RANDOM_RANGE`); each returns the value together with the next `Rng`. The same seed gives the same sequence on every target. It reads no clock; seed it from `unix_time_ms()` when a changing sequence is wanted. From artifact format 61 the generator state in `Rng.state` is the 64-bit state read as a signed integer, and every function except `random_next_u64` runs on the machine-code path; the sequences are the same as in format 52.
- Bytes, encodings and URLs (artifact format 53): `bytes_to_ints(Bytes) -> List[Int]`, `bytes_slice(Bytes, start, end) -> Bytes` (raises `R_INDEX_BOUNDS` outside `0 <= start <= end <= len`), `text_from_bytes(Bytes) -> Option[Text]` (strict UTF-8) and `text_from_bytes_lossy(Bytes) -> Text`. `std:encoding` provides `base64_encode`/`base64_decode` and `base64url_encode`/`base64url_decode` (padded; decoding is strict about alphabet, length and padding and returns `E_BASE64_INVALID`), `hex_encode`/`hex_decode` (lowercase output; either case accepted; `E_HEX_INVALID`), and `encoding_utf8_encode`, `encoding_utf8_decode` (`E_UTF8_INVALID`) and `encoding_utf8_decode_lossy`. `std:url` provides `url_parse(Text) -> Result[Url, StdError]` (an RFC 3986 split into `scheme`, `userinfo`, `host`, `port` (`-1` when absent), `path`, `query` and `fragment`, with no normalization; bracketed IPv6 hosts; `E_URL_INVALID`), `url_to_text`, `url_encode_component` (everything except `A-Z a-z 0-9 - . _ ~` is percent-encoded as UTF-8), `url_decode_component`, `url_query_parse` (`+` decodes to a space) and `url_query_build`.
- Filesystem and paths (artifact format 54): `std:fs` adds `fs_exists`, `fs_kind` (`"file"`, `"directory"`, `"other"` or `"missing"`), `fs_size`, `fs_modified_ms`, `fs_list_dir` (sorted names), `fs_make_dir` (creates missing parents; succeeds if the directory exists), `fs_remove` (a file or an empty directory), `fs_remove_all`, `fs_rename`, `fs_copy` (returns the bytes copied) and `fs_temp_dir`/`fs_temp_file` (a unique entry under `.guion-tmp/` in the granted root; the prefix is 1 to 64 ASCII letters, digits, `-` or `_`). All return `Result[T, FileError]`. Each path is relative to a granted file root, may not contain `..`, and is confined after symlink resolution, as for `read_text`; mutating operations need the file-write grant. `fs_remove`, `fs_remove_all` and `fs_rename` act on the named entry itself: removing or renaming a symlink removes or moves the link, never its target, and only the directory holding the entry must lie inside the root (so a link pointing outside the root can still be removed). Other operations follow symlinks to a confined target. Writing through a symlink whose target does not exist is refused with `R_HOST_DENIED`, since it would create the target wherever the link points. The granted root itself cannot be removed or renamed. `std:path` provides POSIX path text functions that never touch the disk: `path_normalize`, `path_join`, `path_dirname`, `path_basename`, `path_extension`, `path_stem`, `path_with_extension`, `path_components` and `path_is_absolute`. Static inspection now reports `filesystem.read` for `fs_walk`, `file_open_lines` and CSV opening as well.
- Regular expressions (artifact format 55): `std:regex` provides `regex_is_match`, `regex_find` (the first match as a list of capture groups, group 0 first, unmatched groups as `""`), `regex_find_all`, `regex_replace`, `regex_replace_first` (replacement text expands `$1`, `${name}`; `$$` is a literal `$`), `regex_split` and `regex_escape`. Patterns use the Rust `regex` crate syntax: Unicode-aware, RE2-style, matching time linear in the subject, with no backreferences and no lookaround. An invalid or unsupported pattern, a pattern over 4,096 bytes, or one that compiles to more than 1 MiB of program returns `Err` with code `E_REGEX_INVALID`; no grant is required. Compiled patterns are cached per thread.
- The complete `std:regex` (format 104) adds Python's `re` features on Guion's own engine: backreferences, lookahead and lookbehind, atomic groups, possessive quantifiers and conditionals (these run on a backtracking engine that stops with `E_REGEX_LIMIT` after a step budget; every other pattern runs on automata in time linear in the subject), compiled patterns (`regex_compile`), match records with scalar positions, `regex_sub`, `regex_split_limit`, `regex_replace_count` and `regex_replace_with`, and the error codes `E_REGEX_SYNTAX`, `E_REGEX_SIZE`, `E_REGEX_LIMIT`, `E_REGEX_FLAGS` and `E_REGEX_TEMPLATE`. Unicode classes and case folding are Unicode 18.0.0. See `docs/reference.md`.
- XML, text encodings and mail (artifact format 105): `std:xml` reads, edits and writes XML 1.0 with namespaces (`xml_parse`, `xml_parse_limits`, `xml_new`, the node readers `xml_root`, `xml_kind`, `xml_name`, `xml_attributes`, `xml_attribute`, `xml_children`, `xml_child_elements`, `xml_parent`, `xml_text`, the editors `xml_set_attribute`, `xml_remove_attribute`, `xml_set_text`, `xml_append_element`, `xml_insert_element_before`, `xml_append_text`, `xml_remove`, `xml_render`, the stream `xml_reader`, `xml_reader_file`, `xml_next`, `xml_skip`, the writer `xml_writer`, `xml_write_declaration`, `xml_write_start`, `xml_write_text`, `xml_write_end`, `xml_writer_finish`, and `xml_escape_text`, `xml_escape_attribute`); a DOCTYPE with an internal subset and every entity declaration are refused, and an unedited UTF-8 document renders back byte for byte. The errors are `E_XML_PARSE`, `E_XML_ENCODING`, `E_XML_DOCTYPE`, `E_XML_NAMESPACE`, `E_XML_LIMIT`, `E_XML_NODE`, `E_XML_EDIT` and `E_XML_WRITE`. `std:encoding` decodes every WHATWG Encoding Standard encoding (`encoding_decode`, `encoding_decode_strict`, `encoding_name`; `E_ENCODING_LABEL`, `E_ENCODING_INVALID`, `E_ENCODING_UNAVAILABLE`) and has `quoted_printable_decode` and `quoted_printable_encode`. `std:mime` parses mail tolerantly (`mime_parse`, with defects named by stable codes), reads headers, addresses, dates, ids, bodies and attachments, and builds messages (`mime_build`); the errors are `E_MIME_PARSE`, `E_MIME_LIMIT` and `E_MIME_DRAFT`. See `docs/reference.md`.
- Sealing, strict DAG-CBOR decoding, multiformats and merging (artifact format 107): `std:crypto` seals with XChaCha20-Poly1305 (`crypto_seal`, `crypto_seal_with_nonce`, `crypto_open`; `E_SEAL_FORMAT`, `E_SEAL_OPEN`, `E_CRYPTO_INPUT`). `std:encoding` decodes canonical DAG-CBOR strictly (`dagcbor_decode`; `E_DAGCBOR_DECODE`) and has base32 lower (`E_BASE32`), varints (`varint_encode`, `varint_decode`; `E_VARINT`), base58btc (`E_BASE58`), multibase (`E_MULTIBASE`), Ed25519 `did:key` (`did_key_from_ed25519`, `did_key_ed25519_public_key`; `E_DID_KEY`) and CIDv1 (`CidParts`, `cid_v1`, `cid_v1_bytes`, `cid_parse`, `cid_from_bytes`; `E_CID`). `std:merge` has hybrid logical clocks (`hlc_zero`, `hlc_send`, `hlc_receive`, `hlc_compare`, `hlc_to_text`, `hlc_from_text`; `E_HLC`, `E_HLC_DRIFT`, `E_HLC_COUNTER`), last-write-wins values (`lww_merge`) and Fugue sequences (`fugue_new`, `fugue_insert_at`, `fugue_remove_at`, `fugue_apply_insert`, `fugue_apply_remove`, `fugue_length`, `fugue_pending`, `fugue_id_at`, `fugue_index_of`, `fugue_slices`, and snapshots `fugue_encode` and `fugue_decode`; `E_MERGE_ID`, `E_MERGE_RUN`, `E_MERGE_INDEX`, `E_MERGE_SNAPSHOT`). Only the sealing and decoding functions need format 107; the rest are written in Guion. See `docs/reference.md`.
- HTML, writing calendars and contacts, and days (artifact format 118): `std:html` reads HTML by the HTML Standard's parser (`html_parse`, `html_parse_fragment`), finds and edits elements (`html_select`, `html_set_attribute`, `html_render`), gives the text of a page (`html_to_text`), decodes and escapes character references and cleans untrusted HTML to an allow-list (`html_sanitize`); `calendar_write` and `vcard_write` write what the parsers read; `std:time` has `date_to_days`, `date_add_months` and the like. All are pure.
- Word-processor files (artifact format 119): `std:document` reads `.docx` and `.odt` in detail (`office_text_read`) into an `OfficeText` (blocks, runs, styles, lists, sections, notes, comments, tracked changes, pictures, kept pieces), writes it as either (`office_text_write(document, "docx")`; the same document gives the same bytes) and lists what a format cannot hold (`office_text_losses`). `office_text`, `office_block`, `office_run` and `office_section` start each record; formatting is a `Map[Text, Text]` of what is set. A document that names what it does not have is `E_DOCUMENT_VALUE`. All are pure.
- Mail servers, mailbox files, contacts and Outlook files (no format change; written in Guion): `std:imap` and `std:smtp` are state machines over bytes the caller moves (`imap_receive`, `smtp_receive`; every call returns the new state, the bytes to send and the events). `std:mbox` reads a mailbox file through a window (`mbox_next`), `std:vcard` vCard 2.1 to 4.0 (`vcard_parse`), and `std:pst` Outlook files of versions 14, 15, 23 and later (`pst_open`, `pst_items`, `pst_message`, `pst_message_mime`, `pst_contact`, `pst_appointment`). `std:calendar` has `calendar_parse_full`, and `std:fs` has `fs_read_range`. None of them traps on damaged input: it is an `Err` or a named problem.
- Exact decimals (no format change; written in Guion): `std:decimal` has `record Decimal: coefficient: Int, exponent: Int` (value = coefficient x 10^exponent) and follows IEEE 754 decimal128 and Python's `decimal` in the context `prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144`: a result is the exact value rounded once, half to even, to at most 34 significant digits; the adjusted exponent of a non-zero result lies in -6143 to 6144 (above it is `R_DECIMAL_OVERFLOW`; below it the result is subnormal, rounded to a multiple of 10^-6176, and may be zero); there is no NaN, no infinity and no negative zero. Every Decimal a public function returns is normalized (trailing zeros stripped, zero is `Decimal(0, 0)`), so `==` is equality of value. Functions: `decimal_zero`, `decimal_from_int`, `decimal_parse(text)` (optional sign, digits with an optional point, optional exponent; nothing else, `E_DECIMAL_PARSE`), `decimal_to_text` (plain notation for exponents -40 to 40, scientific otherwise; `decimal_parse` reads it back), `decimal_add`, `decimal_sub`, `decimal_mul`, `decimal_div` (`1 / 3` is 34 threes), `decimal_div_floor` and `decimal_rem` (as `//` and `%` for Int; the integer part of the quotient must have at most 34 digits), `decimal_neg`, `decimal_abs`, `decimal_compare` (-1, 0 or 1), `decimal_round(value, places, mode)` (negative places round to tens; modes `"half_even"`, `"half_up"`, `"down"`, `"up"`, `"floor"`, `"ceiling"`; another mode is `E_DECIMAL_MODE`), `decimal_pow_int(base, exponent)` (the exact power rounded once, for a negative exponent the exact reciprocal rounded once), `decimal_is_integer`, `decimal_to_int` (truncates toward zero), `decimal_to_float` and `decimal_from_float` (`0.1` becomes exactly 0.1, and the round trip of any finite Float64 is exact). The elementary functions are correctly rounded (the exact value rounded once, in the same context) and computed over `Int` alone, so they give the same result on every platform: `decimal_sqrt`, `decimal_exp`, `decimal_ln`, `decimal_log10`, `decimal_log(x, base)`, `decimal_pow(base, exponent)` (any exponent; an exact power is found and returned exactly rounded), `decimal_sin`, `decimal_cos`, `decimal_tan` (radians, any magnitude), `decimal_asin`, `decimal_acos`, `decimal_atan`, `decimal_atan2(y, x)` and `decimal_pi()` (3.141592653589793238462643383279503); an argument outside the domain is `R_DECIMAL_DOMAIN`. The error codes are `E_DECIMAL_PARSE`, `E_DECIMAL_MODE`, `R_DECIMAL_OVERFLOW`, `R_DECIMAL_DOMAIN`, `R_DIV_ZERO` (a zero divisor, `0 / 0`, `0^0`, 0 to a negative power) and `R_FLOAT_NONFINITE`; an Int beyond `max_integer_digits` is the runtime's `R_INTEGER_LIMIT`. Guion's own `Int` and `Float64` rules are unchanged. See `docs/reference.md`. Example: `decimal_add` of the parsed `"0.1"` and `"0.2"` has `decimal_to_text` `"0.3"`.
- Formulas, version 1 (no format change; written in Guion): `std:formula` compiles spreadsheet-style formulas once and evaluates them many times, with exact Decimal arithmetic and no clock, file, network or random number. `formula_compile(source, version)` returns `Result[Formula, FormulaError]` (`FormulaError(code, message, start, end)`, offsets in Unicode scalars); `formula_versions()` is `[1]`; `formula_refs` and `formula_ranges` list the `ref("key")` and `range(ref("first"), ref("last"))` uses (keys are the caller's own); `formula_eval(f, values, blocks, now_ms, zone)` returns an `FValue` of kind `"empty"`, `"number"`, `"text"`, `"bool"`, `"date"` (whole days since 1970-01-01), `"money"` (a Decimal and an ISO 4217 code) or `"error"`, built with `fv_empty`, `fv_number`, `fv_text`, `fv_bool`, `fv_date`, `fv_money` and `fv_error`; `formula_source` gives the canonical spelling; `formula_error_name(code)` maps an error code to `#DIV/0!`, `#VALUE!`, `#REF!`, `#NAME?`, `#N/A` or `#NUM!`. Every function is computed in Decimal by Guion code, with no Float64, so a formula gives the same result on every platform: `sqrt`, `exp`, `ln`, `log`, `log10`, the trigonometric functions, `power` and the square root, powers and logarithm inside the statistics and finance functions are std:decimal's correctly rounded functions, and `rate` and `irr` are Newton's method in Decimal with a fixed rule. The language has `+ - * / // %`, `== != < <= > >=`, `and`, `or`, `not`, numbers, texts and function calls (`sum`, `if`, `power`, `choose` and 106 more: the 110 functions of the OpenFormula 1.4 "Small Group", in math, information, text, date and time, statistics, database, finance and lookup). There is no implicit conversion between kinds (`"1" + 1` and `1 + true` are errors), comparing different kinds is `R_FORMULA_TYPE`, money arithmetic rounds half-even to the minor units of the currency, text compares by Unicode scalar value, and an error operand propagates (the leftmost wins). The compile-time codes are `E_FORMULA_SYNTAX`, `E_FORMULA_FUNCTION`, `E_FORMULA_ARITY`, `E_FORMULA_RANGE`, `E_FORMULA_TYPE`, `E_FORMULA_LIMIT` (a source over 8,192 bytes, nesting over 64) and `E_FORMULA_VERSION`; the run-time codes are `R_FORMULA_TYPE`, `R_FORMULA_CURRENCY`, `R_FORMULA_NUM`, `R_FORMULA_REF`, `R_FORMULA_NA`, `R_DIV_ZERO` and `R_DECIMAL_OVERFLOW`. Spreadsheet notation both ways: `formula_from_spreadsheet(text, separator, version)` reads `=SUM(A1:A9)` as typed (separator `","` or `";"`), `formula_to_spreadsheet(source, version, names, separator)` writes it back, and `formula_rename_refs(source, version, keys)` renames references, with the codes `E_FORMULA_SEPARATOR`, `E_FORMULA_SHEET_OPERATOR`, `E_FORMULA_SHEET_LITERAL`, `E_FORMULA_SHEET_REF` and `E_FORMULA_SHEET_GROUPING`. Currency minor units come from `std:currency_data` (`currency_minor_units(code) -> Option[Int]`, generated from the ISO 4217 list by `cargo xtask currency-data`). A formula version is permanent: `formula_compile(source, 1)` gives the same answers in every Guion release, as recorded in `language/conformance/formula-1/` (see `docs/stability-policy.md`). Example: `formula_compile("sum(ref(\"a\"), ref(\"b\")) * 2", 1)` with `a` set to `fv_number` of 0.1 and `b` to 0.2 evaluates to the number 0.6. See `docs/reference.md`.
- Processes and signals (artifact format 56): `std:process` provides `process_run(command, arguments, stdin)` returning `Result[ProcessResult, StdError]` with `exit_code`, `stdout` and `stderr` (a child killed by signal N reports `128 + N`; output is decoded as lossy UTF-8), `process_pid()`, `core_count()` (artifact format 76; the number of processor cores, for sizing `parallel_map` on computing work) and `process_signal_poll()` and `process_stop_requested() -> Bool` (artifact format 90: true once an `INT`, `TERM` or `HUP` has arrived in a program that polls for signals; it stays true, does not clear the pending signal, is the same on every thread and is always false in the browser VM; no grant, effect `process.signals`). Starting a program is denied by default: the command name must be listed exactly in `guion.toml` `[process].commands` or passed with `guion run --allow-command NAME`; a grant for one command never covers another. The command starts without a shell from an argument list, with a cleared environment holding only `PATH` and the variables granted in `[environment]`, the project file root as working directory, and its own process group. `[process].timeout_ms` (default 30,000) and `[process].max_output_bytes` (default 16 MiB per stream) bound each call; exceeding either kills the whole group and returns `E_PROCESS_TIMEOUT` or `E_PROCESS_OUTPUT_LIMIT`. Other error codes are `E_PROCESS_DENIED`, `E_PROCESS_ARGUMENT` and `E_PROCESS_SPAWN`. `process_signal_poll()` installs `INT`, `TERM` and `HUP` handlers on first use, so those signals no longer end the program by themselves; it returns and clears the pending signal name, or `""`. Calls are synchronous: there is no way to leave a child running after the call returns. Static inspection reports `process.spawn` and `process.signals`, with a `process_grant` section.
- Background work (artifact format 76): `together:` is a block statement; inside it `start(function, argument)` runs `function(argument)` on its own thread and returns a task, `wait(task)` and `wait_within(task, ms)` return `Result[T, TaskError]` (`R_DEADLINE` and the task is stopped when `ms` passes), and when the block ends every task not waited for is stopped. `start` outside a block is `E_START_OUTSIDE_TOGETHER`; `return`, `break`, `continue` and `?` cannot leave a block (`E_TOGETHER_EXIT`); a task or channel cannot be returned, printed or kept in a variable declared outside its block (`E_SCOPE_ESCAPE`). Tasks have exactly the parent's grants and share its budgets. Channels: `let c: Channel[Int] = channel(8)` inside a block, `send(c, value)` (waits while full; `Result[Unit, TaskError]`), `receive(c)` (`Option[T]`; `None` once closed and empty), `close(c)`; a started function can take a `Channel[T]` parameter; `first_ready(tasks)` and `first_value(channels)` (they need `import "std:process"`) return `Ready(index, value)`: the position of the first ready item and its result, taken in the same step. For a task the value is what `wait` gives; for a channel it is what `receive` gives (`None` once the channel is closed and empty). The `_within` forms return `Option[Ready[T]]`. Background commands (`std:process`): `start_process(command, arguments)` returns `Result[Process, StdError]` (the same grant as `process_run`), `process_line(p)` gives `Option[Text]` (the next line of its output), `process_write(p, text)` and `process_close_input(p)` feed its input, and `process_wait(p)` gives `Result[ProcessResult, StdError]`; each command runs in its own process group and is stopped with everything it started when its `together:` block ends, when the program ends, or when `guion` is interrupted; a `Process` cannot be returned from its block (`E_SCOPE_ESCAPE`). `try_parallel_map(list, f, Workers(at_once=50, each_ms=5000, all_ms=30000))` (`Workers` from `std:process`) runs `f` over a list with per-item results and deadlines (`R_DEADLINE`). The `parallel_map` worker limit defaults to 64 and `[runtime] max_parallelism` raises it to 1024.
- Sockets (artifact format 57): `std:net` provides blocking TCP and UDP over integer-handle records `TcpConn`, `TcpListener`, `UdpSock`: `tcp_connect`, `tcp_listen`, `tcp_listener_port`, `tcp_accept`, `tcp_send`, `tcp_send_text`, `tcp_recv`, `tcp_close`, `tcp_listener_close`, `udp_bind`, `udp_port`, `udp_send_to`, `udp_recv_from` (a `Datagram` with `data`, `host`, `port`) and `udp_close`. `tcp_peer(conn: TcpConn) -> Result[PeerAddress, StdError]` (artifact format 90, `Net` function code 10) returns the other end of a connection as a `PeerAddress` with `host` and `port`: the client on an accepted connection, the server on one from `tcp_connect`, and for a TLS connection the same. An IPv6 host has no brackets and an IPv4-mapped IPv6 address (a dual-stack listener) is reported as the IPv4 address; a handle that is not a connected TCP or TLS socket is `E_NET_HANDLE`. It needs no grant beyond holding the connection, reports `network.socket`, is recorded on tapes like the sibling socket operations and is `R_HOST_UNSUPPORTED` in the browser VM. Everything else here is denied by default. Connecting and sending datagrams need an exact `host:port` (or `host:*`) entry in `guion.toml` `[sockets].connect` or `guion run --allow-connect`; listening and binding need one in `[sockets].bind` or `--allow-bind` (`127.0.0.1:0` allows an ephemeral port on loopback). The host name is matched as written, before resolution, so grant IP literals when the name could resolve elsewhere. Every connect, accept, receive and datagram receive takes a timeout of 1 ms up to `[sockets].timeout_ms` (default 30,000); reads are capped at `[sockets].max_read_bytes` (default 1 MiB) and at most 64 sockets may be open. A zero-length receive on TCP means the peer closed. Error codes: `E_NET_DENIED`, `E_NET_ARGUMENT`, `E_NET_RESOLVE`, `E_NET_REFUSED`, `E_NET_TIMEOUT`, `E_NET_IO`, `E_NET_HANDLE`, `E_NET_LIMIT`. Handles are shared between `parallel_map` workers: a handle opened by the program or by one worker can be used by another, several workers can wait in `tcp_accept` on one listener, and calls on the same socket from two workers take turns; sockets still open when the program ends are closed by it, not by a worker's end. Calls block the calling task until they finish or time out; a cancelled sibling task is noticed at the next call boundary, so cancellation latency is bounded by the timeout. Static inspection reports `network.socket` with a `socket_grant` section. TLS is not part of this module.
- PostgreSQL (written in Guion): `std:postgres` speaks protocol 3.0 over `std:net` with the same grant and effect (`network.socket`): the simple and the extended query protocol, SCRAM-SHA-256, MD5, clear and certificate sign-in, TLS, portals, COPY, LISTEN/NOTIFY and cancelling. Every failure is a `PostgresError`; none traps on what a server sends. `std:crypto` has `crypto_pbkdf2_sha256(password, salt, iterations, length)` and `crypto_md5(data)`, for formats and protocols that ask for them.
- TLS on an open connection (artifact format 119): `tls_upgrade(conn, server_name, timeout_ms, extra_ca_pem)` starts TLS as the client on a connected `TcpConn`, for protocols that begin in the clear, and verifies the certificate as `tls_connect` does; `tls_upgrade_unverified` accepts any certificate, so it hides the talk from those who only listen and does not say who the other end is. Both take a client certificate and its key as optional arguments. `tls_server_end_point(conn)` gives the `tls-server-end-point` channel binding (RFC 5929) of the server's certificate. They need no grant beyond holding the connection.
- TLS (artifact format 58): `std:net` adds `tls_connect(host, port, timeout_ms, extra_ca_pem)` and `tls_accept(listener, timeout_ms, certificate_chain_pem, private_key_pem)`, which return a `TcpConn` that `tcp_send`, `tcp_send_text`, `tcp_recv`, `tcp_close` and the port functions accept. TLS 1.2 and 1.3 only, through rustls with the ring provider. The client always verifies the server certificate and name against the bundled Mozilla roots plus any PEM certificates passed as `extra_ca_pem`; `tls_connect` has no option to skip verification. A rejected certificate returns `E_TLS_CERTIFICATE`, other handshake failures `E_TLS_HANDSHAKE`, bad PEM or a key that does not match `E_TLS_ARGUMENT`; timeouts and grants behave as for TCP (`E_NET_TIMEOUT`, `E_NET_DENIED`). A peer that closes without a TLS close notification surfaces as `E_NET_IO` on receive. Session resumption control and ALPN are not offered. Certificates and keys are PEM text, normally read with `read_text` under the file grant. Mutual TLS (artifact format 61): `tls_connect_with_identity(host, port, timeout_ms, extra_ca_pem, certificate_chain_pem, private_key_pem)` presents a client certificate, and `tls_accept_verified(listener, timeout_ms, certificate_chain_pem, private_key_pem, client_ca_pem)` requires one and verifies it against the PEM certificates in `client_ca_pem` only; a missing or untrusted client certificate fails the handshake on the server.
- HTTP server and WebSockets (artifact format 59): `std:crypto` adds `crypto_sha1` (SHA-1, kept for the WebSocket handshake and legacy interchange, not for new security uses) and `bytes_xor_key(data, key)`. `std:http_server` is written in Guion over `std:net`: `http_server_listen`, `http_server_accept`, `http_server_read_request(conn, timeout_ms, max_body_bytes)` returning an `HttpServerRequest` (`conn`, `method`, `target`, `path`, `query`, lowercase-named `headers`, `body`), `http_server_header`, `http_server_respond`, `http_server_respond_text` and `http_server_send`. `http_server_read_request` reads the first request on a connection and `http_server_respond` answers it and closes (`Connection: close`). For keep-alive, answer with `http_server_reply` or `http_server_reply_text`, which keep the connection open when the client asked for that (HTTP/1.1 does by default; `Connection: close` or HTTP/1.0 without `keep-alive` closes), and read the next request with `http_server_read_next(previous, timeout_ms, max_body_bytes)` or `http_server_read_request_from(conn, pending, ...)`; bytes that arrived after a request (pipelined requests) are carried in its `pending` field. `Transfer-Encoding: chunked` request bodies are decoded; a request that names both `Content-Length` and chunked framing, or any other transfer encoding, is refused. A client that closes between requests returns `E_HTTP_CLOSED`. The request head is limited to 16,384 bytes and 100 headers, and the body to the caller's limit; a protocol fault sends 400, 413, 431 or 501 and returns `E_HTTP_REQUEST_INVALID`, `E_HTTP_BODY_TOO_LARGE`, `E_HTTP_HEADER_TOO_LARGE` or `E_HTTP_UNSUPPORTED`. A connection from `tls_accept` works the same way, which gives HTTPS. `std:websocket` implements RFC 6455: `ws_server_accept(request)`, `ws_client_handshake(conn, host, path, timeout_ms, seed)`, `ws_receive(ws, timeout_ms, max_message_bytes)`, `ws_send_text`, `ws_send_binary`, `ws_send_ping`, `ws_send_close` and `ws_close`, with errors `E_WS_HANDSHAKE`, `E_WS_PROTOCOL`, `E_WS_TOO_LARGE` and `E_WS_CLOSED`. Client masks are derived from the connection seed and the payload, so pass an unpredictable seed. Socket handles are shared between `parallel_map` workers, so several workers can accept on one listener and serve connections at the same time; the HTTP server has no HTTP/2 and no `Expect: 100-continue` handling.
- Native arrays (artifact format 62): `Array[e]` is an n-dimensional, row-major array whose element type `e` is one of `i8`, `i16`, `i32`, `i64`, `u8`, `u16`, `u32`, `u64`, `f32`, `f64` or `bool`. These element types exist only inside `Array[...]`; elsewhere they are `E_TYPE_UNKNOWN` (``unknown type `f64`; element types are only valid inside Array[...]``). Inside `Array[...]`, a name that is not a type at all (`Array[i128]`) is `E_TYPE_UNKNOWN` (``unknown type `i128` ``), and a type that is not an element type (`Array[Int]`, `Array[Array[f64]]`) is `E_TYPE_ANNOTATION`. Both compilers report the same code and message for each of these errors. When one program has several type errors, each compiler reports the first one it finds and the two may find them in a different order (for `fn f(x: Array[i128]) -> Array[Int]`, the Rust compiler reports `E_TYPE_ANNOTATION` for the result first and the self-hosted compiler reports `E_TYPE_UNKNOWN` for `i128` first), so the first error reported can differ; once the errors are fixed one at a time the two agree. Every array has a runtime shape (a `List[Int]` of up to 32 extents); rank is not part of the type. Reading an element gives its scalar type (`Int` for integer elements, `Float64` for `f32`/`f64`, `Bool` for `bool`); writing takes that scalar type and checks that it fits. Conversion is explicit and checked: building from a list, storing, `array_to_<e>` and decoding bytes raise `R_ARRAY_CONVERSION` for a value outside the element type (float to integer truncates toward zero; `f64` to `f32` rounds to nearest; number to `bool` requires 0 or 1), and integer arithmetic outside the element range raises `R_ARRAY_OVERFLOW`, never wrapping. Float arrays never hold NaN or infinity; a kernel that would produce one raises `R_FLOAT_NONFINITE`. Arrays are values: `array_set` returns an updated array and `set a = array_set(a, i, v)` updates an unshared local in place. Arrays are limited by the allocation budget, not by `max_collection_items`. Builders, for each element type `<e>`: `array_<e>(List[S])` (rank 1), `array_<e>_full(shape, value)`, `array_<e>_zeros(shape)`, `array_to_<e>(array)` and `array_<e>_from_bytes(Bytes)` (little endian); plus `array_i64_range(start, stop, step)`, `array_f64_linspace(start, stop, count)` (both ends included), and `array_f64_random(seed, shape)` / `array_f64_normal(seed, shape)`, which continue the `std:random` SplitMix64 stream (`array_f64_random(s, [n])` gives the same values as `n` successive `random_next_float` calls from `random_new(s)`; normal values use Box–Muller over that stream). Inspection and access: `array_shape`, `array_ndim`, `array_size`, `array_equal`, `array_get(a, flat_index)`, `array_get_at(a, [i, j, ...])`, `array_set`, `array_set_at` (`R_ARRAY_INDEX` out of range). Shape: `array_reshape` (one extent may be -1), `array_flatten`, `array_transpose` (reverses the axes), `array_slice(a, start, end)` (axis 0), `array_concat` and `array_stack` over a `List[Array[e]]`, `array_to_list` (flat), `array_to_bytes`; a shape that does not fit raises `R_ARRAY_SHAPE`. A value the function does not accept (`array_clip` with `low` above `high`, `array_i64_range` with step 0) raises `R_ARRAY_ARGUMENT`; runtime messages name the guest function, such as `array_add overflows u8`. Arithmetic on numeric arrays of the same element type broadcasts by NumPy rules: `array_add`, `array_sub`, `array_mul`, `array_div` (integer floor division, as `//`; a zero divisor raises `R_DIV_ZERO`), `array_minimum`, `array_maximum`, the `_scalar` forms of the first four, `array_neg`, `array_abs` and `array_clip(a, low, high)`. Float arrays add `array_sqrt`, `array_exp`, `array_log`, `array_log10`, `array_log2`, `array_sin`, `array_cos`, `array_tan`, `array_asin`, `array_acos`, `array_atan`, `array_sinh`, `array_cosh`, `array_tanh`, `array_floor`, `array_ceil`, `array_round` and `array_pow(a, exponent)`, with the `std:math` domain errors; `f32` math is computed in `f64` and rounded. Comparisons `array_eq`, `array_ne`, `array_lt`, `array_le`, `array_gt`, `array_ge` and their `_scalar` forms return `Array[bool]`; `array_and`, `array_or`, `array_not`, `array_any`, `array_all` and `array_count` work on `Array[bool]`; `array_where(mask, a, b)` selects between arrays of one shape and `array_filter(a, mask)` keeps the masked elements as a rank-1 array. Reductions on numeric arrays: `array_sum` and `array_prod` (exact `Int` for integer elements, so they never overflow), `array_min`, `array_max`, `array_argmin`, `array_argmax` (first occurrence), `array_mean`, `array_var` and `array_std` (population; `Float64`, pairwise summation); `R_ARRAY_EMPTY` for an empty array except `sum` (0) and `prod` (1). By axis: `array_sum_axis`, `array_min_axis`, `array_max_axis` (same element type, checked) and `array_mean_axis` (`Array[f64]`). Ordering: `array_sort` and `array_argsort` (rank 1, stable; `argsort` gives `Array[i64]`) and `array_cumsum` (flat, checked). Linear algebra: `array_dot(a, b)` (rank 1, equal length; exact `Int` for integer elements) and `array_matmul(a, b)` (2-D by 2-D or 2-D by 1-D). Operands of a binary function must have the same element type; convert explicitly. `print` shows nested brackets by shape and summarises arrays of more than 1,000 elements; `==` compares element type, shape and contents. Arrays cross `parallel_map` workers but not the Python bridge. Grouping and joining (artifact format 63), all rank 1: `array_take(a, indices)` gathers by `Array[i64]` index (`R_ARRAY_INDEX` out of range); `array_factorize(a)` gives dense `Array[i64]` codes in first-seen order (floats compare by value, so `-0.0` and `0.0` share a code); for codes in `0..groups`, `array_first_index(codes, groups)` gives each group's first row (-1 for none), `array_count_by(codes, groups)` its row count, `array_sum_by`, `array_min_by` and `array_max_by(values, codes, groups)` its checked sum (0 for an empty group), minimum and maximum, and `array_mean_by` its `Array[f64]` mean; min, max and mean of an empty group raise `R_ARRAY_EMPTY`, a code outside `0..groups` raises `R_ARRAY_INDEX`, and a group count outside `0..2^32-1` or a length mismatch raises `R_ARRAY_SHAPE`. `array_join_index(left, right, keep_unmatched)` pairs rows with equal codes and returns one `Array[i64]` of length `2n`: the first `n` are left rows in left order, the last `n` the matching right rows in right order; negative codes never match, and with `keep_unmatched` a left row without a match pairs with -1. Strided views, fancy indexing, complex numbers, operator syntax on arrays and BLAS are not provided.
- General sorting (artifact format 65): `sort(values: List[T]) -> List[T]` for `T` in `Text`, `Int` or `Float64` and `sort_by(values: List[T], key: fn(T) -> K) -> List[T]` for `K` in `Text`, `Int` or `Float64` return a new list in ascending order and leave the input unchanged. Both are stable. `Text` compares by Unicode scalar value, the order in which `Map` keys iterate, so lists and maps agree for every scalar including those above U+FFFF. `Int` compares numerically. `Float64` uses a total order: `-0.0` sorts before `0.0` and a NaN, which the language never produces, would sort last. `sort_by` evaluates the key once per item, in input order, and orders by the saved keys. The key is a function value (see below). When it is the name of a function declared in the program it must be pure (`E_SORT_EFFECT`). Either way it takes one parameter of the list's item type and returns `Text`, `Int` or `Float64`; any other key type, such as `Bool` or `Unit`, and a `sort` of a list of any other item type, is `E_SORT_KEY`. A named function with two parameters passed to `sort_by` is the format-36 comparator `(T, T) -> Int`, unchanged. Each native comparison costs one instruction of the guest budget, as in `sort_by_int_key`. `sort_by_int_key` and `merge_sorted_by_int_key` keep their format-41 operations.
- Function values (artifact format 66): a function type is written `fn(Int) -> Int`, `fn(Text, Int) -> Result[Text, StdError]` or `fn() -> Unit`, and is valid anywhere a type is: a parameter, a `let` annotation, a record field, the item of a list or map, an `Option` or `Result` payload, a result type. A bare name in value position that is not a local denotes the function of that name (own module or imported), so `let f = double` has type `fn(Int) -> Int`; a local or parameter of the same name wins. A function value is called by name, `f(x)`; the arity and the argument types are checked against the type at check time (`E_CALL_ARITY`, `E_TYPE_ARGUMENT`). A function value is a named top-level function or a closure (format 74). `==` and `!=` on a function value, or on a list, record, map, option or result that holds one, is `E_FN_COMPARE`. A function value is an index into its artifact's function table, so a call through one uses the ordinary call frame and the call-depth and instruction limits apply (recursion through a value stops at the call-depth limit); an index that names no function of the running artifact is the runtime error `R_FN_INVALID`.
- Maps keyed by `Int` (artifact format 75): `Map[Int, T]` is a type distinct from `Map[Text, T]`, written `let m: Map[Int, Text] = {}` or as a literal with `Int` keys. `map_get`, `map_has`, `map_set`, `m[k]` and `len` take an `Int` key, and `for k in m` yields `Int` keys in ascending numeric order. It is stored under each key's decimal text, is not a `Map[Text, T]`, and `map_record_get`, `map_record_set` and the host and JSON boundaries refuse it. Any other key type is `E_TYPE_MAP_KEY`.
- Generic records (no format change): `record Pair[A, B]:` declares a record with type parameters, written `Pair[Int, Text]`. A constructor call infers the arguments from its fields, `Pair(1, "one")`, or you write them, `Box[Int](...)`; wrong or missing arguments are `E_GENERIC_ARITY`, and an argument the fields do not fix is `E_GENERIC_INFER`. Each set of arguments compiles to an ordinary record named `Pair<Int, Text>`, so generic functions may take and return them and nothing changes at run time.
- Named record arguments (no format change): a record constructor takes its fields by position, by name, or both: `Box(1, 2)`, `Box(height=2, width=1)`, `Box(1, height=2)`. Positional arguments come first and fill the first fields; the rest are `field=value` in any order. An unknown field, a field given twice or too many positional arguments is `E_CALL_KEYWORD` or `E_CALL_ARITY`, and a missing field is `E_CALL_ARITY` that names it. Values are evaluated in field order, not in the order written.
- Effects of function values: effects attach where a function value is formed. Writing `let f = writer_fn`, or passing `writer_fn` by name, adds the effects of `writer_fn` to the function that contains that expression, so `guion doc --json` and `guion inspect` report them for that function and for everything that calls it, and the effects stay visible across packages. Calling through a value adds nothing further, so a function that only receives a function-typed parameter and calls it reports no effects of its own. For example, `fn former() -> Int` containing `let f = writer_fn` reports `output.write` when `writer_fn` prints, although `former` never calls `f`; `fn caller(f: fn(Int) -> Int) -> Int` containing `return f(1)` reports none, and the function that passes `writer_fn` to `caller` reports `output.write`. A sort key that is a named function is still checked to be pure at the call site (`E_SORT_EFFECT`); a function-typed variable passed as a key is accepted and its effects belong to the place the value was formed.
- Serialization boundaries: a type holds a function if it is a function type or a record, list, map, option or result that holds one. Such a type is rejected at check time with `E_FN_NOT_SERIALIZABLE`, naming the boundary, when it reaches a builtin or standard-library function that converts or transports typed values: JSON, CSV and TOML conversion, SQLite parameters and results, process arguments and the environment, HTTP requests and responses, file reads and writes, and `print` and `eprint`. A function value never becomes an artifact constant. `parallel_map` is deliberately not a boundary: workers run the same artifact and function table, so an index means the same function in every worker, and the VM checks the index in the worker (`R_FN_INVALID`). An index cannot be written in source, so a program cannot forge one.
- Higher-order builtins (artifact format 66): `map_list(values: List[T], f: fn(T) -> U) -> List[U]`, `filter_list(values: List[T], f: fn(T) -> Bool) -> List[T]`, `fold_list(values: List[T], initial: A, f: fn(A, T) -> A) -> A`, `any_list(values: List[T], f: fn(T) -> Bool) -> Bool` and `all_list(values: List[T], f: fn(T) -> Bool) -> Bool` call the function once per item in order (`any_list` and `all_list` stop at the first deciding answer). A `Result` returned from the function is an ordinary value, so `map_list(xs, parse)` with `parse: fn(Int) -> Result[Int, Text]` gives a `List[Result[Int, Text]]`; a runtime error inside the function carries the callee's span first, then the builtin's call site. Each call is charged as a normal call. `sort_by`, `sort_by_int_key`, `merge_sorted_by_int_key` and `parallel_map` also take function values. A function of the wrong shape is `E_TYPE_ARGUMENT`.
- Logging (artifact format 70): `std:log` writes one JSON object per line to a file. `log_open(root: Text, level: Text) -> Result[Logger, StdError]` returns a `Logger` value holding the log file path (`root`, inside a granted file root, created if missing, appended to) and the minimum level; there is no global logger. Levels are `debug` < `info` < `warn` < `error`; an unknown level is `E_LOG_LEVEL`, a path outside the file grant is the file error `R_HOST_DENIED`, and an empty level takes `[log] level` from `guion.toml` (`info` when absent; any other value or key under `[log]` is a manifest error). `log_debug`, `log_info`, `log_warn` and `log_error(logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]` write `{"level":..,"msg":..,<fields in sorted key order>}`; a field named `ts`, `level` or `msg` is written as `field.ts`, `field.level` or `field.msg`. These never read the clock, so the record has no `ts` and its schema does not depend on grants. `log_info_at(logger, instant, msg, fields)` puts `"ts"` first from a caller-supplied `Instant`; `log_info_now(logger, msg, fields)` reads the clock and so carries the effect `clock.read`. Effects are enforced when an operation runs, not before the program starts: without the clock grant `log_info_now` fails with `R_CLOCK_DENIED` at the call and writes nothing, and `guion inspect --json` reports `clock_grant.required_for_entry`. A record below the logger's level returns `Ok` without reading or formatting its fields. Field values are `Json`, so newline, quote, NUL and other control characters are escaped and a record is always one line; a lone surrogate cannot reach a field because `json_parse` rejects it. Two instructions, `LogAppend` and `LogDefaultLevel`, are new; artifacts below format 70 that use them are rejected with `E_ARTIFACT_VERSION`.
- Compression and archives (artifact format 71): `std:compress` has `gzip_compress(data: Bytes) -> Bytes` and `zlib_compress(data: Bytes) -> Bytes`, `gzip_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]` and `zlib_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]`, and the streamed file forms `gzip_compress_file(source: Text, destination: Text) -> Result[Int, StdError]` (the compressed size) and `gzip_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]` (the decompressed size); the file forms need the file-read and file-write grants (effects `filesystem.read` and `filesystem.write`), follow the `std:fs` path rules, stream through 64 KiB buffers and write the destination through a sibling temporary file renamed on success. Every inflate has an output ceiling: `max_output` for the in-memory forms, capped by `[runtime] decompress_limit_bytes` (default 1 GiB, a positive integer in `guion.toml`), which is the only ceiling of the file and tar forms. Output past the ceiling is `E_COMPRESS_LIMIT` after at most the ceiling has been produced, never a crash or an unbounded allocation; a negative `max_output` is `E_COMPRESS_ARGUMENT`; short or empty input is `E_COMPRESS_TRUNCATED`; a bad header, checksum or deflate data is `E_COMPRESS_CORRUPT`. A gzip input may hold several members and the output is their concatenation (the ceiling counts them together); bytes after the last gzip member that do not begin another member (zero padding included), or after a zlib stream, are `E_COMPRESS_TRAILING_DATA`, never ignored. `std:tar` has `tar_write(directory: Text, archive: Text) -> Result[Int, StdError]`, `tar_read(archive: Text, destination: Text) -> Result[Int, StdError]` and `tar_list(archive: Text) -> Result[List[Text], StdError]`. `tar_write` archives the directory's contents with names relative to it, sorted, with fixed metadata (so the same tree gives the same archive), gzip-compressed when the archive name ends in `.gz` or `.tgz` (what `tar -tzf` reads) and plain otherwise; a symbolic link in the tree, or an archive path inside the directory, is `E_TAR_UNSAFE_PATH`. `tar_read` and `tar_list` detect gzip by its magic number. `tar_read` applies the `std:fs` confinement rules to every entry: an absolute name, a `..` component, or a link whose target is absolute or contains `..` is `E_TAR_UNSAFE_PATH`, device and FIFO entries are `E_TAR_UNSUPPORTED_ENTRY`, and a damaged archive is `E_TAR_CORRUPT`; entries before a refused one stay extracted. The bytes extracted and inflated are capped by the same ceiling. The crates behind it are `flate2` (its pure-Rust `miniz_oxide` backend) and `tar`, in the runtime only; the browser VM gains nothing. New instructions `GzipCompress`, `GzipDecompress`, `ZlibCompress` and `ZlibDecompress` and `Fs` function codes 13 to 17; artifacts below format 71 that use them are rejected with `E_ARTIFACT_VERSION`.
- Standard input (artifact format 77): `std:io` has `stdin_read_line() -> Result[Option[Text], StdError]` and `stdin_read_all() -> Result[Bytes, StdError]`, which read the program's own standard input. `stdin_read_line` returns the next line without its `\n` or `\r\n` as `Some(line)`, and `None` at the end of input; a final line with no terminator is returned. A line longer than `[runtime] stdin_line_limit_bytes` (a positive integer in `guion.toml`, default 1048576, counted without the line ending) is `E_STDIN_LINE_LIMIT` and a line that is not UTF-8 is `E_STDIN_UTF8`; either one consumes the whole offending line, so the next call reads the line after it. A failing read is `E_STDIN_READ`. `stdin_read_all` returns everything left as raw `Bytes`, at most `[runtime] max_file_bytes`; more is `E_STDIN_LIMIT`. Both calls wait for input or for the stream to close, share one buffered stream (a line read and a later `stdin_read_all` never read a byte twice), need no grant, and are reported by `guion inspect` as the effect `process.stdin`. `guion run --record` keeps what was read, so `--replay` needs no stdin. The browser VM refuses both with `R_HOST_UNSUPPORTED`.
- Pure crypto (format 78 to 87; format 82 adds `dagcbor_encode` to `std:encoding`): `std:crypto` adds SHA-512 and SHA3-512 and, from format 79, `crypto_rsa_verify`, `crypto_ecdsa_p256_verify`, `crypto_x509_rsa_public_key`, `crypto_pem_decode` and `crypto_bls12381_verify_g1` and, from format 81, drand timelock encryption in age format (`crypto_tlock_encrypt`, `crypto_tlock_decrypt`, `crypto_tlock_round`) and, from format 84, `crypto_tlock_chain_hash` and `crypto_x509_verify_issued_by` (one X.509 issuer link: RSA PKCS#1 v1.5 or PSS, ECDSA P-256 or P-384, SHA-256, SHA-384 or SHA-512; any other algorithm is `E_X509_ALG`) and, from format 85, `crypto_x509_dns_names` and `crypto_x509_validity` and, from format 86, pure Ed25519 as in RFC 8032: `crypto_ed25519_public_key(seed)`, `crypto_ed25519_sign(seed, message)` (deterministic; the 32-byte seed comes from `crypto_random_bytes(32)`) and `crypto_ed25519_verify(public_key, message, signature)` (strict: small-order keys and non-canonical `R` or `S` are `Ok(false)`; a wrong length or a key that is not a curve point is `E_CRYPTO_INPUT`) and, from format 87, RFC 3161 trusted timestamps: `crypto_tsa_request(digest, nonce)` (a DER request for a 64-byte SHA-512 digest and an optional nonce of at most 32 bytes whose first byte is 0x01 to 0x7f; `E_TSA_DIGEST`, `E_TSA_NONCE`), `crypto_tsa_response_token(response)` (the token of a granted response; a refusal is `E_TSA_STATUS`, an unreadable one `E_TSA_FORMAT`), `crypto_tsa_verify(token, digest, tsa_cert, issuer_cert) -> Result[Option[TsaToken], StdError]` (`Some` only for a token of this digest signed by exactly the pinned TSA certificate, issued by the pinned issuer, with the `timeStamping` key usage and valid at the token's `genTime`; otherwise `None`; `E_TSA_ALG` for an algorithm or TSA key outside RSA PKCS#1 v1.5, RSA-PSS and ECDSA P-256 or P-384 with SHA-256, SHA-384 or SHA-512; `E_TSA_DIGEST` for a digest that is not 64 bytes) and `crypto_tsa_certificates(token)`, with `record TsaToken: gen_time_ms, accuracy_ms, serial, policy, nonce` (`Result[_, StdError]`; a bad signature is `Ok(false)`). No grant.
- Bit operations and visible errors (artifact format 83; any width and eight more functions from format 111): `int_and`, `int_or`, `int_xor`, `int_shift_left` and `int_shift_right`, each `(Int, Int) -> Int`, take any `Int` with Python's meaning (an infinite two's-complement bit string: `-1 & x == x`, a right shift floors, a left shift does not wrap) and ride on the `Codec` instruction, codes 15 to 19; they run in the browser VM too. A shift count is 0 to 65536, else `R_SHIFT_RANGE`; a result past the integer digit limit is `R_INTEGER_LIMIT`. Format 111 adds `int_not(v)`, `int_bit_length(v)`, `int_bit_count(v)` (popcount of the magnitude), `int_to_unsigned(v, bits)` (`v` mod 2^bits), `int_to_signed(v, bits)`, `int_shift_right_logical(v, count, bits)`, `int_rotate_left(v, count, bits)` and `int_rotate_right(v, count, bits)` (codes 25 to 32), with a width `bits` of 1 to 65536 (else `R_SHIFT_RANGE`). An artifact below format 83 that uses the first five, or below 111 that uses the new ones, is `E_ARTIFACT_VERSION`. `StdError` (declared in `std:http_types`, no format change) is visible wherever a standard-library module returns it: each such module has `pub import "std:http_types"`, as `std:http` always did, so `import "std:crypto"` is enough to write `StdError` in a signature (`import "std:types"` still works, and importing it through two routes is not a clash). `std:types` still holds `std_error(code, message)`.
- Request and response values: `std:http_response` (no format change) holds `Header`, `Request`, `Response`, `Body` and `Stream` values with the constructors and accessors listed in the signatures below; a header name that is not an HTTP token or a value with a control character other than tab is refused with `E_HTTP_HEADER_INVALID`. `Request` has a seventh field `peer: Text` (artifact format 90): the client's address as `host:port`, an IPv6 host in brackets (`[::1]:4000`), and empty when unknown; `request_new` sets it to `""`. `std:http_server` adds `http_request_value(request) -> Result[Request, HttpFailure]` (which fills `peer` from the connection), `http_server_peer(request: HttpServerRequest) -> Result[PeerAddress, StdError]` and `http_server_send_response(request, response) -> Result[Unit, HttpFailure]`, so a handler `fn(Request) -> Result[Response, HttpFailure]` names no socket. Details are in `docs/reference.md`. No new function names a handle type.
- Cookies: `std:cookie` (no format change): `cookie_parse(header) -> Map[Text, Text]` never fails (malformed pairs dropped, values percent-decoded, first repeat wins). `Cookie(name, value, http_only, secure, same_site, path, domain, max_age: Option[Int], expires: Option[Instant])` comes from `cookie_new` (HttpOnly, `SameSite=Lax`, Secure off) and the setters `cookie_http_only`, `cookie_secure`, `cookie_same_site`, `cookie_path`, `cookie_domain`, `cookie_max_age`, `cookie_expires`; `cookie_serialize`, `cookie_parse_set` and `response_add_cookie(response, c)` finish the round trip. Bad names, attributes or a negative `Max-Age` are `E_COOKIE_*` `HttpFailure` values; `SameSite=None` without `Secure` is `E_COOKIE_SAMESITE_NONE_NEEDS_SECURE` at run time.
- Request bodies: `std:http_body` (no format change): `form_parse` and `multipart_parse` with exact `BodyLimits` (over is a 413 naming the limit); uploads get random names under a caller root, never the client name.
- YAML (artifact format 72): `std:yaml` has `yaml_parse(text: Text) -> Result[Json, StdError]`, a read-only reader for a small subset of YAML, written for configuration files such as CI workflows, Docker Compose files and Kubernetes manifests; there is no writer, and `std:toml` and `std:json` cover output. It reads one document: block mappings and block sequences, plain, single-quoted and double-quoted scalars, literal `|` and folded `>` block scalars (with the `+`/`-` chomping and indentation-digit indicators), flow sequences and mappings, comments, and nesting up to 64 levels, with an optional leading `---` and trailing `...`. Mapping keys are always text. A plain scalar is text except the lowercase `true` and `false` (booleans), `null` and `~` (null), and an integer or decimal that reads back unchanged (`42`, `-7`, `2.75`); `NO`, `yes`, `on`, `Null` and `1.10` (which would lose a digit as a number) stay text, as do `007`, `1e3`, `0x1F` and integers beyond 64 bits, and every quoted scalar is text. Anchors, aliases, tags, the merge key `<<`, complex `?` keys, directives and multi-document streams are rejected with `YAML_UNSUPPORTED`, the message naming the feature, and no partial value is returned. Other errors are `YAML_SYNTAX` (bad indentation, a tab used for indentation, an unterminated quote or flow collection, an invalid escape), `YAML_DUPLICATE_KEY` and `YAML_LIMIT`; every error carries the 1-based `line` and `column` in its `StdError`. The reader needs no grant and is a single new instruction, `YamlParse`; artifacts below format 72 that use it are rejected with `E_ARTIFACT_VERSION`, and formats 14 through 71 still load.
- INI is declined. `std:toml` reads and writes the same kind of configuration better, INI is a declining format whose dialects (comment characters, quoting, repeated keys, sections without values) cost more to pin down than they repay, and no measured task class needs it. The decision is recorded here so it is not reopened without new evidence of such a task.
- zstd, Snappy and LZ4 (artifact format 96): `std:compress` has `zstd_compress(data: Bytes) -> Bytes` and `zstd_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]`, and the same pair for `snappy` (the raw block format) and `lz4` (the raw block format, as Parquet's `LZ4_RAW`). Each decompressor stops at `max_output`, capped by `[runtime] decompress_limit_bytes`, with `E_COMPRESS_LIMIT`; `E_COMPRESS_ARGUMENT`, `E_COMPRESS_TRUNCATED` and `E_COMPRESS_CORRUPT` are as for gzip, and the zstd decoder reads concatenated frames, skips skippable frames, checks a frame's checksum and reports bytes after the last frame as `E_COMPRESS_TRAILING_DATA`. New instructions `ZstdCompress`, `ZstdDecompress`, `SnappyCompress`, `SnappyDecompress`, `Lz4Compress` and `Lz4Decompress` (opcode tags 239 to 244) are pure and run in the browser VM; artifacts below format 96 that use them are rejected with `E_ARTIFACT_VERSION`.
- zstd levels, dictionaries, parallel and long modes and files (artifact format 97): `std:compress` has `zstd_compress_level(data, level)` (levels 1 to 19, `E_COMPRESS_ARGUMENT` otherwise), `zstd_train_dictionary(samples, size)`, `zstd_compress_with_dictionary(data, dictionary, level)`, `zstd_decompress_with_dictionary(data, dictionary, max_output)`, `zstd_compress_parallel(data, level, workers)` (the bytes do not depend on `workers`; it needs the allowance `parallel_map` needs, `R_PARALLEL_LIMIT` otherwise), `zstd_compress_long(data, level, window_log)`, `zstd_decompress_window(data, max_output, max_window_log)`, `zstd_compress_file(source, destination, level)` and `zstd_decompress_file(source, destination)`, all returning `Result[..., StdError]`. `zstd_compress` writes level 3. A frame that names a dictionary and is read without it, or with another, is `E_COMPRESS_CORRUPT`; a window over 2^27 bytes is refused by every reader but `zstd_decompress_window`. The new instruction is `Zstd` (opcode tag 250, one function-code byte) and the file functions are `FsOpZstdCompressFile` and `FsOpZstdDecompressFile` (filesystem codes 26 and 27); artifacts below format 97 that use them are rejected with `E_ARTIFACT_VERSION`. The file functions are native only.
- Brotli (artifact format 98): `std:compress` has `brotli_compress(data: Bytes) -> Bytes` (quality 11, 4 MiB window), `brotli_compress_level(data, quality, window_log)` (quality 0 to 11, window 10 to 30, `E_COMPRESS_ARGUMENT` otherwise), `brotli_decompress(data, max_output)` (windows up to 2^24), `brotli_decompress_window(data, max_output, max_window_log)`, `brotli_compress_file(source, destination, quality)` and `brotli_decompress_file(source, destination)`, all but the first returning `Result[..., StdError]`, with the errors `E_COMPRESS_LIMIT`, `E_COMPRESS_ARGUMENT`, `E_COMPRESS_TRUNCATED`, `E_COMPRESS_CORRUPT` and `E_COMPRESS_TRAILING_DATA`. The new instruction is `Brotli` (opcode tag 251, one function-code byte) and the file functions are `FsOpBrotliCompressFile` and `FsOpBrotliDecompressFile` (filesystem codes 28 and 29); artifacts below format 98 that use them are rejected with `E_ARTIFACT_VERSION`. The file functions are native only.
- Deflate, zip and tar (artifact format 99): `std:compress` has `gzip_compress_level(data, level)`, `zlib_compress_level(data, level)` and `deflate_compress(data, level)` (level 0 to 9 or -1 for 6, `E_COMPRESS_ARGUMENT` otherwise, each `Result[Bytes, StdError]`), `deflate_decompress(data, max_output)` for a raw stream, `crc32(data)` and `adler32(data)` as `Int`, `crc32_update(crc, data)` and `adler32_update(adler, data)`, and `gzip_compress_file_level(source, destination, level)`; `gzip_compress` and `zlib_compress` stay at level 6. `std:zip` has `zip_list(archive) -> Result[List[ZipEntry], StdError]`, `zip_read_entry(archive, name, max_output)`, `zip_extract(archive, destination)`, `zip_write(directory, archive, level)`, `zip_write_entries(archive, entries: List[ZipInput], level)`, the in-memory `zip_list_bytes`, `zip_read_entry_bytes`, `zip_extract_bytes` and `zip_pack`, and `_password` forms for traditional zip encryption; the errors are `E_ZIP_FORMAT`, `E_ZIP_UNSUPPORTED`, `E_ZIP_PATH`, `E_ZIP_PASSWORD`, `E_ZIP_CRC`, `E_ZIP_NOT_FOUND` and `E_ZIP_LIMIT`. `std:tar` adds `tar_write_compressed(directory, archive, compression, level)`, `tar_read_compressed(archive, destination, compression)` and `tar_list_compressed(archive, compression)` for gzip, zstd and Brotli archives. See `docs/reference.md`.
- bzip2 and xz (artifact format 100): `std:compress` has `bzip2_compress(data)`, `bzip2_compress_level(data, level)` (1 to 9, -1 for 9) and `bzip2_decompress(data, max_output)`, `xz_compress(data)`, `xz_compress_preset(data, preset, extreme, check)`, `xz_compress_filters(data, filters, check)`, `xz_decompress(data, max_output)`, `xz_decompress_memlimit(data, max_output, memlimit)`, `lzma_alone_compress(data, preset, extreme)`, `lzma_alone_compress_filters(data, filters)`, `lzma_alone_decompress(data, max_output, memlimit)`, `lzma_raw_compress(data, filters)`, `lzma_raw_decompress(data, filters, max_output, memlimit)`, `lzma_is_check_supported(check)` and the file forms of each. They are Guion's own, in safe Rust, with no outside library; the encoder's presets follow xz 5.x (dictionary, lc, lp, pb, mode, nice length and match finder per preset, and the extreme flag) and the delta and BCJ filters (x86, powerpc, ia64, arm, armthumb, sparc, arm64, riscv) read and write. A bad level, preset, check or filter chain is `E_COMPRESS_ARGUMENT`; a filter, check or option this build does not offer is `E_COMPRESS_UNSUPPORTED`; a stream that would need more memory than the limit is `E_COMPRESS_MEMLIMIT`; the decompressors give `E_COMPRESS_LIMIT`, `E_COMPRESS_TRUNCATED`, `E_COMPRESS_CORRUPT` and `E_COMPRESS_TRAILING_DATA` as the other codecs do. `std:zip` reads and writes bzip2 and LZMA entries (`zip_write_method`, `zip_pack_method`), and `std:tar` reads and writes `"bzip2"` and `"xz"` archives.
- Parquet (artifact format 96; nested columns, bytes columns, LZO and encryption at format 112): `std:parquet` declares `record ParquetColumn` (the fields of `CsvColumn`, with `kind` one of `"i64"`, `"f64"`, `"bool"`, `"text"`, `"timestamp"`, `"bytes"`, `"list"`, `"struct"` or `"map"`, where a timestamp is microseconds since the epoch in `ints`, and with `offsets: Array[i64]`, `data: Bytes` and `children: List[ParquetColumn]` for the four newer kinds), `record ParquetField` (`name`, `physical`, `logical`, `kind`, `optional`, `nested`) and `record ParquetKeys` (`footer_key`, `footer_key_metadata`, `column_names`, `column_keys`, `column_metadata`, `aad_prefix`, `algorithm`, `plaintext_footer`, `store_aad_prefix`, built with `parquet_keys_none()`, `parquet_keys(footer_key)` and the `parquet_keys_with_*`, `parquet_keys_ctr` and `parquet_keys_plaintext_footer` functions), and has `parquet_schema(path: Text) -> Result[List[ParquetField], StdError]`, `parquet_rows(path: Text) -> Result[Int, StdError]`, `parquet_read_columns(path: Text, columns: List[Text]) -> Result[List[ParquetColumn], StdError]`, `parquet_read_columns_bytes(data: Bytes, columns: List[Text]) -> Result[List[ParquetColumn], StdError]` and `parquet_write_columns(path: Text, columns: List[ParquetColumn], codec: Text) -> Result[Int, StdError]`, each also with a `_with` form that takes a `ParquetKeys` last (for an encrypted file, or to write one). The ten native operations `native_parquet_schema`, `native_parquet_rows`, `native_parquet_read_columns`, `native_parquet_read_columns_bytes` and `native_parquet_write_columns` (instructions `ParquetSchema`, `ParquetRows`, `ParquetReadColumns`, `ParquetReadColumnsBytes` and `ParquetWriteColumns`, tags 245 to 249, with the eight-field `ParquetColumn` and no keys) and their `_keyed` forms (instruction `Parquet`, tag 254 group 16, format 112) return `FileError` values that the module turns into `StdError`; reading needs the file-read grant (effect `filesystem.read`), writing the file-write grant (`filesystem.write`), and the browser VM answers `R_HOST_UNSUPPORTED`. The file is read one row group at a time; a text column is merged into one dictionary in order of first appearance; allocations are charged to `allocation_limit_bytes` and a page that decompresses past `decompress_limit_bytes` is `E_COMPRESS_LIMIT`. The conversions, the codecs (none, Snappy, gzip, zstd, Brotli, `LZ4_RAW`, Hadoop `LZ4`, LZO), the encodings, the encryption layouts and the error codes `E_PARQUET_FORMAT`, `E_PARQUET_UNSUPPORTED`, `E_PARQUET_VALUE`, `E_PARQUET_COLUMN`, `E_PARQUET_ARGUMENT`, `E_PARQUET_SHAPE` and `E_PARQUET_KEY` are in `docs/reference.md` and the header of `language/stdlib/parquet.gu`.
- Frames round 2 (artifact format 113): the `Frames` instruction (tag 254, group 17) carries thirteen operations. `std:time` gains `time_local_datetime(instant, zone)` and `time_zone_offset(instant, zone)` (an IANA name or a fixed offset; pure, and the browser VM runs them), `time_parse_timestamps(values: List[Text], format: Text) -> Result[TimestampBatch, TimeError]` (one compiled format over a whole list, with `micros: Array[i64]`, `ok: Array[bool]`, `first_error`, `error_code` and `error_message`), `format_instant_with(instant, format, zone)` (strftime directives `%Y %y %m %d %e %H %I %p %M %S %f %j %w %u %a %A %b %B %z %F %T %D %R %%`), and `parse_timestamp_with` reads the strptime directives `%Y %y %m %d %e %H %I %M %S %f %j %U %W %w %u %G %V %p %b %B %a %A %z %Z %c %x %X %%` by the same reader. `std:compress` gains `lz4_frame_compress(data)` and `lz4_frame_decompress(data, max_output)` for the LZ4 frame format (pure; checksums checked; skippable and concatenated frames read). `std:csv` gains `csv_read_columns_with(path, options)`, `csv_read_columns_bytes(data, options)` (pure; the browser VM runs it), `csv_open_columns(path, options)` and `csv_next_columns(reader, rows)`, with the options `sep`, `quotechar`, `doublequote`, `escapechar`, `quoting`, `comment`, `lineterminator`, `skipinitialspace`, `skip_blank_lines`, `header`, `names`, `usecols`, `usecols_index`, `skiprows`, `skiprows_lines`, `skipfooter`, `nrows`, `na_filter`, `keep_default_na`, `na_values`, `true_values`, `false_values`, `thousands`, `decimal`, `encoding`, `encoding_errors`, `kind.NAME`, `default_kind` and `on_bad_lines` (an option that is not listed is `E_CSV_OPTION`; the others `R_CSV_MALFORMED`, `R_FILE_UTF8`, `E_CSV_VALUE` and `E_CSV_EMPTY`). `std:parquet` gains `parquet_row_groups(path)` (each row group's rows, size and, for each flat column, its null count and minimum and maximum) and `parquet_read_columns_groups(path, columns, groups)`, each with a `_with` form taking `ParquetKeys`. `std:fs` gains `fs_write_bytes(writer, data)`. The file operations need the file grants and the browser VM answers `R_HOST_UNSUPPORTED` for them. See `docs/reference.md`.
- Frames windows and time series (artifact format 114): seven array functions (`array_rolling_min`, `array_rolling_max`, `array_rolling_quantile`, `array_rolling_moments`, `array_ewm`, `array_calendar`, `array_select`), all pure and run by the browser VM, for the rolling and exponentially weighted windows, calendar parts and order statistics of the frames package.
- Frames JSON reader and row writer (artifact format 115): `native_json_read_columns(data: Bytes, options: Map[Text, Text]) -> Result[List[Record[CsvColumn]], FileError]` reads a JSON array of objects, or JSON lines (option `lines` `true`, option `nrows`), into typed columns (kind `json` for nested or mixed values) and gives an `Err` for malformed, over-deep (128 levels), duplicate-key or non-UTF-8 input; `native_render_rows(ints: List[Array[i64]], floats: List[Array[f64]], flags: List[Array[bool]], entries: List[List[Text]], texts: List[Text]) -> Text` writes rows of columns as one text for the frames package's CSV and JSON writers. Both are pure and run by the browser VM.
- Frames binary readers (artifact format 115): `native_bytes_gather(data: Bytes, start: Int, stride: Int, width: Int, rows: Int, reverse: Bool) -> Result[Bytes, StdError]` gathers the `width` bytes at `start + i * stride` of each row (each value's bytes reversed with `reverse`, to read big-endian numbers with `array_*_from_bytes`) and `native_bytes_text_column(data: Bytes, offsets: Array[i64], encoding: Text, trim: Int) -> Result[TextMapping, StdError]` reads the text between successive offsets as a dictionary and codes (`trim` 0 none, 1 trailing NULs, 2 trailing spaces and NULs, 3 from the first NUL). A range outside the bytes, a negative or overflowing number, bytes that are not in the encoding or a result over the allocation limit is an `Err` (`E_BYTES_RANGE`, `E_BYTES_LIMIT`, `E_ENCODING_INVALID`), never a fault. Both are pure and run by the browser VM.
- Frames SAS readers (artifact format 115): `native_sas_expand(data: Bytes, ats: Array[i64], sls: Array[i64], row_length: Int, how: Int) -> Result[Bytes, StdError]` expands the rows of a SAS data set that are held in data subheaders (subheader `i` is `sls[i]` bytes at `ats[i]`; one as long as a row is the row; `how` 1 SASYZCRL, 2 SASYZCR2) to `row_length` bytes each, and `native_sas_pages(data: Bytes, header_length: Int, page_length: Int, bit_offset: Int, int_len: Int, ptr_len: Int, flags: Int) -> Result[Array[i64], StdError]` walks the pages of a `.sas7bdat` file (`flags` bit 0 little-endian, bit 1 64-bit) and lists each page's metadata and data subheaders. A place outside the bytes, a command cut short, a copy from before a row's start, a row of the wrong length, a subheader outside its page or of no known kind or a result over the allocation limit is an `Err` (`E_SAS_ROW`, `E_SAS_PAGE`, `E_BYTES_LIMIT`), never a fault. Both are pure and run by the browser VM.
- Frames binary writers and float checks (artifact format 115): `native_f64_nonfinite_rows` (`(data: Bytes, width: Int) -> Array[i64]`, the 0-based rows of 4-byte or 8-byte little-endian floats that hold a NaN or an infinity, in order; another width or a partial value gives an empty array), `native_bits_unpack` (`(data: Bytes, count: Int) -> Array[bool]`, the first `count` bits, least significant bit of each byte first; a `count` that is negative or beyond the bits gives an empty array), `native_bits_pack` (`(flags: Array[bool]) -> Bytes`, the flags packed least significant bit first and padded with zero bits) `native_f64_finite_flags` (`(data: Bytes, width: Int) -> Array[bool]`, whether each 4-byte or 8-byte little-endian float is finite; another width or a partial value gives an empty array), `native_f64_infinite_rows` (`(data: Bytes, width: Int) -> Array[i64]`, the 0-based rows of 4-byte or 8-byte little-endian floats that hold an infinity, in order; a NaN is not one; another width or a partial value gives an empty array), `native_f64_blank` (`(data: Bytes, width: Int) -> Bytes`, the bytes with every NaN and infinity of 4-byte or 8-byte little-endian floats set to zero; another width or a partial value gives the bytes as they are) and `native_bytes_expand` (`(data: Bytes, offsets: Array[i64], codes: Array[i64]) -> Result[Bytes, StdError]`, the bytes `data[offsets[c]..offsets[c + 1]]` of each code `c`, one after another; a code outside the offsets, offsets that decrease or lie outside `data`, or a result over the allocation limit is an `Err` (`E_BYTES_RANGE`, `E_BYTES_LIMIT`)). All nine are pure and run by the browser VM.
- Frames ORC kernels (artifact format 116, codes 36 to 46): `native_orc_rle_decode(data: Bytes, count: Int, mode: Int) -> Result[Array[i64], StdError]` reads `count` integers of an ORC integer run-length stream (`mode` bit 0 run-length version 2, bit 1 signed), `native_orc_byte_rle_decode(data: Bytes, count: Int) -> Result[Bytes, StdError]` reads `count` bytes of a byte run-length stream, `native_orc_rle_encode(values: Array[i64], mode: Int) -> Bytes` writes version 2 (`mode` bit 1 signed), `native_orc_byte_rle_encode(data: Bytes) -> Bytes` and `native_orc_bool_encode(flags: Array[bool]) -> Bytes` (flags packed most significant bit first, then byte run-length encoded) write the other streams, and `native_orc_decimals_decode(data: Bytes, scales: Array[i64], scale: Int, precision: Int) -> Result[Bytes, StdError]` and `native_orc_decimals_encode(data: Bytes) -> Result[Bytes, StdError]` convert the zigzag varints of a decimal column to and from 16-byte little-endian two's-complement values (each rescaled from its own scale to `scale`, and checked against `precision`), and `native_orc_bloom_build(mode: Int, ints: Array[i64], data: Bytes, offsets: Array[i64], bits: Int, hashes: Int) -> Result[Bytes, StdError]` builds the bit set of an ORC bloom filter (a multiple of 64 `bits`, `hashes` hash functions) of the integers (`mode` 0) or the byte strings between successive `offsets` (`mode` 1), and `native_orc_decimals_range(data: Bytes, scale: Int) -> Result[Bytes, StdError]` gives the smallest and largest 16-byte decimal as texts joined by a line feed. `native_orc_spread_i64(values: Array[i64], valid: Array[bool]) -> Result[Array[i64], StdError]` and `native_orc_spread_f64(values: Array[f64], valid: Array[bool]) -> Result[Array[f64], StdError]` lay the values of a column with missing entries over every row (the next value where the flag is set, zero where it is not; values and set flags that are not as many are an `Err` of `E_ORC_STREAM`). A stream that cannot hold the count it is asked for (checked before anything is allocated), a run cut short, a patch outside its run, or a decimal that loses digits or has more than `precision` digits is an `Err` (`E_ORC_STREAM`, `E_ORC_DECIMAL`, `E_BYTES_LIMIT`), never a fault. All nine are pure and run by the browser VM.
- Frames HDF5 filter kernels (artifact format 116, codes 47 to 52): `native_lzo_decompress(data: Bytes, size: Int) -> Result[Bytes, Record[StdError]]` (one LZO1X stream into exactly `size` bytes; the HDF5 filter 305 PyTables writes) and `native_blosc_decompress(data: Bytes, size: Int) -> Result[Bytes, Record[StdError]]` (a Blosc 1 chunk or a Blosc 2 frame, with the BloscLZ, LZ4, zlib and Zstandard codecs and the byte and bit shuffles, into exactly `size` bytes) and `native_lzf_decompress(data: Bytes, size: Int) -> Result[Bytes, Record[StdError]]` (one LZF stream, liblzf's format and the HDF5 filter 32000 that h5py writes, into exactly `size` bytes) and `native_pickle_texts(data: Bytes) -> Result[Record[TextMapping], Record[StdError]]` (the items of a pickled numpy object array whose items are all texts or `None`, as codes with the shape of the array, -1 for `None`, and the distinct texts; nothing in the pickle is run or resolved, and a pickle of any other shape is `E_PICKLE_SHAPE` for the caller to read in full). Data that ends early, an out-of-range match, block or split, an unknown codec or a result of another size is an `Err` (`E_LZO_DATA`, `E_BLOSC_DATA`, `E_LZF_DATA`); a size over the allocation limit is `E_BYTES_LIMIT`. Pure; the browser VM runs both. The HDF5 writer adds two more (codes 51 and 52, same format): `native_lzo_compress(data: Bytes) -> Result[Bytes, Record[StdError]]` (one LZO1X stream that `native_lzo_decompress` and the LZO library read back) and `native_blosc_compress(data: Bytes, typesize: Int, level: Int, codec: Int, shuffle: Bool) -> Result[Bytes, Record[StdError]]` (one Blosc 1 chunk, the HDF5 filter 32001; `codec` is Blosc's compressor code, 0 BloscLZ, 1 LZ4, 2 LZ4HC written as LZ4, 3 Snappy, 4 zlib, 5 Zstandard; `level` 1 to 9; a code or level outside those is `E_BLOSC_ARGUMENT`; the chunk is a valid stream for the Blosc library, not the exact bytes it would write). Pure; the browser VM runs both. File operations, codes 53 and 54 (same format): `native_file_create_piece(path: Text) -> Result[FileWriter, FileError]` makes the piece file of a write: a new, empty file `NAME.part` and 48 random bits beside the file `path` names, opened for writing. A symbolic link at `path` (a chain of links, relative targets, a link whose target is not there yet, which a write then makes) is resolved to the file it leads to, which is where the piece is made and what `native_file_finish_piece` replaces; the link stays a link, and a loop is an `Err`. The resolved file must lie in the granted file root, as every write must (`R_HOST_DENIED` otherwise). The piece is created exclusively (`O_CREAT | O_EXCL`; a taken name is retried) with the mode of the file that is there from its first byte (the descriptor is set to exactly that mode), or `0666` less the umask when there is none, never wider than the file. `native_file_finish_piece(writer: FileWriter, keep: Bool) -> Result[Unit, FileError]` ends it: with `keep` the writer is flushed and closed, the name is checked to still be the file that was made (device and inode; otherwise it is left alone and the call is an `Err`) and the piece is renamed over the file; without `keep` the writer is closed and the piece is removed. Both need the file-write grant; the browser VM does not run them. Code 55 `native_pickle_texts_range(path, start, length)` is the same for a byte range of a file (read grant).
- Showing values (artifact format 117): `print` and `eprint` show an enum value as written (`Circle(3)`, `Dot`) at any depth. `to_text(value)` gives that text. An f-text hole takes any printable value and an optional format, `{value:[[fill]align][sign][0][width][,][.Nf][type]}`, with a bad one `E_FSTRING_FORMAT`. `format_float`, `text_repeat`, `text_pad_left` and `text_pad_right` are built in; a function of the program with one of these names or `to_text` replaces it. A failed `assert(a == b)`, or of another comparison, evaluates each side once and reports both; `assert(condition, message)` evaluates the `Text` message only on failure.
- Frames speed round (artifact format 114): ten array functions (`array_ffill_index`, `array_bfill_index`, `array_rank`, `array_cummax`, `array_cummin`, `array_cumprod`, `array_group_median`, `array_group_nunique`, `array_hash_mix`, `array_merge_index`) and five Frames functions over text dictionaries and instants (`native_text_entry_ints`, `native_text_entry_map`, `native_text_entry_mask`, `native_text_dictionary`, `native_format_instants`), all pure and run by the browser VM; each gives what the frames package computed before in plain Guion.
- CSV into columns (artifact format 64): `csv_read_columns(path: Text, kinds: Map[Text, Text]) -> Result[List[Record[CsvColumn]], FileError]` reads a whole CSV file into typed columns and needs the `files` read capability, as `csv_open` does. `std:csv` declares `record CsvColumn` with `name: Text`, `kind: Text` (`"i64"`, `"f64"`, `"bool"` or `"text"`), `ints: Array[i64]`, `floats: Array[f64]`, `flags: Array[bool]`, `codes: Array[i64]`, `dictionary: List[Text]` and `valid: Array[bool]`. Only the storage for the column's kind has the column's length (for text, `codes` and `dictionary`); the other arrays are empty. `valid` is true where a value is present; a missing row holds 0, 0.0, false or code 0. The first record is the header; a leading UTF-8 byte-order mark is dropped and blank lines are skipped, except that in a file whose header has one column a blank line is a missing value; fields are split and quoted exactly as `csv_next` does, and a record with the wrong number of fields fails with `R_CSV_MALFORMED` and its line. A column not named in `kinds` takes the first of `i64`, `f64`, `bool`, `text` that holds every present value: `i64` is an integer within the i64 range (a larger one makes the column `f64`), `f64` is what `text_parse_float` accepts, `bool` is exactly `true` or `false`, and a column with no present value is `text`. An unquoted empty field is missing; a quoted empty field (`""`) is missing in a numeric or `bool` column and is the empty text in a `text` column, and does not force a column to `text`. `kinds` fixes a column's kind by name; a value that does not fit fails with `E_CSV_VALUE`, its line and 1-based column, and the message ``column `NAME`: `VALUE` is not KIND``; a name in `kinds` that is not in the header, or an unknown kind, fails with `E_CSV_VALUE` on line 1. Text codes are dense, in first-seen order. The file is streamed and is not checked against `max_file_bytes`; each record is held to that limit, and every array, list and text produced, including transient buffers, is charged to the allocation budget. `csv_open`, `csv_next` and `file_open_lines` stream the same way and no longer check the whole file against `max_file_bytes`; `read_text`, `read_bytes` and other whole-file reads still do. An `R_ALLOCATION_LIMIT` message ends with the setting that raises it, `allocation_limit_bytes` under `[runtime]` in `guion.toml`.
- Runtime and compile errors preserve source spans. Format-17 artifacts add Bytes values and byte file operations; format-18 artifacts add source-level Python keyword calls; format-19 artifacts add HTTP GET and `HttpError`; format-38 artifacts add byte HTTP; format-39 artifacts add explicitly granted clock access; format-16 metadata carries source and dependency-lock provenance; format-15 metadata and format-14 artifacts remain readable. Runtime combines recorded ceilings with host policy by taking the stricter value. The bytecode is an implementation detail apart from the versioned artifact boundary.

## Builtin signatures

```text
Err($E) -> Result[$T, $E]
Ok($T) -> Result[$T, $E]
Some($T) -> Option[$T]
all_list(List[$T], fn($T) -> Bool) -> Bool
any_list(List[$T], fn($T) -> Bool) -> Bool
args() -> List[Text]
args_from(Int) -> List[Text]
array_abs(Array[$N]) -> Array[$N]
array_acos(Array[$F]) -> Array[$F]
array_add(Array[$N], Array[$N]) -> Array[$N]
array_add_scalar(Array[$N], Elem[$N]) -> Array[$N]
array_all(Array[bool]) -> Bool
array_and(Array[bool], Array[bool]) -> Array[bool]
array_any(Array[bool]) -> Bool
array_argmax(Array[$N]) -> Int
array_argmin(Array[$N]) -> Int
array_argsort(Array[$N]) -> Array[i64]
array_asin(Array[$F]) -> Array[$F]
array_atan(Array[$F]) -> Array[$F]
array_bfill_index(Array[bool], Int, Int) -> Array[i64]
array_bool(List[Bool]) -> Array[bool]
array_bool_from_bytes(Bytes) -> Array[bool]
array_bool_full(List[Int], Bool) -> Array[bool]
array_bool_zeros(List[Int]) -> Array[bool]
array_calendar(Array[i64], Int) -> Array[i64]
array_ceil(Array[$F]) -> Array[$F]
array_clip(Array[$N], Elem[$N], Elem[$N]) -> Array[$N]
array_concat(List[Array[$A]]) -> Array[$A]
array_cos(Array[$F]) -> Array[$F]
array_cosh(Array[$F]) -> Array[$F]
array_count(Array[bool]) -> Int
array_count_by(Array[i64], Int) -> Array[i64]
array_cummax(Array[$N]) -> Array[$N]
array_cummin(Array[$N]) -> Array[$N]
array_cumprod(Array[$N]) -> Array[$N]
array_cumsum(Array[$N]) -> Array[$N]
array_div(Array[$N], Array[$N]) -> Array[$N]
array_div_scalar(Array[$N], Elem[$N]) -> Array[$N]
array_dot(Array[$N], Array[$N]) -> Elem[$N]
array_eq(Array[$A], Array[$A]) -> Array[bool]
array_eq_scalar(Array[$A], Elem[$A]) -> Array[bool]
array_equal(Array[$A], Array[$A]) -> Bool
array_ewm(Array[f64], Array[f64], Array[f64]) -> Array[f64]
array_exp(Array[$F]) -> Array[$F]
array_f32(List[Float64]) -> Array[f32]
array_f32_from_bytes(Bytes) -> Array[f32]
array_f32_full(List[Int], Float64) -> Array[f32]
array_f32_zeros(List[Int]) -> Array[f32]
array_f64(List[Float64]) -> Array[f64]
array_f64_from_bytes(Bytes) -> Array[f64]
array_f64_full(List[Int], Float64) -> Array[f64]
array_f64_linspace(Float64, Float64, Int) -> Array[f64]
array_f64_normal(Int, List[Int]) -> Array[f64]
array_f64_random(Int, List[Int]) -> Array[f64]
array_f64_zeros(List[Int]) -> Array[f64]
array_factorize(Array[$A]) -> Array[i64]
array_ffill_index(Array[bool], Int, Int) -> Array[i64]
array_filter(Array[$A], Array[bool]) -> Array[$A]
array_first_index(Array[i64], Int) -> Array[i64]
array_flatten(Array[$A]) -> Array[$A]
array_floor(Array[$F]) -> Array[$F]
array_ge(Array[$N], Array[$N]) -> Array[bool]
array_ge_scalar(Array[$N], Elem[$N]) -> Array[bool]
array_get(Array[$A], Int) -> Elem[$A]
array_get_at(Array[$A], List[Int]) -> Elem[$A]
array_group_median(Array[f64], Array[i64], Int) -> Array[f64]
array_group_nunique(Array[$N], Array[i64], Int) -> Array[i64]
array_gt(Array[$N], Array[$N]) -> Array[bool]
array_gt_scalar(Array[$N], Elem[$N]) -> Array[bool]
array_hash_mix(Array[i64], Int) -> Array[i64]
array_i16(List[Int]) -> Array[i16]
array_i16_from_bytes(Bytes) -> Array[i16]
array_i16_full(List[Int], Int) -> Array[i16]
array_i16_zeros(List[Int]) -> Array[i16]
array_i32(List[Int]) -> Array[i32]
array_i32_from_bytes(Bytes) -> Array[i32]
array_i32_full(List[Int], Int) -> Array[i32]
array_i32_zeros(List[Int]) -> Array[i32]
array_i64(List[Int]) -> Array[i64]
array_i64_from_bytes(Bytes) -> Array[i64]
array_i64_full(List[Int], Int) -> Array[i64]
array_i64_range(Int, Int, Int) -> Array[i64]
array_i64_zeros(List[Int]) -> Array[i64]
array_i8(List[Int]) -> Array[i8]
array_i8_from_bytes(Bytes) -> Array[i8]
array_i8_full(List[Int], Int) -> Array[i8]
array_i8_zeros(List[Int]) -> Array[i8]
array_join_index(Array[i64], Array[i64], Bool) -> Array[i64]
array_le(Array[$N], Array[$N]) -> Array[bool]
array_le_scalar(Array[$N], Elem[$N]) -> Array[bool]
array_log(Array[$F]) -> Array[$F]
array_log10(Array[$F]) -> Array[$F]
array_log2(Array[$F]) -> Array[$F]
array_lt(Array[$N], Array[$N]) -> Array[bool]
array_lt_scalar(Array[$N], Elem[$N]) -> Array[bool]
array_matmul(Array[$N], Array[$N]) -> Array[$N]
array_max(Array[$N]) -> Elem[$N]
array_max_axis(Array[$N], Int) -> Array[$N]
array_max_by(Array[$N], Array[i64], Int) -> Array[$N]
array_maximum(Array[$N], Array[$N]) -> Array[$N]
array_mean(Array[$N]) -> Float64
array_mean_axis(Array[$N], Int) -> Array[f64]
array_mean_by(Array[$N], Array[i64], Int) -> Array[f64]
array_merge_index(Array[$N], Array[$N], Int) -> Array[i64]
array_min(Array[$N]) -> Elem[$N]
array_min_axis(Array[$N], Int) -> Array[$N]
array_min_by(Array[$N], Array[i64], Int) -> Array[$N]
array_minimum(Array[$N], Array[$N]) -> Array[$N]
array_mul(Array[$N], Array[$N]) -> Array[$N]
array_mul_scalar(Array[$N], Elem[$N]) -> Array[$N]
array_ndim(Array[$A]) -> Int
array_ne(Array[$A], Array[$A]) -> Array[bool]
array_ne_scalar(Array[$A], Elem[$A]) -> Array[bool]
array_neg(Array[$N]) -> Array[$N]
array_not(Array[bool]) -> Array[bool]
array_or(Array[bool], Array[bool]) -> Array[bool]
array_pow(Array[$F], Float64) -> Array[$F]
array_prod(Array[$N]) -> Elem[$N]
array_rank(Array[f64], Array[bool], Int) -> Array[f64]
array_reshape(Array[$A], List[Int]) -> Array[$A]
array_rolling_max(Array[f64], Array[i64], Array[f64]) -> Array[f64]
array_rolling_min(Array[f64], Array[i64], Array[f64]) -> Array[f64]
array_rolling_moments(Array[f64], Array[i64], Array[f64]) -> Array[f64]
array_rolling_quantile(Array[f64], Array[i64], Array[f64]) -> Array[f64]
array_round(Array[$F]) -> Array[$F]
array_select(Array[f64], Array[i64]) -> Array[f64]
array_set(Array[$A], Int, Elem[$A]) -> Array[$A]
array_set_at(Array[$A], List[Int], Elem[$A]) -> Array[$A]
array_shape(Array[$A]) -> List[Int]
array_sin(Array[$F]) -> Array[$F]
array_sinh(Array[$F]) -> Array[$F]
array_size(Array[$A]) -> Int
array_slice(Array[$A], Int, Int) -> Array[$A]
array_sort(Array[$N]) -> Array[$N]
array_sqrt(Array[$F]) -> Array[$F]
array_stack(List[Array[$A]]) -> Array[$A]
array_std(Array[$N]) -> Float64
array_sub(Array[$N], Array[$N]) -> Array[$N]
array_sub_scalar(Array[$N], Elem[$N]) -> Array[$N]
array_sum(Array[$N]) -> Elem[$N]
array_sum_axis(Array[$N], Int) -> Array[$N]
array_sum_by(Array[$N], Array[i64], Int) -> Array[$N]
array_take(Array[$A], Array[i64]) -> Array[$A]
array_tan(Array[$F]) -> Array[$F]
array_tanh(Array[$F]) -> Array[$F]
array_to_bool(Array[$A]) -> Array[bool]
array_to_bytes(Array[$A]) -> Bytes
array_to_f32(Array[$A]) -> Array[f32]
array_to_f64(Array[$A]) -> Array[f64]
array_to_i16(Array[$A]) -> Array[i16]
array_to_i32(Array[$A]) -> Array[i32]
array_to_i64(Array[$A]) -> Array[i64]
array_to_i8(Array[$A]) -> Array[i8]
array_to_list(Array[$A]) -> List[Elem[$A]]
array_to_u16(Array[$A]) -> Array[u16]
array_to_u32(Array[$A]) -> Array[u32]
array_to_u64(Array[$A]) -> Array[u64]
array_to_u8(Array[$A]) -> Array[u8]
array_transpose(Array[$A]) -> Array[$A]
array_u16(List[Int]) -> Array[u16]
array_u16_from_bytes(Bytes) -> Array[u16]
array_u16_full(List[Int], Int) -> Array[u16]
array_u16_zeros(List[Int]) -> Array[u16]
array_u32(List[Int]) -> Array[u32]
array_u32_from_bytes(Bytes) -> Array[u32]
array_u32_full(List[Int], Int) -> Array[u32]
array_u32_zeros(List[Int]) -> Array[u32]
array_u64(List[Int]) -> Array[u64]
array_u64_from_bytes(Bytes) -> Array[u64]
array_u64_full(List[Int], Int) -> Array[u64]
array_u64_zeros(List[Int]) -> Array[u64]
array_u8(List[Int]) -> Array[u8]
array_u8_from_bytes(Bytes) -> Array[u8]
array_u8_full(List[Int], Int) -> Array[u8]
array_u8_zeros(List[Int]) -> Array[u8]
array_var(Array[$N]) -> Float64
array_where(Array[bool], Array[$A], Array[$A]) -> Array[$A]
assert(Bool) -> Unit
bytes_count(Bytes, Bytes) -> Int
bytes_find(Bytes, Bytes, Int) -> Int
bytes_find_any(Bytes, Bytes, Int) -> Int
bytes_find_last(Bytes, Bytes, Int) -> Int
bytes_from_ints(List[Int]) -> Bytes
bytes_from_text(Text) -> Bytes
bytes_join(List[Bytes]) -> Bytes
bytes_slice(Bytes, Int, Int) -> Bytes
bytes_to_ints(Bytes) -> List[Int]
cli_parse(List[Text], List[Record[CliOption]]) -> Result[Record[CliArgs], FileError]
csv_encode(List[List[Text]]) -> Result[Text, FileError]
csv_next(FileReader) -> Result[Option[Record[CsvRow]], FileError]
csv_open(Text) -> Result[FileReader, FileError]
csv_read_columns(Text, Map[Text, Text]) -> Result[List[Record[CsvColumn]], FileError]
env(Text) -> Option[Text]
eprint(Any) -> Unit
error(Result[$T, $E]) -> $E
file_close(FileReader) -> Result[Unit, FileError]
file_close_writer(FileWriter) -> Result[Unit, FileError]
file_error_code(FileError) -> Text
file_error_column(FileError) -> Int
file_error_line(FileError) -> Int
file_error_message(FileError) -> Text
file_next_line(FileReader) -> Result[Option[Record[SourceLine]], FileError]
file_open_lines(Text) -> Result[FileReader, FileError]
file_open_writer(Text) -> Result[FileWriter, FileError]
file_write(FileWriter, Text) -> Result[Unit, FileError]
filter_list(List[$T], fn($T) -> Bool) -> List[$T]
float64_bits(Float64) -> Int
float_to_int(Float64) -> Int
float_to_text(Float64) -> Text
fold_list(List[$T], $S, fn($S, $T) -> $S) -> $S
format_float(Float64, Int) -> Text
fs_walk(Text) -> Result[List[Record[DirectoryEntry]], FileError]
http_error_code(HttpError) -> Text
http_error_message(HttpError) -> Text
http_get(Text) -> Result[Text, HttpError]
http_request(Text, Text, Map[Text, Text], Text) -> Result[Json, HttpError]
http_request_bytes(Text, Text, Map[Text, Text], Bytes, Int) -> Result[Record[HttpResponse], HttpError]
http_request_with_timeout(Text, Text, Map[Text, Text], Text, Int) -> Result[Json, HttpError]
http_response_json_bytes(Record[HttpResponse]) -> Result[Json, Record[StdError]]
http_response_text(Record[HttpResponse]) -> Result[Text, HttpError]
int_and(Int, Int) -> Int
int_bit_count(Int) -> Int
int_bit_length(Int) -> Int
int_not(Int) -> Int
int_or(Int, Int) -> Int
int_rotate_left(Int, Int, Int) -> Int
int_rotate_right(Int, Int, Int) -> Int
int_shift_left(Int, Int) -> Int
int_shift_right(Int, Int) -> Int
int_shift_right_logical(Int, Int, Int) -> Int
int_to_float(Int) -> Float64
int_to_signed(Int, Int) -> Int
int_to_text(Int) -> Text
int_to_text_radix_native(Int, Int) -> Text
int_to_unsigned(Int, Int) -> Int
int_xor(Int, Int) -> Int
is_ok(Result[$T, $E]) -> Bool
is_some(Option[$T]) -> Bool
json_array() -> Json
json_as_bool(Json) -> Bool
json_as_float(Json) -> Float64
json_as_int(Json) -> Int
json_as_int_list(Json) -> List[Int]
json_as_text(Json) -> Text
json_bool(Bool) -> Json
json_error_code(JsonError) -> Text
json_error_column(JsonError) -> Int
json_error_line(JsonError) -> Int
json_error_message(JsonError) -> Text
json_float(Float64) -> Json
json_get(Json, Text) -> Json
json_has(Json, Text) -> Bool
json_index(Json, Int) -> Json
json_int(Int) -> Json
json_int_column(Json, Text) -> List[Int]
json_is_null(Json) -> Bool
json_keys_in_order_native(Text) -> Result[List[Text], JsonError]
json_keys_native(Json) -> Result[List[Text], JsonError]
json_keys_ordered_native(Json) -> Result[List[Text], JsonError]
json_len(Json) -> Int
json_null() -> Json
json_object() -> Json
json_parse(Text) -> Result[Json, JsonError]
json_project_columns(Text, List[Text], List[Text]) -> Result[Json, JsonError]
json_push(Json, Json) -> Json
json_reformat_native(Text, Bool, Int, Bool, Bool, Text, Text) -> Result[Text, JsonError]
json_set(Json, Text, Json) -> Json
json_stringify(Json) -> Text
json_stringify_pairs_native(Map[Text,List[Text]], Text, Text) -> Text
json_stringify_pretty_native(Json, Int) -> Text
json_stringify_with_native(Json, Bool, Int, Bool, Bool, Text, Text) -> Text
json_text(Text) -> Json
json_text_categories(Json, Text) -> Json
json_text_categories_values(Json) -> Json
json_try_bool(Json) -> Result[Bool, JsonError]
json_try_float(Json) -> Result[Float64, JsonError]
json_try_get(Json, Text) -> Result[Json, JsonError]
json_try_get_int(Json, Text) -> Result[Int, JsonError]
json_try_get_text(Json, Text) -> Result[Text, JsonError]
json_try_index(Json, Int) -> Result[Json, JsonError]
json_try_int(Json) -> Result[Int, JsonError]
json_try_text(Json) -> Result[Text, JsonError]
len(Sized) -> Int
list_argsort(List[$T]) -> List[Int]
list_concat(List[$T], List[$T]) -> List[$T]
list_contains(List[$T], $T) -> Bool
list_count(List[$T], $T) -> Int
list_get(List[$T], Int) -> Option[$T]
list_index_of(List[$T], $T) -> Option[Int]
list_insert(List[$T], Int, $T) -> List[$T]
list_max(List[$T]) -> Option[$T]
list_min(List[$T]) -> Option[$T]
list_push(List[$T], $T) -> List[$T]
list_range(Int, Int) -> List[Int]
list_range_step(Int, Int, Int) -> List[Int]
list_remove(List[$T], Int) -> List[$T]
list_reverse(List[$T]) -> List[$T]
list_set(List[$T], Int, $T) -> List[$T]
list_slice(List[$T], Int, Int) -> List[$T]
list_sum(List[$T]) -> $T
list_take(List[$T], List[Int]) -> List[$T]
map_get(Map[Text, $T], Text) -> Option[$T]
map_has(Map[$T], Text) -> Bool
map_keys(Map[$T]) -> List[$K]
map_list(List[$T], fn($T) -> $U) -> List[$U]
map_remove(Map[$T], Text|Int) -> Map[$T]
map_set(Map[$T], Text, $T) -> Map[$T]
map_values(Map[$T]) -> List[$T]
merge_sorted_by_int_key(List[List[$T]], NamedIntKey[$T]) -> List[$T]
native_archive_zip_list_bytes(Bytes, Text) -> Result[List[Text], Record[StdError]]
native_archive_zip_pack(List[Text], List[Bytes], List[Int], List[Int], List[Text], Int, Text) -> Result[Bytes, Record[StdError]]
native_archive_zip_pack_method(List[Text], List[Bytes], List[Int], List[Int], List[Text], Text, Int, Text) -> Result[Bytes, Record[StdError]]
native_archive_zip_read_entry_bytes(Bytes, Text, Int, Text) -> Result[Bytes, Record[StdError]]
native_archive_zip_safe_path(Text) -> Result[Text, Record[StdError]]
native_arrow_column(List[Bytes], Array[i64], Int, Int) -> Record[ColumnParts]
native_arrow_text(List[Text], Array[i64], Array[bool], Int) -> Result[List[Bytes], Record[StdError]]
native_base64_decode(Text) -> Option[Bytes]
native_base64_encode(Bytes) -> Text
native_base64url_decode(Text) -> Option[Bytes]
native_base64url_encode(Bytes) -> Text
native_bits_pack(Array[bool]) -> Bytes
native_bits_unpack(Bytes, Int) -> Array[bool]
native_blosc_compress(Bytes, Int, Int, Int, Bool) -> Result[Bytes, Record[StdError]]
native_blosc_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_brotli_compress(Bytes) -> Bytes
native_brotli_compress_level(Bytes, Int, Int) -> Result[Bytes, Record[StdError]]
native_brotli_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_brotli_decompress_window(Bytes, Int, Int) -> Result[Bytes, Record[StdError]]
native_bytes_expand(Bytes, Array[i64], Array[i64]) -> Result[Bytes, Record[StdError]]
native_bytes_gather(Bytes, Int, Int, Int, Int, Bool) -> Result[Bytes, Record[StdError]]
native_bytes_text_column(Bytes, Array[i64], Text, Int) -> Result[Record[TextMapping], Record[StdError]]
native_bytes_xor(Bytes, Bytes) -> Bytes
native_bzip2_compress(Bytes) -> Bytes
native_bzip2_compress_level(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_bzip2_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_calendar_parse(Text) -> Result[List[Record[CalendarEvent]], Record[StdError]]
native_charset_decode(Bytes, Text, Bool) -> Result[Text, Record[StdError]]
native_charset_name(Text) -> Result[Text, Record[StdError]]
native_crypto_argon2id(Bytes, Bytes, Int, Int, Int, Int) -> Result[Bytes, Record[StdError]]
native_crypto_bls12381_verify_g1(Bytes, Bytes, Bytes, Bytes) -> Result[Bool, Record[StdError]]
native_crypto_dagcbor_decode(Bytes) -> Result[Json, Record[StdError]]
native_crypto_dagcbor_encode(Json) -> Result[Bytes, Record[StdError]]
native_crypto_ecdsa_p256_verify(Bytes, Bytes, Bytes) -> Result[Bool, Record[StdError]]
native_crypto_ed25519_public_key(Bytes) -> Result[Bytes, Record[StdError]]
native_crypto_ed25519_sign(Bytes, Bytes) -> Result[Bytes, Record[StdError]]
native_crypto_ed25519_verify(Bytes, Bytes, Bytes) -> Result[Bool, Record[StdError]]
native_crypto_hkdf_sha256(Bytes, Bytes, Bytes, Int) -> Result[Bytes, Record[StdError]]
native_crypto_hmac_sha256(Bytes, Bytes) -> Bytes
native_crypto_open(Bytes, Bytes, Bytes) -> Result[Bytes, Record[StdError]]
native_crypto_random_bytes(Int) -> Result[Bytes, Record[StdError]]
native_crypto_rsa_verify(Bytes, Bytes, Bytes, Bytes, Text) -> Result[Bool, Record[StdError]]
native_crypto_seal(Bytes, Bytes, Bytes, Bytes) -> Result[Bytes, Record[StdError]]
native_crypto_sha256(Bytes) -> Bytes
native_crypto_sha3_512(Bytes) -> Bytes
native_crypto_sha512(Bytes) -> Bytes
native_crypto_tlock_chain_hash(Text) -> Result[Bytes, Record[StdError]]
native_crypto_tlock_decrypt(Text, Bytes) -> Result[Bytes, Record[StdError]]
native_crypto_tlock_encrypt(Int, Bytes, Bytes, Bytes, Bytes) -> Result[Text, Record[StdError]]
native_crypto_tlock_round(Text) -> Result[Int, Record[StdError]]
native_crypto_tsa_certificates(Bytes) -> Result[List[Bytes], Record[StdError]]
native_crypto_tsa_request(Bytes, Bytes) -> Result[Bytes, Record[StdError]]
native_crypto_tsa_response_token(Bytes) -> Result[Bytes, Record[StdError]]
native_crypto_tsa_verify(Bytes, Bytes, Bytes, Bytes) -> Result[Json, Record[StdError]]
native_crypto_verify_hmac_sha256(Bytes, Bytes, Bytes) -> Bool
native_crypto_x25519(Bytes, Bytes) -> Result[Bytes, Record[StdError]]
native_crypto_x25519_public_key(Bytes) -> Result[Bytes, Record[StdError]]
native_crypto_x509_dns_names(Bytes) -> Result[List[Text], Record[StdError]]
native_crypto_x509_rsa_public_key(Bytes) -> Result[List[Bytes], Record[StdError]]
native_crypto_x509_validity(Bytes) -> Result[List[Int], Record[StdError]]
native_crypto_x509_verify_issued_by(Bytes, Bytes) -> Result[Bool, Record[StdError]]
native_csv_next_columns(FileReader, Int) -> Result[Option[List[Record[CsvColumn]]], FileError]
native_csv_open_columns(Text, Map[Text, Text]) -> Result[FileReader, FileError]
native_csv_read_columns_bytes(Bytes, Map[Text, Text]) -> Result[List[Record[CsvColumn]], FileError]
native_csv_read_columns_with(Text, Map[Text, Text]) -> Result[List[Record[CsvColumn]], FileError]
native_deflate_adler32(Bytes) -> Int
native_deflate_adler32_update(Int, Bytes) -> Int
native_deflate_compress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_deflate_compress_with_dictionary(Bytes, Bytes, Int) -> Result[Bytes, Record[StdError]]
native_deflate_crc32(Bytes) -> Int
native_deflate_crc32_update(Int, Bytes) -> Int
native_deflate_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_deflate_decompress_with_dictionary(Bytes, Bytes, Int) -> Result[Bytes, Record[StdError]]
native_deflate_gzip_compress_level(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_deflate_zlib_compress_level(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_document_read(Bytes, Text, Int, List[Int]) -> Result[Record[Document], Record[StdError]]
native_f64_blank(Bytes, Int) -> Bytes
native_f64_finite_flags(Bytes, Int) -> Array[bool]
native_f64_infinite_rows(Bytes, Int) -> Array[i64]
native_f64_nonfinite_rows(Bytes, Int) -> Array[i64]
native_file_create_piece(Text) -> Result[FileWriter, FileError]
native_file_finish_piece(FileWriter, Bool) -> Result[Unit, FileError]
native_file_write_bytes(FileWriter, Bytes) -> Result[Unit, FileError]
native_format_instants(Array[i64], Text) -> Option[Record[TextMapping]]
native_fs_brotli_compress_file(Text, Text, Text) -> Result[Int, FileError]
native_fs_brotli_decompress_file(Text, Text) -> Result[Int, FileError]
native_fs_bzip2_compress_file(Text, Text, Text) -> Result[Int, FileError]
native_fs_bzip2_decompress_file(Text, Text) -> Result[Int, FileError]
native_fs_confined_path(Text, Text) -> Result[Text, FileError]
native_fs_copy(Text, Text) -> Result[Int, FileError]
native_fs_disk_usage(Text) -> Result[Int, FileError]
native_fs_exists(Text) -> Result[Bool, FileError]
native_fs_free_space(Text) -> Result[Int, FileError]
native_fs_gzip_compress_file(Text, Text) -> Result[Int, FileError]
native_fs_gzip_compress_file_level(Text, Text, Text) -> Result[Int, FileError]
native_fs_gzip_decompress_file(Text, Text) -> Result[Int, FileError]
native_fs_is_link(Text) -> Result[Bool, FileError]
native_fs_kind(Text) -> Result[Text, FileError]
native_fs_list_dir(Text) -> Result[List[Text], FileError]
native_fs_lzma_alone_compress_file(Text, Text, Text) -> Result[Int, FileError]
native_fs_lzma_alone_decompress_file(Text, Text) -> Result[Int, FileError]
native_fs_lzma_raw_compress_file(Text, Text, Text) -> Result[Int, FileError]
native_fs_lzma_raw_decompress_file(Text, Text, Text) -> Result[Int, FileError]
native_fs_make_dir(Text) -> Result[Unit, FileError]
native_fs_make_link(Text, Text) -> Result[Unit, FileError]
native_fs_mode(Text) -> Result[Int, FileError]
native_fs_modified_ms(Text) -> Result[Int, FileError]
native_fs_read_range(Text, Text, Text) -> Result[Bytes, FileError]
native_fs_remove(Text) -> Result[Unit, FileError]
native_fs_remove_all(Text) -> Result[Unit, FileError]
native_fs_rename(Text, Text) -> Result[Unit, FileError]
native_fs_set_mode(Text, Text) -> Result[Unit, FileError]
native_fs_sha256(Text) -> Result[Bytes, FileError]
native_fs_size(Text) -> Result[Int, FileError]
native_fs_tar_list(Text) -> Result[List[Text], FileError]
native_fs_tar_list_compressed(Text, Text) -> Result[List[Text], FileError]
native_fs_tar_read(Text, Text) -> Result[Int, FileError]
native_fs_tar_read_compressed(Text, Text, Text) -> Result[Int, FileError]
native_fs_tar_write(Text, Text) -> Result[Int, FileError]
native_fs_tar_write_compressed(Text, Text, Text, Text) -> Result[Int, FileError]
native_fs_temp_dir(Text) -> Result[Text, FileError]
native_fs_temp_file(Text) -> Result[Text, FileError]
native_fs_xz_compress_file(Text, Text, Text) -> Result[Int, FileError]
native_fs_xz_decompress_file(Text, Text) -> Result[Int, FileError]
native_fs_zip_extract(Text, Text, Text) -> Result[Int, FileError]
native_fs_zip_list(Text, Text) -> Result[List[Text], FileError]
native_fs_zip_read_entry(Text, Text, Text, Text) -> Result[Bytes, FileError]
native_fs_zip_write(Text, Text, Text, Text) -> Result[Int, FileError]
native_fs_zip_write_method(Text, Text, Text, Text, Text) -> Result[Int, FileError]
native_fs_zstd_compress_file(Text, Text, Text) -> Result[Int, FileError]
native_fs_zstd_decompress_file(Text, Text) -> Result[Int, FileError]
native_gzip_compress(Bytes) -> Bytes
native_gzip_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_hex_decode(Text) -> Option[Bytes]
native_hex_encode(Bytes) -> Text
native_html_decode(Text, Bool) -> Text
native_html_encode(Text) -> Text
native_html_inner_text(Text, Text, Bool, Bool, Text, Text) -> Result[Text, Record[StdError]]
native_html_parse(Bytes) -> Result[Record[HtmlNodes], Record[StdError]]
native_html_read(Bytes, Text, Bool, List[Int]) -> Result[Record[HtmlDocument], Record[StdError]]
native_html_sanitize(Text, List[Text], List[Text], List[Text], Bool, Bool, Bool) -> Result[Record[HtmlSanitized], Record[StdError]]
native_html_table(List[Text], List[Text], List[Int], List[Int], List[Int], List[Int], List[Int], List[Text], List[Text], Int, Bool, List[Int], Int, List[Int], Bool, Int) -> Result[Record[HtmlTableCells], Record[StdError]]
native_image_encode(List[Record[ImageFrame]], Text, List[Int]) -> Result[Bytes, Record[StdError]]
native_image_metadata(Bytes) -> Result[Record[ImageMetadata], Record[StdError]]
native_image_probe(Bytes) -> Result[Record[ImageInfo], Record[StdError]]
native_image_read(Bytes, Int, Int) -> Result[List[Record[ImageFrame]], Record[StdError]]
native_image_transform(Record[Image], Text, Text, List[Int]) -> Result[Record[Image], Record[StdError]]
native_json_read_columns(Bytes, Map[Text, Text]) -> Result[List[Record[CsvColumn]], FileError]
native_log_append(Text, Text) -> Result[Unit, FileError]
native_log_default_level() -> Text
native_lz4_compress(Bytes) -> Bytes
native_lz4_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_lz4_frame_compress(Bytes) -> Bytes
native_lz4_frame_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_lzf_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_lzo_compress(Bytes) -> Result[Bytes, Record[StdError]]
native_lzo_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_math_abs(Float64) -> Float64
native_math_acos(Float64) -> Float64
native_math_asin(Float64) -> Float64
native_math_atan(Float64) -> Float64
native_math_atan2(Float64, Float64) -> Float64
native_math_ceil(Float64) -> Float64
native_math_cos(Float64) -> Float64
native_math_cosh(Float64) -> Float64
native_math_exp(Float64) -> Float64
native_math_floor(Float64) -> Float64
native_math_hypot(Float64, Float64) -> Float64
native_math_ln(Float64) -> Float64
native_math_log10(Float64) -> Float64
native_math_log2(Float64) -> Float64
native_math_pow(Float64, Float64) -> Float64
native_math_round(Float64) -> Float64
native_math_sin(Float64) -> Float64
native_math_sinh(Float64) -> Float64
native_math_tan(Float64) -> Float64
native_math_tanh(Float64) -> Float64
native_moments(Array[f64]) -> Array[f64]
native_net_close(Int) -> Result[Unit, List[Text]]
native_net_local_port(Int) -> Result[Int, List[Text]]
native_net_peer_address(Int) -> Result[Text, List[Text]]
native_net_recv(Int, Int, Int) -> Result[Bytes, List[Text]]
native_net_send(Int, Bytes) -> Result[Int, List[Text]]
native_net_tcp_accept(Int, Int) -> Result[Int, List[Text]]
native_net_tcp_connect(Text, Int, Int) -> Result[Int, List[Text]]
native_net_tcp_listen(Text, Int) -> Result[Int, List[Text]]
native_net_udp_bind(Text, Int) -> Result[Int, List[Text]]
native_net_udp_recv_from(Int, Int, Int) -> Result[List[Bytes], List[Text]]
native_net_udp_send_to(Int, Text, Int, Bytes) -> Result[Int, List[Text]]
native_office_text_losses(Record[OfficeText], Text) -> List[Text]
native_office_text_read(Bytes, Text, List[Int]) -> Result[Record[OfficeText], Record[StdError]]
native_office_text_write(Record[OfficeText], Text) -> Result[Bytes, Record[StdError]]
native_orc_bloom_build(Int, Array[i64], Bytes, Array[i64], Int, Int) -> Result[Bytes, Record[StdError]]
native_orc_bool_encode(Array[bool]) -> Bytes
native_orc_byte_rle_decode(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_orc_byte_rle_encode(Bytes) -> Bytes
native_orc_decimals_decode(Bytes, Array[i64], Int, Int) -> Result[Bytes, Record[StdError]]
native_orc_decimals_encode(Bytes) -> Result[Bytes, Record[StdError]]
native_orc_decimals_range(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_orc_rle_decode(Bytes, Int, Int) -> Result[Array[i64], Record[StdError]]
native_orc_rle_encode(Array[i64], Int) -> Bytes
native_orc_spread_f64(Array[f64], Array[bool]) -> Result[Array[f64], Record[StdError]]
native_orc_spread_i64(Array[i64], Array[bool]) -> Result[Array[i64], Record[StdError]]
native_packed_text(Int, Array[u8], Array[i64], Array[i64], List[Text], List[Int], Int) -> Result[Record[PackedTexts], Record[StdError]]
native_parquet_read_columns(Text, List[Text]) -> Result[List[Record[ParquetColumn]], FileError]
native_parquet_read_columns_bytes(Bytes, List[Text]) -> Result[List[Record[ParquetColumn]], FileError]
native_parquet_read_columns_bytes_keyed(Bytes, List[Text], Record[ParquetKeys]) -> Result[List[Record[ParquetColumn]], FileError]
native_parquet_read_columns_groups(Text, List[Text], List[Int], Record[ParquetKeys]) -> Result[List[Record[ParquetColumn]], FileError]
native_parquet_read_columns_keyed(Text, List[Text], Record[ParquetKeys]) -> Result[List[Record[ParquetColumn]], FileError]
native_parquet_row_groups(Text, Record[ParquetKeys]) -> Result[List[Record[ParquetRowGroup]], FileError]
native_parquet_rows(Text) -> Result[Int, FileError]
native_parquet_rows_keyed(Text, Record[ParquetKeys]) -> Result[Int, FileError]
native_parquet_schema(Text) -> Result[List[Record[ParquetField]], FileError]
native_parquet_schema_keyed(Text, Record[ParquetKeys]) -> Result[List[Record[ParquetField]], FileError]
native_parquet_write_columns(Text, List[Record[ParquetColumn]], Text) -> Result[Int, FileError]
native_parquet_write_columns_keyed(Text, List[Record[ParquetColumn]], Text, Record[ParquetKeys]) -> Result[Int, FileError]
native_pdf_read(Bytes, Text, Int, Int, Int, List[Int]) -> Result[Record[PdfContent], Record[StdError]]
native_percent_decode(Text) -> Option[Text]
native_percent_encode(Text) -> Text
native_pickle_texts(Bytes) -> Result[Record[TextMapping], Record[StdError]]
native_pickle_texts_range(Text, Int, Int) -> Result[Record[TextMapping], Record[StdError]]
native_process_close_input(Int) -> Result[Unit, List[Text]]
native_process_core_count() -> Int
native_process_line(Int) -> Option[Text]
native_process_pid() -> Int
native_process_run(Text, List[Text], Text) -> Result[List[Text], List[Text]]
native_process_signal_poll() -> Text
native_process_start(Text, List[Text]) -> Result[Int, List[Text]]
native_process_stop_requested() -> Bool
native_process_wait(Int) -> Result[List[Text], List[Text]]
native_process_write(Int, Text) -> Result[Unit, List[Text]]
native_quoted_printable_decode(Bytes) -> Bytes
native_quoted_printable_encode(Bytes) -> Bytes
native_random_advance(Int) -> Int
native_random_below(Int, Int) -> Int
native_random_bits(Int) -> Int
native_random_mix(Int) -> Int
native_random_seed(Int) -> Int
native_random_unit_float(Int) -> Float64
native_regex_all_spans(Text, Int, Text, Int) -> Result[List[List[Int]], Record[StdError]]
native_regex_all_spans_bytes(Text, Int, Bytes, Int) -> Result[List[List[Int]], Record[StdError]]
native_regex_compile(Text, Int) -> Result[Bool, Record[StdError]]
native_regex_escape(Text) -> Text
native_regex_find(Text, Text) -> Result[Option[List[Text]], Text]
native_regex_find_all(Text, Text) -> Result[List[Text], Text]
native_regex_group_names(Text, Int) -> Result[List[Text], Record[StdError]]
native_regex_is_match(Text, Text) -> Result[Bool, Text]
native_regex_replace(Text, Text, Text) -> Result[Text, Text]
native_regex_replace_count(Text, Int, Text, Text, Int) -> Result[Text, Record[StdError]]
native_regex_replace_first(Text, Text, Text) -> Result[Text, Text]
native_regex_search_spans(Text, Int, Text, Int, Int) -> Result[Option[List[Int]], Record[StdError]]
native_regex_split(Text, Text) -> Result[List[Text], Text]
native_regex_split_limit(Text, Int, Text, Int) -> Result[List[Text], Record[StdError]]
native_regex_sub(Text, Int, Text, Text, Int) -> Result[Text, Record[StdError]]
native_render_rows(List[Array[i64]], List[Array[f64]], List[Array[bool]], List[List[Text]], List[Text]) -> Text
native_round_even(Array[f64], Float64, Bool) -> Array[f64]
native_rtf_text(Bytes) -> Record[RtfText]
native_running_extreme(Array[f64], Array[bool], Bool) -> Array[f64]
native_runtime_limit(Text) -> Int
native_sas_expand(Bytes, Array[i64], Array[i64], Int, Int) -> Result[Bytes, Record[StdError]]
native_sas_pages(Bytes, Int, Int, Int, Int, Int, Int) -> Result[Array[i64], Record[StdError]]
native_sha1(Bytes) -> Bytes
native_snappy_compress(Bytes) -> Bytes
native_snappy_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_sqlite_begin(Db) -> Result[Transaction, Record[StdError]]
native_sqlite_begin_read(Db) -> Result[Transaction, Record[StdError]]
native_sqlite_close(Db) -> Result[Unit, Record[StdError]]
native_sqlite_commit(Transaction) -> Result[Unit, Record[StdError]]
native_sqlite_execute(Transaction, Text, List[Record[SqlValue]]) -> Result[Int, Record[StdError]]
native_sqlite_insert_columns(Transaction, Text, List[Record[SqlColumn]], Int) -> Result[Int, Record[StdError]]
native_sqlite_open(Text) -> Result[Db, Record[StdError]]
native_sqlite_query(Transaction, Text, List[Record[SqlValue]]) -> Result[List[Record[SqlRow]], Record[StdError]]
native_sqlite_query_columns(Transaction, Text, List[Record[SqlValue]]) -> Result[List[Record[SqlColumn]], Record[StdError]]
native_sqlite_rollback(Transaction) -> Result[Unit, Record[StdError]]
native_stdin_read_all() -> Result[Bytes, Record[StdError]]
native_stdin_read_line() -> Result[Option[Text], Record[StdError]]
native_text_casefold(Text) -> Text
native_text_collapse_whitespace(Text) -> Text
native_text_dictionary(List[Text]) -> Record[TextMapping]
native_text_entry_ints(List[Text], Int) -> Array[i64]
native_text_entry_map(List[Text], Int, Text, Text, List[Int]) -> Record[TextMapping]
native_text_entry_mask(List[Text], Text, Int) -> Result[Array[bool], Text]
native_text_normalize(Text, Text) -> Result[Text, Record[StdError]]
native_text_parse_column(Text, List[Text], Map[Text, Text]) -> Result[List[Record[CsvColumn]], FileError]
native_time_local_datetime(Record[Instant], Text) -> Result[Record[LocalDateTime], Record[TimeError]]
native_time_parse_timestamp_with(Text, Text) -> Result[Record[Instant], Record[TimeError]]
native_time_parse_timestamps(List[Text], Text) -> Result[Record[TimestampBatch], Record[TimeError]]
native_time_zone_offset(Record[Instant], Text) -> Result[Int, Record[TimeError]]
native_tls_accept(Int, Int, Text, Text) -> Result[Int, List[Text]]
native_tls_accept_verified(Int, Int, Text, Text, Text) -> Result[Int, List[Text]]
native_tls_connect(Text, Int, Int, Text) -> Result[Int, List[Text]]
native_tls_connect_identity(Text, Int, Int, Text, Text, Text) -> Result[Int, List[Text]]
native_tls_server_end_point(Int) -> Result[Bytes, List[Text]]
native_tls_upgrade(Int, Text, Int, Text, Text, Text, Bool) -> Result[Int, List[Text]]
native_toml_from_json(Json, Bool) -> Result[TomlDocument, Record[StdError]]
native_toml_get_bool(TomlDocument, List[Text]) -> Result[Bool, Record[StdError]]
native_toml_get_datetime(TomlDocument, List[Text]) -> Result[Text, Record[StdError]]
native_toml_get_float(TomlDocument, List[Text]) -> Result[Float64, Record[StdError]]
native_toml_get_instant(TomlDocument, List[Text]) -> Result[Int, Record[StdError]]
native_toml_get_int(TomlDocument, List[Text]) -> Result[Int, Record[StdError]]
native_toml_get_json(TomlDocument, List[Text], Bool) -> Result[Json, Record[StdError]]
native_toml_get_text(TomlDocument, List[Text]) -> Result[Text, Record[StdError]]
native_toml_get_text_list(TomlDocument, List[Text]) -> Result[List[Text], Record[StdError]]
native_toml_has(TomlDocument, List[Text]) -> Bool
native_toml_keys(TomlDocument, List[Text]) -> Result[List[Text], Record[StdError]]
native_toml_kind(TomlDocument, List[Text]) -> Result[Text, Record[StdError]]
native_toml_len(TomlDocument, List[Text]) -> Result[Int, Record[StdError]]
native_toml_parse(Text) -> Result[TomlDocument, Record[StdError]]
native_toml_parse_with(Text, Text) -> Result[TomlDocument, Record[StdError]]
native_toml_put_bool(TomlDocument, List[Text], Bool) -> Result[Unit, Record[StdError]]
native_toml_put_datetime(TomlDocument, List[Text], Text) -> Result[Unit, Record[StdError]]
native_toml_put_float(TomlDocument, List[Text], Float64) -> Result[Unit, Record[StdError]]
native_toml_put_int(TomlDocument, List[Text], Int) -> Result[Unit, Record[StdError]]
native_toml_put_json(TomlDocument, List[Text], Json, Bool, Bool) -> Result[Unit, Record[StdError]]
native_toml_put_text(TomlDocument, List[Text], Text) -> Result[Unit, Record[StdError]]
native_toml_remove(TomlDocument, List[Text]) -> Result[Bool, Record[StdError]]
native_toml_render(TomlDocument) -> Text
native_toml_version(TomlDocument) -> Text
native_unicode_bidi_levels(Text, Text) -> Result[List[Int], Record[StdError]]
native_unicode_bidi_reorder(Text, Text) -> Result[Text, Record[StdError]]
native_unicode_case(Text, Text, Text) -> Text
native_unicode_caseless_eq(Text, Text, Bool) -> Bool
native_unicode_compare(Text, Text, Text) -> Result[Int, Record[StdError]]
native_unicode_flag(Int, Text) -> Result[Bool, Record[StdError]]
native_unicode_is_normalized(Text, Text) -> Result[Bool, Record[StdError]]
native_unicode_locales() -> List[Text]
native_unicode_lookup(Text) -> Result[Text, Record[StdError]]
native_unicode_property(Int, Text) -> Result[Text, Record[StdError]]
native_unicode_segments(Text, Text) -> Result[List[Text], Record[StdError]]
native_unicode_sort_key(Text, Text) -> Result[Bytes, Record[StdError]]
native_unicode_version() -> Text
native_unicode_width(Text) -> Int
native_workbook_file_read(Bytes, List[Int]) -> Result[Record[WorkbookFile], Record[StdError]]
native_workbook_file_write(Record[WorkbookFile], Text) -> Result[Bytes, Record[StdError]]
native_workbook_read(Bytes, List[Int]) -> Result[Record[Workbook], Record[StdError]]
native_workbook_write(Record[Workbook], Text) -> Result[Bytes, Record[StdError]]
native_xlsx_shared_strings(Bytes, List[Int]) -> Result[List[Text], Record[StdError]]
native_xlsx_sheet(Bytes, List[Int], List[Int], List[Text], Int) -> Result[Record[XlsxCells], Record[StdError]]
native_xml_append_element(XmlDocument, Int, Text, Text, Text) -> Result[Int, Record[StdError]]
native_xml_append_text(XmlDocument, Int, Text) -> Result[Int, Record[StdError]]
native_xml_attribute(XmlDocument, Int, Text, Text) -> Option[Text]
native_xml_attributes(XmlDocument, Int) -> List[Text]
native_xml_child_elements(XmlDocument, Int, Text, Text) -> List[Int]
native_xml_children(XmlDocument, Int) -> List[Int]
native_xml_escape_attribute(Text) -> Text
native_xml_escape_text(Text) -> Text
native_xml_feed(XmlReader, Bytes, Bool) -> Result[Unit, Record[StdError]]
native_xml_insert_element_before(XmlDocument, Int, Text, Text, Text) -> Result[Int, Record[StdError]]
native_xml_kind(XmlDocument, Int) -> Text
native_xml_name(XmlDocument, Int) -> List[Text]
native_xml_new(Text, Text, Text) -> Result[XmlDocument, Record[StdError]]
native_xml_next(XmlReader) -> Result[List[Text], Record[StdError]]
native_xml_next_event(XmlReader) -> Result[Record[XmlEvent], Record[StdError]]
native_xml_parent(XmlDocument, Int) -> Int
native_xml_parse(Bytes, List[Int]) -> Result[XmlDocument, Record[StdError]]
native_xml_reader(Bytes, List[Int]) -> Result[XmlReader, Record[StdError]]
native_xml_reader_file(Text, List[Int]) -> Result[XmlReader, Record[StdError]]
native_xml_reader_source(XmlReader) -> List[Text]
native_xml_remove(XmlDocument, Int) -> Result[Unit, Record[StdError]]
native_xml_remove_attribute(XmlDocument, Int, Text, Text) -> Result[Bool, Record[StdError]]
native_xml_render(XmlDocument) -> Bytes
native_xml_root(XmlDocument) -> Int
native_xml_rows(XmlDocument, List[Int], Bool, Bool, Bool, Int) -> Result[Record[XmlRows], Record[StdError]]
native_xml_set_attribute(XmlDocument, Int, Text, Text, Text, Text) -> Result[Unit, Record[StdError]]
native_xml_set_text(XmlDocument, Int, Text) -> Result[Unit, Record[StdError]]
native_xml_skip(XmlReader) -> Result[Bool, Record[StdError]]
native_xml_text(XmlDocument, Int) -> Text
native_xml_write_declaration(XmlWriter) -> Result[Unit, Record[StdError]]
native_xml_write_end(XmlWriter) -> Result[Unit, Record[StdError]]
native_xml_write_start(XmlWriter, Text, Text, Text, List[Text]) -> Result[Unit, Record[StdError]]
native_xml_write_text(XmlWriter, Text) -> Result[Unit, Record[StdError]]
native_xml_writer() -> XmlWriter
native_xml_writer_finish(XmlWriter) -> Result[Bytes, Record[StdError]]
native_xz_alone_compress(Bytes, Int, Bool) -> Result[Bytes, Record[StdError]]
native_xz_alone_compress_filters(Bytes, Text) -> Result[Bytes, Record[StdError]]
native_xz_alone_decompress(Bytes, Int, Int) -> Result[Bytes, Record[StdError]]
native_xz_compress(Bytes) -> Bytes
native_xz_compress_filters(Bytes, Text, Text) -> Result[Bytes, Record[StdError]]
native_xz_compress_preset(Bytes, Int, Bool, Text) -> Result[Bytes, Record[StdError]]
native_xz_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_xz_decompress_memlimit(Bytes, Int, Int) -> Result[Bytes, Record[StdError]]
native_xz_raw_compress(Bytes, Text) -> Result[Bytes, Record[StdError]]
native_xz_raw_decompress(Bytes, Text, Int, Int) -> Result[Bytes, Record[StdError]]
native_yaml_parse(Text) -> Result[Json, Record[StdError]]
native_zlib_compress(Bytes) -> Bytes
native_zlib_compress_with_dictionary(Bytes, Bytes, Int) -> Result[Bytes, Record[StdError]]
native_zlib_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_zlib_decompress_with_dictionary(Bytes, Bytes, Int) -> Result[Bytes, Record[StdError]]
native_zstd_compress(Bytes) -> Bytes
native_zstd_compress_level(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_zstd_compress_long(Bytes, Int, Int) -> Result[Bytes, Record[StdError]]
native_zstd_compress_parallel(Bytes, Int, Int) -> Result[Bytes, Record[StdError]]
native_zstd_compress_with_dictionary(Bytes, Bytes, Int) -> Result[Bytes, Record[StdError]]
native_zstd_decompress(Bytes, Int) -> Result[Bytes, Record[StdError]]
native_zstd_decompress_window(Bytes, Int, Int) -> Result[Bytes, Record[StdError]]
native_zstd_decompress_with_dictionary(Bytes, Bytes, Int) -> Result[Bytes, Record[StdError]]
native_zstd_train_dictionary(List[Bytes], Int) -> Result[Bytes, Record[StdError]]
parallel_map(List[$T], NamedWorker[$T, $R], Int) -> Result[List[$R], TaskError]
print(Any) -> Unit
read_bytes(Text) -> Result[Bytes, FileError]
read_text(Text) -> Result[Text, FileError]
semver_compare(Record[SemVer], Record[SemVer]) -> Int
semver_parse(Text) -> Result[Record[SemVer], FileError]
set_add(Set[$T], $T) -> Set[$T]
set_difference(Set[$T], Set[$T]) -> Set[$T]
set_has(Set[$T], $T) -> Bool
set_intersection(Set[$T], Set[$T]) -> Set[$T]
set_new() -> Set[$T]
set_of(List[$T]) -> Set[$T]
set_remove(Set[$T], $T) -> Set[$T]
set_to_list(Set[$T]) -> List[$T]
set_union(Set[$T], Set[$T]) -> Set[$T]
sleep_ms(Int) -> Unit
sort(List[$T]) -> List[$T]
sort_by(List[$T], fn($T) -> $K | fn($T, $T) -> Int) -> List[$T]
sort_by_int_key(List[$T], NamedIntKey[$T]) -> List[$T]
sqrt(Float64) -> Float64
task_code(TaskError) -> Text
task_index(TaskError) -> Int
task_message(TaskError) -> Text
text_chars(Text) -> List[Text]
text_find(Text, Text, Int) -> Int
text_from_bytes(Bytes) -> Option[Text]
text_from_bytes_lossy(Bytes) -> Text
text_join_native(List[Text], Text) -> Text
text_lower_native(Text) -> Text
text_pad_left(Text, Int) -> Text
text_pad_right(Text, Int) -> Text
text_parse_float(Text) -> Result[Float64, FileError]
text_parse_int(Text) -> Result[Int, FileError]
text_parse_int_radix_native(Text, Int) -> Result[Int, FileError]
text_repeat(Text, Int) -> Text
text_replace_native(Text, Text, Text) -> Text
text_slice(Text, Int, Int) -> Text
text_split_native(Text, Text) -> List[Text]
text_trim_native(Text) -> Text
text_upper_native(Text) -> Text
time_format_utc(Record[Instant]) -> Text
time_format_utc_date(Record[Instant]) -> Text
time_parse_date(Text) -> Result[Record[Date], FileError]
time_parse_timestamp(Text) -> Result[Record[Instant], FileError]
time_resolve_local(Record[LocalDateTime], Text) -> Result[Record[TemporalResolution], Record[TimeError]]
time_today_local() -> Record[Date]
time_zone_data_version_native() -> Text
to_text(Any) -> Text
try_map_list(List[$T], fn($T) -> $U) -> List[Result[$U, TaskError]]
unix_time_ms() -> Int
unwrap(Result[$T, $E]|Option[$T]) -> $T
write_bytes(Text, Bytes) -> Result[Unit, FileError]
write_text(Text, Text) -> Result[Unit, FileError]
write_text_atomic(Text, Text) -> Result[Unit, FileError]
```

`sort(List[T])` orders a list of `Text` (Unicode scalar order, the order of sorted map keys), `Int` or `Float64` (`-0.0` before `0.0`, NaN last), and `sort_by(List[T], key)` orders any list by a named pure `(T) -> K` key function with `K` in `Text`, `Int` or `Float64`; both are stable, `sort_by` runs the key once per item, and a key returning another type is `E_SORT_KEY`. A named `(T, T) -> Int` function passed to `sort_by` is still a comparator. `sort_by_int_key` requires a named pure `(T) -> Int` function, evaluates that key once per item, uses a stable sort, and preserves the input and its aliases. `merge_sorted_by_int_key` stably merges sorted `List[List[T]]` feeds using the same key contract and returns `R_SORT_ORDER` if any feed is not already sorted by key. Native comparisons count against the guest instruction budget. Function values (`fn(Int) -> Int`) are named functions or closures (`fn(x: Int) -> Int: x + n`), cannot be compared (`E_FN_COMPARE`) and cannot reach JSON, CSV, TOML, SQLite, process, HTTP, file or print boundaries (`E_FN_NOT_SERIALIZABLE`); list builtins, sorts and `parallel_map` take either; `parallel_map` and `start` cannot capture a native resource, task or channel (`E_FN_CLOSURE`; `R_FN_CLOSURE` from a variable). Also `enum`, `match`, generics `fn f[T]`.

## Standard-library public signatures

```text
std:bytes — pub fn bytes_starts_with(value: Bytes, prefix: Bytes) -> Bool
std:bytes — pub fn bytes_ends_with(value: Bytes, suffix: Bytes) -> Bool
std:bytes — pub fn bytes_contains(value: Bytes, needle: Bytes) -> Bool
std:bytes — pub fn bytes_index_of(value: Bytes, needle: Bytes) -> Option[Int]
std:bytes — pub fn bytes_split(value: Bytes, delimiter: Bytes) -> List[Bytes]
std:bytes — pub fn bytes_replace(value: Bytes, needle: Bytes, replacement: Bytes) -> Bytes
std:calendar — pub fn calendar_parse(source: Text) -> Result[List[CalendarEvent], StdError]
std:calendar — pub fn calendar_parse_full(source: Text, floating_zone: Text = "") -> Result[CalendarFull, StdError]
std:calendar — pub fn calendar_new(events: List[CalendarFullEvent], name: Text = "") -> CalendarFull
std:calendar — pub fn calendar_todo(uid: Text, summary: Text, due: CalendarTime) -> CalendarTodo
std:calendar — pub fn calendar_journal(uid: Text, summary: Text, start: CalendarTime) -> CalendarJournal
std:calendar — pub fn calendar_on(day: Date) -> CalendarTime
std:calendar — pub fn calendar_at(local: LocalDateTime, zone: Text) -> Result[CalendarTime, TimeError]
std:calendar — pub fn calendar_event(uid: Text, summary: Text, start: CalendarTime, end: CalendarTime) -> CalendarFullEvent
std:calendar — pub fn calendar_write(calendar: CalendarFull, stamp: Instant, method: Text = "", product: Text = "-//Guion//std:calendar//EN") -> Result[Text, StdError]
std:cli — pub fn parse_cli(arguments: List[Text], options: List[CliOption]) -> Result[CliArgs, FileError]
std:cms — pub fn der_tlv(tag: Int, body: Bytes) -> Bytes
std:cms — pub fn der_sequence(items: List[Bytes]) -> Bytes
std:cms — pub fn der_oid(dotted: Text) -> Bytes
std:cms — pub fn der_integer(value: Int) -> Bytes
std:cms — pub fn der_octets(value: Bytes) -> Bytes
std:cms — pub fn der_time(unix_ms: Int) -> Result[Bytes, StdError]
std:cms — pub fn cms_key_identifier(public_key: Bytes) -> Bytes
std:cms — pub fn cms_self_issued_certificate(seed: Bytes, common_name: Text, serial: Int, not_before_ms: Int, not_after_ms: Int) -> Result[Bytes, StdError]
std:cms — pub fn cms_sign_detached(content: Bytes, seed: Bytes, signing_time_ms: Int, certificate: Option[Bytes]) -> Result[Bytes, StdError]
std:cms — pub fn der_read(data: Bytes, at: Int, limit: Int) -> Result[DerNode, StdError]
std:cms — pub fn der_children(data: Bytes, node: DerNode) -> Result[List[DerNode], StdError]
std:cms — pub fn der_value(data: Bytes, node: DerNode) -> Bytes
std:cms — pub fn der_whole(data: Bytes, node: DerNode) -> Bytes
std:cms — pub fn der_oid_text(body: Bytes) -> Text
std:cms — pub fn cms_read(der: Bytes) -> Result[CmsSigned, StdError]
std:cms — pub fn cms_verify_detached(der: Bytes, content: Bytes, public_key: Bytes) -> Result[Bool, StdError]
std:cms — pub fn cms_timestamp_digest(der: Bytes) -> Result[Bytes, StdError]
std:cms — pub fn cms_add_timestamp(der: Bytes, token: Bytes) -> Result[Bytes, StdError]
std:collections — pub fn list_get_text(values: List[Text], index: Int) -> Option[Text]
std:collections — pub fn list_get_int(values: List[Int], index: Int) -> Option[Int]
std:collections — pub fn map_get_text(values: Map[Text, Text], key: Text) -> Option[Text]
std:collections — pub fn map_get_int(values: Map[Text, Int], key: Text) -> Option[Int]
std:compress — pub fn gzip_compress(data: Bytes) -> Bytes
std:compress — pub fn gzip_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn zlib_compress(data: Bytes) -> Bytes
std:compress — pub fn zlib_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn gzip_compress_file(source: Text, destination: Text) -> Result[Int, StdError]
std:compress — pub fn gzip_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
std:compress — pub fn zstd_compress(data: Bytes) -> Bytes
std:compress — pub fn zstd_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn snappy_compress(data: Bytes) -> Bytes
std:compress — pub fn snappy_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn lz4_compress(data: Bytes) -> Bytes
std:compress — pub fn lz4_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn lz4_frame_compress(data: Bytes) -> Bytes
std:compress — pub fn lz4_frame_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn zstd_compress_level(data: Bytes, level: Int) -> Result[Bytes, StdError]
std:compress — pub fn zstd_train_dictionary(samples: List[Bytes], size: Int) -> Result[Bytes, StdError]
std:compress — pub fn zstd_compress_with_dictionary(data: Bytes, dictionary: Bytes, level: Int) -> Result[Bytes, StdError]
std:compress — pub fn zstd_decompress_with_dictionary(data: Bytes, dictionary: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn zstd_compress_parallel(data: Bytes, level: Int, workers: Int) -> Result[Bytes, StdError]
std:compress — pub fn zstd_compress_long(data: Bytes, level: Int, window_log: Int) -> Result[Bytes, StdError]
std:compress — pub fn zstd_decompress_window(data: Bytes, max_output: Int, max_window_log: Int) -> Result[Bytes, StdError]
std:compress — pub fn zstd_compress_file(source: Text, destination: Text, level: Int) -> Result[Int, StdError]
std:compress — pub fn zstd_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
std:compress — pub fn brotli_compress(data: Bytes) -> Bytes
std:compress — pub fn brotli_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn brotli_compress_level(data: Bytes, quality: Int, window_log: Int) -> Result[Bytes, StdError]
std:compress — pub fn brotli_decompress_window(data: Bytes, max_output: Int, max_window_log: Int) -> Result[Bytes, StdError]
std:compress — pub fn brotli_compress_file(source: Text, destination: Text, quality: Int) -> Result[Int, StdError]
std:compress — pub fn brotli_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
std:compress — pub fn bzip2_compress(data: Bytes) -> Bytes
std:compress — pub fn bzip2_compress_level(data: Bytes, level: Int) -> Result[Bytes, StdError]
std:compress — pub fn bzip2_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn bzip2_compress_file(source: Text, destination: Text, level: Int) -> Result[Int, StdError]
std:compress — pub fn bzip2_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
std:compress — pub fn xz_compress(data: Bytes) -> Bytes
std:compress — pub fn xz_compress_preset(data: Bytes, preset: Int, extreme: Bool, check: Text) -> Result[Bytes, StdError]
std:compress — pub fn xz_compress_filters(data: Bytes, filters: Text, check: Text) -> Result[Bytes, StdError]
std:compress — pub fn xz_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn xz_decompress_memlimit(data: Bytes, max_output: Int, memlimit: Int) -> Result[Bytes, StdError]
std:compress — pub fn lzma_alone_compress(data: Bytes, preset: Int, extreme: Bool) -> Result[Bytes, StdError]
std:compress — pub fn lzma_alone_compress_filters(data: Bytes, filters: Text) -> Result[Bytes, StdError]
std:compress — pub fn lzma_alone_decompress(data: Bytes, max_output: Int, memlimit: Int) -> Result[Bytes, StdError]
std:compress — pub fn lzma_raw_compress(data: Bytes, filters: Text) -> Result[Bytes, StdError]
std:compress — pub fn lzma_raw_decompress(data: Bytes, filters: Text, max_output: Int, memlimit: Int) -> Result[Bytes, StdError]
std:compress — pub fn lzma_is_check_supported(check: Text) -> Bool
std:compress — pub fn xz_compress_file(source: Text, destination: Text, preset: Int, extreme: Bool) -> Result[Int, StdError]
std:compress — pub fn xz_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
std:compress — pub fn lzma_alone_compress_file(source: Text, destination: Text, preset: Int, extreme: Bool) -> Result[Int, StdError]
std:compress — pub fn lzma_alone_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
std:compress — pub fn lzma_raw_compress_file(source: Text, destination: Text, filters: Text) -> Result[Int, StdError]
std:compress — pub fn lzma_raw_decompress_file(source: Text, destination: Text, filters: Text) -> Result[Int, StdError]
std:compress — pub fn gzip_compress_level(data: Bytes, level: Int) -> Result[Bytes, StdError]
std:compress — pub fn zlib_compress_level(data: Bytes, level: Int) -> Result[Bytes, StdError]
std:compress — pub fn deflate_compress(data: Bytes, level: Int) -> Result[Bytes, StdError]
std:compress — pub fn deflate_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn zlib_compress_with_dictionary(data: Bytes, dictionary: Bytes, level: Int) -> Result[Bytes, StdError]
std:compress — pub fn zlib_decompress_with_dictionary(data: Bytes, dictionary: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn deflate_compress_with_dictionary(data: Bytes, dictionary: Bytes, level: Int) -> Result[Bytes, StdError]
std:compress — pub fn deflate_decompress_with_dictionary(data: Bytes, dictionary: Bytes, max_output: Int) -> Result[Bytes, StdError]
std:compress — pub fn crc32(data: Bytes) -> Int
std:compress — pub fn adler32(data: Bytes) -> Int
std:compress — pub fn crc32_update(crc: Int, data: Bytes) -> Int
std:compress — pub fn adler32_update(adler: Int, data: Bytes) -> Int
std:compress — pub fn gzip_compress_file_level(source: Text, destination: Text, level: Int) -> Result[Int, StdError]
std:cookie — pub fn cookie_new(name: Text, value: Text) -> Result[Cookie, HttpFailure]
std:cookie — pub fn cookie_http_only(c: Cookie, enabled: Bool) -> Cookie
std:cookie — pub fn cookie_secure(c: Cookie, enabled: Bool) -> Cookie
std:cookie — pub fn cookie_same_site(c: Cookie, mode: Text) -> Result[Cookie, HttpFailure]
std:cookie — pub fn cookie_path(c: Cookie, path: Text) -> Result[Cookie, HttpFailure]
std:cookie — pub fn cookie_domain(c: Cookie, domain: Text) -> Result[Cookie, HttpFailure]
std:cookie — pub fn cookie_max_age(c: Cookie, seconds: Int) -> Result[Cookie, HttpFailure]
std:cookie — pub fn cookie_expires(c: Cookie, instant: Instant) -> Result[Cookie, HttpFailure]
std:cookie — pub fn cookie_serialize(c: Cookie) -> Result[Text, HttpFailure]
std:cookie — pub fn response_add_cookie(response: Response, c: Cookie) -> Result[Response, HttpFailure]
std:cookie — pub fn cookie_parse(header: Text) -> Map[Text, Text]
std:cookie — pub fn cookie_parse_set(line: Text) -> Result[Cookie, HttpFailure]
std:crypto — pub fn crypto_hmac_sha256(key: Bytes, body: Bytes) -> Bytes
std:crypto — pub fn crypto_verify_hmac_sha256(key: Bytes, body: Bytes, expected: Bytes) -> Bool
std:crypto — pub fn crypto_sha256(data: Bytes) -> Bytes
std:crypto — pub fn crypto_sha256_text(text: Text) -> Bytes
std:crypto — pub fn crypto_sha512(data: Bytes) -> Bytes
std:crypto — pub fn crypto_sha3_512(data: Bytes) -> Bytes
std:crypto — pub fn crypto_rsa_verify(modulus: Bytes, exponent: Bytes, message: Bytes, signature: Bytes, scheme: Text) -> Result[Bool, StdError]
std:crypto — pub fn crypto_ecdsa_p256_verify(public_key: Bytes, message: Bytes, signature: Bytes) -> Result[Bool, StdError]
std:crypto — pub fn crypto_bls12381_verify_g1(public_key: Bytes, message: Bytes, signature: Bytes, dst: Bytes) -> Result[Bool, StdError]
std:crypto — pub fn crypto_tlock_encrypt(round: Int, chain_hash: Bytes, public_key: Bytes, plaintext: Bytes) -> Result[Text, StdError]
std:crypto — pub fn crypto_tlock_decrypt(armored: Text, round_signature: Bytes) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_tlock_round(armored: Text) -> Result[Int, StdError]
std:crypto — pub fn crypto_tlock_chain_hash(armored: Text) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_seal(key: Bytes, plaintext: Bytes, aad: Bytes) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_seal_with_nonce(key: Bytes, nonce: Bytes, plaintext: Bytes, aad: Bytes) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_open(key: Bytes, sealed: Bytes, aad: Bytes) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_x509_verify_issued_by(certificate_der: Bytes, issuer_der: Bytes) -> Result[Bool, StdError]
std:crypto — pub fn crypto_x509_dns_names(der: Bytes) -> Result[List[Text], StdError]
std:crypto — pub fn crypto_x509_validity(der: Bytes) -> Result[List[Int], StdError]
std:crypto — pub fn crypto_ed25519_public_key(seed: Bytes) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_ed25519_sign(seed: Bytes, message: Bytes) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_ed25519_verify(public_key: Bytes, message: Bytes, signature: Bytes) -> Result[Bool, StdError]
std:crypto — pub fn crypto_x25519_public_key(seed: Bytes) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_x25519(seed: Bytes, public_key: Bytes) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_hkdf_sha256(ikm: Bytes, salt: Bytes, info: Bytes, length: Int) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_argon2id(passphrase: Bytes, salt: Bytes, memory_kib: Int, passes: Int, lanes: Int, length: Int) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_tsa_request(digest: Bytes, nonce: Bytes) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_tsa_response_token(response: Bytes) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_tsa_certificates(token: Bytes) -> Result[List[Bytes], StdError]
std:crypto — pub fn crypto_tsa_verify(token: Bytes, digest: Bytes, tsa_cert: Bytes, issuer_cert: Bytes) -> Result[Option[TsaToken], StdError]
std:crypto — pub fn crypto_x509_rsa_public_key(der: Bytes) -> Result[List[Bytes], StdError]
std:crypto — pub fn crypto_pem_decode(text: Text) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_sha256_file(path: Text) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_random_max_bytes() -> Int
std:crypto — pub fn crypto_random_bytes(count: Int) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_random_hex(count: Int) -> Result[Text, StdError]
std:crypto — pub fn crypto_random_base64url(count: Int) -> Result[Text, StdError]
std:crypto — pub fn crypto_sha1(data: Bytes) -> Bytes
std:crypto — pub fn bytes_xor_key(data: Bytes, key: Bytes) -> Bytes
std:crypto — pub fn crypto_pbkdf2_sha256(password: Bytes, salt: Bytes, iterations: Int, length: Int) -> Result[Bytes, StdError]
std:crypto — pub fn crypto_md5(data: Bytes) -> Bytes
std:csv — pub fn csv_open_reader(path: Text) -> Result[FileReader, FileError]
std:csv — pub fn csv_next_row(reader: FileReader) -> Result[Option[CsvRow], FileError]
std:csv — pub fn csv_encode_rows(rows: List[List[Text]]) -> Result[Text, FileError]
std:csv — pub fn csv_list(items: List[Text]) -> Text
std:csv — pub fn csv_read_columns_with(path: Text, options: Map[Text, Text]) -> Result[List[CsvColumn], FileError]
std:csv — pub fn csv_read_columns_bytes(data: Bytes, options: Map[Text, Text]) -> Result[List[CsvColumn], FileError]
std:csv — pub fn csv_open_columns(path: Text, options: Map[Text, Text]) -> Result[FileReader, FileError]
std:csv — pub fn csv_next_columns(reader: FileReader, rows: Int) -> Result[Option[List[CsvColumn]], FileError]
std:currency_data — pub fn currency_minor_units(code: Text) -> Option[Int]
std:decimal — pub fn decimal_zero() -> Decimal
std:decimal — pub fn decimal_from_int(value: Int) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_parse(text: Text) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_to_text(value: Decimal) -> Text
std:decimal — pub fn decimal_add(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_sub(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_mul(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_div(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_div_floor(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_rem(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_neg(a: Decimal) -> Decimal
std:decimal — pub fn decimal_abs(a: Decimal) -> Decimal
std:decimal — pub fn decimal_compare(a: Decimal, b: Decimal) -> Int
std:decimal — pub fn decimal_round(value: Decimal, places: Int, mode: Text) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_pow_int(base: Decimal, exponent: Int) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_is_integer(value: Decimal) -> Bool
std:decimal — pub fn decimal_to_int(value: Decimal) -> Int
std:decimal — pub fn decimal_to_float(value: Decimal) -> Result[Float64, StdError]
std:decimal — pub fn decimal_from_float(value: Float64) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_pi() -> Decimal
std:decimal — pub fn decimal_sqrt(x: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_exp(x: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_ln(x: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_log10(x: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_log(x: Decimal, base: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_pow(base: Decimal, exponent: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_sin(x: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_cos(x: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_tan(x: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_atan(x: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_atan2(y: Decimal, x: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_asin(x: Decimal) -> Result[Decimal, StdError]
std:decimal — pub fn decimal_acos(x: Decimal) -> Result[Decimal, StdError]
std:diff — pub fn diff_work_limit() -> Int
std:diff — pub fn diff_items(old: List[Text], new: List[Text]) -> Diff
std:diff — pub fn diff_words(old: Text, new: Text) -> Diff
std:diff — pub fn diff_blocks(old: List[Text], new: List[Text]) -> List[DiffBlock]
std:document — pub fn document_limits_default() -> DocumentLimits
std:document — pub fn document_read_limited(data: Bytes, format: Text, changes: Bool, limits: DocumentLimits) -> Result[Document, StdError]
std:document — pub fn document_read(data: Bytes, format: Text = "", changes: Bool = false) -> Result[Document, StdError]
std:document — pub fn rtf_text(rtf: Bytes) -> RtfText
std:document — pub fn document_blocks_text(blocks: List[DocumentBlock]) -> Text
std:document — pub fn document_to_text(document: Document) -> Text
std:document — pub fn document_to_html(document: Document) -> Text
std:document — pub fn office_run(text: Text, format: Map[Text, Text] = {}) -> OfficeRun
std:document — pub fn office_block(kind: Text, runs: List[OfficeRun] = []) -> OfficeBlock
std:document — pub fn office_section() -> OfficeSection
std:document — pub fn office_text(blocks: List[OfficeBlock]) -> OfficeText
std:document — pub fn office_text_read_limited(data: Bytes, format: Text, limits: DocumentLimits) -> Result[OfficeText, StdError]
std:document — pub fn office_text_read(data: Bytes, format: Text = "") -> Result[OfficeText, StdError]
std:document — pub fn office_text_write(document: OfficeText, format: Text) -> Result[Bytes, StdError]
std:document — pub fn office_text_losses(document: OfficeText, format: Text) -> List[Text]
std:encoding — pub fn base64_encode(data: Bytes) -> Text
std:encoding — pub fn base64_decode(text: Text) -> Result[Bytes, StdError]
std:encoding — pub fn base64url_encode(data: Bytes) -> Text
std:encoding — pub fn base64url_decode(text: Text) -> Result[Bytes, StdError]
std:encoding — pub fn hex_encode(data: Bytes) -> Text
std:encoding — pub fn hex_decode(text: Text) -> Result[Bytes, StdError]
std:encoding — pub fn encoding_utf8_decode(data: Bytes) -> Result[Text, StdError]
std:encoding — pub fn encoding_utf8_decode_lossy(data: Bytes) -> Text
std:encoding — pub fn encoding_utf8_encode(text: Text) -> Bytes
std:encoding — pub fn dagcbor_encode(value: Json) -> Result[Bytes, StdError]
std:encoding — pub fn dagcbor_decode(data: Bytes) -> Result[Json, StdError]
std:encoding — pub fn encoding_decode(data: Bytes, label: Text) -> Result[Text, StdError]
std:encoding — pub fn encoding_decode_strict(data: Bytes, label: Text) -> Result[Text, StdError]
std:encoding — pub fn encoding_name(label: Text) -> Result[Text, StdError]
std:encoding — pub fn quoted_printable_decode(text: Bytes) -> Bytes
std:encoding — pub fn quoted_printable_encode(data: Bytes) -> Bytes
std:encoding — pub fn base32_lower_encode(data: Bytes) -> Text
std:encoding — pub fn base32_lower_decode(text: Text) -> Result[Bytes, StdError]
std:encoding — pub fn varint_encode(value: Int) -> Bytes
std:encoding — pub fn varint_decode(data: Bytes, at: Int) -> Result[List[Int], StdError]
std:encoding — pub fn base58btc_encode(data: Bytes) -> Text
std:encoding — pub fn base58btc_decode(text: Text) -> Result[Bytes, StdError]
std:encoding — pub fn multibase_encode(base: Text, data: Bytes) -> Result[Text, StdError]
std:encoding — pub fn multibase_decode(text: Text) -> Result[Bytes, StdError]
std:encoding — pub fn did_key_from_ed25519(public_key: Bytes) -> Result[Text, StdError]
std:encoding — pub fn did_key_ed25519_public_key(did: Text) -> Result[Bytes, StdError]
std:encoding — pub fn cid_v1_bytes(codec: Int, multihash_code: Int, digest: Bytes) -> Bytes
std:encoding — pub fn cid_v1(codec: Int, multihash_code: Int, digest: Bytes) -> Text
std:encoding — pub fn cid_from_bytes(data: Bytes) -> Result[CidParts, StdError]
std:encoding — pub fn cid_parse(text: Text) -> Result[CidParts, StdError]
std:font — pub fn font_read(data: Bytes) -> Result[Font, StdError]
std:font — pub fn font_has(font: Font, tag: Text) -> Bool
std:font — pub fn font_table(font: Font, tag: Text) -> Result[Bytes, StdError]
std:font — pub fn font_metrics(font: Font) -> Result[FontMetrics, StdError]
std:font — pub fn font_advance(font: Font, glyph: Int) -> Result[List[Int], StdError]
std:font — pub fn font_name(font: Font, name_id: Int) -> Result[Text, StdError]
std:font — pub fn font_cmap(font: Font) -> Result[Map[Text, Int], StdError]
std:font — pub fn font_axes(font: Font) -> Result[List[FontAxis], StdError]
std:font — pub fn font_glyph_class(font: Font, glyph: Int) -> Result[Int, StdError]
std:font — pub fn font_glyph(font: Font, glyph: Int) -> Result[FontGlyph, StdError]
std:font — pub fn font_normalize(font: Font, axes: Map[Text, Float64]) -> Result[List[Float64], StdError]
std:font — pub fn font_variable_advance(font: Font, glyph: Int, axes: Map[Text, Float64]) -> Result[Float64, StdError]
std:font — pub fn font_instance(font: Font, axes: Map[Text, Float64]) -> Result[Bytes, StdError]
std:font — pub fn font_subset(font: Font, glyphs: List[Int]) -> Result[FontSubset, StdError]
std:font — pub fn font_instance_subset(font: Font, axes: Map[Text, Float64], glyphs: List[Int]) -> Result[FontSubset, StdError]
std:font — pub fn font_cff_index(d: Bytes, at: Int) -> Result[List[Int], StdError]
std:font — pub fn font_cff_glyph_count(font: Font) -> Result[Int, StdError]
std:font — pub fn font_math(font: Font) -> Result[FontMath, StdError]
std:formula — pub fn formula_compile(source: Text, version: Int) -> Result[Formula, FormulaError]
std:formula — pub fn formula_asks(f: Formula) -> List[FAsk]
std:formula — pub fn formula_several(f: Formula) -> Bool
std:formula — pub fn formula_changes(f: Formula) -> Bool
std:formula — pub fn formula_dynamic(f: Formula) -> Bool
std:formula — pub fn formula_answer(f: Formula, given: FGiven) -> FAnswer
std:formula — pub fn formula_read(text: Text) -> FValue
std:formula — pub fn formula_refs(f: Formula) -> List[Text]
std:formula — pub fn formula_ranges(f: Formula) -> List[FRange]
std:formula — pub fn formula_source(f: Formula) -> Text
std:formula — pub fn formula_eval(f: Formula, values: Map[Text, FValue], blocks: List[List[List[FValue]]], now_ms: Int, zone: Text) -> FValue
std:formula2_array — pub fn r2_call(id: Int, args: List[FValue], blocks: List[List[List[FValue]]], seed: Int) -> F2Out
std:formula2_array — pub fn r2_list(id: Int, args: List[FValue], blocks: List[List[List[FValue]]]) -> F2Out
std:formula2_base — pub fn f2_one(v: FValue) -> F2Out
std:formula2_base — pub fn f2_many(rows: List[List[FValue]]) -> F2Out
std:formula2_base — pub fn f2_bad() -> FValue
std:formula2_base — pub fn f2_num_error() -> FValue
std:formula2_base — pub fn f2_na() -> FValue
std:formula2_base — pub fn f2_epoch() -> Int
std:formula2_base — pub fn q_bad() -> Decimal
std:formula2_base — pub fn q_failed(a: Decimal) -> Bool
std:formula2_base — pub fn q_int(n: Int) -> Decimal
std:formula2_base — pub fn q_add(a: Decimal, b: Decimal) -> Decimal
std:formula2_base — pub fn q_sub(a: Decimal, b: Decimal) -> Decimal
std:formula2_base — pub fn q_mul(a: Decimal, b: Decimal) -> Decimal
std:formula2_base — pub fn q_div(a: Decimal, b: Decimal) -> Decimal
std:formula2_base — pub fn q_neg(a: Decimal) -> Decimal
std:formula2_base — pub fn q_abs(a: Decimal) -> Decimal
std:formula2_base — pub fn q_exp(a: Decimal) -> Decimal
std:formula2_base — pub fn q_ln(a: Decimal) -> Decimal
std:formula2_base — pub fn q_sqrt(a: Decimal) -> Decimal
std:formula2_base — pub fn q_pow(a: Decimal, b: Decimal) -> Decimal
std:formula2_base — pub fn q_round(a: Decimal, places: Int, mode: Text) -> Decimal
std:formula2_base — pub fn q_cmp(a: Decimal, b: Decimal) -> Int
std:formula2_base — pub fn q_floor(a: Decimal) -> Int
std:formula2_base — pub fn q_whole(a: Decimal) -> Bool
std:formula2_base — pub fn q_out(a: Decimal) -> FValue
std:formula2_base — pub fn q_snap(a: Decimal) -> Decimal
std:formula2_base — pub fn q_size(a: Decimal) -> Int
std:formula2_base — pub fn q_digits(a: Decimal, digits: Int) -> Decimal
std:formula2_base — pub fn q_out_near(a: Decimal) -> FValue
std:formula2_base — pub fn f2_seconds(days: Decimal) -> Int
std:formula2_base — pub fn f2_number_text(d: Decimal) -> Text
std:formula2_base — pub fn f2_plain(d: Decimal) -> Text
std:formula2_base — pub fn f2_repeat(piece: Text, times: Int) -> Text
std:formula2_base — pub fn f2_date_text(days: Decimal) -> Text
std:formula2_base — pub fn f2_time_text(days: Decimal) -> Text
std:formula2_base — pub fn f2_text(v: FValue) -> Text
std:formula2_base — pub fn f2_read(text: Text) -> FValue
std:formula2_base — pub fn fu_strip(text: Text) -> Text
std:formula2_base — pub fn f2_number(v: FValue) -> FValue
std:formula2_base — pub fn f2_bool(v: FValue) -> FValue
std:formula2_base — pub fn f2_day(v: FValue) -> FValue
std:formula2_base — pub fn f2_convert(v: FValue, code: Int) -> FValue
std:formula2_base — pub fn a2_has(args: List[FValue], i: Int) -> Bool
std:formula2_base — pub fn a2_num(args: List[FValue], i: Int, otherwise: Decimal) -> Decimal
std:formula2_base — pub fn a2_int(args: List[FValue], i: Int, otherwise: Int) -> Int
std:formula2_base — pub fn a2_flag(args: List[FValue], i: Int, otherwise: Bool) -> Bool
std:formula2_base — pub fn a2_text(args: List[FValue], i: Int, otherwise: Text) -> Text
std:formula2_base — pub fn a2_rows(args: List[FValue], blocks: List[List[List[FValue]]], i: Int) -> List[List[FValue]]
std:formula2_base — pub fn a2_cells(args: List[FValue], blocks: List[List[List[FValue]]], i: Int) -> List[FValue]
std:formula2_base — pub fn f2_first_error(cells: List[FValue]) -> FValue
std:formula2_base — pub fn s2_fail(v: FValue) -> F2Seq
std:formula2_base — pub fn s2_seq(args: List[FValue], blocks: List[List[List[FValue]]], first: Int, stop: Int, every: Bool) -> F2Seq
std:formula2_base — pub fn s2_cells(cells: List[FValue]) -> F2Seq
std:formula2_base — pub fn s2_out(d: Decimal, seq: F2Seq) -> FValue
std:formula2_base — pub fn s2_sum(items: List[Decimal]) -> Decimal
std:formula2_base — pub fn s2_mean(items: List[Decimal]) -> Decimal
std:formula2_base — pub fn s2_squares(items: List[Decimal]) -> Decimal
std:formula2_base — pub fn s2_sorted(items: List[Decimal]) -> List[Decimal]
std:formula2_base — pub fn f2_text_cmp(a: Text, b: Text) -> Int
std:formula2_base — pub fn f2_cmp(a: FValue, b: FValue) -> Int
std:formula2_base — pub fn f2_same(a: FValue, b: FValue) -> Bool
std:formula2_base — pub fn w2_is(text: Text) -> Bool
std:formula2_base — pub fn w2_pieces(pattern: Text) -> List[Text]
std:formula2_base — pub fn w2_fits(pieces: List[Text], cs: List[Text], at: Int, open: Bool) -> Bool
std:formula2_base — pub fn c2_crit(c: FValue) -> F2Crit
std:formula2_base — pub fn c2_match(cr: F2Crit, cell: FValue) -> Bool
std:formula2_date — pub fn y2_call(id: Int, args: List[FValue], blocks: List[List[List[FValue]]], now_ms: Int, zone: Text) -> FValue
std:formula2_dist — pub fn d2_lgamma(x0: Decimal) -> Decimal
std:formula2_dist — pub fn d2_gamma_lower(a: Decimal, x: Decimal) -> Decimal
std:formula2_dist — pub fn d2_gamma_upper(a: Decimal, x: Decimal) -> Decimal
std:formula2_dist — pub fn d2_beta_lower(a: Decimal, b: Decimal, x: Decimal) -> Decimal
std:formula2_dist — pub fn d2_normal(z: Decimal) -> Decimal
std:formula2_dist — pub fn d2_t_upper(t: Decimal, free: Decimal) -> Decimal
std:formula2_dist — pub fn d2_f_upper(x: Decimal, a: Decimal, b: Decimal) -> Decimal
std:formula2_dist — pub fn d2_call(id: Int, args: List[FValue]) -> FValue
std:formula2_eval — pub fn f2_answer(f: Formula, given: FGiven) -> FAnswer
std:formula2_file — pub fn formula_one_cell(source: Text, many: List[Text]) -> Result[Text, FormulaError]
std:formula2_file — pub fn formula_from_file(text: Text, format: Text) -> Result[SheetFormula, FormulaError]
std:formula2_file — pub fn formula_to_file(source: Text, names: Map[Text, Text], many: List[Text], format: Text) -> Result[FileFormula, FormulaError]
std:formula2_format — pub fn formula_text(value: FValue, code: Text) -> FValue
std:formula2_help — pub fn formula_functions() -> List[FormulaHelp]
std:formula2_math — pub fn m2_gcd(a: Int, b: Int) -> Int
std:formula2_math — pub fn m2_choose(n: Int, k0: Int) -> Int
std:formula2_math — pub fn m2_base(n: Int, base: Int, length: Int) -> Text
std:formula2_math — pub fn m2_unbase(text: Text, base: Int) -> Int
std:formula2_math — pub fn m2_random(seed: Int) -> Int
std:formula2_math — pub fn m2_random_share(seed: Int) -> Decimal
std:formula2_math — pub fn m2_random_whole(seed: Int, low: Int, high: Int) -> Int
std:formula2_math — pub fn fu_sign(x: Decimal) -> Int
std:formula2_math — pub fn m2_call(id: Int, args: List[FValue], seed: Int) -> FValue
std:formula2_money — pub fn o2_call(id: Int, args: List[FValue], blocks: List[List[List[FValue]]]) -> FValue
std:formula2_names — pub fn m3_to_file(name: Text, format: Text) -> Text
std:formula2_names — pub fn m3_from_ods(name: Text) -> Text
std:formula2_registry — pub fn f2_lookup(name: Text) -> Option[F2Info]
std:formula2_sheet — pub fn f2_from_sheet(text: Text, separator: Text) -> Result[List[List[Text]], FormulaError]
std:formula2_sheet — pub fn f2_from_words(text: Text, separator: Text, format: Text) -> Result[List[List[Text]], FormulaError]
std:formula2_sheet — pub fn f2_replace(source: Text, keys: Map[Text, Text], texts: Map[Text, Text]) -> Result[Text, FormulaError]
std:formula2_sheet — pub fn f2_shown_name(name: Text) -> Text
std:formula2_sheet — pub fn f2_to_sheet(source: Text, names: Map[Text, Text], separator: Text) -> Result[Text, FormulaError]
std:formula2_sheet — pub fn f2_to_words(source: Text, names: Map[Text, Text], format: Text) -> Result[Text, FormulaError]
std:formula2_stats — pub fn s2_median(sorted: List[Decimal]) -> Decimal
std:formula2_stats — pub fn s2_subtotal(args: List[FValue], blocks: List[List[List[FValue]]]) -> FValue
std:formula2_stats — pub fn s2_logical(id: Int, args: List[FValue], blocks: List[List[List[FValue]]]) -> FValue
std:formula2_stats — pub fn s2_call(id: Int, args: List[FValue], blocks: List[List[List[FValue]]]) -> FValue
std:formula2_syntax — pub fn f2_arity(name: Text, info: F2Info, count: Int) -> Text
std:formula2_syntax — pub fn f2_param(info: F2Info, i: Int) -> Int
std:formula2_syntax — pub fn f2_compile(source: Text) -> Result[Formula, FormulaError]
std:formula2_text — pub fn t2_marks(t: Text, marks: List[Text], fold: Bool) -> List[List[Int]]
std:formula2_text — pub fn t2_call(id: Int, args: List[FValue], blocks: List[List[List[FValue]]]) -> FValue
std:formula2_units — pub fn u2_call(id: Int, args: List[FValue]) -> FValue
std:formula_eval — pub fn fe_binary(op: Int, l: FValue, r: FValue) -> FValue
std:formula_eval — pub fn fe_neg(v: FValue) -> FValue
std:formula_eval — pub fn fe_not(v: FValue) -> FValue
std:formula_eval — pub fn fe_power(l0: FValue, r0: FValue) -> FValue
std:formula_eval — pub fn fe_sum_slow(regs: List[FValue], argtab: List[Int], a_idx: Int, argc: Int, blocks: List[List[List[FValue]]]) -> FValue
std:formula_eval — pub fn fe_sum_fast(regs: List[FValue], argtab: List[Int], a_idx: Int, argc: Int, blocks: List[List[List[FValue]]]) -> FValue
std:formula_eval — pub fn fe_reduce_fast(fid: Int, regs: List[FValue], argtab: List[Int], a_idx: Int, argc: Int, blocks: List[List[List[FValue]]]) -> FValue
std:formula_fn_date — pub fn fd_call(fid: Int, args: List[FValue], now_ms: Int, zone: Text) -> FValue
std:formula_fn_finance — pub fn ffin_call(fid: Int, args: List[FValue], blocks: List[List[List[FValue]]]) -> FValue
std:formula_fn_info — pub fn fi_read(source: Text) -> FValue
std:formula_fn_info — pub fn fi_call(fid: Int, args: List[FValue]) -> FValue
std:formula_fn_lookup — pub fn fl_call(fid: Int, args: List[FValue], blocks: List[List[List[FValue]]]) -> FValue
std:formula_fn_math — pub fn fm_call(fid: Int, args: List[FValue], blocks: List[List[List[FValue]]]) -> FValue
std:formula_fn_stats — pub fn fst_crit(c: FValue) -> Crit
std:formula_fn_stats — pub fn fst_match(cr: Crit, cell: FValue) -> Bool
std:formula_fn_stats — pub fn fst_call(fid: Int, args: List[FValue], blocks: List[List[List[FValue]]]) -> FValue
std:formula_fn_text — pub fn ft_call(fid: Int, args: List[FValue]) -> FValue
std:formula_fn_util — pub fn fu_zero() -> Decimal
std:formula_fn_util — pub fn fu_from(r: Result[Decimal, StdError]) -> FValue
std:formula_fn_util — pub fn fu_minor(code: Text) -> Int
std:formula_fn_util — pub fn fu_money(r: Result[Decimal, StdError], code: Text) -> FValue
std:formula_fn_util — pub fn fu_num_of(v: FValue) -> Option[Decimal]
std:formula_fn_util — pub fn fu_text_of(v: FValue) -> Option[Text]
std:formula_fn_util — pub fn fu_to_int(d: Decimal) -> Int
std:formula_fn_util — pub fn fu_floor_int(d: Decimal) -> Int
std:formula_fn_util — pub fn fu_int_of(v: FValue) -> Option[Int]
std:formula_fn_util — pub fn fu_int_value(i: Int) -> FValue
std:formula_fn_util — pub fn fu_elem(r: Result[Decimal, StdError]) -> FValue
std:formula_fn_util — pub fn fu_seq_fail(code: Text) -> NumSeq
std:formula_fn_util — pub fn fu_seq_run(groups: List[List[FValue]], ranged: List[Bool], mixed: Bool) -> NumSeq
std:formula_fn_util — pub fn fu_flatten(rows: List[List[FValue]]) -> List[FValue]
std:formula_fn_util — pub fn fu_seq(args: List[FValue], blocks: List[List[List[FValue]]], mixed: Bool) -> NumSeq
std:formula_fn_util — pub fn fu_seq_cells(cells: List[FValue]) -> NumSeq
std:formula_fn_util — pub fn fu_out(r: Result[Decimal, StdError], seq: NumSeq) -> FValue
std:formula_fn_util — pub fn fu_sum_items(items: List[Decimal]) -> Result[Decimal, StdError]
std:formula_fn_util — pub fn fu_variance(items: List[Decimal], sample: Bool) -> Result[Decimal, StdError]
std:formula_fn_util — pub fn fu_days_from_civil(year: Int, month: Int, day: Int) -> Int
std:formula_fn_util — pub fn fu_civil_from_days(days: Int) -> List[Int]
std:formula_fn_util — pub fn fu_is_leap(year: Int) -> Bool
std:formula_fn_util — pub fn fu_days_in_month(year: Int, month: Int) -> Int
std:formula_functions — pub fn fx_num(v: FValue) -> Decimal
std:formula_functions — pub fn ff_call(fid: Int, args: List[FValue], blocks: List[List[List[FValue]]], now_ms: Int, zone: Text) -> FValue
std:formula_registry — pub fn ff_lookup(name: Text) -> Option[FnInfo]
std:formula_sheet — pub fn formula_from_spreadsheet(text: Text, separator: Text, version: Int) -> Result[SheetFormula, FormulaError]
std:formula_sheet — pub fn formula_rename_refs(source: Text, version: Int, keys: Map[Text, Text]) -> Result[Text, FormulaError]
std:formula_sheet — pub fn formula_replace_refs(source: Text, keys: Map[Text, Text], texts: Map[Text, Text]) -> Result[Text, FormulaError]
std:formula_sheet — pub fn formula_to_spreadsheet(source: Text, version: Int, names: Map[Text, Text], separator: Text) -> Result[Text, FormulaError]
std:formula_syntax — pub fn fs_err(code: Text, message: Text, bytes: Bytes, ascii: Bool, start: Int, end: Int) -> FormulaError
std:formula_syntax — pub fn fs_slice(bytes: Bytes, a: Int, b: Int) -> Text
std:formula_syntax — pub fn fs_size_error(source: Text, bytes: Bytes) -> FormulaError
std:formula_syntax — pub fn fs_lex(bytes: Bytes, ascii: Bool) -> Result[FLex, FormulaError]
std:formula_syntax — pub fn fs_lex_in(bytes: Bytes, ascii: Bool, version: Int) -> Result[FLex, FormulaError]
std:formula_syntax — pub fn fs_match_close(kinds: List[Int], open: Int) -> Int
std:formula_syntax — pub fn fs_plural(n: Int) -> Text
std:formula_syntax — pub fn fs_number_const(text: Text) -> Result[FValue, Bool]
std:formula_syntax — pub fn fs_slot(s: Int, nconst: Int, nref: Int) -> Int
std:formula_syntax — pub fn fs_split(code: List[Int], nconst: Int, nref: Int) -> List[List[Int]]
std:formula_syntax — pub fn fs_registers(consts: List[FValue], count: Int) -> List[FValue]
std:formula_syntax — pub fn fs_push5(code: List[Int], op: Int, dst: Int, a: Int, b: Int, c: Int) -> List[Int]
std:formula_syntax — pub fn fs_compile(source: Text, version: Int) -> Result[Formula, FormulaError]
std:formula_types — pub fn fv_norm(d: Decimal) -> Decimal
std:formula_types — pub fn fv_empty() -> FValue
std:formula_types — pub fn fv_number(d: Decimal) -> FValue
std:formula_types — pub fn fv_text(t: Text) -> FValue
std:formula_types — pub fn fv_bool(b: Bool) -> FValue
std:formula_types — pub fn fv_date(days: Int) -> FValue
std:formula_types — pub fn fv_time(days: Decimal) -> FValue
std:formula_types — pub fn fv_moment(days: Decimal) -> FValue
std:formula_types — pub fn fv_place(sheet: Text, top: Int, left: Int, bottom: Int, right: Int) -> FValue
std:formula_types — pub fn fv_money(amount: Decimal, code: Text) -> FValue
std:formula_types — pub fn fv_error(code: Text) -> FValue
std:formula_types — pub fn fv_equal(a: FValue, b: FValue) -> Bool
std:formula_types — pub fn formula_error_name(code: Text) -> Text
std:formula_types — pub fn formula_versions() -> List[Int]
std:fs — pub fn fs_read_text(path: Text) -> Result[Text, StdError]
std:fs — pub fn fs_open_lines(path: Text) -> Result[FileReader, FileError]
std:fs — pub fn fs_next_line(reader: FileReader) -> Result[Option[SourceLine], FileError]
std:fs — pub fn fs_close_reader(reader: FileReader) -> Result[Unit, FileError]
std:fs — pub fn fs_open_writer(path: Text) -> Result[FileWriter, FileError]
std:fs — pub fn fs_write(writer: FileWriter, text: Text) -> Result[Unit, FileError]
std:fs — pub fn fs_write_bytes(writer: FileWriter, data: Bytes) -> Result[Unit, FileError]
std:fs — pub fn fs_close_writer(writer: FileWriter) -> Result[Unit, FileError]
std:fs — pub fn fs_exists(path: Text) -> Result[Bool, FileError]
std:fs — pub fn fs_kind(path: Text) -> Result[Text, FileError]
std:fs — pub fn fs_size(path: Text) -> Result[Int, FileError]
std:fs — pub fn fs_read_range(path: Text, start: Int, length: Int) -> Result[Bytes, FileError]
std:fs — pub fn fs_modified_ms(path: Text) -> Result[Int, FileError]
std:fs — pub fn fs_list_dir(path: Text) -> Result[List[Text], FileError]
std:fs — pub fn fs_make_dir(path: Text) -> Result[Unit, FileError]
std:fs — pub fn fs_remove(path: Text) -> Result[Unit, FileError]
std:fs — pub fn fs_remove_all(path: Text) -> Result[Unit, FileError]
std:fs — pub fn fs_rename(from: Text, to: Text) -> Result[Unit, FileError]
std:fs — pub fn fs_copy(from: Text, to: Text) -> Result[Int, FileError]
std:fs — pub fn fs_set_mode(path: Text, mode: Int) -> Result[Unit, FileError]
std:fs — pub fn fs_mode(path: Text) -> Result[Int, FileError]
std:fs — pub fn fs_disk_usage(path: Text) -> Result[Int, FileError]
std:fs — pub fn fs_free_space(path: Text) -> Result[Int, FileError]
std:fs — pub fn fs_is_link(path: Text) -> Result[Bool, FileError]
std:fs — pub fn fs_make_link(target: Text, link: Text) -> Result[Unit, FileError]
std:fs — pub fn fs_temp_dir(prefix: Text) -> Result[Text, FileError]
std:fs — pub fn fs_temp_file(prefix: Text) -> Result[Text, FileError]
std:html — pub fn html_limits_default() -> HtmlLimits
std:html — pub fn html_parse(source: Bytes) -> Result[HtmlDocument, StdError]
std:html — pub fn html_parse_limits(source: Bytes, limits: HtmlLimits) -> Result[HtmlDocument, StdError]
std:html — pub fn html_parse_text(source: Text) -> Result[HtmlDocument, StdError]
std:html — pub fn html_parse_fragment(source: Text, context: Text = "body") -> Result[HtmlDocument, StdError]
std:html — pub fn html_document_node(document: HtmlDocument) -> HtmlNode
std:html — pub fn html_root(document: HtmlDocument) -> HtmlNode
std:html — pub fn html_kind(document: HtmlDocument, node: HtmlNode) -> Text
std:html — pub fn html_name(document: HtmlDocument, node: HtmlNode) -> Text
std:html — pub fn html_namespace(document: HtmlDocument, node: HtmlNode) -> Text
std:html — pub fn html_attributes(document: HtmlDocument, node: HtmlNode) -> List[HtmlAttribute]
std:html — pub fn html_attribute(document: HtmlDocument, node: HtmlNode, name: Text) -> Option[Text]
std:html — pub fn html_children(document: HtmlDocument, node: HtmlNode) -> List[HtmlNode]
std:html — pub fn html_child_elements(document: HtmlDocument, node: HtmlNode, name: Text = "") -> List[HtmlNode]
std:html — pub fn html_parent(document: HtmlDocument, node: HtmlNode) -> Option[HtmlNode]
std:html — pub fn html_text(document: HtmlDocument, node: HtmlNode) -> Text
std:html — pub fn html_elements_by_tag(document: HtmlDocument, node: HtmlNode, name: Text) -> List[HtmlNode]
std:html — pub fn html_element_by_id(document: HtmlDocument, id: Text) -> Option[HtmlNode]
std:html — pub fn html_elements_by_class(document: HtmlDocument, node: HtmlNode, class_name: Text) -> List[HtmlNode]
std:html — pub fn html_select(document: HtmlDocument, node: HtmlNode, selector: Text) -> Result[List[HtmlNode], StdError]
std:html — pub fn html_select_first(document: HtmlDocument, node: HtmlNode, selector: Text) -> Result[Option[HtmlNode], StdError]
std:html — pub fn html_matches(document: HtmlDocument, node: HtmlNode, selector: Text) -> Result[Bool, StdError]
std:html — pub fn html_set_attribute(document: HtmlDocument, node: HtmlNode, name: Text, value: Text) -> Result[HtmlDocument, StdError]
std:html — pub fn html_remove_attribute(document: HtmlDocument, node: HtmlNode, name: Text) -> HtmlDocument
std:html — pub fn html_append_element(document: HtmlDocument, parent: HtmlNode, name: Text) -> Result[HtmlEdit, StdError]
std:html — pub fn html_insert_element_before(document: HtmlDocument, sibling: HtmlNode, name: Text) -> Result[HtmlEdit, StdError]
std:html — pub fn html_append_text(document: HtmlDocument, parent: HtmlNode, value: Text) -> Result[HtmlEdit, StdError]
std:html — pub fn html_remove(document: HtmlDocument, node: HtmlNode) -> Result[HtmlDocument, StdError]
std:html — pub fn html_set_text(document: HtmlDocument, node: HtmlNode, value: Text) -> Result[HtmlDocument, StdError]
std:html — pub fn html_escape_text(value: Text) -> Text
std:html — pub fn html_escape_attribute(value: Text) -> Text
std:html — pub fn html_decode_entities(value: Text) -> Text
std:html — pub fn html_decode_attribute(value: Text) -> Text
std:html — pub fn html_encode_entities(value: Text) -> Text
std:html — pub fn html_render(document: HtmlDocument) -> Text
std:html — pub fn html_render_node(document: HtmlDocument, node: HtmlNode) -> Text
std:html — pub fn html_inner_html(document: HtmlDocument, node: HtmlNode) -> Text
std:html — pub fn html_text_options_default() -> HtmlTextOptions
std:html — pub fn html_to_text(source: Text) -> Result[Text, StdError]
std:html — pub fn html_to_text_with(source: Text, options: HtmlTextOptions) -> Result[Text, StdError]
std:html — pub fn html_inner_text(document: HtmlDocument, node: HtmlNode, options: HtmlTextOptions) -> Result[Text, StdError]
std:html — pub fn html_policy_default() -> HtmlPolicy
std:html — pub fn html_sanitize(source: Text) -> Result[HtmlSanitized, StdError]
std:html — pub fn html_sanitize_with(source: Text, policy: HtmlPolicy) -> Result[HtmlSanitized, StdError]
std:http — pub fn http_response_json(response: HttpResponse) -> Result[Json, StdError]
std:http_body — pub fn body_limits_default() -> BodyLimits
std:http_body — pub fn body_read_limit(limits: BodyLimits) -> Int
std:http_body — pub fn body_read_failure(problem: StdError, limits: BodyLimits) -> HttpFailure
std:http_body — pub fn form_parse(body: Bytes, limits: BodyLimits) -> Result[Map[Text, List[Text]], HttpFailure]
std:http_body — pub fn multipart_parse(request: Request, files_root: Text, limits: BodyLimits) -> Result[Multipart, HttpFailure]
std:http_response — pub fn header_new(name: Text, value: Text) -> Result[Header, HttpFailure]
std:http_response — pub fn body_bytes(data: Bytes) -> Body
std:http_response — pub fn body_text(text: Text) -> Body
std:http_response — pub fn body_stream(stream: Stream) -> Body
std:http_response — pub fn stream_from_file(path: Text) -> Stream
std:http_response — pub fn stream_from_list(chunks: List[Bytes]) -> Stream
std:http_response — pub fn response_new(status: Int, body: Body) -> Response
std:http_response — pub fn response_text(status: Int, text: Text) -> Response
std:http_response — pub fn response_bytes(status: Int, data: Bytes) -> Response
std:http_response — pub fn response_add_header(response: Response, name: Text, value: Text) -> Result[Response, HttpFailure]
std:http_response — pub fn response_set_header(response: Response, name: Text, value: Text) -> Result[Response, HttpFailure]
std:http_response — pub fn response_header_values(response: Response, name: Text) -> List[Text]
std:http_response — pub fn response_header(response: Response, name: Text) -> Option[Text]
std:http_response — pub fn response_redirect(status: Int, location: Text) -> Result[Response, HttpFailure]
std:http_response — pub fn request_new(method: Text, path: Text) -> Request
std:http_response — pub fn request_header(request: Request, name: Text) -> Option[Text]
std:http_response — pub fn response_wire_memory(response: Response, keep_alive: Bool) -> Result[List[Bytes], HttpFailure]
std:http_response — pub fn response_wire(response: Response, keep_alive: Bool) -> Result[List[Bytes], HttpFailure]
std:http_response — pub fn response_file_plan(response: Response) -> Result[Option[FilePlan], HttpFailure]
std:http_response — pub fn response_file_head(response: Response, keep_alive: Bool) -> Result[Bytes, HttpFailure]
std:http_response — pub fn response_file_block_size(plan: FilePlan) -> Int
std:http_response — pub fn response_file_block(plan: FilePlan, offset: Int) -> Result[Bytes, HttpFailure]
std:http_response — pub fn response_file_end(plan: FilePlan) -> Bytes
std:http_response — pub fn response_serialize_for(response: Response, keep_alive: Bool) -> Result[Bytes, HttpFailure]
std:http_response — pub fn response_serialize(response: Response) -> Result[Bytes, HttpFailure]
std:http_server — pub fn http_server_listen(host: Text, port: Int) -> Result[TcpListener, StdError]
std:http_server — pub fn http_server_accept(listener: TcpListener, timeout_ms: Int) -> Result[TcpConn, StdError]
std:http_server — pub fn http_server_peer(request: HttpServerRequest) -> Result[PeerAddress, StdError]
std:http_server — pub fn http_server_header(request: HttpServerRequest, name: Text) -> Option[Text]
std:http_server — pub fn http_server_send(conn: TcpConn, status: Int, content_type: Text, body: Bytes) -> Result[Int, StdError]
std:http_server — pub fn http_server_respond(request: HttpServerRequest, status: Int, content_type: Text, body: Bytes) -> Result[Int, StdError]
std:http_server — pub fn http_server_respond_text(request: HttpServerRequest, status: Int, text: Text) -> Result[Int, StdError]
std:http_server — pub fn http_server_reply(request: HttpServerRequest, status: Int, content_type: Text, body: Bytes) -> Result[Int, StdError]
std:http_server — pub fn http_server_reply_text(request: HttpServerRequest, status: Int, text: Text) -> Result[Int, StdError]
std:http_server — pub fn http_server_read_request_from(conn: TcpConn, pending: Bytes, timeout_ms: Int, max_body_bytes: Int) -> Result[HttpServerRequest, StdError]
std:http_server — pub fn http_server_read_request(conn: TcpConn, timeout_ms: Int, max_body_bytes: Int) -> Result[HttpServerRequest, StdError]
std:http_server — pub fn http_server_read_next(previous: HttpServerRequest, timeout_ms: Int, max_body_bytes: Int) -> Result[HttpServerRequest, StdError]
std:http_server — pub fn http_request_value(request: HttpServerRequest) -> Result[Request, HttpFailure]
std:http_server — pub fn http_server_send_response(request: HttpServerRequest, response: Response) -> Result[Unit, HttpFailure]
std:http_static — pub fn static_content_type(path: Text) -> Text
std:http_static — pub fn static_http_date(unix_ms: Int) -> Text
std:http_static — pub fn static_serve(request: Request, root: Text) -> Result[Response, HttpFailure]
std:hyphen — pub fn hyphen_new(lang: Text, patterns: Text, exceptions: Text, left: Int, right: Int) -> Result[Hyphenator, StdError]
std:hyphen — pub fn hyphen_load(directory: Text, lang: Text) -> Result[Hyphenator, StdError]
std:hyphen — pub fn hyphen_points(h: Hyphenator, word: Text) -> List[Int]
std:hyphen — pub fn hyphen_word(h: Hyphenator, word: Text, mark: Text) -> Text
std:image — pub fn image_probe(data: Bytes) -> Result[ImageInfo, StdError]
std:image — pub fn image_decode(data: Bytes, orient: Bool = false, max_pixels: Int = 0) -> Result[Image, StdError]
std:image — pub fn image_decode_frames(data: Bytes, max_pixels: Int = 0) -> Result[List[ImageFrame], StdError]
std:image — pub fn image_metadata(data: Bytes) -> Result[ImageMetadata, StdError]
std:image — pub fn image_encode_png(image: Image, level: Int = 6) -> Result[Bytes, StdError]
std:image — pub fn image_encode_jpeg(image: Image, quality: Int = 85, subsample: Bool = true) -> Result[Bytes, StdError]
std:image — pub fn image_encode_gif(frames: List[ImageFrame], loops: Int = 0) -> Result[Bytes, StdError]
std:image — pub fn image_encode_bmp(image: Image) -> Result[Bytes, StdError]
std:image — pub fn image_encode_webp(image: Image) -> Result[Bytes, StdError]
std:image — pub fn image_encode_tiff(pages: List[Image], compress: Bool = true) -> Result[Bytes, StdError]
std:image — pub fn image_convert(image: Image, layout: Text) -> Result[Image, StdError]
std:image — pub fn image_alpha(image: Image) -> Result[Image, StdError]
std:image — pub fn image_crop(image: Image, x: Int, y: Int, width: Int, height: Int) -> Result[Image, StdError]
std:image — pub fn image_resize(image: Image, width: Int, height: Int, filter: Text = "lanczos3") -> Result[Image, StdError]
std:image — pub fn image_rotate(image: Image, degrees: Int) -> Result[Image, StdError]
std:image — pub fn image_flip(image: Image, horizontal: Bool = true) -> Result[Image, StdError]
std:imap — pub fn imap_limits_default() -> ImapLimits
std:imap — pub fn imap_new(limits: ImapLimits) -> Imap
std:imap — pub fn imap_secured(imap: Imap) -> Imap
std:imap — pub fn imap_can(imap: Imap, capability: Text) -> Bool
std:imap — pub fn imap_busy(imap: Imap) -> Bool
std:imap — pub fn imap_usable(imap: Imap) -> Bool
std:imap — pub fn imap_capability(imap: Imap) -> ImapStep
std:imap — pub fn imap_noop(imap: Imap) -> ImapStep
std:imap — pub fn imap_logout(imap: Imap) -> ImapStep
std:imap — pub fn imap_id(imap: Imap, fields: List[Text]) -> ImapStep
std:imap — pub fn imap_starttls(imap: Imap) -> ImapStep
std:imap — pub fn imap_login(imap: Imap, user: Text, password: Text) -> ImapStep
std:imap — pub fn imap_authenticate_plain(imap: Imap, user: Text, password: Text) -> ImapStep
std:imap — pub fn imap_list(imap: Imap) -> ImapStep
std:imap — pub fn imap_examine(imap: Imap, mailbox: Text) -> ImapStep
std:imap — pub fn imap_select(imap: Imap, mailbox: Text) -> ImapStep
std:imap — pub fn imap_create(imap: Imap, mailbox: Text) -> ImapStep
std:imap — pub fn imap_move_uids(imap: Imap, uids: List[Int], mailbox: Text) -> ImapStep
std:imap — pub fn imap_search_uids(imap: Imap, first: Int, last: Int) -> ImapStep
std:imap — pub fn imap_search_since(imap: Imap, year: Int, month: Int, day: Int) -> ImapStep
std:imap — pub fn imap_search_address(imap: Imap, address: Text) -> ImapStep
std:imap — pub fn imap_search_message_id(imap: Imap, message_id: Text) -> ImapStep
std:imap — pub fn imap_fetch_sizes(imap: Imap, uids: List[Int]) -> ImapStep
std:imap — pub fn imap_fetch_headers(imap: Imap, uids: List[Int]) -> ImapStep
std:imap — pub fn imap_fetch_messages(imap: Imap, uids: List[Int]) -> ImapStep
std:imap — pub fn imap_idle(imap: Imap) -> ImapStep
std:imap — pub fn imap_idle_done(imap: Imap) -> ImapStep
std:imap — pub fn imap_append(imap: Imap, mailbox: Text, flags: List[Text], message: Bytes) -> ImapStep
std:imap — pub fn imap_receive(imap: Imap, data: Bytes) -> ImapStep
std:imap — pub fn imap_mailbox_shown(name: Text) -> Text
std:io — pub fn stdin_read_line() -> Result[Option[Text], StdError]
std:io — pub fn stdin_read_all() -> Result[Bytes, StdError]
std:json — pub fn json_get_safe(value: Json, key: Text) -> Result[Json, JsonError]
std:json — pub fn json_get_text_safe(value: Json, key: Text) -> Result[Text, JsonError]
std:json — pub fn json_get_int_safe(value: Json, key: Text) -> Result[Int, JsonError]
std:json — pub fn json_index_safe(value: Json, index: Int) -> Result[Json, JsonError]
std:json — pub fn json_text_safe(value: Json) -> Result[Text, JsonError]
std:json — pub fn json_stringify_pairs(values: Map[Text, List[Text]], key_field: Text, value_field: Text) -> Text
std:json — pub fn json_int_safe(value: Json) -> Result[Int, JsonError]
std:json — pub fn json_bool_safe(value: Json) -> Result[Bool, JsonError]
std:json — pub fn json_float_safe(value: Json) -> Result[Float64, JsonError]
std:json — pub fn json_int_list_safe(value: Json) -> Result[List[Int], JsonError]
std:json — pub fn json_keys(value: Json) -> Result[List[Text], JsonError]
std:json — pub fn json_keys_in_order(source: Text) -> Result[List[Text], JsonError]
std:json — pub fn json_stringify_pretty(value: Json, indent: Int) -> Text
std:json — pub fn json_stringify_ascii(value: Json) -> Text
std:json — pub fn json_stringify_with(value: Json, indent: Option[Int], ascii_only: Bool, sort_keys: Bool, item_separator: Text, key_separator: Text) -> Text
std:json — pub fn json_keys_ordered(value: Json) -> Result[List[Text], JsonError]
std:json — pub fn json_reformat(source: Text, indent: Option[Int], ascii_only: Bool, sort_keys: Bool, item_separator: Text, key_separator: Text) -> Result[Text, JsonError]
std:jsonl — pub fn jsonl_open(path: Text) -> Result[FileReader, FileError]
std:jsonl — pub fn jsonl_next(reader: FileReader) -> Result[Option[JsonlLine], FileError]
std:jsonl — pub fn jsonl_close(reader: FileReader) -> Result[Unit, FileError]
std:log — pub fn log_open(root: Text, level: Text) -> Result[Logger, StdError]
std:log — pub fn log_debug(logger: Logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
std:log — pub fn log_info(logger: Logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
std:log — pub fn log_warn(logger: Logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
std:log — pub fn log_error(logger: Logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
std:log — pub fn log_info_at(logger: Logger, instant: Instant, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
std:log — pub fn log_info_now(logger: Logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
std:math — pub fn math_pi() -> Float64
std:math — pub fn math_tau() -> Float64
std:math — pub fn math_e() -> Float64
std:math — pub fn math_sin(value: Float64) -> Float64
std:math — pub fn math_cos(value: Float64) -> Float64
std:math — pub fn math_tan(value: Float64) -> Float64
std:math — pub fn math_asin(value: Float64) -> Float64
std:math — pub fn math_acos(value: Float64) -> Float64
std:math — pub fn math_atan(value: Float64) -> Float64
std:math — pub fn math_atan2(y: Float64, x: Float64) -> Float64
std:math — pub fn math_sinh(value: Float64) -> Float64
std:math — pub fn math_cosh(value: Float64) -> Float64
std:math — pub fn math_tanh(value: Float64) -> Float64
std:math — pub fn math_exp(value: Float64) -> Float64
std:math — pub fn math_ln(value: Float64) -> Float64
std:math — pub fn math_log10(value: Float64) -> Float64
std:math — pub fn math_log2(value: Float64) -> Float64
std:math — pub fn math_log(value: Float64, base: Float64) -> Float64
std:math — pub fn math_pow(base: Float64, exponent: Float64) -> Float64
std:math — pub fn math_hypot(x: Float64, y: Float64) -> Float64
std:math — pub fn math_abs(value: Float64) -> Float64
std:math — pub fn math_floor(value: Float64) -> Float64
std:math — pub fn math_ceil(value: Float64) -> Float64
std:math — pub fn math_round(value: Float64) -> Float64
std:math — pub fn math_floor_int(value: Float64) -> Int
std:math — pub fn math_ceil_int(value: Float64) -> Int
std:math — pub fn math_round_int(value: Float64) -> Int
std:math — pub fn math_radians(degrees: Float64) -> Float64
std:math — pub fn math_degrees(radians: Float64) -> Float64
std:mbox — pub fn mbox_limits_default() -> MboxLimits
std:mbox — pub fn mbox_open(path: Text, limits: MboxLimits) -> Result[MboxReader, StdError]
std:mbox — pub fn mbox_open_at(path: Text, limits: MboxLimits, at: Int) -> Result[MboxReader, StdError]
std:mbox — pub fn mbox_next(reader: MboxReader) -> Result[MboxStep, StdError]
std:merge — pub fn hlc_zero(node: Text) -> Hlc
std:merge — pub fn hlc_send(local: Hlc, now_ms: Int) -> Result[Hlc, StdError]
std:merge — pub fn hlc_receive(local: Hlc, remote: Hlc, now_ms: Int, max_drift_ms: Int) -> Result[Hlc, StdError]
std:merge — pub fn hlc_compare(a: Hlc, b: Hlc) -> Int
std:merge — pub fn hlc_to_text(h: Hlc) -> Text
std:merge — pub fn hlc_from_text(text: Text) -> Result[Hlc, StdError]
std:merge — pub fn lww_merge(a: LwwValue, b: LwwValue) -> LwwValue
std:merge — pub fn fugue_new() -> Fugue
std:merge — pub fn fugue_apply_insert(seq: Fugue, op: FugueInsert) -> Result[Fugue, StdError]
std:merge — pub fn fugue_apply_remove(seq: Fugue, op: FugueRemove) -> Result[Fugue, StdError]
std:merge — pub fn fugue_insert_at(seq: Fugue, index: Int, id: ElementId, length: Int, content: Text) -> Result[FugueResult, StdError]
std:merge — pub fn fugue_remove_at(seq: Fugue, index: Int, length: Int) -> Result[FugueResult, StdError]
std:merge — pub fn fugue_length(seq: Fugue) -> Int
std:merge — pub fn fugue_pending(seq: Fugue) -> Int
std:merge — pub fn fugue_id_at(seq: Fugue, index: Int) -> Result[ElementId, StdError]
std:merge — pub fn fugue_index_of(seq: Fugue, id: ElementId) -> Option[Int]
std:merge — pub fn fugue_position_of(seq: Fugue, id: ElementId) -> Option[Int]
std:merge — pub fn fugue_slices(seq: Fugue) -> List[FugueSlice]
std:merge — pub fn fugue_encode(seq: Fugue) -> Result[Bytes, StdError]
std:merge — pub fn fugue_decode(data: Bytes) -> Result[Fugue, StdError]
std:mime — pub fn mime_limits_default() -> MimeLimits
std:mime — pub fn mime_header(headers: List[MimeHeader], name: Text) -> Option[Text]
std:mime — pub fn mime_header_all(headers: List[MimeHeader], name: Text) -> List[Text]
std:mime — pub fn mime_parse(data: Bytes, limits: MimeLimits) -> Result[MimeMessage, StdError]
std:mime — pub fn mime_message_id(message: MimeMessage) -> Text
std:mime — pub fn mime_references(message: MimeMessage) -> List[Text]
std:mime — pub fn mime_part_text(part: MimePart) -> Result[Text, StdError]
std:mime — pub fn mime_body_plain(message: MimeMessage) -> Option[Text]
std:mime — pub fn mime_body_html(message: MimeMessage) -> Option[Text]
std:mime — pub fn mime_attachments(message: MimeMessage) -> List[MimePart]
std:mime — pub fn mime_addresses(value: Text) -> Result[List[MimeAddress], StdError]
std:mime — pub fn mime_date(value: Text) -> Result[Instant, StdError]
std:mime — pub fn mime_new_message_id(domain: Text) -> Result[Text, StdError]
std:mime — pub fn mime_build(draft: MimeDraft) -> Result[Bytes, StdError]
std:net — pub fn tcp_connect(host: Text, port: Int, timeout_ms: Int) -> Result[TcpConn, StdError]
std:net — pub fn tcp_listen(host: Text, port: Int) -> Result[TcpListener, StdError]
std:net — pub fn tcp_listener_port(listener: TcpListener) -> Result[Int, StdError]
std:net — pub fn tcp_peer(conn: TcpConn) -> Result[PeerAddress, StdError]
std:net — pub fn tcp_accept(listener: TcpListener, timeout_ms: Int) -> Result[TcpConn, StdError]
std:net — pub fn tcp_send(conn: TcpConn, data: Bytes) -> Result[Int, StdError]
std:net — pub fn tcp_send_text(conn: TcpConn, text: Text) -> Result[Int, StdError]
std:net — pub fn tcp_recv(conn: TcpConn, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, StdError]
std:net — pub fn tcp_close(conn: TcpConn) -> Result[Unit, StdError]
std:net — pub fn tcp_listener_close(listener: TcpListener) -> Result[Unit, StdError]
std:net — pub fn udp_bind(host: Text, port: Int) -> Result[UdpSock, StdError]
std:net — pub fn udp_port(socket: UdpSock) -> Result[Int, StdError]
std:net — pub fn udp_send_to(socket: UdpSock, host: Text, port: Int, data: Bytes) -> Result[Int, StdError]
std:net — pub fn udp_recv_from(socket: UdpSock, max_bytes: Int, timeout_ms: Int) -> Result[Datagram, StdError]
std:net — pub fn udp_close(socket: UdpSock) -> Result[Unit, StdError]
std:net — pub fn tls_connect(host: Text, port: Int, timeout_ms: Int, extra_ca_pem: Text) -> Result[TcpConn, StdError]
std:net — pub fn tls_accept(listener: TcpListener, timeout_ms: Int, certificate_chain_pem: Text, private_key_pem: Text) -> Result[TcpConn, StdError]
std:net — pub fn tls_connect_with_identity(host: Text, port: Int, timeout_ms: Int, extra_ca_pem: Text, certificate_chain_pem: Text, private_key_pem: Text) -> Result[TcpConn, StdError]
std:net — pub fn tls_accept_verified(listener: TcpListener, timeout_ms: Int, certificate_chain_pem: Text, private_key_pem: Text, client_ca_pem: Text) -> Result[TcpConn, StdError]
std:net — pub fn tls_upgrade(conn: TcpConn, server_name: Text, timeout_ms: Int, extra_ca_pem: Text, certificate_chain_pem: Text = "", private_key_pem: Text = "") -> Result[TcpConn, StdError]
std:net — pub fn tls_upgrade_unverified(conn: TcpConn, server_name: Text, timeout_ms: Int, certificate_chain_pem: Text = "", private_key_pem: Text = "") -> Result[TcpConn, StdError]
std:net — pub fn tls_server_end_point(conn: TcpConn) -> Result[Bytes, StdError]
std:page — pub fn page_limits_default() -> PageLimits
std:page — pub fn page_read(document: HtmlDocument, address: Text) -> Result[Page, StdError]
std:page — pub fn page_read_bytes(source: Bytes, address: Text) -> Result[Page, StdError]
std:page — pub fn page_read_bytes_limits(source: Bytes, address: Text, limits: PageLimits) -> Result[Page, StdError]
std:page — pub fn page_read_limits(document: HtmlDocument, address: Text, limits: PageLimits) -> Result[Page, StdError]
std:parquet — pub fn parquet_keys_none() -> ParquetKeys
std:parquet — pub fn parquet_keys(footer_key: Bytes) -> ParquetKeys
std:parquet — pub fn parquet_keys_with_column(keys: ParquetKeys, name: Text, key: Bytes) -> ParquetKeys
std:parquet — pub fn parquet_keys_with_column_metadata(keys: ParquetKeys, name: Text, key: Bytes, metadata: Bytes) -> ParquetKeys
std:parquet — pub fn parquet_keys_with_footer_metadata(keys: ParquetKeys, metadata: Bytes) -> ParquetKeys
std:parquet — pub fn parquet_keys_with_aad_prefix(keys: ParquetKeys, prefix: Bytes, store: Bool) -> ParquetKeys
std:parquet — pub fn parquet_keys_ctr(keys: ParquetKeys) -> ParquetKeys
std:parquet — pub fn parquet_keys_plaintext_footer(keys: ParquetKeys) -> ParquetKeys
std:parquet — pub fn parquet_schema(path: Text) -> Result[List[ParquetField], StdError]
std:parquet — pub fn parquet_schema_with(path: Text, keys: ParquetKeys) -> Result[List[ParquetField], StdError]
std:parquet — pub fn parquet_rows(path: Text) -> Result[Int, StdError]
std:parquet — pub fn parquet_rows_with(path: Text, keys: ParquetKeys) -> Result[Int, StdError]
std:parquet — pub fn parquet_read_columns(path: Text, columns: List[Text]) -> Result[List[ParquetColumn], StdError]
std:parquet — pub fn parquet_read_columns_with(path: Text, columns: List[Text], keys: ParquetKeys) -> Result[List[ParquetColumn], StdError]
std:parquet — pub fn parquet_read_columns_bytes(data: Bytes, columns: List[Text]) -> Result[List[ParquetColumn], StdError]
std:parquet — pub fn parquet_read_columns_bytes_with(data: Bytes, columns: List[Text], keys: ParquetKeys) -> Result[List[ParquetColumn], StdError]
std:parquet — pub fn parquet_write_columns(path: Text, columns: List[ParquetColumn], codec: Text) -> Result[Int, StdError]
std:parquet — pub fn parquet_write_columns_with(path: Text, columns: List[ParquetColumn], codec: Text, keys: ParquetKeys) -> Result[Int, StdError]
std:parquet — pub fn parquet_row_groups(path: Text) -> Result[List[ParquetRowGroup], StdError]
std:parquet — pub fn parquet_row_groups_with(path: Text, keys: ParquetKeys) -> Result[List[ParquetRowGroup], StdError]
std:parquet — pub fn parquet_read_columns_groups(path: Text, columns: List[Text], groups: List[Int]) -> Result[List[ParquetColumn], StdError]
std:parquet — pub fn parquet_read_columns_groups_with(path: Text, columns: List[Text], groups: List[Int], keys: ParquetKeys) -> Result[List[ParquetColumn], StdError]
std:path — pub fn path_is_absolute(path: Text) -> Bool
std:path — pub fn path_normalize(path: Text) -> Text
std:path — pub fn path_join(base: Text, child: Text) -> Text
std:path — pub fn path_basename(path: Text) -> Text
std:path — pub fn path_dirname(path: Text) -> Text
std:path — pub fn path_extension(path: Text) -> Text
std:path — pub fn path_stem(path: Text) -> Text
std:path — pub fn path_with_extension(path: Text, extension: Text) -> Text
std:path — pub fn path_components(path: Text) -> List[Text]
std:pdf — pub fn pdf_num(value: Float64) -> Text
std:pdf — pub fn pdf_ref(number: Int) -> Text
std:pdf — pub fn pdf_name(value: Text) -> Text
std:pdf — pub fn pdf_hex(data: Bytes) -> Text
std:pdf — pub fn pdf_scalars(value: Text) -> List[Int]
std:pdf — pub fn pdf_utf16be(value: Text) -> Bytes
std:pdf — pub fn pdf_text_string(value: Text) -> Text
std:pdf — pub fn pdf_date(unix_ms: Int) -> Text
std:pdf — pub fn pdf_iso_date(unix_ms: Int) -> Text
std:pdf — pub fn pdf_new() -> PdfWriter
std:pdf — pub fn pdf_alloc(w: PdfWriter) -> PdfRef
std:pdf — pub fn pdf_set(w: PdfWriter, n: Int, body: Text) -> Result[PdfWriter, StdError]
std:pdf — pub fn pdf_set_stream(w: PdfWriter, n: Int, entries: Text, data: Bytes, compress: Bool) -> Result[PdfWriter, StdError]
std:pdf — pub fn pdf_set_raw_stream(w: PdfWriter, n: Int, entries: Text, encoded: Bytes) -> Result[PdfWriter, StdError]
std:pdf — pub fn pdf_set_signature(w: PdfWriter, n: Int, sub_filter: Text, capacity: Int, entries: Text) -> Result[PdfWriter, StdError]
std:pdf — pub fn pdf_reserve(w: PdfWriter, name: Text, marker: Text, capacity: Int) -> Result[PdfWriter, StdError]
std:pdf — pub fn pdf_finish(w: PdfWriter, root: Int, info: Int, id: Bytes) -> Result[PdfFile, StdError]
std:pdf — pub fn pdf_slot_fill(data: Bytes, slot: PdfRange, content: Bytes) -> Result[Bytes, StdError]
std:pdf — pub fn pdf_signed_bytes(data: Bytes, file: PdfFile) -> Result[Bytes, StdError]
std:pdf — pub fn pdf_sign_fill(data: Bytes, file: PdfFile, der: Bytes) -> Result[Bytes, StdError]
std:pdf — pub fn pdf_to_unicode_cmap(map: List[PdfGlyphText]) -> Text
std:pdf — pub fn pdf_add_font(w: PdfWriter, font: Bytes, name: Text, widths: Map[Text, Int], units: Int, ascent: Int, descent: Int, cap_height: Int, bbox: List[Int], to_unicode: List[PdfGlyphText]) -> Result[PdfRef, StdError]
std:pdf — pub fn pdf_add_jpeg(w: PdfWriter, data: Bytes) -> Result[PdfRef, StdError]
std:pdf — pub fn pdf_add_png(w: PdfWriter, data: Bytes) -> Result[PdfRef, StdError]
std:pdf — pub fn pdf_xmp(title: Text, author: Text, producer: Text, lang: Text, created_ms: Int, extra: Text) -> Text
std:pdf — pub fn pdf_add_metadata(w: PdfWriter, xmp: Text) -> Result[PdfRef, StdError]
std:pdf — pub fn pdf_add_embedded_file(w: PdfWriter, name: Text, media_type: Text, data: Bytes, relationship: Text, description: Text) -> Result[PdfRef, StdError]
std:pdf — pub fn pdf_structure_namespace() -> Text
std:pdf — pub fn pdf_add_structure(w: PdfWriter, elements: List[PdfElement], pages: List[Int], role_map: Text) -> Result[PdfStructure, StdError]
std:pdf — pub fn pdf_add_outline(w: PdfWriter, items: List[PdfOutlineItem]) -> Result[PdfRef, StdError]
std:pdf — pub fn pdf_revisions(data: Bytes) -> List[Int]
std:pdf — pub fn pdf_signatures(data: Bytes) -> Result[List[PdfSignature], StdError]
std:pdf — pub fn pdf_limits_default() -> PdfLimits
std:pdf — pub fn pdf_read_options_default() -> PdfReadOptions
std:pdf — pub fn pdf_read(data: Bytes, options: PdfReadOptions) -> Result[PdfContent, StdError]
std:pdf — pub fn pdf_info(data: Bytes, password: Text = "") -> Result[PdfContent, StdError]
std:pdf — pub fn pdf_page_texts(data: Bytes, password: Text = "") -> Result[List[Text], StdError]
std:pdf — pub fn pdf_page_text(data: Bytes, page: Int, password: Text = "") -> Result[Text, StdError]
std:pdf — pub fn pdf_page_runs(data: Bytes, page: Int, password: Text = "") -> Result[List[PdfRun], StdError]
std:postgres — pub fn postgres_limits_default() -> PostgresLimits
std:postgres — pub fn postgres_options(host: Text, database: Text, user: Text, password: Text = "") -> PostgresOptions
std:postgres — pub fn postgres_options_from_url(url: Text) -> Result[PostgresOptions, PostgresError]
std:postgres — pub fn postgres_connect(options: PostgresOptions) -> Result[Postgres, PostgresError]
std:postgres — pub fn postgres_close(db: Postgres) -> Result[Unit, PostgresError]
std:postgres — pub fn postgres_cancel(db: Postgres) -> Result[Unit, PostgresError]
std:postgres — pub fn postgres_run(db: Postgres, sql: Text) -> Result[List[PostgresResult], PostgresError]
std:postgres — pub fn postgres_query(db: Postgres, sql: Text, values: List[SqlValue] = []) -> Result[PostgresResult, PostgresError]
std:postgres — pub fn postgres_execute(db: Postgres, sql: Text, values: List[SqlValue] = []) -> Result[Int, PostgresError]
std:postgres — pub fn postgres_prepare(db: Postgres, sql: Text) -> Result[PostgresStatement, PostgresError]
std:postgres — pub fn postgres_query_prepared(db: Postgres, statement: PostgresStatement, values: List[SqlValue] = []) -> Result[PostgresResult, PostgresError]
std:postgres — pub fn postgres_statement_close(db: Postgres, statement: PostgresStatement) -> Result[Unit, PostgresError]
std:postgres — pub fn postgres_rows_open(db: Postgres, sql: Text, values: List[SqlValue], batch: Int) -> Result[PostgresRows, PostgresError]
std:postgres — pub fn postgres_rows_next(rows: PostgresRows) -> Result[PostgresBatch, PostgresError]
std:postgres — pub fn postgres_rows_close(rows: PostgresRows) -> Result[Unit, PostgresError]
std:postgres — pub fn postgres_begin(db: Postgres, mode: Text = "") -> Result[PostgresResult, PostgresError]
std:postgres — pub fn postgres_commit(db: Postgres) -> Result[PostgresResult, PostgresError]
std:postgres — pub fn postgres_rollback(db: Postgres) -> Result[PostgresResult, PostgresError]
std:postgres — pub fn postgres_transaction[T](db: Postgres, work: fn(Postgres) -> Result[T, PostgresError], mode: Text = "") -> Result[T, PostgresError]
std:postgres — pub fn postgres_copy_in_start(db: Postgres, sql: Text) -> Result[Unit, PostgresError]
std:postgres — pub fn postgres_copy_in_send(db: Postgres, data: Bytes) -> Result[Unit, PostgresError]
std:postgres — pub fn postgres_copy_in_finish(db: Postgres) -> Result[Int, PostgresError]
std:postgres — pub fn postgres_copy_in_abort(db: Postgres) -> Result[Unit, PostgresError]
std:postgres — pub fn postgres_copy_in(db: Postgres, sql: Text, data: Bytes) -> Result[Int, PostgresError]
std:postgres — pub fn postgres_copy_out_start(db: Postgres, sql: Text) -> Result[Unit, PostgresError]
std:postgres — pub fn postgres_copy_out_next(db: Postgres) -> Result[Option[Bytes], PostgresError]
std:postgres — pub fn postgres_copy_out(db: Postgres, sql: Text) -> Result[Bytes, PostgresError]
std:postgres — pub fn postgres_copy_row(values: List[SqlValue]) -> Result[Bytes, PostgresError]
std:postgres — pub fn postgres_copy_fields(row: Bytes) -> Result[List[Option[Text]], PostgresError]
std:postgres — pub fn postgres_quote_name(name: Text) -> Result[Text, PostgresError]
std:postgres — pub fn postgres_listen(db: Postgres, channel: Text) -> Result[PostgresResult, PostgresError]
std:postgres — pub fn postgres_unlisten(db: Postgres, channel: Text) -> Result[PostgresResult, PostgresError]
std:postgres — pub fn postgres_notify(db: Postgres, channel: Text, payload: Text) -> Result[PostgresResult, PostgresError]
std:postgres — pub fn postgres_wait_notification(db: Postgres, timeout_ms: Int) -> Result[Option[PostgresNotification], PostgresError]
std:postgres — pub fn postgres_bool_value(value: Bool) -> SqlValue
std:postgres — pub fn postgres_decimal_value(value: Decimal) -> SqlValue
std:postgres — pub fn postgres_date_value(value: Date) -> SqlValue
std:postgres — pub fn postgres_timestamp_value(value: LocalDateTime) -> SqlValue
std:postgres — pub fn postgres_instant_value(value: Instant) -> SqlValue
std:postgres — pub fn postgres_json_value(value: Json) -> SqlValue
std:postgres — pub fn postgres_list_value(items: List[SqlValue]) -> Result[SqlValue, PostgresError]
std:postgres — pub fn postgres_column(row: PostgresRow, name: Text) -> Result[Int, PostgresError]
std:postgres — pub fn postgres_text(row: PostgresRow, column: Text) -> Result[Option[Text], PostgresError]
std:postgres — pub fn postgres_bool(row: PostgresRow, column: Text) -> Result[Option[Bool], PostgresError]
std:postgres — pub fn postgres_int(row: PostgresRow, column: Text) -> Result[Option[Int], PostgresError]
std:postgres — pub fn postgres_float(row: PostgresRow, column: Text) -> Result[Option[Float64], PostgresError]
std:postgres — pub fn postgres_decimal(row: PostgresRow, column: Text) -> Result[Option[Decimal], PostgresError]
std:postgres — pub fn postgres_bytes(row: PostgresRow, column: Text) -> Result[Option[Bytes], PostgresError]
std:postgres — pub fn postgres_date(row: PostgresRow, column: Text) -> Result[Option[Date], PostgresError]
std:postgres — pub fn postgres_timestamp(row: PostgresRow, column: Text) -> Result[Option[LocalDateTime], PostgresError]
std:postgres — pub fn postgres_instant(row: PostgresRow, column: Text) -> Result[Option[Instant], PostgresError]
std:postgres — pub fn postgres_uuid(row: PostgresRow, column: Text) -> Result[Option[Text], PostgresError]
std:postgres — pub fn postgres_json(row: PostgresRow, column: Text) -> Result[Option[Json], PostgresError]
std:postgres — pub fn postgres_array(row: PostgresRow, column: Text) -> Result[Option[PostgresArray], PostgresError]
std:postgres — pub fn postgres_text_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Text]]], PostgresError]
std:postgres — pub fn postgres_bool_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Bool]]], PostgresError]
std:postgres — pub fn postgres_int_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Int]]], PostgresError]
std:postgres — pub fn postgres_float_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Float64]]], PostgresError]
std:postgres — pub fn postgres_decimal_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Decimal]]], PostgresError]
std:postgres — pub fn postgres_bytes_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Bytes]]], PostgresError]
std:postgres — pub fn postgres_date_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Date]]], PostgresError]
std:postgres — pub fn postgres_timestamp_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[LocalDateTime]]], PostgresError]
std:postgres — pub fn postgres_instant_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Instant]]], PostgresError]
std:postgres — pub fn postgres_uuid_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Text]]], PostgresError]
std:postgres — pub fn postgres_json_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Json]]], PostgresError]
std:process — pub fn process_run(command: Text, arguments: List[Text], stdin: Text) -> Result[ProcessResult, StdError]
std:process — pub fn process_pid() -> Int
std:process — pub fn process_signal_poll() -> Text
std:process — pub fn process_stop_requested() -> Bool
std:process — pub fn core_count() -> Int
std:process — pub fn start_process(command: Text, arguments: List[Text]) -> Result[Process, StdError]
std:process — pub fn process_line(process: Process) -> Option[Text]
std:process — pub fn process_write(process: Process, input: Text) -> Result[Unit, StdError]
std:process — pub fn process_close_input(process: Process) -> Result[Unit, StdError]
std:process — pub fn process_wait(process: Process) -> Result[ProcessResult, StdError]
std:pst — pub fn pst_limits_default() -> PstLimits
std:pst — pub fn pst_open(path: Text, limits: PstLimits) -> Result[Pst, StdError]
std:pst — pub fn pst_items(pst: Pst, folder: PstFolder) -> List[Int]
std:pst — pub fn pst_message(pst: Pst, id: Int) -> Result[PstMessage, StdError]
std:pst — pub fn pst_item_class(pst: Pst, id: Int) -> Result[Text, StdError]
std:pst — pub fn pst_rtf_unpack(packed: Bytes, limit: Int) -> Result[Bytes, StdError]
std:pst — pub fn pst_rtf_text(rtf: Bytes) -> PstText
std:pst — pub fn pst_message_mime(message: PstMessage) -> Result[Bytes, StdError]
std:pst — pub fn pst_contact(pst: Pst, message: PstMessage) -> Option[VCard]
std:pst — pub fn pst_zone(name: Text) -> Text
std:pst — pub fn pst_appointment(pst: Pst, message: PstMessage) -> Option[PstAppointment]
std:pst — pub fn pst_task(pst: Pst, message: PstMessage) -> Option[PstTask]
std:pst — pub fn pst_note(pst: Pst, message: PstMessage) -> Option[PstNote]
std:pst — pub fn pst_journal_entry(pst: Pst, message: PstMessage) -> Option[PstJournalEntry]
std:pst — pub fn pst_dist_list(pst: Pst, message: PstMessage) -> Option[PstDistList]
std:qr — pub fn qr_encode(data: Bytes, ecc: Text) -> Result[QrCode, StdError]
std:qr — pub fn qr_encode_with(data: Bytes, mode: Text, ecc: Text, min_version: Int, max_version: Int, mask: Int) -> Result[QrCode, StdError]
std:qr — pub fn qr_module(code: QrCode, x: Int, y: Int) -> Bool
std:qr — pub fn qr_format_information(ecc: Text, mask: Int) -> Int
std:qr — pub fn qr_version_information(version: Int) -> Int
std:qr — pub fn qr_error_correction(data: List[Int], count: Int) -> List[Int]
std:qr — pub fn qr_capacity(version: Int, ecc: Text, mode: Text) -> Result[Int, StdError]
std:random — pub fn random_new(seed: Int) -> Rng
std:random — pub fn random_next_u64(rng: Rng) -> RandomInt
std:random — pub fn random_next_i64(rng: Rng) -> RandomInt
std:random — pub fn random_next_float(rng: Rng) -> RandomFloat
std:random — pub fn random_next_range(rng: Rng, low: Int, high: Int) -> RandomInt
std:regex — pub fn regex_is_match(pattern: Text, text: Text) -> Result[Bool, StdError]
std:regex — pub fn regex_find(pattern: Text, text: Text) -> Result[Option[List[Text]], StdError]
std:regex — pub fn regex_find_all(pattern: Text, text: Text) -> Result[List[Text], StdError]
std:regex — pub fn regex_replace(pattern: Text, text: Text, replacement: Text) -> Result[Text, StdError]
std:regex — pub fn regex_replace_first(pattern: Text, text: Text, replacement: Text) -> Result[Text, StdError]
std:regex — pub fn regex_split(pattern: Text, text: Text) -> Result[List[Text], StdError]
std:regex — pub fn regex_escape(text: Text) -> Text
std:regex — pub fn regex_ignorecase() -> Int
std:regex — pub fn regex_multiline() -> Int
std:regex — pub fn regex_dotall() -> Int
std:regex — pub fn regex_verbose() -> Int
std:regex — pub fn regex_ascii() -> Int
std:regex — pub fn regex_compile(pattern: Text, flags: Int) -> Result[Regex, StdError]
std:regex — pub fn regex_find_all_bytes_spans(pattern: Text, flags: Int, data: Bytes) -> Result[List[List[Int]], StdError]
std:regex — pub fn regex_find_all_bytes(pattern: Text, data: Bytes) -> Result[List[Bytes], StdError]
std:regex — pub fn regex_match(pattern: Text, text: Text) -> Result[Option[RegexMatch], StdError]
std:regex — pub fn regex_fullmatch(pattern: Text, text: Text) -> Result[Option[RegexMatch], StdError]
std:regex — pub fn regex_search_from(pattern: Text, text: Text, start: Int) -> Result[Option[RegexMatch], StdError]
std:regex — pub fn regex_find_match(pattern: Text, text: Text) -> Result[Option[RegexMatch], StdError]
std:regex — pub fn regex_find_all_matches(pattern: Text, text: Text) -> Result[List[RegexMatch], StdError]
std:regex — pub fn regex_group_names(pattern: Text) -> Result[List[Text], StdError]
std:regex — pub fn regex_replace_with(pattern: Text, text: Text, replacement: fn(RegexMatch) -> Text) -> Result[Text, StdError]
std:regex — pub fn regex_replace_count(pattern: Text, text: Text, replacement: Text, count: Int) -> Result[Text, StdError]
std:regex — pub fn regex_sub(pattern: Text, text: Text, replacement: Text, count: Int) -> Result[Text, StdError]
std:regex — pub fn regex_split_limit(pattern: Text, text: Text, maxsplit: Int) -> Result[List[Text], StdError]
std:regex — pub fn regex_compiled_is_match(re: Regex, text: Text) -> Result[Bool, StdError]
std:regex — pub fn regex_compiled_find(re: Regex, text: Text) -> Result[Option[List[Text]], StdError]
std:regex — pub fn regex_compiled_find_all(re: Regex, text: Text) -> Result[List[Text], StdError]
std:regex — pub fn regex_compiled_replace(re: Regex, text: Text, replacement: Text) -> Result[Text, StdError]
std:regex — pub fn regex_compiled_replace_first(re: Regex, text: Text, replacement: Text) -> Result[Text, StdError]
std:regex — pub fn regex_compiled_replace_count(re: Regex, text: Text, replacement: Text, count: Int) -> Result[Text, StdError]
std:regex — pub fn regex_compiled_split(re: Regex, text: Text) -> Result[List[Text], StdError]
std:regex — pub fn regex_compiled_match(re: Regex, text: Text) -> Result[Option[RegexMatch], StdError]
std:regex — pub fn regex_compiled_fullmatch(re: Regex, text: Text) -> Result[Option[RegexMatch], StdError]
std:regex — pub fn regex_compiled_search_from(re: Regex, text: Text, start: Int) -> Result[Option[RegexMatch], StdError]
std:regex — pub fn regex_compiled_find_match(re: Regex, text: Text) -> Result[Option[RegexMatch], StdError]
std:regex — pub fn regex_compiled_find_all_matches(re: Regex, text: Text) -> Result[List[RegexMatch], StdError]
std:regex — pub fn regex_compiled_group_names(re: Regex) -> Result[List[Text], StdError]
std:regex — pub fn regex_compiled_replace_with(re: Regex, text: Text, replacement: fn(RegexMatch) -> Text) -> Result[Text, StdError]
std:regex — pub fn regex_compiled_sub(re: Regex, text: Text, replacement: Text, count: Int) -> Result[Text, StdError]
std:regex — pub fn regex_compiled_split_limit(re: Regex, text: Text, maxsplit: Int) -> Result[List[Text], StdError]
std:semver — pub fn parse_version(value: Text) -> Result[SemVer, FileError]
std:semver — pub fn compare_versions(left: SemVer, right: SemVer) -> Int
std:smtp — pub fn smtp_limits_default() -> SmtpLimits
std:smtp — pub fn smtp_new(limits: SmtpLimits) -> Smtp
std:smtp — pub fn smtp_secured(smtp: Smtp) -> Smtp
std:smtp — pub fn smtp_state(smtp: Smtp) -> Text
std:smtp — pub fn smtp_unanswered(smtp: Smtp) -> Bool
std:smtp — pub fn smtp_offer(smtp: Smtp, keyword: Text) -> Option[Text]
std:smtp — pub fn smtp_hello(smtp: Smtp, name: Text) -> SmtpStep
std:smtp — pub fn smtp_starttls(smtp: Smtp) -> SmtpStep
std:smtp — pub fn smtp_login(smtp: Smtp, user: Text, password: Text) -> SmtpStep
std:smtp — pub fn smtp_send(smtp: Smtp, sender: Text, recipients: List[Text], message: Bytes) -> SmtpStep
std:smtp — pub fn smtp_quit(smtp: Smtp) -> SmtpStep
std:smtp — pub fn smtp_receive(smtp: Smtp, data: Bytes) -> SmtpStep
std:sqlite — pub fn sqlite_open(path: Text) -> Result[Db, StdError]
std:sqlite — pub fn sqlite_begin(database: Db) -> Result[Transaction, StdError]
std:sqlite — pub fn sqlite_begin_read(database: Db) -> Result[Transaction, StdError]
std:sqlite — pub fn sqlite_execute(transaction: Transaction, sql: Text, values: List[SqlValue]) -> Result[Int, StdError]
std:sqlite — pub fn sqlite_query(transaction: Transaction, sql: Text, values: List[SqlValue]) -> Result[List[SqlRow], StdError]
std:sqlite — pub fn sqlite_query_columns(transaction: Transaction, sql: Text, values: List[SqlValue]) -> Result[List[SqlColumn], StdError]
std:sqlite — pub fn sqlite_insert_columns(transaction: Transaction, prefix: Text, columns: List[SqlColumn], per_statement: Int) -> Result[Int, StdError]
std:sqlite — pub fn sqlite_commit(transaction: Transaction) -> Result[Unit, StdError]
std:sqlite — pub fn sqlite_rollback(transaction: Transaction) -> Result[Unit, StdError]
std:sqlite — pub fn sqlite_close(database: Db) -> Result[Unit, StdError]
std:tar — pub fn tar_write(directory: Text, archive: Text) -> Result[Int, StdError]
std:tar — pub fn tar_read(archive: Text, destination: Text) -> Result[Int, StdError]
std:tar — pub fn tar_list(archive: Text) -> Result[List[Text], StdError]
std:tar — pub fn tar_write_compressed(directory: Text, archive: Text, compression: Text, level: Int) -> Result[Int, StdError]
std:tar — pub fn tar_read_compressed(archive: Text, destination: Text, compression: Text) -> Result[Int, StdError]
std:tar — pub fn tar_list_compressed(archive: Text, compression: Text) -> Result[List[Text], StdError]
std:text — pub fn text_compare_scalar(left: Text, right: Text) -> Int
std:text — pub fn text_compare_bytes(left: Text, right: Text) -> Int
std:text — pub fn text_trim(value: Text) -> Text
std:text — pub fn text_split(value: Text, delimiter: Text) -> List[Text]
std:text — pub fn text_join(values: List[Text], delimiter: Text) -> Text
std:text — pub fn text_replace(value: Text, needle: Text, replacement: Text) -> Text
std:text — pub fn text_parse_integer(value: Text) -> Result[Int, FileError]
std:text — pub fn text_parse_decimal(value: Text) -> Result[Float64, FileError]
std:text — pub fn text_casefold(value: Text) -> Text
std:text — pub fn text_collapse_whitespace(value: Text) -> Text
std:text — pub fn text_normalize(value: Text, form: Text) -> Result[Text, StdError]
std:text — pub fn text_lower(value: Text) -> Text
std:text — pub fn text_upper(value: Text) -> Text
std:text — pub fn int_to_text_radix(value: Int, radix: Int) -> Text
std:text — pub fn text_parse_int_radix(text: Text, radix: Int) -> Result[Int, FileError]
std:text — pub fn text_starts_with(value: Text, prefix: Text) -> Bool
std:text — pub fn text_ends_with(value: Text, suffix: Text) -> Bool
std:text — pub fn text_contains(value: Text, needle: Text) -> Bool
std:text — pub fn text_index_of(value: Text, needle: Text) -> Option[Int]
std:time — pub fn today_local() -> Date
std:time — pub fn parse_date(value: Text) -> Result[Date, FileError]
std:time — pub fn parse_timestamp(value: Text) -> Result[Instant, FileError]
std:time — pub fn format_utc(value: Instant) -> Text
std:time — pub fn format_utc_date(value: Instant) -> Text
std:time — pub fn utc_datetime(value: Instant) -> LocalDateTime
std:time — pub fn utc_weekday(value: Instant) -> Int
std:time — pub fn resolve_local(local: LocalDateTime, timezone: Text) -> Result[TemporalResolution, TimeError]
std:time — pub fn time_zone_data_version() -> Text
std:time — pub fn parse_timestamp_with(value: Text, format: Text) -> Result[Instant, TimeError]
std:time — pub fn time_parse_timestamps(values: List[Text], format: Text) -> Result[TimestampBatch, TimeError]
std:time — pub fn time_local_datetime(value: Instant, timezone: Text) -> Result[LocalDateTime, TimeError]
std:time — pub fn time_zone_offset(value: Instant, timezone: Text) -> Result[Int, TimeError]
std:time — pub fn format_instant_with(value: Instant, format: Text, timezone: Text) -> Result[Text, TimeError]
std:time — pub fn date_to_days(date: Date) -> Int
std:time — pub fn date_from_days(days: Int) -> Date
std:time — pub fn date_to_text(date: Date) -> Text
std:time — pub fn date_weekday(date: Date) -> Int
std:time — pub fn date_month_length(year: Int, month: Int) -> Int
std:time — pub fn date_add_days(date: Date, days: Int) -> Date
std:time — pub fn date_add_months(date: Date, months: Int, day: Int = 0) -> Date
std:time — pub fn time_local_date(value: Instant, timezone: Text) -> Result[Date, TimeError]
std:toml — pub fn toml_parse(source: Text) -> Result[TomlDocument, StdError]
std:toml — pub fn toml_has(document: TomlDocument, path: List[Text]) -> Bool
std:toml — pub fn toml_get_text(document: TomlDocument, path: List[Text]) -> Result[Text, StdError]
std:toml — pub fn toml_get_text_list(document: TomlDocument, path: List[Text]) -> Result[List[Text], StdError]
std:toml — pub fn toml_keys(document: TomlDocument, path: List[Text]) -> Result[List[Text], StdError]
std:toml — pub fn toml_get_int(document: TomlDocument, path: List[Text]) -> Result[Int, StdError]
std:toml — pub fn toml_get_bool(document: TomlDocument, path: List[Text]) -> Result[Bool, StdError]
std:toml — pub fn toml_put_text(document: TomlDocument, path: List[Text], value: Text) -> Result[Unit, StdError]
std:toml — pub fn toml_put_int(document: TomlDocument, path: List[Text], value: Int) -> Result[Unit, StdError]
std:toml — pub fn toml_put_bool(document: TomlDocument, path: List[Text], value: Bool) -> Result[Unit, StdError]
std:toml — pub fn toml_render(document: TomlDocument) -> Text
std:toml — pub fn toml_parse_version(source: Text, version: Text) -> Result[TomlDocument, StdError]
std:toml — pub fn toml_version(document: TomlDocument) -> Text
std:toml — pub fn toml_kind(document: TomlDocument, path: List[Text]) -> Result[Text, StdError]
std:toml — pub fn toml_len(document: TomlDocument, path: List[Text]) -> Result[Int, StdError]
std:toml — pub fn toml_get_float(document: TomlDocument, path: List[Text]) -> Result[Float64, StdError]
std:toml — pub fn toml_get_datetime(document: TomlDocument, path: List[Text]) -> Result[Text, StdError]
std:toml — pub fn toml_get_instant(document: TomlDocument, path: List[Text]) -> Result[Instant, StdError]
std:toml — pub fn toml_get_date(document: TomlDocument, path: List[Text]) -> Result[Date, StdError]
std:toml — pub fn toml_get(document: TomlDocument, path: List[Text]) -> Result[TomlValue, StdError]
std:toml — pub fn toml_get_array_of_tables(document: TomlDocument, path: List[Text]) -> Result[List[TomlValue], StdError]
std:toml — pub fn toml_get_json(document: TomlDocument, path: List[Text]) -> Result[Json, StdError]
std:toml — pub fn toml_get_tagged_json(document: TomlDocument, path: List[Text]) -> Result[Json, StdError]
std:toml — pub fn toml_to_json(document: TomlDocument) -> Result[Json, StdError]
std:toml — pub fn toml_to_tagged_json(document: TomlDocument) -> Result[Json, StdError]
std:toml — pub fn toml_from_json(value: Json) -> Result[TomlDocument, StdError]
std:toml — pub fn toml_from_tagged_json(value: Json) -> Result[TomlDocument, StdError]
std:toml — pub fn toml_put_float(document: TomlDocument, path: List[Text], value: Float64) -> Result[Unit, StdError]
std:toml — pub fn toml_put_datetime(document: TomlDocument, path: List[Text], value: Text) -> Result[Unit, StdError]
std:toml — pub fn toml_put_json(document: TomlDocument, path: List[Text], value: Json) -> Result[Unit, StdError]
std:toml — pub fn toml_put_json_inline(document: TomlDocument, path: List[Text], value: Json) -> Result[Unit, StdError]
std:toml — pub fn toml_put_tagged_json(document: TomlDocument, path: List[Text], value: Json) -> Result[Unit, StdError]
std:toml — pub fn toml_put_tagged_json_inline(document: TomlDocument, path: List[Text], value: Json) -> Result[Unit, StdError]
std:toml — pub fn toml_put(document: TomlDocument, path: List[Text], value: TomlValue) -> Result[Unit, StdError]
std:toml — pub fn toml_put_array_of_tables(document: TomlDocument, path: List[Text], tables: List[Json]) -> Result[Unit, StdError]
std:toml — pub fn toml_remove(document: TomlDocument, path: List[Text]) -> Result[Bool, StdError]
std:types — pub fn std_error(code: Text, message: Text) -> StdError
std:types — pub fn sql_null() -> SqlValue
std:types — pub fn sql_integer(value: Int) -> SqlValue
std:types — pub fn sql_real(value: Float64) -> SqlValue
std:types — pub fn sql_text(value: Text) -> SqlValue
std:types — pub fn sql_blob(value: Bytes) -> SqlValue
std:unicode — pub fn unicode_casefold(value: Text) -> Text
std:unicode — pub fn unicode_casefold_simple(value: Text) -> Text
std:unicode — pub fn unicode_casefold_turkic(value: Text) -> Text
std:unicode — pub fn unicode_collapse_whitespace(value: Text) -> Text
std:unicode — pub fn unicode_normalize(value: Text, form: Text) -> Result[Text, StdError]
std:unicode — pub fn unicode_is_normalized(value: Text, form: Text) -> Result[Bool, StdError]
std:unicode — pub fn unicode_lower(value: Text) -> Text
std:unicode — pub fn unicode_upper(value: Text) -> Text
std:unicode — pub fn unicode_title(value: Text) -> Text
std:unicode — pub fn unicode_lower_in(value: Text, language: Text) -> Text
std:unicode — pub fn unicode_upper_in(value: Text, language: Text) -> Text
std:unicode — pub fn unicode_title_in(value: Text, language: Text) -> Text
std:unicode — pub fn unicode_caseless_equal(left: Text, right: Text) -> Bool
std:unicode — pub fn unicode_compat_caseless_equal(left: Text, right: Text) -> Bool
std:unicode — pub fn unicode_segments(value: Text, kind: Text) -> Result[List[Text], StdError]
std:unicode — pub fn unicode_bidi_levels(value: Text, direction: Text) -> Result[List[Int], StdError]
std:unicode — pub fn unicode_bidi_reorder(value: Text, direction: Text) -> Result[Text, StdError]
std:unicode — pub fn unicode_graphemes(value: Text) -> List[Text]
std:unicode — pub fn unicode_words(value: Text) -> List[Text]
std:unicode — pub fn unicode_sentences(value: Text) -> List[Text]
std:unicode — pub fn unicode_line_pieces(value: Text) -> List[Text]
std:unicode — pub fn unicode_width(value: Text) -> Int
std:unicode — pub fn unicode_property_value(code_point: Int, name: Text) -> Result[Text, StdError]
std:unicode — pub fn unicode_property(code_point: Int, name: Text) -> Result[Bool, StdError]
std:unicode — pub fn unicode_category(code_point: Int) -> Result[Text, StdError]
std:unicode — pub fn unicode_script(code_point: Int) -> Result[Text, StdError]
std:unicode — pub fn unicode_numeric(code_point: Int) -> Result[Text, StdError]
std:unicode — pub fn unicode_east_asian_width(code_point: Int) -> Result[Text, StdError]
std:unicode — pub fn unicode_name(code_point: Int) -> Result[Text, StdError]
std:unicode — pub fn unicode_lookup(name: Text) -> Result[Text, StdError]
std:unicode — pub fn unicode_compare(left: Text, right: Text, locale: Text) -> Result[Int, StdError]
std:unicode — pub fn unicode_sort_key(value: Text, locale: Text) -> Result[Bytes, StdError]
std:unicode — pub fn unicode_grapheme_breaks(value: Text) -> List[Int]
std:unicode — pub fn unicode_word_breaks(value: Text) -> List[Int]
std:unicode — pub fn unicode_sentence_breaks(value: Text) -> List[Int]
std:unicode — pub fn unicode_line_breaks(value: Text) -> List[Int]
std:unicode — pub fn unicode_mandatory_breaks(value: Text) -> List[Int]
std:unicode — pub fn unicode_wrap(value: Text, columns: Int) -> List[Text]
std:unicode — pub fn unicode_version() -> Text
std:unicode — pub fn unicode_locales() -> List[Text]
std:url — pub fn url_encode_component(value: Text) -> Text
std:url — pub fn url_decode_component(value: Text) -> Result[Text, StdError]
std:url — pub fn url_parse(input: Text) -> Result[Url, StdError]
std:url — pub fn url_to_text(url: Url) -> Text
std:url — pub fn url_query_parse(query: Text) -> Result[List[QueryPair], StdError]
std:url — pub fn url_query_build(pairs: List[QueryPair]) -> Text
std:url — pub fn url_resolve(base: Text, reference: Text) -> Result[Text, StdError]
std:vcard — pub fn vcard_limits_default() -> VCardLimits
std:vcard — pub fn vcard_parse(source: Bytes, limits: VCardLimits) -> Result[VCards, StdError]
std:vcard — pub fn vcard_new(name: Text) -> VCard
std:vcard — pub fn vcard_write(cards: List[VCard], version: Text = "") -> Result[Text, StdError]
std:websocket — pub fn ws_accept_key(key: Text) -> Text
std:websocket — pub fn ws_server_accept(request: HttpServerRequest) -> Result[WsConn, StdError]
std:websocket — pub fn ws_client_handshake(conn: TcpConn, host: Text, path: Text, timeout_ms: Int, seed: Int) -> Result[WsConn, StdError]
std:websocket — pub fn ws_send_text(ws: WsConn, text: Text) -> Result[Int, StdError]
std:websocket — pub fn ws_send_binary(ws: WsConn, data: Bytes) -> Result[Int, StdError]
std:websocket — pub fn ws_send_ping(ws: WsConn, data: Bytes) -> Result[Int, StdError]
std:websocket — pub fn ws_send_close(ws: WsConn, code: Int) -> Result[Int, StdError]
std:websocket — pub fn ws_close(ws: WsConn) -> Result[Unit, StdError]
std:websocket — pub fn ws_receive(ws: WsConn, timeout_ms: Int, max_message_bytes: Int) -> Result[WsMessage, StdError]
std:workbook — pub fn workbook_limits_default() -> WorkbookLimits
std:workbook — pub fn workbook_read_limited(data: Bytes, limits: WorkbookLimits) -> Result[Workbook, StdError]
std:workbook — pub fn workbook_read(data: Bytes) -> Result[Workbook, StdError]
std:workbook — pub fn workbook_write(workbook: Workbook) -> Result[Bytes, StdError]
std:workbook — pub fn workbook_write_ods(workbook: Workbook) -> Result[Bytes, StdError]
std:workbook — pub fn workbook_file_read(data: Bytes) -> Result[WorkbookFile, StdError]
std:workbook — pub fn workbook_file_read_limited(data: Bytes, limits: WorkbookLimits) -> Result[WorkbookFile, StdError]
std:workbook — pub fn workbook_file_write(file: WorkbookFile, format: Text) -> Result[Bytes, StdError]
std:workbook — pub fn cell_border(line: Text = "", color: Text = "") -> CellBorder
std:workbook — pub fn cell_style() -> CellStyle
std:workbook — pub fn cell_new(row: Int, column: Int, value: CellValue) -> Cell
std:workbook — pub fn cell_formula(row: Int, column: Int, formula: Text) -> Cell
std:workbook — pub fn sheet_new(name: Text, cells: List[Cell] = []) -> Sheet
std:workbook — pub fn workbook_new(sheets: List[Sheet]) -> Workbook
std:workbook — pub fn workbook_file_new(workbook: Workbook) -> WorkbookFile
std:workbook — pub fn sheet_detail_new(sheet: Text) -> SheetDetail
std:workbook — pub fn cell_look(style: CellStyle, strike: Bool = false, indent: Int = 0) -> CellLook
std:workbook — pub fn column_letters(column: Int) -> Text
std:workbook — pub fn cell_address(row: Int, column: Int) -> Text
std:workbook — pub fn cell_position(address: Text) -> Result[CellPosition, StdError]
std:workbook — pub fn range_address(range: CellRange) -> Text
std:workbook — pub fn range_parse(address: Text) -> Result[CellRange, StdError]
std:workbook — pub fn range_cells(range: CellRange) -> List[CellPosition]
std:workbook — pub fn sheet_cell(sheet: Sheet, row: Int, column: Int) -> Option[Cell]
std:workbook — pub fn sheet_value(sheet: Sheet, row: Int, column: Int) -> CellValue
std:workbook — pub fn sheet_set_cell(sheet: Sheet, cell: Cell) -> Sheet
std:workbook — pub fn sheet_used_range(sheet: Sheet) -> Option[CellRange]
std:workbook — pub fn sheet_to_rows(sheet: Sheet, max_values: Int = 4000000) -> Result[List[List[CellValue]], StdError]
std:workbook — pub fn cell_is_empty(value: CellValue) -> Bool
std:workbook — pub fn rows_to_sheet(name: Text, rows: List[List[CellValue]]) -> Sheet
std:workbook — pub fn cell_value_text(value: CellValue) -> Text
std:workbook — pub fn serial_to_date(serial: Float64, date_1904: Bool = false) -> Result[Text, StdError]
std:workbook — pub fn date_to_serial(date: Text, date_1904: Bool = false) -> Result[Float64, StdError]
std:xml — pub fn xml_limits_default() -> XmlLimits
std:xml — pub fn xml_parse(source: Bytes) -> Result[XmlDocument, StdError]
std:xml — pub fn xml_parse_limits(source: Bytes, limits: XmlLimits) -> Result[XmlDocument, StdError]
std:xml — pub fn xml_new(root: XmlName) -> Result[XmlDocument, StdError]
std:xml — pub fn xml_root(document: XmlDocument) -> XmlNode
std:xml — pub fn xml_kind(document: XmlDocument, node: XmlNode) -> Text
std:xml — pub fn xml_name(document: XmlDocument, node: XmlNode) -> XmlName
std:xml — pub fn xml_attributes(document: XmlDocument, node: XmlNode) -> List[XmlAttribute]
std:xml — pub fn xml_attribute(document: XmlDocument, node: XmlNode, namespace: Text, local: Text) -> Option[Text]
std:xml — pub fn xml_children(document: XmlDocument, node: XmlNode) -> List[XmlNode]
std:xml — pub fn xml_child_elements(document: XmlDocument, node: XmlNode, namespace: Text, local: Text) -> List[XmlNode]
std:xml — pub fn xml_parent(document: XmlDocument, node: XmlNode) -> Option[XmlNode]
std:xml — pub fn xml_text(document: XmlDocument, node: XmlNode) -> Text
std:xml — pub fn xml_set_attribute(document: XmlDocument, node: XmlNode, name: XmlName, value: Text) -> Result[Unit, StdError]
std:xml — pub fn xml_remove_attribute(document: XmlDocument, node: XmlNode, namespace: Text, local: Text) -> Result[Bool, StdError]
std:xml — pub fn xml_set_text(document: XmlDocument, node: XmlNode, text: Text) -> Result[Unit, StdError]
std:xml — pub fn xml_append_element(document: XmlDocument, parent: XmlNode, name: XmlName) -> Result[XmlNode, StdError]
std:xml — pub fn xml_insert_element_before(document: XmlDocument, sibling: XmlNode, name: XmlName) -> Result[XmlNode, StdError]
std:xml — pub fn xml_append_text(document: XmlDocument, parent: XmlNode, text: Text) -> Result[XmlNode, StdError]
std:xml — pub fn xml_remove(document: XmlDocument, node: XmlNode) -> Result[Unit, StdError]
std:xml — pub fn xml_render(document: XmlDocument) -> Bytes
std:xml — pub fn xml_reader(source: Bytes, limits: XmlLimits) -> Result[XmlReader, StdError]
std:xml — pub fn xml_reader_file(path: Text, limits: XmlLimits) -> Result[XmlReader, StdError]
std:xml — pub fn xml_next(reader: XmlReader) -> Result[XmlEvent, StdError]
std:xml — pub fn xml_skip(reader: XmlReader) -> Result[Unit, StdError]
std:xml — pub fn xml_writer() -> XmlWriter
std:xml — pub fn xml_write_declaration(writer: XmlWriter) -> Result[Unit, StdError]
std:xml — pub fn xml_write_start(writer: XmlWriter, name: XmlName, attributes: List[XmlAttribute]) -> Result[Unit, StdError]
std:xml — pub fn xml_write_text(writer: XmlWriter, text: Text) -> Result[Unit, StdError]
std:xml — pub fn xml_write_end(writer: XmlWriter) -> Result[Unit, StdError]
std:xml — pub fn xml_writer_finish(writer: XmlWriter) -> Result[Bytes, StdError]
std:xml — pub fn xml_escape_text(text: Text) -> Text
std:xml — pub fn xml_escape_attribute(text: Text) -> Text
std:yaml — pub fn yaml_parse(text: Text) -> Result[Json, StdError]
std:zip — pub fn zip_list(archive: Text) -> Result[List[ZipEntry], StdError]
std:zip — pub fn zip_list_password(archive: Text, password: Text) -> Result[List[ZipEntry], StdError]
std:zip — pub fn zip_comment(archive: Text) -> Result[Text, StdError]
std:zip — pub fn zip_read_entry(archive: Text, name: Text, max_output: Int) -> Result[Bytes, StdError]
std:zip — pub fn zip_read_entry_password(archive: Text, name: Text, max_output: Int, password: Text) -> Result[Bytes, StdError]
std:zip — pub fn zip_extract(archive: Text, destination: Text) -> Result[Int, StdError]
std:zip — pub fn zip_extract_password(archive: Text, destination: Text, password: Text) -> Result[Int, StdError]
std:zip — pub fn zip_write(directory: Text, archive: Text, level: Int) -> Result[Int, StdError]
std:zip — pub fn zip_write_comment(directory: Text, archive: Text, level: Int, comment: Text) -> Result[Int, StdError]
std:zip — pub fn zip_write_method(directory: Text, archive: Text, method: Text, level: Int, comment: Text) -> Result[Int, StdError]
std:zip — pub fn zip_pack_stored(entries: List[ZipInput], stored: List[Text], method: Text, level: Int, comment: Text) -> Result[Bytes, StdError]
std:zip — pub fn zip_pack_method(entries: List[ZipInput], method: Text, level: Int, comment: Text) -> Result[Bytes, StdError]
std:zip — pub fn zip_pack(entries: List[ZipInput], level: Int) -> Result[Bytes, StdError]
std:zip — pub fn zip_pack_comment(entries: List[ZipInput], level: Int, comment: Text) -> Result[Bytes, StdError]
std:zip — pub fn zip_write_entries(archive: Text, entries: List[ZipInput], level: Int) -> Result[Int, StdError]
std:zip — pub fn zip_write_entries_comment(archive: Text, entries: List[ZipInput], level: Int, comment: Text) -> Result[Int, StdError]
std:zip — pub fn zip_list_bytes(data: Bytes) -> Result[List[ZipEntry], StdError]
std:zip — pub fn zip_comment_bytes(data: Bytes) -> Result[Text, StdError]
std:zip — pub fn zip_read_entry_bytes(data: Bytes, name: Text, max_output: Int) -> Result[Bytes, StdError]
std:zip — pub fn zip_read_entry_bytes_password(data: Bytes, name: Text, max_output: Int, password: Text) -> Result[Bytes, StdError]
std:zip — pub fn zip_extract_bytes(data: Bytes, destination: Text) -> Result[Int, StdError]
std:zip — pub fn zip_extract_bytes_password(data: Bytes, destination: Text, password: Text) -> Result[Int, StdError]
```

## Effects and grants

Guest source cannot expand the host grants. File access is limited to granted roots and relative paths. Network access is denied by default and requires exact host grants. Environment variables and clock reads also require explicit grants. Resource limits are enforced by the host policy. This is a capability policy inside the runtime, not an operating-system sandbox.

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
max_redirects = 5
```

The default is no hosts, a 15-second total request timeout, a 1 MiB request limit, a 16 MiB response limit, and five redirects. Only HTTP/HTTPS URLs without embedded credentials are accepted. `http_get` follows redirects only to granted hosts and returns non-2xx statuses as typed errors. `http_request` restricts redirects to the initial host, caps request and response bodies while streaming, and returns non-2xx status, headers, and UTF-8 response text in its JSON envelope. `http_request_bytes` returns the status, headers, and exact body bytes as a `HttpResponse`; use `http_response_text` for a text body or `std:http.http_response_json` for JSON without an intermediate text copy. The client sends no `Accept-Encoding`; a body the host compresses anyway with `Content-Encoding` `zstd`, `br`, `gzip`, `x-gzip` or `deflate` is decoded within the response limit, and stacked or other encodings are `R_HTTP_ENCODING`. Proxies are disabled so ambient proxy settings cannot route a request outside the declared host policy. HTTP requests share one total deadline across connection and response-body reads, and poll both invocation cancellation and `parallel_map` worker cancellation while active. A worker failure interrupts in-flight HTTP requests, stops new work, and joins the remaining workers before returning. Completed external effects are not rolled back. DNS rebinding and network egress confinement require operating-system controls outside the language runtime. Streaming response APIs remain planned.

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

Writes serialize. `sqlite_begin` takes the database's write lock at once (`BEGIN IMMEDIATE`), so only one write transaction per database file is open at a time, across every worker and process. Another `sqlite_begin` waits for it and fails with `E_SQLITE_BEGIN` after 2000 ms if the holder has not committed or rolled back by then. Measured with the probe `std:sqlite` programs on one machine: a reader that used `sqlite_begin` while a writer held its transaction for about 2.1 s waited 1.7 s for the commit, and with a holder that kept the lock for longer than the deadline every attempt failed after about 2.1 s.

Readers should use `sqlite_begin_read`. It opens `BEGIN DEFERRED`, which takes no write lock, so a reader does not queue behind writers and does not fail with `E_SQLITE_BEGIN` while a writer holds its transaction. A write statement (`INSERT`, `UPDATE`, `DELETE`, DDL) or a transaction-control statement (`BEGIN`, `COMMIT`, `ROLLBACK`, `SAVEPOINT`, `RELEASE`) inside a read transaction returns `E_SQLITE_READ_ONLY`; nothing is changed and the transaction stays usable until `sqlite_commit` or `sqlite_rollback`. A read transaction sees the data committed when its first statement ran. While a read transaction holds its shared lock, a writer's commit waits for it, up to the same deadline, so end read transactions promptly. Leaving one open at worker exit or at the end of the program rolls it back and releases the lock.


HMAC operations consume exact `Bytes` without text conversion. `crypto_hmac_sha256(key, body)` returns a 32-byte digest; `crypto_verify_hmac_sha256(key, body, expected)` returns false for any digest whose length is not 32 and uses the crypto library's verification routine for a candidate digest. Secret material is not included in service errors. Unicode operations use ICU4X full locale-independent case folding and its Unicode `White_Space` property; whitespace collapse trims the ends and replaces each internal run with one ASCII space. Neither operation normalizes text. `text_normalize(text, form)` accepts only `NFC`, `NFD`, `NFKC`, and `NFKD`. The shipped Unicode data version is 18.0.0. Python comparisons record `unicodedata.unidata_version`; differences caused by Unicode data releases are reported separately from case-folding algorithm mismatches.

TOML parsing preserves the original source bytes for an unedited document. Typed `toml_get_*` and `toml_put_*` operations reject missing paths, invalid keys, and mismatched scalar types. Edits are reparsed and checked before publication; targeted scalar replacements preserve surrounding source formatting. Unknown TOML values remain intact. `toml_render` returns the original bytes for a no-op and the validated edited document otherwise.

`calendar_parse` returns each `VEVENT` with UID, summary, status, recurrence rule, and either explicit all-day dates or timed `TemporalResolution` values. Timed endpoints preserve their original local values and timezone, and classify gaps and folds without selecting an instant. Embedded `VTIMEZONE` rules take precedence over a same-named IANA zone; floating times and unknown zones are errors. Event RRULE text is retained without expanding events, in a canonical order (FREQ, then INTERVAL and WKST when not the default, the BY parts, then UNTIL or COUNT).

Both `calendar_parse` and `resolve_local` run on Guion's own code, with nothing read from the system at run time. `resolve_local` uses `guion-tz` (`crates/tz`): the IANA time zone database 2026c (`time_zone_data_version()`), compiled into the runtime, exact for the years 1 to 2582. It accepts every zone and link name of the database's default build (the main data with `backward` and `factory`, as `zic` builds it; `backzone` is not included). That includes 106 names the previous library listed but could not load (`E_TIMEZONE_DATA`), such as `Etc/GMT`, `Canada/Eastern` and `EST5EDT`. `calendar_parse` uses `guion-ical` (`crates/ical`), an RFC 5545 reader. It reads content lines, `VCALENDAR`, `VEVENT` and `VTIMEZONE` with `STANDARD` and `DAYLIGHT` observances (`DTSTART`, `TZOFFSETFROM`, `TZOFFSETTO`, `RDATE`, and `RRULE` with `FREQ=YEARLY` or `MONTHLY`, `BYMONTH`, `BYDAY` with ordinals, `BYMONTHDAY`, `BYYEARDAY`, `BYSETPOS`, `UNTIL` and `COUNT`). A `TZID` is looked up in the calendar's own `VTIMEZONE`s first, then among the IANA names, then with the prefixes `/freeassociation.sourceforge.net/` (and `.../Tzfile/`) and `/citadel.org/<version>/` removed. An all-day `DATE` must name a day its month has (RFC 5545 section 3.3.4). The limits are 16 MiB of input and 100,000 events, and a calendar's own zones may be expanded over at most 2,000,000 years and months in all. Past any of them, the error is `E_ICAL_LIMIT`.

## Stable compiler and runtime error codes

Codes below are collected from compiler/runtime source and Guion language files. Host error codes are also documented beside their operations in the host API contract.

```text
E_ABI_ARTIFACT
E_ABI_ENTRY
E_ABI_LIMIT
E_ABI_POINTER
E_ABI_REQUEST
E_ABI_STATE
E_ABI_VALUE
E_ABI_VALUE_UNSUPPORTED
E_ABI_VERSION
E_ARCHIVE_EMPTY
E_ARCHIVE_TOO_LARGE
E_ARTIFACT_BOOL
E_ARTIFACT_ENCODING
E_ARTIFACT_EXTERNAL_KIND
E_ARTIFACT_FLOAT
E_ARTIFACT_INT
E_ARTIFACT_JSON
E_ARTIFACT_LIMIT
E_ARTIFACT_MAGIC
E_ARTIFACT_MAP
E_ARTIFACT_METADATA
E_ARTIFACT_METADATA_SCHEMA
E_ARTIFACT_NESTING
E_ARTIFACT_OP
E_ARTIFACT_OPCODE
E_ARTIFACT_RESOURCE
E_ARTIFACT_SIGNATURE
E_ARTIFACT_SIZE
E_ARTIFACT_TRAILING
E_ARTIFACT_TRUNCATED
E_ARTIFACT_TYPE
E_ARTIFACT_UTF8
E_ARTIFACT_VALUE
E_ARTIFACT_VERSION
E_ASSIGN_IMMUTABLE
E_ASSIGN_SLICE
E_AUTH_INVALID
E_AUTH_REQUIRED
E_B
E_BASE32
E_BASE58
E_BASE64_INVALID
E_BIDI_DIRECTION
E_BLOCK_EMPTY
E_BLOCK_UNCLOSED
E_BLOSC_ARGUMENT
E_BLOSC_DATA
E_BODY_INVALID
E_BODY_LIMIT
E_BODY_LIMITS_INVALID
E_BODY_MALFORMED
E_BODY_NOT_MULTIPART
E_BODY_STORE_FAILED
E_BRACKET_MISMATCH
E_BRACKET_UNCLOSED
E_BYTES_LIMIT
E_BYTES_RANGE
E_CALL_ARITY
E_CALL_KEYWORD
E_CAPABILITY_UNSUPPORTED
E_CHANNEL_OUTSIDE_TOGETHER
E_CID
E_CLI_DUPLICATE
E_CLI_REQUIRED
E_CLI_SCHEMA
E_CLI_UNKNOWN
E_CLI_VALUE
E_CMS_
E_CMS_ARGUMENT
E_CMS_DER
E_CMS_UNSUPPORTED
E_COMPRESS_
E_COMPRESS_ARGUMENT
E_COMPRESS_CORRUPT
E_COMPRESS_IO
E_COMPRESS_LIMIT
E_COMPRESS_MEMLIMIT
E_COMPRESS_TRAILING_DATA
E_COMPRESS_TRUNCATED
E_COMPRESS_UNSUPPORTED
E_CONST_ORDER
E_CONST_SIZE
E_CONST_VALUE
E_COOKIE_
E_COOKIE_ATTRIBUTE_INVALID
E_COOKIE_EXPIRES_INVALID
E_COOKIE_MAX_AGE_INVALID
E_COOKIE_NAME_INVALID
E_COOKIE_SAMESITE_INVALID
E_COOKIE_SAMESITE_NONE_NEEDS_SECURE
E_CRYPTO_AUTHENTICATION
E_CRYPTO_INPUT
E_CRYPTO_SCHEME
E_CSV_EMPTY
E_CSV_OPTION
E_CSV_VALUE
E_DAGCBOR_DECODE
E_DAGCBOR_LINK
E_DAGCBOR_VALUE
E_DATE
E_DATE_FORMAT
E_DATE_RANGE
E_DECIMAL_MODE
E_DECIMAL_PARSE
E_DEFAULT_ARGUMENT
E_DEFAULT_ORDER
E_DEPENDENCY_INSTALL_FAILED
E_DEPENDENCY_RESOLUTION_FAILED
E_DICTIONARY
E_DID_KEY
E_DOCUMENT_ENCRYPTED
E_DOCUMENT_FORMAT
E_DOCUMENT_LIMIT
E_DOCUMENT_UNSUPPORTED
E_DOCUMENT_VALUE
E_ENCODING_INVALID
E_ENCODING_LABEL
E_ENCODING_UNAVAILABLE
E_ENTROPY_UNAVAILABLE
E_ENTRY_MISSING
E_ENTRY_SIGNATURE
E_ENUMERATE_CONTEXT
E_ENUM_ARITY
E_ENUM_EMPTY
E_ENUM_FIELD_TYPE
E_ENUM_UNCLOSED
E_ENUM_VARIANT_DUPLICATE
E_ENUM_VARIANT_NAME
E_EXTERN_HOST_KEYWORD
E_EXTERN_HOST_TYPE
E_EXTERN_LANGUAGE
E_EXTERN_PUBLIC
E_EXTERN_TARGET
E_EXTERN_TYPE
E_FIELD_LITERAL
E_FIELD_PRIVATE
E_FIELD_UNKNOWN
E_FLOAT_LITERAL
E_FLOAT_PARSE
E_FN_CLOSURE
E_FN_COMPARE
E_FN_NOT_SERIALIZABLE
E_FONT_
E_FONT_ARGUMENT
E_FONT_FORMAT
E_FONT_LIMIT
E_FONT_MISSING
E_FONT_TABLE
E_FONT_TRUNCATED
E_FORMULA_ARITY
E_FORMULA_FILE
E_FORMULA_FUNCTION
E_FORMULA_LIMIT
E_FORMULA_RANGE
E_FORMULA_SEPARATOR
E_FORMULA_SHEET_
E_FORMULA_SHEET_GROUPING
E_FORMULA_SHEET_LITERAL
E_FORMULA_SHEET_OPERATOR
E_FORMULA_SHEET_REF
E_FORMULA_SYNTAX
E_FORMULA_TYPE
E_FORMULA_VERSION
E_FRAME_ARGUMENT
E_FRAME_COLUMN
E_FRAME_EXPR
E_FRAME_FORMAT
E_FRAME_INDEX
E_FRAME_KIND
E_FRAME_LIMIT
E_FRAME_MERGE
E_FRAME_NAME
E_FRAME_PARSE
E_FRAME_SHAPE
E_FRAME_TZ
E_FRAME_VALUE
E_FSTRING_FORMAT
E_FSTRING_HOLE
E_FS_WALK
E_FS_WALK_LIMIT
E_FS_WALK_ROOT
E_FS_WALK_UTF8
E_GENERIC_ARITY
E_GENERIC_CALL
E_GENERIC_INFER
E_GENERIC_LIMIT
E_GENERIC_PARAMETER
E_HASH_MISMATCH
E_HASH_MISSING
E_HEX_INVALID
E_HLC
E_HLC_COUNTER
E_HLC_DRIFT
E_HTML_EDIT
E_HTML_LIMIT
E_HTML_NODE
E_HTML_SELECTOR
E_HTTP_BODY_TOO_LARGE
E_HTTP_CLOSED
E_HTTP_HEADER_INVALID
E_HTTP_HEADER_TOO_LARGE
E_HTTP_REQUEST_INVALID
E_HTTP_STATUS_INVALID
E_HTTP_STREAM_FILE
E_HTTP_STREAM_RANGE
E_HTTP_STREAM_READ
E_HTTP_UNSUPPORTED
E_HYPHEN_ARGUMENT
E_HYPHEN_FILE
E_HYPHEN_PATTERN
E_ICAL_
E_ICAL_DATE
E_ICAL_EVENT
E_ICAL_FLOATING
E_ICAL_LIMIT
E_ICAL_PARSE
E_ICAL_RANGE
E_ICAL_TZID
E_ICAL_UID
E_ICAL_UTF8
E_ICAL_VALUE
E_IMAGE_ARGUMENT
E_IMAGE_FORMAT
E_IMAGE_LIMIT
E_IMAGE_UNSUPPORTED
E_IMAP_ARGUMENT
E_IMAP_LIMIT
E_IMAP_PROTOCOL
E_IMAP_STATE
E_IMAP_TLS
E_IMPORT_DUPLICATE
E_IMPORT_ESCAPE
E_IMPORT_PATH
E_IMPORT_PROJECT_REQUIRED
E_IMPORT_READ
E_IMPORT_REQUIRED
E_IMPORT_ROOT
E_INDENT_TAB
E_INDENT_WIDTH
E_INTERNAL
E_INT_LITERAL
E_INT_PARSE
E_JSON_DEPTH
E_JSON_DUPLICATE
E_JSON_ENCODING
E_JSON_INDEX
E_JSON_INFINITY
E_JSON_MISSING
E_JSON_SHAPE
E_JSON_SYNTAX
E_JSON_TYPE
E_LABEL_DUPLICATE
E_LABEL_UNKNOWN
E_LOG_BUSY
E_LOG_LEVEL
E_LZF_DATA
E_LZO_DATA
E_M
E_MAIN_EXIT_CODE
E_MAIN_RETURN
E_MANAGED_PYTHON_UNAVAILABLE
E_MAP_DUPLICATE_KEY
E_MATCH_DUPLICATE
E_MATCH_EMPTY
E_MATCH_MISSING_VARIANT
E_MATCH_NONEXHAUSTIVE
E_MATCH_PATTERN
E_MATCH_TYPE
E_MATCH_UNCLOSED
E_MATCH_VARIANT
E_MBOX_FORMAT
E_MERGE_ID
E_MERGE_INDEX
E_MERGE_RUN
E_MERGE_SNAPSHOT
E_META_INVALID
E_META_TOO_LARGE
E_MIME_DRAFT
E_MIME_LIMIT
E_MIME_PARSE
E_MODULE_COUNT
E_MODULE_CYCLE
E_MODULE_DEPTH
E_MODULE_EMPTY
E_MODULE_SIZE
E_MULTIBASE
E_NAME_AMBIGUOUS
E_NAME_DUPLICATE
E_NAME_INVALID
E_NAME_UNKNOWN
E_NET_
E_NET_ARGUMENT
E_NET_DENIED
E_NET_HANDLE
E_NET_IO
E_NET_LIMIT
E_NET_REFUSED
E_NET_RESOLVE
E_NET_TIMEOUT
E_NORMALIZATION_FORM
E_NOT_FOUND
E_NOT_OWNER
E_NO_LOOP
E_NUMBER_LITERAL
E_OPTION_CONSTRUCTOR_CONTEXT
E_OPTION_CONSTRUCTOR_TYPE
E_ORC_DECIMAL
E_ORC_STREAM
E_PACKAGE_ARCHIVE
E_PACKAGE_ARGUMENT
E_PACKAGE_CHECKSUM
E_PACKAGE_FAILED
E_PACKAGE_GUION_VERSION
E_PACKAGE_LOCK
E_PACKAGE_LOG
E_PACKAGE_MANIFEST
E_PACKAGE_NOT_FOUND
E_PACKAGE_NOT_LOCKED
E_PACKAGE_OUTPUT_EXISTS
E_PACKAGE_PROJECT
E_PACKAGE_REGISTRY
E_PACKAGE_SCOPE_RESERVED
E_PACKAGE_SIGNATURE
E_PACKAGE_VERIFY_FAILED
E_PAGE_ADDRESS
E_PAGE_DOCUMENT
E_PARALLEL_RESOURCE
E_PARQUET_
E_PARQUET_ARGUMENT
E_PARQUET_COLUMN
E_PARQUET_FORMAT
E_PARQUET_KEY
E_PARQUET_LIMIT
E_PARQUET_SHAPE
E_PARQUET_UNSUPPORTED
E_PARQUET_VALUE
E_PDF_ARGUMENT
E_PDF_IMAGE
E_PDF_LIMIT
E_PDF_PASSWORD
E_PDF_READ
E_PDF_SIGNATURE
E_PDF_UNSUPPORTED
E_PICKLE_SHAPE
E_PLOT_KIND
E_PLOT_SHAPE
E_PLOT_VALUE
E_POSTGRES_ARGUMENT
E_POSTGRES_AUTH
E_POSTGRES_CLOSED
E_POSTGRES_COLUMN
E_POSTGRES_LIMIT
E_POSTGRES_PROTOCOL
E_POSTGRES_ROLLED_BACK
E_POSTGRES_SERVER
E_POSTGRES_STATE
E_POSTGRES_TLS
E_POSTGRES_TYPE
E_POSTGRES_URL
E_POSTGRES_VALUE
E_PRINT_VALUE
E_PROCESS_ARGUMENT
E_PROCESS_DENIED
E_PROCESS_OUTPUT_LIMIT
E_PROCESS_RESULT
E_PROCESS_SPAWN
E_PROCESS_TIMEOUT
E_PROCESS_WAIT
E_PROCESS_WRITE
E_PROJECT_ENTRY
E_PROJECT_NOT_FOUND
E_PROJECT_ROOT
E_PST_DAMAGED
E_PST_ENCRYPTED
E_PST_FORMAT
E_PST_LIMIT
E_PST_MISSING
E_PUBLISHER_INVALID
E_PYTHON_ARGUMENT_ORDER
E_PYTHON_BOOL
E_PYTHON_CLASS
E_PYTHON_COMPREHENSION
E_PYTHON_DEF
E_PYTHON_ELIF
E_PYTHON_FSTRING
E_PYTHON_IMPORT
E_PYTHON_KEYWORD
E_PYTHON_KEYWORD_DUPLICATE
E_PYTHON_TRY
E_QR_ARGUMENT
E_QR_TOO_LONG
E_RANDOM_COUNT
E_RANGE_CONTEXT
E_RANGE_STEP
E_RECORD_EMPTY
E_RECORD_FIELD_DUPLICATE
E_RECORD_NAME
E_RECORD_UNCLOSED
E_REGEX
E_REGEX_FLAGS
E_REGEX_INVALID
E_REGEX_LIMIT
E_REGEX_SIZE
E_REGEX_SYNTAX
E_REGEX_TEMPLATE
E_REGISTRY
E_RESOURCE_CLOSED
E_RESOURCE_LIMIT
E_RESOURCE_OWNER
E_RESOURCE_STALE
E_RESULT_CONSTRUCTOR_CONTEXT
E_RESULT_CONSTRUCTOR_TYPE
E_RESULT_TRY_ERROR
E_RESULT_TRY_FUNCTION
E_RESULT_TRY_TYPE
E_RETURN_MISSING
E_SAS_PAGE
E_SAS_ROW
E_SCOPE_ESCAPE
E_SEAL_FORMAT
E_SEAL_OPEN
E_SEMVER_BUILD
E_SEMVER_CORE
E_SEMVER_IDENTIFIER
E_SEMVER_LIMIT
E_SEMVER_PRERELEASE
E_SIGNING_UNAVAILABLE
E_SMTP_ARGUMENT
E_SMTP_AUTH
E_SMTP_LIMIT
E_SMTP_PROTOCOL
E_SMTP_SIZE
E_SMTP_STATE
E_SMTP_TLS
E_SMTP_UTF8
E_SORT_COMPARATOR
E_SORT_EFFECT
E_SORT_KEY
E_SOURCE_IDENTITY
E_SOURCE_READ
E_SQLITE_BEGIN
E_SQLITE_CANCELLED
E_SQLITE_CAPABILITY
E_SQLITE_COLUMNS
E_SQLITE_COMMIT
E_SQLITE_EXECUTE
E_SQLITE_NESTED_TRANSACTION
E_SQLITE_OPEN
E_SQLITE_PATH
E_SQLITE_POLICY
E_SQLITE_QUERY
E_SQLITE_READ_ONLY
E_SQLITE_RESULT_LIMIT
E_SQLITE_ROLLBACK
E_SQLITE_STALE
E_SQLITE_SYNTAX
E_SQLITE_UTF8
E_SQLITE_VALUE
E_START_OUTSIDE_TOGETHER
E_STDIN_LIMIT
E_STDIN_LINE_LIMIT
E_STDIN_READ
E_STDIN_UTF8
E_STMT_EXPR
E_STRING_ESCAPE
E_STRING_UNCLOSED
E_SYNC_ARGUMENT
E_SYNC_CONFIGURATION
E_SYNC_FAILED
E_SYNC_LOCK_INVALID
E_SYNC_PROJECT
E_SYNTAX
E_TAR_CORRUPT
E_TAR_LIMIT
E_TAR_UNSAFE_PATH
E_TAR_UNSUPPORTED_ENTRY
E_TEST_SIGNATURE
E_TEXT_DELIMITER
E_TIME
E_TIMESTAMP_FORMAT
E_TIMESTAMP_OFFSET
E_TIMESTAMP_PRECISION
E_TIMESTAMP_RANGE
E_TIMEZONE_COMPLEX
E_TIMEZONE_DATA
E_TIMEZONE_UNKNOWN
E_TIME_FORMAT
E_TIME_INPUT
E_TIME_PARSE
E_TIME_RANGE
E_TLOCK_DECRYPT
E_TLOCK_FORMAT
E_TLS_
E_TLS_ARGUMENT
E_TLS_CERTIFICATE
E_TLS_HANDSHAKE
E_TOGETHER_EXIT
E_TOML_DATETIME
E_TOML_EDIT
E_TOML_FLOAT
E_TOML_INTEGER_RANGE
E_TOML_JSON
E_TOML_KEY
E_TOML_LIMIT
E_TOML_MISSING
E_TOML_PARSE
E_TOML_TYPE
E_TOML_VERSION
E_TSA_ALG
E_TSA_DIGEST
E_TSA_FORMAT
E_TSA_HTTP
E_TSA_NONCE
E_TSA_STATUS
E_TYPE_ANNOTATION
E_TYPE_ARGUMENT
E_TYPE_ASSIGN
E_TYPE_CONDITION
E_TYPE_FIELD
E_TYPE_INDEX
E_TYPE_ITERATION
E_TYPE_LIST_EMPTY
E_TYPE_LIST_ITEM
E_TYPE_MAP_EMPTY
E_TYPE_MAP_KEY
E_TYPE_MAP_VALUE
E_TYPE_MISMATCH
E_TYPE_OPERATOR
E_TYPE_RETURN
E_TYPE_SET
E_TYPE_UNKNOWN
E_UNICODE_CODE_POINT
E_UNICODE_LOCALE
E_UNICODE_MODE
E_UNICODE_NAME
E_UNICODE_PROPERTY
E_UNICODE_SEGMENT_KIND
E_URL_BASE
E_URL_INVALID
E_URL_REFERENCE
E_UTF8_INVALID
E_UV_NOT_FOUND
E_UV_UNAVAILABLE
E_UV_VERSION_MISMATCH
E_VARINT
E_VAR_TOP_LEVEL
E_VCARD_LIMIT
E_VCARD_PARSE
E_VCARD_VALUE
E_VERSION_EXISTS
E_VERSION_INVALID
E_WORKBOOK_ENCRYPTED
E_WORKBOOK_FORMAT
E_WORKBOOK_INVALID
E_WORKBOOK_LIMIT
E_WORKBOOK_UNSUPPORTED
E_WS_CLOSED
E_WS_HANDSHAKE
E_WS_PROTOCOL
E_WS_TOO_LARGE
E_X509
E_X509_ALG
E_XML_
E_XML_DOCTYPE
E_XML_EDIT
E_XML_ENCODING
E_XML_LIMIT
E_XML_NAMESPACE
E_XML_NODE
E_XML_PARSE
E_XML_WRITE
E_ZIP_CRC
E_ZIP_FORMAT
E_ZIP_LIMIT
E_ZIP_NOT_FOUND
E_ZIP_PASSWORD
E_ZIP_PATH
E_ZIP_UNSUPPORTED
R_ALLOCATION_LIMIT
R_ARGUMENT_INDEX
R_ARRAY_ARGUMENT
R_ARRAY_CONVERSION
R_ARRAY_EMPTY
R_ARRAY_INDEX
R_ARRAY_OVERFLOW
R_ARRAY_SHAPE
R_ARTIFACT_INVALID
R_ARTIFACT_VERSION
R_ASSERTION
R_BYTE_RANGE
R_CALL_ARITY
R_CALL_DEPTH
R_CALL_TARGET
R_CALL_TYPE
R_CANCELLED
R_CHANNEL_CAPACITY
R_CHANNEL_CLOSED
R_CLOCK_DENIED
R_CLOCK_RANGE
R_CLOCK_UNAVAILABLE
R_COLLECTION_LIMIT
R_CSV_MALFORMED
R_DEADLINE
R_DEADLOCK
R_DECIMAL_DOMAIN
R_DECIMAL_OVERFLOW
R_DIV_ZERO
R_ENV_DENIED
R_ENV_ENCODING
R_EXPORT_UNKNOWN
R_FILE_
R_FILE_EXISTS
R_FILE_LIMIT
R_FILE_MODE_INVALID
R_FILE_NOT_DIRECTORY
R_FILE_NOT_FOUND
R_FILE_PERMISSION
R_FILE_READ
R_FILE_UNSUPPORTED
R_FILE_UTF8
R_FILE_WRITE
R_FLOAT_NONFINITE
R_FN_CLOSURE
R_FN_INVALID
R_FORMAT_ARGUMENT
R_FORMULA_
R_FORMULA_CALC
R_FORMULA_CURRENCY
R_FORMULA_NA
R_FORMULA_NULL
R_FORMULA_NUM
R_FORMULA_REF
R_FORMULA_SPILL
R_FORMULA_TYPE
R_HOST_CALL_DENIED
R_HOST_CALL_FAILED
R_HOST_CALL_NESTED
R_HOST_CALL_UNAVAILABLE
R_HOST_DENIED
R_HOST_UNSUPPORTED
R_HTTP_CANCELLED
R_HTTP_CLIENT
R_HTTP_ENCODING
R_HTTP_HEADER
R_HTTP_LIMIT
R_HTTP_METHOD
R_HTTP_REDIRECT
R_HTTP_REQUEST
R_HTTP_STATUS
R_HTTP_TIMEOUT
R_HTTP_URL
R_INDEX_BOUNDS
R_INDEX_INVALID
R_INSTANCE_CLOSED
R_INTEGER_LIMIT
R_JSON_DEPTH
R_JSON_DUPLICATE_KEY
R_JSON_ENCODE
R_JSON_FIELD
R_JSON_INDENT
R_JSON_INDEX
R_JSON_KEY
R_JSON_PARSE
R_JSON_TYPE
R_LABEL_DENIED
R_LABEL_TERMS
R_LIST_INDEX
R_LOCAL_UNINITIALIZED
R_MAP_DUPLICATE_KEY
R_MAP_KEY
R_MAP_KEY_MISSING
R_MATH_DOMAIN
R_NATIVE_BRIDGE
R_NATIVE_INVALID
R_NATIVE_RESULT
R_NETWORK_DENIED
R_NO_RETURN
R_OPTION_UNWRAP
R_OUTPUT_CLOSED
R_OUTPUT_LIMIT
R_PARALLEL_LIMIT
R_PROCESS_INVALID
R_PYTHON_ARGUMENT
R_PYTHON_CALL
R_PYTHON_CLOSED
R_PYTHON_CONVERSION
R_PYTHON_CRASH
R_PYTHON_FRAME
R_PYTHON_PROTOCOL
R_PYTHON_RETURN_TYPE
R_PYTHON_START
R_PYTHON_TIMEOUT
R_PYTHON_UNAVAILABLE
R_PYTHON_UNCONFIGURED
R_RADIX_RANGE
R_RANDOM_RANGE
R_RANGE_STEP
R_RESOURCE_CLOSED
R_RESOURCE_MODE
R_RESOURCE_OWNER
R_RESOURCE_STALE
R_RESULT_ERROR
R_RESULT_UNWRAP
R_RETURN_INVALID
R_SHIFT_RANGE
R_SLEEP_RANGE
R_SORT_ORDER
R_SQLITE_VALUE
R_STACK_INVALID
R_STACK_UNDERFLOW
R_START_OUTSIDE_TOGETHER
R_STEP_LIMIT
R_TAPE
R_TAPE_DIVERGED
R_TAPE_REDACTED
R_TASK_INVALID
R_TEXT_LIMIT
R_TIME_RANGE
R_TOML_RENDER
R_TYPE_INVALID
R_WORKER_CANCELLED
R_WORKER_PANIC
```

## Runnable recipes

### JSON file CLI

Command: `cargo run --locked -p guion-cli -- run docs/agents/examples/file_data_cli.gu records.json`

```guion
fn main() -> Int:
    let arguments = args()
    if len(arguments) != 1:
        print("usage: file_data_cli.gu JSON_FILE")
        return 2

    let source = read_text(arguments[0])
    if not is_ok(source):
        print(file_error_code(error(source)))
        return 1

    let parsed = json_parse(unwrap(source))
    if not is_ok(parsed):
        print(json_error_code(error(parsed)))
        return 1

    let rows = unwrap(parsed)
    print(json_len(rows))
    return 0
```

### Granted HTTP request

Command: `cargo run --locked -p guion-cli -- run --allow-http-host api.example.org docs/agents/examples/http_request.gu https://api.example.org/health`

```guion
import "std:http"

fn get_response(url: Text) -> Result[HttpResponse, HttpError]:
    let headers: Map[Text, Text] = {}
    return http_request_bytes("GET", url, headers, bytes_from_text(""), 1000)

fn show_response(response: HttpResponse) -> Int:
    let body_text = http_response_text(response)
    if not is_ok(body_text):
        let problem = error(body_text)
        eprint(http_error_code(problem))
        eprint(http_error_message(problem))
        return 1

    print(response.status)
    print(unwrap(body_text))

    let body_json = http_response_json(response)
    if not is_ok(body_json):
        let problem = error(body_json)
        eprint(problem.code)
        eprint(problem.message)
        return 1

    print(json_stringify(unwrap(body_json)))
    return 0

fn main() -> Int:
    let arguments = args()
    if len(arguments) != 1:
        print("usage: http_request.gu URL")
        return 2

    match get_response(arguments[0]):
        Ok(response):
            return show_response(response)
        Err(problem):
            eprint(http_error_code(problem))
            eprint(http_error_message(problem))
            return 1
```

### TOML and SQLite

Command: `cargo run --locked -p guion-cli -- run --file-root /tmp/guion-agent-data docs/agents/examples/sqlite_toml.gu`

```guion
import "std:fs"
import "std:sqlite"
import "std:toml"
import "std:types"

fn run_recipe() -> Result[Text, StdError]:
    let settings_text = fs_read_text("settings.toml")?

    let settings = toml_parse(settings_text)?
    let app_name = toml_get_text(settings, ["app", "name"])?

    let database = sqlite_open("agent-recipes.sqlite3")?
    let transaction = sqlite_begin(database)?
    let created = sqlite_execute(transaction, "CREATE TABLE IF NOT EXISTS runs (name TEXT NOT NULL)", [])?
    if created != 0:
        return Err(std_error("E_SQLITE_CREATE", "table creation unexpectedly changed rows"))
    let inserted = sqlite_execute(transaction, "INSERT INTO runs (name) VALUES (?)", [sql_text(app_name)])?
    if inserted != 1:
        return Err(std_error("E_SQLITE_INSERT", "expected one settings row to be inserted"))
    let rows = sqlite_query(transaction, "SELECT name FROM runs ORDER BY rowid DESC LIMIT 1", [])?
    if len(rows) == 0:
        return Err(std_error("E_SQLITE_EMPTY", "query returned no rows"))
    let row = rows[0]
    if len(row.values) == 0:
        return Err(std_error("E_SQLITE_EMPTY", "query returned a row with no values"))
    let name = row.values[0].text

    let committed = sqlite_commit(transaction)
    if not is_ok(committed):
        return Err(error(committed))
    let closed = sqlite_close(database)
    if not is_ok(closed):
        return Err(error(closed))
    return Ok(name)

fn main() -> Int:
    match run_recipe():
        Ok(name):
            print(name)
            return 0
        Err(problem):
            eprint(problem.code)
            eprint(problem.message)
            return 1
```

### Bounded concurrent work

Command: `cargo run --locked -p guion-cli -- run docs/agents/examples/concurrent_task.gu`

```guion
fn square(value: Int) -> Int:
    return value * value

fn square_all(values: List[Int]) -> Result[List[Int], TaskError]:
    return parallel_map(values, square, 3)

fn main() -> Int:
    let result = square_all([1, 2, 3, 4])
    if is_ok(result):
        print(unwrap(result))
        return 0

    let problem = error(result)
    eprint(task_code(problem))
    eprint(task_message(problem))
    return 1
```

### Failure paths

Command: `See the four invocations listed with the example below.`

Run each mode independently:

```sh
cargo run --locked -p guion-cli -- run docs/agents/examples/failure_paths.gu missing-file
cargo run --locked -p guion-cli -- run docs/agents/examples/failure_paths.gu denied-http
cargo run --locked -p guion-cli -- run docs/agents/examples/failure_paths.gu sqlite-escape
cargo run --locked -p guion-cli -- run docs/agents/examples/failure_paths.gu worker-failure
```

```guion
import "std:sqlite"
import "std:types"

fn fail_on_two(value: Int) -> Int:
    assert(value != 2)
    return value

fn main() -> Int:
    let arguments = args()
    if len(arguments) != 1:
        eprint("usage: failure_paths.gu MODE")
        return 2

    if arguments[0] == "missing-file":
        match read_text("missing-agent-input.json"):
            Ok(_text):
                eprint("expected missing file")
                return 0
            Err(problem):
                print(file_error_code(problem))
                return 1

    if arguments[0] == "denied-http":
        let headers: Map[Text, Text] = {}
        match http_request_bytes("GET", "http://127.0.0.1:9/", headers, bytes_from_text(""), 1000):
            Ok(_response):
                eprint("expected denied network")
                return 0
            Err(problem):
                print(http_error_code(problem))
                return 1

    if arguments[0] == "sqlite-escape":
        match sqlite_open("../outside.sqlite3"):
            Ok(database):
                let closed = sqlite_close(database)
                if not is_ok(closed):
                    let problem: StdError = error(closed)
                    eprint(problem.code)
                    eprint(problem.message)
                eprint("expected rejected SQLite path")
                return 0
            Err(problem):
                print(problem.code)
                return 1

    if arguments[0] == "worker-failure":
        match parallel_map([1, 2, 3], fail_on_two, 2):
            Ok(_values):
                eprint("expected worker failure")
                return 0
            Err(problem):
                print(task_index(problem))
                print(task_code(problem))
                print(task_message(problem))
                return 1

    eprint("unknown failure mode")
    return 2
```

## Authoritative sources

- [Language contract](../../language/spec.md)
- [Builtin signature catalog](../../language/builtin-signatures.json)
- [Standard library](../../language/stdlib/)
- [Host API and effects](../../language/host-api.md)
- [Agent recipes](recipes.md)

<!-- Generated reference content digest: sha256:eb93184fe6938755032f1a9ec5a1ac8c7f8bda1af6b4de394977ab87c2ec5178. Validated by `cargo xtask agent-reference --check`. -->
