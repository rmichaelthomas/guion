# The full Guion runtime in an iOS app

This directory holds a static library and a minimal SwiftUI app. Together they run Guion's whole
embedding runtime on an iPhone and in the iOS simulator. The runtime there has no machine code: iOS
gives an app no memory it may write and then execute, so `guion-runtime` is built with
`default-features = false`, leaving out the `jit` feature. `Runtime::new()` then runs every function
in Guion's own interpreter, as `Runtime::vm_only()` does. The rest of the runtime is unchanged:
files, SQLite, cryptography, time zones, calendars and the standard library.

- `src/lib.rs`: the static library. It exports two C functions:
  - `char *guion_smoke_run(const char *bundle_dir, const char *work_dir)` loads `smoke.gub` from
    `bundle_dir`, runs the eight checks and returns a JSON report;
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
