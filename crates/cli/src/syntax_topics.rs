//! What `guion doc WORD` says about the language itself: its keywords, operators, literals and
//! types. `guion doc`, its search, `guion mcp` and the editor's hover all read this table.
//!
//! Every word in `guion_compiler::keywords` has a topic here, and every example is a program that
//! is run by `crates/cli/tests/doc_syntax.rs`.

use guion_json::{json, Value};

const SPEC: &str = "language/spec.md";
const REFERENCE: &str = "docs/reference.md";
const CONCURRENCY: &str = "docs/concurrency.md";

pub(crate) struct Topic {
    /// The name the topic is listed under, which is also its first word.
    pub(crate) name: &'static str,
    /// The other words and signs of the language it answers for.
    words: &'static [&'static str],
    /// Words of other languages that are not Guion, for which this is the form to use.
    foreign: &'static [&'static str],
    /// What it does. The first sentence is what lists and searches show.
    pub(crate) text: &'static str,
    form: &'static str,
    example: &'static str,
    /// What the example prints; `None` when it can be compiled but not run on its own.
    prints: Option<&'static str>,
    /// The documents and headings that say it in full.
    see: &'static [(&'static str, &'static str)],
}

const TOPICS: &[Topic] = &[
    Topic {
        name: "let",
        words: &["="],
        foreign: &["const", "val", "final"],
        text: "Names a value that does not change. The type comes from the value, and is written when the value does not say it (`[]`, `{}`, `None`). At the top level of a file it declares a constant.",
        form: "let NAME = VALUE\nlet NAME: TYPE = VALUE\nlet A, B = TUPLE",
        example: r#"let LIMIT = 3

fn main() -> Unit:
    let names: List[Text] = []
    let low, high = (1, LIMIT)
    print(len(names) + low + high)"#,
        prints: Some("4"),
        see: &[
            (SPEC, "Source and declarations"),
            (REFERENCE, "Constants"),
        ],
    },
    Topic {
        name: "var",
        words: &[],
        foreign: &["mut"],
        text: "Names a value that `set` can change. It is for locals only: there are no variables at the top level of a file.",
        form: "var NAME = VALUE\nvar NAME: TYPE = VALUE",
        example: r#"fn main() -> Unit:
    var total = 0
    set total = total + 5
    print(total)"#,
        prints: Some("5"),
        see: &[(SPEC, "Source and declarations")],
    },
    Topic {
        name: "set",
        words: &["+=", "-=", "*=", "/=", "//=", "%="],
        foreign: &["global", "nonlocal"],
        text: "Changes a `var`, or one field or element of it. A plain `x = 1` is not Guion. The set of values is the type `Set[T]`: `guion doc Set`.",
        form: "set NAME = VALUE\nset NAME += VALUE          (also -= *= /= //= %=)\nset NAME[INDEX] = VALUE\nset NAME.FIELD = VALUE",
        example: r#"fn main() -> Unit:
    var xs = [1, 2, 3]
    set xs[0] = 10
    set xs[1] += 5
    set xs = list_push(xs, 4)
    print(xs)"#,
        prints: Some("[10, 7, 3, 4]"),
        see: &[
            (SPEC, "Source and declarations"),
            (REFERENCE, "Everyday forms"),
        ],
    },
    Topic {
        name: "fn",
        words: &["->", "main"],
        foreign: &["def", "func", "function", "fun"],
        text: "Declares a function. Every parameter and the result have a type; a parameter may have a default, and a call may name its arguments. A program starts at `fn main() -> Int:` or `fn main() -> Unit:`. For a function written as a value, see `guion doc lambda`.",
        form: "fn NAME(PARAMETER: TYPE, PARAMETER: TYPE = DEFAULT) -> TYPE:\n    STATEMENTS",
        example: r#"fn greet(name: Text, mark: Text = "!") -> Text:
    return f"hello {name}{mark}"

fn main() -> Unit:
    print(greet("ann"))
    print(greet("bo", mark = "?"))"#,
        prints: Some("hello ann!\nhello bo?"),
        see: &[
            (SPEC, "Source and declarations"),
            (REFERENCE, "Default and named arguments"),
        ],
    },
    Topic {
        name: "lambda",
        words: &["closure", "fn"],
        foreign: &["=>"],
        text: "A function written where it is used, or declared inside another. The one-line form has a single expression as its body and no `return`. Both keep the values the outside variables had when the function was made. The type of a function value is `fn(Int) -> Int`.",
        form: "fn(NAME: TYPE) -> TYPE: EXPRESSION\n\nfn NAME(NAME: TYPE) -> TYPE:      (inside a function)\n    STATEMENTS",
        example: r#"fn twice(f: fn(Int) -> Int, x: Int) -> Int:
    return f(f(x))

fn main() -> Unit:
    let step = 3
    print(twice(fn(x: Int) -> Int: x + step, 1))
    fn square(x: Int) -> Int:
        return x * x
    print(twice(square, 3))"#,
        prints: Some("7\n81"),
        see: &[(REFERENCE, "Closures, enums and generics")],
    },
    Topic {
        name: "return",
        words: &[],
        foreign: &["yield"],
        text: "Leaves the function with a value, or with none in a function whose result is `Unit`. Every path through a function with another result must end in a `return`.",
        form: "return VALUE\nreturn",
        example: r#"fn sign(x: Int) -> Text:
    if x < 0:
        return "negative"
    return "not negative"

fn main() -> Unit:
    print(sign(-2))"#,
        prints: Some("negative"),
        see: &[(SPEC, "Source and declarations")],
    },
    Topic {
        name: "if",
        words: &["else", "else if"],
        foreign: &["elif", "elseif", "unless", "?:", "then"],
        text: "Runs a block when a condition is true. The condition is a `Bool`: a number, a text or a list is not one (`len(xs) > 0`). It is a statement and gives no value, and there is no `a if c else b`: `set` a `var` in each branch, or `return` from each.",
        form: "if CONDITION:\n    STATEMENTS\nelse if CONDITION:\n    STATEMENTS\nelse:\n    STATEMENTS",
        example: r#"fn main() -> Unit:
    let n = 7
    var size = "small"
    if n > 100:
        set size = "large"
    else if n > 5:
        set size = "medium"
    print(size)"#,
        prints: Some("medium"),
        see: &[
            (SPEC, "Statements and expressions"),
            (REFERENCE, "Everyday forms"),
        ],
    },
    Topic {
        name: "while",
        words: &[],
        foreign: &["loop", "do", "until"],
        text: "Repeats a block for as long as a condition is true. `while true:` repeats until a `break` or a `return`.",
        form: "while CONDITION:\n    STATEMENTS",
        example: r#"fn main() -> Unit:
    var n = 1
    while n < 100:
        set n *= 3
    print(n)"#,
        prints: Some("243"),
        see: &[(SPEC, "Statements and expressions")],
    },
    Topic {
        name: "for",
        words: &["range", "enumerate", "in"],
        foreign: &["foreach", "comprehension"],
        text: "Runs a block once for each item of a list, set or map, or for each number of a range. A map gives its keys, or its keys and values with two names; `enumerate` gives the position and the item. `range` leaves its end out, and it and `enumerate` are written only here. There are no list comprehensions: push to a list in the loop, or use `map_list` and `filter_list`.",
        form: "for ITEM in LIST:\nfor KEY, VALUE in MAP:\nfor INDEX, ITEM in enumerate(LIST):\nfor N in range(END):            (or range(START, END) or range(START, END, STEP))\n    STATEMENTS",
        example: r#"fn main() -> Unit:
    for n in range(1, 6, 2):
        print(n)
    for index, name in enumerate(["a", "b"]):
        print(f"{index} {name}")
    for key, value in {"x": 1}:
        print(f"{key}={value}")"#,
        prints: Some("1\n3\n5\n0 a\n1 b\nx=1"),
        see: &[
            (SPEC, "Statements and expressions"),
            (REFERENCE, "Everyday forms"),
        ],
    },
    Topic {
        name: "break",
        words: &["continue"],
        foreign: &[],
        text: "`break` leaves the nearest `for` or `while`, and `continue` goes on with its next turn.",
        form: "break\ncontinue",
        example: r#"fn main() -> Unit:
    for n in range(10):
        if n == 1:
            continue
        if n == 3:
            break
        print(n)"#,
        prints: Some("0\n2"),
        see: &[(SPEC, "Statements and expressions")],
    },
    Topic {
        name: "pass",
        words: &[],
        foreign: &[],
        text: "A statement that does nothing, for a block that is empty on purpose.",
        form: "pass",
        example: r#"fn main() -> Unit:
    match text_parse_int("x"):
        Ok(n):
            print(n)
        Err(_):
            pass
    print("done")"#,
        prints: Some("done"),
        see: &[(SPEC, "Statements and expressions")],
    },
    Topic {
        name: "match",
        words: &["_"],
        foreign: &["case", "switch", "when"],
        text: "Runs the one arm whose pattern fits a value. It is a statement and gives no value, so `let x = match ...` is an error: to get a value out, `set` a `var` in each arm, or `return` from each arm of a function. The arms must cover every case: `Some` and `None`, `Ok` and `Err`, each variant of an enum, or a last `_:` for the rest. Patterns nest (`Ok(Some(x))`) and may be literals (`0:`, `\"yes\":`).",
        form: "match VALUE:\n    PATTERN:\n        STATEMENTS\n    _:\n        STATEMENTS",
        example: r#"fn port_of(text: Text) -> Int:
    match text_parse_int(text):
        Ok(n):
            return n
        Err(_):
            return 8080

fn main() -> Unit:
    var size = "many"
    match port_of("2"):
        0:
            set size = "none"
        1:
            set size = "one"
        _:
            pass
    print(size)
    print(port_of("x"))"#,
        prints: Some("many\n8080"),
        see: &[
            (SPEC, "Statements and expressions"),
            (REFERENCE, "Option and Result matching"),
        ],
    },
    Topic {
        name: "record",
        words: &["."],
        foreign: &["class", "struct", "dataclass", "object", "interface", "self", "this"],
        text: "Declares a type with named fields, each on a line of its own: there is no one-line form. Make one by calling its name, with the fields in order or by name, and read a field with a dot. There are no methods or inheritance: a function takes the record as an argument.",
        form: "record NAME:\n    FIELD: TYPE\n    FIELD: TYPE",
        example: r#"record Point:
    x: Int
    y: Int

fn main() -> Unit:
    var p = Point(1, y = 2)
    set p.x = 5
    print(p.x + p.y)
    print(p == Point(5, 2))"#,
        prints: Some("7\ntrue"),
        see: &[
            (SPEC, "Source and declarations"),
            (REFERENCE, "Records"),
        ],
    },
    Topic {
        name: "enum",
        words: &["variant"],
        foreign: &["union"],
        text: "Declares a type that is one of several variants, each with its own values or none and on a line of its own. Make one with the variant's name and take it apart with `match`. A variant's name belongs to the whole program, so two enums cannot share one.",
        form: "enum NAME:\n    VARIANT(VALUE: TYPE)\n    VARIANT",
        example: r#"enum Shape:
    Square(side: Int)
    Dot

fn area(shape: Shape) -> Int:
    match shape:
        Square(side):
            return side * side
        Dot:
            return 0

fn main() -> Unit:
    print(area(Square(4)) + area(Dot))"#,
        prints: Some("16"),
        see: &[(REFERENCE, "Closures, enums and generics")],
    },
    Topic {
        name: "import",
        words: &[],
        foreign: &["from", "use", "require", "include"],
        text: "Makes the public names of a standard-library module or of another file usable, by their own names and with no prefix. The path is in quotes, relative to the importing file; imports are at the top of the file. Two modules cannot give the same name.",
        form: "import \"std:MODULE\"\nimport \"FILE.gu\"",
        example: r#"import "std:text"

fn main() -> Unit:
    print(text_starts_with("ann", "a"))"#,
        prints: Some("true"),
        see: &[
            (SPEC, "Source and declarations"),
            (REFERENCE, "Modules"),
        ],
    },
    Topic {
        name: "pub",
        words: &[],
        foreign: &["public", "export"],
        text: "Lets the files that import this one use a declaration. What has no `pub` stays in its file. `pub import` passes on the public names of another module.",
        form: "pub fn ...\npub record ...\npub enum ...\npub let NAME = VALUE\npub import \"FILE.gu\"",
        example: r#"pub let GREETING = "hi"

pub fn greet(name: Text) -> Text:
    return f"{GREETING} {name}"

fn main() -> Unit:
    print(greet("ann"))"#,
        prints: Some("hi ann"),
        see: &[
            (SPEC, "Source and declarations"),
            (REFERENCE, "Modules"),
        ],
    },
    Topic {
        name: "priv",
        words: &[],
        foreign: &["private", "protected"],
        text: "Keeps a record's field to the file that declares the record: only functions there can read it, set it or make the record.",
        form: "record NAME:\n    priv FIELD: TYPE",
        example: r#"pub record Account:
    owner: Text
    priv balance: Int

pub fn open_account(owner: Text) -> Account:
    return Account(owner, 0)

pub fn balance_of(account: Account) -> Int:
    return account.balance

fn main() -> Unit:
    print(balance_of(open_account("ann")))"#,
        prints: Some("0"),
        see: &[(REFERENCE, "Records")],
    },
    Topic {
        name: "label",
        words: &["labelled"],
        foreign: &[],
        text: "Declares a data label, which `labelled` puts on a record's field. Labels change nothing in an ordinary run: `guion inspect --flows` shows where labelled data goes, and `guion run --terms` holds the program to rules about it.",
        form: "label NAME\n\nrecord NAME:\n    FIELD: TYPE labelled NAME",
        example: r#"label contact

record Person:
    name: Text
    email: Text labelled contact

fn main() -> Unit:
    print(Person("ann", "ann@example.com").name)"#,
        prints: Some("ann"),
        see: &[
            (SPEC, "Source and declarations"),
            (REFERENCE, "Records"),
        ],
    },
    Topic {
        name: "extern",
        words: &["host", "python"],
        foreign: &["ffi"],
        text: "Declares a function that something outside Guion provides. With `host` it is the application that embeds Guion; `guion run` provides none, so such a program is only run by its application. `extern python` needs a build with the optional Python feature.",
        form: "extern host \"NAMESPACE:FUNCTION\" fn NAME(PARAMETER: TYPE) -> TYPE",
        example: r#"extern host "game:score" fn score(player: Text) -> Int

fn main() -> Unit:
    print(score("ann"))"#,
        prints: None,
        see: &[(SPEC, "Source and declarations")],
    },
    Topic {
        name: "test",
        words: &["assert"],
        foreign: &["assertEqual", "expect"],
        text: "A test is a function named `test_...` with no parameters and the result `Unit`; `guion test` runs every one. `assert` stops with an error when its condition is false, and shows both sides of a comparison.",
        form: "fn test_NAME() -> Unit:\n    assert(CONDITION)\n    assert(CONDITION, \"MESSAGE\")",
        example: r#"fn double(x: Int) -> Int:
    return x * 2

fn test_double() -> Unit:
    assert(double(4) == 8)
    assert(double(0) == 0, "zero stays zero")

fn main() -> Unit:
    print(double(21))"#,
        prints: Some("42"),
        see: &[(REFERENCE, "Assertions")],
    },
    Topic {
        name: "and",
        words: &["or", "not"],
        foreign: &["&&", "||", "!"],
        text: "Join and turn round `Bool` values. `and` and `or` look at the right side only when the left does not decide. `not` binds tighter than a comparison: write `not (a == b)`, or `a != b`.",
        form: "A and B\nA or B\nnot A",
        example: r#"fn main() -> Unit:
    let xs = [1, 2]
    print(len(xs) > 5 and xs[5] == 0)
    print(not (1 > 2) or false)"#,
        prints: Some("false\ntrue"),
        see: &[(SPEC, "Statements and expressions")],
    },
    Topic {
        name: "in",
        words: &["not in"],
        foreign: &["contains", "includes"],
        text: "Says whether a list or set holds a value, a map holds a key or a text holds a text. `not in` is the opposite. In a `for` header it stands before what is looped over.",
        form: "VALUE in COLLECTION\nVALUE not in COLLECTION",
        example: r#"fn main() -> Unit:
    print(2 in [1, 2])
    print("k" in {"k": 1})
    print("ell" in "hello")
    print(5 not in [1, 2])"#,
        prints: Some("true\ntrue\ntrue\ntrue"),
        see: &[(REFERENCE, "Collections")],
    },
    Topic {
        name: "==",
        words: &["!=", "<", "<=", ">", ">=", "comparison", "equality"],
        foreign: &["===", "!==", "is", "equals"],
        text: "Compare two values of one type. `==` and `!=` compare lists, maps, records and enums by what they hold. Comparisons do not chain: write `0 < x and x < 9`.",
        form: "A == B     A != B\nA < B      A <= B     A > B      A >= B",
        example: r#"fn main() -> Unit:
    let x = 5
    print([1, 2] == [1, 2])
    print(0 < x and x < 9)"#,
        prints: Some("true\ntrue"),
        see: &[(SPEC, "Statements and expressions")],
    },
    Topic {
        name: "+",
        words: &["-", "*", "/", "//", "%", "arithmetic", "operators"],
        foreign: &["**", "++", "--"],
        text: "Arithmetic on two `Int` or two `Float64` values, which never mix: convert with `int_to_float` or `float_to_int`. On `Int`, `/` drops the fraction toward zero, `//` rounds down and `%` follows the divisor's sign. `+` also joins two texts or two lists.",
        form: "A + B      A - B      A * B\nA / B      A // B     A % B      -A",
        example: r#"fn main() -> Unit:
    print(-7 / 2)
    print(-7 // 2)
    print(-7 % 2)
    print(int_to_float(7) / 2.0)
    print("a" + "b")"#,
        prints: Some("-3\n-4\n1\n3.5\nab"),
        see: &[(SPEC, "Statements and expressions")],
    },
    Topic {
        name: "?",
        words: &["propagate"],
        foreign: &["try", "except", "catch", "raise", "throw", "finally"],
        text: "Takes the value out of an `Ok`, or returns the `Err` from the function at once. It works only in a function whose result is a `Result` with the same error type. There are no exceptions: a function that can fail returns a `Result`, and `match` handles it.",
        form: "let NAME = CALL(...)?\nCALL(...)?",
        example: r#"fn add(a: Text, b: Text) -> Result[Int, FileError]:
    return Ok(text_parse_int(a)? + text_parse_int(b)?)

fn main() -> Unit:
    print(is_ok(add("1", "2")))
    match add("1", "x"):
        Ok(n):
            print(n)
        Err(_):
            print("not a number")"#,
        prints: Some("true\nnot a number"),
        see: &[
            (SPEC, "Statements and expressions"),
            (REFERENCE, "Option and Result matching"),
        ],
    },
    Topic {
        name: "Option",
        words: &["Some", "None"],
        foreign: &["null", "nil", "undefined", "Optional", "Maybe"],
        text: "A value that may be missing: `Some(value)` or `None`. Take it apart with `match`. `None` needs its type from where it goes, or written: `let found: Option[Int] = None`. There is no null.",
        form: "Option[TYPE]\nSome(VALUE)\nNone",
        example: r#"fn first_even(xs: List[Int]) -> Option[Int]:
    for x in xs:
        if x % 2 == 0:
            return Some(x)
    return None

fn main() -> Unit:
    match first_even([3, 4, 5]):
        Some(x):
            print(x)
        None:
            print("none")"#,
        prints: Some("4"),
        see: &[(REFERENCE, "Option and Result matching")],
    },
    Topic {
        name: "Result",
        words: &["Ok", "Err"],
        foreign: &["Exception", "Error"],
        text: "What a call that can fail gives: `Ok(value)` or `Err(error)`. Take it apart with `match`, or with `?` in a function that returns a `Result` itself. A success with nothing to say is `Ok(())`. `std_error(code, message)` from `std:types` makes an error of your own.",
        form: "Result[TYPE, ERROR_TYPE]\nOk(VALUE)\nErr(ERROR)",
        example: r#"import "std:types"

fn half(n: Int) -> Result[Int, StdError]:
    if n % 2 != 0:
        return Err(std_error("ODD", f"{n} is odd"))
    return Ok(n // 2)

fn main() -> Unit:
    match half(7):
        Ok(n):
            print(n)
        Err(problem):
            print(problem.message)"#,
        prints: Some("7 is odd"),
        see: &[(REFERENCE, "Option and Result matching")],
    },
    Topic {
        name: "f-string",
        words: &["f\"\"", "f\"", "f\"...\"", "f", "fstring", "f-text", "interpolation", "format"],
        foreign: &["%s", "sprintf", "printf", "`"],
        text: "Text with values in it: each `{...}` holds any expression and shows it as `print` does. A format may follow a colon, as `.2f`, `>8`, `05` or `,`. `{{` and `}}` are braces.",
        form: "f\"TEXT {EXPRESSION} TEXT {EXPRESSION:FORMAT}\"",
        example: r#"fn main() -> Unit:
    let price = 1234.5
    print(f"total {price:,.2f}")
    print(f"[{"ab":>4}] {1 + 1} {{}}")"#,
        prints: Some("total 1,234.50\n[  ab] 2 {}"),
        see: &[
            (REFERENCE, "Showing values"),
            (REFERENCE, "Everyday forms"),
        ],
    },
    Topic {
        name: "Text",
        words: &["\"", "\"\"", "string literal"],
        foreign: &["str", "string", "String", "char", "'", "\"\"\""],
        text: "Unicode text, written in double quotes on one line, with `\\n`, `\\t`, `\\\"`, `\\\\` and `\\u{...}`. Single and triple quotes are not Guion. `len` counts characters, `t[0]` is the first one and `t[a:b]` a part; it does not change in place.",
        form: "\"TEXT\"",
        example: r#"fn main() -> Unit:
    let word = "h\u{e9}llo"
    print(len(word))
    print(word[1:3])
    print("a\tb")"#,
        prints: Some("5\nél\na\tb"),
        see: &[(SPEC, "Statements and expressions")],
    },
    Topic {
        name: "Int",
        words: &["Float64", "number"],
        foreign: &["int", "integer", "float", "double", "Float", "i32", "u8", "long"],
        text: "`Int` is a whole number of any size; `Float64` is a 64-bit floating-point number, written with a point or an exponent. They never convert by themselves: `int_to_float`, `float_to_int`.",
        form: "42     1_000_000     0xFF     0b1010     0o17\n1.5    2.0e-3",
        example: r#"fn main() -> Unit:
    print(0xFF + 1_000)
    print(99999999999 * 99999999999)
    print(int_to_float(3) * 0.5)"#,
        prints: Some("1255\n9999999999800000000001\n1.5"),
        see: &[(SPEC, "Statements and expressions")],
    },
    Topic {
        name: "Bool",
        words: &["true", "false"],
        foreign: &["True", "False", "bool", "boolean"],
        text: "`true` or `false`, in small letters. Only a `Bool` can be a condition.",
        form: "true\nfalse",
        example: r#"fn main() -> Unit:
    let ready = true
    if ready and not false:
        print(ready)"#,
        prints: Some("true"),
        see: &[(SPEC, "Statements and expressions")],
    },
    Topic {
        name: "Unit",
        words: &["()"],
        foreign: &["void"],
        text: "The type of a function that gives nothing back. Its one value is `()`, as in `Ok(())`.",
        form: "fn NAME() -> Unit:\n()",
        example: r#"fn check(n: Int) -> Result[Unit, Text]:
    if n < 0:
        return Err("negative")
    return Ok(())

fn main() -> Unit:
    print(is_ok(check(1)))"#,
        prints: Some("true"),
        see: &[
            (SPEC, "Source and declarations"),
            (REFERENCE, "Everyday forms"),
        ],
    },
    Topic {
        name: "Bytes",
        words: &[],
        foreign: &["bytearray", "b\"\""],
        text: "A run of bytes, each read as an `Int` from 0 to 255. There is no literal for it: `bytes_from_text` and `bytes_from_ints` make one.",
        form: "bytes_from_text(TEXT)\nbytes_from_ints(LIST)\nDATA[INDEX]",
        example: r#"fn main() -> Unit:
    let data = bytes_from_text("AB")
    print(len(data))
    print(data[1])"#,
        prints: Some("2\n66"),
        see: &[(SPEC, "Statements and expressions")],
    },
    Topic {
        name: "List",
        words: &["[]", "list", "list literal"],
        foreign: &["array", "vector", "Vec", "append", "push"],
        text: "Values of one type in order. An empty one needs its type written. It has no methods: `len(xs)`, `set xs = list_push(xs, x)`, `xs[0]`, `xs[1:]`.",
        form: "[VALUE, VALUE]\nlet NAME: List[TYPE] = []",
        example: r#"fn main() -> Unit:
    var names: List[Text] = []
    set names = list_push(names, "ann")
    set names = names + ["bo", "cy"]
    print(names[0])
    print(len(names))"#,
        prints: Some("ann\n3"),
        see: &[
            (SPEC, "Statements and expressions"),
            (REFERENCE, "Collections"),
        ],
    },
    Topic {
        name: "Map",
        words: &["{}", "map", "map literal"],
        foreign: &["dict", "dictionary", "hash", "HashMap", "{:}"],
        text: "Values found by a key that is a `Text` or an `Int`. A loop goes through the keys in ascending order. `m[key]` stops the program when the key is missing: test with `in`, or use `map_get`, which gives an `Option`. An empty one needs its type written.",
        form: "{KEY: VALUE, KEY: VALUE}\nlet NAME: Map[Text, TYPE] = {}",
        example: r#"fn main() -> Unit:
    var ages: Map[Text, Int] = {}
    set ages["bo"] = 4
    set ages["ann"] = 3
    set ages["bo"] += 1
    for name, age in ages:
        print(f"{name} {age}")
    print(is_some(map_get(ages, "cy")))"#,
        prints: Some("ann 3\nbo 5\nfalse"),
        see: &[
            (SPEC, "Statements and expressions"),
            (REFERENCE, "Collections"),
        ],
    },
    Topic {
        name: "Set",
        words: &["set of values"],
        foreign: &["HashSet", "frozenset"],
        text: "`Int` or `Text` values with no repeats, in ascending order. There is no literal for it: `set_of(list)` makes one from a list, and `set_new()` an empty one where the type is written. `set` in small letters is the statement that changes a variable.",
        form: "set_of(LIST)\nlet NAME: Set[TYPE] = set_new()",
        example: r#"fn main() -> Unit:
    var seen: Set[Text] = set_new()
    set seen = set_add(seen, "a")
    set seen = set_add(seen, "a")
    print(len(seen))
    print(2 in set_of([1, 2]))"#,
        prints: Some("1\ntrue"),
        see: &[(REFERENCE, "Collections")],
    },
    Topic {
        name: "tuple",
        words: &["(,)", "(a, b)", "unpacking"],
        foreign: &["pair", "destructuring", "*args"],
        text: "A few values of different types together, for a function that gives back more than one. Take it apart with `let a, b = ...`; it has no fields and no index. `_` throws a part away.",
        form: "(VALUE, VALUE)\n(TYPE, TYPE)\nlet A, B = TUPLE",
        example: r#"fn divide(a: Int, b: Int) -> (Int, Int):
    return (a // b, a % b)

fn main() -> Unit:
    let whole, rest = divide(17, 5)
    print(f"{whole} {rest}")
    for name, n in [("a", 1)]:
        print(f"{name} {n}")"#,
        prints: Some("3 2\na 1"),
        see: &[(REFERENCE, "Collections")],
    },
    Topic {
        name: "slice",
        words: &["[:]", "[a:b]", "index", "indexing"],
        foreign: &["substring", "[::]"],
        text: "`x[i]` is one element of a list, text, map or bytes, counted from 0, and `x[a:b]` the part from `a` up to and not including `b`. An index outside the value stops the program.",
        form: "VALUE[INDEX]\nVALUE[START:END]\nVALUE[START:]\nVALUE[:END]",
        example: r#"fn main() -> Unit:
    let xs = [10, 20, 30, 40]
    print(xs[1:3])
    print(xs[2:])
    print("hello"[:2])
    print(xs[len(xs) - 1])"#,
        prints: Some("[20, 30]\n[30, 40]\nhe\n40"),
        see: &[(REFERENCE, "Collections")],
    },
    Topic {
        name: "Array",
        words: &[],
        foreign: &["ndarray"],
        text: "A block of numbers or Bools, as `Array[f64]`, `Array[i64]` or `Array[bool]`, for columns and arithmetic over many values. It is not a `List`: `array_shape`, `array_get_at` and `array_to_list` read it.",
        form: "Array[f64]\narray_f64([VALUE, VALUE])",
        example: r#"fn main() -> Unit:
    let amounts = array_i64([5, 7, 9])
    print(array_shape(amounts)[0])
    print(array_to_list(amounts))"#,
        prints: Some("3\n[5, 7, 9]"),
        see: &[(SPEC, "Runtime rules")],
    },
    Topic {
        name: "Json",
        words: &[],
        foreign: &["JSON"],
        text: "A JSON value of any shape. `json_parse` reads one from text, `json_try_get_text` and its relatives take a typed field out of it, and `json_stringify` writes it.",
        form: "json_parse(TEXT)\njson_try_get_int(VALUE, KEY)\njson_stringify(VALUE)",
        example: r#"fn age(text: Text) -> Result[Int, JsonError]:
    return json_try_get_int(json_parse(text)?, "age")

fn main() -> Unit:
    print(unwrap(age("{\"age\": 7}")))
    print(json_stringify(json_set(json_object(), "ok", json_bool(true))))"#,
        prints: Some("7\n{\"ok\":true}"),
        see: &[(SPEC, "Runtime rules")],
    },
    Topic {
        name: "FileError",
        words: &["JsonError", "HttpError", "TaskError"],
        foreign: &["IOError", "ValueError"],
        text: "The errors that built-in calls give in an `Err`. Each has `.code` and `.message`; `FileError` and `JsonError` also have `.line` and `.column`, and `TaskError` has `.index`. The functions of the standard library give a `StdError`, with `.code` and `.message`.",
        form: "Err(PROBLEM):\n    PROBLEM.code\n    PROBLEM.message",
        example: r#"fn main() -> Unit:
    match json_parse("[1,"):
        Ok(_):
            print("fine")
        Err(problem):
            print(problem.line)"#,
        prints: Some("1"),
        see: &[(REFERENCE, "Everyday forms")],
    },
    Topic {
        name: "TomlDocument",
        words: &[
            "FileReader",
            "FileWriter",
            "Db",
            "Transaction",
            "XmlDocument",
            "XmlReader",
            "XmlWriter",
        ],
        foreign: &[],
        text: "Types for something open that only its own module's functions can use: a file, a database or a document. A program writes the name only as the type of a parameter or result. `file_open_lines` gives a `FileReader`, `sqlite_open` a `Db`, `sqlite_begin` a `Transaction`, `toml_parse` a `TomlDocument`, `xml_parse` an `XmlDocument`; `guion doc --search NAME` shows the others that use a type.",
        form: "fn NAME(document: TomlDocument) -> TYPE:",
        example: r#"import "std:toml"

fn size(document: TomlDocument) -> Int:
    return len(unwrap(toml_keys(document, [])))

fn main() -> Unit:
    print(size(unwrap(toml_parse("a = 1\nb = 2"))))"#,
        prints: Some("2"),
        see: &[(SPEC, "Runtime rules")],
    },
    Topic {
        name: "generics",
        words: &["[T]", "type parameter"],
        foreign: &["<T>", "template", "TypeVar", "Any"],
        text: "A function or record that works for any type takes type parameters in square brackets. A call finds them from its arguments, or you write them: `empty[Int]()`.",
        form: "fn NAME[T](PARAMETER: List[T]) -> T:\nrecord NAME[A, B]:",
        example: r#"record Pair[A, B]:
    first: A
    second: B

fn last[T](items: List[T]) -> T:
    return items[len(items) - 1]

fn main() -> Unit:
    print(last(["a", "b"]))
    print(Pair(1, "one").second)"#,
        prints: Some("b\none"),
        see: &[(REFERENCE, "Closures, enums and generics")],
    },
    Topic {
        name: "types",
        words: &["type", ":"],
        foreign: &["typedef", "typing", "typeof"],
        text: "How types are written: `Int`, `Float64`, `Bool`, `Text`, `Bytes`, `Unit`, `Json`, `List[T]`, `Map[Text, T]`, `Map[Int, T]`, `Set[T]`, `Option[T]`, `Result[T, E]`, tuples `(Int, Text)`, functions `fn(Int) -> Text`, and the names of your records and enums. Parameters, results and fields always have one; a local needs one only when its value does not say it.",
        form: "NAME: TYPE\n-> TYPE",
        example: r#"fn count(words: List[Text], keep: fn(Text) -> Bool) -> Map[Text, Int]:
    var counts: Map[Text, Int] = {}
    for word in words:
        if keep(word):
            if word not in counts:
                set counts[word] = 0
            set counts[word] += 1
    return counts

fn main() -> Unit:
    print(count(["a", "b", "a"], fn(w: Text) -> Bool: w != "b")["a"])"#,
        prints: Some("2"),
        see: &[(SPEC, "Source and declarations")],
    },
    Topic {
        name: "together",
        words: &["start", "wait", "wait_within", "concurrency", "task"],
        foreign: &["async", "await", "spawn", "thread", "go", "asyncio", "Promise"],
        text: "Runs functions at the same time. Inside the block `start` runs a function with one argument on its own thread and gives a task; `wait` gives its `Result`, and `wait_within` stops it after a number of milliseconds. A task still running when the block ends is stopped. `return`, `break`, `continue` and `?` cannot leave the block: `set` a `var` declared before it.",
        form: "together:\n    let TASK = start(FUNCTION, ARGUMENT)\n    wait(TASK)                       -> Result[T, TaskError]\n    wait_within(TASK, MILLISECONDS)  -> Result[T, TaskError]",
        example: r#"fn square(x: Int) -> Int:
    return x * x

fn main() -> Unit:
    var total = 0
    together:
        let a = start(square, 3)
        let b = start(square, 4)
        set total = unwrap(wait(a)) + unwrap(wait_within(b, 60000))
    print(total)"#,
        prints: Some("25"),
        see: &[
            (SPEC, "Runtime rules"),
            (CONCURRENCY, "What a task or a worker may capture"),
        ],
    },
    Topic {
        name: "channel",
        words: &["Channel", "send", "receive", "close"],
        foreign: &["chan", "queue", "Queue"],
        text: "Passes values between tasks inside a `together:` block. `channel(8)` holds up to 8 values; `send` waits while it is full, `receive` waits for a value and gives `None` once the channel is closed and empty, and `close` ends it. A started function takes one as a `Channel[T]` parameter.",
        form: "let NAME: Channel[TYPE] = channel(SIZE)\nsend(CHANNEL, VALUE)     -> Result[Unit, TaskError]\nreceive(CHANNEL)         -> Option[TYPE]\nclose(CHANNEL)",
        example: r#"fn produce(out: Channel[Int]) -> Unit:
    for n in range(3):
        let _ = send(out, n * 10)
    close(out)

fn main() -> Unit:
    together:
        let numbers: Channel[Int] = channel(2)
        let _ = start(produce, numbers)
        while true:
            match receive(numbers):
                Some(n):
                    print(n)
                None:
                    break"#,
        prints: Some("0\n10\n20"),
        see: &[(SPEC, "Runtime rules")],
    },
    Topic {
        name: "first_ready",
        words: &["first_ready_within", "first_value", "first_value_within"],
        foreign: &["select", "race"],
        text: "Waits for whichever of several tasks (`first_ready`) or channels (`first_value`) is ready first, and gives its position and its result as a `Ready` record. The `_within` forms take a number of milliseconds and give an `Option`. They need `import \"std:process\"`.",
        form: "first_ready(TASKS)                       -> Ready[Result[T, TaskError]]\nfirst_ready_within(TASKS, MILLISECONDS)  -> Option[Ready[Result[T, TaskError]]]\nfirst_value(CHANNELS)                    -> Ready[Option[T]]\nfirst_value_within(CHANNELS, MILLISECONDS) -> Option[Ready[Option[T]]]",
        example: r#"import "std:process"

fn square(x: Int) -> Int:
    return x * x

fn main() -> Unit:
    together:
        let tasks = [start(square, 5)]
        let ready = first_ready(tasks)
        print(ready.index)
        print(unwrap(ready.value))"#,
        prints: Some("0\n25"),
        see: &[(SPEC, "Runtime rules")],
    },
    Topic {
        name: "parallel_map",
        words: &["try_parallel_map"],
        foreign: &["pool", "ThreadPool", "gather"],
        text: "Runs a function over a list with several workers at once and gives the results in order. `parallel_map` fails as a whole; `try_parallel_map` gives a `Result` for each item and takes time limits, and needs `import \"std:process\"` for `Workers`.",
        form: "parallel_map(LIST, FUNCTION, WORKERS)  -> Result[List[R], TaskError]\ntry_parallel_map(LIST, FUNCTION, Workers(AT_ONCE, EACH_MS, ALL_MS))",
        example: r#"import "std:process"

fn square(x: Int) -> Int:
    return x * x

fn main() -> Unit:
    print(unwrap(parallel_map([1, 2, 3], square, 2)))
    for result in try_parallel_map([4, 5], square, Workers(2, 0, 0)):
        print(unwrap(result))"#,
        prints: Some("[1, 4, 9]\n16\n25"),
        see: &[
            (SPEC, "Runtime rules"),
            (CONCURRENCY, "Computing: workers now scale"),
        ],
    },
    Topic {
        name: "#",
        words: &["comment", "indentation"],
        foreign: &["/*", "<!--", ";", "docstring"],
        text: "A comment goes from `#` to the end of the line. A block is a line ending in `:` and the lines under it, four spaces further in; a statement ends with its line, unless a bracket is still open.",
        form: "# COMMENT",
        example: r#"# What the program is for.
fn main() -> Unit:
    let xs = [
        1, # one
        2,
    ]
    print(len(xs))"#,
        prints: Some("2"),
        see: &[
            (SPEC, "Source and declarations"),
            (REFERENCE, "Everyday forms"),
        ],
    },
];

/// How to list the topics, for the places that list something else.
pub(crate) const HOW_TO_LIST: &str = "guion doc --syntax  lists the keywords, operators, literals and types, which `guion doc WORD` explains (`guion doc match`).";

/// The topics that answer for what was asked, the one of that name first. `List[Int]` asks for
/// `List`, `range(3)` for `range` and `f"{x}"` for `f"`. A word in other letter case is found when
/// nothing has the word as it stands.
pub(crate) fn find(wanted: &str) -> Vec<&'static Topic> {
    let wanted = wanted.trim();
    let named = |same: &dyn Fn(&str) -> bool| {
        let mut found = TOPICS
            .iter()
            .filter(|topic| topic.all_words().any(same))
            .collect::<Vec<_>>();
        found.sort_by_key(|topic| !same(topic.name));
        found
    };
    let mut found = named(&|word| word == wanted);
    if found.is_empty() {
        let head = if wanted.starts_with("f\"") {
            "f\""
        } else {
            let end = wanted.find(['(', '[']).unwrap_or(wanted.len());
            wanted[..end].trim()
        };
        if !head.is_empty() {
            found = named(&|word| word == head);
        }
    }
    if found.is_empty() {
        found = named(&|word| word.eq_ignore_ascii_case(wanted));
    }
    found
}

/// What `guion doc WORD` prints about the syntax of `wanted`, when it is part of the syntax.
pub(crate) fn text(wanted: &str) -> Option<String> {
    let found = find(wanted);
    (!found.is_empty()).then(|| {
        found
            .iter()
            .map(|topic| topic.text_for(wanted))
            .collect::<Vec<_>>()
            .join("\n\n")
    })
}

/// What `guion doc --syntax` prints: a line for each topic, with the words it answers for.
pub(crate) fn listing() -> String {
    TOPICS
        .iter()
        .map(|topic| {
            let words = std::iter::once(&topic.name)
                .chain(topic.words)
                .copied()
                .collect::<Vec<_>>()
                .join("  ");
            format!("{words}\n    {}", topic.first_sentence())
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Every topic, for a search.
pub(crate) fn all() -> &'static [Topic] {
    TOPICS
}

/// The topics as JSON, in the order given.
pub(crate) fn as_json<'a>(topics: impl IntoIterator<Item = &'a Topic>) -> Value {
    Value::Array(topics.into_iter().map(Topic::json).collect())
}

impl Topic {
    /// The words of the language and of others that lead here.
    pub(crate) fn all_words(&self) -> impl Iterator<Item = &'static str> {
        std::iter::once(self.name)
            .chain(self.words.iter().copied())
            .chain(self.foreign.iter().copied())
    }

    pub(crate) fn first_sentence(&self) -> &'static str {
        // A full stop inside backquotes is code, as in `.2f`.
        let mut code = false;
        let mut after_stop = false;
        for (at, character) in self.text.char_indices() {
            if after_stop && character == ' ' {
                return &self.text[..at];
            }
            code ^= character == '`';
            after_stop = character == '.' && !code;
        }
        self.text
    }

    fn text_for(&self, wanted: &str) -> String {
        let indented = |text: &str| {
            text.lines()
                .map(|line| format!("    {line}").trim_end().to_owned())
                .collect::<Vec<_>>()
                .join("\n")
        };
        let mut lines = vec![format!("syntax: {}", self.name)];
        if self.foreign.contains(&wanted.trim()) {
            lines.push(format!(
                "    Guion has no `{}`; this is the form to use.",
                wanted.trim()
            ));
        }
        lines.push(indented(self.text));
        lines.push(format!("form:\n{}", indented(self.form)));
        lines.push(format!("example:\n{}", indented(self.example)));
        if let Some(prints) = self.prints {
            lines.push(format!("prints:\n{}", indented(prints)));
        }
        let see = self
            .see
            .iter()
            .map(|(file, heading)| format!("{file}, \"{heading}\""))
            .collect::<Vec<_>>()
            .join("; ");
        lines.push(format!("see: {see}"));
        lines.join("\n")
    }

    fn json(&self) -> Value {
        let mut topic = json!({
            "name": self.name,
            "words": self.words.to_vec(),
            "not_guion": self.foreign.to_vec(),
            "summary": self.text,
            "form": self.form,
            "example": self.example,
            "see": self
                .see
                .iter()
                .map(|(file, heading)| json!({"file": *file, "heading": *heading}))
                .collect::<Vec<_>>(),
        });
        if let Some(prints) = self.prints {
            topic["prints"] = json!(prints);
        }
        topic
    }
}
