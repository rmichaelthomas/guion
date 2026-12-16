# std:font, std:pdf, std:cms, std:qr and std:hyphen: verification

Written by `scripts/verify-write-foundations.sh` on 2026-12-16 at commit 6e4390f5, on Apple M1 Pro, macOS 27.0.1.
Tools (run, never vendored): fontTools 4.69.1, pyphen 0.19.0, qpdf version 12.4.3, veraPDF 1.30.0, OpenSSL 4.1.1, zbarimg 0.23.95, pdftotext 26.03.0.
Fonts read (SIL OFL 1.1, not in this tree): Katagami Serif 2.0.0 (`@katagami/fonts`), Geologica, STIX Two Math 2.13.

| # | Check | Result |
|---|---|---|
| A1 | conformance suite (known answers, round trips, malformed input), guion test: 22 tests passed | PASS |
| A2 | stdlib_write_foundations.rs (the suite and the pattern licences):  | PASS |
| A3 | register_entries.rs (known issue 64, 200,000 fused tests on both tiers):  | PASS |
| B1 | std:font against fontTools (instances, HVAR, subset, MATH, CFF): MATH: 4522 MATH values compared, 0 differ | PASS |
| C1 | std:pdf against qpdf, veraPDF PDF/UA-2, OpenSSL and pdftotext: ok   the same input gives the same bytes | PASS |
| D1 | std:cms against OpenSSL cms -verify: ok   certificate key identifier | PASS |
| E1 | std:qr against zbarimg, versions 1-40, L/M/Q/H, byte and alphanumeric, at capacity: 320 symbols decoded by zbarimg, 0 differ; masks used: [0, 1, 2, 3, 4, 5, 6, 7] | PASS |
| F1 | std:hyphen against pyphen, 10,000 words per shipped set: 53 of 53 sets identical | PASS |

## Details

### B1 std:font

```
KatagamiSerif.woff2 wght=100: 3895 glyphs compared, 0 differ
KatagamiSerif.woff2 wght=300: 3895 glyphs compared, 0 differ
KatagamiSerif.woff2 wght=450: 3895 glyphs compared, 0 differ
KatagamiSerif.woff2 wght=600: 3895 glyphs compared, 0 differ
KatagamiSerif.woff2 wght=777: 3895 glyphs compared, 0 differ
KatagamiSerif.woff2 wght=900: 3895 glyphs compared, 0 differ
KatagamiSerif-Italic.woff2 wght=100: 3896 glyphs compared, 0 differ
KatagamiSerif-Italic.woff2 wght=450: 3896 glyphs compared, 0 differ
KatagamiSerif-Italic.woff2 wght=600: 3896 glyphs compared, 0 differ
KatagamiSerif-Italic.woff2 wght=900: 3896 glyphs compared, 0 differ
Geologica.ttf wght=450: 973 glyphs compared, 0 differ
Geologica.ttf wght=600: 973 glyphs compared, 0 differ
Geologica.ttf wght=900 CRSV=1 SHRP=100 slnt=-12: 973 glyphs compared, 0 differ
Geologica.ttf wght=600 CRSV=0.5 SHRP=30 slnt=-7: 973 glyphs compared, 0 differ
HVAR KatagamiSerif.woff2 wght=450: 3895 advances compared, 0 differ
HVAR KatagamiSerif-Italic.woff2 wght=777: 3896 advances compared, 0 differ
HVAR Geologica.ttf wght=600 CRSV=0.5 SHRP=30 slnt=-7: 973 advances compared, 0 differ
subset: 69 glyphs kept, 0 problems
4522 MATH values written; CFF glyph count 6760
MATH: 4522 MATH values compared, 0 differ
```

### C1 std:pdf

```
wrote 38421 bytes, 63 glyphs embedded
ok   qpdf --check
ok   the header is %PDF-2.0
ok   veraPDF PDF/UA-2
ok   the signature verifies (openssl cms)
ok   the signed bytes are the file without the Contents hole
ok   the manifest slot is in the first 64 KiB
ok   pdftotext reads the text through ToUnicode
ok   qpdf lists the embedded file
ok   the same input gives the same bytes
```

### D1 std:cms

