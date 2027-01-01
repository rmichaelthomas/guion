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

Statements: `let`, `var`, `set`, `return`, `if`/`else`, `while`, `for name in list`, exhaustive `match` statements for `Option`, `Result` and enums, and a call expression as a statement. It may end in `?`: `save(row)?` returns the failure from the function, or drops the `Ok` value, whatever its type, and goes on. A `match` on an enum may end with a `_` arm for the variants not named; with every variant named it is the warning `W_REDUNDANT_CATCH_ALL`. A function returning `Unit` may use `return` with no value; in any other function that is `E_TYPE_RETURN`. The built-in error values are read with fields, as a `StdError` record is: `FileError` and `JsonError` have `code`, `message` (`Text`), `line` and `column` (`Int`), `HttpError` has `code` and `message`, and `TaskError` has `code`, `message` and `index` (`Int`); each is the same as the accessor function of that name. A `match` arm may nest patterns inside `Some`, `Ok` and `Err` (no new artifact format: the compiler lowers them to single-level matches): `Ok(Some(x))`, `Ok(None)`, `Err(e)`, `Some(Red)` with an enum variant. A bare name inside a pattern binds the value (`_` binds nothing) unless it is a declared enum variant, which it then means (`Some(Red)` matches `Red`; before 0.8.0 it bound a local named `Red`). An enum variant pattern on a value of another type, such as `Err(Red)` where the `Err` holds `Text`, is `E_MATCH_TYPE`. Every value must match exactly one arm: a combination no arm covers is `E_MATCH_NONEXHAUSTIVE` (`E_MATCH_MISSING_VARIANT` for an enum) naming it, such as `Ok(None)`, and two arms that match the same value, including a name beside a variant at the same place, are `E_MATCH_DUPLICATE`. Enum variant values are scalars or lists, so they take names only. An arm may also be an `Int` (any base, `_` separators, `-` for a negative), `Text` or `Bool` literal, at the top or inside `Some`, `Ok` and `Err`, with `_` or a name as the catch-all: the compiler lowers the arms to an `if` / `else` chain of `==` (no new artifact format). `Int` and `Text` matches need the `_` arm (`E_MATCH_NONEXHAUSTIVE` names it); `Bool` with `true` and `false` is complete; a repeated literal or an arm after the catch-all is `E_MATCH_DUPLICATE`; a literal of the wrong type is `E_MATCH_TYPE`. `if` and `while` conditions must be `Bool`. `_` alone as the name of a `let`, `var` or `for`, or at a place in `let a, _ = pair`, throws the value away: it may be written any number of times in one function and cannot be read (`E_NAME_UNKNOWN`). A function or function literal may have several parameters named `_`; each takes its argument and binds nothing, so `_` cannot be read there. A single parameter named `_` is read as any other is. `()` is the value of type `Unit`: `return Ok(())`. `break` leaves the innermost enclosing `while` or `for` loop, and `continue` skips the rest of the loop body (in a `for`, it advances to the next item; in a `while`, it re-tests the condition). Each is a statement on its own line, valid only inside a loop body, including inside `if` and `match` arms nested in that loop; in a function with its own loops (such as a `parallel_map` worker) it binds to that function's loop. Outside any loop, `break` and `continue` are rejected with `E_NO_LOOP` ("`break` outside a loop" / "`continue` outside a loop"). `break` and `continue` are reserved words at the start of a statement. `pass` on a line of its own is a statement that does nothing, so a `match` arm (or any block) can be empty on purpose: `None:` then an indented `pass`. A block with no statement is `E_BLOCK_EMPTY`, and its message names `pass`. `pass` is recognised only as the whole line, so it stays usable as a name. Resource handles such as a `FileReader` are not tied to a loop: leaving a loop early does not close one, and the runtime closes any handle still open at the end of the invocation. A function body is indented under its declaration. `else` aligns with `if`.

Everyday forms: see `docs/reference.md`.

- Expressions: arbitrary-precision integer literals (decimal, or `0x`/`0X` hexadecimal, `0o`/`0O` octal and `0b`/`0B` binary, with `_` allowed between any two digits as in `1_000_000` and `0xFF_FF`; a misplaced `_`, a prefix with no digits or a digit outside the base is `E_NUMBER_LITERAL` at that character; a negative value is the unary `-`; `007` is 7), finite `Float64` literals with a decimal point or exponent (digits may be separated with `_` too), booleans (`true`, `false`), double-quoted UTF-8 text with `\u{H...}` Unicode scalar escapes (one to six hexadecimal digits; surrogate values and values above U+10FFFF are invalid), local/function names, calls, record construction/access, list literals, map literals with unique text keys, list/map/text/bytes indexing, parentheses, unary `-` and `not`, and binary `*`, `/`, `//`, `%`, `+`, `-`, comparisons `== != < <= > >=`, and short-circuit `and` / `or`. `Float64` is IEEE 754 binary64; its arithmetic and comparisons require two `Float64` values, reject non-finite literals/results, and never convert `Int` implicitly. `sqrt(Float64)` returns the non-negative square root; a negative input raises `R_MATH_DOMAIN`. Float division by zero raises `R_DIV_ZERO`. Integer `/` truncates toward zero; `//` rounds down; `%` follows the divisor's sign, so `a == (a // b) * b + (a % b)`. All three integer division operators raise `R_DIV_ZERO` on a zero divisor. Map literals infer one homogeneous value type; an empty map needs a `Map[Text, T]` annotation or other expected type, and keys must be text literals. Empty list literals likewise need an expected `List[T]` type. `list_push(List[T], T)` appends and `list_set(List[T], Int, T)` replaces an existing zero-based index; both return immutable copies, and the compiler may use copy-on-write for updates assigned back to the same mutable local while preserving aliases; out-of-range replacement raises `R_LIST_INDEX`. `Map[Text, T]` is immutable, `map_set` returns an updated copy, `map_has` tests membership, keys iterate and display in Unicode scalar lexicographic order, lookup of an absent key raises `R_MAP_KEY_MISSING`, and `len` supports lists, maps, Bytes (byte count), and Text (Unicode scalar count). Text indexing is zero-based by Unicode scalar and out-of-range access is a runtime error. `Bytes` indexing (artifact format 89) `data[i]` gives the byte at zero-based `i` as an `Int` from 0 to 255; an index outside `0` to `len(data) - 1` raises `R_INDEX_BOUNDS` and a negative one `R_INDEX_INVALID`. `text_slice(text, start, end)` returns a copied half-open range by Unicode scalar index, with a non-negative start, an exclusive end, and `0 <= start <= end <= len(text)`; an invalid range raises `R_INDEX_BOUNDS`. Types include `List[T]`, `Map[Text, T]`, `Option[T]`, and `Result[T, E]`; `Some(value)`, `None`, `Ok(value)` and `Err(error)` build a value wherever its type is known from where it goes: a return, an annotated `let`, a `set`, an argument, a record field, a list or map element, or another constructor (`return Ok(None)` in a function returning `Result[Option[T], E]`, `Some(Ok(x))`). `Some(x)` with nothing else to go on takes the type of `x`; where the type cannot be known (`let v = None`) or another type is expected, it is `E_OPTION_CONSTRUCTOR_CONTEXT` or `E_RESULT_CONSTRUCTOR_CONTEXT`, and the fix is to write the type: `let v: Option[Int] = None`. Precedence from low to high: `or`, `and`, comparisons, `+ -`, `* / // %`, unary, calls/indexing/field access/atoms. `+` accepts two Ints, two Float64 values, two Text values, or two lists of one type.

## Runtime rules

How the language behaves. The behaviour of each library module (its limits, error codes and formats) is under "Runtime rules" in the [language contract](../../language/spec.md), and `guion doc std:NAME` prints a module's functions and records.

- `Int` is arbitrary precision subject to the configured digit ceiling. Integer `/` truncates toward zero, `//` rounds down, and `%` follows the divisor sign so `a == (a // b) * b + (a % b)`; all report `R_DIV_ZERO` for a zero divisor. `Float64` stores finite IEEE 754 binary64 values. Operations that overflow to infinity or NaN fail with `R_FLOAT_NONFINITE`; division by either signed zero fails with `R_DIV_ZERO`; `sqrt` of a negative value fails with `R_MATH_DOMAIN`. Python interop transports Float64 through round-trippable decimal strings and rejects non-finite values. Lists are homogeneous, immutable value sequences; indexing is zero-based and out-of-range access is a runtime error. `list_push` and `list_set` return immutable lists, and `list_set` requires an existing index. When `set name = list_push(name, value)` or `set name = list_set(name, index, value)` updates a mutable local, the compiler may reuse uniquely owned storage and copies if any alias exists; this is unobservable and preserves immutable value behavior. Maps are immutable `Map[Text, T]` values with unique literal keys, homogeneous values, deterministic key iteration, immutable `map_set` updates, membership checks via `map_has`, and traced errors for missing keys. Map values may be passed between functions, serialized in versioned artifacts, and crossed through the Python bridge as string-keyed dictionaries when `T` is bridge-supported. Empty lists and maps use their expected type from annotations, function results or parameters, enclosing collections, and typed operations; uncontextualized empty literals produce a diagnostic. `Json` is a bounded JSON tree; object keys are text, duplicate keys are rejected, and object encoding sorts keys. JSON values require explicit accessors and do not silently coerce to source types. Records are immutable ordered named fields, constructed positionally (for example, `Point(3, 4)`) and accessed by field name (`point.x`). Construction requires every field with its exact declared type; record and field names are unique; equality is structural for the same record type. Unknown fields/types and malformed schemas are rejected. Records serialize in compiled artifacts, but are not supported through the Python bridge yet. First-class functions remain for subsequent implementation steps. `Option[T]` supports `Some(value)` and `None` inside functions declared to return `Option[T]`; `is_some(option)` tests presence and `unwrap(option)` returns the value or raises `R_OPTION_UNWRAP`. `Result[T, E]` is available for file operations, JSON parsing, and `parallel_map`; inspect results with `is_ok`, `unwrap`, and `error`. `Ok`, `Err`, postfix `?`, and exhaustive `match` statements are available for `Result[T, E]`.

- Integers compare by mathematical value. Text is Unicode scalar sequence data; `+` concatenates text. Equality requires equal runtime types. A literal that does not give its own type (`[]`, `{}`, `set_new()`, `None`, `Ok(x)`, `Err(x)`, alone or inside a list, map, tuple or `Some`) takes the type of the other side of `==` or `!=`, on either side: `words(text) == []`. `< <= > >=` order two `Int`, two `Float64`, two `Text` or two `Bool` values (artifact format 108); `false` is less than `true`, so `false < true` is `true`, and a mixed pair such as `true < 1` is `E_TYPE_OPERATOR`.

- Locals are frame-owned values. `let` cannot be assigned; `var` can. Each invocation owns its locals. Calls have a bounded stack depth, instructions consume a configurable budget, and output is captured per instance. A shared cumulative estimated guest-data allocation budget covers input values, collection and record construction, text/byte/JSON values, host results, and output rendering across nested calls and parallel workers; exhaustion reports `R_ALLOCATION_LIMIT`. The default is 256 MiB. Under the `guion` command line the limit bounds memory the program holds rather than memory ever allocated, and there is no instruction limit unless `[runtime] instruction_limit` sets one (see `host-api.md`). Interpreter/JIT frames, operand stacks, and scalar arithmetic temporaries are excluded so changing execution backend does not change this limit. Integer growth is bounded separately by `max_integer_digits`. This is language-level estimate accounting, not an exact process-memory ceiling; limits for output, file bytes, text size, collection size, integer digits, and source/artifact size are separate.

- `print(value)` writes its display form plus one newline to the instance output buffer; under plain `guion run` (and `HostPolicy::with_streaming_output(true)`) it is instead written to stdout and flushed at once (native code batches its prints in 2 ms steps, at loop back-edges once a held line is 2 ms old and at function end; a fallback to the VM never repeats a line), still counted against `output_limit_bytes`, and a closed pipe is `R_OUTPUT_CLOSED`. `guion run --json` keeps buffering. `args()` returns all CLI arguments as `List[Text]`; `args_from(start)` returns the suffix beginning at a zero-based index and reports `R_ARGUMENT_INDEX` for a negative or past-end index. `env(name) -> Option[Text]` reads one environment variable only when its exact name is granted in `[environment].variables` in `guion.toml` (or by an embedding `HostPolicy`); an ungranted name raises `R_ENV_DENIED`, and an unset granted name returns `None`. `read_text(path) -> Result[Text, FileError]`, `write_text(path, content) -> Result[Unit, FileError]`, `read_bytes(path) -> Result[Bytes, FileError]`, and `write_bytes(path, content) -> Result[Unit, FileError]` are host operations; runtime embedders grant a project root and read/write rights in `HostPolicy`. The CLI grants the source or artifact directory; `guion run --file-root DIRECTORY` adds a further root. Reads search roots in grant order; writes use the last granted root. Relative paths only are accepted, parent traversal is rejected, and canonicalized symlink targets must remain under one granted root. Access/path/filesystem failures return `FileError`; configured size-limit failures remain runtime errors. This is a path policy, not an OS security sandbox. Bytes preserve arbitrary byte sequences and are limited by `max_file_bytes`.

