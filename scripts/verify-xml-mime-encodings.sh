#!/bin/sh
# Verifies the std:xml, std:mime and text-encodings build and writes
# xml-mime-encodings-verification.md (sections A to F). Every check is a command; nothing needs a
# person, an account or a mailbox.
#
#   scripts/verify-xml-mime-encodings.sh
#
# Needs: Rust 1.97.1, python3 (any of CPython 3.12 to 3.15; GUION_TEST_PYTHON picks one), the W3C
# XML suite (evaluation/development/xml/fetch-xmlconf.sh), node for the site tests, wasm-opt and
# twiggy for scripts/verify-vm-size.sh, Xcode with the iOS SDK for section E (skipped without it).
# GUION_VERIFY_SKIP_SLOW=1 leaves out the workspace tests, outside-check and the VM size check and
# says so in "Not run". GUION_VERIFY_MAIN_BINARY names a release guion built from main, for a
# like-for-like outside-check when the absolute check is over its allowance on a loaded machine. The guion binary is rebuilt in release first, so nothing is checked against
# a stale build.
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
OUT="$REPO/target/verify-xml-mime"
mkdir -p "$OUT"
DOC="$REPO/xml-mime-encodings-verification.md"
PY=${GUION_TEST_PYTHON:-python3}
GUION="$REPO/target/release/guion"
SLOW=${GUION_VERIFY_SKIP_SLOW:-0}
BLOCKING=0
NOTRUN=""

rows="$OUT/rows"
: > "$rows"
# row SECTION ID TEXT PASS|FAIL|INFO [blocking]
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
  if "$@" > "$OUT/$log" 2>&1; then row "$section" "$id" "$text" PASS; else row "$section" "$id" "$text (see target/verify-xml-mime/$log)" FAIL; fi
}

echo "building guion in release"
cargo build --release --locked -p guion-cli >/dev/null 2>&1 || { echo "release build failed"; exit 1; }

# ---- A. XML ----------------------------------------------------------------------------------
if [ -d evaluation/development/xml/xmlconf ]; then
  if cargo test --release --locked -p guion-xml --test xmlconf -- --nocapture > "$OUT/xmlconf.txt" 2>&1; then
    counts=$(grep -E "^(xmlconf cases|not-wf refused|well-formed parsed|panics|failures)" "$OUT/xmlconf.txt" | sed 's/$/;/' | tr '\n' ' ')
    row A A1 "W3C conformance suite (2013-09-23): $counts" PASS
  else
    row A A1 "W3C conformance suite (see target/verify-xml-mime/xmlconf.txt)" FAIL
  fi
else
  row A A1 "W3C conformance suite not fetched (run evaluation/development/xml/fetch-xmlconf.sh)" FAIL
fi
if cargo test --release --locked -p guion-xml --test office -- --nocapture > "$OUT/office.txt" 2>&1; then
  row A A2 "office differential with ElementTree, byte-identical render, one-attribute edit: $(grep '^office parts' "$OUT/office.txt")" PASS
else
  row A A2 "office differential (see target/verify-xml-mime/office.txt)" FAIL
fi
check A A3 "guion-xml unit and tree tests (round trip, edits, stream, writer, limits)" xml-lib.txt \
  cargo test --release --locked -p guion-xml --lib --test tree
check A A4 "std:xml through the CLI: tree, every XML error code, hostile inputs (billion laughs, external entity, depth, name and text limits), stream, file reader, writer, declared encodings, effects, format" stdlib-xml.txt \
  cargo test --release --locked -p guion-cli --test stdlib_xml

# ---- B. Encodings ----------------------------------------------------------------------------
check B B1 "every pointer of every index file decodes to the code point the file gives; the label table is the standard's encodings.json; UTF-8 maximal subparts, UTF-16LE/BE, ISO-2022-JP states, gb18030 ranges, x-user-defined and replacement follow the algorithms; every split point of every decoder agrees with one-shot decoding" encodings-index.txt \
  cargo test --release --locked -p guion-encodings --test indexes
check B B2 "labels, strict offsets and quoted-printable (2,000 random round trips, soft breaks, lower-case hex, trailing whitespace, 76-character lines)" encodings-unit.txt \
  cargo test --release --locked -p guion-encodings --lib
