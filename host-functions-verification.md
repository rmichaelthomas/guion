# Host functions: verification

Run 2026-12-02 on branch `feat/host-functions` (`97fe0424` plus the Phase F documentation commit), Apple M1 Pro, macOS 27.0.1, rustc 1.97.1, Node and Playwright 1.65.2. Each check was run by the agent; none needed a person. Test counts below are from runs made while assembling this file.

## Decisions made while building (Claude's; unratified)

These are the build prompt's decisions D1 to D14 plus the points where the build had to choose. None has been reviewed by the owner.

| # | Decision | Resolution made in the build |
|---|---|---|
| D1 | Source form `extern host "namespace:function" fn alias(params) -> Type` | As written. |
| D2 | `ExternalFunction` gains a kind; one new instruction `Op::HostCall(target, argc)`; positional only | As written. HostCall is opcode tag 238. A keyword argument is `E_EXTERN_HOST_KEYWORD`. |
| D3 | Artifact format rises by one | 94 to 95. **Kind byte:** from format 95 every external entry starts with a kind byte (0 Python, 1 host). So a format-95 artifact with Python externals is one byte per external longer than at 94, and an artifact with no externals differs from its format-94 form only in the version. This is a deliberate departure from the literal wording of invariant 2 ("differs from `main`'s only in its format number"); it is stated in `CHANGELOG.md` and `language/artifact-format.md`. Format 94 and older artifacts decode with every external a Python one. |
| D4 | Wire-representable types only | As written. Map keys must be `Text`, because the wire form of a map is text-keyed, so `Map[Int, T]` is `E_EXTERN_HOST_TYPE`. |
| D5 | A failure is `R_HOST_CALL_FAILED` with the host's message | As written: "host function `ns:fn` failed: ...". |
| D6 and D14 | D6: a granted name with nothing registered is UNAVAILABLE, an ungranted name is DENIED. D14: the CLI registers nothing, and a program that reaches a host call fails with UNAVAILABLE | These conflict for an ungranted, unregistered name (the CLI case). **Resolved:** a native embedder checks registration first. Unregistered is `R_HOST_CALL_UNAVAILABLE`; registered but not granted is `R_HOST_CALL_DENIED`. `guion run` therefore gets UNAVAILABLE, as D14 requires. The browser has no registration: a name the request lists in `capabilities` is pending, and a name it does not list is DENIED. |
| D7 | `EffectKind::HostCall`, effect `host.call`, `[capabilities] host = [...]` | As written. |
| D8 | Registration by a synchronous Rust closure | **`register_host_function` returns `Result<(), HostFunctionError>`**, refusing a name that is not `namespace:function`; the closure type is as specified. |
| D9 | The VM can pause | As written. **`VmHost::host_call` takes `&[Value]`** rather than `Vec<Value>` (the host does not need ownership; the suspension keeps its own copy). |
| D10 | A pending answer from a non-pausable context is `R_HOST_CALL_NESTED` | As written; natively every answer is immediate, so it arises only for a browser page. Parallel workers reach the same closure behind a mutex, so they never see it either. Known-issues row 53. |
| D11 | ABI 1.1, additive | As written. A 1.0 request is byte-identical to `main` (golden file). The `E_ABI_VERSION` message now says "implements 1.0 and 1.1", the one 1.0-era response that changed. A 1.0 runtime failure still returns status 0; a 1.1 one returns 1. |
| D12 | Status 2, `resume_artifact_v1`, `cancel_artifact_v1` | As written. **`E_ABI_VALUE`** is the code for an undecodable resume result (the run ends); a wrong-typed but well-formed result is `R_CALL_TYPE`; a malformed resume body is `E_ABI_REQUEST` and the run keeps waiting. |
| D13 | Host calls are taped | As written; the tape format is unchanged. |
| D14 | The CLI registers no host functions | Known-issues row 54. |

## Build gates

