# Triage of round three

Read from the `*.agent.jsonl` transcripts. One run per task, so each count is what happened once,
not a rate. A turn is one tool call, plus the closing report; this adds up to the 97 turns in
`summary.md`. Guion passed 12 of 12 in 97 turns, 2,054,655 tokens and $1.77; Python passed 12 of 12
in 58 turns, 489,973 tokens and $0.47.

## 1. Turns by kind

One kind per tool call, by what the call was mainly for. `brief` is reading the task, the samples and
the core reference (a `guion doc --list` or `std:X` sharing such a call stays here). `lookup` is a
call whose purpose was finding an API. `fix` answers a failed check or run. `test` is a probe or an
extra test run. `other` is scaffolding and renaming.

| task | brief | lookup | write | fix | test | other | report | Guion | Python |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 01-csv-report | 3 | 1 | 1 | 0 | 0 | 0 | 1 | 6 | 5 |
| 02-jsonl-group | 2 | 1 | 1 | 0 | 2 | 0 | 1 | 7 | 5 |
| 03-xlsx-summary | 2 | 1 | 1 | 0 | 0 | 2 | 1 | 7 | 6 |
| 04-api-sqlite | 4 | 1 | 1 | 0 | 0 | 1 | 1 | 8 | 5 |
| 05-toml-cli | 3 | 1 | 1 | 0 | 0 | 2 | 1 | 8 | 5 |
| 06-web-service | 3 | 2 | 1 | 1 | 0 | 0 | 1 | 8 | 5 |
| 07-pdf-text | 2 | 2 | 1 | 0 | 1 | 0 | 1 | 7 | 4 |
| 08-log-buckets | 3 | 1 | 1 | 2 | 0 | 0 | 1 | 8 | 4 |
| 09-join-parquet | 3 | 5 | 1 | 2 | 0 | 0 | 1 | 12 | 4 |
| 10-zip-to-targz | 3 | 2 | 1 | 1 | 0 | 0 | 1 | 8 | 5 |
| 11-ledger-money | 3 | 2 | 1 | 0 | 1 | 0 | 1 | 8 | 5 |
| 12-jwt | 3 | 1 | 1 | 2 | 1 | 1 | 1 | 10 | 5 |
| **Guion** | **34** | **20** | **12** | **8** | **5** | **6** | **12** | **97** | |
| **Python** | **24** | **0** | **12** | **0** | **9** | **1** | **12** | | **58** |

Against the earlier triage (142 turns): lookups fell from 35 to 20 and fix turns from 40 to 8.

## 2. Errors

The tally in `summary.md` counts printed lines (`check`, `test` and `run` in one call repeat them).
There were seven incidents. None needs a syntax change.

| error (tally) | run | line the agent had written | what it meant | remedy | class |
|---|---|---|---|---|---|
| `E_TYPE_ARGUMENT` (3) | 09 | `let rows = len(amount.ints)` | the row count of an `Array[i64]` column | The message, `len expects a List, Map, Bytes, or Text`, names no way forward. Say "for an `Array`, use `array_shape` or `array_to_list`". The core reference never mentions `Array`. | (d) |
| `E_CALL_ARITY` (2) | 10 | `return Err(StdError("invalid_utf8", f"{entry.name} is not valid UTF-8"))` | make an error from a code and a message | `std_error(code, message)` **already exists** in `std:types`, which this program imported. The message (``record `StdError` expects 5 fields, got 2``) should name it. The agent filled the three other fields by hand. | (d) |
| `E_TYPE_UNKNOWN` (2) | 06 | `fn handle(conn: TcpConn, items: Map[Text, Json]) -> Unit:` | name the type that `http_server_accept` returns | The message already gives the exact fix (``add `import "std:net"` ``). `guion doc std:http_server` should say so, or the core reference should show a server that imports both. | (e) |
| `R_OPTION_UNWRAP` (2) | 09 | `return unwrap(list_index_of(header, name))` | find the `customer_id` column; the agent's own probe file began with a byte-order mark | The agent's `unwrap`, found by its own test. It handled the mark in one turn (building it with `bytes_from_ints([239, 187, 191])`, not knowing or not using `"\u{feff}"`). Python's `csv` with `utf-8` keeps the mark too. | (f) |
| `E_STRING_ESCAPE` (1) | 12 | `"\ufeff{}"` in a probe's list of JSON texts (column 226) | a byte-order mark before `{}` | The message gives both correct spellings. | (f) |
| `R_ASSERTION` (1) | 08 | `# groups[0] is the whole match.` then `let date = group_text(found, 1)` | Python's `match.group(1)` | `RegexMatch.groups` holds capture groups only. The source says so in a comment above the record (`regex.gu`: "the numbered groups (group 1 first)"), but `guion doc RegexMatch` and `guion doc std:regex` print the fields **without the comment**. The agent needed a probe to learn it. Print record comments. | (e) |
| `R_JSON_TYPE` (1) | 12 | `if json_has(v, "a"):` | "does this parsed value have key `a`", in a probe where some values were text | `json_has` is documented as "Whether an object has the key", and the message says `json_has requires an object`. The agent's probe. | (f) |

