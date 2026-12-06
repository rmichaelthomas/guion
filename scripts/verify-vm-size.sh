#!/bin/sh
# Measure and check the size of the browser VM (guion_vm.wasm). Changes no tracked file.
#
#   scripts/verify-vm-size.sh measure    build the candidates C0 to C7 (see vm-size-verification.md),
#                                        record where the bytes are (twiggy), check that each gives
#                                        the same answers as C0, and time three workloads. Writes
#                                        target/vm-size/results.json and prints the tables.
#   scripts/verify-vm-size.sh compiler   build guion_compiler.wasm as release and as the VM's size
#                                        profile and compare the .gub every playground sample gives.
#   scripts/verify-vm-size.sh check      print a pass/fail table: the invariants of the change, the
#                                        text-search tests, the shipped module against C0, a repeat
#                                        build of the committed modules, and the size before and after.
#
# Needs Rust 1.97.1 with the wasm32-unknown-unknown target, node, python3, twiggy
# (cargo install twiggy --locked) and wasm-opt (brew install binaryen). GUION_VM_SIZE_OUT moves the
# output directory; GUION_VM_SIZE_RUNS, GUION_VM_SIZE_WARMUP and GUION_VM_SIZE_PASSES change the
# timing (200, 20 and 2 by default).
set -eu

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
OUT=${GUION_VM_SIZE_OUT:-"$REPO/target/vm-size"}
PATH="$HOME/.cargo/bin:$PATH"
MODE=${1:-measure}
WASM=wasm32-unknown-unknown
mkdir -p "$OUT/cand" "$OUT/dump"

# build_vm ID RELEASE|PROFILE STRIP OPT_LEVEL: one cargo build of the VM into its own target directory.
build_vm() {
  id=$1 kind=$2 strip=$3 opt=$4
  if [ "$kind" = release ]; then
    cargo build --manifest-path "$REPO/Cargo.toml" --package guion-vm-wasm --target $WASM \
      --release --locked --offline --target-dir "$OUT/cargo-$id"
    cp "$OUT/cargo-$id/$WASM/release/guion_vm_wasm.wasm" "$OUT/cand/$id.wasm"
  else
    CARGO_PROFILE_WASM_RELEASE_STRIP=$strip CARGO_PROFILE_WASM_RELEASE_OPT_LEVEL=$opt \
      cargo build --manifest-path "$REPO/Cargo.toml" --package guion-vm-wasm --target $WASM \
      --profile wasm-release --locked --offline --target-dir "$OUT/cargo-$id"
    cp "$OUT/cargo-$id/$WASM/wasm-release/guion_vm_wasm.wasm" "$OUT/cand/$id.wasm"
  fi
}

# The features rustc enables for wasm32-unknown-unknown. `strip = true` removes the module's
# target_features section, so wasm-opt has to be told.
WASM_OPT_FEATURES="--enable-bulk-memory --enable-bulk-memory-opt --enable-call-indirect-overlong --enable-multivalue --enable-mutable-globals --enable-nontrapping-float-to-int --enable-reference-types --enable-sign-ext"

# opt_pass ID FROM FLAG: the post-pass of a candidate.
opt_pass() {
  # shellcheck disable=SC2086
  wasm-opt $WASM_OPT_FEATURES "$3" "$OUT/cand/$2.wasm" -o "$OUT/cand/$1.wasm"
}

# dump_cases: the artifacts and requests the browser tests send, written by those tests.
dump_cases() {
  rm -rf "$OUT/dump"
  GUION_VM_SIZE_DUMP="$OUT/dump" cargo test --manifest-path "$REPO/Cargo.toml" --locked --offline \
    -p guion-vm-wasm --test pure_ops --test crypto --test vm_size_workloads >/dev/null
  cargo build --manifest-path "$REPO/Cargo.toml" --locked --offline -p guion-cli >/dev/null
  cp "$REPO/docs/browser-wasm-abi/examples/host-call.gu" "$OUT/host-call.gu"
  (cd "$OUT" && "$REPO/target/debug/guion" build host-call.gu >/dev/null)
}

