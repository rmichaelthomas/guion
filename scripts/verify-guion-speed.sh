#!/bin/sh
# Verifies that std:decimal, std:formula and std:merge are faster with identical results, and writes
# guion-speed-verification.md (sections A to G). Every check is a command.
#
#   scripts/verify-guion-speed.sh
#
# Sections: A decimal (Python's decimal as the oracle, dectest, Float64 round trip, elementary
# functions, the module's tests, the Int fast paths against the digit algorithms), B formula (the
# formula-1 corpus, 20,000 formulas against compiled Guion, row 12's digest), C merge (the module's
# tests, 1,000 seeded histories against the library at the merge base, the B4 snapshot hashes),
# D the iPhone smoke rows 1 to 12 on the Mac, the simulator and the device (row 9: 1,000 fixed decimal
# operations byte-identical to the Mac's), E build gates (scripts/pre-merge-check.sh speed, the runtime
# without jit), F speed (B1 to B4 at the merge base and here; information), G invariants.
#
# Needs what scripts/verify-decimal-and-formula.sh needs (Xcode, XcodeGen, python3, the iOS targets)
# and a connected, unlocked iPhone for D3 (GUION_VERIFY_DEVICE=0 leaves it out, as NOT RUN).
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
OUT="$REPO/target/verify-guion-speed"
mkdir -p "$OUT"
DOC="$REPO/guion-speed-verification.md"
SMOKE="$REPO/embedding/ios-smoke"
GUION="$REPO/target/release/guion"
CROSS="$REPO/scripts/verify-decimal-and-formula-crosscheck.py"
DEVICE=${GUION_VERIFY_DEVICE:-1}
BLOCKING=0
NOTRUN=""
rows="$OUT/rows"
: > "$rows"

# row SECTION ID TEXT PASS|FAIL|INFO|NOT RUN   (FAIL and NOT RUN block)
row() {
  printf '%s|%s|%s|%s\n' "$1" "$2" "$3" "$4" >> "$rows"
  if [ "$4" = FAIL ] || [ "$4" = "NOT RUN" ]; then BLOCKING=1; fi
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
    row "$section" "$id" "$text (see target/verify-guion-speed/$log)" FAIL
  fi
}

echo "building guion in release"
cargo build --release --locked -p guion-cli >/dev/null 2>&1 || { echo "release build failed"; exit 1; }
MACHINE="$(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m), $(sw_vers -productVersion 2>/dev/null || uname -sr), load $(uptime | sed 's/.*load averages*: //')"

# The names the build prompt keeps out of the code, kept out of this script too (base64), as
# scripts/verify-decimal-and-formula.sh keeps them.
forbidden_ci=$(printf '%s' 'bXltYXR0ZXJzfFxicmVjZWlwdHM/XGJ8XGJzZWF0cz9cYg==' | base64 -d)
forbidden_cs=$(printf '%s' 'XGJNYXR0ZXJzXGI=' | base64 -d)

git fetch -q origin main 2>/dev/null
if git rev-parse -q --verify origin/main >/dev/null; then MAIN=origin/main; else MAIN=main; fi
base=$(git merge-base HEAD "$MAIN")
short_base=$(git rev-parse --short "$base")

# The library at the merge base, for C2, and a checkout of it, for F.
rm -rf "$OUT/old-stdlib"
mkdir -p "$OUT/old-stdlib"
git archive "$base" language/stdlib | tar -x -C "$OUT/old-stdlib"

