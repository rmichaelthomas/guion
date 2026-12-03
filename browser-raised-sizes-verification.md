# Browser VM raised sizes and a browser-engine smoke: verification

Run 2026-12-02 on branch `feat/browser-raised-sizes`, Apple M1 Pro, macOS 27.0.1, rustc 1.97.1. Each check was run by the agent; none needed a person.

## Build

| Check | Result | Detail |
|---|---|---|
| `cargo fmt --all -- --check` | PASS | no changes |
| `cargo test --workspace --release --locked --no-fail-fast` | PASS for this change; 2 pre-existing failures | 2,019 passed, 2 failed, 4 ignored, 169 test binaries. Both failures are in `guion-runtime`, which this branch does not touch, and both fail the same way on `main` at `cc5f66e1` (three runs each, release profile): `function_values::recursion_through_a_function_value_hits_the_call_depth_limit` overflows its stack (SIGABRT), and `list_building::a_cancelled_building_loop_stops_with_the_same_error` returns `R_ALLOCATION_LIMIT` where it expects `R_CANCELLED`. Every `guion-vm-wasm`, `xtask` and site-facing test passes |
| `cargo clippy --workspace --all-targets --release --locked -- -D warnings` | PASS | no warnings |
| `cargo build -p guion-vm-wasm --target wasm32-unknown-unknown --release --locked` | PASS | |

## A. The option (`crates/vm-wasm/tests/abi.rs`)

| Assertion | Result | Test |
|---|---|---|
| Default ceilings are unchanged constants (request and response 256 KiB, 4,096 nodes, 4,096 items, 64 KiB value, 16 MiB allocation) | PASS | `v1_default_size_ceilings_are_unchanged_constants` |
| Without the option, and with `false`: a 65,537-byte `Text`, a 4,097-item `List`, a request over 256 KiB and a response over 256 KiB are each `E_ABI_LIMIT`; the request refusal keeps its old message | PASS | `v1_size_ceilings_hold_without_the_explicit_option` |
| With the option each of the four runs, and the value returned is byte-for-byte what was sent or expected | PASS | `v1_allow_raised_sizes_admits_each_past_the_default_input` |
| At the hard ceilings: a 1,000,000-byte `Text` and a 100,000-item `List` run | PASS | `v1_allow_raised_sizes_reaches_exactly_the_hard_ceilings` |
| Past the hard ceilings, with the option: a 1,000,001-byte `Text` (refused by the wire value check, `E_ABI_LIMIT` "string value is too large"), a 100,001-item `List` (the wire collection check, `E_ABI_LIMIT` "list contains too many values"), a request of `MAX_RAISED_REQUEST_BYTES + 1` (refused on length before parsing, `E_ABI_LIMIT`) | PASS | `v1_allow_raised_sizes_hard_ceilings_hold_and_name_the_refusing_layer` |
| The option lifts nothing else: `steps` 20,000 and `outputBytes` 65,537 are `E_ABI_LIMIT`; a value nested 65 deep is `E_ABI_LIMIT`; `capabilities: ["document"]` is `E_CAPABILITY_UNSUPPORTED`; `allowRaisedSteps` alone does not admit a 65,537-byte `Text` | PASS | `v1_allow_raised_sizes_lifts_no_other_ceiling` |
| The two options compose: a 500,000-byte `Text` and a 10,000-iteration loop stop at `R_STEP_LIMIT` with sizes alone and run with both | PASS | `v1_allow_raised_sizes_and_steps_compose` |
| An unknown limits field is still `E_ABI_REQUEST` | PASS | `v1_an_unknown_limits_field_is_still_a_request_error` |
| Pre-existing tests in `abi.rs`, `pure_ops.rs`, `crypto.rs`, the lib unit tests | PASS | unedited |
| `browser_docs.rs` | PASS | its list of constants gained the seven new ones (a table row for an unlisted constant fails it); no assertion changed |

## B. Workload (`cargo test -p guion-vm-wasm --test document_sizes -- --nocapture`)

A stand-in, not a consumer: a find-and-replace program over a `Json` document of paragraphs. Every run that succeeds is checked against the same replacement computed in Rust.

