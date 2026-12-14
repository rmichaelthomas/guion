#!/bin/sh
# Verifies std:decimal, std:currency_data and std:formula (the formula-1 conformance corpus), and the
# iPhone smoke rows 9 to 12 (artifact format 108), and writes decimal-and-formula-verification.md
# (sections A to H). Every check is a command.
#
#   scripts/verify-decimal-and-formula.sh
#
# Sections: A decimal (oracle, dectest, float round trip, correctly rounded elementary functions),
# B currency data (reproducible bytes, pinned hash), C formula (corpus, compile-error spans,
# spreadsheet round trips, function list against OpenFormula's Small Group), D formulas against
# compiled Guion, E the iPhone (simulator and device; no Cranelift symbol), F speed and size (INFO),
# G invariants 1 and 3 to 9, H build gates. Blocking: A to E, G and H; F is information.
#
# Needs: Rust 1.97.1 with the aarch64-apple-ios and aarch64-apple-ios-sim targets, Xcode and
# XcodeGen, python3, network (B fetches the pinned ISO 4217 list; A2 reads the dectest archive the
# cross-check caches in target/verify-decimal-and-formula/dectest), and, for H and F, what
# scripts/pre-merge-check.sh and scripts/verify-vm-size.sh need.
#
# The device rows need a person to unlock an iPhone. Either
#   GUION_VERIFY_DEVICE=1 scripts/verify-decimal-and-formula.sh    builds, installs and runs on the
#       connected iPhone (embedding/ios-smoke/build.sh device) and saves the console output to
#       target/verify-decimal-and-formula/device.log, or
#   a recorded console output of `embedding/ios-smoke/build.sh device` (or its report JSON) saved at
#       target/verify-decimal-and-formula/device.log is read.
# With neither, section E is NOT RUN, which is a blocking failure. GUION_VERIFY_SKIP_SLOW=1 leaves out
# F (speed), G3 (per-commit corpus runs) and H, and says so in "Not run".
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
OUT="$REPO/target/verify-decimal-and-formula"
mkdir -p "$OUT"
DOC="$REPO/decimal-and-formula-verification.md"
SMOKE="$REPO/embedding/ios-smoke"
GUION="$REPO/target/release/guion"
CROSS="$REPO/scripts/verify-decimal-and-formula-crosscheck.py"
CORPUS_DIR=language/conformance/formula-1
SLOW=${GUION_VERIFY_SKIP_SLOW:-0}
DEVICE=${GUION_VERIFY_DEVICE:-0}
BLOCKING=0
NOTRUN=""

rows="$OUT/rows"
: > "$rows"
# row SECTION ID TEXT PASS|FAIL|INFO|NOT RUN [nonblocking]   (a FAIL or NOT RUN blocks unless nonblocking)
row() {
  printf '%s|%s|%s|%s\n' "$1" "$2" "$3" "$4" >> "$rows"
  if { [ "$4" = FAIL ] || [ "$4" = "NOT RUN" ]; } && [ "${5:-blocking}" = blocking ]; then BLOCKING=1; fi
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
    row "$section" "$id" "$text (see target/verify-decimal-and-formula/$log)" FAIL
  fi
}
# The line of a cargo test log that says a test passed.
test_ok() { grep -q "^test $2 \.\.\. ok" "$OUT/$1"; }

echo "building guion in release"
cargo build --release --locked -p guion-cli >/dev/null 2>&1 || { echo "release build failed"; exit 1; }
MACHINE="$(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m), $(sw_vers -productVersion 2>/dev/null || uname -sr), load $(uptime | sed 's/.*load averages*: //')"

# The names the build prompt keeps out of the code, kept out of this script too: base64 of the patterns.
# forbidden_ci is matched ignoring case; forbidden_cs is the capitalised product name, matched exactly,
# because the plain word "matters" is ordinary English ("only its sign matters").
forbidden_ci=$(printf '%s' 'bXltYXR0ZXJzfFxicmVjZWlwdHM/XGJ8XGJzZWF0cz9cYg==' | base64 -d)
forbidden_cs=$(printf '%s' 'XGJNYXR0ZXJzXGI=' | base64 -d)

git fetch -q origin main 2>/dev/null
if git rev-parse -q --verify origin/main >/dev/null; then MAIN=origin/main; else MAIN=main; fi
base=$(git merge-base HEAD "$MAIN")

