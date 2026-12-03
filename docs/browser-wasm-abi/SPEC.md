# Guion browser runtime ABI 1.1

- **Owner:** `rmichaelthomas/guion`, `crates/vm-wasm`
- **Status:** ABI 1.1 is the current version. It is additive: a request that carries `abi` 1.0 is handled exactly as under ABI 1.0.
- **Artifact format:** independent from the WebAssembly ABI. The `.gub` format version is checked when the artifact is decoded; a module refuses an artifact from a format it does not read.

## Exports and compatibility

`guion_wasm_abi_version() -> u32` returns `(major << 16) | minor`; this implementation returns `0x0001_0001`. Hosts that encounter no version export have a pre-discovery module and may use the legacy interface only after their own compatibility checks.

The v1 interface adds these exports (ABI 1.0):

```text
execute_artifact_v1(artifact_ptr: u32, artifact_len: u32,
                    request_ptr: u32, request_len: u32) -> u32
result_response_ptr() -> u32
result_response_len() -> u32
```

Inputs are caller-owned buffers from `allocate_input(len)` and must be released with the exact pointer and length. The module tracks live allocations, caps one buffer at 8 MiB and outstanding input memory at 9 MiB and 16 buffers, and rejects pointers or lengths that do not match a live buffer. A call returns 0 for `ok: true` or 1 for a structured error; the JSON response is available in either case. One quirk of ABI 1.0 is kept: for a 1.0 request, a failure that comes from running the program (for example `R_STEP_LIMIT`) returns 0 with an `ok: false` response, so read `ok` from the response rather than from the status. A 1.1 request returns 1 for such a failure. An ABI 1.1 call can also return 2 (see below). The caller must copy the response before the next execution call.

ABI 1.1 adds three exports, listed under "Host functions" below: `resume_artifact_v1`, `cancel_artifact_v1` (and `result_response_ptr/len` serve their responses too). The module has 16 exports and no imports. All prior exports remain available: `allocate_input`, `release_input`, `execute_artifact`, output/error getters, step count, and the legacy `i64` return getter. Existing callers retain the integer-only invocation behavior. The compatibility ABI does not silently change `.gub` format semantics.

## Request and response

See the strict JSON Schemas in `schema/`. Requests reject unknown fields and duplicate struct keys. A request that carries `abi` 1.0 grants no capabilities; it must specify an empty `capabilities` array. Limits may lower the module ceilings, never raise them, with two explicit exceptions: `allowRaisedSteps` and `allowRaisedSizes` (see Resource ceilings).

```json
{
  "abi": {"major": 1, "minor": 0},
  "entry": "summarize",
  "arguments": [
    {"type": "Text", "value": "three notes"},
    {"type": "Int", "value": "3"}
  ],
  "capabilities": [],
  "limits": {"steps": 10000, "outputBytes": 65536}
}
```

Successful responses contain `abi`, `ok: true`, typed `value`, captured `stdout`, and consumed `steps`. Failure responses contain `abi`, `ok: false`, stable `code`, and a readable `message`; VM failures also include `stdout` and `steps`. Clients branch on `code` and do not parse message text.

### Wire types

Every value is tagged with `type` and, except `Unit` and `OptionNone`, a `value` payload.

| Guion value | Wire representation |
|---|---|
| `Int` | Canonical signed decimal string; no plus sign, leading zeros, or negative zero. Arbitrary precision up to 4,096 digits. |
| `Float64` | Exactly 16 hexadecimal IEEE-754 bits; finite values only. |
| `Bool`, `Text` | JSON boolean; UTF-8 string. |
| `Bytes` | Standard base64 string. |
| `Unit`, `Option[...].None` | `{ "type": "Unit" }`, `{ "type": "OptionNone" }`. |
| `List[T]` | Array of recursively tagged values. |
| `Map[T]` | Array of `{ "key", "value" }` entries sorted by unique UTF-8 key. |
| Record | `{ "type": "Record", "value": { "name", "fields" } }`; field entries follow the artifact's declared field order and names. |
| `Option.Some`, `Result.Ok`, `Result.Err` | One recursively tagged value. |
| `Json` | A JSON value, subject to the same depth, node, string, and collection caps. |

Task, host error, and live `NativeResource` runtime values are not transferable and return `E_ABI_VALUE_UNSUPPORTED`. The adapter does not coerce or truncate values.

## Resource ceilings