- The list toolkit (artifact format 92): `list_slice(xs, start, end)` (as `text_slice`), `list_concat(a, b)`, `a + b`, `list_reverse`, `list_contains`, `list_index_of` (`Option[Int]`) and `list_count` (the equality of `==`; `E_FN_COMPARE` for function values), `list_range(start, end)` and `list_range_step(start, end, step)` (the numbers `for i in range(...)` visits; step 0 is `R_RANGE_STEP`), `list_sum` (`Int` exact, `Float64` left to right), `list_min` and `list_max` (`Option`; first of equal `Float64` wins), `list_argsort` (`sort`'s order, as indices) and `list_take` (a gather; `R_LIST_INDEX`). Results are new lists. Details: `docs/reference.md`.

- Collections (artifact format 117): `list_insert`, `list_remove`, `map_remove`, `map_keys`, `map_values`; `set` on indexes and paths (`set xs[i] = v` needs the index, `set m[k] = v` inserts or replaces, an index is evaluated once); slices `xs[a:b]` of `List`, `Text` and `Bytes` with the bounds of `list_slice`; `in` and `not in` at the precedence of the comparisons; `Set[Int]` and `Set[Text]` in ascending key order; tuples of two or more values, `let a, b = t`, `for a, b in ...`, `for k, v in m`, `for i, x in enumerate(xs)` and tuple patterns in `match`. Details: `docs/reference.md`.

- `parallel_map(items, worker, limit)` calls a unary function value on immutable list items in worker-local VM instances and returns `Result[List[U], TaskError]`. `is_ok(result)` tests the variant; `unwrap(result)` returns the list from `Ok`; `error(result)` returns the `TaskError` from `Err`. `task_index`, `task_code`, and `task_message` read its failed input index and failure details. Workers preserve result order and merge completed output by input index. The allocation and instruction limits count the items in index order, as if they had run one after the other: each item is charged against what the items before it left of the call's allowance (at most three quarters of what was left when the call began, so the caller keeps a quarter to handle the result), the first item that does not fit, or that fails on its own, is the failure, with the numbers a sequential run would report, and items after it are discarded and not counted. The outcome, the output, the error and the charges are therefore the same on every run, with any worker count, in machine code and on the interpreter. An item whose function can reach something outside the program (a file written, a request or message sent, a command started, input read, a database or log written, a task started) is never run twice, so it is not given less than the call may use while it runs; when it is done, it is charged against what the items before it left, and if it used more than that it fails at item level with the same code (`R_ALLOCATION_LIMIT` or `R_STEP_LIMIT`), a message that names the item and what was left for it, and a trace that holds the item function's entry, the same for every worker count. An item that cannot reach such an operation fails exactly where a sequential run would stop it. Items after the failing one may already have done their outside effects when the failure is known; those are not undone, and no item's effect happens twice. While items run they may hold more memory at once than the limit allows (up to the worker count less one times the call's allowance); the limit bounds what the items are charged for, in order, not memory in use during the call. Deadlines of `try_parallel_map` depend on the clock, and a limit that bounds live memory (the `guion` command line's memory limit) on how much memory the process holds, so those stay scheduling-dependent. An instruction-limit failure inside a worker is a `TaskError`; host setup errors still fail the invocation.

- Numeric conversion and math (artifact format 52): `int_to_float(Int) -> Float64`, `float_to_int(Float64) -> Int` (truncates toward zero), `int_to_text(Int) -> Text`, and `float_to_text(Float64) -> Text` (the same shortest round-trip text `print` shows). `std:math` provides `math_sin`, `math_cos`, `math_tan`, `math_asin`, `math_acos`, `math_atan`, `math_atan2`, `math_sinh`, `math_cosh`, `math_tanh`, `math_exp`, `math_ln`, `math_log10`, `math_log2`, `math_log`, `math_pow`, `math_hypot`, `math_abs`, `math_floor`, `math_ceil`, `math_round` (half away from zero), `math_floor_int`, `math_ceil_int`, `math_round_int`, `math_radians`, `math_degrees`, and the constants `math_pi()`, `math_tau()`, `math_e()`. A domain error raises `R_MATH_DOMAIN`, zero to a negative power raises `R_DIV_ZERO`, and a non-finite result raises `R_FLOAT_NONFINITE`. Results use the platform's IEEE 754 libm, so they can differ in the last digit between targets. `std:random` is a deterministic SplitMix64 generator over immutable `Rng` values: `random_new(seed)`, `random_next_u64` (in `[0, 2^64)`), `random_next_i64` (the same 64 bits read as a signed integer), `random_next_float` (in `[0, 1)`), and `random_next_range(rng, low, high)` (uniform over `low <= value < high`, by rejection sampling; a range of more than 2^64 values raises `R_RANDOM_RANGE`); each returns the value together with the next `Rng`. The same seed gives the same sequence on every target. It reads no clock; seed it from `unix_time_ms()` when a changing sequence is wanted. From artifact format 61 the generator state in `Rng.state` is the 64-bit state read as a signed integer, and every function except `random_next_u64` runs on the machine-code path; the sequences are the same as in format 52.

- Bytes, encodings and URLs (artifact format 53): `bytes_to_ints(Bytes) -> List[Int]`, `bytes_slice(Bytes, start, end) -> Bytes` (raises `R_INDEX_BOUNDS` outside `0 <= start <= end <= len`), `text_from_bytes(Bytes) -> Option[Text]` (strict UTF-8) and `text_from_bytes_lossy(Bytes) -> Text`. `std:encoding` provides `base64_encode`/`base64_decode` and `base64url_encode`/`base64url_decode` (padded; decoding is strict about alphabet, length and padding and returns `E_BASE64_INVALID`), `hex_encode`/`hex_decode` (lowercase output; either case accepted; `E_HEX_INVALID`), and `encoding_utf8_encode`, `encoding_utf8_decode` (`E_UTF8_INVALID`) and `encoding_utf8_decode_lossy`. `std:url` provides `url_parse(Text) -> Result[Url, StdError]` (an RFC 3986 split into `scheme`, `userinfo`, `host`, `port` (`-1` when absent), `path`, `query` and `fragment`, with no normalization; bracketed IPv6 hosts; `E_URL_INVALID`), `url_to_text`, `url_encode_component` (everything except `A-Z a-z 0-9 - . _ ~` is percent-encoded as UTF-8), `url_decode_component`, `url_query_parse` (`+` decodes to a space) and `url_query_build`.

- Background work (artifact format 76): `together:` is a block statement; inside it `start(function, argument)` runs `function(argument)` on its own thread and returns a task, `wait(task)` and `wait_within(task, ms)` return `Result[T, TaskError]` (`R_DEADLINE` and the task is stopped when `ms` passes), and when the block ends every task not waited for is stopped. `start` outside a block is `E_START_OUTSIDE_TOGETHER`; `return`, `break`, `continue` and `?` cannot leave a block (`E_TOGETHER_EXIT`); a task or channel cannot be returned, printed or kept in a variable declared outside its block (`E_SCOPE_ESCAPE`). Tasks have exactly the parent's grants and share its budgets. Channels: `let c: Channel[Int] = channel(8)` inside a block, `send(c, value)` (waits while full; `Result[Unit, TaskError]`), `receive(c)` (`Option[T]`; `None` once closed and empty), `close(c)`; a started function can take a `Channel[T]` parameter; `first_ready(tasks)` and `first_value(channels)` (they need `import "std:process"`) return `Ready(index, value)`: the position of the first ready item and its result, taken in the same step. For a task the value is what `wait` gives; for a channel it is what `receive` gives (`None` once the channel is closed and empty). The `_within` forms return `Option[Ready[T]]`. Background commands (`std:process`): `start_process(command, arguments)` returns `Result[Process, StdError]` (the same grant as `process_run`), `process_line(p)` gives `Option[Text]` (the next line of its output), `process_write(p, text)` and `process_close_input(p)` feed its input, and `process_wait(p)` gives `Result[ProcessResult, StdError]`; each command runs in its own process group and is stopped with everything it started when its `together:` block ends, when the program ends, or when `guion` is interrupted; a `Process` cannot be returned from its block (`E_SCOPE_ESCAPE`). `try_parallel_map(list, f, Workers(at_once=50, each_ms=5000, all_ms=30000))` (`Workers` from `std:process`) runs `f` over a list with per-item results and deadlines (`R_DEADLINE`). The `parallel_map` worker limit defaults to 64 and `[runtime] max_parallelism` raises it to 1024.

- General sorting (artifact format 65): `sort(values: List[T]) -> List[T]` for `T` in `Text`, `Int` or `Float64` and `sort_by(values: List[T], key: fn(T) -> K) -> List[T]` for `K` in `Text`, `Int` or `Float64` return a new list in ascending order and leave the input unchanged. Both are stable. `Text` compares by Unicode scalar value, the order in which `Map` keys iterate, so lists and maps agree for every scalar including those above U+FFFF. `Int` compares numerically. `Float64` uses a total order: `-0.0` sorts before `0.0` and a NaN, which the language never produces, would sort last. `sort_by` evaluates the key once per item, in input order, and orders by the saved keys. The key is a function value (see below). When it is the name of a function declared in the program it must be pure (`E_SORT_EFFECT`). Either way it takes one parameter of the list's item type and returns `Text`, `Int` or `Float64`; any other key type, such as `Bool` or `Unit`, and a `sort` of a list of any other item type, is `E_SORT_KEY`. A named function with two parameters passed to `sort_by` is the format-36 comparator `(T, T) -> Int`, unchanged. Each native comparison costs one instruction of the guest budget, as in `sort_by_int_key`. `sort_by_int_key` and `merge_sorted_by_int_key` keep their format-41 operations.

- Function values (artifact format 66): a function type is written `fn(Int) -> Int`, `fn(Text, Int) -> Result[Text, StdError]` or `fn() -> Unit`, and is valid anywhere a type is: a parameter, a `let` annotation, a record field, the item of a list or map, an `Option` or `Result` payload, a result type. A bare name in value position that is not a local denotes the function of that name (own module or imported), so `let f = double` has type `fn(Int) -> Int`; a local or parameter of the same name wins. A function value is called by name, `f(x)`; the arity and the argument types are checked against the type at check time (`E_CALL_ARITY`, `E_TYPE_ARGUMENT`). A function value is a named top-level function or a closure (format 74). `==` and `!=` on a function value, or on a list, record, map, option or result that holds one, is `E_FN_COMPARE`. A function value is an index into its artifact's function table, so a call through one uses the ordinary call frame and the call-depth and instruction limits apply (recursion through a value stops at the call-depth limit); an index that names no function of the running artifact is the runtime error `R_FN_INVALID`.

- Maps keyed by `Int` (artifact format 75): `Map[Int, T]` is a type distinct from `Map[Text, T]`, written `let m: Map[Int, Text] = {}` or as a literal with `Int` keys. `map_get`, `map_has`, `map_set`, `m[k]` and `len` take an `Int` key, and `for k in m` yields `Int` keys in ascending numeric order. It is stored under each key's decimal text, is not a `Map[Text, T]`, and `map_record_get`, `map_record_set` and the host and JSON boundaries refuse it. Any other key type is `E_TYPE_MAP_KEY`.

- Generic records (no format change): `record Pair[A, B]:` declares a record with type parameters, written `Pair[Int, Text]`. A constructor call infers the arguments from its fields, `Pair(1, "one")`, or you write them, `Box[Int](...)`; wrong or missing arguments are `E_GENERIC_ARITY`, and an argument the fields do not fix is `E_GENERIC_INFER`. Each set of arguments compiles to an ordinary record named `Pair<Int, Text>`, so generic functions may take and return them and nothing changes at run time.

- Named record arguments (no format change): a record constructor takes its fields by position, by name, or both: `Box(1, 2)`, `Box(height=2, width=1)`, `Box(1, height=2)`. Positional arguments come first and fill the first fields; the rest are `field=value` in any order. An unknown field, a field given twice or too many positional arguments is `E_CALL_KEYWORD` or `E_CALL_ARITY`, and a missing field is `E_CALL_ARITY` that names it. Values are evaluated in field order, not in the order written.

- Effects of function values: effects attach where a function value is formed. Writing `let f = writer_fn`, or passing `writer_fn` by name, adds the effects of `writer_fn` to the function that contains that expression, so `guion doc --json` and `guion inspect` report them for that function and for everything that calls it, and the effects stay visible across packages. Calling through a value adds nothing further, so a function that only receives a function-typed parameter and calls it reports no effects of its own. For example, `fn former() -> Int` containing `let f = writer_fn` reports `output.write` when `writer_fn` prints, although `former` never calls `f`; `fn caller(f: fn(Int) -> Int) -> Int` containing `return f(1)` reports none, and the function that passes `writer_fn` to `caller` reports `output.write`. A sort key that is a named function is still checked to be pure at the call site (`E_SORT_EFFECT`); a function-typed variable passed as a key is accepted and its effects belong to the place the value was formed.

- Serialization boundaries: a type holds a function if it is a function type or a record, list, map, option or result that holds one. Such a type is rejected at check time with `E_FN_NOT_SERIALIZABLE`, naming the boundary, when it reaches a builtin or standard-library function that converts or transports typed values: JSON, CSV and TOML conversion, SQLite parameters and results, process arguments and the environment, HTTP requests and responses, file reads and writes, and `print` and `eprint`. A function value never becomes an artifact constant. `parallel_map` is deliberately not a boundary: workers run the same artifact and function table, so an index means the same function in every worker, and the VM checks the index in the worker (`R_FN_INVALID`). An index cannot be written in source, so a program cannot forge one.

- Higher-order builtins (artifact format 66): `map_list(values: List[T], f: fn(T) -> U) -> List[U]`, `filter_list(values: List[T], f: fn(T) -> Bool) -> List[T]`, `fold_list(values: List[T], initial: A, f: fn(A, T) -> A) -> A`, `any_list(values: List[T], f: fn(T) -> Bool) -> Bool` and `all_list(values: List[T], f: fn(T) -> Bool) -> Bool` call the function once per item in order (`any_list` and `all_list` stop at the first deciding answer). A `Result` returned from the function is an ordinary value, so `map_list(xs, parse)` with `parse: fn(Int) -> Result[Int, Text]` gives a `List[Result[Int, Text]]`; a runtime error inside the function carries the callee's span first, then the builtin's call site. Each call is charged as a normal call. `sort_by`, `sort_by_int_key`, `merge_sorted_by_int_key` and `parallel_map` also take function values. A function of the wrong shape is `E_TYPE_ARGUMENT`.

- Bit operations and visible errors (artifact format 83; any width and eight more functions from format 111): `int_and`, `int_or`, `int_xor`, `int_shift_left` and `int_shift_right`, each `(Int, Int) -> Int`, take any `Int` with Python's meaning (an infinite two's-complement bit string: `-1 & x == x`, a right shift floors, a left shift does not wrap) and ride on the `Codec` instruction, codes 15 to 19; they run in the browser VM too. A shift count is 0 to 65536, else `R_SHIFT_RANGE`; a result past the integer digit limit is `R_INTEGER_LIMIT`. Format 111 adds `int_not(v)`, `int_bit_length(v)`, `int_bit_count(v)` (popcount of the magnitude), `int_to_unsigned(v, bits)` (`v` mod 2^bits), `int_to_signed(v, bits)`, `int_shift_right_logical(v, count, bits)`, `int_rotate_left(v, count, bits)` and `int_rotate_right(v, count, bits)` (codes 25 to 32), with a width `bits` of 1 to 65536 (else `R_SHIFT_RANGE`). An artifact below format 83 that uses the first five, or below 111 that uses the new ones, is `E_ARTIFACT_VERSION`. `StdError` (declared in `std:http_types`, no format change) is visible wherever a standard-library module returns it: each such module has `pub import "std:http_types"`, as `std:http` always did, so `import "std:crypto"` is enough to write `StdError` in a signature (`import "std:types"` still works, and importing it through two routes is not a clash). `std:types` still holds `std_error(code, message)`.