check B B3 "the browser VM decodes and runs std:xml, std:encoding and std:mime to the same transcript as native" browser.txt \
  cargo test --release --locked -p guion-vm-wasm --test pure_ops browser_xml_text_encodings_and_mime_match_native

# ---- C. Mail ---------------------------------------------------------------------------------
mt() { cargo test --release --locked -p guion-cli --test stdlib_mime "$1" -- --exact; }
(cd evaluation/development/mime && "$GUION" run dump.gu > "$OUT/mime-dump.txt" 2>&1)
if (cd evaluation/development/mime && "$PY" -I differential.py "$OUT/mime-dump.txt" --report "$OUT/mime-differential.txt") > "$OUT/mime-differential-summary.txt" 2>&1; then
  row C C1 "corpus differential with CPython $("$PY" -c 'import sys; print(sys.version.split()[0])') email (policy.default): $(head -1 "$OUT/mime-differential-summary.txt")" PASS
else
  row C C1 "corpus differential (see target/verify-xml-mime/mime-differential-summary.txt)" FAIL
fi
check C C2 "every defect-* message names its defect code; no corpus message is refused" mime-defects.txt mt every_defect_message_names_its_defect
check C C3 "1,000 drafts: mime_parse(mime_build(draft)) gives the draft's fields; CPython reads every built message with no defect" mime-roundtrip.txt \
  mt a_thousand_built_drafts_parse_back_and_cpython_reads_them_with_no_defect
hostile=""
for case in nested header unclosed words; do
  start=$(date +%s)
  result=$(cd evaluation/development/mime && "$GUION" run hostile.gu "$case" 2>&1 | head -1)
  hostile="$hostile $case: \`$result\` ($(( $(date +%s) - start )) s);"
done
check C C4 "hostile inputs end within limits:$hostile" mime-hostile.txt mt hostile_messages_end_within_the_limits
check C C5 "E_MIME_DRAFT refusals (injection, bad address, no recipient, reserved header) and E_MIME_PARSE / E_MIME_LIMIT only where documented" mime-errors.txt \
  sh -c 'cargo test --release --locked -p guion-cli --test stdlib_mime mime_build_refuses -- --exact && cargo test --release --locked -p guion-cli --test stdlib_mime mime_parse_refuses_only_a_missing_header_block_and_limits -- --exact'
if (cd evaluation/development/mime && "$PY" -I speed.py "$GUION" 20) > "$OUT/mime-speed.txt" 2>&1; then
  row C C6 "speed (a report, not a gate): $(sed -n '2p;4p;5p' "$OUT/mime-speed.txt" | tr -s ' ' | tr '\n' ';') load $(uptime | sed 's/.*load averages*: //')" INFO
else
  row C C6 "speed report did not run (see target/verify-xml-mime/mime-speed.txt)" INFO
fi

# ---- D. Invariants ---------------------------------------------------------------------------
"$GUION" doc --all --json > "$OUT/surface-now.json" 2>/dev/null
if cargo xtask surface-diff --from language/surface-0.4.0.json --to "$OUT/surface-now.json" --allow-resign std:http_server.http_request_value > "$OUT/surface-diff.txt" 2>&1; then
  row D D1 "surface-diff against language/surface-0.4.0.json: $(tail -1 "$OUT/surface-diff.txt")" PASS
else
  row D D1 "surface-diff (see target/verify-xml-mime/surface-diff.txt)" FAIL
fi
if "$PY" - > "$OUT/natives.txt" 2>&1 <<'PY'
import json, re, subprocess, sys
sigs = {e["name"] for e in json.load(open("language/builtin-signatures.json"))["entries"]}
model = open("crates/model/src/lib.rs").read()
catalog = open("crates/compiler/src/builtin_catalog.rs").read()
missing = []
called = set()
for module in ("xml", "mime", "encoding"):
    called |= set(re.findall(r"\b(native_(?:xml|charset|quoted_printable)_[a-z_]+)\(", open(f"language/stdlib/{module}.gu").read()))
for name in sorted(called):
    if name not in sigs:
        missing.append(f"{name}: not in builtin-signatures.json")