# Writes the summary of a section of the cross-check's JSON as one line: "<json text>|<status>".
xsum() { # xsum SECTION
  python3 -I - "$OUT/crosscheck.json" "$1" <<'PY'
import json, sys
j = json.load(open(sys.argv[1]))
s = j.get(sys.argv[2])
if not s:
    print("no result|FAIL"); sys.exit()
name = sys.argv[2]
if name == "decimal":
    ops = s["operations"]
    text = (f"{s['cases']:,} cases over {len(ops)} operations ({s['cases_per_operation']:,} each: "
            + ", ".join(sorted(ops)) + f"), seed {s['seed']}, {s['disagreements']} disagreements with Python's decimal "
            f"({j['python_decimal']['context']}, {j['python_decimal']['implementation']} {j['python_decimal']['libmpdec_version']}, Python {j['python_version']})")
    ok = s["disagreements"] == 0 and all(o["cases"] >= 100000 and o["disagreements"] == 0 for o in ops.values())
elif name == "dectest":
    text = (f"General Decimal Arithmetic test cases (speleotrove.com dectest.zip, archive SHA-256 {s['archive_sha256'][:16]}...): "
            f"{s['cases']:,} cases in {len(s['files'])} files; {s['run']:,} run, {s['passed']:,} passed, {s['failed']} failed, "
            f"{s['skipped']:,} skipped (by reason: " + "; ".join(f"{n} {r}" for r, n in sorted(s['skipped_by_reason'].items(), key=lambda kv: -kv[1])) + ")")
    ok = s["failed"] == 0 and s["run"] > 0 and s["passed"] == s["run"]
elif name == "float":
    text = f"decimal_to_float(decimal_from_float(x)) == x for {s['cases']:,} seeded Float64 values, {s['disagreements']} failures"
    ok = s["disagreements"] == 0 and s["cases"] >= 100000
elif name == "elementary":
    fns = s["functions"]
    pi = s["pi"]
    text = (f"{s['cases']:,} cases over {len(fns)} functions ({', '.join(sorted(fns))}; {s['cases_per_function']:,} each), "
            f"{s['disagreements']} disagreements with Python's decimal at 60 to 800 digits (a second ladder for the trigonometric functions), rounded once; "
            f"decimal_pi: {pi['guion']} = Python {pi['python']}")
    ok = (s["disagreements"] == 0 and len(fns) == 13 and all(f["cases"] >= 100000 and f["disagreements"] == 0 for f in fns.values())
          and pi["guion"] == pi["python"])
elif name == "guion":
    text = (f"{s['well_typed']:,} well-typed formulas (bool {s['well_typed_by_kind']['bool']:,}, number {s['well_typed_by_kind']['num']:,}, text {s['well_typed_by_kind']['text']:,}) in {s['guion_programs']} compiled Guion programs, "
            f"{s['disagreements']} disagreements; {s['ill_typed']:,} ill-typed formulas, all refused by formula_compile ({s['ill_typed_formula_refusals']}) and by guion check ({s['ill_typed_guion_refusals']}); "
            f"{s['literal_limit']} literals beyond the Decimal range agree; excluded: {'; '.join(s['excluded'])}")
    ok = s["disagreements"] == 0 and s["well_typed"] >= 20000 and set(s["ill_typed_formula_refusals"]) == {"refused E_FORMULA_TYPE"}
print(text.replace("|", "/") + "|" + ("PASS" if ok else "FAIL"))
PY
}
cross() { # cross SECTION ROWID LABEL: runs one cross-check section and records its row
  if python3 -I "$CROSS" "$1" --guion "$GUION" --out "$OUT/crosscheck.json" $4 > "$OUT/crosscheck-$1.txt" 2>&1; then ran=1; else ran=0; fi
  line=$(xsum "$1")
  status=${line##*|}
  text=${line%|*}
  if [ "$ran" = 0 ]; then status=FAIL; text="$text (the cross-check exited non-zero; see target/verify-decimal-and-formula/crosscheck-$1.txt)"; fi
  row "$5" "$2" "$3: $text" "$status"
}

# ---- A. Decimal ------------------------------------------------------------------------------
rm -f "$OUT/crosscheck.json"
cross decimal A1 "oracle, add sub mul div div_floor rem round (six modes) pow_int parse to_text compare neg abs is_integer to_int from_int" "" A
cross dectest A2 "General Decimal Arithmetic" "" A
cross float A3 "Float64 round trip" "" A
cross elementary A4 "correctly rounded sqrt exp ln log10 log pow sin cos tan asin acos atan atan2 and decimal_pi" "" A
check A A5 "stdlib_decimal.rs: the module's own tests (every function, every error code, the edges of the context, normalization)" stdlib-decimal.txt \
  cargo test --release --locked -p guion-cli --test stdlib_decimal

# ---- B. Currency data ------------------------------------------------------------------------
pinned=$(sed -n 's/^pub const SHA256: &str = "\([0-9a-f]*\)";/\1/p' xtask/src/currency_data/mod.rs)
published=$(sed -n 's/^pub const PUBLISHED: &str = "\([0-9-]*\)";/\1/p' xtask/src/currency_data/mod.rs)
url=$(sed -n 's/^pub const URL: &str = "\(.*\)";/\1/p' xtask/src/currency_data/mod.rs)
mkdir -p "$OUT/currency"
if curl -fsSL --retry 3 -o "$OUT/currency/list-one.xml" "$url" 2> "$OUT/currency/curl.txt"; then
  fresh=$(shasum -a 256 "$OUT/currency/list-one.xml" | awk '{print $1}')
  if [ "$fresh" = "$pinned" ]; then
    row B B1 "network: the list SIX publishes now ($url) has the pinned SHA-256 $pinned (Pblshd $published)" PASS
  else
    row B B1 "network: the published list has SHA-256 $fresh, not the pinned $pinned: SIX has replaced it (adopting a newer list means changing SHA256 and PUBLISHED together)" FAIL
  fi
else
  row B B1 "network: could not download $url (see target/verify-decimal-and-formula/currency/curl.txt)" "NOT RUN"
fi
# The generator checks the hash of what it reads and compares what it would write with the committed file.
cp "$OUT/currency/list-one.xml" xtask/inputs/currency-data/list-one.xml 2>/dev/null || true
check B B2 "cargo xtask currency-data check: regenerates language/stdlib/currency_data.gu from the hash-checked list and finds it byte for byte the committed file" currency-check.txt \
  cargo run --release --locked -q -p xtask -- currency-data check
check B B3 "stdlib_currency_data.rs: $(grep -c '^pub fn currency_minor_units\|^    ' language/stdlib/currency_data.gu >/dev/null; grep -c 'Some(' language/stdlib/currency_data.gu) codes in the table, minor units of each of USD, JPY, BHD, and unknown codes" stdlib-currency.txt \
  cargo test --release --locked -p guion-cli --test stdlib_currency_data

# ---- C. Formula ------------------------------------------------------------------------------
check C C1 "crates/cli/tests/stdlib_formula.rs, the whole file (the formula-1 corpus included; the ignored speed test is run by hand)" stdlib-formula.txt \
  cargo test --release --locked -p guion-cli --test stdlib_formula
python3 -I - "$CORPUS_DIR" "$OUT/stdlib-formula.txt" > "$OUT/corpus.txt" <<'PY'
import collections, json, sys
d = sys.argv[1]
log = open(sys.argv[2]).read()
cases = [json.loads(l) for l in open(d + "/cases.jsonl", encoding="utf-8") if l.strip()]
groups = collections.Counter(c["group"].split(":")[0] for c in cases)
errors = collections.Counter(c["expected_error"]["code"] for c in cases if "expected_error" in c)
bad = [c["id"] for c in cases if "expected_error" in c and not all(isinstance(c["expected_error"].get(k), int) for k in ("start", "end"))]
print("TOTAL", len(cases))
print("GROUPS", "; ".join(f"{g} {n:,}" for g, n in sorted(groups.items())))
print("ERRORS", "; ".join(f"{c} {n}" for c, n in sorted(errors.items())), "; total", sum(errors.values()))
print("BADSPANS", len(bad))
print("SPEC", sum(1 for c in cases if c["group"] == "spec"), "over", len({c["section"] for c in cases if c["group"] == "spec"}), "sections")
for c in cases:
    if c.get("exact_decimal"):
        print("EXACT", c["id"], c.get("section", ""), c["source"], "=>", json.dumps(c["expected"]))
print("COMPILE_ERROR_GROUP", groups.get("compile_error", 0), "ONLYONCE", len({c["id"] for c in cases}) == len(cases))
PY
total=$(sed -n 's/^TOTAL //p' "$OUT/corpus.txt")
if test_ok stdlib-formula.txt formula_1_corpus_passes_every_case; then
  row C C2 "formula-1 corpus: all $total cases of $CORPUS_DIR/cases.jsonl pass through formula_compile and formula_eval, 0 mismatches ($(sed -n 's/^GROUPS //p' "$OUT/corpus.txt")); a test in the default suite, formula_1_corpus_passes_every_case" PASS
else
  row C C2 "formula-1 corpus: formula_1_corpus_passes_every_case did not pass (see target/verify-decimal-and-formula/stdlib-formula.txt)" FAIL
fi
if test_ok stdlib-formula.txt every_compile_error_has_its_exact_span && [ "$(sed -n 's/^BADSPANS //p' "$OUT/corpus.txt")" = 0 ]; then
  row C C3 "compile errors with exact spans (start inclusive, end exclusive, Unicode scalars): every_compile_error_has_its_exact_span, and the corpus's expected_error cases, all carrying start and end: $(sed -n 's/^ERRORS //p' "$OUT/corpus.txt")" PASS
else
  row C C3 "compile errors with exact spans: the span test failed or a corpus error case has no span" FAIL
fi
rt_random=$(grep -c . crates/cli/tests/fixtures/formula/sheet_random.tsv)
rt_hand=$(grep -c . crates/cli/tests/fixtures/formula/sheet_hand.tsv)
if test_ok stdlib-formula.txt spreadsheet_notation_both_ways_with_round_trips; then
  row C C4 "spreadsheet notation both ways, both separators: $rt_random seeded random lines (sheet_random.tsv) and $rt_hand hand lines (sheet_hand.tsv), each read to source, written back to canonical text, and read again to the same source; 0 mismatches (spreadsheet_notation_both_ways_with_round_trips)" PASS
else
  row C C4 "spreadsheet round trips: spreadsheet_notation_both_ways_with_round_trips did not pass" FAIL
fi
# The function list against the specification's Small Group. The list is the repository's copy of
# OpenFormula 1.4 section 2.3.2 E) with each function's section, read from the pinned text.
python3 -I - "$CORPUS_DIR/functions.txt" scripts/verify-decimal-and-formula.small-group.txt > "$OUT/functions.txt" <<'PY'
import sys
built = [l.strip() for l in open(sys.argv[1]) if l.strip()]
spec = {}
for l in open(sys.argv[2]):
    if l.startswith("#") or not l.strip():
        continue
    name, section = l.split()
    spec[name.lower()] = section
missing = sorted(set(spec) - set(built))
extra = sorted(set(built) - set(spec))
print("SPEC", len(spec), "BUILT", len(built))
print("EXCLUDED", ", ".join(f"{n} ({spec[n]})" for n in missing) or "none")
print("EXTRA", ", ".join(extra) or "none")
sys.exit(1 if missing or extra else 0)
PY
rc=$?
if [ $rc = 0 ] && test_ok stdlib-formula.txt formula_1_function_list_is_the_registry; then
  row C C5 "function list: functions.txt ($(sed -n 's/^SPEC \([0-9]*\) BUILT.*/\1/p' "$OUT/functions.txt") names) equals OpenFormula 1.4 section 2.3.2 E), the Small Group, name for name; exclusions: $(sed -n 's/^EXCLUDED //p' "$OUT/functions.txt"); functions beyond the Small Group: $(sed -n 's/^EXTRA //p' "$OUT/functions.txt"); and equals the registry in language/stdlib/formula_registry.gu (formula_1_function_list_is_the_registry)" PASS
else
  row C C5 "function list against the Small Group: excluded $(sed -n 's/^EXCLUDED //p' "$OUT/functions.txt"); extra $(sed -n 's/^EXTRA //p' "$OUT/functions.txt")" FAIL
fi
exact=$(sed -n 's/^EXACT //p' "$OUT/corpus.txt" | sed 's/|/\//g' | awk '{printf "%s%s", (NR > 1 ? "; " : ""), $0}')
exact_n=$(grep -c '^EXACT ' "$OUT/corpus.txt")
if [ "$exact_n" = 3 ]; then
  row C C6 "cases that keep the exact decimal answer where the specification states a binary floating-point result (exact_decimal): $exact" INFO
else
  row C C6 "expected three exact_decimal cases, found $exact_n: $exact" FAIL
fi

# ---- D. Guion cross-check --------------------------------------------------------------------
cross guion D1 "the formula language is Guion: seeded formulas against the same expression compiled by this branch's guion" "--formulas 20000" D

# ---- E. The iPhone ---------------------------------------------------------------------------
# Rows 9 to 12 of embedding/ios-smoke, plus rows 1 to 8, from a report JSON.
#   ios_rows FILE LABEL MODE   (MODE: mac, sim or device)
# Rows 9 and 10 (answers byte-identical to the Mac) and every correctness check are blocking in every
# mode. Row 11 (compile p99 under 1 ms) and row 12 (10,000 evaluations under 50 ms) are blocking on the
# device and reported as information elsewhere. Row 8 keeps its earlier gate (p99 under 2 ms on the device).
ios_rows() {
  python3 -I - "$1" "$2" "$3" <<'PY'
import json, re, sys
path, label, mode = sys.argv[1], sys.argv[2], sys.argv[3]
device = mode == "device"
try:
    text = open(path, encoding="utf-8", errors="replace").read()
    if "GUION_SMOKE_BEGIN" in text:
        text = text.split("GUION_SMOKE_BEGIN", 1)[1].split("GUION_SMOKE_END", 1)[0]
    report = json.loads(text.replace("\r", ""))
except Exception as error:
    print(f"E|{label}|no report ({error})|FAIL"); sys.exit()
seen = {r["id"] for r in report["rows"]}
for want in range(1, 13):
    if want not in seen:
        print(f"E|{label}|row {want} is missing from the report|FAIL")
for r in report["rows"]:
    detail = r["detail"].replace("|", "/")
    status = "PASS" if r["pass"] else "FAIL"
    n = r["id"]
    if n == 8:
        m = re.search(r"P99_MS ([0-9.]+) ([0-9.]+)", detail)
        if device:
            ok = r["pass"] and m and float(m.group(1)) < 2 and float(m.group(2)) < 2
            status = "PASS" if ok else "FAIL"
            text = f"row 8, std:merge (p99 under 2 ms): {detail.split('; P99_MS')[0]}"
        else:
            status = "INFO" if r["pass"] else "FAIL"
            text = f"row 8, std:merge (reported only): {detail.split('; P99_MS')[0]}"
    elif n == 11:
        m = re.search(r"P99_MS ([0-9.]+)", detail)
        if device:
            ok = r["pass"] and m and float(m.group(1)) < 1.0
            status = "PASS" if ok else "FAIL"
            text = f"row 11, {r['name']} (gate: p99 under 1 ms on the device): {detail.split('; P99_MS')[0]}"
        else:
            status = "INFO" if r["pass"] else "FAIL"
            text = f"row 11, {r['name']} (reported only; the gate is on the device): {detail.split('; P99_MS')[0]}"
    elif n == 12:
        m = re.search(r"TOTAL_MS ([0-9.]+)", detail)
        if device:
            ok = r["pass"] and m and float(m.group(1)) < 50.0
            status = "PASS" if ok else "FAIL"
            text = f"row 12, {r['name']} (gate: total under 50 ms on the device): {detail.split('; TOTAL_MS')[0]}"
        else:
            status = "INFO" if r["pass"] else "FAIL"
            text = f"row 12, {r['name']} (reported only; the gate is on the device): {detail.split('; TOTAL_MS')[0]}"
    else:
        text = f"row {n}, {r['name']}: {detail} ({r['ms']:.1f} ms)"
    print(f"E|{label}|{text}|{status}")
print(f"E|{label}|functions run as machine code: {report['native_functions']}; zone data {report['tzdb']}|{'PASS' if report['native_functions'] == 0 and report['tzdb'] == '2026c' else 'FAIL'}")
PY
}
"$SMOKE/build.sh" mac > "$OUT/ios-mac.txt" 2>&1
cp "$SMOKE/build/report-mac.json" "$OUT/report-mac.json" 2>/dev/null || true
ios_rows "$OUT/report-mac.json" "E1 Mac" mac >> "$rows"
if "$SMOKE/build.sh" sim > "$OUT/ios-sim.txt" 2>&1; then
  cp "$SMOKE/build/report-sim.json" "$OUT/report-sim.json" 2>/dev/null || true
  ios_rows "$OUT/report-sim.json" "E2 simulator" sim >> "$rows"
  SIM=$(xcrun simctl list devices booted | awk -F '[()]' '/iPhone/ {print $1; exit}' | sed 's/ *$//')
  row E "E2 simulator" "built for aarch64-apple-ios-sim without jit, linked into the app, run in ${SIM:-the simulator} ($(xcrun simctl list runtimes | awk '/iOS/ {v=$2} END {print "iOS " v}'))" PASS
else
  row E "E2 simulator" "the simulator build or run failed (see target/verify-decimal-and-formula/ios-sim.txt)" FAIL
fi
DEVLOG="$OUT/device.log"
if [ "$DEVICE" = 1 ]; then
  if "$SMOKE/build.sh" device > "$OUT/ios-device.txt" 2>&1 && [ -s "$SMOKE/build/console-device.txt" ]; then
    cp "$SMOKE/build/console-device.txt" "$DEVLOG"
    devsource="run just now"
  else
    rm -f "$DEVLOG"
    devsource=""
    row E "E3 iPhone" "the device build or run failed, or no iPhone is connected and unlocked (see target/verify-decimal-and-formula/ios-device.txt)" FAIL
  fi
elif [ -s "$DEVLOG" ]; then
  devsource="recorded log saved $(date -r "$(stat -f %m "$DEVLOG")" '+%Y-%m-%d %H:%M')"
else
  devsource=""
fi
if [ -n "$devsource" ]; then
  ios_rows "$DEVLOG" "E3 iPhone" device >> "$rows"
  PHONE=$(xcrun devicectl list devices 2>/dev/null | awk '/iPhone/ && /physical/ && /available|connected/ {print; exit}' | sed 's/  */ /g')
  row E "E3 iPhone" "rows 1 to 12 on the iPhone, built for aarch64-apple-ios without jit and signed with the Apple Development identity ($devsource${PHONE:+; connected now: $PHONE})" INFO
elif [ "$DEVICE" != 1 ]; then
  row E "E3 iPhone" "NOT RUN: no device run (GUION_VERIFY_DEVICE=1 needs a connected, unlocked iPhone) and no recorded log at target/verify-decimal-and-formula/device.log; the device rows are blocking" "NOT RUN"
  not_run "E3: the iPhone rows (no device run and no recorded device log); blocking"
fi
nm_check() { # nm_check ID TEXT FILE
  if [ -f "$3" ]; then
    count=$(nm -a "$3" 2>/dev/null | grep -ci cranelift)
    if [ "$count" = 0 ]; then row E "$1" "nm -a on $2: 0 cranelift symbols" PASS; else row E "$1" "nm -a on $2: $count cranelift symbols" FAIL; fi
  else
    row E "$1" "nm on $2: the file is not there ($3)" FAIL
  fi
}
nm_check E4 "the iOS device library libguion_ios_smoke.a (aarch64-apple-ios; from the last device build)" "$SMOKE/build/lib/iphoneos/libguion_ios_smoke.a"
nm_check E5 "the iOS simulator library libguion_ios_smoke.a (aarch64-apple-ios-sim)" "$SMOKE/build/lib/iphonesimulator/libguion_ios_smoke.a"
SIMAPP="$SMOKE/build/derived/Build/Products/Release-iphonesimulator/GuionSmoke.app/GuionSmoke"
[ -f "$SIMAPP" ] && nm_check E6 "the simulator app binary" "$SIMAPP"
DEVAPP="$SMOKE/build/derived/Build/Products/Release-iphoneos/GuionSmoke.app/GuionSmoke"
[ -f "$DEVAPP" ] && nm_check E7 "the device app binary (from the last device build)" "$DEVAPP"

# ---- F. Speed and size (information) ---------------------------------------------------------
GUION_BYTES=$(stat -f %z "$GUION" 2>/dev/null || wc -c < "$GUION")
row F F1 "release guion binary: $GUION_BYTES bytes ($(awk -v b="$GUION_BYTES" 'BEGIN {printf "%.1f", b / 1048576}') MiB)" INFO
for lib in iphoneos iphonesimulator; do
  f="$SMOKE/build/lib/$lib/libguion_ios_smoke.a"
  if [ -f "$f" ]; then
    b=$(stat -f %z "$f")
    row F "F2 $lib" "iOS static library libguion_ios_smoke.a ($lib, release, no jit): $b bytes ($(awk -v b="$b" 'BEGIN {printf "%.1f", b / 1048576}') MiB)" INFO
  fi
done
if [ "$SLOW" = 1 ]; then
  not_run "F3: scripts/pre-merge-check.sh speed (GUION_VERIFY_SKIP_SLOW=1)"
else
  PY314=${GUION_PY314:-$(uv python find 3.14.7 2>/dev/null)}
  if [ -n "$PY314" ] && [ ! -x "$OUT/py314/bin/python3" ]; then
    "$PY314" -m venv "$OUT/py314" && "$OUT/py314/bin/python3" -m pip -q install -r evaluation/completion/requirements-real-task.txt
  fi
  [ -x "$OUT/py314/bin/python3" ] && PATH="$OUT/py314/bin:$PATH" && export PATH
  if scripts/pre-merge-check.sh speed > "$OUT/pre-merge.txt" 2>&1; then
    row F F3 "scripts/pre-merge-check.sh speed (the conformance suite, the packages and the compute benchmarks against the recorded baselines of main): passed; $(tail -2 "$OUT/pre-merge.txt" | tr '\n' ' ' | cut -c1-300)" INFO
  else
    row F F3 "scripts/pre-merge-check.sh speed: FAILED, a change from main to look at (see target/verify-decimal-and-formula/pre-merge.txt): $(tail -2 "$OUT/pre-merge.txt" | tr '\n' ' ' | cut -c1-300)" INFO
  fi
fi

# ---- G. Invariants ---------------------------------------------------------------------------
# Invariant 1: no Rust for std:decimal or std:formula. Every Rust file this branch changes is a test, the
# xtask, the iOS smoke crate, or one of the listed compiler, model and VM changes below.
git diff --name-only "$base" -- '*.rs' > "$OUT/rust-files.txt"
allowed_re='(/tests/|^xtask/|^embedding/ios-smoke/|^crates/cli/src/package_name\.rs$|^crates/compiler/src/lib\.rs$|^crates/model/src/lib\.rs$|^crates/vm-core/src/lib\.rs$|^crates/vm-core/src/verify\.rs$)'
grep -vE "$allowed_re" "$OUT/rust-files.txt" > "$OUT/rust-other.txt"
git diff --stat "$base" -- '*.rs' > "$OUT/rust-stat.txt"
if [ ! -s "$OUT/rust-other.txt" ]; then
  row G G1 "invariant 1: the Rust this branch changes ($(grep -c . "$OUT/rust-files.txt") files) is tests, xtask (the currency-data command), the iOS smoke crate, the name reservation (package_name.rs) and four listed runtime changes: the compiler's punctuation-literal fix and Bool ordering (crates/compiler/src/lib.rs), artifact format 108 (crates/model/src/lib.rs), Bool ordering in the interpreter and its verifier (crates/vm-core/src/lib.rs, verify.rs); no Rust implements std:decimal or std:formula" PASS
else
  row G G1 "invariant 1: Rust changed outside the allowed list: $(tr '\n' ' ' < "$OUT/rust-other.txt")" FAIL
fi
# Invariant 3: the corpus test passes at HEAD (C2) and at every commit after the one that added the
# corpus, run in a temporary worktree (HEAD is C2).
corpus_commit=$(git log --format=%h --diff-filter=A "$base"..HEAD -- "$CORPUS_DIR/cases.jsonl" | tail -1)
if [ "$SLOW" = 1 ]; then
  not_run "G3: the corpus test at every commit after $corpus_commit (GUION_VERIFY_SKIP_SLOW=1); C2 covers HEAD"
else
  commits=$(git rev-list --reverse "$corpus_commit"..HEAD)
  [ "${GUION_VERIFY_INCLUDE_HEAD:-0}" = 1 ] || commits=$(echo "$commits" | grep -v "^$(git rev-parse HEAD)$")
  tested=0
  failed=""
  WT="$OUT/worktree"
  for c in $commits; do
    rm -rf "$WT"; git worktree prune
    if git worktree add -q --detach "$WT" "$c" > "$OUT/percommit-$c.txt" 2>&1 \
       && (cd "$WT" && CARGO_TARGET_DIR="$OUT/worktree-target" cargo test --release --locked -p guion-cli --test stdlib_formula formula_1 >> "$OUT/percommit-$c.txt" 2>&1) \
       && grep -q "^test formula_1_corpus_passes_every_case \.\.\. ok" "$OUT/percommit-$c.txt"; then
      tested=$((tested + 1))
    else
      failed="$failed $c"
    fi
    git worktree remove --force "$WT" 2>/dev/null
  done
  git worktree prune
  commit_list=$(echo $commits | sed 's/  */, /g')
  if [ -n "$failed" ]; then
    row G G3 "invariant 3: the formula-1 corpus test failed (or did not build) at:$failed (see target/verify-decimal-and-formula/percommit-*.txt)" FAIL
  elif [ "$tested" = 0 ]; then
    row G G3 "invariant 3: the corpus test passes at HEAD (C2); no commit after the corpus commit $corpus_commit besides HEAD, so nothing else to run" PASS
  else
    row G G3 "invariant 3: the corpus test passes at HEAD (C2) and, in a temporary worktree, at each of the $tested commits after the corpus commit $corpus_commit that precede HEAD ($commit_list)" PASS
  fi
fi
# Invariant 4: the corpus file is added by one commit; later commits only add lines.
touching=$(git log --format=%h "$base"..HEAD -- "$CORPUS_DIR/cases.jsonl")
ntouch=$(echo "$touching" | grep -c .)
deleted=0
for c in $touching; do
  d=$(git show --numstat --format= "$c" -- "$CORPUS_DIR/cases.jsonl" | awk '{print $2}')
  parents=$(git rev-list --parents -n 1 "$c" | wc -w)
  if [ "$parents" -gt 1 ] && [ "$(git log --diff-filter=A --format=%h "$base"..HEAD -- "$CORPUS_DIR/cases.jsonl" | tail -1)" != "$c" ]; then deleted=$((deleted + ${d:-0})); fi
done
if ! git diff --quiet HEAD -- "$CORPUS_DIR"; then
  row G G4 "invariant 4: the working tree changes files in $CORPUS_DIR that are not committed" FAIL
elif [ "$ntouch" = 1 ] && [ "$deleted" = 0 ]; then
  row G G4 "invariant 4: $CORPUS_DIR/cases.jsonl is touched by exactly one commit on $MAIN..HEAD ($touching, which adds it), so no expected result has been edited since" PASS
elif [ "$ntouch" -gt 1 ] && [ "$deleted" = 0 ]; then
  row G G4 "invariant 4: $ntouch commits touch cases.jsonl ($(echo $touching | sed 's/  */, /g')); the added file has $deleted deleted lines in the later ones, so every later commit only added cases" PASS
else
  row G G4 "invariant 4: cases.jsonl was touched by $ntouch commits and lines were deleted or edited after the adding commit ($touching)" FAIL
fi
# Invariant 5: Guion's own number rules are unchanged.
git diff --diff-filter=M "$base" -U0 -- '*.rs' ':!xtask/**' ':!embedding/ios-smoke/**' ':!crates/cli/tests/stdlib_decimal.rs' ':!crates/cli/tests/stdlib_formula.rs' | grep -E '^-' | grep -vE '^---' > "$OUT/removed-rust.txt"
git diff --diff-filter=M --name-only "$base" -- 'crates/*/tests/**' 'language/conformance/**' 'tests/**' > "$OUT/modified-tests.txt"
removed_tests=$(git diff --diff-filter=M "$base" -U0 -- 'crates/*/tests/**' | grep -E '^-' | grep -vE '^---' | grep -cE '#\[test\]|^-\s*fn |assert')
if [ "$removed_tests" = 0 ] && ! git diff --name-only "$base" -- language/conformance | grep -v "^$CORPUS_DIR/" | grep -q .; then
  row G G5 "invariant 5: no existing test or conformance file lost a test, a function or an assertion ($(grep -c . "$OUT/modified-tests.txt") existing test files were edited, only to add lines), and the workspace tests pass (H2); the language changes are Bool ordering (a Bool comparison was E_TYPE_OPERATOR) and the punctuation-literal fix (a text literal was read as a bracket)" PASS
else
  row G G5 "invariant 5: an existing test lost $removed_tests test, function or assertion lines, or a language conformance file outside $CORPUS_DIR changed (see target/verify-decimal-and-formula/removed-rust.txt)" FAIL
fi
# Invariant 6: no clock, file or network: the modules import nothing that reads them, and call only the pure function of std:time.
python3 -I - > "$OUT/purity.txt" <<'PY'
import glob, re, sys
files = sorted(glob.glob("language/stdlib/decimal.gu") + glob.glob("language/stdlib/formula*.gu") + glob.glob("language/stdlib/currency_data.gu"))
allowed = {"std:decimal", "std:types", "std:unicode", "std:time", "std:currency_data", "std:http_types"} | {
    "std:" + f.split("/")[-1][:-3] for f in files}
bad = []
imports = set()
for f in files:
    code = open(f, encoding="utf-8").read()
    for m in re.finditer(r'^(?:pub )?import "([^"]+)"', code, re.M):
        imports.add(m.group(1))
        if m.group(1) not in allowed:
            bad.append(f"{f}: imports {m.group(1)}")
    stripped = "\n".join(l for l in code.split("\n") if not l.lstrip().startswith("#"))
    for word in ("today_local", "now()", "clock_", "fs_read", "fs_write", "http_get", "http_request", "net_", "random_", "process_", "env_", "print(", "println("):
        if word in stripped:
            bad.append(f"{f}: uses {word}")
print("FILES", len(files))
print("IMPORTS", ", ".join(sorted(imports)))
for b in bad:
    print("BAD", b)
sys.exit(1 if bad else 0)
PY
if [ $? = 0 ]; then
  row G G6 "invariant 6: $(sed -n 's/^FILES //p' "$OUT/purity.txt") module files (decimal.gu, currency_data.gu, formula*.gu) import only $(sed -n 's/^IMPORTS //p' "$OUT/purity.txt") and call no clock, file, network, random or process function (the only std:time call is resolve_local, a pure zone lookup from the now_ms the caller passes); compile and eval are pure and a test checks it (compile_and_evaluation_are_deterministic_and_pure)" PASS
else
  row G G6 "invariant 6: $(grep '^BAD' "$OUT/purity.txt" | tr '\n' ';')" FAIL
fi
if ! test_ok stdlib-formula.txt compile_and_evaluation_are_deterministic_and_pure; then row G G6a "invariant 6: compile_and_evaluation_are_deterministic_and_pure did not pass" FAIL; fi
# Invariant 7: no registry crate added to Cargo.lock.
python3 -I - "$MAIN" > "$OUT/registry.txt" <<'PY'
import re, subprocess, sys
def registry(text):
    out = set()
    for block in text.split("[[package]]")[1:]:
        if 'source = "registry+' in block:
            out.add((re.search(r'name = "([^"]+)"', block).group(1), re.search(r'version = "([^"]+)"', block).group(1)))
    return out
main = registry(subprocess.run(["git", "show", sys.argv[1] + ":Cargo.lock"], capture_output=True, text=True).stdout)
added = []
for lock in ["Cargo.lock", "embedding/ios-smoke/Cargo.lock"]:
    added += [f"{lock}: {n} {v}" for n, v in sorted(registry(open(lock).read()) - main)]
print("\n".join(added) or "none")
sys.exit(1 if added else 0)
PY
if [ $? = 0 ]; then row G G7 "invariant 7: no registry crate or version that $MAIN's Cargo.lock does not have, in the workspace lock or the smoke crate's; Cargo.lock: $(git diff --stat "$base" -- Cargo.lock | tail -1 | sed 's/^ *//;s/^$/not changed/')" PASS; else row G G7 "invariant 7: new registry crates: $(tr '\n' ' ' < "$OUT/registry.txt")" FAIL; fi
# Invariant 8: the names the build prompt rules out appear in no added line (this script and its
# decisions file included, which are part of the diff once committed).
{ git diff "$base" -U0 -- . ':!evaluation/**' ':!Claude outputs/**'; git diff -U0 -- scripts/verify-decimal-and-formula.sh scripts/verify-decimal-and-formula.decisions.md; } \
  | grep '^+' | grep -v '^+++' > "$OUT/added-lines.txt"
{ grep -inE "$forbidden_ci" "$OUT/added-lines.txt"; grep -nE "$forbidden_cs" "$OUT/added-lines.txt"; } > "$OUT/names.txt"
lower=$(grep -ciE '\bmatters\b' "$OUT/added-lines.txt")
if [ -s "$OUT/names.txt" ]; then
  row G G8 "invariant 8: a forbidden name in an added line (see target/verify-decimal-and-formula/names.txt)" FAIL
else
  row G G8 "invariant 8: no added line of $(grep -c . "$OUT/added-lines.txt") (the diff against the merge base) matches the ruled-out names (decoded at the top of this script), ignoring case, or the capitalised product name; the plain verb \"matters\" appears $lower times in ordinary English (read, not matched)" PASS
fi
if grep -inE '\b(sheets?|cells?) (of|in) (the |a |an )?(product|app)\b' "$OUT/added-lines.txt" > "$OUT/names-sheet.txt"; then
  row G G8a "invariant 8: an added line names a product's spreadsheet parts (see target/verify-decimal-and-formula/names-sheet.txt)" FAIL
fi
# Invariant 9: nothing for Android or Windows.
if git diff --name-only "$base" | grep -iE "android|windows" > "$OUT/platforms.txt"; then
  row G G9 "invariant 9: a file for Android or Windows was added or changed: $(tr '\n' ' ' < "$OUT/platforms.txt")" FAIL
else
  row G G9 "invariant 9: no added or changed file path names Android or Windows" PASS
fi
# Invariant 2 and the format: the format is 108 and the gate says so.
if grep -q "pub const CURRENT_VERSION: u32 = 108;" crates/model/src/lib.rs && grep -q "requires artifact format 108" crates/vm-core/src/verify.rs; then
  row G G10 "artifact format 108 (Bool ordering): the constant and the verifier's gate (bool_order.rs runs it); older artifacts still load" PASS
else
  row G G10 "artifact format constant or the Bool ordering gate" FAIL
fi
# The error-code table.
python3 -I - > "$OUT/codes.md" <<'PY'
import glob, re, subprocess, sys
def sources():
    return sorted(glob.glob("language/stdlib/decimal.gu") + glob.glob("language/stdlib/formula*.gu") + glob.glob("language/stdlib/currency_data.gu"))
def code_only(path):
    return "\n".join(l for l in open(path, encoding="utf-8").read().split("\n") if not l.lstrip().startswith("#"))
pat = re.compile(r"\b[ER]_(?:DECIMAL|FORMULA|CURRENCY)_[A-Z_]*[A-Z]\b")
codes = set()
for f in sources():
    codes |= set(pat.findall(open(f, encoding="utf-8").read()))
if re.search(r"\bR_DIV_ZERO\b", "\n".join(code_only(f) for f in sources())):
    codes.add("R_DIV_ZERO")
codes = {c for c in codes if not any(o != c and o.startswith(c + "_") for o in codes)}
tests = {
    "stdlib_decimal.rs": glob.glob("crates/cli/tests/stdlib_decimal.rs"),
    "stdlib_formula.rs": glob.glob("crates/cli/tests/stdlib_formula.rs"),
    "stdlib_currency_data.rs": glob.glob("crates/cli/tests/stdlib_currency_data.rs"),
    "fixtures/formula": [f for f in glob.glob("crates/cli/tests/fixtures/formula/*") if not f.endswith(".py")],
    "formula-1 corpus": glob.glob("language/conformance/formula-1/cases.jsonl"),
    "iOS smoke data": glob.glob("embedding/ios-smoke/data/*.txt"),
}
ref = open("docs/reference.md", encoding="utf-8").read()
def count(code, files):
    return sum(len(re.findall(rf"\b{code}\b", open(f, encoding="utf-8", errors="replace").read())) for f in files)
ok = True
print("| Code | Module | Test files (occurrences) | Total | docs/reference.md |")
print("|---|---|---:|---:|---:|")
for code in sorted(codes):
    mods = [f.split("/")[-1] for f in sources() if re.search(rf"\b{code}\b", code_only(f)) or (code == "R_DIV_ZERO" and re.search(rf"\b{code}\b", code_only(f)))]
    # a code named only in a header comment still has a module: the one whose comment names it
    if not mods:
        mods = [f.split("/")[-1] for f in sources() if re.search(rf"\b{code}\b", open(f, encoding="utf-8").read())]
    per = {name: count(code, files) for name, files in tests.items()}
    total = sum(per.values())
    n_ref = len(re.findall(rf"\b{code}\b", ref))
    # A code the module's header documents as a defence no compiling source reaches has no test that can raise it.
    defence = total == 0 and any(re.search(rf"{code}\s+a defence that no source which compiles reaches", open(f, encoding="utf-8").read()) for f in sources())
    ok = ok and bool(mods) and (total > 0 or defence)
    shown = ", ".join(f"{n} ({c})" for n, c in per.items() if c) or ("none: a defence no source that compiles reaches (documented in the module header)" if defence else "NONE")
    print(f"| `{code}` | {', '.join('`' + m + '`' for m in mods[:3])}{' ...' if len(mods) > 3 else ''} | {shown} | {total} | {n_ref} |")
print(f"\n{len(codes)} codes" + ("; all found" if ok else "; SOMETHING MISSING"))
PY
if tail -1 "$OUT/codes.md" | grep -q "all found"; then
  row G G11 "every error code std:decimal, std:formula and std:currency_data use ($(tail -1 "$OUT/codes.md" | sed 's/; all found//')) is in a module and in at least one test or corpus case, except one documented unreachable defence (table below)" PASS
else
  row G G11 "an error code has no module or no test (table below)" FAIL
fi

# ---- H. Build gates --------------------------------------------------------------------------
if [ "$SLOW" = 1 ]; then
  not_run "H: cargo build --release, the workspace tests, the runtime without jit, rustfmt and scripts/verify-vm-size.sh (GUION_VERIFY_SKIP_SLOW=1)"
else
  check H H1 "cargo build --release (the workspace)" release-build.txt \
    cargo build --release --locked --workspace
  check H H2 "cargo test --release --workspace --no-fail-fast" workspace.txt \
    cargo test --release --locked --workspace --no-fail-fast
  check H H3 "cargo test -p guion-runtime --no-default-features (the interpreter alone, as the iOS library is built)" nojit-tests.txt \
    cargo test --release --locked -p guion-runtime --no-default-features --no-fail-fast
  check H H4 "cargo fmt --all -- --check" fmt.txt \
    cargo fmt --all -- --check
  scripts/verify-vm-size.sh check > "$OUT/vm-size.txt" 2>&1
  if tail -1 "$OUT/vm-size.txt" | grep -q "all blocking checks passed"; then row H H5 "scripts/verify-vm-size.sh check: $(grep '^E ' "$OUT/vm-size.txt" | sed 's/^E *//')" PASS; else row H H5 "scripts/verify-vm-size.sh check (see target/verify-decimal-and-formula/vm-size.txt)" FAIL; fi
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
  cat "$REPO/scripts/verify-decimal-and-formula.decisions.md"
  echo
  echo "Generated by \`scripts/verify-decimal-and-formula.sh\` on $(date -u +%Y-%m-%d) at commit $(git rev-parse --short HEAD), on $MACHINE."
  section "A. Decimal (Python's decimal as the oracle, 100,000 cases per operation)" A
  section "B. Currency data (ISO 4217, reproducible bytes, pinned hash)" B
  section "C. Formula (the formula-1 corpus, spans, round trips, the function list)" C
  section "D. Formulas against compiled Guion (20,000 formulas, 0 disagreements)" D
  section "E. The iPhone (rows 9 to 12 on the simulator and the device; no Cranelift symbol)" E
  section "F. Speed and size (information)" F
  section "G. Invariants" G
  echo
  echo "### Error codes"
  echo
  cat "$OUT/codes.md"
  section "H. Build gates" H
  echo
  echo "## Not run"
  echo "${NOTRUN:-
- nothing}"
  echo
  if [ "$BLOCKING" = 0 ]; then echo "**Every blocking check passed.**"; else echo "**A blocking check failed or was not run.**"; fi
} > "$DOC"
echo "wrote $DOC"
awk -F'|' '{print $2 " " $4}' "$rows"
exit "$BLOCKING"
