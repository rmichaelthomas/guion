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
