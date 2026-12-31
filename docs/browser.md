# Running Guion in a browser

Guion programs can run in a browser through WebAssembly. This page describes what ships: the two modules, the call that runs an artifact, the version a host checks first, the limits, and what the browser VM does not do. The limit table is generated from the code and checked by tests, so the numbers here are the numbers the module enforces. The protocol source, with the request and response JSON Schemas, is `docs/browser-wasm-abi/` in the source tree.

## The two modules

| Module | Role | Source |
|---|---|---|
| `guion_compiler.wasm` | Compiles one in-memory `.gu` file (at most 65,536 bytes, no project imports) into `.gub` artifact bytes. It is a convenience adapter for single-file pages such as the playground and is not part of the browser ABI. | `site/tools/wasm-compiler` |
| `guion_vm.wasm` | Runs a `.gub` artifact on the same instruction loop as the native runtime (`guion-vm-core`), through the browser ABI described here. Built from `crates/vm-wasm`. | `crates/vm-wasm` |

`site/tools/build-wasm.sh` builds both modules, and the data-terms checker `terms.gub` (`packages/terms` compiled by `guion build`, 460,234 bytes, for the page at `site/src/terms/`); it needs Binaryen's `wasm-opt` installed (`brew install binaryen`, or your distribution's `binaryen` package) and stops with a message naming it if it is missing. `guion_vm.wasm` is built with the `wasm-release` profile in the workspace `Cargo.toml` (the `release` profile with `strip = true`) and then `wasm-opt -Oz` from Binaryen, and is 7,945,154 bytes (format 115, with the JSON reader, the row writer, the text-cell reader, the HTML reader and the byte readers for binary files; 7,753,859 at format 114, with the frames array and text kernels, the rolling windows, ewm, calendar parts and order statistics; 7,616,057 at format 113, with the time zone rules, the LZ4 frame format and the CSV reader; 7,431,866 at format 112, with tasks, channels and `parallel_map` on one thread or on workers; 7,304,981 at format 109, 7,279,576 at format 108); when `vm-size-verification.md` was written, the same source built with the plain `release` profile was 8,606,875 bytes. `guion_compiler.wasm` gets the same two steps and is 883,264 bytes. The module includes the XML parser and every decoder of the WHATWG Encoding Standard, its Chinese, Japanese and Korean tables included, and from format 107 XChaCha20-Poly1305 sealing (`crypto_seal`, `crypto_open`) and strict DAG-CBOR decoding (`dagcbor_decode`), which run in the browser VM to the same bytes as native. The script records the Binaryen version in `wasm.build.json`. `vm-size-verification.md` has the candidates that were measured, the check that each gave the same answers, and their timings.

A page that already has a compiled artifact needs only `guion_vm.wasm`. You can produce an artifact with `guion build FILE.gu` on a machine and ship the bytes. The VM module has no imports: a host instantiates it with an empty import object.

## ABI version and negotiation

`guion_wasm_abi_version() -> u32` returns `(major << 16) | minor`. This module implements ABI 1.1 and returns `0x0001_0001`. ABI 1.1 is additive: a request that carries `abi` 1.0 behaves exactly as it did before. A host should call it first and refuse a major version it does not know. A module with no such export predates version discovery and offers only the legacy integer interface.

Every request carries an `abi` object, and the module accepts the versions it implements, 1.0 and 1.1: any other `major` or `minor` returns `E_ABI_VERSION`. The ABI version is independent of the `.gub` artifact format number; the artifact format is checked when the artifact is decoded.

## Running an artifact: `execute_artifact_v1`

```text
execute_artifact_v1(artifact_ptr: u32, artifact_len: u32,
                    request_ptr: u32, request_len: u32) -> u32
result_response_ptr() -> u32
result_response_len() -> u32
```

1. Allocate one input buffer for the artifact and one for the request with `allocate_input(len)`, write the bytes into the module's memory, and call `execute_artifact_v1`. A zero from `allocate_input` means the length was zero or too large, or a live-input limit below was reached.
2. The return value is `0` for `ok: true` and `1` for a structured error. In both cases the JSON response is at `result_response_ptr()` for `result_response_len()` bytes. Copy it before the next call. An ABI 1.1 request can also get `2`, meaning the run is waiting on a host call (see "Capabilities").
3. Release each input buffer with `release_input(ptr, len)`, using the exact pointer and length that `allocate_input` returned. A pointer or length that does not match a live buffer is `E_ABI_POINTER`.

The request:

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

`entry` names a function of the artifact (1 to 128 bytes); it does not have to be `main`. `arguments` are typed, tagged values: `Int` is a decimal string, `Float64` is 16 hexadecimal digits of IEEE-754 bits, `Bytes` is base64, and records, lists, maps, options, results and `Json` have their own tagged forms (see the SPEC). `capabilities` must be an empty array. `limits` is optional and may only lower the module's ceilings, with two explicit exceptions: the step budget (see "Raising the step budget") and the size ceilings (see "Raising the size ceilings"). Unknown request fields are rejected.

A success response:

```json
{"abi": {"major": 1, "minor": 0}, "ok": true,
 "value": {"type": "Text", "value": "..."}, "stdout": "", "steps": 12}
```