| Resource | Ceiling |
|---|---:|
| Artifact | 1 MiB |
| Request JSON | 256 KiB; up to 8 MiB when the request sets `limits.allowRaisedSizes: true` |
| Response JSON | 256 KiB; up to 8 MiB with `limits.allowRaisedSizes: true` |
| Execution steps | 10,000; up to 50,000,000 when the request sets `limits.allowRaisedSteps: true` |
| Captured output | 64 KiB |
| VM allocation | 16 MiB cumulative; up to 256 MiB with `limits.allowRaisedSizes: true` |
| Live caller input buffers | 16 buffers / 8 MiB each / 9 MiB total |
| Recursive wire depth | 64 |
| Wire value nodes | 4,096; up to 1,000,000 with `limits.allowRaisedSizes: true` |
| Collection items | 4,096; up to 100,000 with `limits.allowRaisedSizes: true` |
| Individual text/byte value | 64 KiB; up to 1,000,000 bytes with `limits.allowRaisedSizes: true` |
| Integer digits | 4,096 |

`limits.allowRaisedSteps` is an additive, explicit opt-in on ABI 1.0: without it (absent or `false`) a `steps` above 10,000 is `E_ABI_LIMIT` as before; with it, `steps` may be raised to the 50,000,000 hard ceiling and no further. It never raises the output, allocation or artifact ceilings. A module that predates it rejects the unknown field with `E_ABI_REQUEST`, so a page can fall back to the default budget.

`limits.allowRaisedSizes` is the same kind of opt-in for sizes: without it (absent or `false`) every size ceiling above applies exactly as before, and a request over 256 KiB is `E_ABI_LIMIT`. With it, the request and response JSON may each be up to 8 MiB, the wire may carry up to 1,000,000 nodes, one collection up to 100,000 items, one text or bytes value up to 1,000,000 bytes, and the run may allocate up to 256 MiB. The collection, value and allocation ceilings are the native VM's own defaults: the browser never becomes looser than the VM, and the VM's limits (and any the artifact embeds) keep applying, so the effective ceiling for a value is the lower of the two. The option never moves the step, output, depth, integer-digit, artifact-size or buffer-count ceilings. A module that predates it rejects the unknown field with `E_ABI_REQUEST`, so a page can fall back to the default sizes.

The effective VM ceilings are the minimum of caller request limits, module ceilings, and embedded artifact limits. The portable host denies filesystem, network, database, clock, process, and other unimplemented host operations. It does not inherit permissions from the native runtime.

Stable ABI error codes include `E_ABI_REQUEST`, `E_ABI_VERSION`, `E_ABI_STATE` (ABI 1.1), `E_ABI_ENTRY`, `E_ABI_VALUE`, `E_ABI_VALUE_UNSUPPORTED`, `E_ABI_LIMIT`, `E_ABI_POINTER`, `E_CAPABILITY_UNSUPPORTED`, and the shared VM's stable runtime codes such as `R_CALL_ARITY`, `R_CALL_TYPE`, `R_STEP_LIMIT`, `R_HOST_UNSUPPORTED`, and the host call codes `R_HOST_CALL_DENIED`, `R_HOST_CALL_FAILED` and `R_HOST_CALL_NESTED`. `E_ABI_VERSION` is returned for any version other than 1.0 and 1.1; its message says the module implements 1.0 and 1.1.

## Host functions (ABI 1.1)

A program declares a function the page provides with `extern host "namespace:function" fn name(...) -> Type` (artifact format 95; see `docs/host-functions.md`). Guion defines no host function names: each embedder defines its own. The mechanism is what this ABI defines.

**Request.** The strict schema is `schema/v1_1-request.schema.json`. A request with `"abi": {"major": 1, "minor": 1}` may list in `capabilities` the `namespace:function` names the page will answer: at most 64, each at most 128 bytes, no duplicates; otherwise `E_ABI_REQUEST`. The names are the grant: a call to a name that is not listed is `R_HOST_CALL_DENIED` and the run does not pause. A 1.0 request keeps its rule: a non-empty list is `E_CAPABILITY_UNSUPPORTED`, and a host call in a 1.0 run is `R_HOST_CALL_DENIED`.

**Waiting.** When the program calls a listed function, `execute_artifact_v1` returns `2` and the response (`schema/v1_1-response.schema.json`) is

```json
{"abi": {"major": 1, "minor": 1}, "pending": {
  "id": 1, "call": "namespace:function",
  "arguments": [ {"type": "Int", "value": "7"} ],
  "stdout": "...", "steps": 123}}
```