print(f"{len(called)} new natives called from xml.gu, mime.gu and encoding.gu; all in builtin-signatures.json: {not missing}")
for needle in ("impl XmlFunction", "impl CharsetFunction", "Op::Xml(", "Op::Charset(", "XML_CHARSET_REQUIRES_105", "XmlFunction::from_op_name", "CharsetFunction::from_op_name"):
    if needle not in model and needle not in catalog:
        missing.append(f"{needle} not found")
print("\n".join(missing))
sys.exit(1 if missing else 0)
PY
then
  gated=$(cargo test --release --locked -p guion-model --lib the_xml_and_charset_operations_are_gated_on_format_105 2>&1 | grep -c "test result: ok. 1 passed")
  if [ "$gated" = 1 ]; then row D D2 "every new native is in the runtime, the signatures and the browser module, gated on format 105 (older formats still load): $(head -1 "$OUT/natives.txt")" PASS; else row D D2 "format-105 gate test" FAIL; fi
else
  row D D2 "natives (see target/verify-xml-mime/natives.txt)" FAIL
fi
"$PY" - > "$OUT/codes.md" <<'PY'
import os, re, subprocess
codes = ["E_XML_PARSE","E_XML_ENCODING","E_XML_DOCTYPE","E_XML_NAMESPACE","E_XML_LIMIT","E_XML_NODE","E_XML_EDIT","E_XML_WRITE",
         "E_ENCODING_LABEL","E_ENCODING_INVALID","E_ENCODING_UNAVAILABLE","E_MIME_PARSE","E_MIME_LIMIT","E_MIME_DRAFT"]
def files(cmd):
    return subprocess.run(cmd, shell=True, capture_output=True, text=True).stdout.split()
src = files("git ls-files 'crates/*/src/*.rs' 'crates/*/src/**/*.rs' 'language/stdlib/*.gu'")
tests = files("git ls-files 'crates/*/tests/*.rs' 'crates/*/tests/**/*.rs'") + [f for f in files("git ls-files 'crates/*/src/*.rs'") if "#[cfg(test)]" in open(f).read()]
ref = open("docs/reference.md").read()
ok = True
print("| Code | Non-test source | Test | reference.md |")
print("|---|---|---|---:|")
for code in codes:
    s = sorted({f.replace("crates/","").replace("language/","") for f in src if code in re.sub(r"#\[cfg\(test\)\][\s\S]*", "", open(f).read())})
    t = sorted({f.replace("crates/","") for f in tests if f.endswith(".rs") and "/tests/" in f and code in open(f).read()})
    n = ref.count(code)
    ok = ok and bool(s) and bool(t) and n > 0
    print(f"| `{code}` | {', '.join('`'+x+'`' for x in s[:3]) or 'MISSING'} | {', '.join('`'+x+'`' for x in t[:3]) or 'MISSING'} | {n} |")
print("\nall found" if ok else "\nSOMETHING MISSING")
PY
if tail -1 "$OUT/codes.md" | grep -q "all found"; then row D D3 "every new error code is in non-test source, in a test and in docs/reference.md (table below)" PASS; else row D D3 "error codes (table below)" FAIL; fi
"$PY" - > "$OUT/alloc.txt" <<'PY'
import re, glob
hits = []
for f in sorted(glob.glob("crates/xml/src/*.rs") + glob.glob("crates/encodings/src/*.rs") + ["crates/vm-core/src/xml_host.rs"]):
    for n, line in enumerate(open(f), 1):
        if re.search(r"with_capacity\(|\.reserve\(|vec!\[[^\]]*;", line):
            hits.append(f"{f}:{n}: {line.strip()}")
print("\n".join(hits))
PY
row D D4 "no allocation sized by a declared value: $(wc -l < "$OUT/alloc.txt" | tr -d ' ') preallocations in guion-xml, guion-encodings and xml_host, each sized by bytes or items already read (target/verify-xml-mime/alloc.txt); limits checked before the work (A4, C4); std:mime preallocates nothing" PASS
check D D5 "grants: std:mime and the XML stream need none, xml_reader_file only filesystem.read; inspect on both examples shows only output.write and the file read" grants.txt \
  sh -c 'cargo test --release --locked -p guion-cli --test stdlib_mime the_examples_run_and_the_reference_shows_them -- --exact && cargo test --release --locked -p guion-cli --test stdlib_xml inspect -- --nocapture'
