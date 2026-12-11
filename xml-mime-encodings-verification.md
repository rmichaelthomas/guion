# std:xml, std:mime and text encodings: verification

Branch `feat/xml-mime-encodings`, from `main` at `ab463cd` (release 0.13.0). Artifact format 105.

## Decisions (Claude's; unratified)

The build prompt's choices marked [Claude's choice], then every point where the build had to choose. None has been reviewed by the owner.

| # | Decision | Resolution made in the build |
|---|---|---|
| P1 | No new third-party crate for XML, MIME or encodings | As written: `crates/xml` (`guion-xml`) and `crates/encodings` (`guion-encodings`) have no dependencies. |
| P2 | XML as a Rust crate with a thin `.gu` module | As written: `Op::Xml`, tag 254 group 6, 33 function codes; `std:xml` wraps them. |
| P3 | Decode everything the WHATWG Encoding Standard names; encode UTF-8 only | As written: `Op::Charset`, tag 254 group 7. |
| P4 | `std:mime` written in Guion | As written; nothing moved to Rust. The two speed fixes found while testing the hostile inputs were a window kept across near misses in `mm_split` (Guion) and an ASCII-run fast path in the single-byte decoders (Rust, all callers). |
| B1 | How the encoding tables are produced | `crates/encodings/build.rs` generates them at build time from the vendored index files; `tests/indexes.rs` checks every pointer of every table against the files, so no generated file is checked in. |
| B2 | Byte order marks | Removed only when they match the named encoding (UTF-8, UTF-16LE, UTF-16BE); no other sniffing. |
| B3 | The standard's `replacement` encoding | `E_ENCODING_UNAVAILABLE`, because the standard never decodes text in it. |
| B4 | The Chinese, Japanese and Korean tables in the browser module | Kept: `scripts/verify-vm-size.sh check` passes with them (guion_vm.wasm 6,892,782 to 7,248,616 bytes) and no budget was raised, so §4's fallback (compiling them out of wasm32) was not needed. |
| B5 | `iso-8859-1`, `us-ascii` | Read as windows-1252, as the standard says (in XML declarations and mail charsets too). |
| B6 | Namespace declarations in the tree | Exposed as attributes in `http://www.w3.org/2000/xmlns/`, read-only (`E_XML_EDIT`). |
| B7 | A removed or unknown node id | Reads as nothing (empty kind, name, text, list; `xml_parent` none); an edit through it is `E_XML_NODE`. |
| B8 | `xml_new` | Returns `Result` (the root name is checked), unlike the prompt's sketch. |
| B9 | Escaping new text | `&`, `<`, `>` and a carriage return as `&#13;` (so a CR survives a parse); new attribute values also escape the quote, tab, CR and LF. |
| B10 | Editing an attribute | Keeps its place and its quote character; the rest of the start tag is kept as written. |
| B11 | `xml_skip` | After a start event, reads on to just past the matching end; elsewhere it does nothing. |
| B12 | What the stream reports | Not the declaration, the DOCTYPE or whitespace outside the root; comments and instructions there are reported. The end is an `eof` event. |
| B13 | Writer output | An element with no content is written `<a/>`; no newline is added at the end. |
| B14 | XML default limits | 1 GiB input, depth 512, 1,024 attributes, 4,096-byte names, 16 MiB text, 10,000,000 nodes; capped by `[runtime] decompress_limit_bytes` and `[runtime] max_text_bytes`. |
| B15 | A DOCTYPE with no internal subset | Skipped; its external identifier is never read. |
| B16 | `xml_reader_file` | Built on the existing `FsOpReadRange` in 1 MiB blocks fed to the reader (`XmlFeed`), so it needs `filesystem.read` and nothing else, and no XML instruction touches a host. |
| B17 | Office corpus | Fourteen files: four fixtures (openpyxl, XlsxWriter, pandoc) and ten made on 2026-12-11 with LibreOffice 26.8.3.1 and pandoc 3.9.0.2 (`evaluation/development/xml/office/README.md`). |
| B18 | `MimeDraft.from` | Named `from_address`: `from` is a reserved word. |
| B19 | `content_id` | Stored without angle brackets; `inline_id` is given the same way. |
| B20 | A message/rfc822 part's body | The message it holds, as written (it can be saved as .eml); the held message's parts follow it in `parts`. |
| B21 | Mail default limits | 104,857,600 bytes, 1,000 headers, 262,144-byte header, 10,000 parts, depth 64. |
| B22 | Defect codes | Eleven: `bare_lf`, `no_header_separator`, `continuation_without_header`, `8bit_header`, `no_boundary_parameter`, `repeated_boundary_parameter`, `no_start_boundary`, `no_closing_boundary`, `unknown_transfer_encoding`, `invalid_base64`, `unknown_charset`. |
| B23 | Mail charsets | WHATWG semantics; this is where most listed CPython differences come from (`evaluation/development/mime/differences.txt`). |
| B24 | A group in an address list | One entry for the group itself (address "", group set) followed by its members with `group` set. |
| B25 | Line endings of bodies | Kept as written; `mime_build` writes text bodies with CRLF. |
| B26 | How `mime_parse` holds a message | Bounded windows of the bytes (from 512 bytes, doubling to at most 1 MiB) viewed through the x-user-defined decoder, never one Text, because Guion's text ceiling is 16 MiB by default and there is no way to read `[runtime] max_text_bytes` from Guion. |
| B27 | `mime_attachments` | Every leaf part that is neither chosen body and is not inside a message/rfc822 part (that part itself is listed). |
| B28 | Builder boundaries and words | Boundaries `=_guion_mixed`, `=_guion_alternative`, `=_guion_related` (they cannot occur in base64 or quoted-printable bodies); header text as B words of at most 45 bytes. |
| B29 | Recipients | At least one in to, cc or bcc, else `E_MIME_DRAFT`. |
| B30 | Message ids | Must be `<left@right>`; `mime_new_message_id` uses `crypto_random_hex(16)`, which needs no grant but is native-only in the browser. |
| B31 | The depth check in mime_parse | Made when a multipart is about to be split, not only when a part is visited, so 100,000 nested multiparts stop after 65 splits. |
| B32 | Conformance inventory | `xtask`'s enum reader now skips comment lines, so a documented `Op` variant is read by its name; `Xml` and `Charset` are in `language/conformance/manifest.json`. |
| B33 | Agent reference cap | Raised from 196 to 208 KiB for the new modules, as for every earlier format. |
| B34 | The source-run cache key | Each standard-library and package root is identified by its file names and sizes, not by hashing every file on every run; the contents of the files the program reads are still hashed (the source-graph digest). Found because the larger standard library made hello world slower than on main (F1). |

