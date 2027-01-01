# Guion core reference

Read this first. It is the whole language on one page. Everything else is one command away:

```sh
guion doc --search WORD       # find a name across every module and built-in
guion doc std:MODULE          # a module's functions, each with its signature and what it does
guion doc NAME                # one function, record or enum, such as `guion doc json_parse`
guion doc match               # any keyword, operator or type: its form and a program that uses it
```

The modules are listed at the end of this page (`guion doc --list` prints the same list in full, which is long).

Guion is typed and compiled, with one command, `guion`. It looks a little like Python and is not Python: look a name up before using it.

## Working

```sh
guion new DIR                 # guion.toml, README.md, src/main.gu with one test
guion new .                   # the folder you are in, files and all: adds what is missing, overwrites nothing
guion check                   # compile only; --json gives a stable code, line and column
guion test                    # run the test_* functions
guion run . [ARGS...]         # run main; args() gives ARGS
guion fmt src/main.gu         # format
guion lint src/main.gu        # unused imports and locals, unreachable statements
```

`guion.toml` can be written by hand; this is all it needs:

```toml
[project]
name = "my-tool"
version = "0.1.0"
entry = "src/main.gu"
```

A test is a zero-argument `Unit` function named `test_*` that uses `assert(condition)` or `assert(condition, "message")`.

## Declarations, types and values

```guion
let LIMIT = 100                              # a constant; `pub let` exports it

record Item:
    name: Text
    price: Int
    tags: List[Text]

enum Shape:
    Circle(radius: Float64)
    Rect(width: Float64, height: Float64)
    Dot

fn label(item: Item, mark: Text = "*") -> Text:
    return f"{mark} {item.name}: {item.price}"

fn main() -> Int:
    let item = Item("tea", 3, [])            # fields by position or by name
    var total = 0                            # `var` can change, `let` cannot
    set total += item.price
    print(label(item, mark="-"))             # defaults and named arguments
    return 0

fn test_label() -> Unit:
    assert(label(Item("a", 1, [])) == "* a: 1")
```

- Every parameter and result has a type. `main` returns `Int` (the exit status) or `Unit`.
- A record's fields and an enum's variants each go on a line of their own; `record Item(name: Text)` is an error. `Item("tea", 3, [])` makes a value.
- Types: `Int` (any size), `Float64`, `Bool`, `Text`, `Bytes`, `Unit`, `List[T]`, `Map[Text, T]`, `Map[Int, T]`, `Set[T]`, tuples `(Int, Text)`, `Option[T]`, `Result[T, E]`, `Json`, your records and enums, and `fn(Int) -> Int`.
- Locals take their type from the value. An empty list or map needs one written: `let names: List[Text] = []`, `var seen: Map[Text, Int] = {}`.
- `Int` and `Float64` never convert by themselves: `int_to_float`, `float_to_int`.
- `/` on `Int` truncates toward zero; `//` rounds down; `%` follows the divisor. `+` joins `Text` and lists.
- `f"{name} {total:.2f}"` builds text; a hole takes any expression, `f"{m["k"]}"` too. `to_text(value)` is what `print` shows.
- A function that returns nothing is `-> Unit` and may `return` with no value. The value of `Unit` is `()`: a `Result[Unit, E]` succeeds with `Ok(())`.
- There are no methods: `len(xs)`, `text_trim(s)`, `set xs = list_push(xs, x)`. Only records and error values have `.field`.

## Statements

`let`, `var`, `set`, `return`, `if` / `else if` / `else`, `while`, `for`, `match`, `break`, `continue`, `pass` (does nothing, for an empty block), and a call on a line of its own.

```guion
fn main() -> Int:
    var total = 0
    for i in range(1, 10, 2):
        if i == 7:
            break
        else if i == 3:
            continue
        set total += i
    let pairs = [("a", 1), ("b", 2)]
    for name, n in pairs:
        print(f"{name}={n}")
    for index, name in enumerate(["x", "y"]):
        print(f"{index}:{name}")
    let quotient, _ = (17 // 5, 17 % 5)      # `_` throws a value away
    return total + quotient - 9
```

A statement goes on over several lines while a `(`, `[` or `{` is open.

## Option, Result, `?` and match

`Option[T]` is `Some(x)` or `None`. `Result[T, E]` is `Ok(x)` or `Err(e)`. Every error has `.code` and `.message`: a module function fails with a `StdError`, a built-in with a `FileError` (files, text to number) or a `JsonError`. To make a `StdError` of your own, `std_error(code, message)` from `std:types`.

```guion
import "std:fs"

fn count_lines(path: Text) -> Result[Int, StdError]:
    let content = fs_read_text(path)?        # an Err returns from this function
    var lines = 0
    for ch in text_chars(content):
        if ch == "\n":
            set lines += 1
    return Ok(lines)

fn main() -> Int:
    match count_lines("guion.toml"):
        Ok(n):
            print(n)
            return 0
        Err(problem):
            eprint(problem.code)
            return 1
```

