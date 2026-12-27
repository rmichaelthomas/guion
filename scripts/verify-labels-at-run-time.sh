#!/bin/sh
# Verifies that data labels hold while a program runs and writes labels-at-run-time-verification.md.
# Every check is a command over files in the repository. Servers are on 127.0.0.1; no real terms and
# no real records are used.
#
#   scripts/verify-labels-at-run-time.sh
#
# The release guion is rebuilt first, so nothing is checked against a stale build. The speed and
# "nothing changed" rows compare with a build of main from before this work (20b61c0c), made once in
# target/labels-before. GUION_LABELS_BEFORE=DIR names a folder that already holds that build's
# `guion` and `labels_speed`. GUION_VERIFY_SKIP_SLOW=1 leaves out scripts/pre-merge-check.sh speed,
# scripts/verify-data-terms.sh and the VM size check, and says so under "Not run".
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
BEFORE_COMMIT=20b61c0c
OUT="$REPO/target/verify-labels"
rm -rf "$OUT"
mkdir -p "$OUT"
DOC="$REPO/labels-at-run-time-verification.md"
GUION="$REPO/target/release/guion"
BEFORE=${GUION_LABELS_BEFORE:-"$REPO/target/labels-before/release"}
SLOW=${GUION_VERIFY_SKIP_SLOW:-0}
BLOCKING=0
rows="$OUT/rows"
: > "$rows"
# row ID TEXT PASS|FAIL|INFO
row() {
  printf '%s|%s|%s\n' "$1" "$2" "$3" >> "$rows"
  if [ "$3" = FAIL ]; then BLOCKING=1; fi
}
check() {
  id=$1 text=$2 log=$3
  shift 3
  if "$@" > "$OUT/$log" 2>&1; then row "$id" "$text" PASS
  else row "$id" "$text (see target/verify-labels/$log)" FAIL; fi
}
# tested ID TEXT LOG TEST...: every named test ran in that log and passed.
tested() {
  id=$1 text=$2 log=$3
  shift 3
  for name in "$@"; do
    if ! grep -q "$name \.\.\. ok" "$OUT/$log"; then
      row "$id" "$text (\`$name\`, see target/verify-labels/$log)" FAIL
      return
    fi
  done
  row "$id" "$text" PASS
}
figures() { grep -h "$1" "$OUT/$2" | head -1; }

echo "building in release"
cargo build --release --locked -p guion-cli -p guion-runtime --bin guion --example labels_speed > "$OUT/build.txt" 2>&1 ||
  { tail "$OUT/build.txt"; exit 1; }