Generated by `scripts/verify-xml-mime-encodings.sh` on 2026-12-11 at commit 44194612, on Apple M1 Pro, 27.0.1, load 7.76 7.53 9.23.

## A. XML

| # | Check | Result |
|---|---|---|
| A1 | W3C conformance suite (2013-09-23): xmlconf cases: 2585; not-wf refused by a well-formedness check: 386; not-wf refused for an internal DTD subset: 565; well-formed parsed, rendered byte-identical: 71; well-formed parsed, non-UTF-8 source rendered as UTF-8 to the same tree: 2; panics: 0; failures: 0;  | PASS |
| A2 | office differential with ElementTree, byte-identical render, one-attribute edit: office parts compared with ElementTree and round-tripped: 245; parts with one attribute edited: 233 | PASS |
| A3 | guion-xml unit and tree tests (round trip, edits, stream, writer, limits) | PASS |
| A4 | std:xml through the CLI: tree, every XML error code, hostile inputs (billion laughs, external entity, depth, name and text limits), stream, file reader, writer, declared encodings, effects, format | PASS |

## B. Encodings

| # | Check | Result |
|---|---|---|
| B1 | every pointer of every index file decodes to the code point the file gives; the label table is the standard's encodings.json; UTF-8 maximal subparts, UTF-16LE/BE, ISO-2022-JP states, gb18030 ranges, x-user-defined and replacement follow the algorithms; every split point of every decoder agrees with one-shot decoding | PASS |
| B2 | labels, strict offsets and quoted-printable (2,000 random round trips, soft breaks, lower-case hex, trailing whitespace, 76-character lines) | PASS |
| B3 | the browser VM decodes and runs std:xml, std:encoding and std:mime to the same transcript as native | PASS |

