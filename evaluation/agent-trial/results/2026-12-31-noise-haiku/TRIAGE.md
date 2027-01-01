# Triage of the Haiku noise round

Read from the `*.agent.jsonl` transcripts. One run per task, so each count is what happened once,
not a rate. Guion passed 12 of 12; Python passed 12 of 12. A turn is one tool call, plus each closing
report, as in rounds three and four.

`summary.md` gives Guion 157 turns and 3,667,272 tokens. **Both are too low**, because task 11 is
undercounted (section 1). Its figures should be 172 turns and 4,025,825 tokens. Python is 88 turns.

## 1. Task 11 and its 2 turns

Run 11 was a normal run of 17 turns that the harness read as 2.

1. Call [5] included `find / -path '*std*' -name 'decimal*.gu'`. It passed the 120 s tool limit and
   was moved to the background.
2. The agent did the task anyway: it wrote the program, checked, ran and tested it (calls [6] to
   [14]) and reported. That result event says 15 turns, 358,553 tokens, 156 s.
3. The background command then finished. That woke the agent for a second segment: it read the output
   file (call [15]) and reported again. That result event says 2 turns, 62,545 tokens, 4 s.
4. `metrics()` in `run_trial.py` takes the **last** result event, so the record holds only the second
   segment.

The cost in the record (USD 0.0127) is the running total and is right. Turns, tokens and duration are
not. The two segments' tokens add up to the record's `modelUsage` figures (421,098). No other run in
any results folder has two result events. The fix belongs to the trial, not to Guion: add up turns,
tokens and duration over all result events.

## 2. Turns by kind

Kinds as in round four. Two choices were needed, because Haiku writes files with a tool of its own and
then checks in separate calls, which Sonnet did not: `write` holds only the calls that write the
program; every check or run that is not answering a failure is `test`. A standalone `guion new .` is
`other`. `fix` also holds calls that answer the agent's own shell mistakes.

| task | brief | lookup | write | fix | test | other | report | Guion |
|---|---:|---:|---:|---:|---:|---:|---:|---:|
| 01-csv-report | 5 | 1 | 1 | 1 | 2 | 2 | 1 | 13 |
| 02-jsonl-group | 2 | 3 | 1 | 0 | 2 | 2 | 1 | 11 |
| 03-xlsx-summary | 3 | 1 | 1 | 0 | 3 | 1 | 1 | 10 |
| 04-api-sqlite | 2 | 2 | 1 | 2 | 3 | 1 | 1 | 12 |
| 05-toml-cli | 5 | 1 | 2 | 3 | 3 | 1 | 1 | 16 |
| 06-web-service | 2 | 2 | 1 | 7 | 3 | 2 | 1 | 18 |
| 07-pdf-text | 3 | 2 | 1 | 5 | 2 | 1 | 1 | 15 |
| 08-log-buckets | 3 | 1 | 1 | 0 | 1 | 3 | 1 | 10 |
| 09-join-parquet | 2 | 1 | 1 | 2 | 4 | 2 | 1 | 13 |
| 10-zip-to-targz | 4 | 3 | 1 | 7 | 1 | 2 | 1 | 19 |
| 11-ledger-money | 2 | 4 | 1 | 3 | 3 | 2 | 2 | 17 |
| 12-jwt | 3 | 2 | 1 | 7 | 3 | 1 | 1 | 18 |
| **Haiku** | **36** | **23** | **13** | **37** | **30** | **20** | **13** | **172** |
| **Sonnet, round four** | **30** | **14** | **12** | **4** | **5** | **3** | **12** | **80** |
| difference | 6 | 9 | 1 | 33 | 25 | 17 | 1 | 92 |

- Of the 37 fix turns, **29 answer a Guion error** and 8 answer the agent's shell mistakes (`cp`
  argument order, zsh word splitting, `cat -A`, `timeout` and `mapfile` not on macOS, a `sed`
  script).
- Of the 30 test turns, 12 are the first check after writing, which Sonnet put in the same call as the
  write. Much of `test` and `other` is how this model splits work, not something Guion asked for.
- The Python lane was not broken down by kind here.

## 3. Errors

`summary.md` counts printed lines. The 26 lines are **16 incidents**. "Turns" is the calls after the
failing one until the check got past it, each call counted for one incident only.

Classes, as in rounds three and four: (a) syntax, (b) signature or accepted types of something that
exists, (c) a new function or command, (d) diagnostic, (e) documentation, (f) nothing to change.

