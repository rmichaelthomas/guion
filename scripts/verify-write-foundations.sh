#!/usr/bin/env bash
# Verifies std:font, std:pdf, std:cms, std:qr and std:hyphen and writes
# write-foundations-verification.md. Every row is a command run here; the outside tools are run,
# never vendored.
#
# Usage: scripts/verify-write-foundations.sh <python with fontTools and pyphen> <Katagami Serif dir
#        (KatagamiSerif.woff2, KatagamiSerif-Italic.woff2)> <Geologica.ttf> <STIXTwoMath-Regular.ttf>
#        <STIXTwoMath-Regular.otf> [iPhone report JSON] [Mac report JSON]
# Needs qpdf, verapdf, openssl, zbarimg and pdftotext on PATH.
set -uo pipefail
py=$1; kat=$2; geo=$3; stix=$4; stixotf=$5; iphone=${6:-}; macrep=${7:-}
root=$(cd "$(dirname "$0")/.." && pwd)
cd "$root"
cargo build --release -q -p guion-cli
guion="$root/target/release/guion"
work=$(mktemp -d)
out="$root/write-foundations-verification.md"
rows=()
row() { rows+=("| $1 | $2 | $3 |"); }
run() { # id, check, command...
  local id=$1 check=$2; shift 2
  local log="$work/$id.log"
  if "$@" > "$log" 2>&1; then row "$id" "$check: $(tail -1 "$log" | tr '|' '/')" PASS
  else row "$id" "$check: $(grep -v '^ok' "$log" | tail -3 | tr '\n|' ' /')" FAIL; fi
}

run A1 "conformance suite (known answers, round trips, malformed input), guion test" \
  "$guion" test language/conformance/write_foundations.gu
run A2 "stdlib_write_foundations.rs (the suite and the pattern licences)" \
  cargo test --release -q -p guion-cli --test stdlib_write_foundations
run A3 "register_entries.rs (known issue 64, 200,000 fused tests on both tiers)" \
  cargo test --release -q -p guion-runtime --test register_entries
run B1 "std:font against fontTools (instances, HVAR, subset, MATH, CFF)" \
  language/conformance/font/crosscheck.sh "$guion" "$work/font" "$py" "$kat" "$geo" "$stix" "$stixotf"
run C1 "std:pdf against qpdf, veraPDF PDF/UA-2, OpenSSL and pdftotext" \
  language/conformance/pdf/crosscheck.sh "$guion" "$work/pdf" "$kat/KatagamiSerif.woff2"
run D1 "std:cms against OpenSSL cms -verify" \
  language/conformance/cms/crosscheck.sh "$guion" "$work/cms"
run E1 "std:qr against zbarimg, versions 1-40, L/M/Q/H, byte and alphanumeric, at capacity" \
  python3 language/conformance/qr/crosscheck.py "$guion" "$work/qr" 1-40
run F1 "std:hyphen against pyphen, 10,000 words per shipped set" \
  bash -c "'$py' language/conformance/hyphen/crosscheck.py '$guion' '$work/hyphen' 10000 > '$work/hyphen.txt' && echo \"\$(grep -c identical '$work/hyphen.txt') of \$(grep -c words '$work/hyphen.txt') sets identical\""

detail() { echo; echo "### $1"; echo; echo '```'; cat "$work/$2.log" 2>/dev/null | grep -v '^\s*$' | tail -40; echo '```'; }
commit=$(git rev-parse --short HEAD)
{
  echo "# std:font, std:pdf, std:cms, std:qr and std:hyphen: verification"
  echo
  echo "Written by \`scripts/verify-write-foundations.sh\` on $(date -u +%Y-%m-%d) at commit $commit, on $(sysctl -n machdep.cpu.brand_string 2>/dev/null || uname -m), macOS $(sw_vers -productVersion 2>/dev/null)."
  echo "Tools (run, never vendored): fontTools $("$py" -c 'import fontTools; print(fontTools.version)'), pyphen $("$py" -c 'import importlib.metadata as m; print(m.version("pyphen"))'), $(qpdf --version | head -1), $(verapdf --version 2>&1 | head -1), $(openssl version | cut -d' ' -f1-2), zbarimg $(zbarimg --version), pdftotext $(pdftotext -v 2>&1 | head -1 | awk '{print $3}')."
  echo "Fonts read (SIL OFL 1.1, not in this tree): Katagami Serif 2.0.0 (\`@katagami/fonts\`), Geologica, STIX Two Math 2.13."
  echo
  echo "| # | Check | Result |"
  echo "|---|---|---|"
  printf '%s\n' "${rows[@]}"
  echo
  echo "## Details"
  detail "B1 std:font" B1
  detail "C1 std:pdf" C1
  detail "D1 std:cms" D1
  detail "E1 std:qr" E1
  echo
  echo "### F1 std:hyphen"
  echo
  echo '```'
  cat "$work/hyphen.txt" 2>/dev/null
  echo '```'
  echo
  echo "## Speed (INFO; judged at W6 in MyMatters)"
  echo
  echo "Interpreter only, through MyMatters' bench harness (\`embedding/ios\`, rows \`gate_write_font\` and \`gate_write_pdf\`)."
  echo
  if [ -z "$iphone$macrep" ]; then
    echo "Not measured with this merge: the device figures are taken in MyMatters' single device session at the end of the Write build, where W6 judges them (MyMatters \`write-verification.md\`, section G)."
  else
  echo "| Row | Device | ms | Detail |"
  echo "|---|---|---|---|"
  fi
  for pair in "iPhone 14 Pro:$iphone" "Mac:$macrep"; do
    name=${pair%%:*}; file=${pair#*:}
    [ -n "$file" ] && [ -s "$file" ] || continue
    python3 - "$name" "$file" <<'PY'
import json, sys
name, path = sys.argv[1], sys.argv[2]
report = json.load(open(path))
for r in report["rows"]:
    extra = {k: v for k, v in r.items() if k not in ("row", "ms", "info")}
    print(f"| {r['row']} | {name} | {r['ms']:.0f} | " + ", ".join(f"{k} {v}" for k, v in sorted(extra.items())) + f" (Guion {report['guion_commit'][:8]}) |")
PY
  done
  echo
  echo "## Hyphenation pattern licences (W-Q2)"
  echo
  sed -n '/^| Language tag/,$p' language/stdlib/hyphen_patterns/README.md
  echo
  echo "## Decisions"
  echo
  echo "| Question | Decision |"
  echo "|---|---|"
  echo "| Self-issued certificate in std:cms | Optional: \`cms_sign_detached\` takes one, and then adds ESS signingCertificateV2. OpenSSL verifies with it inside or given separately. |"
  echo "| signingTime | Kept as a signed attribute, as the build prompt asks; PAdES baseline profiles leave it out in favour of the PDF's /M, so a strict PAdES validator may say so. |"
  echo "| PDF 1.7-only structure types | TOC, TOCI, Note and the other PDF 1.7-only types go in the PDF 1.7 namespace; Note is written as FENote by callers that want PDF 2.0. |"
  echo "| Dual-licensed pattern sets | A set offered under a choice that includes MIT is taken under MIT; the Unlicense, public domain and the FSF all-permissive licence are admitted. |"
} > "$out"
rm -rf "$work"
echo "wrote $out"
grep -q '| FAIL |' "$out" && exit 1 || exit 0
