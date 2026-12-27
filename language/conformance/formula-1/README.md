# formula-1: the version 1 conformance corpus of std:formula

This directory freezes version 1 of `std:formula`. `cases.jsonl` records, for 33,296 formulas, exactly
what `formula_compile(source, 1)` and `formula_eval` return. A formula written against version 1
evaluates the same in every later Guion release.

## The rule

A case's expected result never changes. Cases are only ever added.

A change to `std:formula` that alters any result recorded here is not a change to version 1: it is a new
version (version 2 has its known answers in `crates/cli/tests/fixtures/formula/table2.tsv`), and
`formula_compile(source, 1)` keeps version 1's behaviour for ever. Every commit after the one that added
this corpus must pass it (`cargo test -p guion-cli --test stdlib_formula`, tests
`formula_1_corpus_passes_every_case` and `formula_1_function_list_is_the_registry`).

A case that looks wrong is not edited: version 1 is what it is, and a correction ships as version 2.

Version 2 exists since 2026-12-27. Two cases, `compile_error-00046` and `compile_error-00051`, said that
the version number 2 is unknown, which is no fact about version 1; they ask for version 98 since.

## What is in this directory

| file | what |
| --- | --- |
| `cases.jsonl` | the cases, one JSON object per line, UTF-8, ASCII-escaped, `\n` line ends |
| `functions.txt` | the version 1 function list: 110 names, lowercase, sorted, one per line; equal to the names in `language/stdlib/formula_registry.gu` (a test checks it) |
| `gen_corpus.py` | the generator (see "Regenerating") |
| `README.md` | this file |

## The specification

OpenDocument Version 1.4, Part 4: Recalculated Formula (OpenFormula), OASIS Standard, 2025-10-06, with
Errata 01 of 2026-12-07 (which changes no semantics). The functions are the Small Group of section 2.3.2
(110 functions). Where version 1 differs from the specification the difference is listed under
"Variances" in the header of `language/stdlib/formula.gu` (section 2.4 of the standard asks for exactly
that); the cases follow the header.

- `OpenDocument-v1.4-part4-formula.html` SHA-256 `2066c49d9e2c9d3873b15ad216f0178b1901ebb773e8e8a4143fe7233144ced4`
- `OpenDocument-v1.4-errata01.html` SHA-256 `66183cab41ea95676f9813be19dd3d65fa6ca2509a0db932518bb99347c12661`

Version 1.4 carries no per-function table of test cases (one empty "Test Cases:" heading under 6.4.13).
The corpus records every worked example and every stated result the text gives for the functions built:
the 205 cases of group `spec`, over 69 sections, each with its `section`.

## The file format

One JSON object per line:

| field | meaning |
| --- | --- |
| `id` | stable and unique: `<group>-<number>`, for example `spec-00003`, `function:abs-00017`, `random-01234` |
| `group` | `spec`, `function:<name>`, `operator`, `compile_error`, `limit`, `core` or `random` |
| `origin` | where the case came from: `table:<name>` (a case table of `crates/cli/tests/fixtures/formula/`), `extra` (further cases per function), `hand` (written in `gen_corpus.py`), `random` |
| `section` | the OpenFormula section, on `spec` cases |
| `note` | what the case checks, on `spec` cases |
| `exact_decimal` | `true` where the case keeps the exact decimal answer (see below) |
| `version` | the version passed to `formula_compile`; absent means 1 |
| `source` | the formula text |
| `values` | an object from key to FValue, the values `ref("key")` reads; a key left out reads as `R_FORMULA_REF` |
| `blocks` | a list of blocks (a list of rows, each a list of FValue): the k-th block is the k-th distinct `range(...)` of the source, first use first |
| `now_ms`, `zone` | the instant (milliseconds since 1970-01-01 UTC) and the IANA zone handed to `formula_eval` |
| `expected` | the FValue `formula_eval` returns |
| `expected_error` | instead of `expected`, when `formula_compile` fails: `{"code", "start", "end"}`, offsets in Unicode scalars, start inclusive, end exclusive |

An FValue is an object with a `kind`:

- `{"kind":"empty"}`
- `{"kind":"number","number":"2.5"}`; `{"kind":"date","number":"19792"}` (whole days since 1970-01-01)
- `{"kind":"text","text":"abc"}`
- `{"kind":"bool","flag":true}`
- `{"kind":"money","number":"12.5","text":"USD"}` (the amount and the ISO 4217 code)
- `{"kind":"error","text":"R_FORMULA_NA"}`

A number is decimal text exactly as `decimal_to_text` writes it (no trailing zeros; an exponent form
such as `1e+34` beyond 40 digits). A case passes when the kind and the content are equal; numbers are
compared by that text.

## What the cases are

Counts at the commit that added the corpus:

| group | cases | what |
| --- | --- | --- |
| `spec` | 205 | the worked examples and stated results of the specification, one `section` each |
| `function:<name>` | 18,844 | the 110 functions: their table cases (exact values, rounding, empty, error, money and wrong-kind inputs, sequences, criteria, lookups, clock functions in several zones) and at least 8 `extra` cases each (empty, error and money inputs) |
| `operator` | 12,115 | every operator (`+ - * / // % == != < <= > >= and or`, unary `-` and `not`) with every pairing of empty, number, text, bool, date, money (USD, EUR, JPY, an unknown code) and error; number edges at the limits of the 34-digit context; money rounding to the minor units; dates; text order |
| `compile_error` | 116 | all seven codes with exact spans: `E_FORMULA_SYNTAX` 34, `E_FORMULA_TYPE` 25, `E_FORMULA_ARITY` 17, `E_FORMULA_FUNCTION` 13, `E_FORMULA_RANGE` 13, `E_FORMULA_VERSION` 8, `E_FORMULA_LIMIT` 4 (more of each, of every code, sit in the function groups) |
| `limit` | 12 | the edges of the limits: 8192 bytes, nesting 64, number range |
| `core` | 4 | control flow not tied to one function |
| `random` | 2,000 | seeded random expressions over refs, blocks, numbers, text, bools, dates, money and nested calls, 52% of them not errors |

Every function is computed in Decimal, none in Float64: the elementary functions (ACOS ASIN ATAN ATAN2
COS SIN TAN EXP LN LOG LOG10 SQRT, POWER with a fractional exponent) and the ones built on them (NPER
RATE IRR, STDEV and its kin, FV PV PMT DDB NPV with a fractional period) are correctly rounded to 34
digits, so the last digit is the same on every host. They have their tables in the function groups, and
all 110 functions take part in the random expressions.

### Where every expected value comes from

No expected value is the output of `std:formula`. The values are written by independent Python models of
the rules in the header of `formula.gu` and of the specification text, using Python's `decimal` module
(`Context(prec=34, rounding=ROUND_HALF_EVEN, Emin=-6143, Emax=6144)`) as the arithmetic oracle. The
elementary functions come from the oracle of `scripts/verify-decimal-and-formula-crosscheck.py` (series
at 60 to 800 digits in Python's `decimal`, rounded once to 34 digits), which the models call:

- `crates/cli/tests/fixtures/formula/gen_cases.py` (operators, kinds, money, dates, text, control flow, limits)
- `crates/cli/tests/fixtures/formula/gen_functions.py` (the functions, with the specification citation of each stated result)
- `gen_corpus.py` here: reads the case tables those two write, adds the extra cases, the hand cases and the random expressions by calling the same models through a small expression evaluator, and writes the corpus.

The compile-error spans follow the span rules of the header of `formula.gu`.

### Cases that keep the exact decimal answer

Three `spec` cases state a result that a binary floating-point implementation holds only
approximately; they keep the exact decimal answer (34 digits, half-even) and carry `"exact_decimal":true`:

| id | section | formula |
| --- | --- | --- |
| `spec-00001` | 6.13.34 VALUE | `value("2:00")` is `0.08333333333333333333333333333333333` (the specification: it is 2/24) |
| `spec-00002` | 6.13.34 VALUE | `value("2:00") == 2 / 24` is true, exactly |
| `spec-00132` | 6.10.18 TIME | `time(36, 90, 120)` is `1.563888888888888888888888888888889` |

## Regenerating

From the repository root:

    python3 -I language/conformance/formula-1/gen_corpus.py

writes `cases.jsonl` and `functions.txt` here, byte for byte the same every time (the seeds are fixed:
`random.Random(20261214)` for the extra cases and `random.Random(20261215)` for the random
expressions; the case tables read are the `.tsv` files next to the two models, themselves written by
`python3 -I gen_cases.py` and `python3 -I gen_functions.py` from `crates/cli/tests/fixtures/formula/`). At the
freeze, SHA-256 of `cases.jsonl` is
`2c0425a4b10b999a1a377e85ac45225f1e8dbd53f2a13f2e3251780032454c60` and of `functions.txt`
`0c882f2bba5cd36f6850af65fbfe722224529b8c876b37928ec0e1a9ac8e5e8e`.

An audit run with other seeds writes a scratch corpus elsewhere (it never touches this directory):

    python3 -I language/conformance/formula-1/gen_corpus.py --seed 777 --random 40000 --out /some/scratch/dir

The test driver is `crates/cli/tests/fixtures/formula/corpus_driver.gu`; it can also be run by hand:

    guion run --file-root language/conformance/formula-1 crates/cli/tests/fixtures/formula/corpus_driver.gu

## Adding cases

Append lines (new ids, nothing existing edited or renumbered). A case that a version 1 change would break
is evidence that the change belongs in `formula-2`.