harness() {
  node --input-type=module - "$@" <<'JS'
import { readFileSync, readdirSync, writeFileSync, existsSync } from 'node:fs';
import { createHash } from 'node:crypto';
import { loadavg } from 'node:os';
import path from 'node:path';

const [mode, repo, out, listPath, ...rest] = process.argv.slice(2);
const list = JSON.parse(readFileSync(listPath, 'utf8')); // [{id, file}]
const RUNS = Number(process.env.GUION_VM_SIZE_RUNS ?? 200);
const WARM = Number(process.env.GUION_VM_SIZE_WARMUP ?? 20);
const PASSES = Number(process.env.GUION_VM_SIZE_PASSES ?? 2);
const enc = new TextEncoder();
const sha = (bytes) => createHash('sha256').update(bytes).digest('hex');

async function instantiate(bytes) {
  const { instance } = await WebAssembly.instantiate(bytes, {});
  return instance.exports;
}
const place = (vm, data) => {
  const pointer = vm.allocate_input(data.byteLength);
  if (pointer === 0) throw new Error('allocate_input refused');
  new Uint8Array(vm.memory.buffer, pointer, data.byteLength).set(data);
  return pointer;
};
const response = (vm) => new Uint8Array(vm.memory.buffer, vm.result_response_ptr(), vm.result_response_len()).slice();

function execute(vm, artifact, request) {
  const a = place(vm, artifact);
  const r = place(vm, request);
  try {
    vm.execute_artifact_v1(a, artifact.byteLength, r, request.byteLength);
    return response(vm);
  } finally {
    vm.release_input(a, artifact.byteLength);
    vm.release_input(r, request.byteLength);
  }
}

// The host-call example through pause and resume (ABI 1.1); every response is kept, in order.
function hostCall(vm, artifact) {
  const request = enc.encode(JSON.stringify({
    abi: { major: 1, minor: 1 }, entry: 'main', arguments: [],
    capabilities: ['app:fetch_title', 'app:save_note'], limits: { steps: 1000, outputBytes: 1024 },
  }));
  const a = place(vm, artifact);
  const r = place(vm, request);
  const seen = [];
  try {
    let status = vm.execute_artifact_v1(a, artifact.byteLength, r, request.byteLength);
    let bytes = response(vm);
    seen.push(bytes);
    while (status === 2) {
      const { id, call, arguments: args } = JSON.parse(new TextDecoder().decode(bytes)).pending;
      const result = call === 'app:fetch_title'
        ? { type: 'Text', value: args[0].value === '7' ? 'Dune' : 'unknown' }
        : { type: 'Bool', value: String(args[0].value.length > 0) };
      const body = enc.encode(JSON.stringify({ id, result }));
      const p = place(vm, body);
      try { status = vm.resume_artifact_v1(p, body.byteLength); } finally { vm.release_input(p, body.byteLength); }
      bytes = response(vm);
      seen.push(bytes);
    }
  } finally {
    vm.cancel_artifact_v1();
    vm.release_input(a, artifact.byteLength);
    vm.release_input(r, request.byteLength);
  }
  return Buffer.concat(seen.flatMap((b) => [Buffer.from(b), Buffer.from('\n')]));
}

function cases() {
  const found = [];
  const dump = path.join(out, 'dump');
  for (const file of readdirSync(dump).filter((f) => f.endsWith('.gub')).sort()) {
    const name = file.slice(0, -4);
    found.push({ name, artifact: readFileSync(path.join(dump, file)), request: readFileSync(path.join(dump, `${name}.request.json`)) });
  }
  const fixtures = path.join(repo, 'docs/browser-wasm-abi/fixtures');
  found.push({ name: 'abi-fixture-typed-browser', artifact: readFileSync(path.join(fixtures, 'typed-browser-v1.gub')), request: readFileSync(path.join(fixtures, 'request-text.json')) });
  found.push({ name: 'abi-1.1-host-call', artifact: readFileSync(path.join(out, 'host-call.gub')), host: true });
  return found;
}
const answer = (vm, c) => (c.host ? hostCall(vm, c.artifact) : execute(vm, c.artifact, c.request));

const all = cases();
const reference = {};
const results = {};

async function equivalence() {
  for (const candidate of list) {
    const vm = await instantiate(readFileSync(candidate.file));
    const differing = [];
    let steps = {};
    for (const c of all) {
      const got = Buffer.from(answer(vm, c));
      const digest = sha(got);
      if (candidate === list[0]) reference[c.name] = digest;
      else if (reference[c.name] !== digest) differing.push(c.name);
      if (!c.host) { try { steps[c.name] = JSON.parse(got.toString()).steps; } catch { /* not JSON */ } }
    }
    results[candidate.id] = { equal: differing.length === 0, differing, cases: all.length };
  }
}

const stats = (xs) => {
  const s = [...xs].sort((a, b) => a - b);
  return { median: s[Math.floor(s.length / 2)], p95: s[Math.min(s.length - 1, Math.ceil(s.length * 0.95) - 1)] };
};

async function timing() {
  const workloads = [
    ['crypto transcript', all.find((c) => c.name.startsWith('crypto-transcript-2000000-'))],
    ['find-replace report', all.find((c) => c.name.startsWith('workload-find-replace-report-'))],
    ['text ranking', all.find((c) => c.name.startsWith('workload-text-ranking-'))],
  ];
  for (const [label, c] of workloads) {
    const parsed = JSON.parse(Buffer.from(answer(await instantiate(readFileSync(list[0].file)), c)).toString());
    if (parsed.ok !== true) throw new Error(`${label} does not run: ${JSON.stringify(parsed).slice(0, 200)}`);
    results.steps = { ...(results.steps ?? {}), [label]: parsed.steps };
  }
  results.passes = [];
  for (let pass = 0; pass < PASSES; pass += 1) {
    const order = pass % 2 === 0 ? list : [...list].reverse();
    const record = { load: loadavg(), candidates: {} };
    for (const candidate of order) {
      const bytes = readFileSync(candidate.file);
      const times = {};
      const vm = await instantiate(bytes);
      for (const [label, c] of workloads) {
        for (let i = 0; i < WARM; i += 1) answer(vm, c);
        const samples = [];
        for (let i = 0; i < RUNS; i += 1) {
          const t = performance.now();
          answer(vm, c);
          samples.push(performance.now() - t);
        }
        times[label] = stats(samples);
      }
      const inst = [];
      for (let i = 0; i < 20; i += 1) {
        const t = performance.now();
        await WebAssembly.instantiate(bytes, {});
        inst.push(performance.now() - t);
      }
      times.instantiate = stats(inst);
      record.candidates[candidate.id] = times;
    }
    record.loadAfter = loadavg();
    results.passes.push(record);
  }
}

await equivalence();
if (mode === 'measure') await timing();
for (const candidate of list) {
  const bytes = readFileSync(candidate.file);
  results[candidate.id] = { ...results[candidate.id], bytes: bytes.byteLength, sha256: sha(bytes) };
}
writeFileSync(path.join(out, mode === 'measure' ? 'results.json' : 'equivalence.json'), JSON.stringify(results, null, 2));
console.log(JSON.stringify(results.passes === undefined ? results : { equivalence: Object.fromEntries(list.map((c) => [c.id, results[c.id]])) }, null, 2));
JS
}