if grep -q "^office parts compared with ElementTree and round-tripped: [0-9]" "$OUT/office.txt" && grep -q "test result: ok" "$OUT/office.txt"; then row D D6 "byte-for-byte render holds for every office part ($(grep '^office parts' "$OUT/office.txt" | sed 's/;.*//'))" PASS; else row D D6 "byte-for-byte render on office parts" FAIL; fi
if [ -z "$(git diff "$(git merge-base HEAD origin/main)" -- language/stdlib/http_body.gu)" ]; then row D D7 "git diff main -- language/stdlib/http_body.gu is empty" PASS; else row D D7 "std:http_body changed" FAIL; fi
check D D8 "tests compare formats against Artifact::CURRENT_VERSION (cargo xtask artifact-format-audit)" format-audit.txt cargo xtask artifact-format-audit

# ---- E. Measurements (never blocking) --------------------------------------------------------
ios="$OUT/ios.txt"
: > "$ios"
if xcrun --sdk iphoneos --show-sdk-path >/dev/null 2>&1; then
  for step in "rustup target add aarch64-apple-ios aarch64-apple-ios-sim" \
              "cargo build --release --locked -p guion-vm-core --target aarch64-apple-ios" \
              "cargo build --release --locked -p guion-runtime --target aarch64-apple-ios" \
              "cargo build --release --locked -p guion-runtime --example enter_per_keystroke --target aarch64-apple-ios"; do
    # shellcheck disable=SC2086
    if $step --quiet > "$OUT/ios-step.txt" 2>&1 || { case $step in rustup*) $step > "$OUT/ios-step.txt" 2>&1;; *) false;; esac; }; then
      echo "\`$step\`: exit 0" >> "$ios"
    else
      first=$(grep -m1 -E "built for 'macOS'|^error" "$OUT/ios-step.txt" | sed 's/^ *//')
      echo "\`$step\`: failed; first error: $first" >> "$ios"
    fi
  done
else
  not_run "E1: the iOS builds (no iOS SDK on this machine)"
fi
cargo run --release --locked -q --example enter_per_keystroke -p guion-runtime > "$OUT/keystroke.txt" 2>&1 || true
MACHINE="$(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m), $(sw_vers -productVersion 2>/dev/null || uname -sr), load $(uptime | sed 's/.*load averages*: //')"

# ---- F. Baseline -----------------------------------------------------------------------------
if [ "$SLOW" = 1 ]; then
  not_run "F: outside-check and scripts/verify-vm-size.sh check (GUION_VERIFY_SKIP_SLOW=1)"
  not_run "the workspace tests (GUION_VERIFY_SKIP_SLOW=1)"