| # | task [call] | error (lines) | the agent wrote | what it expected | what Guion said; did it lead to the fix | turns | class |
|---|---|---|---|---|---|---:|---|
| 1 | 04 [7] | `E_SYNTAX` (2) | `let minimum = match text_parse_int(arguments[2]):` | `match` gives a value | `expected end of line`. Does not name the cause; the agent knew it at once | 2 | (e) |
| 2 | 06 [8] | `E_SYNTAX` (1) | `let port = match text_parse_int(arguments[1]):` | same | same; one call to look at the line first | 3 | (e) |
| 3 | 07 [10] | `E_SYNTAX` (3) | `let data = match read_bytes(arguments[0]):` (and `let texts = match`) | same | same | 2 | (e) |
| 4 | 10 [15] | `E_SYNTAX` (2) | `let archive = match read_bytes(input):` | same, as the fix for row 12 | same | 2 | (e) |
| 5 | 11 [10] | `E_SYNTAX` (1) | `let reader = match csv_open_reader(path):` (and `let next = match`) | same | same | 2 | (e) |
| 6 | 09 [6] | `E_SYNTAX` (1) | `record Customer(name: Text, country: Text)` | a one-line record, like an enum variant's fields | `expected `:``. The agent fixed it first time | 2 | (d) |
| 7 | 05 [10] | `E_NAME_UNKNOWN` (1) | `text_join(service.tags, ",")` with no `import "std:text"` | a built-in | names the import to add; yes | 2 | (e) |
| 8 | 06 [13] | `E_NAME_UNKNOWN` (2) | `text_starts_with(json_stringify(value), "[")`, no import | a built-in | same; yes | 2 | (e) |
| 9 | 10 [10] | `E_NAME_UNKNOWN` (1) | `unicode_upper(content)`, no `import "std:unicode"` | a built-in; it had just read `guion doc std:unicode` | same; yes | 2 | (e) |
| 10 | 12 [7] | `E_NAME_UNKNOWN` (4) | `match json_keys(value):`, no `import "std:json"` | a built-in like the other `json_` names; it had just read `guion doc json_keys` | same; yes | 1 | (e) |
| 11 | 12 [9] | `E_NAME_UNKNOWN` (1) | `text_split(token, ".")`, no `import "std:text"` | a built-in | same; yes. Only seen after row 10 was fixed | 2 | (e) |
| 12 | 10 [12] | `E_RESULT_TRY_ERROR` (1) | `let archive = read_bytes(input)?` in a `Result[Int, StdError]` function | `?` converts `FileError` | `the error type must match ...`. Names neither type and no way out. **The fix led to row 4** | 3 | (d) |
| 13 | 06 [11] | `E_TYPE_UNKNOWN` (1) | `fn handle(conn: TcpConn, ...)` | `std:http_server` brings `TcpConn` | names `import "std:net"`; yes | 2 | (e) |
| 14 | 07 [8] | `E_STRING_ESCAPE` (3) | `ch == "\f" or ch == "\v"` | Python's escapes | lists the escapes, with `\u{...}`; yes | 2 | (f) |
| 15 | 06 [5] | `R_JSON_TYPE` (1) | `for i in range(0, json_len(a))` in a probe, `a` being text | to learn what a non-array does | `json_len requires an array or object`. It was the answer sought | 0 | (e) |
| 16 | 07 [13] | `R_OUTPUT_CLOSED` (1) | `guion run ... blank.pdf \| cat -A` | GNU `cat` | correct: the pipe closed because macOS `cat` has no `-A` | 0 | (f) |

Totals by incident: (a) 0, (b) 0, (c) 0, (d) 2, (e) 12, (f) 2. By printed line: (d) 2, (e) 20, (f) 4.
The turns add to 29.

## 4. What recurs

### Wrong forms

| wrong form | count | where | cheapest remedy |
|---|---:|---|---|
| `match` used as a value (`let x = match ...:`) | 5 programs, 9 lines | 04, 06, 07, 10, 11 | core example (below) |
| `record Name(field: Type, ...)` | 1 | 09 | `help:` showing the block form |
| `"\f"`, `"\v"` | 1 | 07 | none; the message is enough |
| `?` across error types | 1 | 10 | `help:` naming both types |
| `value if cond else other` in the `if x: "a" else: "b"` spelling | 1 | 05 [8] | none; the agent removed it itself before checking (1 turn, not in the errors). `E_PYTHON_CONDITIONAL` already covers it |

**`match` as a value** is the largest item. The core reference says "`match` is a statement, not an
expression", and all five agents had read it. The sentence is one bullet in the middle of the file,
and no example shows how to get a value out of a `match`. Six lines showing the wrong line and the two
right forms (`var x = 0` with `set` inside the arms; or `return` from each arm) under "Mistakes a
newcomer makes" is the cheapest try. A `help:` line on this `E_SYNTAX` is worth adding, but saves no
turn: the check has already failed when it is read, and all five agents understood without it.

