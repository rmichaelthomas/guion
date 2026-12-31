# Findings from writing the trial

Found while writing the Guion reference solutions, with `guion 0.17.0 (artifact format 119)` built
from this branch. Each was reproduced with the program shown. None is fixed here. No model agent has
run the trial yet, so none of these is a measurement of how often an agent meets it.

## Defect

### TOML typed getters and `toml_has` ignore array positions

The reference says a number in a path selects a position in an array. `toml_kind`, `toml_get` and
`toml_get_json` do that; `toml_has` answers `false` and `toml_get_text`, `_int`, `_bool` and
`_text_list` return `E_TOML_TYPE`. The message says the value has the wrong type when it has the right
one. Met in task 05, whose reference reads through `toml_get_json` instead.

```guion
import "std:toml"

fn main() -> Int:
    let d = unwrap(toml_parse("[[s]]\nname = \"web\"\n"))
    print(toml_kind(d, ["s", "0", "name"]))      # Ok(string)
    print(toml_get_text(d, ["s", "0", "name"]))  # Err(E_TOML_TYPE, s.0.name must be text)
    print(toml_has(d, ["s", "0", "name"]))       # false
    return 0
```

A plain array fails the same way: `a = ["x"]`, then `toml_get_text(d, ["a", "0"])`.

## Language friction

### A `Unit` function cannot `return` early, and there is no `Unit` value

Met in task 06 (a request handler) and task 04 (`Result[Unit, StdError]`). `docs/reference.md` itself
writes `fn nothing() -> Unit:` to build `Ok(nothing())`. Both references were reshaped to return a
number that nothing needs.

```guion
fn f(x: Int) -> Unit:
    if x > 0:
        return          # E_SYNTAX: expected an expression
    print(x)

fn g() -> Result[Unit, Text]:
    return Ok(Unit)     # E_NAME_UNKNOWN: unknown name `Unit`
```

### `?` cannot stand alone as a statement

The message does not say that the call is the problem only because of the `?`, or what to write.
Met in task 04.

```guion
fn f() -> Result[Int, Text]:
    return Ok(1)

fn g() -> Result[Int, Text]:
    f()?                # E_STMT_EXPR: only a function call may be used as a statement
    return Ok(2)
```

### A `match` on an enum has no catch-all

`_` works for `Int` and `Text` but not an enum, so reading one variant of `CellValue` (task 03) means
writing five arms that do nothing. The message calls `_` an unknown variant rather than saying enum
matches list every variant.

```guion
enum Colour:
    Red
    Green

fn main() -> Int:
    match Green:
        Red:
            print(1)
        _:              # E_MATCH_PATTERN: `_` is not a variant of any enum
            print(2)
    return 0
```

## Missing functions

- **No fixed number of decimal places for `Decimal`** (task 11). `decimal_to_text` writes the shortest
  form, so money needs a hand-written padding function.
  `print(decimal_to_text(unwrap(decimal_parse("12.50"))))` prints `12.5`.
- **No unpadded base64url** (task 12). `base64url_encode(bytes_from_text("a"))` gives `YQ==`; tokens
  need the `=` stripped on the way out and put back on the way in. There is no `std:jwt`; HS256 can be
  written from `std:crypto` and `std:encoding`, so task 12 is not blocked.
- **No constructor for a `ParquetColumn`** (task 09). Writing two kinds of column takes all eleven
  fields by position, six of them empty, and hand-built dictionary codes for text.
- **`std:tar` writes only from a folder on disk** (task 10). `std:zip` can pack entries held in
  memory; repacking into tar means writing a staging folder and removing it.

## Tooling and documentation

- **`guion run` passes `--` to the program.** `guion run a.gu -- x` gives `args() == ["--", "x"]`. A
  caller used to `--` before program arguments gets every position shifted by one.
- **`guion new` refuses an existing folder**, even an empty one, so an agent cannot turn the folder it
  was given into a project: `mkdir d && guion new d` says `project path already exists: d`.
- **`guion doc std:http` lists one function**, `http_response_json`. The call that makes a request,
  `http_request_bytes`, is a builtin and does not appear (task 04).
- **The agent reference is large**: `docs/agents/guion-reference.md` is 299,484 bytes, and its builtin
  list has 395 lines of `native_*` functions that programs are not meant to call directly. An agent
  that reads it whole pays for that in tokens; the trial's token counts will show whether they do.
