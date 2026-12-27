#!/bin/sh
# Verifies std:page, std:diff and url_resolve and writes page-and-diff-verification.md. Every check is a
# command over files in the repository; nothing is fetched and nothing needs a person.
#
#   scripts/verify-page-and-diff.sh
#
# The release guion is rebuilt first, so nothing is checked against a stale build.
# GUION_VERIFY_SKIP_SLOW=1 leaves out scripts/pre-merge-check.sh and says so under "Not run".
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
OUT="$REPO/target/verify-page-and-diff"
rm -rf "$OUT"
mkdir -p "$OUT"
DOC="$REPO/page-and-diff-verification.md"
GUION="$REPO/target/release/guion"
SLOW=${GUION_VERIFY_SKIP_SLOW:-0}
BLOCKING=0
rows="$OUT/rows"
: > "$rows"
# row SECTION ID TEXT PASS|FAIL|INFO
row() {
  printf '%s|%s|%s|%s\n' "$1" "$2" "$3" "$4" >> "$rows"
  if [ "$4" = FAIL ]; then BLOCKING=1; fi
}
# program SECTION ID FOLDER FILE WANT TEXT: the program's last line is WANT.
program() {
  (cd "evaluation/development/$3" && "$GUION" run --file-root . "$4") > "$OUT/$4.txt" 2>&1
  got=$(tail -1 "$OUT/$4.txt")
  if [ "$got" = "$5" ]; then row "$1" "$2" "$6 ($got)" PASS
  else row "$1" "$2" "$6 (see target/verify-page-and-diff/$4.txt)" FAIL; fi
}
check() {
  section=$1 id=$2 text=$3 log=$4
  shift 4
  if "$@" > "$OUT/$log" 2>&1; then row "$section" "$id" "$text" PASS
  else row "$section" "$id" "$text (see target/verify-page-and-diff/$log)" FAIL; fi
}

echo "building in release"
cargo build --release --locked -p guion-cli > "$OUT/build.txt" 2>&1 || { tail "$OUT/build.txt"; exit 1; }
cargo build --release --locked -p guion-runtime --example page_and_diff_speed >> "$OUT/build.txt" 2>&1 || { tail "$OUT/build.txt"; exit 1; }

echo "checking"
program U U1 page resolve.gu "rfc 3986 5.4.1: 23; 5.4.2: 19; others: 40; wrong: 0" "every example of RFC 3986 sections 5.4.1 and 5.4.2 (strict), then mailto:, javascript:, data:, //host/x, ?q, #f, a bracketed bad host and what else a page can write"
program P P1 page lines.gu "pages: 23; lines: 273; wrong: 0" "23 pages read line for line as Koncord's tests write them out, with each block's place found from its HtmlNode; the 3 differences meant are in evaluation/development/page/README.md"
program P P2 page reading.gu "checks: 47; wrong: 0" "limits, pictures, spans, text no paragraph holds, table rows as drawn, base addresses, refused input"
program P P3 page declared.gu "checks: 100; wrong: 0" "JSON-LD as a browser reads it, microdata, OpenGraph, citation meta, relations, and what is inside what"
program P P4 page forms.gu "checks: 179; wrong: 0" "forms, owners, labels, autofill, options, what a field asks for, and the notes"
program P P5 page hostile.gu "checks: 12; wrong: 0" "100,000 nested elements, 5 MB of JSON-LD, a form of 10,000 fields, broken UTF-8 and seven more: each a reading or a typed error inside the default limits"
program P P6 page fuzz.gu "read: 1500; refused: 0; differ: 0" "1,500 pages cut up at random: no trap, and the same page twice reads the same"
check P P7 "no capability is needed: std:page, std:diff and std:url import no module that reaches outside" imports.txt \
  sh -c '! grep -hE "^(pub )?import" language/stdlib/page.gu language/stdlib/diff.gu language/stdlib/url.gu | grep -vE "std:(html|url|json|regex|text|types|unicode|http_types)\""'