`id` is 1 for the first pause of a run and rises by one at each pause. `arguments` use the wire types above, under the same ceilings as request arguments. The module holds the waiting run (artifact, host and frames). One run waits per module instance.

**Resuming.** `resume_artifact_v1(ptr: u32, len: u32) -> u32` takes a live buffer from `allocate_input` holding one of

```json
{"id": 1, "result": {"type": "Text", "value": "Dune"}}
{"id": 1, "error": {"message": "title service is down"}}
```

(`schema/v1_1-resume.schema.json`; unknown fields are refused, and exactly one of `result` and `error` is required). It returns `0`, `1` or `2` with a response as above, and the caller releases the buffer. An `error` ends the run with `R_HOST_CALL_FAILED` carrying the message, truncated to 1,024 bytes.

**Cancelling.** `cancel_artifact_v1()` drops a waiting run. It is safe to call when none is waiting.

**State errors.** These return a failure response with the code `E_ABI_STATE`, and leave a waiting run waiting: `resume_artifact_v1` with no run waiting; with an `id` that is not the waiting one; `execute_artifact_v1` while a run is waiting. The legacy `execute_artifact` called while a run waits returns 1 with its error text set, and also leaves the run waiting. A resume body that is not valid JSON of the shape above is `E_ABI_REQUEST` and leaves the run waiting. A result that does not decode as a wire value is `E_ABI_VALUE` and ends the run, clearing the waiting state. A result that decodes but is not of the declared return type ends the run with `R_CALL_TYPE`, and clears the waiting state.

**Totals.** Captured output and the step count are cumulative across pauses and appear in the final response as they would for an uninterrupted run; the output and step ceilings apply to the whole run. The same program with the same answers returns the same value, output and step count as a native run with synchronous closures.

**Codes.** A host call can end a run with `R_HOST_CALL_DENIED` (not listed in `capabilities`), `R_HOST_CALL_FAILED` (the page answered with an `error`), `R_HOST_CALL_NESTED` (below) or `R_CALL_TYPE`. `R_HOST_CALL_UNAVAILABLE` is the code of a native host or the command line with nothing registered for the name; a browser module has no registration, so a name is either listed or `R_HOST_CALL_DENIED`. The declaration's compile errors (`E_EXTERN_LANGUAGE`, `E_EXTERN_TARGET`, `E_EXTERN_HOST_TYPE`, `E_EXTERN_HOST_KEYWORD`, `E_EXTERN_PUBLIC`) are raised by the compiler, not by this module, and are listed in `docs/reference.md`.

**Nested calls.** A call that must wait cannot do so inside a higher-order callback (`map_list` and the rest, a sort key): `R_HOST_CALL_NESTED`.

## Host capabilities and source compilation

ABI 1.1 grants only the host functions a request lists. No operation the portable host lacks becomes available because a page answers a function: the filesystem, network, database, clock and process classes stay `R_HOST_UNSUPPORTED`. Event, document-state and persistence bridges are not defined by Guion; a page that wants them declares its own host functions. General-purpose DOM access, `eval`, implicit origin/network access, and ambient persistence are out of scope.

Browser-side `.gu` source compilation is not part of this ABI. The existing AllHere adapter compiles a single in-memory source file with explicit size/import restrictions and remains AllHere-owned. Guion will generalize source compilation only after another independent consumer needs the same project boundary.

## Verification and release requirements

The checked-in native tests cover typed execution, non-`Int` results, arbitrary-precision integers, all transferable value families, canonical encodings, structured errors, capability denial, depth and output limits, and unsupported native resources. `evaluation/completion/test_browser_wasm_abi_v1.mjs` exercises the built Wasm exports, input-buffer lifecycle, typed values, captured output, and invalid pointer rejection in Node's WebAssembly runtime. `crates/vm-wasm/tests/host_calls.rs` covers ABI 1.1 (pause, resume, error answers, state errors, every wire type through arguments and results, native parity), and `evaluation/completion/test_browser_wasm_abi_v1_1.mjs` runs a program that calls two host functions, one answered after an awaited timer, through the playground loader.

Before publishing an ABI version, run Rust formatting, the complete workspace tests, strict Clippy, build `wasm32-unknown-unknown`, inspect required exports and the no-import set, and run the legacy, v1 and v1.1 Wasm smoke scripts. Run the browser-engine smoke (`evaluation/browser-engine/`) against the same compiled module in WebKit and Chromium. Release notes must keep the ABI major/minor and `.gub` artifact version separate.
