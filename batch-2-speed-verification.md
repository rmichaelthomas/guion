# CSV, std:merge, regular expressions and byte search: speed, with the same answers

Measured on 2026-12-17 on one Apple M1 Pro (macOS 27.0.1), with no other build running, against main at
68551140. Each target was written down before the work started.

| Target | Before | After | |
|---|---|---|---|
| A CSV read of 1,000,000 rows (36 MB) into columns in at most 24 ms, with the same columns, errors and charges | 32.1 ms | 20.8 and 20.6 ms (two runs of 15 trials, medians; trials 11.0 to 30.6) | met |
| Applying 10,000 concurrent inserts to a 20,000-element `std:merge` sequence in at most 450 ms, machine code on | 925 ms | 440 ms (median of 5; 437 to 441) | met |
| The same, interpreter only | 495 ms | 439 ms (median of 5; 432 to 444) | met |
| No row of the merge benchmark more than 1.05 times slower with machine code on | up to 1.88 times | at most 1.048 times | met |
| No rebar lane of the regular-expression engine over 1.5 times Rust's `regex` 1.13.1, in two runs in a row | 17 of 199 | 0 and 0 of 199 (slowest 1.47 and 1.48) | met |
| Geometric mean of those lanes at most 0.80 | 0.802 | 0.713 and 0.713 | met |

Single CSV trials vary by a factor of about three on this machine, before and after the change, so
the medians are what to compare.

The machine ran at two speeds during the day: the same merge code took 475 ms in one session and 550
ms in another. The "after" merge figures are from the slower one, where the code before the last
library change took 557 ms with machine code on and 551 ms without.

## What changed

| Where | Change |
|---|---|
| `crates/runtime/src/csv_columns.rs` | A piece of the file without a quote or carriage return is read in one pass over its commas and newlines. Digits are read eight at a time. Columns are joined, and the file is read, in parallel. |
| `crates/runtime/src/entry_work.rs` | Entering machine code from the interpreter copies the arguments and the result. The runtime times a function's first 256 entries; when at least three quarters cost more than the work they did, the function runs in the interpreter, and it is measured again every 4,096 calls. |
| `language/stdlib/merge.gu` | The place found by an edit's first lookup goes to every step that needs it (it was looked up about seven times), an element that starts a piece is found directly, searches start from a bound the ascending counters give, and one new sequence record is built per splice. |
| `crates/regex` | A short text is first searched over automaton states already built. Byte-set scans take sixteen bytes a step. A union leaves out the ways that cannot begin with the next byte. Two-state runs in the forward loop, patterns that end in `$`, and single literals have their own paths. |
| `crates/vm-core` | `bytes_find`, `bytes_find_last`, `bytes_find_any` and `bytes_count` (artifact format 109), each linear in the data. |
| `std:http_body`, `std:mime` | They search bytes. The multipart parser searched a hexadecimal copy of the body. |

## The same answers

| Check | Result |
|---|---|
| CSV: the one-pass reader against the general one on 30,000 random pieces; the digit parsers against digit-by-digit ones on 400,000 random strings; the charge tests | equal; `cargo test -p guion-runtime csv_columns` |
| `std:merge`: 200 random histories (`evaluation/development/speed-batch-2/merge_histories.gu`), old library against new | byte-identical digests |
| `std:merge`: both tiers give the same snapshots, the same `E_MERGE_ID` and the same instruction-limit failure | `crates/runtime/tests/native_light_entries.rs` |
| Regular expressions: 168,041 random patterns over 6.7 million texts, against the engine without shortcuts and against the `regex` crate (`evaluation/development/regex/harness/examples/random_agreement.rs`, seeds 11, 22, 33, 44, 55 and 66 times 1234567891, 30,000 patterns each) | no difference |
| Regular expressions: match counts of the 199 rebar lanes | equal but for five lanes that count characters by Unicode property, where Guion has Unicode 18 and the crate Unicode 16 |
| Byte search against direct loops on 20,000 random inputs, and near matches that would be quadratic | `cargo test -p guion-vm-core byte_search` and `last_match` |

## Bugs found and fixed on the way

- A multipart body over 8 MiB failed with `R_TEXT_LIMIT` though the limits allow 16 MiB.
- A repeated group that can match nothing and holds an assertion, such as `(?:^|a)+`, gave a longer match
  when only spans were asked for (known issue 65).

## Run it again

`scripts/verify-batch-2-speed.sh` repeats the merge and CSV rows and fails when one is past its
allowance. The regular-expression lanes: `guion-regex-harness compare` in
`evaluation/development/regex/harness`. The raw figures are in `evaluation/development/speed-batch-2`.
