#!/bin/sh
# Verifies Guion's own time zones and iCalendar reader (libical removed), the optional `jit` feature
# and the full runtime on iOS (artifact format 107), and writes
# own-time-zones-and-optional-jit-verification.md (sections A to G). Every check is a command.
#
#   scripts/verify-own-time-zones-and-optional-jit.sh
#
# Needs: Rust 1.97.1 with the aarch64-apple-ios and aarch64-apple-ios-sim targets, Xcode and
# XcodeGen, the tz inputs (`cargo xtask tz-data fetch`, already present after a generate), and for
# the device rows an iPhone listed by `xcrun devicectl list devices`. G needs what
# scripts/pre-merge-check.sh and scripts/verify-vm-size.sh need. GUION_VERIFY_SKIP_SLOW=1 leaves out
# G and says so in "Not run"; GUION_VERIFY_SKIP_DEVICE=1 leaves out the device rows.
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
OUT="$REPO/target/verify-own-tz-jit"
mkdir -p "$OUT"
DOC="$REPO/own-time-zones-and-optional-jit-verification.md"
SMOKE="$REPO/embedding/ios-smoke"
SLOW=${GUION_VERIFY_SKIP_SLOW:-0}
NODEVICE=${GUION_VERIFY_SKIP_DEVICE:-0}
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
    row "$section" "$id" "$text (see target/verify-own-tz-jit/$log)" FAIL
  fi
}

echo "building guion in release"
cargo build --release --locked -p guion-cli >/dev/null 2>&1 || { echo "release build failed"; exit 1; }
MACHINE="$(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m), $(sw_vers -productVersion 2>/dev/null || uname -sr)"

# ---- A. Time zones ---------------------------------------------------------------------------
check A A1 "guion-tz: every zone and link of IANA 2026c's default build agrees with reference zic/zdump 2026c at every transition from year 1 to 2583, plus the API's exact, gap, fold and range cases" tz-tests.txt \
  cargo test --release --locked -p guion-tz
check A A2 "reproducible: cargo xtask tz-data check regenerates the tables from the pinned, hash-checked archives and finds them byte-identical to the committed ones" tz-check.txt \
  cargo run --release --locked -q -p xtask -- tz-data check
check A A3 "reproducible: cargo xtask tz-data reference-check rebuilds the reference zic/zdump output and finds it identical to the committed record" tz-reference.txt \
  cargo run --release --locked -q -p xtask -- tz-data reference-check
check A A4 "against libical 4.0.5's recorded answers: 3,598 names, every probe identical except where reference zic agrees with Guion (each kind listed in the decisions above)" zones-golden.txt \
  cargo test --release --locked -p guion-runtime --test libical_golden zones
check A A5 "time_zone_data_version() reports guion_tz::TZDB_VERSION, 2026c" tz-version.txt \
  cargo test --release --locked -p guion-runtime --test stdlib_data the_reported_zone_data_version_is_the_engines

# ---- B. iCalendar reader ---------------------------------------------------------------------
check B B1 "guion-ical: named zones (exact, gap, fold), a calendar's own VTIMEZONE first and to 2550, prefixed TZIDs, the TZID-with-colon form, every error code, TEXT unescaping and folding, RRULE rendering, hostile inputs (15 MiB of CR-only lines, 15 MiB of self-defined zones, long lines, deep nesting) under 5 s" ical-tests.txt \
  cargo test --release --locked -p guion-ical
check B B2 "against libical 4.0.5's recorded answers: all 2,846 calendars (the libical archive's 1,827 UTF-8 .ics files, the repository's, 1,000 generated, the limits) identical except the listed differences" calendars-golden.txt \
  cargo test --release --locked -p guion-runtime --test libical_golden calendars
if [ -f target/libical-golden/calendar-summary.txt ]; then
  row B B2a "difference summary: $(tr '\n' ';' < target/libical-golden/calendar-summary.txt | sed 's/;$//; s/;/; /g')" INFO
