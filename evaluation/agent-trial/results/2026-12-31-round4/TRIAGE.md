# Triage of round four

Read from the `*.agent.jsonl` transcripts. One run per task, so each count is what happened once,
not a rate. A turn is one tool call, plus the closing report; this adds up to the 80 turns in
`summary.md`. Guion passed 12 of 12 in 80 turns, 1,497,747 tokens and $1.56; Python passed 12 of 12
in 52 turns, 475,151 tokens and $0.46. Round three was 97 turns and 2,054,655 tokens for Guion.

## 1. Turns by kind

Same kinds as round three. `brief` is reading the task, the samples and the core reference (a
`guion doc std:X` or `--search` sharing such a call stays here). `lookup` is a call whose purpose was
finding an API. `fix` answers a failed check or run. `test` is a probe or an extra test run. `other`
is tidying.

| task | brief | lookup | write | fix | test | other | report | Guion | Python | round 3 Guion |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 01-csv-report | 3 | 1 | 1 | 1 | 1 | 1 | 1 | 9 | 4 | 6 |
| 02-jsonl-group | 2 | 1 | 1 | 0 | 0 | 1 | 1 | 6 | 4 | 7 |
| 03-xlsx-summary | 2 | 1 | 1 | 0 | 0 | 0 | 1 | 5 | 4 | 7 |
| 04-api-sqlite | 3 | 1 | 1 | 0 | 1 | 0 | 1 | 7 | 5 | 8 |
| 05-toml-cli | 3 | 1 | 1 | 0 | 0 | 0 | 1 | 6 | 4 | 8 |
| 06-web-service | 2 | 2 | 1 | 1 | 0 | 0 | 1 | 7 | 5 | 8 |
| 07-pdf-text | 3 | 1 | 1 | 1 | 0 | 0 | 1 | 7 | 4 | 7 |
| 08-log-buckets | 2 | 1 | 1 | 0 | 0 | 0 | 1 | 5 | 4 | 8 |
| 09-join-parquet | 3 | 1 | 1 | 0 | 1 | 1 | 1 | 8 | 4 | 12 |
| 10-zip-to-targz | 3 | 1 | 1 | 0 | 0 | 0 | 1 | 6 | 5 | 8 |
| 11-ledger-money | 2 | 2 | 1 | 0 | 1 | 0 | 1 | 7 | 5 | 8 |
| 12-jwt | 2 | 1 | 1 | 1 | 1 | 0 | 1 | 7 | 4 | 10 |
| **Guion** | **30** | **14** | **12** | **4** | **5** | **3** | **12** | **80** | | |
| **Python** | **24** | **0** | **12** | **0** | **4** | **0** | **12** | | **52** | |
| **round 3 Guion** | **34** | **20** | **12** | **8** | **5** | **6** | **12** | | | **97** |

Guion is down 17 turns: brief 4, lookup 6, fix 4, other 3. Task 01 went up, 6 to 9.

## 2. Errors

`summary.md` counts printed lines. There were **three** error incidents, plus one failure with no
error code that the tally misses.