| Case | Option | Outcome | Request bytes | Response bytes | Steps | Artifact bytes |
|---|---|---|---:|---:|---:|---:|
| Letter (40 paragraphs, ~12 KB text) | none | ok | 14,760 | 5,526 | 1,485 | 67,844 |
| Report (1,500 paragraphs, ~600 KB) | none | `E_ABI_LIMIT`: request exceeds the 262144-byte browser ABI limit | 709,596 | 123 | - | 67,844 |
| Report | `allowRaisedSizes` | `R_STEP_LIMIT` at 10,000 steps | 709,619 | 230 | 10,000 | 67,844 |
| Report | `allowRaisedSizes` + `allowRaisedSteps` | ok | 709,660 | 227,227 | 54,517 | 67,844 |
| Book (12,000 paragraphs, ~5 MB) | `allowRaisedSizes` + `allowRaisedSteps` | `R_TEXT_LIMIT`: JSON value exceeds the configured byte limit | 5,945,160 | 141 | 0 | 67,844 |

Report succeeds under D2 and D3 as written. Book passes every wire ceiling (its request is under 8 MiB, its 12,000 paragraphs are under 100,000 items, its ~36,000 nodes under 1,000,000) and is refused at the VM boundary before a step: the whole document is one `Json` value of about 5.9 MB, and the VM's own limit on one text or JSON value is 1,000,000 bytes (`VmLimits::max_text_bytes`, the native default, which D2 keeps). The assertion is on that code. Not tried: an artifact that embeds a larger `max_text_bytes`, or passing the book as several values.

## C. Module

| | Before (`main` at `cc5f66e1`) | After |
|---|---:|---:|
| `.wasm` bytes | 5,651,656 | 5,721,158 |
| Initial memory | 2,097,152 bytes | 1,835,008 bytes |
| Imports | 0 | 0 |

Exports, unchanged: `allocate_input`, `execute_artifact`, `execute_artifact_v1`, `guion_wasm_abi_version`, `memory`, `release_input`, `result_error_len`, `result_error_ptr`, `result_output_len`, `result_output_ptr`, `result_response_len`, `result_response_ptr`, `result_return_value`, `result_step_count`. The initial memory fell by 262,144 bytes: the 256 KiB static response array became a vector.

## D. Node smoke

| Script | Result |
|---|---|
| `evaluation/completion/test_browser_wasm_abi_v1.mjs` (fresh `typed-browser.gub`, artifact format 94) | PASS: `{"passed":true,"typedArguments":true,"typedResults":true,"limitsAndCapabilities":true}`; the golden `response-text.json` still matches byte for byte |
| `evaluation/completion/test_browser_wasm.mjs` (legacy compiler-to-VM path) | PASS: `{"passed":true,"compilerToVm":true,"importRejected":true,"hostOperationRejected":true}` |
| Site tests (`node --test site/tests/*.test.mjs` from the repository root) | 129 of 130 pass, including the two new `allowRaisedSizes` tests. The one failure, `the command list and version match the built guion binary`, fails on `main` too: the site records artifact format 91 and the binary reports 94 |

## E. Browser engines (`node evaluation/browser-engine/smoke.mjs`, Playwright 1.65.2)

The module and a freshly built artifact are served from `127.0.0.1` on an ephemeral port (`application/wasm`), instantiated with `WebAssembly.instantiateStreaming` and an empty import object, and checked inside the page.

| Engine | Assertion | Result | Detail |
|---|---|---|---|
| WebKit 27.2 | a. module has no imports | pass | 0 imports |
| WebKit 27.2 | b. ABI major version is 1 | pass | 0x10000 |
| WebKit 27.2 | c. typed greet returns the expected Text | pass | {"type":"Text","value":"Hello, Ada"} |
| WebKit 27.2 | d. capabilities ["x"] is E_CAPABILITY_UNSUPPORTED | pass | E_CAPABILITY_UNSUPPORTED |
| WebKit 27.2 | e. a mismatched pointer is E_ABI_POINTER | pass | E_ABI_POINTER |
| WebKit 27.2 | f1. a 200 KB Text is E_ABI_LIMIT without allowRaisedSizes | pass | E_ABI_LIMIT: string value is too large |
| WebKit 27.2 | f2. a 200 KB Text round-trips with allowRaisedSizes | pass | 200007 chars back |
| Chromium 159.0.8154.6 | a. module has no imports | pass | 0 imports |
| Chromium 159.0.8154.6 | b. ABI major version is 1 | pass | 0x10000 |
| Chromium 159.0.8154.6 | c. typed greet returns the expected Text | pass | {"type":"Text","value":"Hello, Ada"} |
| Chromium 159.0.8154.6 | d. capabilities ["x"] is E_CAPABILITY_UNSUPPORTED | pass | E_CAPABILITY_UNSUPPORTED |
| Chromium 159.0.8154.6 | e. a mismatched pointer is E_ABI_POINTER | pass | E_ABI_POINTER |
| Chromium 159.0.8154.6 | f1. a 200 KB Text is E_ABI_LIMIT without allowRaisedSizes | pass | E_ABI_LIMIT: string value is too large |
| Chromium 159.0.8154.6 | f2. a 200 KB Text round-trips with allowRaisedSizes | pass | 200007 chars back |