- `value?` works only inside a function returning a `Result` with the same error type. `save(x)?` alone on a line keeps the failure and drops the value.
- `match` is a statement, not an expression. It needs every case: all variants of an enum (or a final `_:` arm), `Some` and `None`, `Ok` and `Err`, or a final `_:` for `Int` and `Text`.
- To get a value out of a `match`, `set` a variable in each arm, or `return` from each arm of a function:

```text
let port = match text_parse_int(text):       # wrong: `match` gives no value

var port = 8080                              # right
match text_parse_int(text):
    Ok(n):
        set port = n
    Err(_):
        pass
```

- Patterns nest (`Ok(Some(x))`, `Some(Circle(r))`) and may be literals (`0:`, `"yes":`).
- `unwrap(value)` stops the program on `None` or `Err`; use it only when success is already established. `is_ok`, `is_some` and `error(result)` test and take apart.

```guion
enum Shape:
    Circle(radius: Float64)
    Square(side: Float64)
    Dot

fn area(shape: Shape) -> Float64:
    match shape:
        Circle(r):
            return 3.14159 * r * r
        Square(s):
            return s * s
        _:
            return 0.0

fn main() -> Unit:
    print(area(Square(2.0)))
```

## Whole programs

Arguments, a file read line by line, JSON, records, a map of totals and a file written:

```guion
import "std:text"

record Event:
    user: Text
    ms: Int

fn parse_event(line: Text) -> Result[Event, JsonError]:
    let value = json_parse(line)?
    return Ok(Event(json_try_get_text(value, "user")?, json_try_get_int(value, "ms")?))

fn main() -> Int:
    let arguments = args()
    if len(arguments) != 2:
        eprint("usage: PROGRAM events.jsonl totals.json")
        return 2
    match read_text(arguments[0]):
        Err(problem):
            eprint(f"cannot read the input: {problem.message}")
            return 1
        Ok(content):
            var events: List[Event] = []
            var bad = 0
            for line in text_split(content, "\n"):
                if text_trim(line) == "":
                    continue
                match parse_event(line):
                    Ok(event):
                        set events = list_push(events, event)
                    Err(_):
                        set bad += 1
            var totals: Map[Text, Int] = {}
            for event in events:
                if event.user in totals:
                    set totals[event.user] += event.ms
                else:
                    set totals[event.user] = event.ms
            var out = json_object()
            for user, total in totals:
                set out = json_set(out, user, json_int(total))
            match write_text(arguments[1], json_stringify(out)):
                Err(problem):
                    eprint(problem.message)
                    return 1
                Ok(_):
                    print(f"events={len(events)} bad={bad}")
                    return 0
```

A CSV file a row at a time, with columns found by name:

```guion
import "std:csv"

fn total(path: Text, column: Text) -> Result[Int, FileError]:
    let reader = csv_open_reader(path)?
    var at = -1
    var sum = 0
    while true:
        match csv_next_row(reader)?:
            None:
                break
            Some(row):
                if at < 0:
                    match list_index_of(row.fields, column):
                        Some(found):
                            set at = found
                        None:
                            break            # no such column
                else:
                    set sum += text_parse_int(row.fields[at])?
    return Ok(sum)

fn main() -> Int:
    match total("orders.csv", "quantity"):
        Ok(sum):
            print(sum)
            return 0
        Err(problem):
            eprint(problem.message)
            return 1
```

To write CSV, `csv_encode(rows)?` turns a `List[List[Text]]` into text. It puts no newline after the last row: `print` adds one, and for a file write `text + "\n"`.

An HTTP server, run with `guion run --allow-bind 127.0.0.1:8080 .`:

```guion
import "std:http_server"
import "std:net"                             # TcpConn, tcp_close

fn answer(conn: TcpConn) -> Result[Int, StdError]:
    let request = http_server_read_request(conn, 5000, 1048576)?
    if request.method == "GET" and request.path == "/health":
        let body = json_set(json_object(), "status", json_text("ok"))
        return http_server_respond(request, 200, "application/json", bytes_from_text(json_stringify(body)))
    return http_server_respond_text(request, 404, "not found")

fn main() -> Int:
    match http_server_listen("127.0.0.1", 8080):
        Err(problem):
            eprint(problem.message)
            return 1
        Ok(listener):
            while true:
                match http_server_accept(listener, 60000):
                    Ok(conn):
                        match answer(conn):
                            Ok(_):
                                pass
                            Err(_):          # this client only: go on with the next
                                let _ = tcp_close(conn)
                    Err(problem):
                        if problem.code != "E_NET_TIMEOUT":
                            eprint(problem.message)
                            return 1
    return 0
```

## Collections

Lists, maps, sets and records are values. A change makes a new value; write it back to the same variable and it is done in place.