twiggy_tables() {
  twiggy top -n 100000 --format json "$OUT/cand/C0.wasm" > "$OUT/twiggy-C0.json"
  twiggy top -n 40 "$OUT/cand/C0.wasm" > "$OUT/twiggy-top40.txt"
  python3 - "$OUT/twiggy-C0.json" <<'PY'
import json, re, sys
items = json.load(open(sys.argv[1]))
total = sum(i["shallow_size"] for i in items)
crates, data, names, other = {}, 0, 0, 0
for i in items:
    n, s = i["name"], i["shallow_size"]
    if n.startswith('data segment'): data += s
    elif 'function names' in n: names += s
    else:
        m = re.match(r'^(?:<)*([A-Za-z0-9_]+)\[[0-9a-f]+\]::', n) or re.match(r'^(?:<)*([A-Za-z0-9_]+)::', n)
        if m: crates[m.group(1)] = crates.get(m.group(1), 0) + s
        else: other += s
print(f"total attributed: {total} bytes in {len(items)} items")
print(f"data segments: {data} ({100*data/total:.1f}%)")
print(f'"function names" subsection: {names} ({100*names/total:.1f}%)')
print(f"code with no crate prefix (shims, table, elements, types): {other} ({100*other/total:.1f}%)")
print("code by crate (shallow bytes):")
for c, s in sorted(crates.items(), key=lambda kv: -kv[1])[:25]:
    print(f"  {c:32s} {s:9d} {100*s/total:5.1f}%")
PY
}

write_list() { # write_list FILE ID:PATH...
  file=$1; shift
  python3 - "$file" "$@" <<'PY'
import json, sys
json.dump([{"id": a.split(":", 1)[0], "file": a.split(":", 1)[1]} for a in sys.argv[2:]], open(sys.argv[1], "w"))
PY
}

case "$MODE" in
measure)
  build_vm C0 release - -
  build_vm C1 profile true 3
  build_vm C2 profile true s
  build_vm C3 profile true z
  opt_pass C4 C1 -O3
  opt_pass C5 C1 -Oz
  opt_pass C6 C2 -Oz
  opt_pass C7 C3 -Oz
  echo "wasm-opt $(wasm-opt --version)"
  dump_cases
  twiggy_tables
  write_list "$OUT/list.json" $(for c in C0 C1 C2 C3 C4 C5 C6 C7; do printf '%s:%s ' "$c" "$OUT/cand/$c.wasm"; done)
  echo "load average before timing: $(uptime)"
  harness measure "$REPO" "$OUT" "$OUT/list.json"
  ;;
