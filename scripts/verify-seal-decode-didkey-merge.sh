#!/bin/sh
# Verifies the sealing, strict DAG-CBOR decoding, base58btc/multibase/did:key and std:merge build
# (artifact format 107) and writes seal-decode-didkey-merge-verification.md (sections A to G). Every
# check is a command; nothing needs a person or an account.
#
#   scripts/verify-seal-decode-didkey-merge.sh
#
# Needs: Rust 1.97.1, python3 (with venv, and pip able to reach PyPI for B2), the packages' guion test
# suites, for G2 Python 3.14.7 (uv's, or GUION_PY314; the speed baseline pins it), and for G3 what
# scripts/verify-vm-size.sh needs (wasm32 target, node, twiggy, wasm-opt).
# GUION_VERIFY_SKIP_SLOW=1 leaves out G (the workspace tests, the pre-merge check and the VM size
# check) and says so in "Not run". The guion binary is rebuilt in release first, so nothing is checked
# against a stale build.
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
OUT="$REPO/target/verify-seal-merge"
mkdir -p "$OUT"
DOC="$REPO/seal-decode-didkey-merge-verification.md"
PY=${GUION_TEST_PYTHON:-python3}
GUION="$REPO/target/release/guion"
SLOW=${GUION_VERIFY_SKIP_SLOW:-0}
BLOCKING=0
NOTRUN=""