| Check | Result | Detail |
|---|---|---|
| `cargo fmt --all -- --check` | PASS | |
| `cargo clippy --workspace --all-targets --release --locked -- -D warnings` | PASS | One finding fixed on the way: `clippy::borrow_deref_ref` in `crates/runtime/examples/host_functions.rs` |
| `cargo test --workspace --release --locked --no-fail-fast` | PASS | 2,182 passed, 0 failed, 4 ignored, 172 test binaries (run before the one-line clippy fix to the example; the affected tests were re-run, see below) |
| `cargo xtask agent-reference --check` | PASS | after `cargo xtask agent-reference --write` regenerated `docs/agents/guion-reference.md` for the new reference text |
| `cargo xtask closeout --check-schema` | PASS | the command rewrites `evaluation/completion/results/closeout-schema.json`; the rewrite was reverted with `git checkout` both times |
| `cd site && npm test` | PASS | 130 tests, 0 failed |
| `python3 evaluation/completion/test_text_scaling.py --binary target/release/guion` | PASS | the CI step uses the debug binary |
| `python3 evaluation/completion/check_allherehtml.py --binary target/release/guion` | PASS | the CI step uses the debug binary |
| `python3 evaluation/agent-choice/validate_switch_conditions.py` | PASS | |
| `cargo build -p guion-vm-wasm --target wasm32-unknown-unknown --release --locked` | PASS | |
| Python acceptance and evidence unittests (`cargo build --locked -p guion-cli --features python-interop`, then `python3 -m unittest` over `evaluation/tests/test_*.py`, with the pinned uv 0.13.4 and managed CPython 3.14.8, as CI runs them) | pass | 157 tests, 10 skipped. The first run found one real gap: `docs/compatibility-and-migrations.md` and `docs/reference.md` still named format 91 (formats 92 to 94 had been added on `main` without them), so `test_artifact_format_documentation_matches_the_runtime_constant` failed on `main` as well; both now name 95, with a migration section for the unreleased changes. The feed tests also need uv 0.13.4 exactly (Homebrew's 0.13.7 is refused by their pin) |
| Not run | | Miri over `guion-model` shared text (`nightly-2026-10-15` is not installed; `SharedText` is untouched); the release-target matrices (GitHub-only) |

## A. Language (`cargo test -p guion-compiler --test pipeline`, `-p guion-model --lib`)

pipeline.rs: 29 passed. model lib: 89 passed.

| Assertion | Result | Test |
|---|---|---|
| `extern host` declarations compile to `HostCall(index, argc)`; the instruction is printed by `guion inspect` | PASS | `compiles_host_declarations_to_host_calls` |
| Every declaration error: `E_EXTERN_LANGUAGE`, `E_EXTERN_TARGET`, `E_EXTERN_HOST_TYPE` (including `Map[Int, T]`), `E_EXTERN_HOST_KEYWORD`, `E_EXTERN_PUBLIC` | PASS | `host_declaration_errors` |
| A sort key that reaches a host call is treated as effectful | PASS | `a_sort_key_that_reaches_a_host_call_is_effectful` |
| `HostCall` and a host external require format 95; below it both are refused on write and on read | PASS | `host_call_is_gated_on_format_95`, `host_external_alone_requires_format_95`, `host_call_below_format_95_is_refused_on_write_and_read` |
| A host external round-trips at the current format; a previous-format artifact decodes every external as Python | PASS | `host_external_round_trips_at_the_current_format`, `previous_format_artifact_decodes_every_external_as_python` |
| Tests compare against `Artifact::CURRENT_VERSION`, never a number | PASS | by inspection of the added tests |

## B. VM (`cargo test -p guion-vm-core --lib`: 90 passed, 2 ignored; verifier tests included)

| Assertion | Result | Test |
|---|---|---|
| Answered immediately | PASS | `host_calls::answered_immediately` |
| Paused and resumed with a value; with an error | PASS | `paused_and_resumed_with_a_value`, `paused_and_resumed_with_an_error` |
| Two pauses in one run; a pause three frames deep keeps every frame's locals | PASS | `two_pauses_in_one_run`, `a_pause_three_frames_deep_keeps_every_frames_locals` |
| A pending answer inside a `map_list` callback is `R_HOST_CALL_NESTED`; an immediate answer there works; `run_frames` reports a pause as nested | PASS | `a_pending_answer_in_a_callback_is_nested`, `a_nested_call_answered_at_once_works`, `run_frames_reports_a_pause_as_nested` |
| Step counts are the same whether answered at once or after a pause | PASS | `a_pause_costs_the_same_steps_as_an_immediate_answer` |
| Wrong result type names the function; the default host says `R_HOST_CALL_UNAVAILABLE`; cancellation while suspended stops the resume | PASS | `a_wrong_result_type_names_the_function`, `the_default_host_names_the_missing_function`, `cancellation_while_suspended_stops_the_resume` |
| A host call runs with register programs enabled (the register form returns `None` for the op and the stack interpreter runs it) | PASS | `a_host_call_runs_with_register_programs_enabled` |
| Verifier: index, arity and stack types; `PythonCall` on a host external and the reverse are invalid | PASS | `verify::host_call_tests::*` (6 tests) |

## C. Native embedding (`cargo test -p guion-runtime --test host_functions`: 18 passed)

| Assertion | Result | Test |
|---|---|---|
| Granted and registered returns the value and records the effect (`EffectKind::HostCall`, target `app:ask`, `Returned`) | PASS | `granted_and_registered_returns_the_value_and_records_the_effect` |
| Registered but not granted: `R_HOST_CALL_DENIED`, hint `[capabilities] host = ["app:ask"]`, closure never ran | PASS | `registered_but_not_granted_is_denied_with_a_hint` |
| Granted and not registered; neither: `R_HOST_CALL_UNAVAILABLE` | PASS | `granted_and_not_registered_is_unavailable`, `neither_registered_nor_granted_is_unavailable` |
| Closure error: `R_HOST_CALL_FAILED`, "host function `app:ask` failed: disk on fire", outcome `ReturnedError` | PASS | `a_closure_error_is_a_failed_call_with_its_message` |
| Wrong result type from the closure: `R_CALL_TYPE` naming the function, no panic | PASS | `a_wrong_result_type_is_a_type_error_naming_the_function` |
| Bad names refused at registration | PASS | `bad_names_are_refused_at_registration` |
| A record and a `Json` value round-trip | PASS | `a_record_and_a_json_value_round_trip` |
| A call inside `map_list` is answered at once | PASS | `a_call_inside_map_list_gets_its_answer_at_once` |
| Parallel workers reach the same closure, never overlapping inside it; an ungranted worker call is denied | PASS | `a_call_from_a_parallel_worker_reaches_the_registered_closure_serialized`, `a_worker_call_without_a_grant_is_denied` |
| Record then replay with the closure removed (relaxed) and with a closure that panics (strict) | PASS | `replay_answers_from_the_tape_without_the_closure` |
| A recorded failure replays as the same failure | PASS | `a_recorded_failure_replays_as_the_same_failure` |
| Different arguments or an edited program diverge (`R_TAPE_DIVERGED`); strict replay of an edited program is refused at load (`R_TAPE`) | PASS | `replay_with_different_arguments_diverges` |
| Cancellation between two calls stops before the second | PASS | `cancelling_during_the_first_call_stops_before_the_second` |
| A function holding a host call is not natively compiled while its neighbours are | PASS | `a_function_with_a_host_call_runs_in_the_interpreter_beside_native_code` |
| The documented Rust embedder (`crates/runtime/examples/host_functions.rs`) compiles into the test and runs: output, result 625, total recorded 625 | PASS | `the_documented_embedder_example_runs` |
| `docs/host-functions.md` shows the four example files unchanged and the example's output | PASS | `the_host_functions_page_shows_the_files_the_tests_run` |

## D. CLI

`cargo test -p guion-cli --test cli`: 78 passed. `--test package_library`: 18 passed.

| Assertion | Result | Test |
|---|---|---|
| `inspect --json` reports `host.call` transitively and a `host_calls` list (function, parameters, result, reachable); human `inspect` shows `[host: app:lookup]` and the extern line | PASS | `inspect_json_reports_transitive_runtime_and_host_effects` |
| `doc --json` and `doc` list host function signatures | PASS | `doc_json_reports_host_function_signatures` |
| `check` succeeds and reports the effect; `run` and `test` fail at the call with `R_HOST_CALL_UNAVAILABLE` naming the function; other tests in the file still run; `inspect --grants` reports the need | PASS | `check_succeeds_and_reports_the_host_effect_but_run_and_test_fail_unavailable` |
| A `[capabilities] host` manifest entry does not make the CLI provide the function | PASS | `a_manifest_host_entry_does_not_make_the_command_line_provide_the_function` |
| A library's undeclared host call is an error, a declared unused one a warning, widening needs approval | PASS | `host_calls_must_be_declared_and_declared_but_unreached_ones_warn`, `hosts_named_in_the_code_must_be_declared`, `widening_host_entries_needs_approval_like_the_other_list_entries`, `a_package_that_reaches_a_host_call_beyond_its_approval_stops_the_program` |
| The two documented example programs check, inspect and fail with UNAVAILABLE under `run`; the `host_calls` excerpt on the page is what inspect prints | PASS | `the_documented_host_function_examples_check_and_inspect` |

`guion inspect --json docs/browser-wasm-abi/examples/host-call.gu` (the report is `artifact_format: 95`, `required_effects: ["host.call", "output.write"]`, `python_calls: []`; the excerpt below is the whole `host_calls` list, and the page shows the same):

```json
{
  "host_calls": [
    {
      "declaration_used": true,
      "effect": "host.call",
      "function": "app:fetch_title",
      "grant": {
        "grant_model": "the embedding application grants and provides the function; guion run provides none",
        "manifest_key": "[capabilities].host",
        "run_option": null
      },
      "name": "fetch_title",
      "parameters": [{"name": "id", "type": "Int"}],
      "reachable_from_entry": true,
      "result": "Text"
    },
    {
      "declaration_used": true,
      "effect": "host.call",
      "function": "app:save_note",
      "grant": {
        "grant_model": "the embedding application grants and provides the function; guion run provides none",
        "manifest_key": "[capabilities].host",
        "run_option": null
      },
      "name": "save_note",
      "parameters": [{"name": "note", "type": "Text"}],
      "reachable_from_entry": true,
      "result": "Bool"
    }
  ]
}
```

`guion run language/examples/host_functions.gu`:

```text
host_functions.gu:9:17: runtime error[R_HOST_CALL_UNAVAILABLE]: host function `shop:price_of` is not provided by this host; the program must be run by an application that provides it
  at host_functions.gu:17:22
```

## E. Browser module (`cargo test -p guion-vm-wasm --test host_calls`: 26 passed; `--test abi`: 21 passed; `--test browser_docs`: 7 passed)

| Case | Result | Test |
|---|---|---|
| The module reports ABI 1.1 | PASS | `the_module_reports_abi_1_1` |
| 1.0 responses are byte-identical to the module before (golden file, 1.0-era cases) | PASS | `abi_1_0_responses_are_byte_identical_to_the_module_before_1_1` |
| A 1.0 request with a non-empty list is still `E_CAPABILITY_UNSUPPORTED`; a 1.0 request to a host call program is `R_HOST_CALL_DENIED` without pausing | PASS | `a_1_0_request_with_a_non_empty_list_is_still_unsupported`, `a_1_0_request_to_a_host_call_program_is_denied_without_pausing` |
| A 1.1 request with an empty list matches 1.0 apart from the version | PASS | `a_1_1_request_without_host_calls_matches_1_0_apart_from_the_version` |
| One pause and resume; three pauses accumulate output and steps | PASS | `one_pause_and_resume`, `three_pauses_accumulate_output_and_steps` |
| Resume with an error: `R_HOST_CALL_FAILED` with the host's message | PASS | `resume_with_an_error_ends_the_run_with_the_hosts_message` |
| Resume with the wrong type: `R_CALL_TYPE`, state cleared, a new run can start | PASS | `resume_with_the_wrong_type_ends_the_run_and_clears_the_state` |
| Resume with an undecodable value: `E_ABI_VALUE`, run ended | PASS | `resume_with_a_value_the_wire_cannot_decode_ends_the_run` |
| Wrong `id` and resume with nothing waiting: `E_ABI_STATE`; the run keeps waiting after a wrong `id` | PASS | `a_wrong_id_is_a_state_error_and_the_run_keeps_waiting`, `resume_with_nothing_waiting_is_a_state_error` |
| Malformed resume bodies: `E_ABI_REQUEST`, run keeps waiting | PASS | `malformed_resume_requests_are_refused_and_the_run_keeps_waiting` |
| Execute while waiting: `E_ABI_STATE`, waiting run kept; cancel then execute works | PASS | `execute_while_waiting_is_refused_and_the_waiting_run_is_kept`, `cancel_drops_the_run_and_a_new_run_can_start` |
| An ungranted call is denied naming the function | PASS | `an_ungranted_call_is_denied_naming_the_function` |
| A pending call inside a `map_list` callback is `R_HOST_CALL_NESTED` | PASS | `a_pending_call_inside_a_map_list_callback_is_nested` |
| Capability list validation (count, length, duplicates, name form) | PASS | `capability_lists_are_validated` |
| Other versions are `E_ABI_VERSION` | PASS | `other_versions_are_still_refused` |
| Every wire type crosses in both directions | PASS | `every_wire_type_crosses_in_both_directions` |
| The step and output ceilings and the response ceiling cover the whole run | PASS | `the_step_ceiling_covers_the_whole_run`, `the_output_ceiling_covers_the_whole_run`, `the_pause_response_respects_the_response_ceiling` |
| The example program (`host-call.gu`) through two host functions | PASS | `the_example_program_runs_through_two_host_functions` |
| `docs/browser.md` names ABI 1.1 and `0x0001_0001` and each limit | PASS | `browser_docs.rs` (no assertion edited) |

Module, built by `cargo build -p guion-vm-wasm --target wasm32-unknown-unknown --release --locked`:

| | Before (`main`) | After |
|---|---:|---:|
| `.wasm` bytes | 5,724,409 (the coordinator's figure for the same build on `main`; the copy committed under `site/public/playground` on `main` was 5,721,158) | 5,778,719 |
| Imports (`WebAssembly.Module.imports`) | 0 | 0 |
| Exports | 14 | 16 |

Exports now: `memory`, `allocate_input`, `execute_artifact`, `execute_artifact_v1`, `guion_wasm_abi_version`, `release_input`, `result_error_len`, `result_error_ptr`, `result_output_len`, `result_output_ptr`, `result_response_len`, `result_response_ptr`, `result_return_value`, `result_step_count`, `resume_artifact_v1`, `cancel_artifact_v1`. The two last are new. The committed `site/public/playground/guion_vm.wasm` is the same size (5,778,719) and its recorded hash is in `wasm.build.json`; it is built by `site/tools/build-wasm.sh` into another target directory, so its bytes differ from the plain cargo build.

## F. Node smokes (Node's WebAssembly runtime; not a browser)

| Script | Result |
|---|---|
| `node evaluation/completion/test_browser_wasm_abi_v1_1.mjs host-call.gub guion_vm_wasm.wasm` (a program calling two host functions, one answered after an awaited 25 ms timer; the documentation's own `host-call.mjs`; a rejecting function; an ungranted call; a wrong-typed answer; an escaped exception cancels the waiting run; 1.0 `run()` unchanged) | PASS: `{"passed":true,"hostCalls":true,"awaitedTimer":true,"errorAnswer":true,"denied":true}` |
| `node evaluation/completion/test_browser_wasm_abi_v1.mjs typed-browser.gub guion_vm_wasm.wasm` (existing 1.0 smoke) | PASS: `{"passed":true,"typedArguments":true,"typedResults":true,"limitsAndCapabilities":true}` |
| `node evaluation/completion/test_browser_wasm.mjs guion_compiler.wasm guion_vm_wasm.wasm` (legacy compiler-to-VM path) | PASS: `{"passed":true,"compilerToVm":true,"importRejected":true,"hostOperationRejected":true}` |

## F2. Browser engines (`node evaluation/browser-engine/smoke.mjs typed-browser.gub guion_vm_wasm.wasm host-call.gub`, Playwright 1.65.2)

Real WebKit and Chromium ran; the module and artifacts were served from `127.0.0.1` and instantiated with `WebAssembly.instantiateStreaming` and an empty import object. Assertions g1 to g5 are the host-call additions to the smoke.

| Engine | Assertion | Result | Detail |
|---|---|---|---|
| WebKit 27.2 | a. module has no imports | pass | 0 imports |
| WebKit 27.2 | b. ABI major version is 1 | pass | 0x10001 |
| WebKit 27.2 | c. typed greet returns the expected Text | pass | {"type":"Text","value":"Hello, Ada"} |
| WebKit 27.2 | d. capabilities ["x"] is E_CAPABILITY_UNSUPPORTED | pass | E_CAPABILITY_UNSUPPORTED |
| WebKit 27.2 | e. a mismatched pointer is E_ABI_POINTER | pass | E_ABI_POINTER |
| WebKit 27.2 | f1. a 200 KB Text is E_ABI_LIMIT without allowRaisedSizes | pass | E_ABI_LIMIT: string value is too large |
| WebKit 27.2 | f2. a 200 KB Text round-trips with allowRaisedSizes | pass | 200007 chars back |
| WebKit 27.2 | g1. the module reports ABI 1.1 | pass | 0x10001 |
| WebKit 27.2 | g2. a program calling two host functions finishes with the answers | pass | 4; fetch_title(7), save_note(read Dune); 22 steps |
| WebKit 27.2 | g3. a rejected host function ends the run with R_HOST_CALL_FAILED | pass | R_HOST_CALL_FAILED: host function `app:fetch_title` failed: title service is down |
| WebKit 27.2 | g4. a host function the page did not list is R_HOST_CALL_DENIED | pass | R_HOST_CALL_DENIED |
| WebKit 27.2 | g5. the module takes a new run after a failed one | pass | 4 |
| Chromium 159.0.8154.6 | a to f2 | pass | the same seven rows as WebKit, with the same details |
| Chromium 159.0.8154.6 | g1. the module reports ABI 1.1 | pass | 0x10001 |
| Chromium 159.0.8154.6 | g2. a program calling two host functions finishes with the answers | pass | 4; fetch_title(7), save_note(read Dune); 22 steps |
| Chromium 159.0.8154.6 | g3. a rejected host function ends the run with R_HOST_CALL_FAILED | pass | R_HOST_CALL_FAILED: host function `app:fetch_title` failed: title service is down |
| Chromium 159.0.8154.6 | g4. a host function the page did not list is R_HOST_CALL_DENIED | pass | R_HOST_CALL_DENIED |
| Chromium 159.0.8154.6 | g5. the module takes a new run after a failed one | pass | 4 |

## G. Parity: native against browser

| Assertion | Result | Test |
|---|---|---|
| A program with two host functions in a loop: value, output and step count equal between a native instance with synchronous closures and a browser run paused six times and resumed | PASS | `paused_and_native_synchronous_runs_agree` (`crates/vm-wasm/tests/host_calls.rs`) |
| The same step count with the native backend off (`vm_only`) | PASS | `paused_and_vm_only_synchronous_runs_agree_on_steps` |
| Step counts for the build's example: 75 with machine code on, 60 with the interpreter alone, the same in the browser | PASS | the two tests above; `Instance::steps_used` |
| WebKit and Chromium report 22 steps for `host-call.gu` | observed | table F2, row g2 |

## H. Speed (`speed.md` from the speed gate, PGO builds, Apple Silicon Mac, CPython 3.14.7, 15 trials, `main` at 04977380 against the branch at 97fe0424; ratios are median Guion time over Python, lower is better)

| Workload | `main` | branch |
|---|---:|---:|
| text 20,000 source / artifact | 0.868 / 0.792 | 0.842 / 0.783 |
| text 200,000 source / artifact | 1.084 / 1.064 (MISSED) | 1.113 / 1.096 (MISSED) |
| jsonl 20,000 base source / base artifact / fused source / fused artifact | 0.816 / 0.706 / 0.767 / 0.652 | 0.824 / 0.712 / 0.769 / 0.656 |
| jsonl 200,000 (same four) | 0.718 / 0.701 / 0.703 / 0.686 | 0.724 / 0.705 / 0.703 / 0.686 |
| csv 20,000 source / artifact | 0.696 / 0.640 | 0.685 / 0.633 |
| csv 200,000 source / artifact | 0.730 / 0.715 | 0.740 / 0.724 |

No regression: the differences are within a trial's noise in both directions. Text 200,000 misses the gate's 1.0 ratio on this Mac on `main` and on the branch alike. A rerun of text 200,000 (20 trials, alternating): `main` 1.077 / 1.063, 1.087 / 1.070, 1.097 / 1.087 and branch 1.081 / 1.071, 1.085 / 1.073, 1.108 / 1.095 (source / artifact). The last GitHub-runner speed gate on `main` (run 43629755934, 2026-11-14) passed. The gate was not run on a GitHub runner for this branch (Actions minutes are not spent without asking).

## I. Documentation and codes

Each code was searched in the non-test source (`crates/**/src`), the tests (`crates/**/tests`, `evaluation`), `docs/reference.md`, `docs/host-functions.md` and `docs/browser-wasm-abi/SPEC.md`. The counts are occurrences in each document.

| Code | Source | Test | reference.md | host-functions.md | SPEC.md |
|---|---|---|---:|---:|---:|
| `E_EXTERN_LANGUAGE` | `compiler/src/lib.rs` | `compiler/tests/pipeline.rs` | 1 | 1 | 1 |
| `E_EXTERN_TARGET` | `compiler/src/lib.rs` | `compiler/tests/pipeline.rs` | 1 | 1 | 1 |
| `E_EXTERN_HOST_TYPE` | `compiler/src/lib.rs` | `compiler/tests/pipeline.rs` | 1 | 2 | 1 |
| `E_EXTERN_HOST_KEYWORD` | `compiler/src/lib.rs` | `compiler/tests/pipeline.rs` | 1 | 1 | 1 |
| `E_EXTERN_PUBLIC` | `compiler/src/lib.rs` | `compiler/tests/pipeline.rs` | 1 | 1 | 1 |
| `R_HOST_CALL_UNAVAILABLE` | `vm-core/src/lib.rs` | `runtime/tests/host_functions.rs` | 1 | 3 | 1 |
| `R_HOST_CALL_DENIED` | `runtime/src/lib.rs`, `vm-core/src/lib.rs` | `runtime/tests/host_functions.rs` | 1 | 3 | 3 |
| `R_HOST_CALL_FAILED` | `runtime/src/lib.rs`, `vm-wasm/src/lib.rs` | `runtime/tests/host_functions.rs` | 1 | 3 | 3 |
| `R_HOST_CALL_NESTED` | `vm-core/src/lib.rs` | `vm-wasm/tests/host_calls.rs` | 1 | 2 | 3 |
| `E_ABI_STATE` | `vm-wasm/src/lib.rs` | `vm-wasm/tests/host_calls.rs` | 1 | 1 | 2 |
| `E_ABI_VALUE` | `vm-wasm/src/lib.rs` | `vm-wasm/tests/host_calls.rs` | 1 | 1 | 3 |

All found. The first pass found `E_ABI_STATE` and `E_ABI_VALUE` missing from `reference.md`, and the compile-error codes and `R_HOST_CALL_UNAVAILABLE` missing from the SPEC; both were fixed (a sentence in each) and the table above is the second pass. `R_HOST_CALL_UNAVAILABLE` is native and CLI only and the SPEC says so. Other documentation checks: `docs/browser.md`'s Capabilities section is rewritten in two parts (ABI 1.0 unchanged, ABI 1.1 added) with the table of unsupported operations kept; the shipped page names the SPEC and examples without `docs/` paths that are not shipped (`every_docs_path_the_shipped_files_point_to_is_shipped` passes, and `host-functions.md` joins `RELEASE_DOCS`, with `shipped_docs_contain_the_host_functions_page`); the Rust, `.gu` and `.mjs` blocks of `docs/host-functions.md` are asserted equal to the files tests run. Invariant 8 (no numeric format literal in tests) holds for the added tests.

## Not run, or not complete

- Miri and the GitHub release-target matrices were not run (see Build gates).
- The speed gate was measured locally by the coordinator, not on a GitHub runner.
- The full workspace test run preceded the final one-line clippy fix to the example and the regenerated agent reference; after those, formatting, clippy, `host_functions`, the `xtask` tests, the documented-example CLI test, `agent-reference --check`, `closeout --check-schema` and `npm test` were re-run and pass.
