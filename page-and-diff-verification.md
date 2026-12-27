# std:page, std:diff and url_resolve: verification

Written by `scripts/verify-page-and-diff.sh` on 2026-12-26, at a557a585 on `feat/page-and-text-diff`. `main` was at `9da94b3` when the work began, as the build named it.

Machine: Apple M1 Pro, 16 GB, macOS 27.0.1.

| Id | Check | Result |
|---|---|---|
| U1 | every example of RFC 3986 sections 5.4.1 and 5.4.2 (strict), then mailto:, javascript:, data:, //host/x, ?q, #f, a bracketed bad host and what else a page can write (rfc 3986 5.4.1: 23; 5.4.2: 19; others: 40; wrong: 0) | PASS |
| P1 | 23 pages read line for line as Koncord's tests write them out, with each block's place found from its HtmlNode; the 3 differences meant are in evaluation/development/page/README.md (pages: 23; lines: 273; wrong: 0) | PASS |
| P2 | limits, pictures, spans, text no paragraph holds, table rows as drawn, base addresses, refused input (checks: 47; wrong: 0) | PASS |
| P3 | JSON-LD as a browser reads it, microdata, OpenGraph, citation meta, relations, and what is inside what (checks: 100; wrong: 0) | PASS |
| P4 | forms, owners, labels, autofill, options, what a field asks for, and the notes (checks: 179; wrong: 0) | PASS |
| P5 | 100,000 nested elements, 5 MB of JSON-LD, a form of 10,000 fields, broken UTF-8 and seven more: each a reading or a typed error inside the default limits (checks: 12; wrong: 0) | PASS |
| P6 | 1,500 pages cut up at random: no trap, and the same page twice reads the same (read: 1500; refused: 0; differ: 0) | PASS |
| P7 | no capability is needed: std:page, std:diff and std:url import no module that reaches outside | PASS |
| D1 | 5,000 seeded pairs rebuild both texts and swap with their inputs; 2,000 small pairs are as short as a plain table finds; Koncord's text cases; Arabic, Japanese, joined emoji, combining marks and mixed directions; the work limit (checks: 12426; wrong: 0) | PASS |
| T1 | the same programs as Rust tests, and both examples run | PASS |
| T2 | machine code shares a record's list of words, and copies it before it changes | PASS |
| T3 | guion fmt --check on every new Guion file | PASS |
| T4 page_reading | guion lint language/examples/page_reading.gu | PASS |
| T4 text_changes | guion lint language/examples/text_changes.gu | PASS |
| T4 page | guion lint language/stdlib/page.gu | PASS |
| T4 diff | guion lint language/stdlib/diff.gu | PASS |
| T4 url | guion lint language/stdlib/url.gu | PASS |
| S1 | page_read_bytes, an article of 1000374 bytes (3363 blocks), interpreter only: median 231.7 ms of 11 runs (goal: under 1000 ms) | PASS |
| S2 | diff_words, 10,000 words with 200 edits (468 steps), interpreter only: median 59.4 ms of 11 runs (goal: under 500 ms) | PASS |
| S3 | page_read_bytes, an article of 1000374 bytes (3363 blocks), machine code on: median 236.4 ms of 11 runs | INFO |
| S4 | diff_words, 10,000 words with 200 edits (468 steps), machine code on: median 54.0 ms of 11 runs | INFO |
| M1 | scripts/pre-merge-check.sh | PASS |

Not run: nothing.

## Koncord's cases

From its repository at commit `81e761e`. The `forms` pages are not listed in the folder's `PINS.md`; its history has them written by commits `e15cdcd0` and `583fb2e2`. A case is a test function.

| Tests | Koncord's | Ported | What is left out, and why |
|---|---|---|---|
| DeclarationReaderTests | 11 | 11 | The names of the standards each reading rests on (`voices`) and whose parser made it (`parse`) are Koncord's own bookkeeping and have no counterpart. `Number("-Infinity")` is no number here: a measure is a finite one. |
| ContentReaderTests | 9 | 5 | Left out: `testCSSEscape` (std:page gives an `HtmlNode`, not a written locator), `testAPositionThatIsNotAWholeNumberIsNoPosition` (decodes Koncord's stored record; the page's own case is in `positions`), and the two tests of merging with a running page. Of `testTheLimits`, the line about the observer's script. |
| UnmarkedTextTests (InlineRuns and text no paragraph holds) | 4 | 4 | Nothing. |
| FormReaderTests | 26 | 24 | Left out: `testAnOptionUnderAnElementTheTwoParsersDisagreeAboutIsNotCompared` (a flag for comparing with WebKit) and `testALocatorEscapesAnIDThatNeedsIt` (locators). A list says `select` with `multiple`, where Koncord says select-one for every list. |
| FieldPurposeTests | 9 | 8 | Left out: `testEveryFactHasAReaderFacingName` (words for a screen). |
| FormDisagreementTests | 13 | 10 | Left out: `testABoxTheReaderTickedIsNotADisagreement` (what a person did, not the page's bytes), `testTheRegistrableSiteReadsACoUkName` (no public suffix list) and `testEverySentenceIsSaidInWords` (words for a screen). `testASubdomainIsTheSameSite` is ported with the other answer the build asks for: the hosts are given as `under_the_other`, and nothing is said of their being one site. |
| SentRecordFactsTests | 2 | 0 | Left out: both are about a stored receipt of what was sent. |
| CopyComparisonTests | 15 | 10 | Left out: the three tests of pictures, `testBlocksFromTheRunningPageAreIgnored` (whose parser made a block) and `testTheCause` (digests kept with a copy). |

## Choices made while building

Each is Claude's choice, listed so it can be struck.

- Record and field names of `std:page`, and one block for a whole table, at its first cell, with its rows, its header and each cell's links.
- A thing declared inside another is an entry of its own in `declared`, naming its parent and the property it is under. A microdata scope that is another's property names it too.
- `facts` (dates, references, sections, values, terms) are kept from Koncord's reading, though the build did not name them.
- `cut_by` lists every limit that stopped something, and `cut` is whether there is one. What lies past the block limit is not called furniture.
- A field whose `type` and label say nothing has an empty `asks_for`; a password field's `value` is given as the page wrote it, like any other.
- `sends_elsewhere` is given for `under_the_other` as well as `different_host`, so that a caller decides; it is given again for a button that sends to a host of its own.
- `level` is a whole number: `aria-level="2.5"` reads as 2.
- `diff_blocks` treats a block as the same only when its text is the same to the character.
- Comparing two texts the other way round gives the same answer read backwards; the build asked only that the counts swap.
- `url_resolve` percent-encodes what an address cannot hold (a space, a letter outside ASCII) and leaves an existing `%` alone.
- Reading the page showed that machine code copied a record's list of numbers on every read. That is fixed in the runtime rather than worked round in the module.