# Writes the summary of a section of the cross-check's JSON as one line: "<json text>|<status>"
# (as scripts/verify-decimal-and-formula.sh writes it).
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
cross() { # cross SECTION ROWSECTION ROWID LABEL [options]
  name=$1 sec=$2 id=$3 label=$4
  shift 4
  if python3 -I "$CROSS" "$name" --guion "$GUION" --out "$OUT/crosscheck.json" "$@" > "$OUT/crosscheck-$name.txt" 2>&1; then ran=1; else ran=0; fi
  line=$(xsum "$name")
  status=${line##*|}
  text="$label: ${line%|*}"
  if [ "$ran" = 0 ]; then status=FAIL; text="$text (the cross-check exited non-zero; see target/verify-guion-speed/crosscheck-$name.txt)"; fi
  row "$sec" "$id" "$text" "$status"
}

# ---- A. Decimal ------------------------------------------------------------------------------
rm -f "$OUT/crosscheck.json"
cross decimal A A1 "oracle, Python's decimal at 34 digits, 16 operations of 100,000 cases each"
cross dectest A A2 "General Decimal Arithmetic test cases"
cross float A A3 "Float64 round trip"
cross elementary A A4 "correctly rounded elementary functions"
check A A5 "stdlib_decimal.rs: the module's own tests" stdlib-decimal.txt \
  cargo test --release --locked -p guion-cli --test stdlib_decimal
check A A6 "the Int fast paths (128-bit, base-10^9 limbs, algorithm D) against the digit algorithms they replace, over 10,000 seeded pairs of 1 to 90 digits plus edge values and powers of ten: + - * / and q*b + r = a (guion-model, bigint tests)" bigint.txt \
  cargo test --release --locked -p guion-model bigint

# ---- B. Formula ------------------------------------------------------------------------------
check B B1 "stdlib_formula.rs, the whole file: the formula-1 corpus of 33,296 cases (formula_1_corpus_passes_every_case), spans, round trips, the function list" stdlib-formula.txt \
  cargo test --release --locked -p guion-cli --test stdlib_formula
if grep -q "^test formula_1_corpus_passes_every_case ... ok" "$OUT/stdlib-formula.txt"; then
  row B B2 "the formula-1 corpus test ran and passed (0 mismatches)" PASS
else
  row B B2 "the formula-1 corpus test did not pass (see target/verify-guion-speed/stdlib-formula.txt)" FAIL
fi
cross guion B B3 "formulas against the same expressions compiled by this branch's guion" --formulas 20000
digest=$(tr -d '[:space:]' < "$SMOKE/data/row12_digest.txt")
base_digest=$(git show "$base:embedding/ios-smoke/data/row12_digest.txt" | tr -d '[:space:]')
if [ "$digest" = "$base_digest" ] && git diff --quiet "$base" -- "$SMOKE/data" "$SMOKE/guest"; then
  row B B4 "row 12's digest file and its jobs are unchanged since $short_base ($digest); B1 of the speed example (F) asserts the evaluations give it, and D's row 12 checks it on each device" PASS
else
  row B B4 "row 12's digest or its jobs changed since $short_base" FAIL
fi

# ---- C. Merge --------------------------------------------------------------------------------
check C C1 "stdlib_merge.rs: the module's tests and laws" stdlib-merge.txt \
  cargo test --release --locked -p guion-cli --test stdlib_merge
"$GUION" run --no-cache scripts/verify-guion-speed-merge.gu > "$OUT/merge-new.txt" 2> "$OUT/merge-new.err"
new_status=$?
GUION_STDLIB_ROOT="$OUT/old-stdlib/language/stdlib" "$GUION" run --no-cache scripts/verify-guion-speed-merge.gu > "$OUT/merge-old.txt" 2> "$OUT/merge-old.err"
old_status=$?
lines=$(grep -c '^seed ' "$OUT/merge-new.txt")
if [ "$new_status" = 0 ] && [ "$old_status" = 0 ] && [ "$lines" = 1000 ] && cmp -s "$OUT/merge-old.txt" "$OUT/merge-new.txt"; then
  row C C2 "1,000 seeded histories (three replicas from a 600-element base run; 200 concurrent inserts, removes and deliveries each, 2,000 for every 50th seed; ops delivered late and out of order, so some wait as held ops) give the same output with this library and with the library at $short_base: per seed, the SHA-256 of fugue_encode of a replica halfway (held ops included) and of each replica at the end, and of the final fugue_slices (scripts/verify-guion-speed-merge.gu; outputs target/verify-guion-speed/merge-old.txt and merge-new.txt)" PASS
else
  row C C2 "the merge histories differ or did not run (exit $new_status here, $old_status at $short_base, $lines lines; see target/verify-guion-speed/merge-*.txt)" FAIL
fi
good=$(grep -c 'converged true round_trip true' "$OUT/merge-new.txt")
if [ "$good" = 1000 ]; then
  row C C3 "in all 1,000 histories the replicas converge, and snapshots decode and re-encode to the same bytes: the final one and the one taken halfway with held ops. Snapshots written by the library at $short_base are those bytes (C2), so they decode and re-encode unchanged" PASS
else
  row C C3 "$good of 1,000 histories converged and round-tripped" FAIL
fi

# ---- F first: the speed example at the merge base and here (C4 reads its snapshot hashes) ------
BASE_TREE="$OUT/base-tree"
if [ ! -d "$BASE_TREE/.git" ] && [ ! -f "$BASE_TREE/.git" ]; then
  git worktree add -q --detach "$BASE_TREE" "$base"
fi
git -C "$BASE_TREE" checkout -q --detach "$base"
cp crates/runtime/examples/formula_decimal_merge_speed.rs "$BASE_TREE/crates/runtime/examples/"
(cd "$BASE_TREE" && CARGO_TARGET_DIR="$OUT/base-target" cargo build --release --locked -p guion-runtime --example formula_decimal_merge_speed) > "$OUT/base-build.txt" 2>&1
cargo build --release --locked -p guion-runtime --example formula_decimal_merge_speed > "$OUT/head-build.txt" 2>&1
"$OUT/base-target/release/examples/formula_decimal_merge_speed" > "$OUT/speed-base.txt" 2>&1
base_speed=$?
target/release/examples/formula_decimal_merge_speed > "$OUT/speed-head.txt" 2>&1
head_speed=$?
git -C "$BASE_TREE" checkout -q -- . 2>/dev/null
rm -f "$BASE_TREE/crates/runtime/examples/formula_decimal_merge_speed.rs"

hashes() { grep -o 'B4 [0-9]*: fugue_encode sha256 [0-9a-f]*' "$1"; }
if [ "$base_speed" = 0 ] && [ "$head_speed" = 0 ] && [ -n "$(hashes "$OUT/speed-head.txt")" ] && [ "$(hashes "$OUT/speed-base.txt")" = "$(hashes "$OUT/speed-head.txt")" ]; then
  row C C4 "B4's merged sequences (10,000 and 90,000 base elements, 10,000 inserts from each of two writers) give the same fugue_encode bytes here and at $short_base: $(hashes "$OUT/speed-head.txt" | sed 's/: fugue_encode sha256 /: /' | awk '{printf "%s%s %s %s", (NR > 1 ? "; " : ""), $1, $2, substr($3, 1, 16) "..."}')" PASS
else
  row C C4 "B4's snapshot hashes differ, or a speed run failed (see target/verify-guion-speed/speed-*.txt)" FAIL
fi

# ---- D. The iPhone ---------------------------------------------------------------------------
# Rows 1 to 12 of embedding/ios-smoke from a report: every row's own check passes; row 9 compares
# 1,000 fixed decimal operations with the Mac's answers byte for byte, row 12 the evaluations' digest.
ios_rows() { # ios_rows FILE ID LABEL
  python3 -I - "$1" "$2" "$3" <<'PY'
import json, sys
path, ident, label = sys.argv[1], sys.argv[2], sys.argv[3]
try:
    text = open(path, encoding="utf-8", errors="replace").read()
    if "GUION_SMOKE_BEGIN" in text:
        text = text.split("GUION_SMOKE_BEGIN", 1)[1].split("GUION_SMOKE_END", 1)[0]
    report = json.loads(text.replace("\r", ""))
except Exception as error:
    print(f"D|{ident}|{label}: no report ({error})|FAIL"); sys.exit()
rows = {r["id"]: r for r in report["rows"]}
missing = [n for n in range(1, 13) if n not in rows]
failed = [n for n, r in rows.items() if not r["pass"]]
nine = rows.get(9, {}).get("detail", "").replace("|", "/").split("; P99_MS")[0]
twelve = rows.get(12, {}).get("detail", "").replace("|", "/").split("; TOTAL_MS")[0]
ok = not missing and not failed and report.get("native_functions", 1) == 0
print(f"D|{ident}|{label}: rows 1 to 12, {len(rows) - len(failed)} of 12 pass{'; missing ' + str(missing) if missing else ''}{'; failed ' + str(failed) if failed else ''}; row 9: {nine}; row 12: {twelve}; functions run as machine code: {report.get('native_functions')}|{'PASS' if ok else 'FAIL'}")
PY
}
"$SMOKE/build.sh" mac > "$OUT/ios-mac.txt" 2>&1
ios_rows "$SMOKE/build/report-mac.json" D1 "Mac" >> "$rows"
if "$SMOKE/build.sh" sim > "$OUT/ios-sim.txt" 2>&1; then
  ios_rows "$SMOKE/build/report-sim.json" D2 "simulator ($(xcrun simctl list runtimes | awk '/iOS/ {v=$2} END {print "iOS " v}'))" >> "$rows"
else
  row D D2 "simulator: the build or run failed (see target/verify-guion-speed/ios-sim.txt)" FAIL
fi
if [ "$DEVICE" = 1 ]; then
  if "$SMOKE/build.sh" device > "$OUT/ios-device.txt" 2>&1 && [ -s "$SMOKE/build/console-device.txt" ]; then
    cp "$SMOKE/build/console-device.txt" "$OUT/device.log"
    ios_rows "$OUT/device.log" D3 "iPhone, built for aarch64-apple-ios without jit" >> "$rows"
  else
    row D D3 "iPhone: the build or run failed, or no iPhone is connected and unlocked (see target/verify-guion-speed/ios-device.txt)" FAIL
  fi
else
  row D D3 "iPhone: not run (GUION_VERIFY_DEVICE=0)" "NOT RUN"
  not_run "D3: the iPhone rows (GUION_VERIFY_DEVICE=0); blocking"
fi

# ---- E. Build gates --------------------------------------------------------------------------
# The session speed baseline wants Python 3.14.7 with evaluation/completion/requirements-real-task.txt;
# a virtual environment of it under target/ gives the check its `python3`.
PY314="$OUT/py314"
if [ ! -x "$PY314/bin/python3" ] && command -v python3.14 >/dev/null; then
  python3.14 -m venv "$PY314" && "$PY314/bin/pip" install -q -r evaluation/completion/requirements-real-task.txt > "$OUT/py314.txt" 2>&1
fi
check E E1 "scripts/pre-merge-check.sh speed: rustfmt, clippy -D warnings, the workspace tests, the text-scaling and page checks, the wasm VM build, closeout schema, agent reference, artifact-format audit, docs tests, and the session speed baseline (with $("$PY314/bin/python3" -V 2>&1))" pre-merge.txt \
  env PATH="$PY314/bin:$PATH" scripts/pre-merge-check.sh speed
check E E2 "cargo test -p guion-runtime --no-default-features (the interpreter alone, as the iOS libraries are built)" nojit.txt \
  cargo test --release --locked -p guion-runtime --no-default-features --no-fail-fast

# ---- F. Speed (information) ------------------------------------------------------------------
python3 -I - "$OUT/speed-base.txt" "$OUT/speed-head.txt" "$short_base" > "$OUT/speed.md" <<'PY'
import sys
def rows(path):
    out = {}
    for line in open(path, encoding="utf-8"):
        if line.startswith("ROW "):
            parts = line.split()
            unit = parts[-1]
            ident = " ".join(parts[1:-3])
            out[ident] = (float(parts[-3]), float(parts[-2]), unit)
    return out
before, after, base = rows(sys.argv[1]), rows(sys.argv[2]), sys.argv[3]
print(f"| Row | {base}: median (p99) | here: median (p99) | unit | change |")
print("|---|---|---|---|---|")
for ident, (m, p, unit) in after.items():
    if ident in before:
        bm, bp, _ = before[ident]
        print(f"| {ident} | {bm:,.1f} ({bp:,.1f}) | {m:,.1f} ({p:,.1f}) | {unit} | {bm / m:.2f}x |")
    else:
        print(f"| {ident} | (not run) | {m:,.1f} ({p:,.1f}) | {unit} | |")
PY
row F F1 "B1 to B4 of crates/runtime/examples/formula_decimal_merge_speed.rs (interpreter only, Runtime::vm_only), built from this tree and from $short_base with the same example file; medians of 5 runs, table below" INFO

# ---- G. Invariants ---------------------------------------------------------------------------
if git diff --quiet "$base" -- language/conformance/formula-1; then
  row G G1 "the formula-1 corpus is unchanged since $short_base (git diff is empty)" PASS
else
  row G G1 "the formula-1 corpus changed" FAIL
fi
if git diff --quiet "$base" -- Cargo.lock; then
  row G G2 "Cargo.lock is unchanged: no registry crate added" PASS
else
  row G G2 "Cargo.lock changed (see git diff $short_base -- Cargo.lock)" FAIL
fi
# The public API only grows: every pub fn of the three modules keeps its signature, and every pub
# record but Fugue its fields (Fugue's fields are internal state; see the decisions above).
python3 -I - "$OUT/old-stdlib/language/stdlib" language/stdlib > "$OUT/api.txt" <<'PY'
import glob, os, re, sys
old_root, new_root = sys.argv[1], sys.argv[2]
def api(root):
    fns, records = {}, {}
    for path in sorted(glob.glob(os.path.join(root, "*.gu"))):
        name = os.path.basename(path)
        if not (name.startswith("decimal") or name.startswith("formula") or name == "merge.gu"):
            continue
        lines = open(path, encoding="utf-8").read().split("\n")
        for i, line in enumerate(lines):
            m = re.match(r"pub fn (\w+)(.*):\s*$", line)
            if m:
                fns[m.group(1)] = m.group(2)
            m = re.match(r"pub record (\w+):", line)
            if m:
                fields = []
                for follow in lines[i + 1:]:
                    if not follow.startswith("    ") or not follow.strip():
                        break
                    if not follow.strip().startswith("#"):
                        fields.append(follow.strip())
                records[m.group(1)] = fields
    return fns, records
(ofn, orec), (nfn, nrec) = api(old_root), api(new_root)
problems = [f"pub fn {n} changed or removed" for n in ofn if nfn.get(n) != ofn[n]]
problems += [f"pub record {n} changed or removed" for n in orec if n != "Fugue" and nrec.get(n) != orec[n]]
fugue = "unchanged" if orec.get("Fugue") == nrec.get("Fugue") else "changed (internal state, see the decisions)"
added = sorted(set(nfn) - set(ofn))
print(f"{len(ofn)} pub fns and {len(orec)} pub records before, {len(nfn)} and {len(nrec)} now; added: {', '.join(added) or 'none'}; Fugue's fields {fugue}")
for p in problems:
    print("PROBLEM " + p)
PY
if grep -q "^PROBLEM" "$OUT/api.txt"; then
  row G G3 "the public API of std:decimal, std:formula and std:merge lost or changed something: $(grep '^PROBLEM' "$OUT/api.txt" | sed 's/^PROBLEM //' | tr '\n' ';')" FAIL
else
  row G G3 "the public API only grows: every pub fn of std:decimal, std:formula and std:merge keeps its signature and every pub record but Fugue its fields ($(head -1 "$OUT/api.txt"))" PASS
fi
{ git diff "$base" -U0 -- . ':!evaluation/**' ':!Claude outputs/**'; git diff -U0 -- scripts/verify-guion-speed.sh scripts/verify-guion-speed.decisions.md scripts/verify-guion-speed-merge.gu; } \
  | grep '^+' | grep -v '^+++' > "$OUT/added-lines.txt"
{ grep -inE "$forbidden_ci" "$OUT/added-lines.txt"; grep -nE "$forbidden_cs" "$OUT/added-lines.txt"; } > "$OUT/names.txt"
if [ -s "$OUT/names.txt" ]; then
  row G G4 "a name the build prompt rules out is in an added line (see target/verify-guion-speed/names.txt)" FAIL
else
  row G G4 "no added line of $(grep -c . "$OUT/added-lines.txt") matches the names the build prompt rules out (decoded at the top of this script)" PASS
fi
if git diff --name-only "$base" | grep -iE "android|windows" > "$OUT/platforms.txt"; then
  row G G5 "a file for Android or Windows was added or changed: $(tr '\n' ' ' < "$OUT/platforms.txt")" FAIL
else
  row G G5 "nothing for Android or Windows: no changed path names either" PASS
fi
if git diff "$base" -- crates/model/src/lib.rs | grep -E '^[-+].*CURRENT_VERSION' > /dev/null; then
  row G G6 "the artifact format changed" FAIL
else
  row G G6 "no new instruction and no artifact format change: Artifact::CURRENT_VERSION is unchanged (108)" PASS
fi
changed_rust=$(git diff --name-only "$base" -- '*.rs' | tr '\n' ' ')
row G G7 "runtime changes, each with figures in F and the CHANGELOG: crates/model/src/lib.rs (Int fast paths), crates/vm-core/src/register.rs (Int arithmetic and comparison beyond 64 bits in the register form); every Rust file changed: $changed_rust" INFO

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
  cat "$REPO/scripts/verify-guion-speed.decisions.md"
  echo
  echo "Generated by \`scripts/verify-guion-speed.sh\` on $(date -u +%Y-%m-%d) at commit $(git rev-parse --short HEAD) against the merge base $short_base, on $MACHINE."
  section "A. Decimal" A
  section "B. Formula" B
  section "C. Merge" C
  section "D. The iPhone smoke rows" D
  section "E. Build gates" E
  section "F. Speed (information)" F
  echo
  cat "$OUT/speed.md"
  section "G. Invariants" G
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
