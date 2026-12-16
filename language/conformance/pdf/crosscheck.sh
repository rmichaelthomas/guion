#!/usr/bin/env bash
# std:pdf against qpdf, veraPDF, OpenSSL and pdftotext: tagged.gu writes a tagged, signed PDF 2.0
# with an embedded font subset (std:font, instanced at wght 450), three images, a link, an outline,
# XMP, an embedded file, a filled manifest slot and a CAdES signature made with std:cms.
# Usage: crosscheck.sh <guion> <work directory> <variable font with a wght axis, e.g. Katagami Serif>
set -euo pipefail
guion=$1; work=$2; font=$3
here=$(cd "$(dirname "$0")" && pwd)
mkdir -p "$work"
cp "$here/tagged.gu" "$here/rgba.png" "$here/rgb.png" "$here/photo.jpg" "$work/"
cp "$font" "$work/font.${font##*.}"
(cd "$work" && "$guion" run --file-root . tagged.gu "font.${font##*.}" tagged.pdf)
cd "$work"
fail=0
check() { if "$@" >/dev/null 2>&1; then echo "ok   $label"; else echo "FAIL $label"; fail=1; fi; }
label="qpdf --check"; check qpdf --check tagged.pdf
label="the header is %PDF-2.0"; check bash -c "head -c 8 tagged.pdf | grep -q '%PDF-2.0'"
label="veraPDF PDF/UA-2"; check bash -c "verapdf --flavour ua2 --format text tagged.pdf | grep -q '^PASS'"
label="the signature verifies (openssl cms)"; check openssl cms -verify -binary -noverify -inform DER -in tagged.pdf.cms -content tagged.pdf.signed-content -out /dev/null
label="the signed bytes are the file without the Contents hole"; check python3 - <<'PY'
import re
d = open("tagged.pdf", "rb").read()
m = re.search(rb"/ByteRange \[\s*(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s*\]", d)
a, b, c, e = map(int, m.groups())
assert a == 0 and c + e == len(d)
assert d[a:b] + d[c:c + e] == open("tagged.pdf.signed-content", "rb").read()
assert d[b:b + 1] == b"<" and d[c - 1:c] == b">"
PY
label="the manifest slot is in the first 64 KiB"; check bash -c "head -c 65536 tagged.pdf | grep -aq 'MYMATTERS-MANIFEST-v1'"
label="pdftotext reads the text through ToUnicode"; check bash -c "pdftotext tagged.pdf - | grep -q 'Ἐπίγραμμα and Привет'"
label="qpdf lists the embedded file"; check bash -c "qpdf --list-attachments tagged.pdf | grep -q document.mymatters"
label="the same input gives the same bytes"; check bash -c "cp tagged.pdf first.pdf && '$guion' run --file-root . tagged.gu font.${font##*.} tagged.pdf && cmp first.pdf tagged.pdf"
exit $fail