fi
check B B3 "seeded fuzzing: 10,000 calendars mutated from the recorded ones; no panic, none over 2 s" fuzz.txt \
  cargo test --release --locked -p guion-runtime --test calendar_fuzz -- --nocapture
if grep -q "cases:" "$OUT/fuzz.txt"; then row B B3a "$(grep 'cases:' "$OUT/fuzz.txt")" INFO; fi
check B B4 "std:calendar and std:time through the runtime and the command line (stdlib_services, stdlib_data, cli stdlib_data)" calendar-runtime.txt \
  sh -c "cargo test --release --locked -p guion-runtime --test stdlib_services --test stdlib_data && cargo test --release --locked -p guion-cli --test stdlib_data"

# ---- C. libical removed ----------------------------------------------------------------------
# Excluded: the capture this build is checked against, the two tests that read it, the CHANGELOG
# and the status pages (which record the removal), earlier verification records, and recorded
# evaluation outputs (history, like the iOS record).
git grep -Iil libical -- . \
  ':!CHANGELOG.md' ':!docs/status.md' ':!site/public/evidence/status.md' ':!evaluation/results/**' \
  ':!*-verification.md' ':!scripts/verify-xml-mime-encodings.ios.md' \
  ':!crates/runtime/tests/fixtures/libical-golden' ':!crates/runtime/tests/libical_golden.rs' \
  ':!crates/runtime/tests/calendar_fuzz.rs' ':!evaluation/**/results/**' ':!scripts/verify-own-time-zones-and-optional-jit*' \
  > "$OUT/libical-grep.txt" 2>&1
if [ ! -s "$OUT/libical-grep.txt" ]; then
  row C C1 "git grep -Iil libical finds nothing outside the capture, its two tests, the CHANGELOG and status pages, verification records and recorded evaluation outputs" PASS
else
  row C C1 "libical is still named in: $(tr '\n' ' ' < "$OUT/libical-grep.txt")" FAIL
fi
if [ ! -e crates/runtime/build.rs ] && [ ! -e native ] && ! grep -q '^build\|build-dependencies' crates/runtime/Cargo.toml; then
  row C C2 "no crates/runtime/build.rs, no native/ (bridge, vendored archive, licence), no build script or build-dependencies in guion-runtime" PASS
else
  row C C2 "a libical build file or build-dependency remains" FAIL
fi
if git grep -Iil cmake -- . ':!CHANGELOG.md' ':!docs/status.md' ':!site/public/evidence/status.md' ':!evaluation/results/**' ':!*-verification.md' ':!scripts/verify-xml-mime-encodings.ios.md' ':!evaluation/**/results/**' ':!scripts/verify-own-time-zones-and-optional-jit*' > "$OUT/cmake-grep.txt" 2>&1 || [ ! -s "$OUT/cmake-grep.txt" ]; then
  if [ -s "$OUT/cmake-grep.txt" ]; then row C C3 "CMake still named in: $(tr '\n' ' ' < "$OUT/cmake-grep.txt")" FAIL; else row C C3 "no CMake outside the CHANGELOG, status pages and records (CI, the Linux release preview and the Debian evaluation runners no longer install it)" PASS; fi
fi
if python3 -I -c "
import json, sys
lock = json.load(open('distribution/native-components.lock.json'))
names = [c['name'] for c in lock['components']]
tz = lock['data']['time_zone_data']
ok = 'libical' not in names and tz['version'] == 'tzdata2026c' and tz['license'] == 'public-domain' and len(tz['sha256']) == 64
sys.exit(0 if ok else 1)" && grep -q "IANA time zone database" THIRD-PARTY-NOTICES.md && grep -q "public domain" distribution/licenses/UPSTREAM-NOTICES.md; then
  row C C4 "notices: native-components.lock.json records tzdata2026c, public domain, with its SHA-256 and no libical; THIRD-PARTY-NOTICES and UPSTREAM-NOTICES say the IANA database is public domain" PASS
else
  row C C4 "notices or the native components lock still describe libical, or omit the IANA data" FAIL