compiler)
  # Built as `release` (what ships today) and with the VM's size settings; every sample must give
  # the same .gub bytes.
  ADAPTER="$REPO/site/tools/wasm-compiler"
  mkdir -p "$OUT/compiler"
  cargo build --manifest-path "$ADAPTER/Cargo.toml" --target $WASM --release --locked --offline \
    --target-dir "$OUT/cargo-compiler-release"
  cp "$OUT/cargo-compiler-release/$WASM/release/guion_site_compiler_wasm.wasm" "$OUT/compiler/release.wasm"
  # The adapter is its own workspace, so it has no wasm-release profile: the same two steps are
  # applied to its release build, `strip` through the environment and then wasm-opt -Oz.
  CARGO_PROFILE_RELEASE_STRIP=true cargo build --manifest-path "$ADAPTER/Cargo.toml" --target $WASM \
    --release --locked --offline --target-dir "$OUT/cargo-compiler-size"
  cp "$OUT/cargo-compiler-size/$WASM/release/guion_site_compiler_wasm.wasm" "$OUT/compiler/size.wasm"
  # shellcheck disable=SC2086
  wasm-opt $WASM_OPT_FEATURES -Oz "$OUT/compiler/size.wasm" -o "$OUT/compiler/size.wasm"
  ls -l "$OUT/compiler"
  node --input-type=module - "$REPO" "$OUT/compiler" <<'JS'
import { readFileSync, readdirSync } from 'node:fs';
import { createHash } from 'node:crypto';
import path from 'node:path';
const [repo, dir] = process.argv.slice(2);
const sha = (b) => createHash('sha256').update(b).digest('hex');
const load = async (file) => (await WebAssembly.instantiate(readFileSync(path.join(dir, file)), {})).instance.exports;
const compile = (c, text) => {
  const source = new TextEncoder().encode(text);
  const p = c.allocate_source(source.byteLength);
  new Uint8Array(c.memory.buffer, p, source.byteLength).set(source);
  let status;
  try { status = c.compile_source(p, source.byteLength); } finally { c.release_source(p, source.byteLength); }
  const ptr = status === 0 ? c.result_artifact_ptr() : c.result_error_ptr();
  const len = status === 0 ? c.result_artifact_len() : c.result_error_len();
  return `${status}:${sha(new Uint8Array(c.memory.buffer, ptr, len).slice())}`;
};
const [a, b] = [await load('release.wasm'), await load('size.wasm')];
const samples = path.join(repo, 'site/src/playground/samples');
let bad = 0, n = 0;
for (const f of readdirSync(samples).filter((f) => f.endsWith('.gu')).sort()) {
  const text = readFileSync(path.join(samples, f), 'utf8');
  const [x, y] = [compile(a, text), compile(b, text)];
  n += 1;
  if (x !== y) { bad += 1; console.log(`DIFFERENT ${f}: ${x} vs ${y}`); } else console.log(`same ${f}: ${x}`);
}
console.log(`${n - bad} of ${n} samples give identical output (artifact bytes or error text)`);
process.exit(bad === 0 ? 0 : 1);
JS
  ;;
check)
  fail=0
  row() { printf '%-4s %-62s %s\n' "$1" "$2" "$3"; [ "$3" = PASS ] || fail=1; }
  BASE=$(git -C "$REPO" merge-base HEAD origin/main)
  echo "base main: $BASE"
  cd "$REPO"
  # A: invariants 1, 2, 5 and 6
  # No existing built-in signature changed or was removed (entries compared by name; additions are
  # allowed). The guion-model crate is not compared: a new opcode or value changes it legitimately and
  # nothing mechanical separates that from a changed one, so only the signature list is checked.
  git show "$BASE:language/builtin-signatures.json" > "$OUT/base-signatures.json"
  if python3 - "$OUT/base-signatures.json" language/builtin-signatures.json <<'PY'