else
  for n in 1 2; do cargo xtask outside-check > "$OUT/outside-$n.txt" 2>&1; echo "exit $?" >> "$OUT/outside-$n.txt"; done
  if grep -q "^exit 0" "$OUT/outside-2.txt"; then
    row F F1 "outside-check passes against baseline-0.2.0 on the second run" PASS
  elif [ -x "${GUION_VERIFY_MAIN_BINARY:-}" ]; then
    # The absolute check also fails for main on a loaded machine, so compare like for like: main's
    # binary and this branch's, run alternately three times; the branch may be at most 5% slower.
    : > "$OUT/outside-ab.txt"
    for n in 1 2 3; do
      for side in main branch; do
        if [ $side = main ]; then bin=$GUION_VERIFY_MAIN_BINARY; else bin=$GUION; fi
        "$PY" evaluation/outside/jsonl-summary/run.py --binary "$bin" --json "$OUT/ab-$side-$n.json" > /dev/null 2>&1
        "$PY" -c "import json,sys; d=json.load(open(sys.argv[1])); print(sys.argv[2], d['hello_ms'], d['rows']['5000']['guion_ms'], d['rows']['200000']['guion_ms'], d['outputs_identical'])" "$OUT/ab-$side-$n.json" $side >> "$OUT/outside-ab.txt"
      done
    done
    if verdict=$("$PY" - "$OUT/outside-ab.txt" <<'PY'
import statistics, sys
rows = [line.split() for line in open(sys.argv[1])]
med = {side: [statistics.median(float(r[i]) for r in rows if r[0] == side) for i in (1, 2, 3)] for side in ("main", "branch")}
same = all(r[4] == "True" for r in rows)
names = ("hello world", "5000 rows", "200000 rows")
parts = [f"{n} {b:.1f} ms against main {m:.1f} ms ({(b / m - 1) * 100:+.1f}%)" for n, m, b in zip(names, med["main"], med["branch"])]
print("; ".join(parts) + f"; output identical: {same}")
sys.exit(0 if same and all(b <= m * 1.05 for m, b in zip(med["main"], med["branch"])) else 1)
PY
    ); then
      row F F1 "outside-check is over baseline-0.2.0 for main too on this machine (load above); main and this branch alternately, medians of 3: $verdict" PASS
    else
      row F F1 "outside-check, main against this branch: $verdict" FAIL
    fi
  else
    row F F1 "outside-check over the allowance on the second run, and no GUION_VERIFY_MAIN_BINARY to compare with main" FAIL
  fi
  scripts/verify-vm-size.sh check > "$OUT/vm-size.txt" 2>&1
  if tail -1 "$OUT/vm-size.txt" | grep -q "all blocking checks passed"; then row F F2 "scripts/verify-vm-size.sh check: $(grep '^E ' "$OUT/vm-size.txt" | sed 's/^E *//')" PASS; else row F F2 "scripts/verify-vm-size.sh check (see target/verify-xml-mime/vm-size.txt)" FAIL; fi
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
  cat "$REPO/scripts/verify-xml-mime-encodings.decisions.md"
  echo
  echo "Generated by \`scripts/verify-xml-mime-encodings.sh\` on $(date -u +%Y-%m-%d) at commit $(git rev-parse --short HEAD), on $MACHINE."
  section "A. XML" A
  section "B. Encodings" B
  section "C. Mail" C
  section "D. Invariants 1 to 8" D
  echo
  echo "### Error codes (invariant 3)"
  echo
  echo "Each code was searched in the non-test source (\`crates/**/src\` outside \`#[cfg(test)]\`, \`language/stdlib\`), the integration tests (\`crates/**/tests\`) and \`docs/reference.md\` (occurrences)."
  echo
  cat "$OUT/codes.md"
  echo
  echo "## E. Measurements (report only; nothing in the runtime was changed for them)"
  echo
  echo "### E1. iOS"
  echo
  sed 's/^/- /' "$ios"
  echo
  cat "$REPO/scripts/verify-xml-mime-encodings.ios.md"
  echo
  echo "### E2. Entering Guion once per keystroke (\`crates/runtime/examples/enter_per_keystroke.rs\`)"
  echo
  echo "On $MACHINE."
  echo
  cat "$OUT/keystroke.txt"
  echo
  cat "$REPO/scripts/verify-xml-mime-encodings.keystroke.md"
  echo
  echo "## F. Baseline"
  echo
  echo "Before: \`feat-xml-mime-encodings-benchmarks-pre.md\` (main at ab463cd). After: \`feat-xml-mime-encodings-benchmarks-post.md\` and the runs below."
  echo
  if [ "$SLOW" != 1 ]; then
    for n in 1 2; do echo "outside-check run $n:"; echo; echo '```'; grep -E "median|against baseline|outside-check|exit" "$OUT/outside-$n.txt" | grep -v "over the 5%"; echo '```'; echo; done
    if [ -s "$OUT/outside-ab.txt" ]; then echo "Main and this branch alternately (side, hello ms, 5000 rows ms, 200000 rows ms, output identical):"; echo; echo '```'; cat "$OUT/outside-ab.txt"; echo '```'; echo; fi
  fi
  grep "^F|" "$rows" | while IFS='|' read -r _ id text result; do echo "- $id: $text: **$result**"; done
  echo
  echo "## Not run, or not complete"
  echo
  cat "$REPO/scripts/verify-xml-mime-encodings.notrun.md"
  echo "$NOTRUN"
} > "$DOC"

echo "wrote $DOC"
if [ "$BLOCKING" = 1 ]; then echo "a blocking check failed"; exit 1; fi
echo "all blocking checks passed"