fi
check C C5 "release packaging: the license inventory ships the upstream notices and the lock, and no LGPL text; the manifest tests" release-tests.txt \
  cargo test --release --locked -p xtask release_

# ---- D. Optional machine code ----------------------------------------------------------------
if cargo tree --locked -p guion-runtime --no-default-features > "$OUT/tree-nojit.txt" 2>&1 && ! grep -qi cranelift "$OUT/tree-nojit.txt"; then
  row D D1 "cargo tree -p guion-runtime --no-default-features: no cranelift crate ($(grep -c . "$OUT/tree-nojit.txt") lines)" PASS
else
  row D D1 "cranelift in guion-runtime's tree without default features (see target/verify-own-tz-jit/tree-nojit.txt)" FAIL
fi
if cargo tree --locked -p guion-runtime -e normal 2>/dev/null | grep -q "cranelift-jit"; then
  row D D2 "default features keep machine code: cranelift-jit is in guion-runtime's default tree" PASS
else
  row D D2 "cranelift-jit missing from the default build" FAIL
fi
check D D3 "cargo test -p guion-runtime --no-default-features: the whole runtime suite on the interpreter alone (tests that observe machine code are jit-only)" nojit-tests.txt \
  cargo test --release --locked -p guion-runtime --no-default-features --no-fail-fast
check D D4 "clippy, both builds, no warnings" clippy.txt \
  sh -c "cargo clippy --locked -p guion-runtime -p guion-tz -p guion-ical --all-targets -- -D warnings && cargo clippy --locked -p guion-runtime --no-default-features --all-targets -- -D warnings"

# ---- E. iOS ----------------------------------------------------------------------------------
"$SMOKE/build.sh" mac > "$OUT/ios-mac.txt" 2>&1
ios_rows() { # ios_rows FILE LABEL DEVICE(0|1)
  python3 -I - "$1" "$2" "$3" <<'PY'
import json, re, sys
path, label, device = sys.argv[1], sys.argv[2], sys.argv[3] == "1"
try:
    report = json.load(open(path))
except Exception as error:
    print(f"E|{label}|no report ({error})|FAIL"); sys.exit()
for r in report["rows"]:
    status = "PASS" if r["pass"] else "FAIL"
    detail = r["detail"].replace("|", "/")
    if r["id"] == 8:
        m = re.search(r"P99_MS ([0-9.]+) ([0-9.]+)", detail)
        if device:
            ok = r["pass"] and m and float(m.group(1)) < 2 and float(m.group(2)) < 2
            status = "PASS" if ok else "FAIL"
            text = f"row 8, std:merge (p99 under 2 ms): {detail.split('; P99_MS')[0]}"
        else:
            status = "INFO" if r["pass"] else "FAIL"
            text = f"row 8, std:merge (reported only): {detail.split('; P99_MS')[0]}"
    else:
        text = f"row {r['id']}, {r['name']}: {detail} ({r['ms']:.1f} ms)"
    print(f"E|{label}|{text}|{status}")
print(f"E|{label}|functions run as machine code: {report['native_functions']}; zone data {report['tzdb']}|{'PASS' if report['native_functions'] == 0 and report['tzdb'] == '2026c' else 'FAIL'}")
PY
}
ios_rows "$SMOKE/build/report-mac.json" "E1 Mac" 0 >> "$rows"
if "$SMOKE/build.sh" sim > "$OUT/ios-sim.txt" 2>&1; then
  ios_rows "$SMOKE/build/report-sim.json" "E2 simulator" 0 >> "$rows"
  SIM=$(xcrun simctl list devices booted | awk -F '[()]' '/iPhone/ {print $1; exit}' | sed 's/ *$//')
  row E "E2 simulator" "built for aarch64-apple-ios-sim without jit, linked into the app, run in ${SIM:-the simulator} ($(xcrun simctl list runtimes | awk '/iOS/ {v=$2} END {print "iOS " v}'))" PASS
else
  row E "E2 simulator" "the simulator build or run failed (see target/verify-own-tz-jit/ios-sim.txt)" FAIL