| error (tally) | run | line the agent had written | what it meant | remedy | class |
|---|---|---|---|---|---|
| `E_TYPE_LIST_EMPTY` (2: `check` and `test` each printed it) | 07 [5][6] | `assert(words_of(" \n ") == [])` (line 55, column 32) | "splitting blank text gives no words" | See below. The message, `an empty list needs an explicit List[T] type`, cannot be followed at this spot: there is nothing to annotate. Add a help line: use `len(x) == 0`. | (d) |
| `E_STRING_ESCAPE` (1) | 12 [4][5] | `"\ufeff{}"` in a probe's list of JSON texts | a byte-order mark before `{}` | The message gives both correct spellings. Round three's run 12 made the same slip. | (f) |
| `R_JSON_TYPE` (1) | 06 [5][6] | `let count = json_len(numbers)` (under the agent's comment "json_len also counts object members and text, but indexing fails on them") | "how many numbers", on a body that may be `{"numbers":5}` | `guion doc json_len` says only "The number of elements or members." Say that it stops the program on a value that is neither array nor object, and point to `json_int_list_safe`. That function does exactly what was wanted, was printed to this agent one call earlier (06 [3]) and was not used. | (e) |
| none: wrong output (0) | 01 [5][6][7] | `# print adds the final newline; csv_encode ends rows itself.` then `print(text_slice(lines, 0, len(lines) - 1))` | drop the trailing newline that `csv_encode` was assumed to add | `csv_encode` joins rows with `\n` and adds no final newline, so the slice cut a digit (`North,4,30488` for `304889`). Its doc is only "Rows of fields as CSV text." Say both facts. | (e) |

Totals by incident: (a) 0, (b) 0, (c) 0, (d) 1, (e) 2, (f) 1.

Not errors: the `E_BASE64_INVALID`, `R_JSON_PARSE` and `E_DECIMAL_PARSE` lines in 12 [5] and 11 [5]
are values the probes asked for. The non-zero exit in 09 [6] is Python's `pyarrow` missing from the
checker script.

### E_TYPE_LIST_EMPTY

**It is not a case of inference from later use.** The type was known from the other side of the
`==`: `words_of` returns `List[Text]`. In `crates/compiler/src/lib.rs` (the `Expr::Binary` arm) the
two operands are compiled as `self.expr(a)` then `self.expr(b)`, so the right side gets no expected
type. Everywhere else in these programs a bare `[]` with a known destination worked
(`set current = []` in the same file, `Service("b", 2, false, [], 7)` in 05).

*For a diagnostic or reference fix only:* no typing rule moves; `len(x) == 0` is one edit; the agent
recovered in one turn. *Against:* the reference already says an empty list needs a type written
(twice, both in context) and the agent still wrote this, because it is not a local being declared. A
better message saves **no** turn: the check has already failed when it is read.

*For passing the left type to the right operand of `==` and `!=`:* it is the rule that already
applies to arguments, returns and `set`; the reference says the type can come from a "typed
operation"; it saves the turn. *Against:* it is a change to what the checker accepts.

**Verdict.** Filed as (d), and I would also make the checker change. It is **not (a)**: no grammar
changes, `[]` means what it did, and no program that compiles today changes. It is not (b) or (c).
The six classes have no exact slot for it, so if "frozen" is meant to cover what the checker accepts,
it has to be done before the freeze or recorded as a later additive relaxation.

**Inference from later use** (`var xs = []`, typed by a later `list_push`) is different. **I would
count that as (a)** for the freeze: it changes the rule that a local takes its type from its value.
Nothing in this round asks for it: no agent declared an untyped empty local.

## 3. The five additions

| addition | used or avoided in round four |
|---|---|
| `guion new .` | Run by 3 of 12 agents (02 [4], 07 [5], 10 [5]). The other 9 wrote `guion.toml` by hand inside the write call. No rename of a scaffold in any run (round three spent 6 turns on scaffolding and renaming). Four scratch `guion new DIR` projects remain (01 [6], 06 [4], 11 [5], 12 [4]). |
| `guion.toml` in the core | 9 hand-written manifests, all with the core's three keys, none failed. But 06 [4] still ran `guion new` in `/tmp` to read one. |
| Arrays section | 09 wrote `array_size` and `array_get_at` correctly first time: 0 errors, 0 lookups (round three: 5 turns). `len` on an Array: 0 recurrences. |
| `std_error` in the core | Called correctly in 03, 04 and 10 (7 call sites). `StdError` arity errors: 0 (round three: 2). |
| Help lines on `len(Array)` and `StdError` | Never printed: neither error recurred. Untested by this round. |
| Record comments in `guion doc` | 08 [3] printed "group 1 first" and `groups[0]` is group 1; 08 used `found.groups` correctly with no probe (round three: 2 turns). 09 [4] printed `ParquetColumn`'s comment. |
| `--search` over `--list` | `guion doc --list` calls: **0** (13 in round three). `--search`: 9 commands in 4 runs (03, 07, 09, 10), all found something. |

One thing undercuts the first addition: the trial's `HOW-TO-RUN.md` (written by `run_trial.py`,
line 73) still says `guion new DIR  # creates a project; DIR must not exist yet`, and every agent
reads it first.