Totals by incident: (a) 0, (b) 0, (c) 0, (d) 2, (e) 2, (f) 3.

**The one judgement call.** `len` over an `Array` could instead be made to work, which widens an
existing built-in's accepted types: class (b), but additive (no program that compiles today changes).
It is not classed (b) here because the diagnostic and two reference lines recover the turns. It is
still the second round in which 09 tripped on treating a Parquet column as a list (round one:
`E_TYPE_INDEX` on `codes[i]`).

## 3. Lookups

Twenty lookup turns, plus one lookup inside a fix turn (08). "First try" means the first command
returned what was needed.

| run, call | looking for | commands | first try | what would have made it unnecessary |
|---|---|---|---|---|
| 01 [4] | row reading and sorting signatures (in a call that also ran `guion new`) | `guion doc csv_next_row`, `sort_by` | yes | nothing: `sort_by` is already in the core reference, and `csv_next_row` is in its CSV example |
| 02 [3] | JSON accessors, byte splitting, sorting | `std:json`, `json_try_get_int`, `json_try_get_text`, `std:bytes`, `sort` | yes | all but `std:bytes` is in the core reference; `bytes_split` there would cover it |
| 03 [3] | the workbook types | `std:workbook` | yes | nothing (not core material) |
| 04 [5] | SQLite, `?` values, HTTP, JSON | `std:sqlite`, `std:types`, `http_get`, `std:json`, `std:url` | yes | `std:json` and `std:url` were not used |
| 05 [4] | TOML paths, argument parsing | `std:toml`, `std:cli` | yes | nothing for TOML; `std:cli` was not used |
| 06 [4] | server, response, JSON | `std:http_server`, `std:http_response`, `std:json`, `std:cli` | yes | an HTTP server example in the core; `std:http_response` and `std:cli` were not used |
| 06 [5] | two signatures (after scaffolding) | `http_server_accept`, `json_int_list_safe` | yes | already printed by the module listings one call earlier |
| 07 [3] | PDF text | `std:pdf` | yes | nothing |
| 07 [4] | collapse white space | `std:unicode`, `pdf_page_texts`, `pdf_limits_default`, `--search whitespace`, `text_trim` | yes | `text_collapse_whitespace` in the core's `std:text` list |
| 08 [4] | regex, bytes, dates | `std:regex`, `std:bytes`, `std:time` | yes | `bytes_split` in the core; regex and time are fair lookups |
| 08 [6] (fix) | what `groups` holds | `guion doc RegexMatch`, then a probe | **no**: signature only | the record's comment in the output |
| 09 [4] | Parquet, CSV, JSON lines, JSON | `std:parquet`, `std:csv`, `std:jsonl`, `std:json`, `json_try_get_int` | yes | `std:jsonl` and `std:json` were not used |
| 09 [6] | length of an array | `--search array_ \| head -40` | **no** (cut off by `head`) | the diagnostic or the core naming `array_to_list` |
| 09 [7] | same | `--search array_ \| grep -Ei 'array_(len\|size\|get\|to_list\|...)'` | **no** | same |
| 09 [8] | same | `--search array \| grep` by signature | **no** | same |
| 09 [9] | same | `--search Array`, `parquet_read_columns`, `--search to_list` | found on the fourth turn | same |
| 10 [4] | zip, tar, gzip, upper case, UTF-8 | `std:zip`, `std:tar`, `std:compress`, `text_upper`, `std:unicode`, `std:encoding` | yes | zip and tar are fair; `std:compress`, `std:unicode`, `std:encoding` were not used |
| 10 [6] | how to build a `StdError` | `guion doc StdError` | **no**: showed the record, not `std_error` | `std_error` in the core |
| 11 [4] | decimals, CSV | `std:decimal`, `std:csv` | yes | nothing |
| 11 [5] | five signatures | `decimal_parse`, `_mul`, `_add`, `_round`, `_to_text_places` | yes | already printed by `std:decimal` one call earlier |
| 12 [4] | JWT, JSON, base64url, HMAC | `std:jwt`, `std:json`, `std:encoding`, `std:crypto` | yes | `std:jwt` and `std:json` were not used |