A failure has `ok: false`, a stable `code` and a readable `message`. A failure that comes from running the program (for example `R_STEP_LIMIT`) also carries `stdout` and `steps`. Branch on `code`, never on the text of `message`. The response JSON is the source of truth for a run; the legacy getters (`execute_artifact`, `result_output_ptr`, `result_return_value` and the rest) remain only for callers written before ABI 1.0 and return an `Int` result only.

Stable codes include `E_ABI_REQUEST`, `E_ABI_ARTIFACT`, `E_ABI_VERSION`, `E_ABI_ENTRY`, `E_ABI_VALUE`, `E_ABI_VALUE_UNSUPPORTED`, `E_ABI_LIMIT`, `E_ABI_POINTER`, `E_ABI_STATE` (ABI 1.1) and `E_CAPABILITY_UNSUPPORTED`, plus the VM's own runtime codes such as `R_CALL_ARITY`, `R_CALL_TYPE`, `R_EXPORT_UNKNOWN`, `R_STEP_LIMIT`, `R_HOST_UNSUPPORTED` and the host call codes (`R_HOST_CALL_DENIED`, `R_HOST_CALL_FAILED`, `R_HOST_CALL_NESTED`). Task, host-error and live native-resource values cannot cross the boundary and return `E_ABI_VALUE_UNSUPPORTED`.

## Limits

The effective limit of a run is the lowest of the request's `limits`, the module's ceiling and any limit embedded in the artifact.

<!-- browser-limits:begin (generated by `cargo xtask browser-docs --write`) -->

| Limit | Constant | Value | Past the limit |
|---|---|---:|---|
| Artifact (`.gub`) size | `MAX_ARTIFACT_BYTES` | 1,048,576 bytes | `E_ABI_LIMIT` |
| Request JSON (raising it takes `limits.allowRaisedSizes`) | `MAX_REQUEST_BYTES` | 262,144 bytes | `E_ABI_LIMIT` |
| Request JSON with `limits.allowRaisedSizes` (the hard ceiling; a request must opt in) | `MAX_RAISED_REQUEST_BYTES` | 8,388,608 bytes | `E_ABI_LIMIT` |
| Response JSON | `MAX_RESPONSE_BYTES` | 262,144 bytes | `E_ABI_LIMIT` |
| Response JSON with `limits.allowRaisedSizes` (the hard ceiling; a request must opt in) | `MAX_RAISED_RESPONSE_BYTES` | 8,388,608 bytes | `E_ABI_LIMIT` |
| Execution steps (a request may lower this; raising it takes the option below) | `MAX_BROWSER_STEPS` | 10,000 steps | `E_ABI_LIMIT` for a request above it, `R_STEP_LIMIT` when a run reaches it |
| Execution steps with `limits.allowRaisedSteps` (the hard ceiling; a request must opt in) | `MAX_RAISED_BROWSER_STEPS` | 50,000,000 steps | `E_ABI_LIMIT` for a request above it, `R_STEP_LIMIT` when a run reaches it |
| Captured output (a request may lower this, never raise it) | `MAX_OUTPUT_BYTES` | 65,536 bytes | `E_ABI_LIMIT` for a request above it, `R_OUTPUT_LIMIT` when a run reaches it |
| Error text kept by the legacy getters | `MAX_ERROR_BYTES` | 1,024 bytes | none; the text is cut at a character boundary |
| VM allocation per run | `MAX_BROWSER_ALLOCATION_BYTES` | 16,777,216 bytes | `R_ALLOCATION_LIMIT` |
| VM allocation per run with `limits.allowRaisedSizes` (the hard ceiling; a request must opt in) | `MAX_RAISED_BROWSER_ALLOCATION_BYTES` | 268,435,456 bytes | `R_ALLOCATION_LIMIT` |
| Live caller input buffers | `MAX_LIVE_INPUTS` | 16 buffers | `allocate_input` returns 0 |
| The largest single input buffer (room for a raised request; an artifact is still held to its own limit) | `MAX_INPUT_BUFFER_BYTES` | 8,388,608 bytes | `allocate_input` returns 0 |
| Live caller input bytes in total | `MAX_LIVE_INPUT_BYTES` | 9,437,184 bytes | `allocate_input` returns 0 |
| Recursive wire depth | `MAX_WIRE_DEPTH` | 64 levels | `E_ABI_LIMIT` |
| Wire value nodes | `MAX_WIRE_NODES` | 4,096 nodes | `E_ABI_LIMIT` |
| Wire value nodes with `limits.allowRaisedSizes` (the hard ceiling; a request must opt in) | `MAX_RAISED_WIRE_NODES` | 1,000,000 nodes | `E_ABI_LIMIT` |
| Items in one collection | `MAX_WIRE_COLLECTION_ITEMS` | 4,096 items | `E_ABI_LIMIT` |
| Items in one collection with `limits.allowRaisedSizes` (the hard ceiling; a request must opt in) | `MAX_RAISED_WIRE_COLLECTION_ITEMS` | 100,000 items | `E_ABI_LIMIT` |
| One text or bytes value | `MAX_WIRE_VALUE_BYTES` | 65,536 bytes | `E_ABI_LIMIT` |
| One text or bytes value with `limits.allowRaisedSizes` (the hard ceiling; a request must opt in) | `MAX_RAISED_WIRE_VALUE_BYTES` | 1,000,000 bytes | `E_ABI_LIMIT` |
| Integer digits | `MAX_WIRE_INTEGER_DIGITS` | 4,096 digits | `E_ABI_LIMIT` |

<!-- browser-limits:end -->