Exit status 0. WebKit is Playwright's WebKit build, the engine family of the macOS web view; this is not Safari itself.

## F. Docs

| Check | Result |
|---|---|
| `cargo xtask browser-docs` | PASS: browser docs are current (table regenerated with `--write`, not hand-edited) |
| `cargo test -p guion-vm-wasm --test browser_docs` | PASS, 7 tests |
| `cargo xtask agent-reference --check` | PASS |

Each new constant's value, as it appears in each place:

| Constant | `lib.rs` | `docs/browser.md` table | `SPEC.md` | Request schema |
|---|---|---|---|---|
| `MAX_RAISED_REQUEST_BYTES` | `8 * 1024 * 1024` | 8,388,608 bytes | 8 MiB | 8388608 (in `allowRaisedSizes`) |
| `MAX_RAISED_RESPONSE_BYTES` | `8 * 1024 * 1024` | 8,388,608 bytes | 8 MiB | 8388608 (in `allowRaisedSizes`) |
| `MAX_RAISED_WIRE_NODES` | `1_000_000` | 1,000,000 nodes | 1,000,000 | 1000000 (in `allowRaisedSizes`) |
| `MAX_RAISED_WIRE_COLLECTION_ITEMS` | `100_000` | 100,000 items | 100,000 | `maxItems` 100000 |
| `MAX_RAISED_WIRE_VALUE_BYTES` | `1_000_000` | 1,000,000 bytes | 1,000,000 bytes | `maxLength` 1000000 (base64 1333336) |
| `MAX_RAISED_BROWSER_ALLOCATION_BYTES` | `256 * 1024 * 1024` | 268,435,456 bytes | 256 MiB | 268435456 (in `allowRaisedSizes`) |
| `MAX_INPUT_BUFFER_BYTES` | `8 * 1024 * 1024` | 8,388,608 bytes | 8 MiB each | not a request field |
| `MAX_LIVE_INPUT_BYTES` | `MAX_ARTIFACT_BYTES + MAX_INPUT_BUFFER_BYTES` | 9,437,184 bytes | 9 MiB | not a request field |

## G. Scope

`git diff main --stat -- crates/vm-core crates/compiler crates/cli packages` is empty.

`git diff --stat main`:

```
 CHANGELOG.md                                       |   1 +
 browser-raised-sizes-verification.md               | 109 +++++++
 crates/vm-wasm/src/lib.rs                          | 325 ++++++++++++++++-----
 crates/vm-wasm/tests/abi.rs                        | 263 +++++++++++++++++
 crates/vm-wasm/tests/browser_docs.rs               |  13 +
 crates/vm-wasm/tests/document_sizes.rs             | 188 ++++++++++++
 .../vm-wasm/tests/fixtures/document_transform.gu   |  23 ++
 docs/browser-wasm-abi/EXECUTION_PLAN.md            |   4 +-
 docs/browser-wasm-abi/SPEC.md                      |  26 +-
 .../browser-wasm-abi/schema/v1-request.schema.json |  19 +-
 docs/browser.md                                    |  41 ++-
 docs/known-issues.md                               |   1 +
 evaluation/browser-engine/.gitignore               |   1 +
 evaluation/browser-engine/README.md                |  31 ++
 evaluation/browser-engine/package-lock.json        |  42 +++
 evaluation/browser-engine/package.json             |  12 +
 evaluation/browser-engine/smoke.mjs                | 126 ++++++++
 site/public/developer/index.html                   |  12 +-
 site/public/index.html                             |  12 +-
 site/public/playground/guion_compiler.wasm         | Bin 1015319 -> 1025860 bytes
 site/public/playground/guion_vm.wasm               | Bin 5604347 -> 5721158 bytes
 site/public/playground/loader.mjs                  |   3 +
 site/public/playground/wasm.build.json             |   8 +-
 site/src/playground/loader.mjs                     |   3 +
 site/tests/playground.test.mjs                     |  12 +
 site/tests/wasm-build.test.mjs                     |  14 +-
 xtask/src/browser_docs.rs                          |  65 ++++-
 27 files changed, 1233 insertions(+), 121 deletions(-)
```