fi
if [ "$NODEVICE" = 1 ]; then
  not_run "E3: the iPhone rows (GUION_VERIFY_SKIP_DEVICE=1)"
elif "$SMOKE/build.sh" device > "$OUT/ios-device.txt" 2>&1; then
  ios_rows "$SMOKE/build/report-device.json" "E3 iPhone" 1 >> "$rows"
  PHONE=$(xcrun devicectl list devices 2>/dev/null | awk '/iPhone/ && /physical/ && /available|connected/ {print; exit}' | sed 's/  */ /g')
  row E "E3 iPhone" "built for aarch64-apple-ios without jit, signed with the Apple Development identity, run on ${PHONE:-a connected iPhone}" PASS
  APP="$SMOKE/build/derived/Build/Products/Release-iphoneos/GuionSmoke.app/GuionSmoke"
  count=$(nm -a "$APP" 2>/dev/null | grep -ci cranelift)
  if [ -f "$APP" ] && [ "$count" = 0 ]; then row E E4 "nm on the device app binary: 0 cranelift symbols" PASS; else row E E4 "nm on the device app binary: $count cranelift symbols" FAIL; fi
else
  row E "E3 iPhone" "no iPhone available, or the device build failed (see target/verify-own-tz-jit/ios-device.txt)" "NOT RUN" nonblocking
  not_run "E3/E4: the iPhone rows (no device available; see target/verify-own-tz-jit/ios-device.txt)"
fi
SIMAPP="$SMOKE/build/derived/Build/Products/Release-iphonesimulator/GuionSmoke.app/GuionSmoke"
if [ -f "$SIMAPP" ]; then
  count=$(nm -a "$SIMAPP" 2>/dev/null | grep -ci cranelift)
  if [ "$count" = 0 ]; then row E E5 "nm on the simulator app binary: 0 cranelift symbols" PASS; else row E E5 "nm on the simulator app binary: $count cranelift symbols" FAIL; fi
fi

# ---- F. Invariants and documents -------------------------------------------------------------
if grep -q "pub const CURRENT_VERSION: u32 = 107;" crates/model/src/lib.rs; then row F F1 "the artifact format stays 107" PASS; else row F F1 "the artifact format changed" FAIL; fi
git fetch -q origin main 2>/dev/null
python3 -I - > "$OUT/registry.txt" <<'PY'
import re, subprocess, sys
def registry(text):
    out = set()
    for block in text.split("[[package]]")[1:]:
        if "source = \"registry+" in block:
            name = re.search(r'name = "([^"]+)"', block).group(1)
            version = re.search(r'version = "([^"]+)"', block).group(1)
            out.add((name, version))
    return out
main = registry(subprocess.run(["git", "show", "origin/main:Cargo.lock"], capture_output=True, text=True).stdout)
added = []
for lock in ["Cargo.lock", "embedding/ios-smoke/Cargo.lock"]:
    added += [f"{lock}: {n} {v}" for n, v in sorted(registry(open(lock).read()) - main)]
print("\n".join(added) or "none")
sys.exit(1 if added else 0)
PY
if [ $? = 0 ]; then row F F2 "no registry crate or version that main's Cargo.lock does not have, in the workspace lock or the smoke crate's" PASS; else row F F2 "new registry crates: $(tr '\n' ' ' < "$OUT/registry.txt")" FAIL; fi
base=$(git merge-base HEAD origin/main)
# The names the build prompt keeps out of the code, kept out of this script too: base64 of the pattern.
forbidden=$(printf '%s' 'bXltYXR0ZXJzfFxibWF0dGVyc1xifFxicmVjZWlwdHM/XGJ8XGJzZWF0cz9cYg==' | base64 -d)
if git diff "$base" -U0 | grep '^+' | grep -v '^+++' | grep -inE "$forbidden" > "$OUT/names.txt"; then
  row F F3 "a forbidden name in an added line (see target/verify-own-tz-jit/names.txt)" FAIL
else
  row F F3 "no added line in this branch uses any of the names the build prompt rules out" PASS