## C. Mail

| # | Check | Result |
|---|---|---|
| C1 | corpus differential with CPython 3.14.8 email (policy.default): messages: 233; agree on every fact: 211; listed differences: 29; unlisted: 0; stale list entries: 0 | PASS |
| C2 | every defect-* message names its defect code; no corpus message is refused | PASS |
| C3 | 1,000 drafts: mime_parse(mime_build(draft)) gives the draft's fields; CPython reads every built message with no defect | PASS |
| C4 | hostile inputs end within limits: nested: `error E_MIME_LIMIT max_depth (64) exceeded` (1 s); header: `error E_MIME_LIMIT max_header_bytes (262144) exceeded` (0 s); unclosed: `parsed 4001 no_closing_boundary subject 0` (1 s); words: `parsed 1  subject 30243` (0 s); | PASS |
| C5 | E_MIME_DRAFT refusals (injection, bad address, no recipient, reserved header) and E_MIME_PARSE / E_MIME_LIMIT only where documented | PASS |
| C6 | speed (a report, not a gate): guion mime_parse: 28.6 ms per corpus pass (3.6 MB/s);cpython message_from_bytes + decoding: 55.3 ms per corpus pass (1.9 MB/s);guion / cpython (parse + decoding): 0.52x the time; load 6.85 7.59 9.53 | INFO |

## D. Invariants 1 to 8

| # | Check | Result |
|---|---|---|
| D1 | surface-diff against language/surface-0.4.0.json: surface is additions only (234 added) | PASS |
| D2 | every new native is in the runtime, the signatures and the browser module, gated on format 105 (older formats still load): 37 new natives called from xml.gu, mime.gu and encoding.gu; all in builtin-signatures.json: True | PASS |
| D3 | every new error code is in non-test source, in a test and in docs/reference.md (table below) | PASS |
| D4 | no allocation sized by a declared value: 12 preallocations in guion-xml, guion-encodings and xml_host, each sized by bytes or items already read (target/verify-xml-mime/alloc.txt); limits checked before the work (A4, C4); std:mime preallocates nothing | PASS |
| D5 | grants: std:mime and the XML stream need none, xml_reader_file only filesystem.read; inspect on both examples shows only output.write and the file read | PASS |
| D6 | byte-for-byte render holds for every office part (office parts compared with ElementTree and round-tripped: 245) | PASS |
| D7 | git diff main -- language/stdlib/http_body.gu is empty | PASS |
| D8 | tests compare formats against Artifact::CURRENT_VERSION (cargo xtask artifact-format-audit) | PASS |

### Error codes (invariant 3)

Each code was searched in the non-test source (`crates/**/src` outside `#[cfg(test)]`, `language/stdlib`), the integration tests (`crates/**/tests`) and `docs/reference.md` (occurrences).