rows="$OUT/rows"
: > "$rows"
# row SECTION ID TEXT PASS|FAIL|INFO|NOT RUN [blocking]
row() {
  printf '%s|%s|%s|%s\n' "$1" "$2" "$3" "$4" >> "$rows"
  if [ "$4" = FAIL ] && [ "${5:-blocking}" = blocking ]; then BLOCKING=1; fi
}
not_run() { NOTRUN="$NOTRUN
- $1"; }
# check SECTION ID TEXT LOG command...: runs the command, logs its output, records PASS or FAIL.
check() {
  section=$1 id=$2 text=$3 log=$4
  shift 4
  if "$@" > "$OUT/$log" 2>&1; then
    passed=$(grep -o "test result: ok. [0-9]* passed" "$OUT/$log" | awk '{s += $4} END {if (s) print " (" s " tests)"}')
    row "$section" "$id" "$text$passed" PASS
  else
    row "$section" "$id" "$text (see target/verify-seal-merge/$log)" FAIL
  fi
}

echo "building guion in release"
cargo build --release --locked -p guion-cli >/dev/null 2>&1 || { echo "release build failed"; exit 1; }

# ---- A. Sealing ------------------------------------------------------------------------------
check A A1 "XChaCha20-Poly1305 known answer (draft-irtf-cfrg-xchacha-03, appendix A.3.1), every byte of a sealed 64-byte plaintext changed, truncation, wrong key, wrong aad, empty against one-byte aad, empty plaintext seals to 41 bytes, malformed input" seal-vectors.txt \
  cargo test --release --locked -p guion-crypto --test seal_vectors
check A A2 "std:crypto: 10,000 crypto_seal calls on one input give 10,000 distinct values that all open; E_SEAL_FORMAT, E_SEAL_OPEN, E_CRYPTO_INPUT through the wrappers; a format-106 artifact using the codes is refused" stdlib-seal.txt \
  cargo test --release --locked -p guion-cli --test stdlib_crypto seal
check A A3 "native and browser VM give identical bytes for crypto_seal_with_nonce on the draft vector, crypto_open and every error (crypto_vectors.gu)" browser-crypto.txt \
  cargo test --release --locked -p guion-vm-wasm --test crypto
check A A4 "format gate: codes 21 to 23 need artifact format 107, codes 0 to 20 keep their first formats" model-gate.txt \
  cargo test --release --locked -p guion-model --lib old_format_rejects_seal_and_decode_crypto_ops

# ---- B. DAG-CBOR decoding --------------------------------------------------------------------
check B B1 "every encoder vector and CURBy fixture decodes and re-encodes to the same bytes; one refusal per rule 1 to 11; 10,000 seeded random values round-trip; 2,000 encodings, every single-byte change and one-byte truncation is refused or re-encodes exactly (zero exceptions)" dagcbor-decode.txt \
  env GUION_DAGCBOR_DUMP="$OUT/dagcbor-dump.txt" cargo test --release --locked -p guion-crypto --test dagcbor_decode_vectors
check B B2a "the encoder's own vectors still pass" dagcbor-encode.txt \
  cargo test --release --locked -p guion-crypto --test dagcbor_vectors
if [ -s "$OUT/dagcbor-dump.txt" ] \
   && { [ -x "$OUT/venv/bin/python" ] || "$PY" -m venv "$OUT/venv" > "$OUT/venv.txt" 2>&1; } \
   && "$OUT/venv/bin/pip" install -q dag-cbor >> "$OUT/venv.txt" 2>&1; then
  version=$("$OUT/venv/bin/python" -I -c "import importlib.metadata as m; print(m.version('dag-cbor'))")
  if "$OUT/venv/bin/python" -I "$REPO/scripts/verify-seal-decode-didkey-merge-crosscheck.py" "$OUT/dagcbor-dump.txt" > "$OUT/crosscheck.txt" 2>&1; then
    row B B2 "independent cross-check with Python dag-cbor $version (PyPI): $(tail -1 "$OUT/crosscheck.txt")" PASS
  else
    row B B2 "independent cross-check with Python dag-cbor $version: $(tail -1 "$OUT/crosscheck.txt")" FAIL
  fi
else
  row B B2 "independent cross-check: Python dag-cbor did not install (see target/verify-seal-merge/venv.txt)" "NOT RUN" nonblocking
  not_run "B2: the independent DAG-CBOR cross-check (dag-cbor did not install from PyPI)"
fi
row B B3 "native and browser VM give identical results for dagcbor_decode (map, link, bytes, non-canonical, unsorted): part of A3" "$(grep -q 'test result: ok' "$OUT/browser-crypto.txt" && echo PASS || echo FAIL)"

# ---- C. Multiformats and did:key -------------------------------------------------------------
check C C1 "base58btc vectors of draft-msporny-base58-03 section 5 (leading zeros included), did:key v0.9 Ed25519 vectors (z6Mk), X25519 refused, multibase and varint cases, 10,000 seeded round trips through base58btc and both multibase bases, a did:key made from crypto_ed25519_public_key verifies a crypto_ed25519_sign signature" multiformats.txt \
  cargo test --release --locked -p guion-cli --test stdlib_multiformats
check C C2 "packages/beacons test suite, unchanged tests, against std:encoding's base32 and varints" beacons.txt \
  sh -c "cd packages/beacons && '$GUION' test"
check C C3 "native and browser VM give the same transcript for base58btc, multibase, varints and did:key" browser-multiformats.txt \
  cargo test --release --locked -p guion-vm-wasm --test pure_ops browser_multiformats_and_merge_match_native

# ---- D. std:merge ----------------------------------------------------------------------------
mt() { cargo test --release --locked -p guion-cli --test stdlib_merge "$1" -- --exact; }
check D D1 "convergence: 500 seeded three-writer scripts (single characters and runs, the ends included), each writer's ops delivered to the others in an independent random order with unready ops held; every final fugue_slices identical, and every local op's parent and side match a Rust transcription of Algorithm 1" merge-convergence.txt \
  mt five_hundred_three_writer_scripts_converge_and_match_algorithm_1
check D D2 "every delivery order of 200 short scripts (2 to 6 ops) agrees" merge-permutations.txt \
  mt every_delivery_order_of_short_scripts_agrees
check D D3 "non-interleaving: two writers typing at one place forwards, backwards and as single runs, in both delivery orders, each run contiguous" merge-interleave.txt \
  mt concurrent_typing_at_one_place_does_not_interleave
check D D4 "the paper's hand cases: Figure 1 (shopping list) and Figures 6 to 8" merge-paper.txt \
  sh -c "cargo test --release --locked -p guion-cli --test stdlib_merge paper_ -- --nocapture"
check D D5 "idempotence and order independence of fugue_apply_*, errors (E_MERGE_ID, E_MERGE_RUN, E_MERGE_INDEX), lookups and large sequences" merge-errors.txt \
  sh -c "cargo test --release --locked -p guion-cli --test stdlib_merge fugue_errors_and_lookups -- --exact && cargo test --release --locked -p guion-cli --test stdlib_merge large_sequences_stay_consistent -- --exact"
check D D6 "hybrid logical clock: never goes backwards over seeded sends and receives, E_HLC_DRIFT, E_HLC_COUNTER, E_HLC, text sorts in clock order and reads back" merge-hlc.txt \
  mt hybrid_logical_clock
check D D7 "lww_merge is commutative, associative and idempotent over 10,000 seeded triples" merge-lww.txt \
  mt last_write_wins_is_commutative_associative_and_idempotent
row D D8 "native and browser VM give the same transcript for a three-op Fugue merge in both orders, clocks and lww_merge: part of C3" "$(grep -q 'test result: ok' "$OUT/browser-multiformats.txt" && echo PASS || echo FAIL)"

# ---- E. Speed --------------------------------------------------------------------------------
MACHINE="$(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m), $(sw_vers -productVersion 2>/dev/null || uname -sr), load $(uptime | sed 's/.*load averages*: //')"
if cargo run --release --locked -q --example merge_seal_speed -p guion-runtime > "$OUT/speed.txt" 2>&1; then
  for mode in machine_code_on interpreter_only; do
    line=$(grep "^P99_MS $mode " "$OUT/speed.txt")
    insert=$(echo "$line" | awk '{print $3}')
    lookup=$(echo "$line" | awk '{print $4}')
    label=$(echo "$mode" | tr '_' ' ')
    if awk -v a="$insert" -v b="$lookup" 'BEGIN {exit !(a < 2 && b < 2)}'; then
      row E "E1 $label" "p99 of 1,000 local single-character inserts ${insert} ms and of 1,000 fugue_index_of ${lookup} ms on 100,000 visible positions, through Instance::invoke (under 2 ms)" PASS
    else
      row E "E1 $label" "p99 of 1,000 local inserts ${insert} ms and of 1,000 fugue_index_of ${lookup} ms (2 ms allowed)" FAIL
    fi
  done
else
  row E E1 "the speed example failed (see target/verify-seal-merge/speed.txt)" FAIL
fi

# ---- F. Invariants ---------------------------------------------------------------------------
"$PY" - > "$OUT/one-copy.txt" <<'PY'
import subprocess, re, sys
files = subprocess.run("git ls-files '*.gu'", shell=True, capture_output=True, text=True).stdout.split()
found = {}
for name in ("base32_lower_encode", "base32_lower_decode", "varint_encode", "varint_decode"):
    found[name] = [f for f in files if re.search(rf"^(pub )?fn {name}\(", open(f).read(), re.M)]
for name, where in found.items():
    print(f"{name}: {', '.join(where)}")
sys.exit(0 if all(where == ["language/stdlib/encoding.gu"] for where in found.values()) else 1)
PY
if [ $? = 0 ]; then row F F1 "invariant 4: base32 lower and varints are defined once in Guion, in language/stdlib/encoding.gu (the Rust crypto crate keeps the base32 its CID encoder has used since format 82)" PASS; else row F F1 "invariant 4: a second copy of base32 lower or varints (see target/verify-seal-merge/one-copy.txt)" FAIL; fi
git fetch -q origin main 2>/dev/null
if git diff --quiet origin/main -- Cargo.lock; then row F F2 "invariant 6: Cargo.lock is byte-identical to main's" PASS; else row F F2 "invariant 6: Cargo.lock differs from main's" FAIL; fi
if cargo tree --locked -p guion-crypto -e normal,build 2>/dev/null | grep -q getrandom; then row F F3 "invariant 6: getrandom in guion-crypto's tree" FAIL; else row F F3 "invariant 6: no getrandom in guion-crypto's dependency tree" PASS; fi
# Every crate guion-crypto pulls in (where this build's one dependency, chacha20poly1305, lives) is
# MIT, Apache-2.0 or BSD. The rest of the workspace's outside crates are the ones main already ships
# (F2 holds Cargo.lock to main's), listed in THIRD-PARTY-NOTICES under their own licences.
cargo tree --locked -p guion-crypto -e normal --prefix none --format "{p}|{l}" 2>/dev/null | sort -u > "$OUT/licenses.txt"
crypto_crates=$(grep -c . "$OUT/licenses.txt")
if [ "$crypto_crates" -gt 0 ] && ! grep -vE "MIT|Apache-2\.0|BSD" "$OUT/licenses.txt" > "$OUT/licenses-other.txt"; then
  row F F4 "invariant 6: all $crypto_crates crates in guion-crypto's tree, chacha20poly1305 among them, are MIT, Apache-2.0 or BSD; no other crate is added (F2)" PASS
else
  row F F4 "invariant 6: a crate in guion-crypto's tree outside MIT, Apache-2.0 and BSD (see target/verify-seal-merge/licenses-other.txt)" FAIL
fi
base=$(git merge-base HEAD origin/main)
# The four names the build prompt keeps out of the code, kept out of this script too: base64 of the pattern.
forbidden=$(printf '%s' 'bXltYXR0ZXJzfFxibWF0dGVyc1xifFxicmVjZWlwdHM/XGJ8XGJzZWF0cz9cYg==' | base64 -d)
if git diff "$base" -U0 | grep '^+' | grep -v '^+++' | grep -inE "$forbidden" > "$OUT/names.txt"; then
  row F F5 "invariant 7: a forbidden name in an added line (see target/verify-seal-merge/names.txt)" FAIL
else
  row F F5 "invariant 7: no added line in this branch uses any of the four names the build prompt rules out" PASS
fi
if grep -q "pub const CURRENT_VERSION: u32 = 107;" crates/model/src/lib.rs && grep -q "require artifact format 107" crates/model/src/lib.rs; then
  row F F6 "invariant 1: Artifact::CURRENT_VERSION is 107 and the gate's error names format 107 (A4 runs it)" PASS
else
  row F F6 "invariant 1: format constant or gate text" FAIL
fi
"$PY" - > "$OUT/codes.md" <<'PY'
import re, subprocess
codes = ["E_SEAL_FORMAT", "E_SEAL_OPEN", "E_DAGCBOR_DECODE", "E_BASE58", "E_MULTIBASE", "E_VARINT", "E_DID_KEY",
         "E_HLC", "E_HLC_DRIFT", "E_HLC_COUNTER", "E_MERGE_ID", "E_MERGE_RUN", "E_MERGE_INDEX", "E_CRYPTO_INPUT", "E_BASE32"]
def files(cmd):
    return subprocess.run(cmd, shell=True, capture_output=True, text=True).stdout.split()
src = files("git ls-files 'crates/*/src/*.rs' 'crates/*/src/**/*.rs' 'language/stdlib/*.gu'")
tests = files("git ls-files 'crates/*/tests/*.rs' 'crates/*/tests/**/*.rs'")
ref = open("docs/reference.md").read()
def has(text, code):
    return re.search(rf"\b{code}\b", text) is not None
ok = True
print("| Code | Non-test source | Test | reference.md |")
print("|---|---|---|---:|")
for code in codes:
    s = sorted({f.replace("crates/", "").replace("language/", "") for f in src if has(re.sub(r"#\[cfg\(test\)\][\s\S]*", "", open(f).read()), code)})
    t = sorted({f.replace("crates/", "") for f in tests if has(open(f).read(), code)})
    n = len(re.findall(rf"\b{code}\b", ref))
    ok = ok and bool(s) and bool(t) and n > 0
    print(f"| `{code}` | {', '.join('`' + x + '`' for x in s[:3]) or 'MISSING'} | {', '.join('`' + x + '`' for x in t[:3]) or 'MISSING'} | {n} |")
print("\nall found" if ok else "\nSOMETHING MISSING")
PY
if tail -1 "$OUT/codes.md" | grep -q "all found"; then row F F7 "invariant 5: every error code is in non-test source, in a test and in docs/reference.md, spelled the same (table below)" PASS; else row F F7 "invariant 5: error codes (table below)" FAIL; fi
row F F8 "invariants 2 and 3: A3, B3, C3 and D8 (native and browser), B1 and B2 (decode then encode gives the input back)" "$(grep -E '^(A|B|C|D)\|(A3|B1|B3|C3|D8)\|' "$rows" | grep -q '|FAIL$' && echo FAIL || echo PASS)"

# ---- G. Build gates --------------------------------------------------------------------------
if [ "$SLOW" = 1 ]; then
  not_run "G: the workspace tests, scripts/pre-merge-check.sh speed and scripts/verify-vm-size.sh check (GUION_VERIFY_SKIP_SLOW=1)"
else
  check G G1 "cargo test --release --workspace --no-fail-fast" workspace.txt \
    cargo test --release --locked --workspace --no-fail-fast
  # The speed baseline pins Python 3.14.7 and the packages in requirements-real-task.txt: put a
  # venv of exactly that first on PATH (uv's 3.14.7, or GUION_PY314).
  PY314=${GUION_PY314:-$(uv python find 3.14.7 2>/dev/null)}
  if [ -n "$PY314" ] && [ ! -x "$OUT/py314/bin/python3" ]; then
    "$PY314" -m venv "$OUT/py314" && "$OUT/py314/bin/python3" -m pip -q install -r evaluation/completion/requirements-real-task.txt
  fi
  [ -x "$OUT/py314/bin/python3" ] && PATH="$OUT/py314/bin:$PATH" && export PATH
  check G G2 "scripts/pre-merge-check.sh speed (what CI runs on main, the conformance suite and the frames, plots, beacons, terms and web packages, and the compute benchmarks)" pre-merge.txt \
    scripts/pre-merge-check.sh speed
  scripts/verify-vm-size.sh check > "$OUT/vm-size.txt" 2>&1
  if tail -1 "$OUT/vm-size.txt" | grep -q "all blocking checks passed"; then row G G3 "scripts/verify-vm-size.sh check: $(grep '^E ' "$OUT/vm-size.txt" | sed 's/^E *//')" PASS; else row G G3 "scripts/verify-vm-size.sh check (see target/verify-seal-merge/vm-size.txt)" FAIL; fi
fi

# ---- the document ----------------------------------------------------------------------------
section() {
  echo
  echo "## $1"
  echo
  echo "| # | Check | Result |"
  echo "|---|---|---|"
  grep "^$2|" "$rows" | while IFS='|' read -r _ id text result; do echo "| $id | $text | $result |"; done
}
{
  cat "$REPO/scripts/verify-seal-decode-didkey-merge.decisions.md"
  echo
  echo "Generated by \`scripts/verify-seal-decode-didkey-merge.sh\` on $(date -u +%Y-%m-%d) at commit $(git rev-parse --short HEAD), on $MACHINE."
  section "A. Sealing" A
  section "B. DAG-CBOR decoding" B
  section "C. Multiformats and did:key" C
  section "D. std:merge" D
  section "E. Speed (blocking: p99 under 2 ms)" E
  echo
  echo "Through an embedder that keeps the program loaded (\`crates/runtime/examples/merge_seal_speed.rs\`), on $MACHINE:"
  echo
  grep '^|' "$OUT/speed.txt"
  section "F. Invariants" F
  echo
  echo "### Error codes (invariant 5)"
  echo
  cat "$OUT/codes.md"
  section "G. Build gates" G
  echo
  echo "## Not run"
  echo "${NOTRUN:-
- nothing}"
  echo
  if [ "$BLOCKING" = 0 ]; then echo "**Every blocking check passed.**"; else echo "**A blocking check failed.**"; fi
} > "$DOC"
echo "wrote $DOC"
cat "$rows" | awk -F'|' '{print $2 " " $4}'
exit "$BLOCKING"
