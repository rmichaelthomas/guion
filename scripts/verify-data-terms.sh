#!/bin/sh
# Verifies the data terms build and writes data-terms-verification.md (sections A to I). Every
# check is a command over fixtures in the repository; nothing needs a person, an account, real
# terms or a real catalog.
#
#   scripts/verify-data-terms.sh
#
# Needs: Rust 1.97.1, node (site tests). The release guion is rebuilt first, so nothing is checked
# against a stale build. GUION_VERIFY_SKIP_SLOW=1 leaves out the workspace tests and clippy and
# says so under "Not run".
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
OUT="$REPO/target/verify-data-terms"
rm -rf "$OUT"
mkdir -p "$OUT"
DOC="$REPO/data-terms-verification.md"
GUION="$REPO/target/release/guion"
FIX="$REPO/crates/cli/tests/fixtures/terms"
SLOW=${GUION_VERIFY_SKIP_SLOW:-0}
BLOCKING=0
NOTRUN=""
# A scratch directory outside the repository: `guion terms` must work from anywhere.
WORK=$(mktemp -d "${TMPDIR:-/tmp}/guion-verify-terms.XXXXXX")
trap 'rm -rf "$WORK"' EXIT

rows="$OUT/rows"
: > "$rows"
# row SECTION ID TEXT PASS|FAIL|INFO
row() {
  printf '%s|%s|%s|%s\n' "$1" "$2" "$3" "$4" >> "$rows"
  if [ "$4" = FAIL ]; then BLOCKING=1; fi
}
not_run() { NOTRUN="$NOTRUN
- $1"; }
# check SECTION ID TEXT LOG command...: runs the command, logs its output, records PASS or FAIL.
check() {
  section=$1 id=$2 text=$3 log=$4
  shift 4
  if "$@" > "$OUT/$log" 2>&1; then row "$section" "$id" "$text" PASS; else row "$section" "$id" "$text (see target/verify-data-terms/$log)" FAIL; fi
}
cargo_test() { cargo test --release --locked "$@"; }

echo "building guion in release"
cargo build --release --locked -p guion-cli >/dev/null 2>&1 || { echo "release build failed"; exit 1; }

# ---- A. Terms ----------------------------------------------------------------------------------
codes_ok=1
reproduce() {
  code=$1 file=$2
  printf '%b' "$3" > "$WORK/$file"
  (cd "$WORK" && "$GUION" terms validate "$file") > "$OUT/code-$code.txt" 2>&1
  grep -q "$code" "$OUT/code-$code.txt" || codes_ok=0
}
reproduce E_TERMS_PARSE parse.toml '[terms\nformat = 1\n'
reproduce E_TERMS_FORMAT format.toml '[terms]\nformat = 2\nowner = "x"\nversion = 1\n'
reproduce E_TERMS_UNKNOWN_KIND kind.toml '[terms]\nformat = 1\nowner = "x"\nversion = 1\n\n[[permit]]\ndata = "a"\nto = { kind = "network.web" }\nbecause = "b"\n'
reproduce E_TERMS_MISSING_BECAUSE because.toml '[terms]\nformat = 1\nowner = "x"\nversion = 1\n\n[[permit]]\ndata = "a"\nto = { kind = "network.http" }\n'
reproduce E_TERMS_CONFLICT conflict.toml '[terms]\nformat = 1\nowner = "x"\nversion = 1\n\n[[permit]]\ndata = "a"\nto = { kind = "output.write" }\nbecause = "b"\n\n[[forbid]]\ndata = "a"\nto = { kind = "output.write" }\nbecause = "c"\n'
printf 'not json' > "$WORK/bad-surface.json"
(cd "$WORK" && "$GUION" terms check --terms "$FIX/youth_terms.toml" --surface bad-surface.json) > "$OUT/code-E_SURFACE_FORMAT.txt" 2>&1
grep -q E_SURFACE_FORMAT "$OUT/code-E_SURFACE_FORMAT.txt" || codes_ok=0
(cd "$WORK" && "$GUION" terms diff bad-surface.json bad-surface.json) > "$OUT/code-E_RESULT_FORMAT.txt" 2>&1
grep -q E_RESULT_FORMAT "$OUT/code-E_RESULT_FORMAT.txt" || codes_ok=0
if [ "$codes_ok" = 1 ]; then
  row A A1 "every error code reproduced from a fixture, from a directory outside the repository: E_TERMS_PARSE, E_TERMS_FORMAT, E_TERMS_UNKNOWN_KIND, E_TERMS_MISSING_BECAUSE, E_TERMS_CONFLICT, E_SURFACE_FORMAT, E_RESULT_FORMAT" PASS
else
  row A A1 "an error code was not reproduced (see target/verify-data-terms/code-*.txt)" FAIL
fi
check A A2 "a permit and a forbid with the same data and target are refused (E_TERMS_CONFLICT, with the line, exit 1 from validate)" conflict.txt \
  sh -c "cd '$WORK' && '$GUION' terms validate '$FIX/conflict.toml' > out.txt 2>&1; s=\$?; cat out.txt; [ \$s -eq 1 ] && grep -q 'E_TERMS_CONFLICT line 11:' out.txt"
cat > "$OUT/explain-expected.txt" <<'EOF'
Terms from Riverside Youth League, version 3: How youth participant records may be used.

Youth records may be sent over the web to records.example.org, because The system of record we chose.
Youth records may not go to Python or outside analysis code, because No youth data goes to outside AI or analysis code.
Any data may not go to error output or logs, because Nothing we hold lands in error logs.

Labelled data may go only where a rule permits it. Data that carries no label may go anywhere no rule speaks about.
EOF
check A A3 "guion terms explain on the youth-records fixture gives exactly the expected sentences" explain.txt \
  sh -c "cd '$WORK' && '$GUION' terms explain '$FIX/youth_terms.toml' > '$OUT/explain-actual.txt' && diff '$OUT/explain-expected.txt' '$OUT/explain-actual.txt'"
check A A4 "the package's own tests (every error code, rule matching, canonical form, diff, Cutter, explain)" package-tests.txt \
  sh -c "cd packages/terms && '$GUION' test"

# ---- B. Check ----------------------------------------------------------------------------------
(cd "$WORK" && "$GUION" terms check --json --terms "$FIX/youth_terms_systems.toml" --cutter "$FIX/cutter_catalog.json" --system records_app) > "$OUT/four.json" 2>&1
four_status=$?
if node -e "const c=JSON.parse(require('fs').readFileSync('$OUT/four.json','utf8')).counts; process.exit(['forbidden','not_covered','cannot_tell','permitted'].every(k=>c[k]>0)?0:1)" && [ "$four_status" -eq 1 ]; then
  row B B1 "one fixture gives all four outcomes: $(node -e "console.log(JSON.stringify(JSON.parse(require('fs').readFileSync('$OUT/four.json','utf8')).counts))"); exit 1" PASS
else
  row B B1 "four outcomes (see target/verify-data-terms/four.json)" FAIL
fi
check B B2 "exit codes: cannot_tell alone exits 0, and 1 with --strict; forbidden exits 1; a usage mistake exits 2" exits.txt \
  sh -c "expect() { want=\$1; shift; (cd '$WORK' && \"\$@\") >/dev/null 2>&1; [ \$? -eq \$want ]; }; \
    expect 0 '$GUION' terms check --terms '$FIX/youth_terms.toml' --surface '$FIX/surface_declared.json' && \
    expect 1 '$GUION' terms check --strict --terms '$FIX/youth_terms.toml' --surface '$FIX/surface_declared.json' && \
    expect 1 '$GUION' terms check --terms '$FIX/forbid_stderr.toml' '$FIX/logs_error.gu' && \
    expect 2 '$GUION' terms check --surface '$FIX/surface_declared.json'"
check B B3 "the CLI terms tests (outcomes, exit codes, declared surfaces, conflicts)" cli-terms.txt cargo_test -p guion-cli --test terms
check B B4 "invariant 1: the browser (real guion_vm.wasm and terms.gub) and guion terms check --json give byte-identical result JSON" site-identical.txt \
  node --test --test-name-pattern "byte-identical" site/tests/terms-page.test.mjs

# ---- C. Signing --------------------------------------------------------------------------------
check C C1 "sign, verify, a tampered result fails, the wrong expected key fails" sign.txt \
  cargo_test -p guion-cli --test terms a_signed_result_verifies_and_a_tampered_one_does_not -- --exact
check C C2 "the key file is mode 0600 and its bytes appear in no output (temporary GUION_TERMS_KEY)" key.txt \
  cargo_test -p guion-cli --test terms the_signing_key_is_private_and_never_printed -- --exact
export GUION_TERMS_KEY="$WORK/terms-key.pk8"
(cd "$WORK" && "$GUION" terms check --sign --terms "$FIX/youth_terms.toml" --surface "$FIX/surface_declared.json") > "$WORK/signed.json" 2> "$OUT/sign-stderr.txt"
if (cd "$WORK" && "$GUION" terms verify signed.json --public-key "$("$GUION" terms key)") > "$OUT/verify.txt" 2>&1 \
  && [ "$(stat -f %Lp "$GUION_TERMS_KEY" 2>/dev/null || stat -c %a "$GUION_TERMS_KEY")" = 600 ] \
  && ! node -e "const k=require('fs').readFileSync('$GUION_TERMS_KEY');const seed=k.subarray(16,48).toString('hex');const out=require('fs').readFileSync('$WORK/signed.json','utf8')+require('fs').readFileSync('$OUT/sign-stderr.txt','utf8')+require('fs').readFileSync('$OUT/verify.txt','utf8');process.exit(out.toLowerCase().includes(seed)?0:1)"; then
  row C C3 "end to end from the command line: signed, verified against the printed public key, key file 0600, private key absent from all output" PASS
else
  row C C3 "end-to-end signing (see target/verify-data-terms/verify.txt)" FAIL
fi
unset GUION_TERMS_KEY

# ---- D. Diff -----------------------------------------------------------------------------------
check D D1 "an identical result exits 0; a new destination exits 1 (widening); a terms change is reported" diff.txt \
  cargo_test -p guion-cli --test terms diff_reports_new_destinations_and_terms_changes -- --exact
(cd "$WORK" && "$GUION" terms check --json --terms "$FIX/youth_terms.toml" --surface "$FIX/surface_declared.json") > "$WORK/r1.json" 2>/dev/null
check D D2 "a result compared with itself exits 0, from the command line" diff-self.txt \
  sh -c "cd '$WORK' && '$GUION' terms diff r1.json r1.json"

# ---- E. Labels and flows -----------------------------------------------------------------------
check E E1 "every flow case: HTTP body (proven), helper path, record into list into file, unlabelled field, closure via map_list (possible), recursion, computed host (cannot_tell), labelled host, a program without labels gives the phase-1 surface, terms check on a labelled program, label/labelled as identifiers, E_LABEL_UNKNOWN and E_LABEL_DUPLICATE, labels through imports, format 106 artifact flows" flows.txt \
  cargo_test -p guion-cli --test flows
check E E2 "an instruction with no rule joins every operand (a label is never lost); call paths are cut at cycles" flows-unit.txt \
  cargo_test -p guion-cli --bin guion -- flows::tests
check E E3 "format 106 round-trips labels; format 105 reads with none; a labelled field cannot be written below 106" model.txt \
  cargo_test -p guion-model record_field_labels_require_format_106_and_round_trip
check E E4 "the browser VM adapter runs the same program written at format 105 and, labelled, at 106" wasm-formats.txt \
  cargo_test -p guion-vm-wasm --test abi format_105_and_labelled_format_106_artifacts_both_run
check E E5 "the built browser module loads format 106 artifacts (site tests run the format 106 terms.gub)" site-wasm.txt \
  node --test site/tests/wasm-build.test.mjs

# ---- F. Cutter ---------------------------------------------------------------------------------
check F F1 "labelled, importing, unlabelled and unmapped-kind cards give the expected outcomes; the report says may reach; an unknown system exits 2" cutter.txt \
  sh -c "cargo test --release --locked -p guion-cli --test terms a_cutter_catalog_is_checked_as_may_reach -- --exact && cargo test --release --locked -p guion-cli --test terms cutter_needs_a_system_the_terms_name -- --exact"
check F F2 "2,000-card catalog and 2,000-flow check fit the step budget (steps printed)" budget.txt \
  cargo_test -p guion-cli --bin guion -- two_thousand --nocapture
row F F3 "measured: $(grep -h 'steps' "$OUT/budget.txt" | tr '\n' ';')" INFO

# ---- G. Browser --------------------------------------------------------------------------------
check G G1 "json_parse and toml_parse run under PortableHost::invoke" portable.txt \
  cargo_test -p guion-vm-core --test portable_execution json_and_toml_parsing_run_in_the_portable_host
check G G2 "the page: check, Cutter, invalid terms and diff through the real wasm; no network API touched; only its own two assets fetched; the form round-trips to valid terms and explains them back" site-terms.txt \
  node --test site/tests/terms-page.test.mjs

# ---- H. Package --------------------------------------------------------------------------------
check H H1 "packages/terms/guion.toml has an empty [capabilities] table and the package's entries reach no effect" capabilities.txt \
  cargo_test -p guion-cli --test terms the_checker_package_has_no_capabilities_and_no_effects -- --exact
check H H2 "the effect kinds the package accepts are exactly those the inspector reports; every package file is embedded; the package version is the workspace version" invariants.txt \
  cargo_test -p guion-cli --bin guion -- terms::tests effects::tests

# ---- I. Build ----------------------------------------------------------------------------------
check I I1 "cargo fmt --check" fmt.txt cargo fmt --all -- --check
if [ "$SLOW" != 1 ]; then
  check I I2 "cargo clippy --workspace --all-targets -D warnings" clippy.txt cargo clippy --workspace --all-targets --locked -- -D warnings
  check I I3 "cargo test --workspace" workspace.txt cargo test --workspace --locked
else
  not_run "clippy and the workspace tests (GUION_VERIFY_SKIP_SLOW=1)"
fi
"$GUION" doc --all --json > "$OUT/surface-now.json" 2>/dev/null
check I I4 "surface-diff against language/surface-0.4.0.json is additions only" surface-diff.txt \
  cargo xtask surface-diff --from language/surface-0.4.0.json --to "$OUT/surface-now.json" --allow-resign std:http_server.http_request_value
check I I5 "artifact-format tests use the current-version constant" format-audit.txt cargo xtask artifact-format-audit
check I I6 "the generated agent reference is current" agent-reference.txt cargo xtask agent-reference --check
check I I7 "the site builds, passes check-site, and every site test passes (the committed site/public is a fresh build)" site.txt \
  sh -c "node site/tools/build.mjs && node site/tools/check-site.mjs site/public && node --test site/tests/*.test.mjs && git diff --quiet -- site/public"
row I I8 "cargo xtask bootstrap --stages 3: not run; the self-hosted compiler is frozen (out of the build, tests and releases) and its seed is not regenerated" INFO
not_run "cargo xtask bootstrap --stages 3 and seed regeneration: the self-hosted compiler is frozen; labels are read only by the Rust compiler"

# ---- The document ------------------------------------------------------------------------------
{
  echo "# Data terms: verification"
  echo
  echo "Branch \`feat/data-terms\` at $(git rev-parse --short HEAD), from \`main\` at e3ec576a. Artifact format 106. Written by \`scripts/verify-data-terms.sh\` on $(uname -sm)."
  echo
  echo "Every row is a command over fixtures in the repository (\`crates/cli/tests/fixtures/terms\`, \`crates/cli/tests/fixtures/flows\`). No real terms and no real catalog are used. Logs are in \`target/verify-data-terms/\`."
  echo
  for section in A:Terms B:Check C:Signing D:Diff E:"Labels and flows" F:Cutter G:Browser H:Package I:Build; do
    id=${section%%:*}
    echo "## $id. ${section#*:}"
    echo
    echo "| # | Check | Result |"
    echo "|---|---|---|"
    grep "^$id|" "$rows" | while IFS='|' read -r _ rid text result; do echo "| $rid | $text | **$result** |"; done
    echo
  done
  echo "## Not run"
  echo "$NOTRUN"
} > "$DOC"

echo
cut -d'|' -f2- "$rows" | tr '|' '\t'
echo
echo "wrote $DOC"
if [ "$BLOCKING" = 1 ]; then echo "a blocking check failed"; exit 1; fi
echo "all blocking checks passed"
