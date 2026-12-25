#!/bin/sh
# Build the two playground modules and the data-terms checker from this repository and record
# their hashes.
#   guion_vm.wasm        guion-vm-wasm (browser ABI 1.1)
#   guion_compiler.wasm  site/tools/wasm-compiler (single-file compile adapter)
#   terms.gub            packages/terms, compiled by guion-cli, for the data terms page
# Both modules are built with debug names stripped and then shrunk with `wasm-opt -Oz`; see
# vm-size-verification.md for the measurements.
# Needs Rust 1.97.1 with the wasm32-unknown-unknown target and wasm-opt from Binaryen
# (brew install binaryen). Run from anywhere. GUION_WASM_OUT_DIR changes where the modules go.
set -eu

SITE_DIR=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
REPO_DIR=$(dirname "$SITE_DIR")
OUT_DIR=${GUION_WASM_OUT_DIR:-"$SITE_DIR/public/playground"}
TARGET_DIR=${CARGO_TARGET_DIR:-"$REPO_DIR/target/site-wasm"}
PATH="$HOME/.cargo/bin:$PATH"

if ! command -v wasm-opt >/dev/null 2>&1; then
  echo "build-wasm.sh needs wasm-opt from Binaryen (brew install binaryen)." >&2
  exit 1
fi
WASM_OPT_VERSION=$(wasm-opt --version)
# The features rustc enables for wasm32-unknown-unknown. `strip` removes the module's
# target_features section, so wasm-opt has to be told.
WASM_OPT_FEATURES="--enable-bulk-memory --enable-bulk-memory-opt --enable-call-indirect-overlong --enable-multivalue --enable-mutable-globals --enable-nontrapping-float-to-int --enable-reference-types --enable-sign-ext"

mkdir -p "$OUT_DIR"

# Panic locations carry source paths into the modules. Shortening them keeps this machine's
# directories out of the published bytes and makes the bytes the same wherever they are built.
US=$(printf '\037')
WASM_RUSTFLAGS="--remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}/registry/src/=${US}--remap-path-prefix=$REPO_DIR/=${US}--remap-path-prefix=$(rustc --print sysroot)/lib/rustlib/src/rust/="

# The VM uses [profile.wasm-release] (release, with strip) from the workspace Cargo.toml.
CARGO_ENCODED_RUSTFLAGS="$WASM_RUSTFLAGS" cargo build --manifest-path "$REPO_DIR/Cargo.toml" --package guion-vm-wasm \
  --target wasm32-unknown-unknown --profile wasm-release --locked --offline --target-dir "$TARGET_DIR"
# shellcheck disable=SC2086
wasm-opt $WASM_OPT_FEATURES -Oz "$TARGET_DIR/wasm32-unknown-unknown/wasm-release/guion_vm_wasm.wasm" -o "$OUT_DIR/guion_vm.wasm"

# The compiler adapter is its own workspace and has no such profile, so it gets the same two steps.
CARGO_ENCODED_RUSTFLAGS="$WASM_RUSTFLAGS" CARGO_PROFILE_RELEASE_STRIP=true cargo build --manifest-path "$SITE_DIR/tools/wasm-compiler/Cargo.toml" \
  --target wasm32-unknown-unknown --release --locked --offline --target-dir "$TARGET_DIR"
# shellcheck disable=SC2086
wasm-opt $WASM_OPT_FEATURES -Oz "$TARGET_DIR/wasm32-unknown-unknown/release/guion_site_compiler_wasm.wasm" -o "$OUT_DIR/guion_compiler.wasm"

# The data-terms checker (packages/terms) as an artifact for the terms page. The build is
# deterministic: the same source gives the same bytes on any machine.
cargo run --manifest-path "$REPO_DIR/Cargo.toml" --package guion-cli --release --locked --offline \
  --target-dir "$TARGET_DIR" --quiet -- build "$REPO_DIR/packages/terms/src/lib.gu" -o "$OUT_DIR/terms.gub"

node --input-type=module - "$OUT_DIR" "$SITE_DIR/tools/wasm-compiler/Cargo.lock" "$(rustc --version)" "$WASM_OPT_VERSION" <<'JS'
import { readFileSync, writeFileSync } from 'node:fs';
import { createHash } from 'node:crypto';
import path from 'node:path';
const [outDir, lockPath, rustc, wasmOpt] = process.argv.slice(2);
const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');
const files = {};
for (const name of ['guion_compiler.wasm', 'guion_vm.wasm', 'terms.gub']) {
  const bytes = readFileSync(path.join(outDir, name));
  files[name] = { bytes: bytes.byteLength, sha256: sha(bytes) };
}
const record = { rustc, wasmOpt, adapterCargoLockSha256: sha(readFileSync(lockPath)), files };
writeFileSync(path.join(outDir, 'wasm.build.json'), `${JSON.stringify(record, null, 2)}\n`);
console.log(`Built ${Object.keys(files).join(' and ')}`);
JS