```
ok   with its certificate
ok   without a certificate, the certificate given
ok   with a timestamp token attached
ok   64 KiB content
ok   a changed content is refused
ok   openssl reads ED25519
ok   openssl reads sha512
ok   openssl reads contentType
ok   openssl reads messageDigest
ok   openssl reads signingTime
ok   openssl reads signingCertificateV2
ok   openssl reads subjectKeyIdentifier
ok   certificate subject
ok   certificate key identifier
```

### E1 std:qr

```
320 symbols decoded by zbarimg, 0 differ; masks used: [0, 1, 2, 3, 4, 5, 6, 7]
```

### F1 std:hyphen

```
af	10000 words	identical
as	10000 words	identical
be	10000 words	identical
bg	10000 words	identical
bn	10000 words	identical
cop	10000 words	identical
cu	10000 words	identical
de-1901	10000 words	identical
de-1996	10000 words	identical
de-ch-1901	10000 words	identical
el-monoton	10000 words	identical
el-polyton	10000 words	identical
en-gb	10000 words	identical
en-us	10000 words	identical
es	10000 words	identical
et	10000 words	identical
eu	10000 words	identical
fi-x-school	10000 words	identical
fr	10000 words	identical
fur	10000 words	identical
gl	10000 words	identical
grc	10000 words	identical
gu	10000 words	identical
hi	10000 words	identical
ka	10000 words	identical
kk	10000 words	identical
kn	10000 words	identical
la	10000 words	identical
la-x-classic	10000 words	identical
la-x-liturgic	10000 words	identical
lt	10000 words	identical
ml	10000 words	identical
mr	10000 words	identical
mul-ethi	10000 words	identical
nb	10000 words	identical
nl	10000 words	identical
nn	10000 words	identical
oc	10000 words	identical
or	10000 words	identical
pa	10000 words	identical
pi	10000 words	identical
pl	10000 words	identical
pms	10000 words	identical
pt	10000 words	identical
rm	10000 words	identical
sa	10000 words	identical
sk	10000 words	identical
sq	10000 words	identical
ta	10000 words	identical
te	10000 words	identical
tk	10000 words	identical
uk	10000 words	identical
zh-latn-pinyin	10000 words	identical
```

## Speed (INFO; judged at W6 in MyMatters)

Interpreter only, through MyMatters' bench harness (`embedding/ios`, rows `gate_write_font` and `gate_write_pdf`).

Not measured with this merge: the device figures are taken in MyMatters' single device session at the end of the Write build, where W6 judges them (MyMatters `write-verification.md`, section G).

## Hyphenation pattern licences (W-Q2)