## 4. Lookups

Fourteen lookup turns. Every one found what it asked for on the first command.

| run, call | looking for | commands | what would have made it unnecessary |
|---|---|---|---|
| 01 [4] | rows, sorting, number parsing | `sort_by`, `csv_encode`, `csv_next_row`, `text_parse_int` | nothing to add: `sort_by` and `text_parse_int` are in the core, `csv_next_row` was printed one call earlier. A fuller `csv_encode` line would have prevented the fix that followed. |
| 02 [3] | JSON accessors, byte splitting | `json_try_get_int`, `json_try_get_text`, `json_parse`, `std:bytes`, `text_from_bytes`, `std:json \| head` | `bytes_split` in the core; all the rest is there already |
| 03 [3] | workbook types (and the sample's XML) | `std:workbook` | nothing (not core material) |
| 04 [4] | follow-up signatures | `std:types`, `http_get`, `http_request_bytes`, `SqlRow`, `sqlite_open` | part is in the core (`std_error`) or was printed by [3]; the rest is fair |
| 05 [4] | TOML, arguments | `std:toml`, `std:cli` | nothing for TOML; `std:cli` unused |
| 06 [3] | server, response, JSON | `std:http_server`, `std:http_response`, `std:json` | an HTTP server example in the core |
| 06 [4] | where `TcpConn` comes from; the manifest | `std:net`, `guion new` in `/tmp` | the same example, with `import "std:net"` |
| 07 [4] | PDF text | `std:pdf` | nothing |
| 08 [3] | regex, byte lines | `std:regex`, `std:bytes` | regex is fair |
| 09 [4] | Parquet, CSV, JSON lines | `std:parquet`, `std:csv`, `ParquetColumn`, `std:jsonl`, `--search json_as_int` | nothing for Parquet; the core has a CSV example |
| 10 [4] | zip and tar record fields, upper case | 9 names | `--search` printing record fields: it had just printed the signatures but only the bare name of each record |
| 11 [3] | decimals, CSV | `std:decimal`, `std:csv` | nothing |
| 11 [4] | five decimal signatures | `decimal_parse`, `_mul`, `_add`, `_round`, `_to_text_places` | already printed by [3] |
| 12 [3] | JWT, JSON, base64url, HMAC | loop over `std:jwt`, `json`, `encoding`, `crypto`; `json_parse`, `json_stringify` | nothing for `encoding` and `crypto`; `jwt` and `json` unused |

`std:json` (6.9 KB) was read in 02, 04, 06, 09 and 12, and **none of the twelve programs imports
`std:json`**.

As in round three, 11 did not use `std:decimal` because it rounds at 34 digits; it cost a lookup and
a probe (11 [4][5]).

## 5. The gap to Python

### Turns: 28 extra

| cause | turns | where |
|---|---:|---|
| Lookups (Python: none) | 14 | section 4 |
| The core reference read as a call of its own, not together with the samples | 6 | 01, 04, 05, 09, 10 (`Read`), 07 (`cat` alone) |
| Fixes (Python: none) | 4 | 01 `csv_encode`, 06 `json_len`, 07 empty list, 12 escape |
| Tidying (Python: none) | 3 | 01 [8] unused `import "std:types"`, 02 [5] removing a copied input, 09 [6] rewriting a passing but awkward error path |
| One more probe or test than Python (5 against 4) | 1 | |
| Write and report | 0 | 12 and 12 each |

09 [6] rewrote `let _ = text_parse_int(f"missing CSV column {name}")?`, written to force a
`FileError`: there is no way to make one, or a `JsonError`, and `?` does not convert to `StdError`.
06 [6] forces a `JsonError` the same way, with `json_try_int(json_null())`.

### Tokens: 1,022,596 extra

| run | input | output | cache read | cache creation | Guion total | Python total |
|---|---:|---:|---:|---:|---:|---:|
| round 4, all 12 | 148 | 44,534 | 1,205,038 | 248,027 | 1,497,747 | 475,151 |
| round 3, all 12 | 176 | 47,163 | 1,724,721 | 282,595 | 2,054,655 | 489,973 |

Guion made 74 model requests, Python 48 (round three: 88 and 49). Tool results pulled in: 467,246
bytes for Guion, 42,926 for Python. 285,284 of Guion's bytes are the core reference (23,062 bytes by
`cat` in 7 runs, 24,770 by `Read` in 5).