import json, sys
old = {e["name"]: e for e in json.load(open(sys.argv[1]))["entries"]}
new = {e["name"]: e for e in json.load(open(sys.argv[2]))["entries"]}
gone = [n for n in old if n not in new]
changed = [n for n in old if n in new and old[n] != new[n]]
print(f"{len(old)} base signatures, {len(new) - len(old) + len(gone)} added, {len(gone)} removed, {len(changed)} changed")
sys.exit(1 if gone or changed else 0)
PY
  then row A1 "no existing built-in signature changed or removed (by name)" PASS; else row A1 "no existing built-in signature changed or removed (by name)" FAIL; fi
  cargo build --locked --offline -p guion-cli >/dev/null
  ./target/debug/guion doc --all --json > "$OUT/now.json"
  if cargo xtask surface-diff --from language/surface-0.4.0.json --to "$OUT/now.json" --allow-resign std:http_server.http_request_value >"$OUT/surface-diff.txt" 2>&1; then row A2 "surface-diff: additions only ($(tail -1 "$OUT/surface-diff.txt"))" PASS; else row A2 "surface-diff: additions only" FAIL; fi
  BASE_VERSION="$(git show "$BASE:Cargo.toml" | sed -n 's/^version = "\(.*\)"$/\1/p' | head -1)"
  if grep -q "^version = \"$BASE_VERSION\"" Cargo.toml && [ -z "$(git tag --points-at HEAD)" ] && [ "$(git tag | wc -l | tr -d ' ')" = "$(git ls-remote --tags origin | grep -vc '\^{}' | tr -d ' ')" ]; then row A5 "version unchanged ($BASE_VERSION), no tag created" PASS; else row A5 "version unchanged ($BASE_VERSION), no tag created" FAIL; fi
  if [ -z "$(git diff --name-only "$BASE" | grep -i '^AGENTS.md$' || true)" ]; then row A6 "AGENTS.md not added or edited" PASS; else row A6 "AGENTS.md not added or edited" FAIL; fi
  # B: invariant 3, native and browser
  if cargo test --locked --offline -p guion-cli --test text_search >/dev/null 2>&1; then row B1 "text_contains/text_index_of agree with text_find (native)" PASS; else row B1 "text search tests (native)" FAIL; fi
  if cargo test --locked --offline -p guion-vm-wasm --test pure_ops browser_text_contains >/dev/null 2>&1; then row B2 "same cases in the browser VM, equal to native" PASS; else row B2 "text search tests (browser)" FAIL; fi
  # C: the shipped module against the baseline
  # cargo decides whether the candidate is stale (it tracks every input); never trust a cached copy
  build_vm C0 release - -
  dump_cases
  write_list "$OUT/ship.json" "C0:$OUT/cand/C0.wasm" "shipped:$REPO/site/public/playground/guion_vm.wasm"
  if harness check "$REPO" "$OUT" "$OUT/ship.json" >"$OUT/ship.txt" 2>&1 && grep -q '"equal": true' "$OUT/ship.txt" && ! grep -q '"equal": false' "$OUT/ship.txt"; then row C1 "shipped guion_vm.wasm answers byte for byte as C0 ($(grep -o '"cases": [0-9]*' "$OUT/ship.txt" | head -1) cases)" PASS; else row C1 "shipped module equals C0" FAIL; fi
  # D: two builds, byte-identical, matching wasm.build.json
  PLAY="$REPO/site/public/playground"
  for n in 1 2; do GUION_WASM_OUT_DIR="$OUT/build-$n" "$REPO/site/tools/build-wasm.sh" >/dev/null 2>&1 || true; done
  if cmp -s "$OUT/build-1/guion_vm.wasm" "$OUT/build-2/guion_vm.wasm" && cmp -s "$OUT/build-1/guion_compiler.wasm" "$OUT/build-2/guion_compiler.wasm" \
     && cmp -s "$OUT/build-1/wasm.build.json" "$PLAY/wasm.build.json" && cmp -s "$OUT/build-1/guion_vm.wasm" "$PLAY/guion_vm.wasm" && cmp -s "$OUT/build-1/guion_compiler.wasm" "$PLAY/guion_compiler.wasm"; then row D1 "build-wasm.sh twice: identical modules, equal to the committed files and wasm.build.json" PASS; else row D1 "build-wasm.sh twice: identical modules matching wasm.build.json" FAIL; fi
  # E: sizes
  BEFORE=$(git cat-file -s "$BASE:site/public/playground/guion_vm.wasm")
  AFTER=$(wc -c < "$PLAY/guion_vm.wasm" | tr -d ' ')
  C0SIZE=$(wc -c < "$OUT/cand/C0.wasm" | tr -d ' ')
  echo "E    guion_vm.wasm committed at base: $BEFORE bytes; built from this tree as release (C0): $C0SIZE bytes; shipped: $AFTER bytes"
  [ "$fail" = 0 ] && echo "all blocking checks passed" || { echo "a blocking check failed"; exit 1; }
  ;;
*)
  echo "usage: $0 [measure|compiler|check]" >&2
  exit 2
  ;;
esac