| Code | Non-test source | Test | reference.md |
|---|---|---|---:|
| `E_XML_PARSE` | `stdlib/xml.gu`, `vm-core/src/xml_host.rs`, `xml/src/error.rs` | `cli/tests/stdlib_xml.rs`, `vm-wasm/tests/pure_ops.rs`, `xml/tests/tree.rs` | 1 |
| `E_XML_ENCODING` | `stdlib/xml.gu`, `xml/src/error.rs` | `cli/tests/stdlib_xml.rs`, `xml/tests/tree.rs` | 1 |
| `E_XML_DOCTYPE` | `stdlib/xml.gu`, `xml/src/error.rs`, `xml/src/lib.rs` | `cli/tests/stdlib_xml.rs`, `vm-wasm/tests/pure_ops.rs`, `xml/tests/tree.rs` | 1 |
| `E_XML_NAMESPACE` | `stdlib/xml.gu`, `xml/src/error.rs` | `cli/tests/stdlib_xml.rs`, `xml/tests/tree.rs` | 1 |
| `E_XML_LIMIT` | `stdlib/xml.gu`, `vm-core/src/xml_host.rs`, `xml/src/error.rs` | `cli/tests/stdlib_xml.rs`, `xml/tests/tree.rs` | 1 |
| `E_XML_NODE` | `stdlib/xml.gu`, `xml/src/error.rs` | `cli/tests/stdlib_xml.rs`, `xml/tests/tree.rs` | 1 |
| `E_XML_EDIT` | `stdlib/xml.gu`, `xml/src/error.rs` | `cli/tests/stdlib_xml.rs`, `xml/tests/tree.rs` | 1 |
| `E_XML_WRITE` | `stdlib/xml.gu`, `xml/src/error.rs` | `cli/tests/stdlib_xml.rs`, `xml/tests/tree.rs` | 1 |
| `E_ENCODING_LABEL` | `stdlib/encoding.gu`, `vm-core/src/xml_host.rs` | `cli/tests/stdlib_xml.rs`, `vm-wasm/tests/pure_ops.rs` | 1 |
| `E_ENCODING_INVALID` | `stdlib/encoding.gu`, `vm-core/src/xml_host.rs` | `cli/tests/stdlib_xml.rs`, `vm-wasm/tests/pure_ops.rs` | 1 |
| `E_ENCODING_UNAVAILABLE` | `stdlib/encoding.gu`, `vm-core/src/xml_host.rs` | `cli/tests/stdlib_xml.rs` | 1 |
| `E_MIME_PARSE` | `stdlib/mime.gu` | `cli/tests/stdlib_mime.rs` | 2 |
| `E_MIME_LIMIT` | `stdlib/mime.gu` | `cli/tests/stdlib_mime.rs` | 1 |
| `E_MIME_DRAFT` | `stdlib/mime.gu` | `cli/tests/stdlib_mime.rs` | 1 |

all found

## E. Measurements (report only; nothing in the runtime was changed for them)

### E1. iOS

- `rustup target add aarch64-apple-ios aarch64-apple-ios-sim`: exit 0
- `cargo build --release --locked -p guion-vm-core --target aarch64-apple-ios`: exit 0
- `cargo build --release --locked -p guion-runtime --target aarch64-apple-ios`: exit 0
- `cargo build --release --locked -p guion-runtime --example enter_per_keystroke --target aarch64-apple-ios`: failed; first error: error: linking with `cc` failed: exit status: 1

Further, run by hand on 2026-12-11 (the script does not boot a simulator): a scratch crate outside the repository that depends only on `crates/vm-wasm` (the browser VM, which is `guion-vm-core`'s interpreter with no JIT and no C library) builds for `aarch64-apple-ios` and `aarch64-apple-ios-sim`. In the iPhone 17 Pro simulator (iOS 27.1), `xcrun simctl spawn` ran it on `language/examples/mime_message.gub` (495,014 bytes): `ok: true`, the output identical to `guion run`, 36,923 steps; the first call 31.2 ms, then 50 more with median 15.5 ms and worst 592.8 ms, because that ABI loads and verifies the artifact on every call.

**Finding.** Can a Guion program run inside an iOS app today? Yes, but only through the browser VM's interface, not the embedding runtime. `guion-vm-core` and `guion-runtime` compile for iOS. A binary that links `guion-runtime` does not: its build script builds the vendored libical with CMake for the host, so `libical.a` is a macOS library and the iOS link fails (`building for 'iOS', but linking in object file (...icalderivedproperty.c.o) built for 'macOS'`). There is no build feature that leaves out the native code backend: Cranelift is always compiled in, and `Runtime::vm_only()` is a run-time switch, which never creates a JIT module, so on a device it would need no executable memory. What runs today is `guion-vm-wasm` linked as a static Rust library and called through `execute_artifact_request`. That path has the interpreter alone; no files, network, clock or randomness; host functions only through the ABI 1.1 pause-and-resume loop; and the artifact is reloaded on every call. What stands in the way of the full runtime is the libical build (it needs CMake's iOS toolchain settings, or `std:calendar` left out on iOS). Not tested: a physical device, where the no-JIT rule is enforced; the simulator does not enforce it.

### E2. Entering Guion once per keystroke (`crates/runtime/examples/enter_per_keystroke.rs`)

On Apple M1 Pro, 27.0.1, load 7.76 7.53 9.23.

