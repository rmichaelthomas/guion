# Verification: exact decimal numbers (`std:decimal`), the versioned formula language (`std:formula`) and ISO 4217 data (artifact format 108)

Every check below is a command. Section E needs an iPhone connected and unlocked for its device rows;
without a device run, or a device log the coordinator saved at `target/verify-decimal-and-formula/device.log`,
section E is "NOT RUN", which is a blocking failure.

## Decisions

The build prompt marks five things "[Claude's choice]": the representation, the arithmetic rules, the
formula limits, the formula semantics and the compiled form. Each is listed first, with what was chosen
and whether it differs from the prompt's default. The calls the plan made while meeting the tree, and
what changed during the build, follow.

### The prompt's [Claude's choice] items

| Decision | What was chosen | Why, and where it changed from the prompt's default |
|---|---|---|
| Representation of `Decimal` (section 3) | A record `Decimal(coefficient: Int, exponent: Int)`, always normalized when it leaves a public function: trailing zeros stripped, zero is `Decimal(0, 0)`, no negative zero. Inputs need not be normalized. | As the prompt. `==` on two Decimals is equality of value. `decimal_neg` and `decimal_abs` normalize but never round, so a coefficient of more than 34 digits that the caller built stays as it is. |
| Arithmetic rules (section 3) | IEEE 754 decimal128 as Python's `decimal` has it: `Context(prec=34, rounding=ROUND_HALF_EVEN, Emin=-6143, Emax=6144)`; each operation rounds the exact result once; above the range is `R_DECIMAL_OVERFLOW`; below it the result is subnormal and rounds to a multiple of 10^-6176 (zero becomes `Decimal(0, 0)`); no NaN, no infinity. | As the prompt. The oracle is Python's `decimal` at that context (section A), plus the General Decimal Arithmetic test cases (`dectest`). |
| `0 / 0` and large integer quotients | `0 / 0` is `R_DIV_ZERO`; an integer quotient of more than 34 digits (`decimal_div_floor`, `decimal_rem`) is `R_DECIMAL_OVERFLOW`. | The prompt gave `R_DIV_ZERO` for division by zero; "0 / 0 too" is the prompt's. The overflow rule is Python's `DivisionImpossible`, which IEEE 754 requires, mapped to the one overflow code. |
| `decimal_pow_int` | Correctly rounded: the exact power rounded once, a negative exponent as the exact reciprocal of the exact power rounded once; `0^0` and `0^negative` are `R_DIV_ZERO`. A power beyond Guion's `Int` is bounded from both sides at 80 digits, doubled until both round alike. | The prompt did not fix this. The oracle computes the exact power and rounds once, so the check is of correct rounding, not of one implementation's algorithm. |
| `decimal_parse` and `decimal_to_text` | Optional sign, digits with optional point (`5.` and `.5` accepted), optional exponent; nothing else (`E_DECIMAL_PARSE`). Text writes plain notation for exponents -40..40, scientific (`1.5e+50`) otherwise; a value of more than 34 digits is rounded whatever the text's length; an exponent beyond 25 digits counts as 10^25. | As the prompt for the notation; the 25-digit exponent rule is the one addition (it keeps parsing bounded). `decimal_parse` reads what `decimal_to_text` writes. |
| Limits of a formula (section 5) | Source up to 8,192 UTF-8 bytes, nesting up to 64, up to 1,024 `ref` and `range` uses. | As the prompt. The 1,024 limit never fires today: 8,192 bytes cannot hold more than 910 uses. `E_FORMULA_LIMIT` spans from the first scalar that does not fit to the end of the source. |
| No implicit conversion | `"1" + 1` and `1 + true` are `R_FORMULA_TYPE`, not 2. A condition (`if`, `and`, `or`, `not`) takes a bool or empty (false); a number or text is `R_FORMULA_TYPE`. | As the prompt ("Guion's rule of no implicit conversion holds"). Two variances from OpenFormula (6.3.12 and 6.3.5 convert); both are listed under the spec statements not followed, below. |
| Empty | Reads as 0 in a number position and as "" in a text position; beside money it is zero money of the other's currency; in a comparison it takes the other operand's kind; in a condition it is false (4.7). | As the prompt, with the comparison and money cases the prompt did not spell out. |
| Errors propagate | The leftmost error among the operands wins; only `iserror` and the functions that handle errors (`COUNT`, `COUNTA`, `ISERR`, `ISNA`, `ISLOGICAL`, `ISNONTEXT`, `ISNUMBER`, `ISTEXT`) take an error as a value. `iferror` is not in OpenFormula's Small Group and is not built (it is not in `functions.txt`). | As the prompt. |
| Text comparison | Case-sensitive by Unicode scalar value, no collation, no normalization, no locale: HOST-CASE-SENSITIVE is true (OpenFormula 3.4, 6.4.7 to 6.4.9). The rule and its sections are in the header of `language/stdlib/formula.gu`. | The prompt said to follow OpenFormula's rule as read. OpenFormula makes case sensitivity a host setting; version 1 sets it true, and scalar order is Guion's own `Text` ordering, which lets section D's cross-check against compiled Guion agree. |
| Comparing different kinds | `R_FORMULA_TYPE` (a number with text, and so on). Money in two currencies is `R_FORMULA_CURRENCY`. | As the prompt. This is a variance from 6.4.7, which returns FALSE. |
| Dates | `date +/- number` is a date (the number must be whole, else `R_FORMULA_NUM`); `date - date` is a number of days; ordering compares days. `today()` is a date; `now()` is a number (days with fraction since 1970-01-01T00:00 in `zone`, because an OpenFormula DateTime is a Number, 4.3.4); `time()` is a number (fraction of a day); `hour`, `minute`, `second` take a number or a date. | The prompt gave the date arithmetic; the kinds of the clock functions are this build's (plan, call 5). |
| Money | `money +/- money` in one currency is money; `money * number` and `money / number` round half to even to the currency's minor units (`std:currency_data`); `money / money` in one currency is a number; `money +/- number` is `R_FORMULA_TYPE`; an unknown currency code is `R_FORMULA_CURRENCY`. | As the prompt. |
| Functions computed through `Float64` | **Changed.** The prompt said to convert with `decimal_to_float`, compute with `std:math` and convert back. No function uses `Float64`: every one is computed in Decimal by Guion code (see "Float64 replaced by Decimal elementary functions" below). | The result of a `Float64` library call can differ in the last digit between hosts, and the corpus freezes results for ever; a result the same on every platform and every release needs an algorithm Guion owns. |
| The compiled form | `Formula` is a flat instruction list evaluated by one loop, not a tree walked recursively; it is a cache, and the source with its version is all a caller keeps. | As the prompt. `formula_compile` of the same source and version always gives an equal `Formula`. |
| Value record | `FValue(kind, number, text, flag)`, a record with a kind tag, not an enum (enum variants may hold only `Int`, `Float64`, `Bool`, `Text` or lists of those). `date` keeps its whole days as a Decimal. | As the prompt. |

