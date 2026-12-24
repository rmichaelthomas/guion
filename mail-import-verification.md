# std:imap, std:smtp, std:mbox, std:vcard, std:pst and calendar_parse_full: verification

Branch `feat/mail-and-import`, from `main` at `e4b487d6`. Artifact format 117, unchanged: nothing here
needed a new native.

## Decisions (Claude's; unratified)

| # | Decision | Resolution made in the build |
|---|---|---|
| M1 | Transport | None of the five modules opens a socket. `std:imap` and `std:smtp` take bytes and give bytes and events, so a program can use any connection. |
| M2 | Passwords | A sign-in is refused (`E_IMAP_TLS`, `E_SMTP_TLS`) until the caller has said the connection is under TLS. What a server sends before STARTTLS completes is dropped. |
| M3 | Capabilities after a sign-in | Forgotten unless the server sends them again with its answer, because a server may offer different ones; the caller asks again. |
| M4 | The moment of sending | `std:smtp` names the server's acceptance in an event of its own. `smtp_unanswered` is true from the last byte of the message until the answer, which is when a caller cannot know whether it went. |
| M5 | Mailbox forms | `mboxrd` by default, `mboxo` by a limit setting. One message and one window are held at a time. A message over the limit is named and skipped. |
| M6 | vCard | Lines the module does not know are listed in `unread`, never dropped in silence. |
| M7 | `calendar_parse_full` | A new function beside `calendar_parse`; `calendar_parse` and `CalendarEvent` are as they were. |
| M8 | Outlook reading | By ranges, with every offset checked before it is followed. A bad checksum, a cycle or a block past the end names that item in `problems` and the rest is read. |
| M9 | Outlook encryption | None and "compressible" are read. "High" encryption is `E_PST_ENCRYPTED`. A password on the file does not encrypt it: the file is read and `has_password` says so. |
| M10 | An address Outlook did not keep | Written `unknown@invalid` in the message `pst_message_mime` builds, because an address is required there and none may be made up. |
| M11 | The RTF body | Used only when a message has neither an HTML nor a plain body, as the prompt says. |
| M12 | Hostile attachments | A message's attachments share one budget of weight, so messages nested inside messages cannot multiply the work. |

## A. Suites

| # | Check | Result |
|---|---|---|
| A1 | `cargo fmt --all -- --check` | PASS |
| A2 | `cargo clippy --workspace --all-targets --locked -- -D warnings` | PASS |
| A3 | `cargo test --workspace --locked --no-fail-fast` | PASS: 311 test binaries, 3,287 tests |
| A4 | `guion fmt --check` and `guion lint` on every new `.gu` file | PASS: no warnings |
| A5 | The rest of `scripts/pre-merge-check.sh` | PASS: text scaling, AllHereHTML, the wasm32 build, completion schema, agent reference, format audit, switch conditions, current docs |
| A6 | The Python acceptance and evidence tests CI runs on `main` (27 files, with the bridge build and the pinned uv 0.13.4) | PASS |

The first full run of A3 had three failures, all because a fresh clone lacks sample files that CI downloads
first (`evaluation/development/json/fetch-corpus.sh`, `evaluation/development/xml/fetch-xmlconf.sh`). With
the files fetched, those test binaries were run again and pass.

`crates/cli/tests/stdlib_mail_import.rs` holds seven tests of this work; they run in CI with the rest.

## B. Mail protocols

| # | Check | Result |
|---|---|---|
| B1 | 43 transcripts (Dovecot, Gmail and iCloud forms as their documents give them; STARTTLS, IDLE, APPEND, literals, a server that talks out of turn, over-limit input, CR or LF in an argument), each cut in two at every byte and sent a byte at a time | PASS: 3,700 cuts, 0 different |

The transcripts are written from the published forms. No session with a live Gmail or iCloud account was recorded.

## C. Import readers

| # | Check | Result |
|---|---|---|
| C1 | 60 generated mailboxes against a plain Python reader | PASS: 0 different |
| C2 | A 200 MB mailbox | 0.17 s, 32 MB of memory |
| C3 | vCard 2.1, 3.0 and 4.0 and full calendars against stored readings | PASS |
| C4 | `std:pst` against `readpst` (libpst 0.6.76) on 13 public files: every folder, count, subject, date, recipient and attachment hash | PASS: 0 different, 0 items with problems |
| C5 | RTF bodies `readpst` also wrote out | PASS: 3 of 3 identical |
| C6 | Damaged copies: bad checksum, an index that leads to itself, a block past the end, a cut file, high encryption | PASS: the damage is named and the rest is read |
| C7 | A 14 MB Outlook file | 0.67 s, 101 MB of memory |

The 13 files and their licences are listed in `evaluation/development/mail/pst/README.md`. Five are kept in
the repository (Apache License 2.0); the others are not.

**There is no real Outlook export in this comparison.** `~/mymatters-import-samples` did not exist when it
was run, so what Outlook.com's own "Export mailbox" writes today has not been read by this module. The
nearest are four `.ost` files of version 36, the form current Outlook writes.

## D. Mutated samples

Ten minutes for each parser, seed 77, side by side. Every sample either read or gave a named error; none
trapped, ran past its time, or used more than 58 MB.

| Parser | Samples | Most memory |
|---|---|---|
| imap | 123,600 | 32 MB |
| smtp | 119,800 | 31 MB |
| mbox | 292,000 | 57 MB |
| vcard | 259,800 | 56 MB |
| calendar (`calendar_parse_full`) | 313,400 | 58 MB |
| RTF bodies | 245,000 | 56 MB |
| pst | 59,520 | 58 MB |

Two faults were found by earlier, shorter runs and fixed before these: an unclosed `VTIMEZONE` trapped
`calendar_parse_full`, and an empty value trapped `std:vcard`.

To run one: `python3 evaluation/development/mail/fuzz.py GUION KIND SECONDS SEED [FILES]`.