### Unknown names

**No function name was invented in any error.** All nine `E_NAME_UNKNOWN` lines are real names used
without their import.

| name | times (incidents) | needs |
|---|---:|---|
| `text_join` | 1 | `std:text` |
| `text_starts_with` | 1 | `std:text` |
| `text_split` | 1 | `std:text` |
| `unicode_upper` | 1 | `std:unicode` |
| `json_keys` | 1 | `std:json` |

(`TcpConn`, the one unknown type, is the same kind of slip: `std:net`.)

The core says this rule, with `text_split` as its example, and lists these `std:text` names under
"These need their import". Haiku still missed it five times. Each diagnostic gave the exact fix, so a
better message saves nothing. What could save turns:

- `guion doc NAME` and `guion doc std:X` printing the `import` line to write (rows 9 and 10 had just
  read these). (d)
- `guion check` reporting every missing import at once, not the first only (12 rows 10 and 11; 06
  rows 13 and 8). (d)

Invented names did appear in `guion doc` lookups, where they cost no error:

| guessed | in | what exists |
|---|---|---|
| `json_kind` | 02, 06 | no kind test; only `json_is_null` |
| `json_is_object` | 02 | none |
| `json_is_int`, `json_as_int_safe`, `json_to_int` | 06 | `json_try_int` |
| `json_items`, `json_as_array` | 06 | `json_len` with `json_try_index`; `json_int_list_safe` for integers |
| `range` | 04 | works in `for`, but `guion doc range` finds nothing |

Run 06 spent a lookup [4] and a probe [5] on "is this an array of integers", then tested
`json_stringify(value)` for a leading `[`, which led to row 8. `json_int_list_safe` answers the
question and the core does not name it (round four's item 4, not yet done).

## 5. Changes, ranked

Turns are the most each could have saved in this round and do not overlap. A reference line is not
certain to work: the two largest rows are rules the reference already states.

| # | change | turns, at most | class |
|---|---|---:|---|
| 1 | Core: a wrong/right example for `match` used as a value (and a `help:` line on that `E_SYNTAX`) | 11 | (e), with (d) |
| 2 | Missing imports: `guion doc` prints the `import` line; `check` reports all missing imports together; core names `json_keys` as not built in | 9 | (d), with (e) |
| 3 | `E_RESULT_TRY_ERROR` help: name both error types and show a `match` *statement* that returns `Err(std_error(...))` | 3 | (d) |
| 4 | An HTTP server example in the core with `import "std:net"` (round four's item 2, not yet done) | 2 | (e) |
| 5 | `help:` on `expected `:`` after `record Name(`: show the indented form | 0 (the 2 turns go only if the reference prevents it) | (d) |
| 6 | Name `json_int_list_safe` in the core and say `json_len` stops on other values | 1 to 3 (06 [4][5], and row 8's cause) | (e) |
| 7 | `guion doc range` should find something | under 1 | (e) |
| 8 | Trial: sum all result events in `metrics()` | 0; corrects the figures | trial |

Rows 2 and 3 say "at most": of row 2's 9 turns, `guion doc` showing imports would plausibly reach only
rows 9 and 10 (3 turns), and reporting all imports together 2 to 4. The `\f` turns need nothing.

## 6. Syntax and signatures

**Nothing requires a change. One thing argues for one: `match` as an expression.**

- For: 5 of 12 programs wrote it, 11 turns, the largest single cause of fix turns, and it was written
  by agents that had read the sentence saying it does not work. It would be additive: every such line
  is an error today, so no program that compiles would change.
- Against: it is a syntax change (a), not a small one. All five agents fixed it in one edit and passed.
  Sonnet's rounds three and four had no such error. No example or diagnostic for it has been tried yet.
- Recommendation: do not change the syntax on this evidence. Try row 1 and measure again. If agents
  still write it with the example in front of them, that is the case for the change.

Nothing else argues for one. One-line records (1 incident) would also be additive syntax and one
sighting is not a case. `?` converting `FileError` to `StdError` would widen what the checker accepts
(b) on one incident; try the help line. `\f` and `\v` would be (a) and the message already gives the
spelling.

## 7. Not determined

- Whether any reference line would change what Haiku writes; this round cannot show it.
- How many of these errors recur run to run: one run per task, so no rate.
- Whether errors printed by commands other than `guion check|run|test|build|lint|fmt` were missed by
  the tally. The calls that answered failures were read; other long outputs were read only in part.