calls per shape: 100000; one loaded instance per row; times in microseconds
| shape | mode | median | p99 | worst | total (s) |
|---|---|---|---|---|---|
| a | machine code on | 0.29 | 0.38 | 2901.42 | 0.031 |
| a | interpreter only | 0.25 | 0.29 | 93.25 | 0.026 |
| b | machine code on | 13.42 | 24.54 | 1418.12 | 1.365 |
| b | interpreter only | 10.21 | 20.21 | 86.46 | 1.081 |
| c | machine code on | 14.21 | 23.71 | 1273.83 | 1.439 |
| c | interpreter only | 10.83 | 16.71 | 404.75 | 1.084 |

**Finding.** An embedder can keep a program loaded and call one function in it repeatedly: `Runtime::load` gives an `Instance`, and `Instance::invoke(name, args)` can be called any number of times. No whole program runs per call. A call that returns its argument costs about a quarter of a microsecond at the median. Inserting a character into a 100,000-character Text costs about 10 to 13 µs; that is the two copies of the text the insertion makes, not the call. One host call adds well under a microsecond. With machine code on, the first call compiles the program, which is the worst case of about 1.4 to 3 ms. After that, `insert` runs as machine code but is no faster than the interpreter: its median is 13.1 µs against 10.1. `insert_and_tell` is not compiled at all (`guion inspect --speed`: `unsupported_types_or_control_flow`), so it runs on the interpreter in both columns. The 99th percentile stays under 25 µs for every shape, well inside a 16 ms frame.

## F. Baseline

Before: `feat-xml-mime-encodings-benchmarks-pre.md` (main at ab463cd). After: `feat-xml-mime-encodings-benchmarks-post.md` and the runs below.

outside-check run 1:

```
     Running `target/debug/xtask outside-check`
hello world                      median       5.2 ms  (7 reps)
guion     5000 rows            median      36.9 ms
python    5000 rows            median      32.3 ms
guion   200000 rows            median     456.5 ms
python  200000 rows            median     338.3 ms
hello world: 5.2 ms against baseline 6.1 ms (-14.8%)
JSONL summary, 200000 rows, Guion: 456.5 ms against baseline 420.6 ms (+8.5%)
JSONL summary, 5000 rows, Guion: 36.9 ms against baseline 23.1 ms (+59.7%)
outside-check failed
exit 1
```

outside-check run 2:

```
     Running `target/debug/xtask outside-check`
hello world                      median       6.5 ms  (7 reps)
guion     5000 rows            median      36.1 ms
python    5000 rows            median      32.1 ms
guion   200000 rows            median     454.0 ms
python  200000 rows            median     335.6 ms
hello world: 6.5 ms against baseline 6.1 ms (+6.6%)
JSONL summary, 200000 rows, Guion: 454.0 ms against baseline 420.6 ms (+7.9%)
JSONL summary, 5000 rows, Guion: 36.1 ms against baseline 23.1 ms (+56.3%)
outside-check failed
exit 1
```

Main and this branch alternately (side, hello ms, 5000 rows ms, 200000 rows ms, output identical):

```
main 6.5 37.7 454.3 True
branch 6.2 35.7 451.7 True
main 7.8 37.8 454.9 True
branch 6.7 35.7 452.4 True
main 7.5 37.7 455.6 True
branch 5.0 37.4 453.9 True
```

- F1: outside-check is over baseline-0.2.0 for main too on this machine (load above); main and this branch alternately, medians of 3: hello world 6.2 ms against main 7.5 ms (-17.3%); 5000 rows 35.7 ms against main 37.7 ms (-5.3%); 200000 rows 452.4 ms against main 454.9 ms (-0.5%); output identical: True: **PASS**
- F2: scripts/verify-vm-size.sh check: guion_vm.wasm committed at base: 6892782 bytes; built from this tree as release (C0): 8606875 bytes; shipped: 7248616 bytes: **PASS**

## Not run, or not complete

- The GitHub Actions workflows were not run from here (the CI run on the pull request is the first). The speed gate was not run on a GitHub runner.
- A physical iOS device: none was attached. The simulator run in E1 was done by hand and is not repeated by the script.
- The Python acceptance tests (`evaluation/tests`) run under `python-interop`; their result is recorded in the pull request, not by this script.
- Miri and the release-target matrices were not run.