Lookup turns per task: 01: 1, 02: 1, 03: 1, 04: 1, 05: 1, 06: 2, 07: 2, 08: 1, 09: 5, 10: 2, 11: 2,
12: 1. Docs were also read inside `brief` and `write` calls (01 [3] `std:csv`, 07 [5] the two
collapse functions). No agent searched the reference file with `grep`.

Most looked up: `std:json` 5 times (6.9 KB each, 34 KB), `std:csv` 3; `json_try_get_int`,
`std:bytes`, `std:cli`, `std:unicode`, `std:encoding` and `--search array_` twice each. Of the five
`std:json` reads, four were in programs that never import `std:json`: the built-ins already in the
core reference were enough.

An observation with no turns lost: 11 read `std:decimal` and then wrote its own `Int`-based decimal,
reporting that long values must not be cut off (`std:decimal` rounds past 34 digits). It cost output
tokens only.

## 4. Where the tokens go

| run | input | output | cache read | cache creation | Guion total | Python total |
|---|---:|---:|---:|---:|---:|---:|
| all 12 | 176 | 47,163 | 1,724,721 | 282,595 | 2,054,655 | 489,973 |
| share, Guion | 0.0% | 2.3% | 83.9% | 13.8% | | |
| share, Python | 0.0% | 4.9% | 85.3% | 9.7% | | |

Per run, Guion (input, output, cache read, cache creation are in each `*-guion.json`): totals range
from 93k (01) to 321k (09).

**Re-reading against new content.** Guion made 88 model requests and Python 49. The first request of
every run, in both languages, is 7,860 tokens of harness. New content added over the Guion runs is
about 280k tokens (14%); re-reading context already seen is 1.72M (84%). Of all Guion input, the
fixed harness prefix is 692k (34%) and what the agents pulled in, carried forward, is the other 66%.

**Bytes of tool results pulled into context**

| task | core reference | `doc --list` | other `guion doc` | all tool results, Guion | all tool results, Python |
|---|---:|---:|---:|---:|---:|
| 01 | 23,660 | 6,807 | 2,212 | 36,724 | 2,457 |
| 02 | 22,039 | 6,807 | 10,047 | 42,582 | 3,049 |
| 03 | 22,039 | 6,807 | 5,971 | 41,606 | 5,918 |
| 04 | 25,866 | 6,807 | 11,654 | 49,526 | 4,319 |
| 05 | 23,660 | 6,807 | 5,909 | 41,762 | 4,435 |
| 06 | 23,660 | 6,807 | 14,458 | 50,429 | 3,731 |
| 07 | 22,039 | 6,807 | 10,522 | 42,942 | 3,874 |
| 08 | 23,660 | 6,807 | 10,190 | 46,226 | 3,496 |
| 09 | 22,039 | 6,807 | 21,807 | 56,901 | 3,910 |
| 10 | 23,660 | 6,807 | 15,960 | 51,536 | 2,745 |
| 11 | 23,660 | 6,807 | 4,583 | 38,512 | 2,613 |
| 12 | 23,660 | 6,807 | 16,416 | 53,111 | 3,709 |
| **all** | **279,642** | **81,684** | **129,729** | **551,857** | **44,256** |

