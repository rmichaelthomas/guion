# std:document writes .docx and .odt: verification

Written by `scripts/verify-office-writing.sh` on 2026-12-27, on `feat/office-writing`, over the change this file came with.

| Id | Check | Result |
|---|---|---|
| R1 | 2,000 made .docx documents come back as they were, and the same one twice is the same bytes | PASS |
| R2 | 2,000 made .odt documents likewise | PASS |
| R3 | each goes through the other format; one that office_text_losses finds nothing in comes back whole | PASS |
| R4 | every .docx and .odt in evaluation/development settles: what is read, written and read again is the same | PASS |
| K1 | a text box, a chart with its workbook and an OpenDocument chart are kept with their parts; no macro is | PASS |
| H1 | 100,000 nested elements, a billion columns, entities, broken UTF-8, cut files, parts that name themselves: refused or bounded | PASS |
| H2 | documents that name what they do not have are E_DOCUMENT_VALUE | PASS |
| H3 | parts damaged at random for 8 seconds: no panic, and what is read is written and read again | PASS |
| G1 | the same work from Guion, with document_read's answers for every fixture unchanged | PASS |
| G2 | the browser VM gives the same results and bytes | PASS |
| G3 | guion fmt --check and guion lint | PASS |
| V1 | 60 documents in each format hold to their schemas (scripts/check-office-files.py) | PASS |
| V2 | LibreOffice opens one of everything in both formats | PASS |
| V3 | Microsoft Word opens the files: it is not on this computer, so this cannot be shown here | INFO |

Not run:

- H3 for ten minutes: GUION_VERIFY_SKIP_SLOW was set
- M1, scripts/pre-merge-check.sh: GUION_VERIFY_SKIP_SLOW was set
