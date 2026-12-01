# HTTP encodings and stale path packages: verification

Run 2026-12-01 on branch `fix/http-encodings-and-stale-path-packages`, Apple M1 Pro, macOS. Each check was run by the agent; none needed a person.

| Check | Result | Detail |
|---|---|---|
| `cargo fmt --check` | PASS | no changes |
| `cargo clippy --workspace --all-targets` | PASS | no warnings |
| `cargo test --workspace --no-fail-fast` | PASS | 1794 passed, 0 failed, 4 ignored, 137 test binaries |
| Runtime HTTP suite (`crates/runtime/tests/http.rs`) | PASS | 42 passed, including the 9 earlier zstd tests, which were not changed |
| br, gzip, x-gzip, zlib deflate and raw deflate decode to the original text | PASS | `br_gzip_and_deflate_bodies_decode_to_the_original_text` |
| Corrupt, truncated and trailing data are `R_HTTP_ENCODING` naming the encoding | PASS | 3 tests, one per kind of bad data, each covering every encoding |
| Decoding is held to the response limit | PASS | 1000-byte bodies pass at limit 1000 and are refused at 999. A 106-byte br body and a 64 KiB gzip or zlib body, each 64 MiB of zeros decoded, are refused at a 1 MiB limit |
| `content-encoding` and `content-length` are dropped after decoding | PASS | br, gzip, deflate and zstd; `content-type` is kept |
| Unknown (`compress`) and stacked (`br, gzip`) encodings | PASS | `R_HTTP_ENCODING`; the compressed bytes are not passed to the program |
| No `Accept-Encoding` header is sent | PASS | the code that builds requests is unchanged; reqwest is still built without its gzip, brotli and deflate features |
| Live CURBy fetch by index, brotli | PASS | Pulse 1629501 was first requested once with `Accept-Encoding: br`, so the host's cache held a brotli copy. A plain `curl` then got `content-encoding: br` with `x-proxy-cache: HIT`. `guion` 0.9.0 failed: `R_HTTP_ENCODING` "HTTP response body is not valid UTF-8". This branch printed `1629501` (`language/examples/curby_pulse.gu`) |
| Live CURBy fetch by index, zstd | PASS | pulse 1630064 came back `content-encoding: zstd` and printed `1630064` |
| Release license collection (Python and xtask) | PASS | `alloc-stdlib` 0.3.0 has no license file of its own, and both collectors failed on it. They now copy the bundled upstream Dropbox LICENSE. aarch64-apple-darwin and x86_64-unknown-linux-gnu both collect; xtask tests 28 passed |
| Agent reference is current | PASS | `cargo xtask agent-reference` |
| Phase 2 reproduction, before the fix | REPRODUCED | After the library was edited, `run` and `test` used the old copy and `test` passed. Plain `guion sync` gave "native sync requires `guion sync --locked --offline`", and `sync --locked --offline` reported the package as verified. `guion update` alone did re-copy it; `rm -rf` was not needed |
| Phase 2 reproduction, release binary from this branch | PASS | `run` and `test` print `refreshed path dependency `tinylib`` and use the edit. A second run makes no copy (mtime unchanged). `--sealed` and `sync --locked --offline` refuse and say to run `guion update`. Plain `sync` names `--locked`, `--locked --offline` and `guion update` |
| CLI suite `stale_path_dependencies` | PASS | 7 passed. With the CLI source changes stashed, 5 of them fail; the other 2 cover behavior that was already correct (`guion update` alone, and a project shipped without its path sources) |
| An unchanged path dependency is not copied again | PASS | The vendored file's inode and the lock bytes are unchanged across `run`, `test`, `check` and `run` |
| `--locked`, `--sealed` and `--replay` | PASS | Each refuses a stale copy and leaves the lock and the vendored copy unchanged |
| An edited transitive path dependency | PASS | app → middle → leaf; editing leaf refreshes it |
