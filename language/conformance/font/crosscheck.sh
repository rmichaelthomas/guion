#!/usr/bin/env bash
# std:font against fontTools (run, never vendored):
#  - font_instance must match fontTools' instancer outline for outline, composite for composite,
#    and advance for advance, on each font and axis setting below;
#  - font_instance_subset must give a TrueType font fontTools loads, with the cmap renumbered and
#    every kept glyph equal to fontTools' instance;
#  - font_variable_advance must equal hmtx plus fontTools' HVAR delta for every glyph;
#  - font_math must read every MATH value fontTools reads, and the CFF reader count the glyphs.
# Usage: crosscheck.sh <guion> <work dir> <python with fontTools> <Katagami Serif dir> <Geologica.ttf>
#        <STIXTwoMath-Regular.ttf> <STIXTwoMath-Regular.otf>
set -euo pipefail
guion=$1; work=$2; py=$3; kat=$4; geo=$5; stix=$6; stixotf=$7
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$work"; cp "$here"/*.gu "$work/"
cp "$kat/KatagamiSerif.woff2" "$kat/KatagamiSerif-Italic.woff2" "$geo" "$stix" "$stixotf" "$work/"
cd "$work"
fail=0
inst() {
  local font=$1; shift
  "$guion" run --file-root . instance.gu "$font" out.ttf "$@"
  local args=(); while [ $# -gt 0 ]; do args+=("$1=$2"); shift 2; done
  printf "%s %s: " "$font" "${args[*]}"
  "$py" "$here/compare_instance.py" "$font" out.ttf "${args[@]}" | tail -1 || fail=1
}
for w in 100 300 450 600 777 900; do inst KatagamiSerif.woff2 wght $w; done
for w in 100 450 600 900; do inst KatagamiSerif-Italic.woff2 wght $w; done
g=$(basename "$geo")
inst "$g" wght 450
inst "$g" wght 600
inst "$g" wght 900 CRSV 1 SHRP 100 slnt -12
inst "$g" wght 600 CRSV 0.5 SHRP 30 slnt -7
adv() {
  local font=$1; shift
  "$guion" run --file-root . advances.gu "$font" "$@" > adv.txt
  local args=(); while [ $# -gt 0 ]; do args+=("$1=$2"); shift 2; done
  printf "HVAR %s %s: " "$font" "${args[*]}"
  "$py" "$here/compare_advances.py" "$font" adv.txt "${args[@]}" | tail -1 || fail=1
}
adv KatagamiSerif.woff2 wght 450
adv KatagamiSerif-Italic.woff2 wght 777
adv "$g" wght 600 CRSV 0.5 SHRP 30 slnt -7
text='Write, signed: Café naïve Ἐπίγραμμα Привет Tiếng Việt ﬁ — “quotes” 0123456789'
"$guion" run --file-root . subset.gu KatagamiSerif.woff2 sub.ttf "$text" > pairs.txt
printf "subset: "; "$py" "$here/compare_subset.py" KatagamiSerif.woff2 sub.ttf "$text" pairs.txt || fail=1
"$guion" run --file-root . math.gu "$(basename "$stix")" math.txt "$(basename "$stixotf")"
printf "MATH: "; "$py" "$here/compare_math.py" "$(basename "$stix")" math.txt || fail=1
exit $fail