- Showing values (artifact format 117): `print` and `eprint` show an enum value as written (`Circle(3)`, `Dot`) at any depth. `to_text(value)` gives that text. An f-text hole takes any printable value and an optional format, `{value:[[fill]align][sign][0][width][,][.Nf][type]}`, with a bad one `E_FSTRING_FORMAT`. A hole holds any one expression, text literals and f-text included, written as anywhere else: `f"{m["k"]}"`, `f"{text_trim("a b")}"`, `f"{ {"a": 1}["a"]}"` (the space keeps a map or set literal apart from `{{`, a literal brace). The `}` that ends a hole is the first one outside its brackets, braces and text literals; a `:` there begins the format, which runs to the next `}`. A `\` outside a text literal of the hole has no use (`f"{\"a\"}"` is `E_FSTRING_HOLE`), a `{` with no `}` and a text literal left open inside a hole are `E_FSTRING_HOLE`, and f-texts stand at most 32 deep. `format_float`, `text_repeat`, `text_pad_left` and `text_pad_right` are built in; a function of the program with one of these names or `to_text` replaces it. A failed `assert(a == b)`, or of another comparison, evaluates each side once and reports both; `assert(condition, message)` evaluates the `Text` message only on failure.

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
json_len(Json) -> Int
json_null() -> Json
json_object() -> Json
json_parse(Text) -> Result[Json, JsonError]
json_project_columns(Text, List[Text], List[Text]) -> Result[Json, JsonError]
json_push(Json, Json) -> Json
json_set(Json, Text, Json) -> Json
json_stringify(Json) -> Text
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
text_pad_left(Text, Int) -> Text
text_pad_right(Text, Int) -> Text
text_parse_float(Text) -> Result[Float64, FileError]
text_parse_int(Text) -> Result[Int, FileError]
text_repeat(Text, Int) -> Text
text_slice(Text, Int, Int) -> Text
time_format_utc(Record[Instant]) -> Text
time_format_utc_date(Record[Instant]) -> Text
time_parse_date(Text) -> Result[Record[Date], FileError]
time_parse_timestamp(Text) -> Result[Record[Instant], FileError]
time_resolve_local(Record[LocalDateTime], Text) -> Result[Record[TemporalResolution], Record[TimeError]]
time_today_local() -> Record[Date]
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

Each `# std:NAME` line is followed by what `import "std:NAME"` gives.