### Calls the plan made while meeting the tree

| Decision | What was chosen | Why |
|---|---|---|
| OpenFormula edition | OpenDocument v1.4 Part 4, OASIS Standard 2025-10-06, with Errata 01 of 2026-12-07 (changes no semantics). The Small Group is section 2.3.2 E), 110 functions, the same names as 1.3. The source files are pinned by SHA-256 in `language/conformance/formula-1/README.md`. | The prompt says to use the latest OASIS Standard and record it; 1.4 is later than 1.3. Neither edition has a per-function table of test cases (one empty "Test Cases:" heading), so "every test case the specification gives" is the 205 worked examples and stated results the text carries (group `spec`, 69 sections, each cited). |
| Formula text compares as scalars | See "Text comparison" above. | Plan, call 1. |
| `dectest` scope | The `dq*.decTest` files (decQuad: precision 34, half_even, Emax 6144, Emin -6143) are the context `std:decimal` implements, and every finite case of the seven operations there runs. Cases in the general files run when their precision is at most 34 and their rounding is one `std:decimal` has, and are compared only when the expected result carries no Rounded, Inexact, Subnormal or Clamped condition from a smaller precision or other exponent limits (an exact result at precision p <= 34 is the same value at 34). Every other case is skipped and counted by reason. `divideint` and `remainder` truncate while Guion's `//` and `%` floor, so those cases run where the operand signs agree or the remainder is zero. | Plan, call 2. The count of cases run and each skip reason are in A2's row. |
| Spreadsheet canonical form | Upper-case names, no spaces, the given separator; `power(a, b)` is written `a^b`; `/ 100` is written `/100` (a typed `50%` canonicalises to `50/100`); `+` is written `&` when either operand is text at compile time, `+` otherwise; `==` and `!=` are `=` and `<>`. | Plan, call 6. The prompt's round trip needs one canonical text; these are the choices that make both directions total. |
| `std:currency_data` | The ISO 4217 "List One" published by SIX, 165 currency codes, `Pblshd` 2026-09-17, pinned by SHA-256 in `xtask/src/currency_data/mod.rs`; `cargo xtask currency-data [fetch\|generate\|check]` writes `language/stdlib/currency_data.gu` byte for byte. | The prompt fixed the module and the pinned source; `check` mode was added so section B can compare without writing. |
| Names reserved | `decimal`, `formula`, `currency-data` and the 13 `formula-*` helper modules are reserved in `crates/cli/src/package_name.rs` and `registry/reserved-names.json`. | A test keeps the list in step with the directory; the only Rust the build adds outside tests and the smoke crate. |

### What changed during the build