## Raising the step budget

The default ceiling is `MAX_BROWSER_STEPS` (10,000 steps), and a request cannot go above it by default. A page that runs a bigger program, such as checking a beacon receipt, opts in per run:

```json
"limits": {"steps": 100000, "allowRaisedSteps": true}
```

With `allowRaisedSteps: true` the request's `steps` may be up to `MAX_RAISED_BROWSER_STEPS` (50,000,000), a hard ceiling that the option never moves. Without the option, or with `false`, a `steps` above 10,000 is `E_ABI_LIMIT` exactly as before, and a run that reaches its budget stops with `R_STEP_LIMIT`. The option leaves every other ceiling alone: output, allocation, artifact size (1 MiB) and the request size are unchanged. It is an additive request field on ABI 1.0; a module built before it rejects the unknown field with `E_ABI_REQUEST`, and the page can retry with the default budget. Choose `steps` as the program's measured cost with headroom, not the ceiling.

## Raising the size ceilings

By default a request is at most `MAX_REQUEST_BYTES` (256 KiB) of JSON, a response at most `MAX_RESPONSE_BYTES` (256 KiB), one text or bytes value at most 64 KiB, one collection at most 4,096 items, the wire at most 4,096 nodes, and a run may allocate 16 MiB. A document passed in as program input does not fit. A page that runs a program over a whole document opts in per run:

```json
"limits": {"allowRaisedSizes": true}
```

With `allowRaisedSizes: true` the request and response JSON may each be up to 8 MiB (`MAX_RAISED_REQUEST_BYTES`, `MAX_RAISED_RESPONSE_BYTES`), the wire up to 1,000,000 nodes (`MAX_RAISED_WIRE_NODES`), one collection up to 100,000 items (`MAX_RAISED_WIRE_COLLECTION_ITEMS`), one text or bytes value up to 1,000,000 bytes (`MAX_RAISED_WIRE_VALUE_BYTES`), and the run may allocate up to 256 MiB (`MAX_RAISED_BROWSER_ALLOCATION_BYTES`). Those are hard ceilings the option never moves. The collection, value and allocation ceilings are the native VM's own defaults, so the browser never becomes looser than the VM: the VM's limits (and any the artifact embeds) keep applying when a value crosses the boundary, and the effective ceiling for a value is the lower of the two. In particular, one `Json` value is held to the VM's 1,000,000-byte limit for one text or JSON value (`R_TEXT_LIMIT`). Without the option, or with `false`, every size ceiling applies exactly as before, with the same codes and messages.

The option moves no other ceiling: steps (that is `allowRaisedSteps`, and the two compose), captured output, wire depth (64), integer digits, artifact size (1 MiB) and the number of live input buffers (16) are unchanged. One input buffer may be up to `MAX_INPUT_BUFFER_BYTES` (8 MiB) whether or not a request opts in, because a host allocates the request buffer before the module can read the request; an artifact is still refused above 1 MiB when it runs.

It is an additive request field on ABI 1.0. A module built before it rejects the unknown field with `E_ABI_REQUEST` when the request is within 256 KiB, and refuses a larger request with `E_ABI_LIMIT` (or `allocate_input` returns 0 above 1 MiB), so a page can find out with a small request and fall back to the default sizes.

Measured with `cargo test -p guion-vm-wasm --test document_sizes`, a stand-in workload: a find-and-replace program (an artifact of 67,844 bytes) takes a `Json` document of paragraphs and returns one edit per paragraph that holds the term, checked against the same replacement computed in Rust.

| Document | Option | Outcome | Request bytes | Response bytes | Steps |
|---|---|---|---:|---:|---:|
| Letter, 40 paragraphs (about 12 KB of text) | none | ok | 14,760 | 5,526 | 1,485 |
| Report, 1,500 paragraphs (about 600 KB) | none | `E_ABI_LIMIT` (request over 256 KiB) | 709,596 | 123 | - |
| Report | `allowRaisedSizes` | `R_STEP_LIMIT` at 10,000 steps | 709,619 | 230 | 10,000 |
| Report | `allowRaisedSizes` and `allowRaisedSteps` | ok | 709,660 | 227,227 | 54,517 |
| Book, 12,000 paragraphs (about 5 MB) | `allowRaisedSizes` and `allowRaisedSteps` | `R_TEXT_LIMIT`: the 5.9 MB `Json` value is over the VM's 1,000,000-byte limit, before a step | 5,945,160 | 141 | 0 |

A book-sized document passes every wire ceiling but not the VM's own limit on one value; pass it in parts (one `Json` or `Text` value per chapter, each within 1,000,000 bytes) rather than as one value.

## Beacon cryptography and JSON in the browser

The pure cryptography of `std:crypto` and `std:encoding` runs in the browser VM, on the same code as the native runtime, with the same results and error codes (a test runs one set of vectors through both and compares them). Computation needs no grant, and nothing is fetched: a page passes recorded data in as program input (typed `Text` and `Bytes` arguments).