program D D1 diff diff.gu "checks: 12426; wrong: 0" "5,000 seeded pairs rebuild both texts and swap with their inputs; 2,000 small pairs are as short as a plain table finds; Koncord's text cases; Arabic, Japanese, joined emoji, combining marks and mixed directions; the work limit"
check T T1 "the same programs as Rust tests, and both examples run" tests.txt cargo test --release --locked -p guion-cli --test stdlib_page_and_diff
check T T2 "machine code shares a record's list of words, and copies it before it changes" safepoints.txt cargo test --release --locked -p guion-runtime --test loop_safepoints
cat > "$OUT/fmt.sh" <<'END'
for file in language/stdlib/page.gu language/stdlib/diff.gu language/stdlib/url.gu language/examples/page_reading.gu language/examples/text_changes.gu evaluation/development/page/*.gu evaluation/development/diff/*.gu; do
  "$1" fmt --check "$file" || exit 1
done
END
check T T3 "guion fmt --check on every new Guion file" fmt.txt sh "$OUT/fmt.sh" "$GUION"
for file in language/examples/page_reading.gu language/examples/text_changes.gu language/stdlib/page.gu language/stdlib/diff.gu language/stdlib/url.gu; do
  check T "T4 $(basename $file .gu)" "guion lint $file" "lint-$(basename $file).txt" "$GUION" lint "$file"
done

echo "timing"
target/release/examples/page_and_diff_speed > "$OUT/speed.txt" 2>&1
machine="$(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m), $(( $(sysctl -n hw.memsize 2>/dev/null || echo 0) / 1073741824 )) GB, $(sw_vers -productName 2>/dev/null) $(sw_vers -productVersion 2>/dev/null)"
speed() {
  ms=$(grep "^| $1" "$OUT/speed.txt" | grep "$2" | awk -F'|' '{gsub(/ /,"",$4); print $4}')
  text="$(grep "^| $1" "$OUT/speed.txt" | grep "$2" | awk -F'|' '{print $2 "," $3}' | sed 's/^ *//;s/ *$//;s/ ,/,/'): median ${ms:-none} ms of 11 runs"
  if [ -z "$3" ]; then row S "$4" "$text" INFO
  elif [ -n "$ms" ] && awk "BEGIN{exit !($ms < $3)}"; then row S "$4" "$text (goal: under $3 ms)" PASS
  else row S "$4" "$text (goal: under $3 ms)" FAIL; fi
}
speed page_read_bytes "interpreter only" 1000 S1
speed diff_words "interpreter only" 500 S2
speed page_read_bytes "machine code on" "" S3
speed diff_words "machine code on" "" S4

NOTRUN="nothing"
if [ "$SLOW" = 1 ]; then NOTRUN="scripts/pre-merge-check.sh (GUION_VERIFY_SKIP_SLOW=1)"
else
  echo "running the pre-merge check"
  check M M1 "scripts/pre-merge-check.sh" pre-merge.txt scripts/pre-merge-check.sh
fi

{
  echo "# std:page, std:diff and url_resolve: verification"
  echo
  echo "Written by \`scripts/verify-page-and-diff.sh\` on $(date +%Y-%m-%d), at $(git rev-parse --short HEAD) on \`$(git branch --show-current)\`. \`main\` was at \`9da94b3\` when the work began, as the build named it."
  echo
  echo "Machine: $machine."
  echo
  echo "| Id | Check | Result |"
  echo "|---|---|---|"
  awk -F'|' '{print "| " $2 " | " $3 " | " $4 " |"}' "$rows"
  echo
  echo "Not run: $NOTRUN."
  echo
  echo "## Koncord's cases"
  echo
  echo "From its repository at commit \`81e761e\`. The \`forms\` pages are not listed in the folder's \`PINS.md\`; its history has them written by commits \`e15cdcd0\` and \`583fb2e2\`. A case is a test function."
  echo
  echo "| Tests | Koncord's | Ported | What is left out, and why |"
  echo "|---|---|---|---|"
  sed 's/|/ | /g; s/^/| /; s/$/ |/' evaluation/development/page/ported.txt
  echo
  cat evaluation/development/page/choices.md
} > "$DOC"
grep -E '\|FAIL$' "$rows"
echo "wrote $DOC"
exit $BLOCKING