| Decision | What was chosen | Why |
|---|---|---|
| Bool ordering added to the language (artifact format 108) | `<`, `<=`, `>`, `>=` order two `Bool` values with `false < true`, in the compiler, the interpreter, the browser VM and (through the interpreter) machine code; a mixed pair such as `true < 1` is still `E_TYPE_OPERATOR`. Older artifacts load; an artifact that orders Bool values needs format 108 (the verifier refuses it below). | The formula language orders bool with `false < true` (OpenFormula 6.4.7), and section D compares formulas with the same expression compiled as Guion; without it Guion could not express the comparison. Fixing the gap in the language, not routing around it with a helper, is the standing rule. No existing program changes meaning (a Bool comparison was `E_TYPE_OPERATOR`). |
| `Float64` replaced by Decimal elementary functions | `decimal_sqrt`, `decimal_exp`, `decimal_ln`, `decimal_log10`, `decimal_log`, `decimal_pow`, `decimal_sin`, `decimal_cos`, `decimal_tan`, `decimal_asin`, `decimal_acos`, `decimal_atan`, `decimal_atan2` and `decimal_pi()` were added to `std:decimal`, correctly rounded (the exact value rounded once, half to even) by Ziv's strategy over `Int` at 48, 96, 192 and 384 working digits. A domain error (a negative `pow` base with a fractional exponent, base 1 of `log`) is the new `R_DECIMAL_DOMAIN`; `R_FORMULA_NUM` is the formula's name for the same event. `RATE` and `IRR` are Newton's method in Decimal with a fixed rule in the header of `formula.gu`; STDEV and its kin take the square root of the variance as `VAR` computes it. | Row 10 as the prompt wrote it (compare `Float64`-computed functions with the Mac's) measured a host library, not Guion, and the frozen corpus would have recorded values another libm might disagree with in the last digit. The functions are cross-checked at 100,000 cases each against Python's `decimal` at 60 to 800 digits (section A4), and row 10 became "decimal elementary functions, same answers everywhere". |
| The corpus was regenerated before the first push | Before the `Float64` replacement the corpus recorded `Float64` results for 1,144 cases (the commit message of 85ea13f4 says so); after the replacement it was regenerated from the independent Python models, before anything was pushed, so the branch's history has one commit that adds `cases.jsonl` (0ce7919d) and none that edits it. | Invariant 4 forbids editing an expected result after the commit that adds it; the freeze applies to what ships. G4 checks that exactly one commit on the branch touches the file. |
| `fu_to_int` clamp rule | An integer parameter of 10^200 or more (a count, a year, a length) is taken as 10^40 in its sign. | Every function compares such a parameter with limits far below that, so the answer is the same as for the true value, and none of them can abort at Guion's `Int` limit (commit 3711707c). It is a documented rule in the header of `formula.gu`. |
| Spec statements not followed | `ISNUMBER(TRUE())` is FALSE: 6.15.9 says that if it is TRUE then TRUE shall have the value 1, and 6.13.22 allows an evaluator with a distinct Logical type to return FALSE; version 1 has one. `AND(12; 10)` is `E_FORMULA_TYPE` (span 4 to 6) where 6.15.1 says it produces TRUE: a number is not a condition. Both are in `spec` cases with the section cited and the variance named, and in "Variances" in the header of `formula.gu` (OpenFormula 2.4 asks for that list). | Guion has no implicit conversion between kinds and bool is not a number. |
| Different kinds compare to `R_FORMULA_TYPE` | See above; 6.4.7 returns FALSE. | An error is more useful than a silent FALSE, and it matches Guion, where comparing a `Text` with an `Int` is a type error. |
| Compiler fix: text literals that look like punctuation | A text literal `")"`, `"]"` or `"}"` as the first argument of a call, or in a list or map literal (`f(")", 1)`, `["]"]`, `{"}": 1}`), was read as the closing bracket because the parser compared token text only. `Token::is` also requires the token not to be a text literal. | A formula source, and any program, can hold such a literal; it is fixed where it is (commit a734c120) with tests in `crates/compiler/tests/pipeline.rs`. No program that compiled before changes meaning. |
| `std:formula` additions to the prompt's API | `E_FORMULA_TYPE` (the prompt asks for compile-time type errors where the source decides them, and names no code), `E_FORMULA_SEPARATOR` and `E_FORMULA_SHEET_{OPERATOR,LITERAL,REF,GROUPING}` for the spreadsheet notation, `FValue` constructors and `fv_equal`, and the `formula_*` helper modules (`formula_registry`, `formula_eval`, `formula_syntax`, `formula_sheet`, `formula_fn_*`). | The prompt listed six compile codes and asked for type errors the source alone decides, and for errors with spans in the notation text; the helpers keep each file readable (section 2 allows splitting). |
| Every function, none left out | All 110 Small Group functions are built, `INDEX`, `HLOOKUP`, `VLOOKUP`, `MATCH`, `ROWS`, `COLUMNS` and the database functions over the blocks the caller supplies; none needs the sheet's layout, so nothing is listed as left out. | The prompt allowed listing a function that needs sheet geometry; none does (no `INDIRECT` or `OFFSET` in the Small Group). C4 compares the list with the specification's and prints every exclusion (none). |
| `INDEX` returns one value | A row or column index of 0 that would return more than one cell is `R_FORMULA_TYPE`: a formula yields one value, not an array. | The one variance from 6.14.6 that the language shape forces. |
| `ISNUMBER` and `COUNT` | `ISNUMBER` is TRUE for a number, a date and money; `COUNT` counts number and money cells, not dates. | Section 4.3.1 makes all three Numbers; `COUNT` counts what `SUM` sums. |
| `PROPER`, `TRIM`, `MATCH` | `PROPER` follows the section's letter rule literally (`"it's"` is `"It'S"`); `TRIM` collapses runs of two or more white-space characters but leaves a single tab or line feed; `MATCH` is case-insensitive by Unicode case folding because its own section says so. | The sections read literally; listed so no one is surprised. |
| Corpus files | `language/conformance/formula-1/` holds `cases.jsonl` (33,296 cases), `functions.txt` (110 names), `gen_corpus.py` and `README.md`; its test runs in the default suite (`formula_1_corpus_passes_every_case`, `formula_1_function_list_is_the_registry`). Expected values come from independent Python models using Python's `decimal`, never from `std:formula` itself. | The prompt's rule; the README names the source of every value. |
| Speed work | The evaluator is a flat instruction list (the prompt's choice); the measured figures are in section E (rows 11 and 12) and any runtime change is in "Runtime speed changes" below. | Rows 11 and 12 are blocking on the device (p99 under 1 ms per compile, 10,000 evaluations under 50 ms). |

## Spec cases that keep the exact decimal answer

Three `spec` cases state a result that binary floating point holds only approximately; each keeps the
exact decimal answer (34 digits, half to even) and carries `"exact_decimal":true`. The script lists them
from the corpus in C5: `spec-00001` and `spec-00002` (6.13.34 VALUE, `value("2:00")` is 2/24) and
`spec-00132` (6.10.18 TIME, `time(36, 90, 120)`).

## Runtime speed changes

*To be filled in by the coordinator.* Any change outside the files in section 2 of the build prompt made to
meet the iPhone gates (rows 11 and 12), each with its before and after figures, and, if a new instruction
or artifact format was needed, the reason.

| Change | Files | Before | After |
|---|---|---|---|
| _(none recorded yet)_ | | | |

## Invariants 2 and 3 as checked

Invariant 2 (a Decimal is normalized when it leaves a public function) is checked by the section A cases
that compare `decimal_to_text` of every result and by `stdlib_decimal.rs`. Invariant 3 (the formula-1
corpus passes at every commit after Phase 4) is run by G3 in a temporary worktree for every commit after
the one that added the corpus (0ce7919d) besides HEAD, which C1 covers; a commit that does not
build or fails the corpus test fails the row. Commit 0ce7919d itself added the corpus without its test,
which came one commit later (fd514bd2) and is the first commit the test can run at.

Generated by `scripts/verify-decimal-and-formula.sh` on 2026-12-14 at commit 4e38df38, on Apple M1 Pro, 27.0.1, load 2.93 1.95 1.80.

## A. Decimal (Python's decimal as the oracle, 100,000 cases per operation)

| # | Check | Result |
|---|---|---|
| A1 | oracle, add sub mul div div_floor rem round (six modes) pow_int parse to_text compare neg abs is_integer to_int from_int: 1,600,000 cases over 16 operations (100,000 each: abs, add, compare, div, div_floor, from_int, is_integer, mul, neg, parse, pow_int, rem, round, sub, to_int, to_text), seed 20261213, 0 disagreements with Python's decimal (Context(prec=34, rounding=ROUND_HALF_EVEN, Emin=-6143, Emax=6144), _decimal (libmpdec) 4.0.1, Python 3.15.2) | PASS |
| A2 | General Decimal Arithmetic: General Decimal Arithmetic test cases (speleotrove.com dectest.zip, archive SHA-256 b70a224cd52e82b7...): 9,861 cases in 14 files; 5,646 run, 5,646 passed, 0 failed, 4,215 skipped (by reason: 1444 NaN or infinity operand; 1318 result rounded (Inexact) by a context other than std:decimal's (precision or exponent range differ); 433 signed zero (an operand is -0); 253 signed zero (the result is -0); 205 Inexact result under a rounding other than half_even (arithmetic rounds half to even); 136 NaN or infinity result; 114 operand or result outside std:decimal's exponent range; 91 Overflow in a context other than std:decimal's; 68 Division_impossible at a precision other than 34; 64 quantize with rounding half_down or 05up (std:decimal has no such mode); 44 divideint/remainder truncate toward zero, std:decimal floors (operands of different signs); 31 quantize result limited by the context's exponent range; 14 precision above 34) | PASS |
| A3 | Float64 round trip: decimal_to_float(decimal_from_float(x)) == x for 100,000 seeded Float64 values, 0 failures | PASS |
| A4 | correctly rounded sqrt exp ln log10 log pow sin cos tan asin acos atan atan2 and decimal_pi: 1,300,000 cases over 13 functions (acos, asin, atan, atan2, cos, exp, ln, log, log10, pow, sin, sqrt, tan; 100,000 each), 0 disagreements with Python's decimal at 60 to 800 digits (a second ladder for the trigonometric functions), rounded once; decimal_pi: ok 3141592653589793238462643383279503 -33 = Python ok 3141592653589793238462643383279503 -33 | PASS |
| A5 | stdlib_decimal.rs: the module's own tests (every function, every error code, the edges of the context, normalization) (39 tests) | PASS |

## B. Currency data (ISO 4217, reproducible bytes, pinned hash)

| # | Check | Result |
|---|---|---|
| B1 | network: the list SIX publishes now (https://www.six-group.com/dam/download/financial-information/data-center/iso-currrency/lists/list-one.xml) has the pinned SHA-256 33139b438657d1cee116ba737807ea71d19d6de4b90f799a09c56f0cc6a1b0ff (Pblshd 2026-09-17) | PASS |
| B2 | cargo xtask currency-data check: regenerates language/stdlib/currency_data.gu from the hash-checked list and finds it byte for byte the committed file | PASS |
| B3 | stdlib_currency_data.rs: 165 codes in the table, minor units of each of USD, JPY, BHD, and unknown codes (3 tests) | PASS |

## C. Formula (the formula-1 corpus, spans, round trips, the function list)

| # | Check | Result |
|---|---|---|
| C1 | crates/cli/tests/stdlib_formula.rs, the whole file (the formula-1 corpus included; the ignored speed test is run by hand) (24 tests) | PASS |
| C2 | formula-1 corpus: all 33296 cases of language/conformance/formula-1/cases.jsonl pass through formula_compile and formula_eval, 0 mismatches (compile_error 116; core 4; function 18,844; limit 12; operator 12,115; random 2,000; spec 205); a test in the default suite, formula_1_corpus_passes_every_case | PASS |
| C3 | compile errors with exact spans (start inclusive, end exclusive, Unicode scalars): every_compile_error_has_its_exact_span, and the corpus's expected_error cases, all carrying start and end: E_FORMULA_ARITY 47; E_FORMULA_FUNCTION 13; E_FORMULA_LIMIT 10; E_FORMULA_RANGE 27; E_FORMULA_SYNTAX 34; E_FORMULA_TYPE 35; E_FORMULA_VERSION 8 ; total 174 | PASS |
| C4 | spreadsheet notation both ways, both separators: 3000 seeded random lines (sheet_random.tsv) and 319 hand lines (sheet_hand.tsv), each read to source, written back to canonical text, and read again to the same source; 0 mismatches (spreadsheet_notation_both_ways_with_round_trips) | PASS |
| C5 | function list: functions.txt (110 names) equals OpenFormula 1.4 section 2.3.2 E), the Small Group, name for name; exclusions: none; functions beyond the Small Group: none; and equals the registry in language/stdlib/formula_registry.gu (formula_1_function_list_is_the_registry) | PASS |
| C6 | cases that keep the exact decimal answer where the specification states a binary floating-point result (exact_decimal): spec-00001 6.13.34 value("2:00") => {"kind": "number", "number": "0.08333333333333333333333333333333333"}; spec-00002 6.13.34 value("2:00") == 2 / 24 => {"kind": "bool", "flag": true}; spec-00132 6.10.18 time(36, 90, 120) => {"kind": "number", "number": "1.563888888888888888888888888888889"} | INFO |

## D. Formulas against compiled Guion (20,000 formulas, 0 disagreements)

| # | Check | Result |
|---|---|---|
| D1 | the formula language is Guion: seeded formulas against the same expression compiled by this branch's guion: 20,000 well-typed formulas (bool 8,501, number 8,577, text 2,922) in 20 compiled Guion programs, 0 disagreements; 1,000 ill-typed formulas, all refused by formula_compile ({'refused E_FORMULA_TYPE': 1000}) and by guion check ({'E_TYPE_ARGUMENT': 220, 'E_TYPE_CONDITION': 91, 'E_TYPE_OPERATOR': 689}); 90 literals beyond the Decimal range agree; excluded: if with branches of different kinds: formula_compile accepts it (the untaken branch is not read), Guion's types do not | PASS |

## E. The iPhone (rows 9 to 12 on the simulator and the device; no Cranelift symbol)

| # | Check | Result |
|---|---|---|
| E1 Mac | row 1, invoke 1,000 times: median 0.0025 ms, p99 0.0027 ms per call (3.1 ms) | PASS |
| E1 Mac | row 2, SQLite: sum of 1..1000 read back: 500500 (6.4 ms) | PASS |
| E1 Mac | row 3, Ed25519 and did:key: did:key:z6MktwupdmLXVVqTzCw4i46r4uGyosGXRnR3XjN4Zq7oMMsw (0.6 ms) | PASS |
| E1 Mac | row 4, seal and open 1 MiB: opened 1048576 bytes (10.0 ms) | PASS |
| E1 Mac | row 5, DAG-CBOR: a5616e8401020323626f6bf5646e616d6565736d6f6b65646e6f6e65f6666e6573746564a26161fb3ff800000000000061626178 (0.1 ms) | PASS |
| E1 Mac | row 6, resolve_local, Los Angeles 2026: exact 1783191600; gap; fold 1793521800 1793525400; 2026c (0.4 ms) | PASS |
| E1 Mac | row 7, calendar_parse, own and named zones: exact Office 1783180800; exact Europe/Berlin 1768474800 (0.1 ms) | PASS |
| E1 Mac | row 8, std:merge (reported only): p99 insert 0.305 ms, p99 fugue_index_of 0.064 ms (build 1584 ms) | INFO |
| E1 Mac | row 9, std:decimal, 1,000 fixed operations: 1000 operations byte-identical to the Mac; hash fbc1e1c60dafd53d (16.1 ms) | PASS |
| E1 Mac | row 10, decimal elementary functions, same answers everywhere: 1000 cases byte-identical to the Mac; hash fda5acceba8cdf29 (614.3 ms) | PASS |
| E1 Mac | row 11, formula_compile speed (reported only; the gate is on the device): 1000 formulas, 47 characters on average, 0 did not compile; median 0.038 ms, p99 0.134 ms, worst 0.207 ms per formula (one invoke each) | INFO |
| E1 Mac | row 12, formula_eval speed, 10,000 in one invoke (reported only; the gate is on the device): 10,000 evaluations in one invoke: first 49.6 ms, median of 5 49.5 ms, best 49.2 ms (jobs made in 13 ms, a separate invoke); answers digest equals the Mac's | INFO |
| E1 Mac | functions run as machine code: 0; zone data 2026c | PASS |
| E2 simulator | row 1, invoke 1,000 times: median 0.0037 ms, p99 0.0067 ms per call (4.4 ms) | PASS |
| E2 simulator | row 2, SQLite: sum of 1..1000 read back: 500500 (5.7 ms) | PASS |
| E2 simulator | row 3, Ed25519 and did:key: did:key:z6MktwupdmLXVVqTzCw4i46r4uGyosGXRnR3XjN4Zq7oMMsw (0.6 ms) | PASS |
| E2 simulator | row 4, seal and open 1 MiB: opened 1048576 bytes (10.2 ms) | PASS |
| E2 simulator | row 5, DAG-CBOR: a5616e8401020323626f6bf5646e616d6565736d6f6b65646e6f6e65f6666e6573746564a26161fb3ff800000000000061626178 (0.2 ms) | PASS |
| E2 simulator | row 6, resolve_local, Los Angeles 2026: exact 1783191600; gap; fold 1793521800 1793525400; 2026c (0.5 ms) | PASS |
| E2 simulator | row 7, calendar_parse, own and named zones: exact Office 1783180800; exact Europe/Berlin 1768474800 (0.1 ms) | PASS |
| E2 simulator | row 8, std:merge (reported only): p99 insert 0.362 ms, p99 fugue_index_of 0.068 ms (build 1710 ms) | INFO |
| E2 simulator | row 9, std:decimal, 1,000 fixed operations: 1000 operations byte-identical to the Mac; hash fbc1e1c60dafd53d (16.8 ms) | PASS |
| E2 simulator | row 10, decimal elementary functions, same answers everywhere: 1000 cases byte-identical to the Mac; hash fda5acceba8cdf29 (660.3 ms) | PASS |
| E2 simulator | row 11, formula_compile speed (reported only; the gate is on the device): 1000 formulas, 47 characters on average, 0 did not compile; median 0.043 ms, p99 0.147 ms, worst 0.225 ms per formula (one invoke each) | INFO |
| E2 simulator | row 12, formula_eval speed, 10,000 in one invoke (reported only; the gate is on the device): 10,000 evaluations in one invoke: first 49.8 ms, median of 5 50.7 ms, best 49.7 ms (jobs made in 15 ms, a separate invoke); answers digest equals the Mac's | INFO |
| E2 simulator | functions run as machine code: 0; zone data 2026c | PASS |
| E2 simulator | built for aarch64-apple-ios-sim without jit, linked into the app, run in     iPhone 17 Pro (iOS 27.1) | PASS |
| E3 iPhone | row 1, invoke 1,000 times: median 0.0019 ms, p99 0.0025 ms per call (2.3 ms) | PASS |
| E3 iPhone | row 2, SQLite: sum of 1..1000 read back: 500500 (6.5 ms) | PASS |
| E3 iPhone | row 3, Ed25519 and did:key: did:key:z6MktwupdmLXVVqTzCw4i46r4uGyosGXRnR3XjN4Zq7oMMsw (0.5 ms) | PASS |
| E3 iPhone | row 4, seal and open 1 MiB: opened 1048576 bytes (9.2 ms) | PASS |
| E3 iPhone | row 5, DAG-CBOR: a5616e8401020323626f6bf5646e616d6565736d6f6b65646e6f6e65f6666e6573746564a26161fb3ff800000000000061626178 (0.2 ms) | PASS |
| E3 iPhone | row 6, resolve_local, Los Angeles 2026: exact 1783191600; gap; fold 1793521800 1793525400; 2026c (0.4 ms) | PASS |
| E3 iPhone | row 7, calendar_parse, own and named zones: exact Office 1783180800; exact Europe/Berlin 1768474800 (0.1 ms) | PASS |
| E3 iPhone | row 8, std:merge (p99 under 2 ms): p99 insert 0.372 ms, p99 fugue_index_of 0.062 ms (build 1635 ms) | PASS |
| E3 iPhone | row 9, std:decimal, 1,000 fixed operations: 1000 operations byte-identical to the Mac; hash fbc1e1c60dafd53d (14.8 ms) | PASS |
| E3 iPhone | row 10, decimal elementary functions, same answers everywhere: 1000 cases byte-identical to the Mac; hash fda5acceba8cdf29 (579.4 ms) | PASS |
| E3 iPhone | row 11, formula_compile speed (gate: p99 under 1 ms on the device): 1000 formulas, 47 characters on average, 0 did not compile; median 0.036 ms, p99 0.125 ms, worst 0.193 ms per formula (one invoke each) | PASS |
| E3 iPhone | row 12, formula_eval speed, 10,000 in one invoke (gate: total under 50 ms on the device): 10,000 evaluations in one invoke: first 45.1 ms, median of 5 45.1 ms, best 45.0 ms (jobs made in 12 ms, a separate invoke); answers digest equals the Mac's | PASS |
| E3 iPhone | functions run as machine code: 0; zone data 2026c | PASS |
| E3 iPhone | rows 1 to 12 on the iPhone, built for aarch64-apple-ios without jit and signed with the Apple Development identity (run just now; connected now: R. Michael’s iPhone 00008120-00025C480CF0201E (UDID) connected iPhone 14 Pro (iPhone15,2) physical ) | INFO |
| E4 | nm -a on the iOS device library libguion_ios_smoke.a (aarch64-apple-ios; from the last device build): 0 cranelift symbols | PASS |
| E5 | nm -a on the iOS simulator library libguion_ios_smoke.a (aarch64-apple-ios-sim): 0 cranelift symbols | PASS |
| E6 | nm -a on the simulator app binary: 0 cranelift symbols | PASS |
| E7 | nm -a on the device app binary (from the last device build): 0 cranelift symbols | PASS |

## F. Speed and size (information)

| # | Check | Result |
|---|---|---|
| F1 | release guion binary: 22436512 bytes (21.4 MiB) | INFO |
| F2 iphoneos | iOS static library libguion_ios_smoke.a (iphoneos, release, no jit): 101169672 bytes (96.5 MiB) | INFO |
| F2 iphonesimulator | iOS static library libguion_ios_smoke.a (iphonesimulator, release, no jit): 101173240 bytes (96.5 MiB) | INFO |
| F3 | scripts/pre-merge-check.sh speed: FAILED, a change from main to look at (see target/verify-decimal-and-formula/pre-merge.txt):  FAILED (failures=1)  | INFO |

## G. Invariants

| # | Check | Result |
|---|---|---|
| G1 | invariant 1: the Rust this branch changes (21 files) is tests, xtask (the currency-data command), the iOS smoke crate, the name reservation (package_name.rs) and four listed runtime changes: the compiler's punctuation-literal fix and Bool ordering (crates/compiler/src/lib.rs), artifact format 108 (crates/model/src/lib.rs), Bool ordering in the interpreter and its verifier (crates/vm-core/src/lib.rs, verify.rs); no Rust implements std:decimal or std:formula | PASS |
| G3 | invariant 3: the corpus test passes at HEAD (C2) and, in a temporary worktree, at each of the 5 commits after the corpus commit 0ce7919d that precede HEAD (fd514bd2a3790534cab35bc96e5d3124dcc87e17, ef9976a721ecce57c77d53e0a1a1d36f15d77ebc, 15b46808aac6cd5907503ac4a42613cd2b65ebbf, 013819dd73adf48f7073bccba259695c05d5faa1, b2f770eab634e172573a0d49d45a93572e4842cc) | PASS |
| G4 | invariant 4: language/conformance/formula-1/cases.jsonl is touched by exactly one commit on origin/main..HEAD (0ce7919d, which adds it), so no expected result has been edited since | PASS |
| G5 | invariant 5: no existing test or conformance file lost a test, a function or an assertion (6 existing test files were edited, only to add lines), and the workspace tests pass (H2); the language changes are Bool ordering (a Bool comparison was E_TYPE_OPERATOR) and the punctuation-literal fix (a text literal was read as a bracket) | PASS |
| G6 | invariant 6: 17 module files (decimal.gu, currency_data.gu, formula*.gu) import only std:currency_data, std:decimal, std:formula_eval, std:formula_fn_date, std:formula_fn_finance, std:formula_fn_info, std:formula_fn_lookup, std:formula_fn_math, std:formula_fn_stats, std:formula_fn_text, std:formula_fn_util, std:formula_functions, std:formula_registry, std:formula_sheet, std:formula_syntax, std:formula_types, std:http_types, std:time, std:types, std:unicode and call no clock, file, network, random or process function (the only std:time call is resolve_local, a pure zone lookup from the now_ms the caller passes); compile and eval are pure and a test checks it (compile_and_evaluation_are_deterministic_and_pure) | PASS |
| G7 | invariant 7: no registry crate or version that origin/main's Cargo.lock does not have, in the workspace lock or the smoke crate's; Cargo.lock:  | PASS |
| G8 | invariant 8: no added line of 96886 (the diff against the merge base) matches the ruled-out names (decoded at the top of this script), ignoring case, or the capitalised product name; the plain verb "matters" appears 3 times in ordinary English (read, not matched) | PASS |
| G9 | invariant 9: no added or changed file path names Android or Windows | PASS |
| G10 | artifact format 108 (Bool ordering): the constant and the verifier's gate (bool_order.rs runs it); older artifacts still load | PASS |
| G11 | every error code std:decimal, std:formula and std:currency_data use (22 codes) is in a module and in at least one test or corpus case, except one documented unreachable defence (table below) | PASS |

### Error codes

| Code | Module | Test files (occurrences) | Total | docs/reference.md |
|---|---|---:|---:|---:|
| `E_DECIMAL_MODE` | `decimal.gu` | stdlib_decimal.rs (18), iOS smoke data (1) | 19 | 2 |
| `E_DECIMAL_PARSE` | `decimal.gu` | stdlib_decimal.rs (30), iOS smoke data (29) | 59 | 2 |
| `E_FORMULA_ARITY` | `formula_syntax.gu` | fixtures/formula (39), formula-1 corpus (47) | 86 | 1 |
| `E_FORMULA_FUNCTION` | `formula_fn_date.gu`, `formula_fn_info.gu`, `formula_fn_lookup.gu` ... | fixtures/formula (11), formula-1 corpus (13) | 24 | 1 |
| `E_FORMULA_LIMIT` | `formula_sheet.gu`, `formula_syntax.gu` | fixtures/formula (11), formula-1 corpus (10) | 21 | 1 |
| `E_FORMULA_RANGE` | `formula_syntax.gu` | fixtures/formula (20), formula-1 corpus (27) | 47 | 1 |
| `E_FORMULA_SEPARATOR` | `formula_sheet.gu` | fixtures/formula (5) | 5 | 1 |
| `E_FORMULA_SHEET_GROUPING` | `formula_sheet.gu` | none: a defence no source that compiles reaches (documented in the module header) | 0 | 1 |
| `E_FORMULA_SHEET_LITERAL` | `formula_sheet.gu` | fixtures/formula (6) | 6 | 1 |
| `E_FORMULA_SHEET_OPERATOR` | `formula_sheet.gu` | fixtures/formula (12) | 12 | 1 |
| `E_FORMULA_SHEET_REF` | `formula_sheet.gu` | fixtures/formula (10) | 10 | 1 |
| `E_FORMULA_SYNTAX` | `formula_sheet.gu`, `formula_syntax.gu` | fixtures/formula (59), formula-1 corpus (34) | 93 | 1 |
| `E_FORMULA_TYPE` | `formula_syntax.gu` | fixtures/formula (31), formula-1 corpus (35) | 66 | 1 |
| `E_FORMULA_VERSION` | `formula_sheet.gu`, `formula_syntax.gu` | fixtures/formula (7), formula-1 corpus (8) | 15 | 1 |
| `R_DECIMAL_DOMAIN` | `decimal.gu`, `formula_eval.gu`, `formula_fn_util.gu` | stdlib_decimal.rs (17) | 17 | 2 |
| `R_DECIMAL_OVERFLOW` | `decimal.gu`, `formula_fn_math.gu`, `formula_types.gu` | stdlib_decimal.rs (39), fixtures/formula (230), formula-1 corpus (257), iOS smoke data (24) | 550 | 6 |
| `R_DIV_ZERO` | `decimal.gu`, `formula_fn_stats.gu`, `formula_types.gu` | stdlib_decimal.rs (15), fixtures/formula (592), formula-1 corpus (777), iOS smoke data (10) | 1394 | 7 |
| `R_FORMULA_CURRENCY` | `formula_eval.gu`, `formula_fn_finance.gu`, `formula_fn_util.gu` ... | fixtures/formula (804), formula-1 corpus (861) | 1665 | 2 |
| `R_FORMULA_NA` | `formula_fn_info.gu`, `formula_fn_lookup.gu`, `formula_fn_text.gu` ... | fixtures/formula (2685), formula-1 corpus (2871) | 5556 | 1 |
| `R_FORMULA_NUM` | `formula.gu`, `formula_eval.gu`, `formula_fn_date.gu` ... | fixtures/formula (3666), formula-1 corpus (4070), iOS smoke data (20) | 7756 | 4 |
| `R_FORMULA_REF` | `formula.gu`, `formula_eval.gu`, `formula_fn_stats.gu` ... | fixtures/formula (42), formula-1 corpus (244) | 286 | 2 |
| `R_FORMULA_TYPE` | `formula.gu`, `formula_eval.gu`, `formula_fn_date.gu` ... | fixtures/formula (3506), formula-1 corpus (4362) | 7868 | 2 |

22 codes; all found

## H. Build gates

| # | Check | Result |
|---|---|---|
| H1 | cargo build --release (the workspace) | PASS |
| H2 | cargo test --release --workspace --no-fail-fast (2816 tests) | PASS |
| H3 | cargo test -p guion-runtime --no-default-features (the interpreter alone, as the iOS library is built) (599 tests) | PASS |
| H4 | cargo fmt --all -- --check | PASS |
| H5 | scripts/verify-vm-size.sh check: guion_vm.wasm committed at base: 7266249 bytes; built from this tree as release (C0): 8634465 bytes; shipped: 7266459 bytes | PASS |

## Not run

- nothing

**Every blocking check passed.**
