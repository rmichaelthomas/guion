#!/bin/sh
# Verifies the detailed .docx and .odt reading and writing of std:document and writes
# office-writing-verification.md. Nothing needs a person, and nothing takes the screen.
#
#   scripts/verify-office-writing.sh
#
# Two rows need what is not in the repository and are INFO "not run" without it:
#   OFFICE_SCHEMAS=DIR    odf.rng and manifest.rng of OpenDocument 1.4 and the transitional schemas
#                         of ECMA-376 in DIR/ooxml, and python3 with lxml in OFFICE_PYTHON
#   SOFFICE=PATH          LibreOffice, run headless with a profile of its own
# GUION_VERIFY_SKIP_SLOW=1 leaves out scripts/pre-merge-check.sh and the ten-minute fuzz.
set -u

REPO=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
cd "$REPO"
OUT="$REPO/target/verify-office-writing"
rm -rf "$OUT"
mkdir -p "$OUT/files"
DOC="$REPO/office-writing-verification.md"
SLOW=${GUION_VERIFY_SKIP_SLOW:-0}
PYTHON=${OFFICE_PYTHON:-python3}
BLOCKING=0
rows="$OUT/rows"
: > "$rows"
notrun="$OUT/notrun"
: > "$notrun"
# row ID TEXT PASS|FAIL|INFO
row() {
  printf '| %s | %s | %s |\n' "$1" "$2" "$3" >> "$rows"
  echo "$3  $1  $2"
  if [ "$3" = FAIL ]; then BLOCKING=1; fi
}
check() {
  id=$1 text=$2 log=$3
  shift 3
  if "$@" > "$OUT/$log" 2>&1; then row "$id" "$text" PASS
  else row "$id" "$text (see target/verify-office-writing/$log)" FAIL; fi
}
left_out() {
  row "$1" "$2" INFO
  echo "- $1: $3" >> "$notrun"
}

cargo build --locked -p guion-cli > "$OUT/build.txt" 2>&1 || { tail "$OUT/build.txt"; exit 1; }
cargo test --locked -p guion-office --no-run >> "$OUT/build.txt" 2>&1 || { tail "$OUT/build.txt"; exit 1; }
office() { cargo test --locked -p guion-office --test "$1" "$2" -- --nocapture; }

check R1 "2,000 made .docx documents come back as they were, and the same one twice is the same bytes" docx.txt office text docx_comes_back
check R2 "2,000 made .odt documents likewise" odt.txt office text odt_comes_back
check R3 "each goes through the other format; one that office_text_losses finds nothing in comes back whole" cross.txt office text each_goes
check R4 "every .docx and .odt in evaluation/development settles: what is read, written and read again is the same" settle.txt office text files_of_other
check K1 "a text box, a chart with its workbook and an OpenDocument chart are kept with their parts; no macro is" kept.txt office text_damage kept
check H1 "100,000 nested elements, a billion columns, entities, broken UTF-8, cut files, parts that name themselves: refused or bounded" hostile.txt office text_damage harm
check H2 "documents that name what they do not have are E_DOCUMENT_VALUE" refused.txt office text_damage no_word_for
if [ "$SLOW" = 1 ]; then
  check H3 "parts damaged at random for 8 seconds: no panic, and what is read is written and read again" fuzz.txt office text_damage damaged
  echo "- H3 for ten minutes: GUION_VERIFY_SKIP_SLOW was set" >> "$notrun"
else
  FUZZ_SECONDS=600; export FUZZ_SECONDS
  check H3 "parts damaged at random for ten minutes: no panic, and what is read is written and read again" fuzz.txt office text_damage damaged
  unset FUZZ_SECONDS
fi
check G1 "the same work from Guion, with document_read's answers for every fixture unchanged" cli.txt cargo test --locked -p guion-cli --test stdlib_documents
check G2 "the browser VM gives the same results and bytes" browser.txt cargo test --locked -p guion-vm-wasm --test pure_ops office_text
check G3 "guion fmt --check and guion lint" fmt.txt sh -c 'for f in language/stdlib/document.gu evaluation/development/documents/office_write.gu; do target/debug/guion fmt --check $f && target/debug/guion lint $f || exit 1; done'

export OFFICE_OUT="$OUT/files"
if [ -n "${OFFICE_SCHEMAS:-}" ]; then
  cargo test --locked -p guion-office --test text documents_for -- --ignored > "$OUT/samples.txt" 2>&1
  check V1 "60 documents in each format hold to their schemas (scripts/check-office-files.py)" schema.txt \
    "$PYTHON" scripts/check-office-files.py "$OFFICE_SCHEMAS" "$OUT"/files/*.parts
else
  left_out V1 "the files hold to the schemas of ECMA-376 and OpenDocument 1.4" "OFFICE_SCHEMAS was not given"
fi
if [ -n "${SOFFICE:-}" ]; then
  mkdir -p "$OUT/lo/image"
  cp evaluation/development/documents/office_write.gu "$OUT/lo/"
  cp evaluation/development/documents/image/basi6a08.png "$OUT/lo/image/"
  (cd "$OUT/lo" && "$REPO/target/debug/guion" run office_write.gu) > "$OUT/lo.txt" 2>&1
  "$SOFFICE" "-env:UserInstallation=file://$OUT/lo/profile" --headless --convert-to pdf --outdir "$OUT/lo/pdf" "$OUT/lo/made.docx" >> "$OUT/lo.txt" 2>&1
  "$SOFFICE" "-env:UserInstallation=file://$OUT/lo/profile" --headless --convert-to pdf --outdir "$OUT/lo/pdf2" "$OUT/lo/made.odt" >> "$OUT/lo.txt" 2>&1
  check V2 "LibreOffice opens one of everything in both formats" opened.txt test -s "$OUT/lo/pdf/made.pdf" -a -s "$OUT/lo/pdf2/made.pdf"
else
  left_out V2 "LibreOffice opens one of everything in both formats" "SOFFICE was not given"
fi
row V3 "Microsoft Word opens the files: it is not on this computer, so this cannot be shown here" INFO
if [ "$SLOW" = 1 ]; then
  echo "- M1, scripts/pre-merge-check.sh: GUION_VERIFY_SKIP_SLOW was set" >> "$notrun"
else
  check M1 "scripts/pre-merge-check.sh" pre-merge.txt scripts/pre-merge-check.sh
fi

{
  echo "# std:document writes .docx and .odt: verification"
  echo
  echo "Written by \`scripts/verify-office-writing.sh\` on $(date +%Y-%m-%d), over $(git rev-parse --short HEAD) on \`$(git branch --show-current)\`."
  echo
  echo "| Id | Check | Result |"
  echo "|---|---|---|"
  cat "$rows"
  echo
  echo "Not run:"
  echo
  if [ -s "$notrun" ]; then cat "$notrun"; else echo "- nothing"; fi
} > "$DOC"
echo "wrote $DOC"
exit $BLOCKING