```text
# std:bytes
bytes_starts_with(value: Bytes, prefix: Bytes) -> Bool
bytes_ends_with(value: Bytes, suffix: Bytes) -> Bool
bytes_contains(value: Bytes, needle: Bytes) -> Bool
bytes_index_of(value: Bytes, needle: Bytes) -> Option[Int]
bytes_split(value: Bytes, delimiter: Bytes) -> List[Bytes]
bytes_replace(value: Bytes, needle: Bytes, replacement: Bytes) -> Bytes
# std:calendar
calendar_parse(source: Text) -> Result[List[CalendarEvent], StdError]
calendar_parse_full(source: Text, floating_zone: Text = "") -> Result[CalendarFull, StdError]
calendar_new(events: List[CalendarFullEvent], name: Text = "") -> CalendarFull
calendar_todo(uid: Text, summary: Text, due: CalendarTime) -> CalendarTodo
calendar_journal(uid: Text, summary: Text, start: CalendarTime) -> CalendarJournal
calendar_on(day: Date) -> CalendarTime
calendar_at(local: LocalDateTime, zone: Text) -> Result[CalendarTime, TimeError]
calendar_event(uid: Text, summary: Text, start: CalendarTime, end: CalendarTime) -> CalendarFullEvent
calendar_write(calendar: CalendarFull, stamp: Instant, method: Text = "", product: Text = "-//Guion//std:calendar//EN") -> Result[Text, StdError]
# std:cli
parse_cli(arguments: List[Text], options: List[CliOption]) -> Result[CliArgs, FileError]
# std:cms
der_tlv(tag: Int, body: Bytes) -> Bytes
der_sequence(items: List[Bytes]) -> Bytes
der_oid(dotted: Text) -> Bytes
der_integer(value: Int) -> Bytes
der_octets(value: Bytes) -> Bytes
der_time(unix_ms: Int) -> Result[Bytes, StdError]
cms_key_identifier(public_key: Bytes) -> Bytes
cms_self_issued_certificate(seed: Bytes, common_name: Text, serial: Int, not_before_ms: Int, not_after_ms: Int) -> Result[Bytes, StdError]
cms_sign_detached(content: Bytes, seed: Bytes, signing_time_ms: Int, certificate: Option[Bytes]) -> Result[Bytes, StdError]
der_read(data: Bytes, at: Int, limit: Int) -> Result[DerNode, StdError]
der_children(data: Bytes, node: DerNode) -> Result[List[DerNode], StdError]
der_value(data: Bytes, node: DerNode) -> Bytes
der_whole(data: Bytes, node: DerNode) -> Bytes
der_oid_text(body: Bytes) -> Text
cms_read(der: Bytes) -> Result[CmsSigned, StdError]
cms_verify_detached(der: Bytes, content: Bytes, public_key: Bytes) -> Result[Bool, StdError]
cms_timestamp_digest(der: Bytes) -> Result[Bytes, StdError]
cms_add_timestamp(der: Bytes, token: Bytes) -> Result[Bytes, StdError]
# std:collections
list_get_text(values: List[Text], index: Int) -> Option[Text]
list_get_int(values: List[Int], index: Int) -> Option[Int]
map_get_text(values: Map[Text, Text], key: Text) -> Option[Text]
map_get_int(values: Map[Text, Int], key: Text) -> Option[Int]
# std:compress
gzip_compress(data: Bytes) -> Bytes
gzip_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
zlib_compress(data: Bytes) -> Bytes
zlib_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
gzip_compress_file(source: Text, destination: Text) -> Result[Int, StdError]
gzip_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
zstd_compress(data: Bytes) -> Bytes
zstd_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
snappy_compress(data: Bytes) -> Bytes
snappy_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
lz4_compress(data: Bytes) -> Bytes
lz4_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
lz4_frame_compress(data: Bytes) -> Bytes
lz4_frame_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
zstd_compress_level(data: Bytes, level: Int) -> Result[Bytes, StdError]
zstd_train_dictionary(samples: List[Bytes], size: Int) -> Result[Bytes, StdError]
zstd_compress_with_dictionary(data: Bytes, dictionary: Bytes, level: Int) -> Result[Bytes, StdError]
zstd_decompress_with_dictionary(data: Bytes, dictionary: Bytes, max_output: Int) -> Result[Bytes, StdError]
zstd_compress_parallel(data: Bytes, level: Int, workers: Int) -> Result[Bytes, StdError]
zstd_compress_long(data: Bytes, level: Int, window_log: Int) -> Result[Bytes, StdError]
zstd_decompress_window(data: Bytes, max_output: Int, max_window_log: Int) -> Result[Bytes, StdError]
zstd_compress_file(source: Text, destination: Text, level: Int) -> Result[Int, StdError]
zstd_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
brotli_compress(data: Bytes) -> Bytes
brotli_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
brotli_compress_level(data: Bytes, quality: Int, window_log: Int) -> Result[Bytes, StdError]
brotli_decompress_window(data: Bytes, max_output: Int, max_window_log: Int) -> Result[Bytes, StdError]
brotli_compress_file(source: Text, destination: Text, quality: Int) -> Result[Int, StdError]
brotli_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
bzip2_compress(data: Bytes) -> Bytes
bzip2_compress_level(data: Bytes, level: Int) -> Result[Bytes, StdError]
bzip2_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
bzip2_compress_file(source: Text, destination: Text, level: Int) -> Result[Int, StdError]
bzip2_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
xz_compress(data: Bytes) -> Bytes
xz_compress_preset(data: Bytes, preset: Int, extreme: Bool, check: Text) -> Result[Bytes, StdError]
xz_compress_filters(data: Bytes, filters: Text, check: Text) -> Result[Bytes, StdError]
xz_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
xz_decompress_memlimit(data: Bytes, max_output: Int, memlimit: Int) -> Result[Bytes, StdError]
lzma_alone_compress(data: Bytes, preset: Int, extreme: Bool) -> Result[Bytes, StdError]
lzma_alone_compress_filters(data: Bytes, filters: Text) -> Result[Bytes, StdError]
lzma_alone_decompress(data: Bytes, max_output: Int, memlimit: Int) -> Result[Bytes, StdError]
lzma_raw_compress(data: Bytes, filters: Text) -> Result[Bytes, StdError]
lzma_raw_decompress(data: Bytes, filters: Text, max_output: Int, memlimit: Int) -> Result[Bytes, StdError]
lzma_is_check_supported(check: Text) -> Bool
xz_compress_file(source: Text, destination: Text, preset: Int, extreme: Bool) -> Result[Int, StdError]
xz_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
lzma_alone_compress_file(source: Text, destination: Text, preset: Int, extreme: Bool) -> Result[Int, StdError]
lzma_alone_decompress_file(source: Text, destination: Text) -> Result[Int, StdError]
lzma_raw_compress_file(source: Text, destination: Text, filters: Text) -> Result[Int, StdError]
lzma_raw_decompress_file(source: Text, destination: Text, filters: Text) -> Result[Int, StdError]
gzip_compress_level(data: Bytes, level: Int) -> Result[Bytes, StdError]
zlib_compress_level(data: Bytes, level: Int) -> Result[Bytes, StdError]
deflate_compress(data: Bytes, level: Int) -> Result[Bytes, StdError]
deflate_decompress(data: Bytes, max_output: Int) -> Result[Bytes, StdError]
zlib_compress_with_dictionary(data: Bytes, dictionary: Bytes, level: Int) -> Result[Bytes, StdError]
zlib_decompress_with_dictionary(data: Bytes, dictionary: Bytes, max_output: Int) -> Result[Bytes, StdError]
deflate_compress_with_dictionary(data: Bytes, dictionary: Bytes, level: Int) -> Result[Bytes, StdError]
deflate_decompress_with_dictionary(data: Bytes, dictionary: Bytes, max_output: Int) -> Result[Bytes, StdError]
crc32(data: Bytes) -> Int
adler32(data: Bytes) -> Int
crc32_update(crc: Int, data: Bytes) -> Int
adler32_update(adler: Int, data: Bytes) -> Int
gzip_compress_file_level(source: Text, destination: Text, level: Int) -> Result[Int, StdError]
# std:cookie
cookie_new(name: Text, value: Text) -> Result[Cookie, HttpFailure]
cookie_http_only(c: Cookie, enabled: Bool) -> Cookie
cookie_secure(c: Cookie, enabled: Bool) -> Cookie
cookie_same_site(c: Cookie, mode: Text) -> Result[Cookie, HttpFailure]
cookie_path(c: Cookie, path: Text) -> Result[Cookie, HttpFailure]
cookie_domain(c: Cookie, domain: Text) -> Result[Cookie, HttpFailure]
cookie_max_age(c: Cookie, seconds: Int) -> Result[Cookie, HttpFailure]
cookie_expires(c: Cookie, instant: Instant) -> Result[Cookie, HttpFailure]
cookie_serialize(c: Cookie) -> Result[Text, HttpFailure]
response_add_cookie(response: Response, c: Cookie) -> Result[Response, HttpFailure]
cookie_parse(header: Text) -> Map[Text, Text]
cookie_parse_set(line: Text) -> Result[Cookie, HttpFailure]
# std:crypto
crypto_hmac_sha256(key: Bytes, body: Bytes) -> Bytes
crypto_verify_hmac_sha256(key: Bytes, body: Bytes, expected: Bytes) -> Bool
crypto_sha256(data: Bytes) -> Bytes
crypto_sha256_text(text: Text) -> Bytes
crypto_sha512(data: Bytes) -> Bytes
crypto_sha3_512(data: Bytes) -> Bytes
crypto_rsa_verify(modulus: Bytes, exponent: Bytes, message: Bytes, signature: Bytes, scheme: Text) -> Result[Bool, StdError]
crypto_ecdsa_p256_verify(public_key: Bytes, message: Bytes, signature: Bytes) -> Result[Bool, StdError]
crypto_bls12381_verify_g1(public_key: Bytes, message: Bytes, signature: Bytes, dst: Bytes) -> Result[Bool, StdError]
crypto_tlock_encrypt(round: Int, chain_hash: Bytes, public_key: Bytes, plaintext: Bytes) -> Result[Text, StdError]
crypto_tlock_decrypt(armored: Text, round_signature: Bytes) -> Result[Bytes, StdError]
crypto_tlock_round(armored: Text) -> Result[Int, StdError]
crypto_tlock_chain_hash(armored: Text) -> Result[Bytes, StdError]
crypto_seal(key: Bytes, plaintext: Bytes, aad: Bytes) -> Result[Bytes, StdError]
crypto_seal_with_nonce(key: Bytes, nonce: Bytes, plaintext: Bytes, aad: Bytes) -> Result[Bytes, StdError]
crypto_open(key: Bytes, sealed: Bytes, aad: Bytes) -> Result[Bytes, StdError]
crypto_x509_verify_issued_by(certificate_der: Bytes, issuer_der: Bytes) -> Result[Bool, StdError]
crypto_x509_dns_names(der: Bytes) -> Result[List[Text], StdError]
crypto_x509_validity(der: Bytes) -> Result[List[Int], StdError]
crypto_ed25519_public_key(seed: Bytes) -> Result[Bytes, StdError]
crypto_ed25519_sign(seed: Bytes, message: Bytes) -> Result[Bytes, StdError]
crypto_ed25519_verify(public_key: Bytes, message: Bytes, signature: Bytes) -> Result[Bool, StdError]
crypto_x25519_public_key(seed: Bytes) -> Result[Bytes, StdError]
crypto_x25519(seed: Bytes, public_key: Bytes) -> Result[Bytes, StdError]
crypto_hkdf_sha256(ikm: Bytes, salt: Bytes, info: Bytes, length: Int) -> Result[Bytes, StdError]
crypto_argon2id(passphrase: Bytes, salt: Bytes, memory_kib: Int, passes: Int, lanes: Int, length: Int) -> Result[Bytes, StdError]
crypto_tsa_request(digest: Bytes, nonce: Bytes) -> Result[Bytes, StdError]
crypto_tsa_response_token(response: Bytes) -> Result[Bytes, StdError]
crypto_tsa_certificates(token: Bytes) -> Result[List[Bytes], StdError]
crypto_tsa_verify(token: Bytes, digest: Bytes, tsa_cert: Bytes, issuer_cert: Bytes) -> Result[Option[TsaToken], StdError]
crypto_x509_rsa_public_key(der: Bytes) -> Result[List[Bytes], StdError]
crypto_pem_decode(text: Text) -> Result[Bytes, StdError]
crypto_sha256_file(path: Text) -> Result[Bytes, StdError]
crypto_random_max_bytes() -> Int
crypto_random_bytes(count: Int) -> Result[Bytes, StdError]
crypto_random_hex(count: Int) -> Result[Text, StdError]
crypto_random_base64url(count: Int) -> Result[Text, StdError]
crypto_sha1(data: Bytes) -> Bytes
bytes_xor_key(data: Bytes, key: Bytes) -> Bytes
crypto_pbkdf2_sha256(password: Bytes, salt: Bytes, iterations: Int, length: Int) -> Result[Bytes, StdError]
crypto_md5(data: Bytes) -> Bytes
crypto_sha384(data: Bytes) -> Bytes
crypto_hmac_sha384(key: Bytes, body: Bytes) -> Bytes
crypto_hmac_sha512(key: Bytes, body: Bytes) -> Bytes
crypto_bytes_equal(left: Bytes, right: Bytes) -> Bool
crypto_rsa_sign(private_key: Bytes, message: Bytes, scheme: Text) -> Result[Bytes, StdError]
crypto_ecdsa_p256_sign(private_key: Bytes, message: Bytes) -> Result[Bytes, StdError]
crypto_rsa_public_key(private_key: Bytes) -> Result[List[Bytes], StdError]
crypto_ecdsa_p256_public_key(private_key: Bytes) -> Result[Bytes, StdError]
# std:csv
csv_open_reader(path: Text) -> Result[FileReader, FileError]
csv_next_row(reader: FileReader) -> Result[Option[CsvRow], FileError]
csv_encode_rows(rows: List[List[Text]]) -> Result[Text, FileError]
csv_list(items: List[Text]) -> Text
csv_read_columns_with(path: Text, options: Map[Text, Text]) -> Result[List[CsvColumn], FileError]
csv_read_columns_bytes(data: Bytes, options: Map[Text, Text]) -> Result[List[CsvColumn], FileError]
csv_open_columns(path: Text, options: Map[Text, Text]) -> Result[FileReader, FileError]
csv_next_columns(reader: FileReader, rows: Int) -> Result[Option[List[CsvColumn]], FileError]
# std:currency_data
currency_minor_units(code: Text) -> Option[Int]
# std:decimal
decimal_zero() -> Decimal
decimal_from_int(value: Int) -> Result[Decimal, StdError]
decimal_parse(text: Text) -> Result[Decimal, StdError]
decimal_to_text(value: Decimal) -> Text
decimal_add(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
decimal_sub(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
decimal_mul(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
decimal_div(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
decimal_div_floor(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
decimal_rem(a: Decimal, b: Decimal) -> Result[Decimal, StdError]
decimal_neg(a: Decimal) -> Decimal
decimal_abs(a: Decimal) -> Decimal
decimal_compare(a: Decimal, b: Decimal) -> Int
decimal_round(value: Decimal, places: Int, mode: Text) -> Result[Decimal, StdError]
decimal_to_text_places(value: Decimal, places: Int, mode: Text) -> Result[Text, StdError]
decimal_pow_int(base: Decimal, exponent: Int) -> Result[Decimal, StdError]
decimal_is_integer(value: Decimal) -> Bool
decimal_to_int(value: Decimal) -> Int
decimal_to_float(value: Decimal) -> Result[Float64, StdError]
decimal_from_float(value: Float64) -> Result[Decimal, StdError]
decimal_pi() -> Decimal
decimal_sqrt(x: Decimal) -> Result[Decimal, StdError]
decimal_exp(x: Decimal) -> Result[Decimal, StdError]
decimal_ln(x: Decimal) -> Result[Decimal, StdError]
decimal_log10(x: Decimal) -> Result[Decimal, StdError]
decimal_log(x: Decimal, base: Decimal) -> Result[Decimal, StdError]
decimal_pow(base: Decimal, exponent: Decimal) -> Result[Decimal, StdError]
decimal_sin(x: Decimal) -> Result[Decimal, StdError]
decimal_cos(x: Decimal) -> Result[Decimal, StdError]
decimal_tan(x: Decimal) -> Result[Decimal, StdError]
decimal_atan(x: Decimal) -> Result[Decimal, StdError]
decimal_atan2(y: Decimal, x: Decimal) -> Result[Decimal, StdError]
decimal_asin(x: Decimal) -> Result[Decimal, StdError]
decimal_acos(x: Decimal) -> Result[Decimal, StdError]
# std:diff
diff_work_limit() -> Int
diff_items(old: List[Text], new: List[Text]) -> Diff
diff_words(old: Text, new: Text) -> Diff
diff_blocks(old: List[Text], new: List[Text]) -> List[DiffBlock]
# std:document
document_limits_default() -> DocumentLimits
document_read_limited(data: Bytes, format: Text, changes: Bool, limits: DocumentLimits) -> Result[Document, StdError]
document_read(data: Bytes, format: Text = "", changes: Bool = false) -> Result[Document, StdError]
rtf_text(rtf: Bytes) -> RtfText
document_blocks_text(blocks: List[DocumentBlock]) -> Text
document_to_text(document: Document) -> Text
document_to_html(document: Document) -> Text
office_run(text: Text, format: Map[Text, Text] = {}) -> OfficeRun
office_block(kind: Text, runs: List[OfficeRun] = []) -> OfficeBlock
office_section() -> OfficeSection
office_text(blocks: List[OfficeBlock]) -> OfficeText
office_text_read_limited(data: Bytes, format: Text, limits: DocumentLimits) -> Result[OfficeText, StdError]
office_text_read(data: Bytes, format: Text = "") -> Result[OfficeText, StdError]
office_text_write(document: OfficeText, format: Text) -> Result[Bytes, StdError]
office_text_losses(document: OfficeText, format: Text) -> List[Text]
# std:encoding
base64_encode(data: Bytes) -> Text
base64_decode(text: Text) -> Result[Bytes, StdError]
base64url_encode(data: Bytes) -> Text
base64url_decode(text: Text) -> Result[Bytes, StdError]
base64url_encode_unpadded(data: Bytes) -> Text
base64url_decode_unpadded(text: Text) -> Result[Bytes, StdError]
hex_encode(data: Bytes) -> Text
hex_decode(text: Text) -> Result[Bytes, StdError]
encoding_utf8_decode(data: Bytes) -> Result[Text, StdError]
encoding_utf8_decode_lossy(data: Bytes) -> Text
encoding_utf8_encode(text: Text) -> Bytes
dagcbor_encode(value: Json) -> Result[Bytes, StdError]
dagcbor_decode(data: Bytes) -> Result[Json, StdError]
encoding_decode(data: Bytes, label: Text) -> Result[Text, StdError]
encoding_decode_strict(data: Bytes, label: Text) -> Result[Text, StdError]
encoding_name(label: Text) -> Result[Text, StdError]
quoted_printable_decode(text: Bytes) -> Bytes
quoted_printable_encode(data: Bytes) -> Bytes
base32_lower_encode(data: Bytes) -> Text
base32_lower_decode(text: Text) -> Result[Bytes, StdError]
varint_encode(value: Int) -> Bytes
varint_decode(data: Bytes, at: Int) -> Result[List[Int], StdError]
base58btc_encode(data: Bytes) -> Text
base58btc_decode(text: Text) -> Result[Bytes, StdError]
multibase_encode(base: Text, data: Bytes) -> Result[Text, StdError]
multibase_decode(text: Text) -> Result[Bytes, StdError]
did_key_from_ed25519(public_key: Bytes) -> Result[Text, StdError]
did_key_ed25519_public_key(did: Text) -> Result[Bytes, StdError]
cid_v1_bytes(codec: Int, multihash_code: Int, digest: Bytes) -> Bytes
cid_v1(codec: Int, multihash_code: Int, digest: Bytes) -> Text
cid_from_bytes(data: Bytes) -> Result[CidParts, StdError]
cid_parse(text: Text) -> Result[CidParts, StdError]
# std:font
font_read(data: Bytes) -> Result[Font, StdError]
font_has(font: Font, tag: Text) -> Bool
font_table(font: Font, tag: Text) -> Result[Bytes, StdError]
font_metrics(font: Font) -> Result[FontMetrics, StdError]
font_advance(font: Font, glyph: Int) -> Result[List[Int], StdError]
font_name(font: Font, name_id: Int) -> Result[Text, StdError]
font_cmap(font: Font) -> Result[Map[Text, Int], StdError]
font_axes(font: Font) -> Result[List[FontAxis], StdError]
font_glyph_class(font: Font, glyph: Int) -> Result[Int, StdError]
font_glyph(font: Font, glyph: Int) -> Result[FontGlyph, StdError]
font_normalize(font: Font, axes: Map[Text, Float64]) -> Result[List[Float64], StdError]
font_variable_advance(font: Font, glyph: Int, axes: Map[Text, Float64]) -> Result[Float64, StdError]
font_instance(font: Font, axes: Map[Text, Float64]) -> Result[Bytes, StdError]
font_subset(font: Font, glyphs: List[Int]) -> Result[FontSubset, StdError]
font_instance_subset(font: Font, axes: Map[Text, Float64], glyphs: List[Int]) -> Result[FontSubset, StdError]
font_cff_index(d: Bytes, at: Int) -> Result[List[Int], StdError]
font_cff_glyph_count(font: Font) -> Result[Int, StdError]
font_math(font: Font) -> Result[FontMath, StdError]
# std:formula
formula_compile(source: Text, version: Int) -> Result[Formula, FormulaError]
formula_asks(f: Formula) -> List[FAsk]
formula_several(f: Formula) -> Bool
formula_changes(f: Formula) -> Bool
formula_dynamic(f: Formula) -> Bool
formula_answer(f: Formula, given: FGiven) -> FAnswer
formula_read(text: Text) -> FValue
formula_refs(f: Formula) -> List[Text]
formula_ranges(f: Formula) -> List[FRange]
formula_source(f: Formula) -> Text
formula_eval(f: Formula, values: Map[Text, FValue], blocks: List[List[List[FValue]]], now_ms: Int, zone: Text) -> FValue
# std:formula2_file
formula_one_cell(source: Text, many: List[Text]) -> Result[Text, FormulaError]
formula_from_file(text: Text, format: Text) -> Result[SheetFormula, FormulaError]
formula_to_file(source: Text, names: Map[Text, Text], many: List[Text], format: Text) -> Result[FileFormula, FormulaError]
# std:formula2_format
formula_text(value: FValue, code: Text) -> FValue
# std:formula2_help
formula_functions() -> List[FormulaHelp]
# std:formula_sheet
formula_from_spreadsheet(text: Text, separator: Text, version: Int) -> Result[SheetFormula, FormulaError]
formula_rename_refs(source: Text, version: Int, keys: Map[Text, Text]) -> Result[Text, FormulaError]
formula_replace_refs(source: Text, keys: Map[Text, Text], texts: Map[Text, Text]) -> Result[Text, FormulaError]
formula_to_spreadsheet(source: Text, version: Int, names: Map[Text, Text], separator: Text) -> Result[Text, FormulaError]
# std:formula_types
fv_norm(d: Decimal) -> Decimal
fv_empty() -> FValue
fv_number(d: Decimal) -> FValue
fv_text(t: Text) -> FValue
fv_bool(b: Bool) -> FValue
fv_date(days: Int) -> FValue
fv_time(days: Decimal) -> FValue
fv_moment(days: Decimal) -> FValue
fv_place(sheet: Text, top: Int, left: Int, bottom: Int, right: Int) -> FValue
fv_money(amount: Decimal, code: Text) -> FValue
fv_error(code: Text) -> FValue
fv_equal(a: FValue, b: FValue) -> Bool
formula_error_name(code: Text) -> Text
formula_versions() -> List[Int]
# std:fs
fs_read_text(path: Text) -> Result[Text, StdError]
fs_open_lines(path: Text) -> Result[FileReader, FileError]
fs_next_line(reader: FileReader) -> Result[Option[SourceLine], FileError]
fs_close_reader(reader: FileReader) -> Result[Unit, FileError]
fs_open_writer(path: Text) -> Result[FileWriter, FileError]
fs_write(writer: FileWriter, text: Text) -> Result[Unit, FileError]
fs_write_bytes(writer: FileWriter, data: Bytes) -> Result[Unit, FileError]
fs_close_writer(writer: FileWriter) -> Result[Unit, FileError]
fs_exists(path: Text) -> Result[Bool, FileError]
fs_kind(path: Text) -> Result[Text, FileError]
fs_size(path: Text) -> Result[Int, FileError]
fs_read_range(path: Text, start: Int, length: Int) -> Result[Bytes, FileError]
fs_modified_ms(path: Text) -> Result[Int, FileError]
fs_list_dir(path: Text) -> Result[List[Text], FileError]
fs_make_dir(path: Text) -> Result[Unit, FileError]
fs_remove(path: Text) -> Result[Unit, FileError]
fs_remove_all(path: Text) -> Result[Unit, FileError]
fs_rename(from: Text, to: Text) -> Result[Unit, FileError]
fs_copy(from: Text, to: Text) -> Result[Int, FileError]
fs_set_mode(path: Text, mode: Int) -> Result[Unit, FileError]
fs_mode(path: Text) -> Result[Int, FileError]
fs_disk_usage(path: Text) -> Result[Int, FileError]
fs_free_space(path: Text) -> Result[Int, FileError]
fs_is_link(path: Text) -> Result[Bool, FileError]
fs_make_link(target: Text, link: Text) -> Result[Unit, FileError]
fs_temp_dir(prefix: Text) -> Result[Text, FileError]
fs_temp_file(prefix: Text) -> Result[Text, FileError]
# std:html
html_limits_default() -> HtmlLimits
html_parse(source: Bytes) -> Result[HtmlDocument, StdError]
html_parse_limits(source: Bytes, limits: HtmlLimits) -> Result[HtmlDocument, StdError]
html_parse_text(source: Text) -> Result[HtmlDocument, StdError]
html_parse_fragment(source: Text, context: Text = "body") -> Result[HtmlDocument, StdError]
html_document_node(document: HtmlDocument) -> HtmlNode
html_root(document: HtmlDocument) -> HtmlNode
html_kind(document: HtmlDocument, node: HtmlNode) -> Text
html_name(document: HtmlDocument, node: HtmlNode) -> Text
html_namespace(document: HtmlDocument, node: HtmlNode) -> Text
html_attributes(document: HtmlDocument, node: HtmlNode) -> List[HtmlAttribute]
html_attribute(document: HtmlDocument, node: HtmlNode, name: Text) -> Option[Text]
html_children(document: HtmlDocument, node: HtmlNode) -> List[HtmlNode]
html_child_elements(document: HtmlDocument, node: HtmlNode, name: Text = "") -> List[HtmlNode]
html_parent(document: HtmlDocument, node: HtmlNode) -> Option[HtmlNode]
html_text(document: HtmlDocument, node: HtmlNode) -> Text
html_elements_by_tag(document: HtmlDocument, node: HtmlNode, name: Text) -> List[HtmlNode]
html_element_by_id(document: HtmlDocument, id: Text) -> Option[HtmlNode]
html_elements_by_class(document: HtmlDocument, node: HtmlNode, class_name: Text) -> List[HtmlNode]
html_select(document: HtmlDocument, node: HtmlNode, selector: Text) -> Result[List[HtmlNode], StdError]
html_select_first(document: HtmlDocument, node: HtmlNode, selector: Text) -> Result[Option[HtmlNode], StdError]
html_matches(document: HtmlDocument, node: HtmlNode, selector: Text) -> Result[Bool, StdError]
html_set_attribute(document: HtmlDocument, node: HtmlNode, name: Text, value: Text) -> Result[HtmlDocument, StdError]
html_remove_attribute(document: HtmlDocument, node: HtmlNode, name: Text) -> HtmlDocument
html_append_element(document: HtmlDocument, parent: HtmlNode, name: Text) -> Result[HtmlEdit, StdError]
html_insert_element_before(document: HtmlDocument, sibling: HtmlNode, name: Text) -> Result[HtmlEdit, StdError]
html_append_text(document: HtmlDocument, parent: HtmlNode, value: Text) -> Result[HtmlEdit, StdError]
html_remove(document: HtmlDocument, node: HtmlNode) -> Result[HtmlDocument, StdError]
html_set_text(document: HtmlDocument, node: HtmlNode, value: Text) -> Result[HtmlDocument, StdError]
html_escape_text(value: Text) -> Text
html_escape_attribute(value: Text) -> Text
html_decode_entities(value: Text) -> Text
html_decode_attribute(value: Text) -> Text
html_encode_entities(value: Text) -> Text
html_render(document: HtmlDocument) -> Text
html_render_node(document: HtmlDocument, node: HtmlNode) -> Text
html_inner_html(document: HtmlDocument, node: HtmlNode) -> Text
html_text_options_default() -> HtmlTextOptions
html_to_text(source: Text) -> Result[Text, StdError]
html_to_text_with(source: Text, options: HtmlTextOptions) -> Result[Text, StdError]
html_inner_text(document: HtmlDocument, node: HtmlNode, options: HtmlTextOptions) -> Result[Text, StdError]
html_policy_default() -> HtmlPolicy
html_sanitize(source: Text) -> Result[HtmlSanitized, StdError]
html_sanitize_with(source: Text, policy: HtmlPolicy) -> Result[HtmlSanitized, StdError]
# std:http
http_response_json(response: HttpResponse) -> Result[Json, StdError]
http_request_stream(method: Text, url: Text, headers: Map[Text, Text], body: Bytes, timeout_ms: Int, extra_ca_pem: Text = "") -> Result[HttpStream, HttpError]
http_stream_read(stream: HttpStream, max_bytes: Int, idle_timeout_ms: Int) -> Result[Bytes, HttpError]
http_stream_line(stream: HttpStream, max_bytes: Int, idle_timeout_ms: Int) -> Result[Option[Text], HttpError]
http_stream_close(stream: HttpStream) -> Unit
# std:http_body
body_limits_default() -> BodyLimits
body_read_limit(limits: BodyLimits) -> Int
body_read_failure(problem: StdError, limits: BodyLimits) -> HttpFailure
form_parse(body: Bytes, limits: BodyLimits) -> Result[Map[Text, List[Text]], HttpFailure]
multipart_parse(request: Request, files_root: Text, limits: BodyLimits) -> Result[Multipart, HttpFailure]
# std:http_response
header_new(name: Text, value: Text) -> Result[Header, HttpFailure]
body_bytes(data: Bytes) -> Body
body_text(text: Text) -> Body
body_stream(stream: Stream) -> Body
stream_from_file(path: Text) -> Stream
stream_from_list(chunks: List[Bytes]) -> Stream
response_new(status: Int, body: Body) -> Response
response_text(status: Int, text: Text) -> Response
response_bytes(status: Int, data: Bytes) -> Response
response_add_header(response: Response, name: Text, value: Text) -> Result[Response, HttpFailure]
response_set_header(response: Response, name: Text, value: Text) -> Result[Response, HttpFailure]
response_header_values(response: Response, name: Text) -> List[Text]
response_header(response: Response, name: Text) -> Option[Text]
response_redirect(status: Int, location: Text) -> Result[Response, HttpFailure]
request_new(method: Text, path: Text) -> Request
request_header(request: Request, name: Text) -> Option[Text]
response_wire_memory(response: Response, keep_alive: Bool) -> Result[List[Bytes], HttpFailure]
response_wire(response: Response, keep_alive: Bool) -> Result[List[Bytes], HttpFailure]
response_file_plan(response: Response) -> Result[Option[FilePlan], HttpFailure]
response_file_head(response: Response, keep_alive: Bool) -> Result[Bytes, HttpFailure]
response_file_block_size(plan: FilePlan) -> Int
response_file_block(plan: FilePlan, offset: Int) -> Result[Bytes, HttpFailure]
response_file_end(plan: FilePlan) -> Bytes
response_serialize_for(response: Response, keep_alive: Bool) -> Result[Bytes, HttpFailure]
response_serialize(response: Response) -> Result[Bytes, HttpFailure]
# std:http_server
http_server_listen(host: Text, port: Int) -> Result[TcpListener, StdError]
http_server_accept(listener: TcpListener, timeout_ms: Int) -> Result[TcpConn, StdError]
http_server_peer(request: HttpServerRequest) -> Result[PeerAddress, StdError]
http_server_header(request: HttpServerRequest, name: Text) -> Option[Text]
http_server_send(conn: TcpConn, status: Int, content_type: Text, body: Bytes) -> Result[Int, StdError]
http_server_respond(request: HttpServerRequest, status: Int, content_type: Text, body: Bytes) -> Result[Int, StdError]
http_server_respond_text(request: HttpServerRequest, status: Int, text: Text) -> Result[Int, StdError]
http_server_reply(request: HttpServerRequest, status: Int, content_type: Text, body: Bytes) -> Result[Int, StdError]
http_server_reply_text(request: HttpServerRequest, status: Int, text: Text) -> Result[Int, StdError]
http_server_read_request_from(conn: TcpConn, pending: Bytes, timeout_ms: Int, max_body_bytes: Int) -> Result[HttpServerRequest, StdError]
http_server_read_request(conn: TcpConn, timeout_ms: Int, max_body_bytes: Int) -> Result[HttpServerRequest, StdError]
http_server_read_next(previous: HttpServerRequest, timeout_ms: Int, max_body_bytes: Int) -> Result[HttpServerRequest, StdError]
http_request_value(request: HttpServerRequest) -> Result[Request, HttpFailure]
http_server_send_response(request: HttpServerRequest, response: Response) -> Result[Unit, HttpFailure]
# std:http_static
static_content_type(path: Text) -> Text
static_http_date(unix_ms: Int) -> Text
static_serve(request: Request, root: Text) -> Result[Response, HttpFailure]
# std:hyphen
hyphen_new(lang: Text, patterns: Text, exceptions: Text, left: Int, right: Int) -> Result[Hyphenator, StdError]
hyphen_load(directory: Text, lang: Text) -> Result[Hyphenator, StdError]
hyphen_points(h: Hyphenator, word: Text) -> List[Int]
hyphen_word(h: Hyphenator, word: Text, mark: Text) -> Text
# std:image
image_probe(data: Bytes) -> Result[ImageInfo, StdError]
image_decode(data: Bytes, orient: Bool = false, max_pixels: Int = 0) -> Result[Image, StdError]
image_decode_frames(data: Bytes, max_pixels: Int = 0) -> Result[List[ImageFrame], StdError]
image_metadata(data: Bytes) -> Result[ImageMetadata, StdError]
image_encode_png(image: Image, level: Int = 6) -> Result[Bytes, StdError]
image_encode_jpeg(image: Image, quality: Int = 85, subsample: Bool = true) -> Result[Bytes, StdError]
image_encode_gif(frames: List[ImageFrame], loops: Int = 0) -> Result[Bytes, StdError]
image_encode_bmp(image: Image) -> Result[Bytes, StdError]
image_encode_webp(image: Image) -> Result[Bytes, StdError]
image_encode_tiff(pages: List[Image], compress: Bool = true) -> Result[Bytes, StdError]
image_convert(image: Image, layout: Text) -> Result[Image, StdError]
image_alpha(image: Image) -> Result[Image, StdError]
image_crop(image: Image, x: Int, y: Int, width: Int, height: Int) -> Result[Image, StdError]
image_resize(image: Image, width: Int, height: Int, filter: Text = "lanczos3") -> Result[Image, StdError]
image_rotate(image: Image, degrees: Int) -> Result[Image, StdError]
image_flip(image: Image, horizontal: Bool = true) -> Result[Image, StdError]
# std:imap
imap_limits_default() -> ImapLimits
imap_new(limits: ImapLimits) -> Imap
imap_secured(imap: Imap) -> Imap
imap_can(imap: Imap, capability: Text) -> Bool
imap_busy(imap: Imap) -> Bool
imap_usable(imap: Imap) -> Bool
imap_capability(imap: Imap) -> ImapStep
imap_noop(imap: Imap) -> ImapStep
imap_logout(imap: Imap) -> ImapStep
imap_id(imap: Imap, fields: List[Text]) -> ImapStep
imap_starttls(imap: Imap) -> ImapStep
imap_login(imap: Imap, user: Text, password: Text) -> ImapStep
imap_authenticate_plain(imap: Imap, user: Text, password: Text) -> ImapStep
imap_list(imap: Imap) -> ImapStep
imap_examine(imap: Imap, mailbox: Text) -> ImapStep
imap_select(imap: Imap, mailbox: Text) -> ImapStep
imap_create(imap: Imap, mailbox: Text) -> ImapStep
imap_move_uids(imap: Imap, uids: List[Int], mailbox: Text) -> ImapStep
imap_search_uids(imap: Imap, first: Int, last: Int) -> ImapStep
imap_search_since(imap: Imap, year: Int, month: Int, day: Int) -> ImapStep
imap_search_address(imap: Imap, address: Text) -> ImapStep
imap_search_message_id(imap: Imap, message_id: Text) -> ImapStep
imap_fetch_sizes(imap: Imap, uids: List[Int]) -> ImapStep
imap_fetch_headers(imap: Imap, uids: List[Int]) -> ImapStep
imap_fetch_messages(imap: Imap, uids: List[Int]) -> ImapStep
imap_idle(imap: Imap) -> ImapStep
imap_idle_done(imap: Imap) -> ImapStep
imap_append(imap: Imap, mailbox: Text, flags: List[Text], message: Bytes) -> ImapStep
imap_receive(imap: Imap, data: Bytes) -> ImapStep
imap_mailbox_shown(name: Text) -> Text
# std:io
stdin_read_line() -> Result[Option[Text], StdError]
stdin_read_all() -> Result[Bytes, StdError]
# std:json
json_get_safe(value: Json, key: Text) -> Result[Json, JsonError]
json_get_text_safe(value: Json, key: Text) -> Result[Text, JsonError]
json_get_int_safe(value: Json, key: Text) -> Result[Int, JsonError]
json_index_safe(value: Json, index: Int) -> Result[Json, JsonError]
json_text_safe(value: Json) -> Result[Text, JsonError]
json_stringify_pairs(values: Map[Text, List[Text]], key_field: Text, value_field: Text) -> Text
json_int_safe(value: Json) -> Result[Int, JsonError]
json_bool_safe(value: Json) -> Result[Bool, JsonError]
json_float_safe(value: Json) -> Result[Float64, JsonError]
json_int_list_safe(value: Json) -> Result[List[Int], JsonError]
json_keys(value: Json) -> Result[List[Text], JsonError]
json_keys_in_order(source: Text) -> Result[List[Text], JsonError]
json_stringify_pretty(value: Json, indent: Int) -> Text
json_stringify_ascii(value: Json) -> Text
json_stringify_with(value: Json, indent: Option[Int], ascii_only: Bool, sort_keys: Bool, item_separator: Text, key_separator: Text) -> Text
json_keys_ordered(value: Json) -> Result[List[Text], JsonError]
json_reformat(source: Text, indent: Option[Int], ascii_only: Bool, sort_keys: Bool, item_separator: Text, key_separator: Text) -> Result[Text, JsonError]
# std:jsonl
jsonl_open(path: Text) -> Result[FileReader, FileError]
jsonl_next(reader: FileReader) -> Result[Option[JsonlLine], FileError]
jsonl_close(reader: FileReader) -> Result[Unit, FileError]
# std:jwt
jwt_hmac_key(secret: Bytes) -> JwtKey
jwt_rsa_key(modulus: Bytes, exponent: Bytes) -> JwtKey
jwt_rsa_private_key(private_key: Bytes) -> JwtKey
jwt_es256_key(point: Bytes) -> JwtKey
jwt_es256_private_key(private_key: Bytes) -> JwtKey
jwt_ed25519_public_key(public_key: Bytes) -> JwtKey
jwt_ed25519_private_key(seed: Bytes) -> JwtKey
jwt_checks(now: Int, issuer: Text = "", audience: Text = "", leeway: Int = 0, require_expiry: Bool = true) -> JwtChecks
jwt_key_from_jwk(jwk: Json) -> Result[JwtKey, StdError]
jwt_sign(claims: Json, algorithm: Text, key: JwtKey, header: Map[Text, Text] = {}) -> Result[Text, StdError]
jwt_header(token: Text) -> Result[Json, StdError]
jwt_verify(token: Text, allowed: List[Text], key: JwtKey, checks: JwtChecks) -> Result[JwtToken, StdError]
# std:log
log_open(root: Text, level: Text) -> Result[Logger, StdError]
log_debug(logger: Logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
log_info(logger: Logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
log_warn(logger: Logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
log_error(logger: Logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
log_info_at(logger: Logger, instant: Instant, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
log_info_now(logger: Logger, msg: Text, fields: Map[Text, Json]) -> Result[Unit, StdError]
# std:math
math_pi() -> Float64
math_tau() -> Float64
math_e() -> Float64
math_sin(value: Float64) -> Float64
math_cos(value: Float64) -> Float64
math_tan(value: Float64) -> Float64
math_asin(value: Float64) -> Float64
math_acos(value: Float64) -> Float64
math_atan(value: Float64) -> Float64
math_atan2(y: Float64, x: Float64) -> Float64
math_sinh(value: Float64) -> Float64
math_cosh(value: Float64) -> Float64
math_tanh(value: Float64) -> Float64
math_exp(value: Float64) -> Float64
math_ln(value: Float64) -> Float64
math_log10(value: Float64) -> Float64
math_log2(value: Float64) -> Float64
math_log(value: Float64, base: Float64) -> Float64
math_pow(base: Float64, exponent: Float64) -> Float64
math_hypot(x: Float64, y: Float64) -> Float64
math_abs(value: Float64) -> Float64
math_floor(value: Float64) -> Float64
math_ceil(value: Float64) -> Float64
math_round(value: Float64) -> Float64
math_floor_int(value: Float64) -> Int
math_ceil_int(value: Float64) -> Int
math_round_int(value: Float64) -> Int
math_radians(degrees: Float64) -> Float64
math_degrees(radians: Float64) -> Float64
# std:mbox
mbox_limits_default() -> MboxLimits
mbox_open(path: Text, limits: MboxLimits) -> Result[MboxReader, StdError]
mbox_open_at(path: Text, limits: MboxLimits, at: Int) -> Result[MboxReader, StdError]
mbox_next(reader: MboxReader) -> Result[MboxStep, StdError]
# std:merge
hlc_zero(node: Text) -> Hlc
hlc_send(local: Hlc, now_ms: Int) -> Result[Hlc, StdError]
hlc_receive(local: Hlc, remote: Hlc, now_ms: Int, max_drift_ms: Int) -> Result[Hlc, StdError]
hlc_compare(a: Hlc, b: Hlc) -> Int
hlc_to_text(h: Hlc) -> Text
hlc_from_text(text: Text) -> Result[Hlc, StdError]
lww_merge(a: LwwValue, b: LwwValue) -> LwwValue
fugue_new() -> Fugue
fugue_apply_insert(seq: Fugue, op: FugueInsert) -> Result[Fugue, StdError]
fugue_apply_remove(seq: Fugue, op: FugueRemove) -> Result[Fugue, StdError]
fugue_insert_at(seq: Fugue, index: Int, id: ElementId, length: Int, content: Text) -> Result[FugueResult, StdError]
fugue_remove_at(seq: Fugue, index: Int, length: Int) -> Result[FugueResult, StdError]
fugue_length(seq: Fugue) -> Int
fugue_pending(seq: Fugue) -> Int
fugue_id_at(seq: Fugue, index: Int) -> Result[ElementId, StdError]
fugue_index_of(seq: Fugue, id: ElementId) -> Option[Int]
fugue_position_of(seq: Fugue, id: ElementId) -> Option[Int]
fugue_slices(seq: Fugue) -> List[FugueSlice]
fugue_encode(seq: Fugue) -> Result[Bytes, StdError]
fugue_decode(data: Bytes) -> Result[Fugue, StdError]
# std:mime
mime_limits_default() -> MimeLimits
mime_header(headers: List[MimeHeader], name: Text) -> Option[Text]
mime_header_all(headers: List[MimeHeader], name: Text) -> List[Text]
mime_parse(data: Bytes, limits: MimeLimits) -> Result[MimeMessage, StdError]
mime_message_id(message: MimeMessage) -> Text
mime_references(message: MimeMessage) -> List[Text]
mime_part_text(part: MimePart) -> Result[Text, StdError]
mime_body_plain(message: MimeMessage) -> Option[Text]
mime_body_html(message: MimeMessage) -> Option[Text]
mime_attachments(message: MimeMessage) -> List[MimePart]
mime_addresses(value: Text) -> Result[List[MimeAddress], StdError]
mime_date(value: Text) -> Result[Instant, StdError]
mime_new_message_id(domain: Text) -> Result[Text, StdError]
mime_build(draft: MimeDraft) -> Result[Bytes, StdError]
# std:net
tcp_connect(host: Text, port: Int, timeout_ms: Int) -> Result[TcpConn, StdError]
tcp_listen(host: Text, port: Int) -> Result[TcpListener, StdError]
tcp_listener_port(listener: TcpListener) -> Result[Int, StdError]
tcp_peer(conn: TcpConn) -> Result[PeerAddress, StdError]
tcp_accept(listener: TcpListener, timeout_ms: Int) -> Result[TcpConn, StdError]
tcp_send(conn: TcpConn, data: Bytes) -> Result[Int, StdError]
tcp_send_text(conn: TcpConn, text: Text) -> Result[Int, StdError]
tcp_recv(conn: TcpConn, max_bytes: Int, timeout_ms: Int) -> Result[Bytes, StdError]
tcp_close(conn: TcpConn) -> Result[Unit, StdError]
tcp_listener_close(listener: TcpListener) -> Result[Unit, StdError]
udp_bind(host: Text, port: Int) -> Result[UdpSock, StdError]
udp_port(socket: UdpSock) -> Result[Int, StdError]
udp_send_to(socket: UdpSock, host: Text, port: Int, data: Bytes) -> Result[Int, StdError]
udp_recv_from(socket: UdpSock, max_bytes: Int, timeout_ms: Int) -> Result[Datagram, StdError]
udp_close(socket: UdpSock) -> Result[Unit, StdError]
tls_connect(host: Text, port: Int, timeout_ms: Int, extra_ca_pem: Text) -> Result[TcpConn, StdError]
tls_accept(listener: TcpListener, timeout_ms: Int, certificate_chain_pem: Text, private_key_pem: Text) -> Result[TcpConn, StdError]
tls_connect_with_identity(host: Text, port: Int, timeout_ms: Int, extra_ca_pem: Text, certificate_chain_pem: Text, private_key_pem: Text) -> Result[TcpConn, StdError]
tls_accept_verified(listener: TcpListener, timeout_ms: Int, certificate_chain_pem: Text, private_key_pem: Text, client_ca_pem: Text) -> Result[TcpConn, StdError]
tls_upgrade(conn: TcpConn, server_name: Text, timeout_ms: Int, extra_ca_pem: Text, certificate_chain_pem: Text = "", private_key_pem: Text = "") -> Result[TcpConn, StdError]
tls_upgrade_unverified(conn: TcpConn, server_name: Text, timeout_ms: Int, certificate_chain_pem: Text = "", private_key_pem: Text = "") -> Result[TcpConn, StdError]
tls_server_end_point(conn: TcpConn) -> Result[Bytes, StdError]
# std:page
page_limits_default() -> PageLimits
page_read(document: HtmlDocument, address: Text) -> Result[Page, StdError]
page_read_bytes(source: Bytes, address: Text) -> Result[Page, StdError]
page_read_bytes_limits(source: Bytes, address: Text, limits: PageLimits) -> Result[Page, StdError]
page_read_limits(document: HtmlDocument, address: Text, limits: PageLimits) -> Result[Page, StdError]
# std:parquet
parquet_keys_none() -> ParquetKeys
parquet_keys(footer_key: Bytes) -> ParquetKeys
parquet_keys_with_column(keys: ParquetKeys, name: Text, key: Bytes) -> ParquetKeys
parquet_keys_with_column_metadata(keys: ParquetKeys, name: Text, key: Bytes, metadata: Bytes) -> ParquetKeys
parquet_keys_with_footer_metadata(keys: ParquetKeys, metadata: Bytes) -> ParquetKeys
parquet_keys_with_aad_prefix(keys: ParquetKeys, prefix: Bytes, store: Bool) -> ParquetKeys
parquet_keys_ctr(keys: ParquetKeys) -> ParquetKeys
parquet_keys_plaintext_footer(keys: ParquetKeys) -> ParquetKeys
parquet_schema(path: Text) -> Result[List[ParquetField], StdError]
parquet_schema_with(path: Text, keys: ParquetKeys) -> Result[List[ParquetField], StdError]
parquet_rows(path: Text) -> Result[Int, StdError]
parquet_rows_with(path: Text, keys: ParquetKeys) -> Result[Int, StdError]
parquet_int_column(name: Text, values: List[Int], valid: List[Bool] = []) -> ParquetColumn
parquet_float_column(name: Text, values: List[Float64], valid: List[Bool] = []) -> ParquetColumn
parquet_bool_column(name: Text, values: List[Bool], valid: List[Bool] = []) -> ParquetColumn
parquet_text_column(name: Text, values: List[Text], valid: List[Bool] = []) -> ParquetColumn
parquet_timestamp_column(name: Text, micros: List[Int], zone: Text = "", valid: List[Bool] = []) -> ParquetColumn
parquet_bytes_column(name: Text, values: List[Bytes], valid: List[Bool] = []) -> ParquetColumn
parquet_list_column(name: Text, offsets: List[Int], items: ParquetColumn, valid: List[Bool] = []) -> ParquetColumn
parquet_map_column(name: Text, offsets: List[Int], keys: ParquetColumn, values: ParquetColumn, valid: List[Bool] = []) -> ParquetColumn
parquet_struct_column(name: Text, fields: List[ParquetColumn], rows: Int, valid: List[Bool] = []) -> ParquetColumn
parquet_read_columns(path: Text, columns: List[Text]) -> Result[List[ParquetColumn], StdError]
parquet_read_columns_with(path: Text, columns: List[Text], keys: ParquetKeys) -> Result[List[ParquetColumn], StdError]
parquet_read_columns_bytes(data: Bytes, columns: List[Text]) -> Result[List[ParquetColumn], StdError]
parquet_read_columns_bytes_with(data: Bytes, columns: List[Text], keys: ParquetKeys) -> Result[List[ParquetColumn], StdError]
parquet_write_columns(path: Text, columns: List[ParquetColumn], codec: Text) -> Result[Int, StdError]
parquet_write_columns_with(path: Text, columns: List[ParquetColumn], codec: Text, keys: ParquetKeys) -> Result[Int, StdError]
parquet_row_groups(path: Text) -> Result[List[ParquetRowGroup], StdError]
parquet_row_groups_with(path: Text, keys: ParquetKeys) -> Result[List[ParquetRowGroup], StdError]
parquet_read_columns_groups(path: Text, columns: List[Text], groups: List[Int]) -> Result[List[ParquetColumn], StdError]
parquet_read_columns_groups_with(path: Text, columns: List[Text], groups: List[Int], keys: ParquetKeys) -> Result[List[ParquetColumn], StdError]
# std:path
path_is_absolute(path: Text) -> Bool
path_normalize(path: Text) -> Text
path_join(base: Text, child: Text) -> Text
path_basename(path: Text) -> Text
path_dirname(path: Text) -> Text
path_extension(path: Text) -> Text
path_stem(path: Text) -> Text
path_with_extension(path: Text, extension: Text) -> Text
path_components(path: Text) -> List[Text]
# std:pdf
pdf_num(value: Float64) -> Text
pdf_ref(number: Int) -> Text
pdf_name(value: Text) -> Text
pdf_hex(data: Bytes) -> Text
pdf_scalars(value: Text) -> List[Int]
pdf_utf16be(value: Text) -> Bytes
pdf_text_string(value: Text) -> Text
pdf_date(unix_ms: Int) -> Text
pdf_iso_date(unix_ms: Int) -> Text
pdf_new() -> PdfWriter
pdf_alloc(w: PdfWriter) -> PdfRef
pdf_set(w: PdfWriter, n: Int, body: Text) -> Result[PdfWriter, StdError]
pdf_set_stream(w: PdfWriter, n: Int, entries: Text, data: Bytes, compress: Bool) -> Result[PdfWriter, StdError]
pdf_set_raw_stream(w: PdfWriter, n: Int, entries: Text, encoded: Bytes) -> Result[PdfWriter, StdError]
pdf_set_signature(w: PdfWriter, n: Int, sub_filter: Text, capacity: Int, entries: Text) -> Result[PdfWriter, StdError]
pdf_reserve(w: PdfWriter, name: Text, marker: Text, capacity: Int) -> Result[PdfWriter, StdError]
pdf_finish(w: PdfWriter, root: Int, info: Int, id: Bytes) -> Result[PdfFile, StdError]
pdf_slot_fill(data: Bytes, slot: PdfRange, content: Bytes) -> Result[Bytes, StdError]
pdf_signed_bytes(data: Bytes, file: PdfFile) -> Result[Bytes, StdError]
pdf_sign_fill(data: Bytes, file: PdfFile, der: Bytes) -> Result[Bytes, StdError]
pdf_to_unicode_cmap(map: List[PdfGlyphText]) -> Text
pdf_add_font(w: PdfWriter, font: Bytes, name: Text, widths: Map[Text, Int], units: Int, ascent: Int, descent: Int, cap_height: Int, bbox: List[Int], to_unicode: List[PdfGlyphText]) -> Result[PdfRef, StdError]
pdf_add_jpeg(w: PdfWriter, data: Bytes) -> Result[PdfRef, StdError]
pdf_add_png(w: PdfWriter, data: Bytes) -> Result[PdfRef, StdError]
pdf_xmp(title: Text, author: Text, producer: Text, lang: Text, created_ms: Int, extra: Text) -> Text
pdf_add_metadata(w: PdfWriter, xmp: Text) -> Result[PdfRef, StdError]
pdf_add_embedded_file(w: PdfWriter, name: Text, media_type: Text, data: Bytes, relationship: Text, description: Text) -> Result[PdfRef, StdError]
pdf_structure_namespace() -> Text
pdf_add_structure(w: PdfWriter, elements: List[PdfElement], pages: List[Int], role_map: Text) -> Result[PdfStructure, StdError]
pdf_add_outline(w: PdfWriter, items: List[PdfOutlineItem]) -> Result[PdfRef, StdError]
pdf_revisions(data: Bytes) -> List[Int]
pdf_signatures(data: Bytes) -> Result[List[PdfSignature], StdError]
pdf_limits_default() -> PdfLimits
pdf_read_options_default() -> PdfReadOptions
pdf_read(data: Bytes, options: PdfReadOptions) -> Result[PdfContent, StdError]
pdf_info(data: Bytes, password: Text = "") -> Result[PdfContent, StdError]
pdf_page_texts(data: Bytes, password: Text = "") -> Result[List[Text], StdError]
pdf_page_text(data: Bytes, page: Int, password: Text = "") -> Result[Text, StdError]
pdf_page_runs(data: Bytes, page: Int, password: Text = "") -> Result[List[PdfRun], StdError]
# std:postgres
postgres_limits_default() -> PostgresLimits
postgres_options(host: Text, database: Text, user: Text, password: Text = "") -> PostgresOptions
postgres_options_from_url(url: Text) -> Result[PostgresOptions, PostgresError]
postgres_connect(options: PostgresOptions) -> Result[Postgres, PostgresError]
postgres_close(db: Postgres) -> Result[Unit, PostgresError]
postgres_cancel(db: Postgres) -> Result[Unit, PostgresError]
postgres_run(db: Postgres, sql: Text) -> Result[List[PostgresResult], PostgresError]
postgres_query(db: Postgres, sql: Text, values: List[SqlValue] = []) -> Result[PostgresResult, PostgresError]
postgres_execute(db: Postgres, sql: Text, values: List[SqlValue] = []) -> Result[Int, PostgresError]
postgres_prepare(db: Postgres, sql: Text) -> Result[PostgresStatement, PostgresError]
postgres_query_prepared(db: Postgres, statement: PostgresStatement, values: List[SqlValue] = []) -> Result[PostgresResult, PostgresError]
postgres_statement_close(db: Postgres, statement: PostgresStatement) -> Result[Unit, PostgresError]
postgres_rows_open(db: Postgres, sql: Text, values: List[SqlValue], batch: Int) -> Result[PostgresRows, PostgresError]
postgres_rows_next(rows: PostgresRows) -> Result[PostgresBatch, PostgresError]
postgres_rows_close(rows: PostgresRows) -> Result[Unit, PostgresError]
postgres_begin(db: Postgres, mode: Text = "") -> Result[PostgresResult, PostgresError]
postgres_commit(db: Postgres) -> Result[PostgresResult, PostgresError]
postgres_rollback(db: Postgres) -> Result[PostgresResult, PostgresError]
postgres_transaction[T](db: Postgres, work: fn(Postgres) -> Result[T, PostgresError], mode: Text = "") -> Result[T, PostgresError]
postgres_copy_in_start(db: Postgres, sql: Text) -> Result[Unit, PostgresError]
postgres_copy_in_send(db: Postgres, data: Bytes) -> Result[Unit, PostgresError]
postgres_copy_in_finish(db: Postgres) -> Result[Int, PostgresError]
postgres_copy_in_abort(db: Postgres) -> Result[Unit, PostgresError]
postgres_copy_in(db: Postgres, sql: Text, data: Bytes) -> Result[Int, PostgresError]
postgres_copy_out_start(db: Postgres, sql: Text) -> Result[Unit, PostgresError]
postgres_copy_out_next(db: Postgres) -> Result[Option[Bytes], PostgresError]
postgres_copy_out(db: Postgres, sql: Text) -> Result[Bytes, PostgresError]
postgres_copy_row(values: List[SqlValue]) -> Result[Bytes, PostgresError]
postgres_copy_fields(row: Bytes) -> Result[List[Option[Text]], PostgresError]
postgres_quote_name(name: Text) -> Result[Text, PostgresError]
postgres_listen(db: Postgres, channel: Text) -> Result[PostgresResult, PostgresError]
postgres_unlisten(db: Postgres, channel: Text) -> Result[PostgresResult, PostgresError]
postgres_notify(db: Postgres, channel: Text, payload: Text) -> Result[PostgresResult, PostgresError]
postgres_wait_notification(db: Postgres, timeout_ms: Int) -> Result[Option[PostgresNotification], PostgresError]
postgres_bool_value(value: Bool) -> SqlValue
postgres_decimal_value(value: Decimal) -> SqlValue
postgres_date_value(value: Date) -> SqlValue
postgres_timestamp_value(value: LocalDateTime) -> SqlValue
postgres_instant_value(value: Instant) -> SqlValue
postgres_json_value(value: Json) -> SqlValue
postgres_list_value(items: List[SqlValue]) -> Result[SqlValue, PostgresError]
postgres_column(row: PostgresRow, name: Text) -> Result[Int, PostgresError]
postgres_text(row: PostgresRow, column: Text) -> Result[Option[Text], PostgresError]
postgres_bool(row: PostgresRow, column: Text) -> Result[Option[Bool], PostgresError]
postgres_int(row: PostgresRow, column: Text) -> Result[Option[Int], PostgresError]
postgres_float(row: PostgresRow, column: Text) -> Result[Option[Float64], PostgresError]
postgres_decimal(row: PostgresRow, column: Text) -> Result[Option[Decimal], PostgresError]
postgres_bytes(row: PostgresRow, column: Text) -> Result[Option[Bytes], PostgresError]
postgres_date(row: PostgresRow, column: Text) -> Result[Option[Date], PostgresError]
postgres_timestamp(row: PostgresRow, column: Text) -> Result[Option[LocalDateTime], PostgresError]
postgres_instant(row: PostgresRow, column: Text) -> Result[Option[Instant], PostgresError]
postgres_uuid(row: PostgresRow, column: Text) -> Result[Option[Text], PostgresError]
postgres_json(row: PostgresRow, column: Text) -> Result[Option[Json], PostgresError]
postgres_array(row: PostgresRow, column: Text) -> Result[Option[PostgresArray], PostgresError]
postgres_text_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Text]]], PostgresError]
postgres_bool_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Bool]]], PostgresError]
postgres_int_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Int]]], PostgresError]
postgres_float_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Float64]]], PostgresError]
postgres_decimal_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Decimal]]], PostgresError]
postgres_bytes_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Bytes]]], PostgresError]
postgres_date_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Date]]], PostgresError]
postgres_timestamp_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[LocalDateTime]]], PostgresError]
postgres_instant_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Instant]]], PostgresError]
postgres_uuid_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Text]]], PostgresError]
postgres_json_list(row: PostgresRow, column: Text) -> Result[Option[List[Option[Json]]], PostgresError]
# std:process
process_run(command: Text, arguments: List[Text], stdin: Text) -> Result[ProcessResult, StdError]
process_pid() -> Int
process_signal_poll() -> Text
process_stop_requested() -> Bool
core_count() -> Int
start_process(command: Text, arguments: List[Text]) -> Result[Process, StdError]
process_line(process: Process) -> Option[Text]
process_write(process: Process, input: Text) -> Result[Unit, StdError]
process_close_input(process: Process) -> Result[Unit, StdError]
process_wait(process: Process) -> Result[ProcessResult, StdError]
# std:pst
pst_limits_default() -> PstLimits
pst_open(path: Text, limits: PstLimits) -> Result[Pst, StdError]
pst_items(pst: Pst, folder: PstFolder) -> List[Int]
pst_message(pst: Pst, id: Int) -> Result[PstMessage, StdError]
pst_item_class(pst: Pst, id: Int) -> Result[Text, StdError]
pst_rtf_unpack(packed: Bytes, limit: Int) -> Result[Bytes, StdError]
pst_rtf_text(rtf: Bytes) -> PstText
pst_message_mime(message: PstMessage) -> Result[Bytes, StdError]
pst_contact(pst: Pst, message: PstMessage) -> Option[VCard]
pst_zone(name: Text) -> Text
pst_appointment(pst: Pst, message: PstMessage) -> Option[PstAppointment]
pst_task(pst: Pst, message: PstMessage) -> Option[PstTask]
pst_note(pst: Pst, message: PstMessage) -> Option[PstNote]
pst_journal_entry(pst: Pst, message: PstMessage) -> Option[PstJournalEntry]
pst_dist_list(pst: Pst, message: PstMessage) -> Option[PstDistList]
# std:qr
qr_encode(data: Bytes, ecc: Text) -> Result[QrCode, StdError]
qr_encode_with(data: Bytes, mode: Text, ecc: Text, min_version: Int, max_version: Int, mask: Int) -> Result[QrCode, StdError]
qr_module(code: QrCode, x: Int, y: Int) -> Bool
qr_format_information(ecc: Text, mask: Int) -> Int
qr_version_information(version: Int) -> Int
qr_error_correction(data: List[Int], count: Int) -> List[Int]
qr_capacity(version: Int, ecc: Text, mode: Text) -> Result[Int, StdError]
# std:random
random_new(seed: Int) -> Rng
random_next_u64(rng: Rng) -> RandomInt
random_next_i64(rng: Rng) -> RandomInt
random_next_float(rng: Rng) -> RandomFloat
random_next_range(rng: Rng, low: Int, high: Int) -> RandomInt
# std:regex
regex_is_match(pattern: Text, text: Text) -> Result[Bool, StdError]
regex_find(pattern: Text, text: Text) -> Result[Option[List[Text]], StdError]
regex_find_all(pattern: Text, text: Text) -> Result[List[Text], StdError]
regex_replace(pattern: Text, text: Text, replacement: Text) -> Result[Text, StdError]
regex_replace_first(pattern: Text, text: Text, replacement: Text) -> Result[Text, StdError]
regex_split(pattern: Text, text: Text) -> Result[List[Text], StdError]
regex_escape(text: Text) -> Text
regex_ignorecase() -> Int
regex_multiline() -> Int
regex_dotall() -> Int
regex_verbose() -> Int
regex_ascii() -> Int
regex_compile(pattern: Text, flags: Int) -> Result[Regex, StdError]
regex_find_all_bytes_spans(pattern: Text, flags: Int, data: Bytes) -> Result[List[List[Int]], StdError]
regex_find_all_bytes(pattern: Text, data: Bytes) -> Result[List[Bytes], StdError]
regex_match(pattern: Text, text: Text) -> Result[Option[RegexMatch], StdError]
regex_fullmatch(pattern: Text, text: Text) -> Result[Option[RegexMatch], StdError]
regex_search_from(pattern: Text, text: Text, start: Int) -> Result[Option[RegexMatch], StdError]
regex_find_match(pattern: Text, text: Text) -> Result[Option[RegexMatch], StdError]
regex_find_all_matches(pattern: Text, text: Text) -> Result[List[RegexMatch], StdError]
regex_group_names(pattern: Text) -> Result[List[Text], StdError]
regex_replace_with(pattern: Text, text: Text, replacement: fn(RegexMatch) -> Text) -> Result[Text, StdError]
regex_replace_count(pattern: Text, text: Text, replacement: Text, count: Int) -> Result[Text, StdError]
regex_sub(pattern: Text, text: Text, replacement: Text, count: Int) -> Result[Text, StdError]
regex_split_limit(pattern: Text, text: Text, maxsplit: Int) -> Result[List[Text], StdError]
regex_compiled_is_match(re: Regex, text: Text) -> Result[Bool, StdError]
regex_compiled_find(re: Regex, text: Text) -> Result[Option[List[Text]], StdError]
regex_compiled_find_all(re: Regex, text: Text) -> Result[List[Text], StdError]
regex_compiled_replace(re: Regex, text: Text, replacement: Text) -> Result[Text, StdError]
regex_compiled_replace_first(re: Regex, text: Text, replacement: Text) -> Result[Text, StdError]
regex_compiled_replace_count(re: Regex, text: Text, replacement: Text, count: Int) -> Result[Text, StdError]
regex_compiled_split(re: Regex, text: Text) -> Result[List[Text], StdError]
regex_compiled_match(re: Regex, text: Text) -> Result[Option[RegexMatch], StdError]
regex_compiled_fullmatch(re: Regex, text: Text) -> Result[Option[RegexMatch], StdError]
regex_compiled_search_from(re: Regex, text: Text, start: Int) -> Result[Option[RegexMatch], StdError]
regex_compiled_find_match(re: Regex, text: Text) -> Result[Option[RegexMatch], StdError]
regex_compiled_find_all_matches(re: Regex, text: Text) -> Result[List[RegexMatch], StdError]
regex_compiled_group_names(re: Regex) -> Result[List[Text], StdError]
regex_compiled_replace_with(re: Regex, text: Text, replacement: fn(RegexMatch) -> Text) -> Result[Text, StdError]
regex_compiled_sub(re: Regex, text: Text, replacement: Text, count: Int) -> Result[Text, StdError]
regex_compiled_split_limit(re: Regex, text: Text, maxsplit: Int) -> Result[List[Text], StdError]
# std:semver
parse_version(value: Text) -> Result[SemVer, FileError]
compare_versions(left: SemVer, right: SemVer) -> Int
# std:smtp
smtp_limits_default() -> SmtpLimits
smtp_new(limits: SmtpLimits) -> Smtp
smtp_secured(smtp: Smtp) -> Smtp
smtp_state(smtp: Smtp) -> Text
smtp_unanswered(smtp: Smtp) -> Bool
smtp_offer(smtp: Smtp, keyword: Text) -> Option[Text]
smtp_hello(smtp: Smtp, name: Text) -> SmtpStep
smtp_starttls(smtp: Smtp) -> SmtpStep
smtp_login(smtp: Smtp, user: Text, password: Text) -> SmtpStep
smtp_send(smtp: Smtp, sender: Text, recipients: List[Text], message: Bytes) -> SmtpStep
smtp_quit(smtp: Smtp) -> SmtpStep
smtp_receive(smtp: Smtp, data: Bytes) -> SmtpStep
# std:sqlite
sqlite_open(path: Text) -> Result[Db, StdError]
sqlite_begin(database: Db) -> Result[Transaction, StdError]
sqlite_begin_read(database: Db) -> Result[Transaction, StdError]
sqlite_execute(transaction: Transaction, sql: Text, values: List[SqlValue]) -> Result[Int, StdError]
sqlite_query(transaction: Transaction, sql: Text, values: List[SqlValue]) -> Result[List[SqlRow], StdError]
sqlite_query_columns(transaction: Transaction, sql: Text, values: List[SqlValue]) -> Result[List[SqlColumn], StdError]
sqlite_insert_columns(transaction: Transaction, prefix: Text, columns: List[SqlColumn], per_statement: Int) -> Result[Int, StdError]
sqlite_commit(transaction: Transaction) -> Result[Unit, StdError]
sqlite_rollback(transaction: Transaction) -> Result[Unit, StdError]
sqlite_close(database: Db) -> Result[Unit, StdError]
# std:tar
tar_input(name: Text, data: Bytes, mode: Int = 0, modified: Int = 0) -> TarInput
tar_pack(entries: List[TarInput]) -> Result[Bytes, StdError]
tar_pack_compressed(entries: List[TarInput], compression: Text, level: Int) -> Result[Bytes, StdError]
tar_write_entries(archive: Text, entries: List[TarInput]) -> Result[Int, StdError]
tar_write_entries_compressed(archive: Text, entries: List[TarInput], compression: Text, level: Int) -> Result[Int, StdError]
tar_write(directory: Text, archive: Text) -> Result[Int, StdError]
tar_read(archive: Text, destination: Text) -> Result[Int, StdError]
tar_list(archive: Text) -> Result[List[Text], StdError]
tar_write_compressed(directory: Text, archive: Text, compression: Text, level: Int) -> Result[Int, StdError]
tar_read_compressed(archive: Text, destination: Text, compression: Text) -> Result[Int, StdError]
tar_list_compressed(archive: Text, compression: Text) -> Result[List[Text], StdError]
# std:text
text_compare_scalar(left: Text, right: Text) -> Int
text_compare_bytes(left: Text, right: Text) -> Int
text_trim(value: Text) -> Text
text_split(value: Text, delimiter: Text) -> List[Text]
text_join(values: List[Text], delimiter: Text) -> Text
text_replace(value: Text, needle: Text, replacement: Text) -> Text
text_parse_integer(value: Text) -> Result[Int, FileError]
text_parse_decimal(value: Text) -> Result[Float64, FileError]
text_casefold(value: Text) -> Text
text_collapse_whitespace(value: Text) -> Text
text_normalize(value: Text, form: Text) -> Result[Text, StdError]
text_lower(value: Text) -> Text
text_upper(value: Text) -> Text
int_to_text_radix(value: Int, radix: Int) -> Text
text_parse_int_radix(text: Text, radix: Int) -> Result[Int, FileError]
text_starts_with(value: Text, prefix: Text) -> Bool
text_ends_with(value: Text, suffix: Text) -> Bool
text_contains(value: Text, needle: Text) -> Bool
text_index_of(value: Text, needle: Text) -> Option[Int]
# std:time
today_local() -> Date
parse_date(value: Text) -> Result[Date, FileError]
parse_timestamp(value: Text) -> Result[Instant, FileError]
format_utc(value: Instant) -> Text
format_utc_date(value: Instant) -> Text
utc_datetime(value: Instant) -> LocalDateTime
utc_weekday(value: Instant) -> Int
resolve_local(local: LocalDateTime, timezone: Text) -> Result[TemporalResolution, TimeError]
time_zone_data_version() -> Text
parse_timestamp_with(value: Text, format: Text) -> Result[Instant, TimeError]
time_parse_timestamps(values: List[Text], format: Text) -> Result[TimestampBatch, TimeError]
time_local_datetime(value: Instant, timezone: Text) -> Result[LocalDateTime, TimeError]
time_zone_offset(value: Instant, timezone: Text) -> Result[Int, TimeError]
format_instant_with(value: Instant, format: Text, timezone: Text) -> Result[Text, TimeError]
date_to_days(date: Date) -> Int
date_from_days(days: Int) -> Date
date_to_text(date: Date) -> Text
date_weekday(date: Date) -> Int
date_month_length(year: Int, month: Int) -> Int
date_add_days(date: Date, days: Int) -> Date
date_add_months(date: Date, months: Int, day: Int = 0) -> Date
time_local_date(value: Instant, timezone: Text) -> Result[Date, TimeError]
# std:toml
toml_parse(source: Text) -> Result[TomlDocument, StdError]
toml_has(document: TomlDocument, path: List[Text]) -> Bool
toml_get_text(document: TomlDocument, path: List[Text]) -> Result[Text, StdError]
toml_get_text_list(document: TomlDocument, path: List[Text]) -> Result[List[Text], StdError]
toml_keys(document: TomlDocument, path: List[Text]) -> Result[List[Text], StdError]
toml_get_int(document: TomlDocument, path: List[Text]) -> Result[Int, StdError]
toml_get_bool(document: TomlDocument, path: List[Text]) -> Result[Bool, StdError]
toml_put_text(document: TomlDocument, path: List[Text], value: Text) -> Result[Unit, StdError]
toml_put_int(document: TomlDocument, path: List[Text], value: Int) -> Result[Unit, StdError]
toml_put_bool(document: TomlDocument, path: List[Text], value: Bool) -> Result[Unit, StdError]
toml_render(document: TomlDocument) -> Text
toml_parse_version(source: Text, version: Text) -> Result[TomlDocument, StdError]
toml_version(document: TomlDocument) -> Text
toml_kind(document: TomlDocument, path: List[Text]) -> Result[Text, StdError]
toml_len(document: TomlDocument, path: List[Text]) -> Result[Int, StdError]
toml_get_float(document: TomlDocument, path: List[Text]) -> Result[Float64, StdError]
toml_get_datetime(document: TomlDocument, path: List[Text]) -> Result[Text, StdError]
toml_get_instant(document: TomlDocument, path: List[Text]) -> Result[Instant, StdError]
toml_get_date(document: TomlDocument, path: List[Text]) -> Result[Date, StdError]
toml_get(document: TomlDocument, path: List[Text]) -> Result[TomlValue, StdError]
toml_get_array_of_tables(document: TomlDocument, path: List[Text]) -> Result[List[TomlValue], StdError]
toml_get_json(document: TomlDocument, path: List[Text]) -> Result[Json, StdError]
toml_get_tagged_json(document: TomlDocument, path: List[Text]) -> Result[Json, StdError]
toml_to_json(document: TomlDocument) -> Result[Json, StdError]
toml_to_tagged_json(document: TomlDocument) -> Result[Json, StdError]
toml_from_json(value: Json) -> Result[TomlDocument, StdError]
toml_from_tagged_json(value: Json) -> Result[TomlDocument, StdError]
toml_put_float(document: TomlDocument, path: List[Text], value: Float64) -> Result[Unit, StdError]
toml_put_datetime(document: TomlDocument, path: List[Text], value: Text) -> Result[Unit, StdError]
toml_put_json(document: TomlDocument, path: List[Text], value: Json) -> Result[Unit, StdError]
toml_put_json_inline(document: TomlDocument, path: List[Text], value: Json) -> Result[Unit, StdError]
toml_put_tagged_json(document: TomlDocument, path: List[Text], value: Json) -> Result[Unit, StdError]
toml_put_tagged_json_inline(document: TomlDocument, path: List[Text], value: Json) -> Result[Unit, StdError]
toml_put(document: TomlDocument, path: List[Text], value: TomlValue) -> Result[Unit, StdError]
toml_put_array_of_tables(document: TomlDocument, path: List[Text], tables: List[Json]) -> Result[Unit, StdError]
toml_remove(document: TomlDocument, path: List[Text]) -> Result[Bool, StdError]
# std:types
std_error(code: Text, message: Text) -> StdError
sql_null() -> SqlValue
sql_integer(value: Int) -> SqlValue
sql_real(value: Float64) -> SqlValue
sql_text(value: Text) -> SqlValue
sql_blob(value: Bytes) -> SqlValue
# std:unicode
unicode_casefold(value: Text) -> Text
unicode_casefold_simple(value: Text) -> Text
unicode_casefold_turkic(value: Text) -> Text
unicode_collapse_whitespace(value: Text) -> Text
unicode_normalize(value: Text, form: Text) -> Result[Text, StdError]
unicode_is_normalized(value: Text, form: Text) -> Result[Bool, StdError]
unicode_lower(value: Text) -> Text
unicode_upper(value: Text) -> Text
unicode_title(value: Text) -> Text
unicode_lower_in(value: Text, language: Text) -> Text
unicode_upper_in(value: Text, language: Text) -> Text
unicode_title_in(value: Text, language: Text) -> Text
unicode_caseless_equal(left: Text, right: Text) -> Bool
unicode_compat_caseless_equal(left: Text, right: Text) -> Bool
unicode_segments(value: Text, kind: Text) -> Result[List[Text], StdError]
unicode_bidi_levels(value: Text, direction: Text) -> Result[List[Int], StdError]
unicode_bidi_reorder(value: Text, direction: Text) -> Result[Text, StdError]
unicode_graphemes(value: Text) -> List[Text]
unicode_words(value: Text) -> List[Text]
unicode_sentences(value: Text) -> List[Text]
unicode_line_pieces(value: Text) -> List[Text]
unicode_width(value: Text) -> Int
unicode_property_value(code_point: Int, name: Text) -> Result[Text, StdError]
unicode_property(code_point: Int, name: Text) -> Result[Bool, StdError]
unicode_category(code_point: Int) -> Result[Text, StdError]
unicode_script(code_point: Int) -> Result[Text, StdError]
unicode_numeric(code_point: Int) -> Result[Text, StdError]
unicode_east_asian_width(code_point: Int) -> Result[Text, StdError]
unicode_name(code_point: Int) -> Result[Text, StdError]
unicode_lookup(name: Text) -> Result[Text, StdError]
unicode_compare(left: Text, right: Text, locale: Text) -> Result[Int, StdError]
unicode_sort_key(value: Text, locale: Text) -> Result[Bytes, StdError]
unicode_grapheme_breaks(value: Text) -> List[Int]
unicode_word_breaks(value: Text) -> List[Int]
unicode_sentence_breaks(value: Text) -> List[Int]
unicode_line_breaks(value: Text) -> List[Int]
unicode_mandatory_breaks(value: Text) -> List[Int]
unicode_wrap(value: Text, columns: Int) -> List[Text]
unicode_version() -> Text
unicode_locales() -> List[Text]
# std:url
url_encode_component(value: Text) -> Text
url_decode_component(value: Text) -> Result[Text, StdError]
url_parse(input: Text) -> Result[Url, StdError]
url_to_text(url: Url) -> Text
url_query_parse(query: Text) -> Result[List[QueryPair], StdError]
url_query_build(pairs: List[QueryPair]) -> Text
url_resolve(base: Text, reference: Text) -> Result[Text, StdError]
# std:vcard
vcard_limits_default() -> VCardLimits
vcard_parse(source: Bytes, limits: VCardLimits) -> Result[VCards, StdError]
vcard_new(name: Text) -> VCard
vcard_write(cards: List[VCard], version: Text = "") -> Result[Text, StdError]
# std:websocket
ws_accept_key(key: Text) -> Text
ws_server_accept(request: HttpServerRequest) -> Result[WsConn, StdError]
ws_client_handshake(conn: TcpConn, host: Text, path: Text, timeout_ms: Int, seed: Int) -> Result[WsConn, StdError]
ws_send_text(ws: WsConn, text: Text) -> Result[Int, StdError]
ws_send_binary(ws: WsConn, data: Bytes) -> Result[Int, StdError]
ws_send_ping(ws: WsConn, data: Bytes) -> Result[Int, StdError]
ws_send_close(ws: WsConn, code: Int) -> Result[Int, StdError]
ws_close(ws: WsConn) -> Result[Unit, StdError]
ws_receive(ws: WsConn, timeout_ms: Int, max_message_bytes: Int) -> Result[WsMessage, StdError]
# std:workbook
workbook_limits_default() -> WorkbookLimits
workbook_read_limited(data: Bytes, limits: WorkbookLimits) -> Result[Workbook, StdError]
workbook_read(data: Bytes) -> Result[Workbook, StdError]
workbook_write(workbook: Workbook) -> Result[Bytes, StdError]
workbook_write_ods(workbook: Workbook) -> Result[Bytes, StdError]
workbook_file_read(data: Bytes) -> Result[WorkbookFile, StdError]
workbook_file_read_limited(data: Bytes, limits: WorkbookLimits) -> Result[WorkbookFile, StdError]
workbook_file_write(file: WorkbookFile, format: Text) -> Result[Bytes, StdError]
cell_border(line: Text = "", color: Text = "") -> CellBorder
cell_style() -> CellStyle
cell_new(row: Int, column: Int, value: CellValue) -> Cell
cell_formula(row: Int, column: Int, formula: Text) -> Cell
sheet_new(name: Text, cells: List[Cell] = []) -> Sheet
workbook_new(sheets: List[Sheet]) -> Workbook
workbook_file_new(workbook: Workbook) -> WorkbookFile
sheet_detail_new(sheet: Text) -> SheetDetail
cell_look(style: CellStyle, strike: Bool = false, indent: Int = 0) -> CellLook
column_letters(column: Int) -> Text
cell_address(row: Int, column: Int) -> Text
cell_position(address: Text) -> Result[CellPosition, StdError]
range_address(range: CellRange) -> Text
range_parse(address: Text) -> Result[CellRange, StdError]
range_cells(range: CellRange) -> List[CellPosition]
sheet_cell(sheet: Sheet, row: Int, column: Int) -> Option[Cell]
sheet_value(sheet: Sheet, row: Int, column: Int) -> CellValue
sheet_set_cell(sheet: Sheet, cell: Cell) -> Sheet
sheet_used_range(sheet: Sheet) -> Option[CellRange]
sheet_to_rows(sheet: Sheet, max_values: Int = 4000000) -> Result[List[List[CellValue]], StdError]
cell_is_empty(value: CellValue) -> Bool
rows_to_sheet(name: Text, rows: List[List[CellValue]]) -> Sheet
cell_value_text(value: CellValue) -> Text
serial_to_date(serial: Float64, date_1904: Bool = false) -> Result[Text, StdError]
date_to_serial(date: Text, date_1904: Bool = false) -> Result[Float64, StdError]
# std:xml
xml_limits_default() -> XmlLimits
xml_parse(source: Bytes) -> Result[XmlDocument, StdError]
xml_parse_limits(source: Bytes, limits: XmlLimits) -> Result[XmlDocument, StdError]
xml_new(root: XmlName) -> Result[XmlDocument, StdError]
xml_root(document: XmlDocument) -> XmlNode
xml_kind(document: XmlDocument, node: XmlNode) -> Text
xml_name(document: XmlDocument, node: XmlNode) -> XmlName
xml_attributes(document: XmlDocument, node: XmlNode) -> List[XmlAttribute]
xml_attribute(document: XmlDocument, node: XmlNode, namespace: Text, local: Text) -> Option[Text]
xml_children(document: XmlDocument, node: XmlNode) -> List[XmlNode]
xml_child_elements(document: XmlDocument, node: XmlNode, namespace: Text, local: Text) -> List[XmlNode]
xml_parent(document: XmlDocument, node: XmlNode) -> Option[XmlNode]
xml_text(document: XmlDocument, node: XmlNode) -> Text
xml_set_attribute(document: XmlDocument, node: XmlNode, name: XmlName, value: Text) -> Result[Unit, StdError]
xml_remove_attribute(document: XmlDocument, node: XmlNode, namespace: Text, local: Text) -> Result[Bool, StdError]
xml_set_text(document: XmlDocument, node: XmlNode, text: Text) -> Result[Unit, StdError]
xml_append_element(document: XmlDocument, parent: XmlNode, name: XmlName) -> Result[XmlNode, StdError]
xml_insert_element_before(document: XmlDocument, sibling: XmlNode, name: XmlName) -> Result[XmlNode, StdError]
xml_append_text(document: XmlDocument, parent: XmlNode, text: Text) -> Result[XmlNode, StdError]
xml_remove(document: XmlDocument, node: XmlNode) -> Result[Unit, StdError]
xml_render(document: XmlDocument) -> Bytes
xml_reader(source: Bytes, limits: XmlLimits) -> Result[XmlReader, StdError]
xml_reader_file(path: Text, limits: XmlLimits) -> Result[XmlReader, StdError]
xml_next(reader: XmlReader) -> Result[XmlEvent, StdError]
xml_skip(reader: XmlReader) -> Result[Unit, StdError]
xml_writer() -> XmlWriter
xml_write_declaration(writer: XmlWriter) -> Result[Unit, StdError]
xml_write_start(writer: XmlWriter, name: XmlName, attributes: List[XmlAttribute]) -> Result[Unit, StdError]
xml_write_text(writer: XmlWriter, text: Text) -> Result[Unit, StdError]
xml_write_end(writer: XmlWriter) -> Result[Unit, StdError]
xml_writer_finish(writer: XmlWriter) -> Result[Bytes, StdError]
xml_escape_text(text: Text) -> Text
xml_escape_attribute(text: Text) -> Text
# std:yaml
yaml_parse(text: Text) -> Result[Json, StdError]
# std:zip
zip_list(archive: Text) -> Result[List[ZipEntry], StdError]
zip_list_password(archive: Text, password: Text) -> Result[List[ZipEntry], StdError]
zip_comment(archive: Text) -> Result[Text, StdError]
zip_read_entry(archive: Text, name: Text, max_output: Int) -> Result[Bytes, StdError]
zip_read_entry_password(archive: Text, name: Text, max_output: Int, password: Text) -> Result[Bytes, StdError]
zip_extract(archive: Text, destination: Text) -> Result[Int, StdError]
zip_extract_password(archive: Text, destination: Text, password: Text) -> Result[Int, StdError]
zip_write(directory: Text, archive: Text, level: Int) -> Result[Int, StdError]
zip_write_comment(directory: Text, archive: Text, level: Int, comment: Text) -> Result[Int, StdError]
zip_write_method(directory: Text, archive: Text, method: Text, level: Int, comment: Text) -> Result[Int, StdError]
zip_pack_stored(entries: List[ZipInput], stored: List[Text], method: Text, level: Int, comment: Text) -> Result[Bytes, StdError]
zip_pack_method(entries: List[ZipInput], method: Text, level: Int, comment: Text) -> Result[Bytes, StdError]
zip_pack(entries: List[ZipInput], level: Int) -> Result[Bytes, StdError]
zip_pack_comment(entries: List[ZipInput], level: Int, comment: Text) -> Result[Bytes, StdError]
zip_write_entries(archive: Text, entries: List[ZipInput], level: Int) -> Result[Int, StdError]
zip_write_entries_comment(archive: Text, entries: List[ZipInput], level: Int, comment: Text) -> Result[Int, StdError]
zip_list_bytes(data: Bytes) -> Result[List[ZipEntry], StdError]
zip_comment_bytes(data: Bytes) -> Result[Text, StdError]
zip_read_entry_bytes(data: Bytes, name: Text, max_output: Int) -> Result[Bytes, StdError]
zip_read_entry_bytes_password(data: Bytes, name: Text, max_output: Int, password: Text) -> Result[Bytes, StdError]
zip_extract_bytes(data: Bytes, destination: Text) -> Result[Int, StdError]
zip_extract_bytes_password(data: Bytes, destination: Text, password: Text) -> Result[Int, StdError]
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
E_DECIMAL_PLACES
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
E_JWT_ALG
E_JWT_AUDIENCE
E_JWT_CLAIM
E_JWT_CRIT
E_JWT_EXPIRED
E_JWT_ISSUER
E_JWT_KEY
E_JWT_MALFORMED
E_JWT_NOT_YET
E_JWT_SIGNATURE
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
E_PYTHON_CASE
E_PYTHON_CLASS
E_PYTHON_COMPREHENSION
E_PYTHON_CONDITIONAL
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
R_HTTP_CERTIFICATE
R_HTTP_CLIENT
R_HTTP_ENCODING
R_HTTP_HEADER
R_HTTP_LIMIT
R_HTTP_METHOD
R_HTTP_REDIRECT
R_HTTP_REQUEST
R_HTTP_STATUS
R_HTTP_STREAM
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

<!-- Generated reference content digest: sha256:f78afe9683cb7d7ff57cc2bc3158bc5d61b2362f3c6231ac06bf181b3cd0f04a. Validated by `cargo xtask agent-reference --check`. -->