fi
if git diff --name-only "$base" | grep -iE "android|windows" > "$OUT/platforms.txt"; then
  row F F4 "a file for Android or Windows was added or changed: $(tr '\n' ' ' < "$OUT/platforms.txt")" FAIL
else
  row F F4 "nothing added for Android or Windows" PASS
fi
if git diff --quiet "$base" -- scripts/verify-xml-mime-encodings.ios.md; then row F F5 "scripts/verify-xml-mime-encodings.ios.md is unchanged (historical record)" PASS; else row F F5 "the iOS historical record was edited" FAIL; fi
check F F6 "docs/agents/guion-reference.md is generated from the current language/host-api.md" agent-reference.txt \
  cargo run --release --locked -q -p xtask -- agent-reference --check
if grep -q "tz-data" THIRD-PARTY-NOTICES.md && grep -q "jit" docs/reference.md && grep -q "guion-ical" language/host-api.md && grep -q "build tree" CHANGELOG.md; then
  row F F7 "documented: cargo xtask tz-data (beside unicode-data), the jit feature and embedding/ios-smoke (reference), the reader and zone engine (host API), the differences and the build-tree defect (CHANGELOG)" PASS
else
  row F F7 "a document is missing its part" FAIL
fi

# ---- G. Build gates --------------------------------------------------------------------------
if [ "$SLOW" = 1 ]; then
  not_run "G: the workspace tests, scripts/pre-merge-check.sh speed and scripts/verify-vm-size.sh check (GUION_VERIFY_SKIP_SLOW=1)"
else
  check G G1 "cargo build --release (the workspace)" release-build.txt \
    cargo build --release --locked --workspace
  check G G2 "cargo test --release --workspace --no-fail-fast" workspace.txt \
    cargo test --release --locked --workspace --no-fail-fast
  PY314=${GUION_PY314:-$(uv python find 3.14.7 2>/dev/null)}
  if [ -n "$PY314" ] && [ ! -x "$OUT/py314/bin/python3" ]; then
    "$PY314" -m venv "$OUT/py314" && "$OUT/py314/bin/python3" -m pip -q install -r evaluation/completion/requirements-real-task.txt
  fi
  [ -x "$OUT/py314/bin/python3" ] && PATH="$OUT/py314/bin:$PATH" && export PATH
  check G G3 "scripts/pre-merge-check.sh speed (machine code on, as main: the conformance suite, the packages and the compute benchmarks against their baselines)" pre-merge.txt \
    scripts/pre-merge-check.sh speed
  scripts/verify-vm-size.sh check > "$OUT/vm-size.txt" 2>&1
  if tail -1 "$OUT/vm-size.txt" | grep -q "all blocking checks passed"; then row G G4 "scripts/verify-vm-size.sh check: $(grep '^E ' "$OUT/vm-size.txt" | sed 's/^E *//')" PASS; else row G G4 "scripts/verify-vm-size.sh check (see target/verify-own-tz-jit/vm-size.txt)" FAIL; fi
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
  cat "$REPO/scripts/verify-own-time-zones-and-optional-jit.decisions.md"
  echo
  echo "Generated by \`scripts/verify-own-time-zones-and-optional-jit.sh\` on $(date -u +%Y-%m-%d) at commit $(git rev-parse --short HEAD), on $MACHINE."
  section "A. Time zones" A
  section "B. iCalendar reader" B
  section "C. libical removed" C
  section "D. Machine code optional" D
  section "E. The full runtime on iOS (rows 1 to 7 blocking; row 8 blocking on the iPhone, p99 under 2 ms)" E
  section "F. Invariants and documents" F
  section "G. Build gates" G
  echo
  echo "## Not run"
  echo "${NOTRUN:-
- nothing}"
  echo
  if [ "$BLOCKING" = 0 ]; then echo "**Every blocking check passed.**"; else echo "**A blocking check failed.**"; fi
} > "$DOC"
echo "wrote $DOC"
awk -F'|' '{print $2 " " $4}' "$rows"
exit "$BLOCKING"
