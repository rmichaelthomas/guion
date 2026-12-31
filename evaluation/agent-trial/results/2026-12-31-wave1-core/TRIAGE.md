# Triage of the twelve Guion runs

Read from the `*.agent.jsonl` transcripts. One run per task, so each count is what happened once,
not a rate. A turn is one tool call, plus the closing report; this adds up to the 142 turns in
`summary.md`.

## The binary was older than the reference

The agents were given a note and a reference that describe `guion doc --list`, `guion doc NAME` and
`let _`. The binary they ran had none of them: all twelve runs got ``unknown option `--list` for
`guion doc` ``, and `guion doc NAME` answered `cannot read NAME: No such file or directory`. The
file the harness copies, `target/release/guion` in the main checkout, lacks the text of the changes
made in the two commits before the integration merge (`64d55153`, `153071e3`). That target
directory is shared between worktrees; while these fixes were being made, `target/debug/guion` there
was replaced by another worktree's build.

So 21 of the 142 turns come from faults that the integration branch had already fixed: 11 lookups,
5 on a server that looped on a refused timeout, 4 on `_`, 1 on `f()?`. `run_trial.py` now refuses a
binary that lacks a command its note names. That catches a binary this old, not every stale one:
build the trial's binary in a target directory of its own, or pass it with `--guion`.

## Turns by kind

| task | brief | lookup | write | failed check or run, and its fix | test or probe | other | report | Guion | Python |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 01-csv-report | 2 | 3 | 1 | 3 | 0 | 0 | 1 | 10 | 5 |
| 02-jsonl-group | 2 | 2 | 1 | 2 | 2 | 1 | 1 | 11 | 4 |
| 03-xlsx-summary | 2 | 5 | 1 | 5 | 3 | 0 | 1 | 17 | 5 |
| 04-api-sqlite | 2 | 3 | 1 | 7 | 0 | 1 | 1 | 15 | 5 |
| 05-toml-cli | 2 | 2 | 1 | 0 | 2 | 0 | 1 | 8 | 5 |
| 06-web-service | 2 | 2 | 1 | 6 | 2 | 0 | 1 | 14 | 5 |
| 07-pdf-text | 2 | 4 | 1 | 1 | 2 | 0 | 1 | 11 | 5 |
| 08-log-buckets | 2 | 2 | 1 | 4 | 0 | 0 | 1 | 10 | 5 |
| 09-join-parquet | 2 | 6 | 1 | 7 | 2 | 1 | 1 | 20 | 4 |
| 10-zip-to-targz | 2 | 2 | 1 | 0 | 1 | 1 | 1 | 8 | 4 |
| 11-ledger-money | 2 | 3 | 1 | 2 | 0 | 0 | 1 | 9 | 5 |
| 12-jwt | 2 | 1 | 1 | 3 | 1 | 0 | 1 | 9 | 5 |
| **all** | **24** | **35** | **12** | **40** | **15** | **4** | **12** | **142** | **57** |

The Python runs: 25 turns reading the brief and samples, 12 writing, 8 testing or tidying, 12
reports, and none looking anything up or fixing an error. Most write and test in one or two calls.

No agent re-read the reference in pieces, and none searched it. Each read it once.

## Causes of extra turns, by turns lost

| cause | turns | runs | remedy |
|---|---:|---|---|
| `.message` on a `FileError` or `JsonError` | 22 fixing | 01 02 03 04 06 07 08 09 11 12 | the field exists now |
| lookups that failed or had to be worked around: `guion doc NAME` answering nothing, then digging in `--json`, `--all`, `strings` | 11 lookups | 01 03 07 09 11 | a current binary; `--search`; enums in `guion doc` |
| a server that ignored `E_NET_ARGUMENT` for a 60 s accept timeout and looped | 5 | 06 | already fixed (timeouts up to an hour) |
| `return Ok(())`, then `Ok(unit)` | 4 | 03 04 09 | `()` is the value of `Unit` |
| `_` defined twice | 4 | 03 04 09 | already fixed for `let`, `var`, `for` and patterns; parameters now too |
| an enum variant's name guessed (`Number` for `NumberCell`) | 1 | 03 | enums listed; the error suggests the variant |
| a string literal inside an f-text hole | 1 | 08 | the message now says so |
| `f()?` as a statement | 1 | 04 | already fixed |
| indexing an `Array` | 1 | 09 | the message says how to read it |
| `\u00e9` in text meant as JSON | 1 | 12 | the message says to write `\\u` |

## Errors: what was written and what was meant

**`E_TYPE_FIELD`, 31 lines of output, 14 places.** Every one was `.message` on a built-in error
value. None was a method call or a field of an `Option`, `Result` or `Json`.

    Err(problem):                                  # from read_bytes, csv_open_reader, fs_remove: FileError
        return fail(problem.message)
    Err(e):                                        # from json_try_get_int, json_parse: JsonError
        return Err(f"item id: {e.message}")

The reference said "Errors from the standard library are records with `.code` and `.message`". That
is true of `StdError` and not of the two built-in types, which had accessor functions only. The
message, "field access requires a record value", named neither the type nor the field; in
08-log-buckets the agent rewrote a `for` loop and then added a type to a `let` before finding the line at fault.
`.code`, `.message`, `.line` and `.column` now work on both.

**`E_NAME_DUPLICATE`, 5.** `Err(_):` and `Ok(_):` after an earlier `_` (03, 09), and
`let _ = sqlite_execute(transaction, "CREATE ...", [])?` twice (04). Fixed on the integration branch
already. Two parameters named `_` were still refused and are accepted now.

**`E_SYNTAX`, 4, and `E_NAME_UNKNOWN` `unit`, 1.** `return Ok(())` in a function returning
`Result[Unit, StdError]` (03, 04, 09), then `return Ok(unit)` (04). There was no way to write the
value; each agent changed the result type to `Int`.

**`E_FSTRING_HOLE`, 2 lines, 1 turn.** `f"...{text_replace(start, " ", "0")}Z"`. The inner `"` ends
the f-text, so the message about an unclosed `{` was wrong about the cause. It printed twice because
the agent ran `check` and `run` in one call.

**`E_NAME_UNKNOWN` `Number`, 1.** `cell_new(1, 1, Number(4612.0))`; the variant is `NumberCell`, and
`guion doc` listed no enums.

**`E_STMT_EXPR`, 1.** `sqlite_execute(...)?` on its own line. Fixed already.

**`E_STRING_ESCAPE`, 1.** `"{\"z\":\"\\u00e9..."` inside a probe of JSON escapes.

**`E_TYPE_INDEX`, 1.** `country.dictionary[country.codes[i]]`, where `codes` is an `Array[i64]`.

**`R_RESULT_UNWRAP`, 2.** The agent's own probe read a file it had written elsewhere.

**The JSON line in the error tally.** `diagnostics()` matched `error[...]` in the middle of one line
of `guion doc --json` output. Fixed, with a test in `test_run_trial.py`.

## Not done here

- **A string literal inside an f-text hole** (`f"{m["k"]}"`) is still refused. Accepting it is a
  change to the syntax, and the line scanners in `crates/cli` that pair `"` would have to change with
  the compiler. One turn in this round.
- Nothing here needed a new standard-library function or a change to the runtime.