The core reference is about **9.7k tokens** (the context grew by 10.0k in 02 and 06 when it came in
with the samples). Every run read it in its second call, so it was carried through `requests - 2`
requests, **50** in all: **about 485k tokens, 32% of the Guion total and 47% of the gap**. It grew
from 22,039 to 23,062 bytes since round three, but is carried through fewer requests (64 then).

The remaining **about 537k**, at 13.7k a request for Guion without the reference against Python's
9.9k:

| part | tokens |
|---|---:|
| 26 more requests, at 13.7k | about 356k |
| larger context (module listings, longer programs) over the 48 requests both make | about 182k |

Output tokens are 21k of the gap (44.5k against 23.4k). Estimates, except the totals, byte sizes and
request counts.

## 6. Changes, ranked

Turns do not overlap between rows.

| # | change | turns saved | about tokens | class |
|---|---|---:|---:|---|
| 1 | `csv_encode` doc and core: rows joined by `\n`, no final newline (01 [6][7]) | 2 | 50k | (e) |
| 2 | A small HTTP server in the core, with `import "std:net"` for `TcpConn` (06 [3][4]); round three's item 6, not yet done | 2 | 50k | (e) |
| 3 | Pass the left operand's type to `[]` or `{}` on the right of `==` and `!=`; a help line for the cases left (07 [6]) | 1 | 25k | checker rule, filed (d) |
| 4 | `json_len` doc: stops on a non-array, non-object; name `json_int_list_safe` in the core (06 [6]) | 1 | 25k | (e) |
| 5 | `guion doc --search` prints a record's fields (10 [4]) | 1 | 25k | (e) |
| 6 | `bytes_split` in the core (02 [3]) | 1 | 20k | (e) |
| 7 | A way to make a `FileError` and a `JsonError` of one's own (09 [6]); the weakest turn estimate | 1 | 25k | (c) |
| 8 | Shorten the core reference | 0 | 50k per 1,000 tokens cut | (e) |
| 9 | Say in the core that the built-ins listed there need no `guion doc std:json` | 0 | 45k | (e) |
| 10 | Correct `HOW-TO-RUN.md`: `guion new .` works in a folder with files | 0 | 0 | (e) |

Rows 1 to 7 are 9 turns: about 71 against 52. Separately, a change to the trial and not to Guion:
telling the agent to `cat` the reference together with the samples would remove up to 6 turns, at the
risk of the 30 KB output limit that round three hit.

The fix turn for `\ufeff` (12) and the unused import (01) need nothing.

## 7. Syntax and signatures

**None.** Round four showed no need to change the language's syntax or the signature of an existing
function. The nearest cases, and why each is not one:

- `== []` (07): a checker rule, not grammar; additive (section 2). It is the one thing here to decide
  before a freeze if the freeze covers typing rules.
- `json_len` stopping on a scalar (06): a `Result` return would be (b), but `json_int_list_safe`
  already exists.
- `csv_encode` without a final newline (01): changing it would alter what existing programs print;
  document it.
- `\ufeff` (12, and round three): accepting it would be (a). The diagnostic already gives the right
  spelling; not recommended.

The evidence is one run per task, over these twelve tasks only.
