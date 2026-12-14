# The full Guion runtime in an iOS app

This directory holds a static library and a minimal SwiftUI app. Together they run Guion's whole
embedding runtime on an iPhone and in the iOS simulator. The runtime there has no machine code: iOS
gives an app no memory it may write and then execute, so `guion-runtime` is built with
`default-features = false`, leaving out the `jit` feature. `Runtime::new()` then runs every function
in Guion's own interpreter, as `Runtime::vm_only()` does. The rest of the runtime is unchanged:
files, SQLite, cryptography, time zones, calendars and the standard library.

- `src/lib.rs`: the static library. It exports two C functions:
  - `char *guion_smoke_run(const char *bundle_dir, const char *work_dir)` loads `smoke.gub` from
    `bundle_dir`, runs the checks and returns a JSON report;
  - `void guion_smoke_free(char *report)` releases the report.
- `guest/`: the Guion program the checks call (`main.gu`, with its limits in `guion.toml`).
- `app/`: the SwiftUI app (`project.yml` for XcodeGen, the bridging header, `Info.plist`). It runs
  the checks at launch and prints the report between `GUION_SMOKE_BEGIN` and `GUION_SMOKE_END`.
- `build.sh sim|device|mac`: builds and runs everything; the report is written to
  `build/report-<mode>.json`. The `mac` mode runs the same checks on the Mac, without an app.
- `examples/on_mac.rs`: the program behind the `mac` mode.

The crate is outside the Cargo workspace (the root `Cargo.toml` excludes it). Its `Cargo.lock` is
the workspace's lock, pruned to what this crate uses.

## The checks

| # | Check | Passes when |
|---|---|---|
| 1 | 1,000 calls of `ping` through `Instance::invoke` | every answer is right |
| 2 | SQLite in the app's documents directory: 1,000 rows in a transaction, then a sum | the sum is 500,500 |
| 3 | Ed25519 (RFC 8032 section 7.1, test 1) and did:key | the key, the signature and the did:key match |
| 4 | `crypto_seal` and `crypto_open` of 1 MiB | the data opens again, 41 bytes longer when sealed |
| 5 | DAG-CBOR encode, decode, encode | both encodings are the expected canonical bytes |
| 6 | `resolve_local` in America/Los_Angeles, 2026 | exact, gap and fold give the right instants; the data is 2026c |
| 7 | `calendar_parse` with the calendar's own VTIMEZONE and with a named zone | both give the right instant |
| 8 | std:merge: 1,000 single-character inserts and 1,000 lookups on 100,000 positions | on a device, p99 under 2 ms for both |
| 9 | std:decimal: a fixed vector of 1,000 operations (`data/decimal_ops.txt`: every function, edge cases included) | the `decimal_to_text` answers are byte-identical to the Mac's (`data/decimal_expected.txt`); the row gives a hash and the first difference. Blocking everywhere |
| 10 | Decimal elementary functions, same answers everywhere: std:formula's `sqrt`, `ln`, `exp`, `sin`, `atan2`, `power`, the statistics and finance functions that use them, over 1,000 fixed inputs (`data/float_cases.txt`). They are computed in Decimal by Guion code, with no Float64 | the answers are byte-identical to the Mac's (`data/float_expected.txt`); every difference is listed with its inputs. Blocking everywhere |
| 11 | `formula_compile` of 1,000 fixed formulas of 20 to 200 characters (`data/formulas.txt`, drawn from the formula-1 conformance corpus, `language/conformance/formula-1/cases.jsonl`) | on a device, p99 under 1 ms per formula |
| 12 | 10,000 compiled formulas evaluated in ONE `Instance::invoke`: 40% arithmetic over 4 refs, 30% `sum` over a 10-value block, 20% `if` with a comparison, 10% money times a number | on a device, total under 50 ms (the median of 5 runs; the first run is reported too), and the answers' digest equals the Mac's |

Rows 9 to 12 and their data:

- `data/gen.py` writes `decimal_ops.txt` and `formulas.txt` (seeded: running it again gives the same
  files; it needs the release `guion`, with which it checks that every chosen formula compiles); `data/gen_float.py` writes
  `float_cases.txt` (seeded). `decimal_expected.txt`, `float_expected.txt` and
  `row12_digest.txt` are the Mac's answers: `GUION_SMOKE_WRITE_EXPECTED=$PWD/data build.sh mac`
  rewrites them. Everything is compiled into the library (`include_str!`), so the app needs no extra
  file.
- Row 11's formulas are real corpus sources, chosen by a fixed rule (seed 20261213). Eligible: a case
  of formula-1 with an `expected` result (so it compiles under version 1; the compile-error cases are
  left out), no `version` field, a source of 20 to 200 characters, each distinct source once. The 1,000
  are: every eligible source of the groups `spec` (71), `core` (3), `limit` (2) and `operator` (7;
  operator sources are mostly shorter than 20 characters), 250 of `random`, and 667 spread round-robin
  over the 81 `function:*` groups that have an eligible source (1 to 80 per group). They are 20 to 193
  characters, 47.6 on average (530 under 40, 242 of 40 to 59, 228 of 60 or more). Compiling needs only
  the source and the version, so no values or blocks are involved.
- Row 11 is timed by the Rust crate's clock, one `invoke` of `compile_one` per formula, so each
  figure includes the cost of one `invoke` (row 1: about 1.4 microseconds on the Mac). Guion has no
  clock finer than a millisecond.
- Row 12: `make_jobs` (one `invoke`) builds 10,000 jobs (a compiled formula, its values and its
  blocks: 25 variants of each of the four kinds, cycled) and returns them as values; `run_jobs`
  (a second `invoke`, the one that is timed) takes them back and evaluates all of them. `jobs_digest`
  (untimed) hashes the 10,000 answers so the platforms can be compared.
- Limits, set in `guest/guion.toml` and again in `HostPolicy` in `src/lib.rs`: `instruction_limit`
  50,000,000,000 and `allocation_limit_bytes` 68,719,476,736 (64 GiB; the budget is a cumulative
  estimate). Row 8 needs the same; rows 9, 11 and 12 use a small part of both.
- In the simulator the speed rows are INFO; on the device rows 11 and 12 are blocking. `nm` of the
  device binary finds no Cranelift symbol.

The report also gives `native_functions`, the number of functions that ran as machine code. It is
always 0 here.

## Building

You need:

- Rust with the `aarch64-apple-ios` and `aarch64-apple-ios-sim` targets
  (`rustup target add aarch64-apple-ios aarch64-apple-ios-sim`);
- Xcode;
- XcodeGen;
- for `device`, an iPhone that `xcrun devicectl list devices` shows as available.

The device build signs with the Apple Development identity of the team in `app/project.yml`, using
automatic signing (`-allowProvisioningUpdates`). Set `GUION_SMOKE_DEVICE` or
`GUION_SMOKE_SIMULATOR` to choose a device or simulator.
