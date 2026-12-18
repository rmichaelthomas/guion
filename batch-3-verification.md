# Batch 3 verification (2026-12-17 to 2026-12-18)

Branch `feat/batch-3` from main 1ba0d074, artifact format 112 (111: bit operations; 112: keyed Parquet operations). One Apple M1 Pro, macOS, Rust 1.97.1.

## Bit operations (known issue 39, format 111)
- `int_and`, `int_or`, `int_xor`, `int_shift_left` and `int_shift_right` take any `Int` as two's complement of unbounded width (Python's meaning). New: `int_not`, `int_bit_length`, `int_bit_count`, `int_to_unsigned`, `int_to_signed`, `int_shift_right_logical`, `int_rotate_left`, `int_rotate_right`. Shift counts and widths are bounded at 65,536 (`R_SHIFT_RANGE`); a result over `max_integer_digits` is `R_INTEGER_LIMIT`.
- Checked against Python's `int` on random operands (widths 1 to 512, mixed signs) in the interpreter, in machine code (`machine_code_loops_agree_with_python_int`, which asserts the loops run as machine code) and in the browser VM (`crates/vm-wasm/tests/int_bits.rs`).
- Machine code: all 13 operations are inline while operands and result fit 64 bits, and the interpreter's routine is used past that, with equal instruction counts (`crates/runtime/tests/bit_ops_machine.rs`). 3,000,000 rounds of 8 bit operations: 18.8 ms with machine code, 1,709.4 ms on the interpreter alone.

## Browser VM concurrency
- `together:`, `start`, `wait`, `wait_within`, channels, `first_ready`, `first_value`, `parallel_map`, `try_parallel_map` and `sleep_ms` run on one thread (`crates/vm-core/src/coop.rs`), with a virtual clock. `crates/vm-wasm/tests/concurrency.rs` runs 16 programs natively and in the browser VM and compares value, output and, where timing does not enter, instruction counts.
- Differences from native, documented in `docs/browser.md`: a program whose tasks all wait for ever ends with `R_DEADLOCK` (native waits); `wait_within` cannot interrupt a task that only computes; a blocking call inside a callback run by a task is `R_HOST_CALL_NESTED`.
- Web Workers: on a cross-origin isolated page that lists `guion:parallel_map`, a top-level `parallel_map` or `try_parallel_map` of pure items with no deadlines pauses the VM, the page runs the items on workers (one VM each, values copied), and the VM combines the outcomes in index order with the same values, errors, output order and charges as on one thread; anything else, or a bad answer from the page, runs on one thread. Tested with Node `worker_threads` (`site/tests/playground.test.mjs`), `crates/vm-wasm/tests/offload.rs` (8) and an allocation-limit sweep in vm-core. Not run in a real browser.
- Shared-memory wasm threads: stable Rust 1.97.1 refuses (`rust-lld: error: --shared-memory is disallowed by std-...rcgu.o because it was not compiled with 'atomics' or 'bulk-memory' features`). With `nightly-2026-10-15` and `-Zbuild-std=std,panic_abort` the module builds (8,811,601 bytes, shared imported memory) but has no thread start-up; not adopted.
- `guion_vm.wasm`: 7,431,866 bytes (7,304,981 at format 109). `scripts/verify-vm-size.sh check`: all blocking checks passed, 79 cases answer byte for byte.

## Parquet (known issue 55, format 112)
- frames has `list`, `struct`, `map` and `bytes` kinds (Arrow layout). The reader reads nested columns of any depth, LZO pages (own LZO1X decoder, raw and Hadoop framing) and Parquet Modular Encryption (AES_GCM_V1, AES_GCM_CTR_V1, encrypted or plaintext footer, column keys, AAD prefix). The writer writes the new kinds and encrypts.
- Same values as pyarrow 26.0.1 on 53 apache parquet-testing files and on generated nested, LZO and encrypted fixtures; all 13 encrypted parquet-testing variants decrypt to the same data; pyarrow reads what Guion writes (six codecs, five encryption layouts).
- Independent review: about 9,300 mutated files from 18 fixtures, no panic, no run over 10 s, no memory over 1 GB. It found and the branch fixed: an empty group panicked (now `E_PARQUET_UNSUPPORTED`), keys given for a plaintext file were ignored (now `E_PARQUET_KEY`), and `frame_concat` matched struct fields by position (now by name).

## Templates (known issue 32)
- `extends`/`block`, typed macros called through `embed`, filters (`upper`, `lower`, `trim`, `truncate`, `default`, `join`, `int`, `float`) applied before escaping, and Jinja whitespace control. 49 tests in `crates/cli/tests/templates.rs`.
- Independent review found that a template ending inside a `<script>`, an attribute or another non-text context could be embedded so that the next value was escaped for the wrong context, and that the `Rendered` forgery scan could be skipped by mentioning `record Rendered:` or naming a file `*.gut.gu`. Both are fixed and tested: every template ends in element text, and only the web package's own `html.gu` is trusted.

## Checks on the merged tree (e3d45eb6 and after)
`cargo fmt --check`, `cargo clippy --workspace --all-targets -D warnings`, `cargo test --workspace` (2,955 passed, 0 failed), the same with `--no-default-features` (0 failed), the wasm build, `xtask closeout --check-schema`, `agent-reference --check`, `artifact-format-audit`, `browser-docs --check`, `validate_switch_conditions.py`, `test_current_docs`, `test_text_scaling.py`, `check_allherehtml.py`, site `npm test` (150 passed), frames `guion test` (75 passed).
