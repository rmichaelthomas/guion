# Browser-engine smoke

Runs the built Guion browser VM (`crates/vm-wasm`) in real browser engines, **WebKit** and **Chromium**, through Playwright. A throwaway HTTP server on `127.0.0.1` serves the module (as `application/wasm`) and a `.gub` artifact; each page instantiates the module with `WebAssembly.instantiateStreaming` and an empty import object, then checks from inside the page:

- the module has no imports, and `guion_wasm_abi_version() >>> 16` is 1;
- the typed `greet` call returns the expected `Text`;
- `capabilities: ["x"]` is `E_CAPABILITY_UNSUPPORTED`;
- a mismatched pointer is `E_ABI_POINTER`;
- ABI 1.1 through the site loader's `runWithHost` (served to the page from `site/src/playground/loader.mjs`): a program that calls two host functions, one answered after an awaited timer, finishes with the answers; a rejected host function ends the run with `R_HOST_CALL_FAILED`; an unlisted function is `R_HOST_CALL_DENIED`; the module takes a new run afterwards;
- a 200 KB `Text` argument is `E_ABI_LIMIT` without `limits.allowRaisedSizes` and round-trips with it.

It prints one row per engine and assertion and exits non-zero on any failure, or if either engine does not run. It is a local gate: it is not part of CI, and `site/` stays dependency-free. The Node smoke in `evaluation/completion/` runs the same module in Node's WebAssembly runtime; that is not a browser run.

## Build the artifact and the module

From the repository root, with the `wasm32-unknown-unknown` Rust target installed (from [`docs/browser-wasm-abi/README.md`](../../docs/browser-wasm-abi/README.md)):

```sh
cargo test -p guion-vm-wasm --locked --offline
cargo build -p guion-vm-wasm --target wasm32-unknown-unknown --release --locked --offline
cargo run --locked --offline -p guion-cli -- build docs/browser-wasm-abi/examples/typed-browser.gu --output /tmp/typed-browser.gub
cargo run --locked --offline -p guion-cli -- build docs/browser-wasm-abi/examples/host-call.gu --output /tmp/host-call.gub
node evaluation/completion/test_browser_wasm_abi_v1.mjs /tmp/typed-browser.gub target/wasm32-unknown-unknown/release/guion_vm_wasm.wasm
```

Build the artifact fresh, as above. The checked-in `typed-browser-v1.gub` may predate the current artifact format.

## Install and run

```sh
(cd evaluation/browser-engine && npm ci && npx playwright install webkit chromium)
node evaluation/browser-engine/smoke.mjs /tmp/typed-browser.gub target/wasm32-unknown-unknown/release/guion_vm_wasm.wasm /tmp/host-call.gub
```