The reference is 22,039 bytes from `cat` and 23,660 from `Read` (line numbers); 04 got it twice.
`guion doc` sizes are the size of each command's output (re-run with the format 119 binary), except
where the agent piped it, where the returned size is used. Reference and `guion doc` are 89% of
everything Guion's agents read, and Guion read 12.5 times Python's bytes.

At about 0.42 tokens a byte (measured from 09's second request): the core reference is about 9.9k
tokens and was carried through about 64 requests, **about 630k tokens, 31% of the Guion total**.
`--list` is about 2.9k, **about 185k (9%)**. Other `guion doc` output is about 54k tokens once and
roughly 200k with re-reads. These are estimates; the sizes and request counts are measured.

**What would cut tokens most**, in order:

1. Fewer requests. Each later request carries 23k to 37k tokens; the 17 turns in section 5 are
   about 500k.
2. A shorter core reference: every 1,000 tokens cut saves about 64k over these twelve runs.
3. Not reading the module list twice. The core's module table (5.4 KB) repeats `guion doc --list`
   (6.8 KB), yet the reference's first lines and `HOW-TO-RUN.md` both send the agent to `--list`.
4. Shorter module listings for large modules (`std:json`, `std:compress`, `std:unicode`,
   `std:parquet` are 5 to 7 KB each), or enough in the core that they are not opened.

## 5. Changes, ranked

Turns do not overlap between rows.

| # | change | turns saved | about tokens | class |
|---|---|---:|---:|---|
| 1 | Make a project in the current folder (`guion new .` or `guion init`), named after it. Agents scaffolded into a temporary folder, then renamed `tmp`, `p`, `svc`, `tmpproj` (03 [5][6], 04 [6], 05 [6][7], 12 [9]). Showing the four lines of `guion.toml` in the core reference (class (e)) would do the same. | 6 | 180k | (c) |
| 2 | A core paragraph on `Array` (that columns are arrays; `array_to_list`, `array_shape`), and the same in the `len` diagnostic. The paragraph saves 09 [6] to [10]; the diagnostic alone saves 4. | 5 | 170k | (e), with (d) |
| 3 | Stop telling the agent to run `guion doc --list`: the core already has the table. In 04 the reference, the list and the samples in one command passed the tool's 30 KB output limit, costing two turns ([3][4]). | 2 | 205k | (e) |
| 4 | `guion doc` prints a record's comment, so `RegexMatch.groups` says "group 1 first" (08 [6][7]). | 2 | 60k | (e) |
| 5 | Name `std_error(code, message)` in the core reference and in the arity diagnostic for `StdError` (10 [6]; [7] also ran the samples, so it stays). | 1 | 30k | (e), with (d) |
| 6 | Say in `std:http_server`'s docs, or show in a core example, that `TcpConn` needs `import "std:net"` (06 [7]). | 1 | 30k | (e) |
| 7 | Shorten the core reference. No turns; the largest single token cost. | 0 | 64k per 1,000 tokens cut | (e) |

Rows 1 to 6 are 17 turns, taking Guion from 97 to about 80 against Python's 58. The remaining 22
are 15 lookups (Python's agents made none), 8 more `brief` turns (mostly reading the core reference)
and 4 fix turns, less 5 for Python's extra test and tidying turns. The three (f) errors have nothing
to change.

## 6. Syntax and signatures

**None.** Round three showed no need to change the language's syntax or the signature of an existing
function. The seven errors are two diagnostics, two documentation gaps and three slips by the agent;
the largest turn cost outside errors is scaffolding, which a new command or a reference example
covers. The only candidate is letting `len` accept an `Array`: it would be additive, changes no
program that compiles today, and can be decided before or after a freeze. The evidence is one run per
task, over these twelve tasks only.