| Language tag | Licence | Outcome |
| --- | --- | --- |
| af | MIT | shipped (left 1, right 2) |
| ar | MIT | not shipped: the set has no patterns |
| as | MIT | shipped (left 1, right 1) |
| be | MIT | shipped (left 2, right 2) |
| bg | BSD-style (retain notice) | shipped (left 2, right 2) |
| bn | MIT | shipped (left 1, right 1) |
| ca | LPPL | excluded |
| cop | MIT | shipped (left 1, right 1) |
| cs | GPL-2.0-or-later | excluded |
| cu | MIT | shipped (left 1, right 2) |
| cy | LPPL | excluded |
| da | LPPL | excluded |
| de-1901 | MIT | shipped (left 2, right 3) |
| de-1996 | MIT | shipped (left 2, right 3) |
| de-ch-1901 | MIT | shipped (left 2, right 3) |
| el-monoton | MIT (any of LPPL or MIT; taken as MIT) | shipped (left 1, right 1) |
| el-polyton | MIT (any of LPPL or MIT; taken as MIT) | shipped (left 1, right 1) |
| en-gb | MIT | shipped (left 2, right 3) |
| en-us | FSF all-permissive | shipped (left 2, right 3) |
| eo | LPPL | excluded |
| es | MIT/X11 | shipped (left 2, right 2) |
| et | MIT | shipped (left 2, right 3) |
| eu | MIT-style | shipped (left 2, right 2) |
| fa | MIT | not shipped: the set has no patterns |
| fi | Distribution only (no right to modify): not permissive | excluded |
| fi-x-school | MIT | shipped (left 1, right 1) |
| fr | MIT | shipped (left 2, right 2) |
| fur | MIT | shipped (left 2, right 2) |
| ga | GPL-2.0-or-later | excluded |
| gl | Unlicense | shipped (left 2, right 2) |
| grc | MIT (any of LPPL or MIT; taken as MIT) | shipped (left 1, right 1) |
| grc-x-ibycus | LPPL | excluded |
| gu | MIT | shipped (left 1, right 1) |
| he | MIT | not shipped: the set has no patterns |
| hi | MIT | shipped (left 1, right 1) |
| hr | LPPL | excluded |
| hsb | LPPL | excluded |
| hu | MPL-1.1 | excluded |
| hy | LGPL-3.0 | excluded |
| ia | LPPL | excluded |
| id | GPL-2.0 | excluded |
| is | LPPL | excluded |
| it | LPPL | excluded |
| ka | MIT | shipped (left 1, right 2) |
| kk | Public domain | shipped (left 2, right 2) |
| kmr | LPPL | excluded |
| kn | MIT | shipped (left 1, right 1) |
| la | MIT | shipped (left 2, right 2) |
| la-x-classic | MIT | shipped (left 2, right 2) |
| la-x-liturgic | MIT | shipped (left 2, right 2) |
| lt | MIT | shipped (left 2, right 2) |
| lv | LGPL-2.1 or GPL-2.0 | excluded |
| mk | GPL | excluded |
| ml | MIT | shipped (left 1, right 1) |
| mn-cyrl | LPPL | excluded |
| mn-cyrl-x-lmc | No licence stated | excluded |
| mr | MIT | shipped (left 1, right 1) |
| mul-ethi | MIT | shipped (left 1, right 1) |
| nb | FSF all-permissive | shipped (left 2, right 2) |
| nl | MIT | shipped (left 2, right 2) |
| nn | FSF all-permissive | shipped (left 2, right 2) |
| no | FSF all-permissive | not shipped: the set has no patterns |
| oc | MIT | shipped (left 2, right 2) |
| or | MIT | shipped (left 1, right 1) |
| pa | MIT | shipped (left 1, right 1) |
| pi | MIT | shipped (left 1, right 2) |
| pl | MIT | shipped (left 2, right 2) |
| pms | MIT | shipped (left 2, right 2) |
| pt | BSD-3-Clause | shipped (left 2, right 3) |
| rm | MIT | shipped (left 2, right 2) |
| ro | No licence stated | excluded |
| ru | LPPL | excluded |
| sa | Permissive (use, copy, modify, distribute) | shipped (left 1, right 3) |
| sh-cyrl | LPPL | excluded |
| sh-latn | LPPL | excluded |
| sk | MIT | shipped (left 2, right 3) |
| sl | LPPL | excluded |
| sq | MIT | shipped (left 2, right 3) |
| sr-cyrl | GPL | excluded |
| sv | LPPL | excluded |
| ta | MIT | shipped (left 1, right 1) |
| te | MIT | shipped (left 1, right 1) |
| th | LPPL | excluded |
| tk | MIT | shipped (left 2, right 2) |
| tr | LPPL | excluded |
| uk | MIT (any of MIT or LPPL; taken as MIT) | shipped (left 2, right 2) |
| vi | MIT | not shipped: the set has no patterns |
| zh-latn-pinyin | MIT | shipped (left 2, right 3) |

## Decisions

| Question | Decision |
|---|---|
| Self-issued certificate in std:cms | Optional: `cms_sign_detached` takes one, and then adds ESS signingCertificateV2. OpenSSL verifies with it inside or given separately. |
| signingTime | Kept as a signed attribute, as the build prompt asks; PAdES baseline profiles leave it out in favour of the PDF's /M, so a strict PAdES validator may say so. |
| PDF 1.7-only structure types | TOC, TOCI, Note and the other PDF 1.7-only types go in the PDF 1.7 namespace; Note is written as FENote by callers that want PDF 2.0. |
| Dual-licensed pattern sets | A set offered under a choice that includes MIT is taken under MIT; the Unlicense, public domain and the FSF all-permissive licence are admitted. |