if [ ! -x "$BEFORE/guion" ] || [ ! -x "$BEFORE/labels_speed" ]; then
  echo "building $BEFORE_COMMIT to compare with"
  tree="$REPO/target/labels-before/tree"
  rm -rf "$tree"
  mkdir -p "$tree" "$BEFORE"
  git archive "$BEFORE_COMMIT" | tar -x -C "$tree"
  # The same program without the part that gives terms, which that commit has no call for.
  sed -e '/^\/\/ TERMS$/,/^\/\/ END TERMS$/d' -e 's/return with_terms(policy)/panic!("no terms")/' \
    crates/runtime/examples/labels_speed.rs > "$tree/crates/runtime/examples/labels_speed.rs"
  mkdir -p "$tree/evaluation/development/labels"
  cp evaluation/development/labels/* "$tree/evaluation/development/labels/"
  (cd "$tree" && CARGO_TARGET_DIR="$REPO/target/labels-before" cargo build --release --locked \
    -p guion-cli -p guion-runtime --bin guion --example labels_speed) > "$OUT/build-before.txt" 2>&1 ||
    { tail "$OUT/build-before.txt"; exit 1; }
  cp "$BEFORE/examples/labels_speed" "$BEFORE/labels_speed"
fi

echo "timing"
python3 scripts/labels_speed_compare.py "$BEFORE/labels_speed" target/release/examples/labels_speed 5 > "$OUT/speed.txt" 2>&1 ||
  row L0 "the timing program did not finish (see target/verify-labels/speed.txt)" FAIL

echo "testing"
cargo test --locked -p guion-vm-core --test labels_cover_every_op > "$OUT/ops.txt" 2>&1
cargo test --locked -p guion-cli --bin guion -- --nocapture terms:: effects:: flows:: > "$OUT/unit.txt" 2>&1
cargo test --locked -p guion-runtime --test labels -- --nocapture > "$OUT/runtime.txt" 2>&1
cargo test --locked -p guion-cli --test labels_at_run_time -- --nocapture > "$OUT/cli.txt" 2>&1
tested T1 "never less than the static check: each place a run refused is one \`guion terms check\` had reported, and a program it reported nothing about was not refused ($(figures '^programs:' cli.txt))" cli.txt \
  a_run_refuses_nothing_the_check_had_not_reported
tested T2 "it really stops: output, error output, files, folders, HTTP, sockets, commands, databases, workers, the environment and Python, each permitted, forbidden and covered by no rule; the refused file, server, socket and command received no byte" cli.txt \
  every_effect_is_refused_before_it_happens workers_the_environment_and_python_are_places_too a_refused_request_reaches_no_server \
  a_socket_is_known_by_what_it_was_opened_on a_started_command_and_a_database_are_known_by_what_they_were_opened_on \
  a_rule_about_any_data_stops_an_effect_that_takes_none
tested T3 "host functions, and labels an application gives its arguments and gets with the result" runtime.txt \
  a_host_function_is_a_place_data_goes labels_go_in_with_arguments_and_come_out_with_the_result an_answer_carries_the_labels_of_the_question
tested T4 "leaks: generated programs, each run twice over different labelled data with everything refused, gave the same output, errors, files and denials ($(figures '^programs:' runtime.txt))" runtime.txt \
  nothing_that_gets_out_depends_on_labelled_data
tested T5 "every road from a labelled field to print is stopped, and the same roads without a label are not" cli.txt \
  every_road_from_a_label_to_print_is_stopped data_without_a_label_goes_where_it_went
tested T6 "completeness: every instruction and every named host function has been looked at for labels; every effect kind has a test that refuses it" ops.txt \
  every_instruction_has_been_looked_at_for_labels
tested T7 "one reading of the terms: the package and the runtime decide the same ($(figures '^cases:' unit.txt))" unit.txt \
  the_package_and_the_runtime_decide_alike
tested T8 "the text of an error, a TaskError, the denials and the --json report hold no labelled data; the error keeps its code and position" cli.txt \
  the_text_of_an_error_is_kept_back_and_its_code_and_position_stay an_error_that_becomes_a_value_shows_no_labelled_data the_json_report_shows_no_labelled_data
tested T9 "a program cannot catch a refusal, and neither it nor its guion.toml can give terms; --record with --terms is refused for a labelled program; guion test --terms" cli.txt \
  a_refusal_cannot_be_caught terms_come_from_whoever_runs_the_program tests_are_held_to_terms_too
tested T10 "a file is one file by any spelling or link, and a redirect carries nothing to another host" cli.txt \
  a_file_is_the_same_file_by_any_spelling a_redirect_does_not_carry_data_to_another_host
tested T11 "without terms, labels change nothing in either tier" runtime.txt without_terms_labels_change_nothing

# What the static commands print, from one build, on every fixture and example.
printed() {
  guion=$1 to=$2
  mkdir -p "$to"
  (
    cd crates/cli/tests/fixtures/terms || exit 1
    for program in *.gu; do
      for json in "" --json; do
        "$guion" inspect --flows $json "$program" > "$to/flows-$program$json" 2>&1
        for terms in *.toml; do
          "$guion" terms check $json --terms "$terms" "$program" > "$to/check-$terms-$program$json" 2>&1
          echo "$?" >> "$to/check-$terms-$program$json"
        done
      done
    done
    for terms in *.toml; do
      "$guion" terms validate "$terms" > "$to/validate-$terms" 2>&1
      "$guion" terms explain "$terms" > "$to/explain-$terms" 2>&1
    done
    cd ../flows || exit 1
    for program in *.gu; do "$guion" inspect --flows --json "$program" > "$to/case-$program" 2>&1; done
    cd ../../../../../language/examples || exit 1
    for program in *.gu; do "$guion" inspect --flows --json "$program" > "$to/example-$program" 2>&1; done
  )
}
echo "comparing what the static commands print"
printed "$BEFORE/guion" "$OUT/printed-before" &
printed "$GUION" "$OUT/printed-after" &
wait
count=$(ls "$OUT/printed-after" | wc -l | tr -d ' ')
# Every program against every terms file, twice (--json), and every file on its own.
files() { ls $1 | wc -l | tr -d ' '; }
programs=$(files 'crates/cli/tests/fixtures/terms/*.gu') given=$(files 'crates/cli/tests/fixtures/terms/*.toml')
expected=$((programs * given * 2 + programs * 2 + given * 2 + $(files 'crates/cli/tests/fixtures/flows/*.gu') + $(files 'language/examples/*.gu')))
if [ "$count" = "$expected" ] && [ "$programs" -gt 0 ] && [ "$given" -gt 0 ] && diff -r "$OUT/printed-before" "$OUT/printed-after" > "$OUT/printed.txt" 2>&1; then
  row T12 "guion terms check, validate, explain and inspect --flows print the same bytes as before on every fixture and example ($count outputs)" PASS
else row T12 "the static commands print something else (see target/verify-labels/printed.txt)" FAIL; fi
check T13 "guion fmt --check and guion lint on the labelled program and the terms package; the package's own tests" guion-files.txt \
  sh -c "'$GUION' fmt --check evaluation/development/labels/records_work.gu && '$GUION' lint evaluation/development/labels/records_work.gu && for f in packages/terms/src/*.gu; do '$GUION' fmt --check \$f || exit 1; done && cd packages/terms && '$GUION' test"

sed 's/$//' "$OUT/speed.txt" | awk -F'|' 'NF==3 { n[$1]++; print $1 "." n[$1] "|" $2 "|" $3 }' > "$OUT/speed-rows"
cat "$OUT/speed-rows" >> "$rows"
if grep -q '|FAIL$' "$OUT/speed-rows" || [ "$(wc -l < "$OUT/speed-rows")" -lt 15 ]; then BLOCKING=1; fi

NOTRUN="nothing"
if [ "$SLOW" = 1 ]; then
  NOTRUN="scripts/pre-merge-check.sh speed, scripts/verify-data-terms.sh and the VM size check (GUION_VERIFY_SKIP_SLOW=1)"
else
  echo "running the pre-merge check, with speed"
  check M1 "scripts/pre-merge-check.sh speed" pre-merge.txt scripts/pre-merge-check.sh speed
  echo "running scripts/verify-data-terms.sh"
  cp data-terms-verification.md "$OUT/data-terms-verification.md"
  GUION_VERIFY_SKIP_SLOW=1 scripts/verify-data-terms.sh > "$OUT/data-terms.txt" 2>&1
  status=$?
  mv "$OUT/data-terms-verification.md" data-terms-verification.md
  if [ "$status" = 0 ]; then row M2 "scripts/verify-data-terms.sh (its workspace tests and clippy are in M1)" PASS
  else row M2 "scripts/verify-data-terms.sh (see target/verify-labels/data-terms.txt)" FAIL; fi
  echo "running the VM size check"
  check M3 "scripts/verify-vm-size.sh check" vm-size.txt scripts/verify-vm-size.sh check
fi

machine="$(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m), $(( $(sysctl -n hw.memsize 2>/dev/null || echo 0) / 1073741824 )) GB, $(sw_vers -productName 2>/dev/null) $(sw_vers -productVersion 2>/dev/null)"
{
  echo "# Data labels while a program runs: verification"
  echo
  echo "Written by \`scripts/verify-labels-at-run-time.sh\` on $(date +%Y-%m-%d), at $(git rev-parse --short HEAD) on \`$(git branch --show-current)\`. \`main\` was at \`20b61c0c\` when the work began: \`9da94b3\`, which the build named, and the page and text-diff libraries merged on top of it."
  echo
  echo "Machine: $machine. The speeds before any change are in [labels-benchmarks-pre.md](labels-benchmarks-pre.md). The rows below compare that build with this one, run in turn on the same machine."
  echo
  echo "| Id | Check | Result |"
  echo "|---|---|---|"
  awk -F'|' '{print "| " $1 " | " $2 " | " $3 " |"}' "$rows"
  echo
  echo "Not run: $NOTRUN."
  echo
  cat evaluation/development/labels/choices.md
} > "$DOC"
grep -E '\|FAIL$' "$rows"
echo "wrote $DOC"
exit $BLOCKING