| Available in the browser | Functions |
|---|---|
| Hashes | `crypto_sha256`, `crypto_sha512`, `crypto_sha3_512`, `crypto_sha1` |
| Signatures and certificates | `crypto_rsa_verify` (PKCS#1 v1.5 and PSS), `crypto_ecdsa_p256_verify`, `crypto_bls12381_verify_g1`, `crypto_x509_rsa_public_key`, `crypto_x509_verify_issued_by`, `crypto_pem_decode`, `crypto_ed25519_public_key`, `crypto_ed25519_sign` (the caller supplies the 32-byte seed), `crypto_ed25519_verify`, `crypto_tsa_request`, `crypto_tsa_response_token`, `crypto_tsa_verify` (RFC 3161 timestamps; the network round trip is the program's), `crypto_tsa_certificates` |
| Timelock (drand tlock, age format) | `crypto_tlock_decrypt`, `crypto_tlock_round`, `crypto_tlock_chain_hash`, `crypto_x509_dns_names`, `crypto_x509_validity`, and encryption through `native_crypto_tlock_encrypt` when the caller supplies the 48 bytes of randomness |
| Encoding | `dagcbor_encode`, `hex_encode`/`hex_decode`, `base64_*`, `bytes_xor_key` |
| Bit operations | `int_and`, `int_or`, `int_xor`, `int_shift_left`, `int_shift_right` on any `Int`, and `int_not`, `int_bit_length`, `int_bit_count`, `int_to_unsigned`, `int_to_signed`, `int_shift_right_logical`, `int_rotate_left`, `int_rotate_right` (format 111; counts and widths to 65536, `R_SHIFT_RANGE` and `R_INTEGER_LIMIT` as natively) |
| Frames text and HTML (format 115) | `native_text_parse_column` (text cells read as one typed column with the delimited-file reader's rules) and `native_html_parse` (a tolerant HTML tree as lists, with the full HTML5 character reference table) and `native_runtime_limit` (code 24: the run's own limits, which in the browser are the browser run's smaller ones) run in the browser VM to the same results as native; so do `native_bytes_gather` and `native_bytes_text_column` (codes 25 and 26: rows of fixed-width values and text between offsets, for the binary file readers) and `native_sas_expand` and `native_sas_pages` (codes 27 and 28: the compressed rows and the page walk of a SAS data set) and `native_f64_nonfinite_rows`, `native_bits_unpack`, `native_bits_pack` and `native_bytes_expand` (codes 29 to 35: NaN and infinity rows of float bytes, bits to flags and back, dictionary text laid end to end, and the float bytes with NaN and infinity zeroed); format 116 adds the ORC kernels `native_orc_rle_decode`, `native_orc_byte_rle_decode`, `native_orc_rle_encode`, `native_orc_byte_rle_encode`, `native_orc_bool_encode`, `native_orc_decimals_decode`, `native_orc_decimals_encode`, `native_orc_bloom_build`, `native_orc_decimals_range`, `native_orc_spread_i64` and `native_orc_spread_f64` (codes 36 to 46: the run-length, decimal and bloom filter streams of ORC files, and the values of a column with missing entries laid over every row), which run to the same results |
| Frames HDF5 filter kernels (format 116, codes 47 to 52) | `native_lzo_decompress`, `native_blosc_decompress`, `native_lzf_decompress`, `native_pickle_texts`, `native_lzo_compress` and `native_blosc_compress` (an LZO1X stream, a Blosc 1 chunk or Blosc 2 frame, an LZF stream and the texts of a pickled object array, each into exactly the stated size; an LZO1X stream and a Blosc 1 chunk written) run in the browser VM to the same results, the `Err` of damaged data included | | 
| Office texts (format 119, `Document` codes 10 to 12) | `office_text_read`, `office_text_write` and `office_text_losses` of `std:document` run in the browser VM to the same results and the same bytes |
| Frames Excel scans (format 118, codes 56 and 57) | `native_xlsx_sheet` (the cells of one `.xlsx` worksheet part as a dense grid) and `native_xlsx_shared_strings` run in the browser VM to the same results, errors and faults at the limits included |
| Frames XML rows (format 118, code 62) | `native_xml_rows` (the names and cell texts of the row elements of a parsed document) runs in the browser VM to the same results |
| Frames HTML table cells (format 118, code 63) | `native_html_table` (the cells of one table of a parsed page) runs in the browser VM to the same results |
| Frames Arrow text (format 118, code 64) | `native_arrow_text` (the offsets and bytes of a text column) runs in the browser VM to the same results |
| Frames text as offsets and bytes (format 118, code 65) | `native_packed_text` (the operations on a text column of mostly distinct texts) runs in the browser VM to the same results, on one thread |
| Frames column kernels (format 118, codes 58 to 61) | `native_moments`, `native_round_even`, `native_running_extreme` and `native_arrow_column` run in the browser VM to the same results |
| Time zones, timestamps and frames (format 113) | `time_local_datetime`, `time_zone_offset` (the bundled IANA rules, so the same answers as native), `time_parse_timestamps`, `parse_timestamp_with` (one reader, `%y %e %I %p %B %a %A %U %W %w %u %G %V %Z %c %x %X`), `format_instant_with`, `lz4_frame_compress`, `lz4_frame_decompress`, `csv_read_columns_bytes` (every reading option; the columns of a chunk are built on one thread). The file forms `csv_read_columns_with`, `csv_open_columns`, `csv_next_columns`, `parquet_row_groups`, `parquet_read_columns_groups`, `fs_write_bytes`, `sqlite_query_columns` and `sqlite_insert_columns` answer `R_HOST_UNSUPPORTED`, as `csv_read_columns` and the other Parquet functions do |
| Text case | `text_lower`, `text_upper` (Unicode default case mapping) |
| List toolkit | `list_slice`, `list_concat` (and `+` on lists), `list_reverse`, `list_contains`, `list_index_of`, `list_count`, `list_range`, `list_range_step`, `list_sum`, `list_min`, `list_max`, `list_argsort`, `list_take` (artifact format 92; the same results and errors as natively) |
| Integer radix | `int_to_text_radix`, `text_parse_int_radix` (radix 2 to 36, any size of `Int`) |
| HMAC | `crypto_hmac_sha256`, `crypto_verify_hmac_sha256` |
| Numbers and errors | `text_parse_int`, `text_parse_float`, the `file_error_*` and `http_error_*` accessors, `task_code`, `task_index`, `task_message` (a `TaskError` comes from `try_map_list`) |
| Lookups and data | `list_get`, `map_get`, `csv_encode`, `time_parse_date`, `time_parse_timestamp`, `time_format_utc`, `time_format_utc_date`, `time_zone_data_version`, `semver_parse`, `semver_compare`, `cli_parse` |
| Unicode | `text_casefold`, `text_collapse_whitespace`, `text_normalize` |
| Compression and formats | `gzip_compress`, `gzip_decompress`, `zlib_compress`, `zlib_decompress`, `gzip_compress_level`, `zlib_compress_level`, `deflate_compress`, `deflate_decompress`, `crc32`, `adler32`, `crc32_update`, `adler32_update`, `zlib_compress_with_dictionary`, `zlib_decompress_with_dictionary`, `deflate_compress_with_dictionary`, `deflate_decompress_with_dictionary`, `zip_list_bytes`, `zip_comment_bytes`, `zip_read_entry_bytes`, `zip_pack` (with their password and comment forms), `zstd_compress`, `zstd_decompress`, `snappy_compress`, `snappy_decompress`, `lz4_compress`, `lz4_decompress` (in memory), `yaml_parse`, the `toml_*` functions |
| HTTP responses | `http_response_text`, `http_response_json` (decoding a response a page already holds) |
| Processor cores | `core_count` answers 1 |
| JSON | `json_parse`, `json_stringify`, `json_stringify_pretty`, `json_stringify_ascii`, `json_stringify_with`, `json_reformat`, `json_keys_ordered`, `json_keys`, `json_keys_in_order`, `json_get`, `json_index`, `json_has`, `json_len`, `json_set`, `json_push`, the `json_as_*` and `json_try_*` accessors and the JSON constructors, with native limits and error codes; and the data-library projections `json_int_column`, `json_as_int_list`, `json_text_categories`, `json_text_categories_values`, `json_project_columns` and `json_stringify_pairs` |

Not available, and failing with `R_HOST_UNSUPPORTED` when reached: **random bytes** (`crypto_random_bytes`, `crypto_random_hex`, `crypto_random_base64url`) stay native-only. The wrapper `crypto_tlock_encrypt` draws its randomness with `crypto_random_bytes`, so it is not available in the browser; `crypto_tlock_decrypt` is. A page that must seal a file supplies randomness itself (from `crypto.getRandomValues`) to `native_crypto_tlock_encrypt(round, chain_hash, public_key, plaintext, randomness)`.

The beacon package (`packages/beacons`: drand, tlock, Twine/CURBy and NIST) checks a recorded receipt in the browser. One program that verifies a drand round, opens a tlock file, verifies a CURBy-Q pulse and verifies two NIST pulses with their precommitment chain, all from embedded data, was measured at **167,349 bytes** of artifact (limit 1 MiB) and **34,008 steps** (default budget 10,000), so it runs with `allowRaisedSteps` and a budget of 100,000 steps. `cargo test -p guion-vm-wasm --test crypto` runs it and records both numbers.

Ed25519 and RFC 3161 timestamps run in the browser on the same code as the native runtime. The test `browser_ed25519_and_tsa_match_native` runs 88 checks through the wasm ABI, native and browser, and against `guion-crypto` called directly: the five RFC 8032 section 7.1 vectors (public key, signature, verification, and a tampered signature), the twelve "Taming the Many EdDSAs" cases (only case 3 verifies), wrong lengths and a key that is not a point, timestamp requests with and without a nonce (`E_TSA_DIGEST`, `E_TSA_NONCE`), and 25 timestamp tokens: ten that verify (RSA with SHA-256, SHA-384 and SHA-512, PSS, ECDSA P-256 and P-384, ESS certificate ids v1 and v2, `accuracy`, a six-digit fraction), the `Ok(None)` cases (another digest or message, a SHA-256 imprint, a second TSA certificate, another issuer, a missing extended key usage, an expired certificate, an ESS certificate id mismatch or absence, a key of the wrong type), `E_TSA_ALG` for a SHA-1 signer, and `E_TSA_STATUS` for a refusal. They agree line for line, error codes included. Measured steps (a crypto call is one instruction however long the verification takes, so these are the program around it): `crypto_tsa_response_token` plus `crypto_tsa_verify` with the result matched into a `TsaToken` cost **194 steps**, mostly the `std:crypto` wrapper building the record; one `crypto_ed25519_verify` with its result matched costs **9 steps**; both are beyond decoding the inputs. The whole 88-check transcript is **11,495 steps** in a **306,674 byte** artifact, so it needs `allowRaisedSteps` (a page that makes one or two checks fits the default budget of 10,000).

New in the browser: `crypto_ed25519_public_key`, `crypto_ed25519_sign`, `crypto_ed25519_verify`, `crypto_tsa_request`, `crypto_tsa_response_token`, `crypto_tsa_verify` and `crypto_tsa_certificates`, plus the `TsaToken` record. `process_stop_requested` runs and is always false (a page has no signals). **Native only:** `sleep_ms` (a page cannot block; it returns `R_HOST_UNSUPPORTED`) and random bytes (`crypto_random_bytes`, so the 32-byte Ed25519 seed and the timestamp nonce are drawn natively or supplied by the page from `crypto.getRandomValues`). The network round trip of a timestamp request is the program's own and is not available either.

## Capabilities

Two parts: what an ABI 1.0 request gets, which has not changed, and what an ABI 1.1 request adds.

### ABI 1.0: no capabilities

ABI 1.0 grants no capabilities. `capabilities` must be `[]`; any other value returns `E_CAPABILITY_UNSUPPORTED` before the artifact runs, and a program that reaches a host function is `R_HOST_CALL_DENIED`. The browser VM runs the same instruction loop as the native runtime, but it has no host behind it. Computation, calls, records, lists, maps, text, JSON, the beacon cryptography above and `print` to standard output work. An operation that needs the host fails when it is reached with `R_HOST_UNSUPPORTED`, and the message names the operation (for example `host operation `ReadText` is not available in this environment`). The five classes of host operation that are always unavailable are:

1. filesystem (`read_text`, `fs_*`, file readers and writers)
2. network (HTTP, sockets, TLS)
3. database (SQLite)
4. clock (the current time and date)
5. process (running programs, standard error output, and the rest of the process surface)

Every operation the portable host does not implement fails the same way, and each one is listed below with its reason. Nothing else answers `R_HOST_UNSUPPORTED`: an operation that needs no host (numeric parsing, the error accessors, dates and versions, Unicode text, HMAC, gzip and zlib in memory, in-memory zip archives, YAML, TOML, the JSON projections) runs in the browser on the same code as the native runtime. A test (`cargo test -p guion-vm-wasm --test pure_ops`) runs each of those through both VMs and compares the results.

| Still unsupported | Operations (builtin names) | Why |
|---|---|---|
| Files | `read_text`, `write_text`, `write_text_atomic`, `read_bytes`, `write_bytes`, `file_open_lines`, `file_open_writer`, `xml_reader_file` and the line, CSV and Parquet readers (`csv_open`, `csv_read_columns`, `parquet_read_columns`, `parquet_schema`, `parquet_rows`, `parquet_read_columns_bytes`) and `parquet_write_columns`, the frames package's `native_file_create_piece` and `native_file_finish_piece` (format 116, codes 53 and 54) and `native_pickle_texts_range` (format 116, code 55), `fs_walk`, every `std:fs` (`fs_disk_usage`, `fs_free_space`, `fs_is_link` and `fs_make_link` included), `std:tar`, `std:compress` file function (`fs_*`, including `fs_confined_path`, which resolves symlinks) | A page has no filesystem. |
| Network | `http_get`, `http_request*`, `http_stream_*`, `std:net`, `std:tls` and the web server | A page has no sockets; use `fetch` and pass the bytes in as program input. `http_response_text` and `http_response_json` work on a response the program already holds. |
| Database | `sqlite_*` | SQLite opens a file. |
| Clock | `unix_time_ms`, `time_today_local` | There is no clock to read. Pass the time in as input. `sleep_ms` runs, on a virtual clock (see Tasks and parallel work below). |
| Randomness | `crypto_random_bytes` and the wrappers on it (`crypto_random_hex`, `crypto_random_base64url`, `crypto_tlock_encrypt`, `mime_new_message_id`) | No entropy source. Pass bytes in from `crypto.getRandomValues`. |
| RSA and P-256 private keys | `crypto_rsa_sign`, `crypto_ecdsa_p256_sign`, `crypto_rsa_public_key`, `crypto_ecdsa_p256_public_key` (format 119), and `std:jwt` with an RSA or P-256 private key | The arithmetic is done by `ring`, which is not in the browser VM. Verifying with public keys runs, and so does Ed25519 signing. |
| Process | `args`, `args_from`, `env`, standard input (`stdin_read_line`, `stdin_read_all`), standard error (`eprint`), `process_run`, `process_start` and its readers and writers, `process_pid`, `process_signal_poll` | A page has no command line, environment, standard streams or child processes. `process_stop_requested` runs and is false, and `core_count` is 1. |
| Logging | `log_append`, `log_default_level` | The log is a file whose level comes from `guion.toml`, which a page does not have. |
| Python | calls into Python (`python-interop`) | There is no Python in a page. |

`std:html`, `std:vcard`, `std:calendar` (reading and writing), `resolve_local` and the date functions of `std:time` need no host and run in the browser VM.

`std:xml` (all but `xml_reader_file`), the text encodings of `std:encoding` and `std:mime` (all but `mime_new_message_id`) need no host and run in the browser VM to the same results as native; a test compares the two.

The module does not inherit permissions from `guion.toml` or the command line, and nothing is skipped silently. A host function (below) does not make any row of this table work: answering `app:fetch` does not make `read_text` available. One difference in the operations that do run: `gzip_decompress` and `zlib_decompress` stop at the smaller of `max_output` and the run's allocation limit (`MAX_BROWSER_ALLOCATION_BYTES`), where the native runtime uses `[runtime] decompress_limit_bytes`; both fail with `E_COMPRESS_LIMIT`.

### ABI 1.1: host functions the page answers

An ABI 1.1 request (`"abi": {"major": 1, "minor": 1}`) may list `namespace:function` names in `capabilities`: at most 64, each at most 128 bytes, no duplicates, or the request is `E_ABI_REQUEST`. These are the host functions the page will answer. A program declares one with `extern host "namespace:function" fn name(...) -> Type`; the full description is [host-functions.md](host-functions.md). Guion defines no host function names; each page defines its own. Nothing else about the module changes: it still has no imports.

- A call to a listed name pauses the run. `execute_artifact_v1` returns `2`, and the response is `{"abi": {"major": 1, "minor": 1}, "pending": {"id": 1, "call": "ns:fn", "arguments": [...], "stdout": "...", "steps": 123}}`. The arguments use the wire encoding of request arguments, under the same ceilings.
- The page answers with `resume_artifact_v1(ptr, len) -> u32`, from a buffer made by `allocate_input` holding `{"id": n, "result": <wire value>}` or `{"id": n, "error": {"message": "..."}}`. It returns `0`, `1` or `2` again, with a response as above. An `error` ends the run with `R_HOST_CALL_FAILED` and the page's message.
- `cancel_artifact_v1()` drops a waiting run, and is safe to call when none is waiting. One run waits per module instance.
- A call to a name that is not listed is `R_HOST_CALL_DENIED`, and the run does not pause.
- `resume_artifact_v1` with nothing waiting, or with an `id` that is not the waiting one, is `E_ABI_STATE`, as is `execute_artifact_v1` while a run waits (the legacy `execute_artifact` returns 1 with its error text set); the waiting run is kept. An answer that does not decode is `E_ABI_VALUE` and an answer of the wrong type is `R_CALL_TYPE`; each ends the run.
- A pending call made from inside a callback (`map_list`, a sort key) cannot pause, and is `R_HOST_CALL_NESTED`.
- Output and the step count are cumulative across pauses, and the step and output ceilings apply to the whole run.
- An ABI 1.0 request to the same module behaves exactly as before.

The playground loader wraps this loop as `runWithHost(modules, artifact, limits, call, hostFunctions)`, where `hostFunctions` maps names to functions that may return promises. The request, pending and resume shapes are in the SPEC, with their JSON Schemas, in the source tree.

## What the browser VM does not have

- **No DOM.** A Guion program cannot read or change the page. The host page reads the response and does the drawing.
- **No events.** There are no callbacks, timers or listeners inside the module. A run is one call from entry to result; with ABI 1.1 it can wait on the page between host calls, and the page may await a timer meanwhile.
- **No JavaScript imports.** The module declares no imports; it cannot call into the page. A page that wants to answer a function does so through `resume_artifact_v1`, not through an import.
- **No in-browser grants of operations.** There is no way to grant a file root, a network host or a clock from the page. On ABI 1.0 a non-empty `capabilities` list is an error; on ABI 1.1 it lists host functions the page answers, not operations of the VM.
- **No threads, so tasks run one at a time.** `parallel_map`, `try_parallel_map`, `together:` blocks, `start` and `wait`, channels and `first_ready` all run, on one thread, with the native results, errors, error codes, output order and charges (see Tasks and parallel work below). Everything else that takes a function runs: `map_list`, `try_map_list`, `filter_list`, `fold_list`, `any_list` and `all_list` (all `HigherOrder`) accept closures that capture variables, and `sort` (`SortNatural`), `sort_by` (`SortByKey`, or `SortBy` with a comparator), `sort_by_int_key` (`SortByIntKey`) and `merge_sorted_by_int_key` (`MergeSortedByIntKey`) order values exactly as the native runtime does, with the same instruction and allocation charges. As natively, a sort takes a named function or a closure, the captured values going before the item.
- **No source compilation in the ABI.** The VM runs artifacts only. Compiling source in the browser is the separate `guion_compiler.wasm` adapter above.
- **No persistence.** Nothing survives between calls except what the host keeps itself.

## Tasks and parallel work on one thread

`together:`, `start`, `wait` and `wait_within`, `channel`, `send`, `receive` and `close`, `first_ready` and `first_value`, `parallel_map` and `try_parallel_map` run in the browser VM, with no thread and no JavaScript. The native runtime runs a task on an operating system thread; the browser VM keeps its call stack and runs it cooperatively. A task runs when the program is waiting (in `wait`, `receive`, `send` on a full channel, `first_ready`, `sleep_ms`), one task at a time, in the order they were started, until it finishes or itself has to wait. The programs of the native concurrency tests give the same transcripts, error codes and instruction counts in both (`crates/vm-wasm/tests/concurrency.rs`).

- **Same as native.** Results, errors and their codes (`R_TASK_INVALID`, `R_START_OUTSIDE_TOGETHER`, `R_PARALLEL_LIMIT`, `R_CHANNEL_CAPACITY`, `R_CHANNEL_CLOSED`, `R_DEADLINE`, `R_SLEEP_RANGE`); a task's output appears where it is waited for; a task not waited for is dropped when its block ends; `parallel_map` and `try_parallel_map` count items against the allocation and instruction limits in index order (known issue 51), so a failure names the same item and the same charges are made.
- **Virtual time.** Nothing waits for real time. The clock moves only when every task is waiting and a deadline is pending, and then straight to the earliest one, so `sleep_ms(800)` returns at once and `wait_within(task, 100)` on a task that sleeps 800 gives `R_DEADLINE` as it does natively. Computing takes no virtual time. The one place compute is timed is an item of `try_parallel_map` with `each_ms` or `all_ms`: a millisecond is 100,000 instructions there (`STEPS_PER_MS`), so a busy item is cut off at its limit with `R_DEADLINE`. A plain `wait_within` cannot interrupt a task that is only computing; the task runs until it waits or ends.
- **`R_DEADLOCK`.** If every task is waiting and nothing can wake one (a `receive` on a channel nobody will send to or close), the browser VM stops with `R_DEADLOCK`. The native runtime waits for ever in that case; this is the one place the browser reports where native hangs.
- **Limits.** At most 64 tasks in a `together:` block and 64 workers in a `parallel_map` call (`R_PARALLEL_LIMIT`; native allows the machine's limit, 64 by default). A call that waits cannot be made from inside a `map_list` or sort-key callback run by a task's own call stack: it is `R_HOST_CALL_NESTED`, as a host call is (known issue 53).
- **Items that print.** An item's output goes where the call's own output would, in index order, as in native's exact path. The browser does not run an item twice, so the effect-free test native applies is not needed.

### Web Workers

When the page is cross-origin isolated (`crossOriginIsolated`) and offers Web Workers, the VM's own `parallel_map` and `try_parallel_map` can run their items on them. The run asks for it by listing the host function `guion:parallel_map` in `capabilities` (ABI 1.1; `parallelMapHost` in `site/src/playground/parallel.mjs` is the page's answer, and `runWithHost` sends the name when it is in `hostFunctions`). A call then **pauses the run** as a host call does, when all of this holds:

- the item function cannot reach an outside effect (the check behind known issue 51) and does not sleep or wait on a task or channel;
- the call is not inside a task, a `map_list` or sort-key callback or another `parallel_map` item (a run can pause only from its top-level call stack, as with known issue 53);
- there are at least two items, no `each_ms` or `all_ms` (those are timed in virtual time, which workers do not share), and every item and captured value can cross the wire (no function value, task, channel or native resource).

Anything else runs on one thread as above. At the pause the page gets one Text argument, a JSON document with the function, the values it captured, the items, the instruction and allocation allowance the call may use and the VM's limits. Each item runs in a worker's own VM instance (`execute_item_v1`, one per worker, nothing shared, values copied by message) against the whole allowance, and the page answers with one Text: a JSON array with each item's result or error, its output, its instruction count and how far its allocation went. The VM then combines the items **in index order**, exactly as it combines items it runs itself (known issue 51): an item's outcome stands when it fits what the items before it left (its instructions, its peak allocation plus the floor the call keeps back, and no limit fault); the first item that does not fit, and every item after it, run on the VM's thread, so the values, errors, first failure by index, output order, `steps` and allocation charges are the same as without workers. An answer that cannot be used (the page throws, the array is short, an item the worker could not encode) is handled the same way. `crates/vm-wasm/tests/offload.rs` and `crates/vm-core/tests/portable_execution.rs` run this against the cooperative path, including faults, instruction budgets that run out midway and allocation limits that the items cross together; `site/tests/playground.test.mjs` does it through real worker threads.

The pause is a pending host call named `guion:parallel_map`; no field of the ABI 1.1 JSON changes, and `execute_item_v1(artifact_ptr, artifact_len, request_ptr, request_len)` is a new export that a worker calls, with its answer at `result_response_ptr/len`. A page that does not list the name sees nothing new.

`runItemsParallel` and `runItemsSequentially` in the same file are the page-side tool for a list and a pure entry point of the page's own choosing (one `entry(item)` per item, outcomes in index order); `whole` turns them into `parallel_map`'s outcome.

Why not shared memory: a wasm module can share memory between threads only when built with atomics, and the precompiled standard library of the stable toolchain (Rust 1.97.1) lacks them, so the build fails at link time with `rust-lld: error: --shared-memory is disallowed by std-...rcgu.o because it was not compiled with 'atomics' or 'bulk-memory' features.` (command: `RUSTFLAGS="-C target-feature=+atomics,+bulk-memory,+mutable-globals -C link-arg=--shared-memory -C link-arg=--max-memory=1073741824 -C link-arg=--import-memory" cargo build -p guion-vm-wasm --target wasm32-unknown-unknown --release`). On the installed nightly (`nightly-2026-10-15`, rust-src present) the same flags with `cargo +nightly-2026-10-15 build -Zbuild-std=std,panic_abort -p guion-vm-wasm --target wasm32-unknown-unknown --release` build, 8,811,601 bytes, and the module imports a shared `env.memory` (1,073,741,824 bytes at most); it needs network access once, to fetch the standard library's own dependencies, which `--offline` refuses. That module has no thread start-up (thread-local storage set-up, a worker per thread) and Guion does not use it: the browser build stays on stable, with one VM per worker and no shared memory.

## Checking the claims

`cargo test -p guion-vm-wasm --test browser_docs` asserts the ABI version, every number in the limit table, the host-operation statements and the function-value statement above against the code. `cargo xtask browser-docs --check` (also run by `cargo xtask agent-reference --check`) fails when the table differs from the constants, and `cargo xtask browser-docs --write` regenerates it.