```guion
record Count:
    word: Text
    n: Int

fn main() -> Unit:
    var xs: List[Int] = [3, 1, 2]
    set xs = list_push(xs, 4)                # not xs.push(4)
    set xs[0] = 9
    var seen: Map[Text, Int] = {}
    for word in ["b", "a", "b"]:
        if word in seen:
            set seen[word] += 1
        else:
            set seen[word] = 1
    for word, n in seen:                     # keys come in ascending order
        print(f"{word} {n}")
    var tally = [Count("a", 0)]
    set tally[0].n += 1
    print(sort(xs))                          # a sorted copy
    print(xs[1:])                            # a slice; also value[a:b]
    print(len(seen))
    var members: Set[Text] = set_new()
    set members = set_add(members, "ann")
    print("ann" in members)
```

- `seen[key]` on a missing key stops the program: test with `in` or `map_has`, or use `map_get`, which gives an `Option`.
- A helper that updates a collection stays fast when the caller writes the result back to the same variable: `set m = bump(m, key)`.

### Arrays

An `Array[i64]`, `Array[f64]` or `Array[bool]` is a block of numbers or Bools, not a `List`: the columns that `std:csv` and `std:parquet` read are Arrays. `array_i64([1, 2])`, `array_f64` and `array_bool` make one. `len` does not take one: `array_shape(a)` is the length of each dimension, `array_size(a)` the number of elements, `array_get_at(a, [i])` one element and `array_to_list(a)` a `List`. No import is needed.

```guion
fn main() -> Unit:
    let amounts = array_i64([5, 7, 9])
    print(array_shape(amounts)[0])               # the length: 3
    print(fold_list(array_to_list(amounts), 0, fn(total: Int, x: Int) -> Int: total + x))
```

## Functions as values

```guion
fn main() -> Unit:
    let limit = 2
    let big = filter_list([1, 2, 3, 4], fn(x: Int) -> Bool: x > limit)
    let words = sort_by(["ccc", "a", "bb"], fn(w: Text) -> Int: len(w))
    print(fold_list(big, 0, fn(total: Int, x: Int) -> Int: total + x))
    print(words)
```

Generics are written `fn first[T](items: List[T]) -> T:` and `record Pair[A, B]:`.

## Modules and tests

- `import "std:json"` brings in a standard module's public names. `import "util.gu"` brings in a project file's `pub` functions, records, enums and constants. Imports are relative and stay inside the project; there are no aliases or prefixes: call `json_parse(x)`, not `json.parse(x)`.
- The names under [Built-ins](#built-ins) need no import. **Every other library name does**, also when it looks like a built-in: `text_split` and `text_join` need `import "std:text"`, and `json_keys` needs `import "std:json"` although `json_parse` needs nothing. `guion doc NAME` prints the import line, and `guion check` lists every missing import at once.
- Files are written `name.gu`. A project has `guion.toml`, whose `entry` names the program.

## Grants and effects

A program may read and write files under its own project folder. Other folders, the network and the clock are refused until granted.

```sh
guion inspect --json src/main.gu     # what the program can reach, without running it
guion inspect --grants .             # what it needs against what guion.toml grants
guion run --allow-http-host api.example.org . URL
guion run --file-root /tmp/data .    # reads search the project first, writes go to the last root
guion run --allow-clock .
```

A project can list hostnames under `[network].hosts` in `guion.toml`. A grant must match the URL's host exactly. A refusal names the line and the flag that would allow it.

## Built-ins

The common ones; no import needed. `guion doc NAME` says so for the others. `$T` stands for any type.

```text
<!-- builtins -->
```

## Text and files

These need their import.

```text
<!-- common -->
```

## Standard-library modules

`guion doc std:NAME` shows each one.

<!-- modules -->

## Mistakes a newcomer makes

1. A parameter or result without a type, or a `main` that returns something other than `Int` or `Unit`.
2. Assigning to a `let`. Use `var`, then `set name = value`.
3. `[]` or `{}` with no type written.
4. Mixing `Int` and `Float64`, or reading a JSON number without the typed JSON helpers (`json_as_int`, `json_get_int_safe`).
5. Python spelling: `elif` (write `else if`), `xs.append(x)` and `s.strip()` (there are no methods), `rf"..."`, single quotes for f-text, `return Ok(None)` for a `Unit` result (write `Ok(())`). An unsupported form gives a diagnostic: read it.
6. Using `json_get`, `json_as_text` and the like on input you do not control: they stop the program. Use `json_get_text_safe` and the other `..._safe` or `json_try_...` forms. `json_len` stops the program on a value that is neither array nor object; for an array of integers use `json_int_list_safe` (`std:json`).
7. Ignoring that `args()` holds only what follows the program: `guion run . -- a b` gives `["a", "b"]`.
8. Printing money through `Float64` or `decimal_to_text`, which drops trailing zeros. Use `std:decimal` and `decimal_to_text_places(value, 2, "half_even")`.
9. Writing a TOML array position as a number: a path is `List[Text]`, so `["server", "0", "host"]`.
10. Importing a project file's private name: only `pub` declarations are visible.
11. Granting more than the task needs, or a host that does not match the URL exactly. Tell the user what was granted.
12. Saying code works before `guion run` or `guion test` has shown it.
