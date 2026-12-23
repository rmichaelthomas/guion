//! Source syntax: brackets that span lines, constants, and default and named arguments. Each
//! program is compiled, written as an artifact and read back, then run by the interpreter, by
//! machine code and by the browser VM; all three must give the same transcript.

use guion_compiler::compile_project_with_roots;
use guion_model::{Artifact, Value};
use guion_runtime::{HostPolicy, Runtime};
use guion_vm_wasm::*;
use std::path::PathBuf;

fn repository() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn build(name: &str, files: &[(&str, &str)]) -> Vec<u8> {
    let dir = std::env::temp_dir().join(format!("guion-source-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    for (file, source) in files {
        std::fs::write(dir.join(file), source).unwrap();
    }
    let artifact = compile_project_with_roots(
        &dir.join("main.gu"),
        &dir,
        Some(&repository().join("language/stdlib")),
        &std::collections::HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{name} does not compile: {error:?}"));
    let _ = std::fs::remove_dir_all(&dir);
    artifact.to_bytes().expect("artifact serializes")
}

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Text(String),
    Error(String),
}

fn native(artifact: &[u8], runtime: Runtime) -> Outcome {
    let artifact = Artifact::from_bytes(artifact).expect("artifact reads");
    let mut loaded = runtime
        .load(artifact, HostPolicy::default())
        .expect("native verifier accepts the artifact");
    match loaded.invoke("report", Vec::new()) {
        Ok(Value::Text(text)) => Outcome::Text(text.to_string()),
        Ok(other) => panic!("unexpected native value {other:?}"),
        Err(error) => Outcome::Error(error.code),
    }
}

fn browser(artifact: &[u8]) -> Outcome {
    let request = guion_json::json!({
        "abi": {"major": 1, "minor": 0}, "entry": "report", "arguments": [],
        "capabilities": [], "limits": {"steps": 5_000_000u64, "allowRaisedSteps": true},
    });
    let response: guion_json::Value = guion_json::from_slice(&execute_artifact_request(
        artifact,
        request.to_string().as_bytes(),
    ))
    .unwrap();
    if response["ok"] == true {
        Outcome::Text(response["value"]["value"].as_str().unwrap().to_owned())
    } else {
        Outcome::Error(response["code"].as_str().unwrap().to_owned())
    }
}

fn run(name: &str, files: &[(&str, &str)]) -> Outcome {
    let artifact = build(name, files);
    let interpreted = native(&artifact, Runtime::vm_only());
    assert_eq!(
        native(&artifact, Runtime::new()),
        interpreted,
        "{name}: machine code differs from the interpreter"
    );
    assert_eq!(
        browser(&artifact),
        interpreted,
        "{name}: the browser differs from the interpreter"
    );
    interpreted
}

/// The transcript of a program whose `report() -> Text` says what it saw.
fn text(name: &str, files: &[(&str, &str)]) -> String {
    match run(name, files) {
        Outcome::Text(text) => text,
        Outcome::Error(code) => panic!("{name}: failed with {code}"),
    }
}

fn program(body: &str) -> String {
    format!("{body}\nfn main() -> Int:\n    return 0\n")
}

#[test]
fn a_line_break_inside_brackets_is_only_space() {
    let source = program(
        "record Point:
    x: Int
    y: Int

fn add(
    a: Int,  # the first
    b: Int,
) -> Int:
    return (
a
        + b
    )

fn report() -> Text:
    let values: List[
        Int,
    ] = [
        1,

            # a comment of its own
  2,
    3,
    ]
    let names: Map[Text, Int,] = {
        \"a\": 1,
\t\"b\": 2,
    }
    var total = 0
    for i in range(
        3,
    ):
        set total += add(
            values[
                i
            ],
            names[\"b\"],
        )
    let p = Point(
        x = 1,
        y = 2,
    )
    if (total > 0
        and p.y == 2):
        return f\"{total} {add(p.x, p.y,)}\"
    return \"no\"
",
    );
    assert_eq!(text("brackets", &[("main.gu", &source)]), "12 3");
}

#[test]
fn constants_are_values_built_once_from_literals_and_earlier_constants() {
    let shapes = "label secret

pub record Point:
    x: Int
    y: Int

pub enum Shape:
    Circle(radius: Int)
    Dot

pub let ORIGIN = Point(0, 0)
pub let CORNERS: List[Point] = [ORIGIN, Point(x = 2, y = ORIGIN.y + 3)]
pub let ROUND = Circle(4)
let HIDDEN = 10
pub let SHOWN = HIDDEN * 2
";
    let middle = "pub import \"shapes.gu\"

pub let TWICE = SHOWN * 2
";
    let main = program(
        "import \"middle.gu\"

pub let SECONDS = 60 * 60 * 24
let NEGATIVE: Int = -7
let BIG = 123456789012345678901234567890 + 1
let HALF = 1.0 / 2.0
let YES = not (1 > 2) and SECONDS > 0
let NAME = \"guion\"
let GREETING = \"hello \" + NAME
let BANNER = f\"{GREETING}: {SECONDS}\"
let PRIMES = [2, 3, 5]
let TABLE = {\"a\": PRIMES, \"b\": [1]}
let BY_NUMBER = {2: \"two\", 1: \"one\"}
let NOTHING: Option[Int] = None
let SOMETHING = Some(PRIMES[1])
let FINE: Result[Int, Text] = Ok(1)
let EMPTY: List[Text] = []
let FAR = CORNERS[1].y

fn size(shape: Shape) -> Int:
    match shape:
        Circle(radius):
            return radius
        Dot:
            return 0

fn first[T](items: List[T]) -> T:
    return items[0]

fn shadow(SECONDS: Int) -> Int:
    return SECONDS

fn report() -> Text:
    var out = f\"{SECONDS} {NEGATIVE} {BIG} {HALF} {BANNER}\"
    if not YES:
        return \"no\"
    var primes = PRIMES
    set primes = list_push(primes, 7)
    set out = out + f\" {len(primes)} {len(PRIMES)} {len(TABLE)} {len(EMPTY)}\"
    for key in BY_NUMBER:
        set out = out + f\" {key}={BY_NUMBER[key]}\"
    if is_some(NOTHING):
        return \"some\"
    set out = out + f\" {unwrap(SOMETHING)} {unwrap(FINE)} {first(PRIMES)} {first(CORNERS).x}\"
    set out = out + f\" {FAR} {size(ROUND)} {SHOWN} {TWICE} {len(CORNERS)}\"
    let add = fn(n: Int) -> Int: n + SECONDS
    var total = 0
    for i in range(1000):
        set total = total + first(PRIMES) + FAR + HIDDEN
    let HIDDEN = 1
    let SHOWN = 5
    set out = out + f\" {add(1)} {total} {shadow(3)} {HIDDEN} {SHOWN}\"
    return out
",
    )
    .replace(
        "set total = total + first(PRIMES) + FAR + HIDDEN",
        "set total = total + first(PRIMES) + FAR + SHOWN",
    );
    assert_eq!(
        text(
            "constants",
            &[("main.gu", &main), ("shapes.gu", shapes), ("middle.gu", middle)]
        ),
        "86400 -7 123456789012345678901234567891 0.5 hello guion: 86400 4 3 2 0 1=one 2=two 3 1 2 0 3 4 20 40 2 86401 25000 3 1 5"
    );
}

#[test]
fn a_constant_that_fails_is_a_compile_error_used_or_not() {
    for (value, ty, code) in [
        ("[1][4]", "Int", "R_INDEX_BOUNDS"),
        ("1 // 0", "Int", "R_DIV_ZERO"),
        ("{1: 2}[3]", "Int", "R_MAP_KEY"),
        ("1.0e308 * 10.0", "Float64", "R_FLOAT"),
    ] {
        for source in [
            format!("let BROKEN = {value}\n\nfn report() -> Text:\n    return \"\"\n"),
            format!(
                "fn f(a: {ty} = {value}) -> {ty}:\n    return a\n\nfn report() -> Text:\n    return \"\"\n"
            ),
        ] {
            let source = program(&source);
            let error = guion_compiler::compile("main.gu", &source)
                .expect_err("the constant cannot be worked out");
            assert!(error.code.starts_with(code), "{source}: {error:?}");
        }
    }
}

#[test]
fn arguments_take_defaults_and_names() {
    let library = "pub record Pair[A, B]:
    first: A
    second: B

record Style:
    mark: Text

let WIDTH = 8
let PLAIN = Style(\"*\")

pub fn show(
    text: Text,
    times: Int = 2,
    width: Int = WIDTH,
    marks: List[Text] = [PLAIN.mark, \"!\"],
    end: Option[Text] = None,
) -> Text:
    var out = \"\"
    for i in range(times):
        set out = out + text
    if is_some(end):
        set out = out + unwrap(end)
    return f\"{out}/{width}/{marks[0]}{len(marks)}\"

pub fn pick[T](items: List[T], at: Int = 0, extra: List[T] = []) -> T:
    if len(extra) > 0:
        return extra[0]
    return items[at]

pub fn negative(by: Int = -3, on: Bool = false) -> Text:
    return f\"{by} {on_text(on)}\"

fn on_text(on: Bool) -> Text:
    if on:
        return \"on\"
    return \"off\"
";
    let main = program(
        "import \"library.gu\"

fn join(a: Int, b: Int, c: Int = 3) -> Text:
    return f\"{a}{b}{c}\"

fn note(log: List[Int], value: Int) -> Int:
    return len(log) * 10 + value

fn three(a: Int, b: Int, c: Int) -> Text:
    return f\"{a}{b}{c}\"

fn grow(items: List[Int], n: Int = 1) -> List[Int]:
    return list_push(items, n)

fn apply(f: fn(Int, Int, Int) -> Text) -> Text:
    return f(7, 8, 9)

fn report() -> Text:
    var out = show(\"a\") + \" \" + show(\"b\", 3) + \" \" + show(end = Some(\".\"), text = \"c\")
    set out = out + \" \" + show(\"d\", marks = [\"?\"], width = 1)
    set out = out + \" \" + join(1, 2) + join(1, 2, 4) + join(c = 5, b = 6, a = 7) + join(1, c = 9, b = 8)
    set out = out + \" \" + pick([4, 5]) + \"\"
    return out
",
    );
    let main = main.replace(
        "    set out = out + \" \" + pick([4, 5]) + \"\"\n",
        "    let letters = [\"x\"]
    set out = out + f\" {pick([4, 5])} {pick(at = 1, items = [4, 5])} {pick(letters)} {pick[Int](extra = [6], items = [4])}\"
    set out = out + \" \" + negative() + \" \" + negative(on = true) + \" \" + apply(join)
    var items: List[Int] = []
    for i in range(2000):
        set items = grow(n = i, items = items)
    set items = grow(items)
    set out = out + f\" {len(items)} {items[1999]} {items[2000]}\"
    let p = Pair[Int, Text](second = \"s\", first = 1)
    let q = Pair(first = 2, second = p.second)
    set out = out + f\" {p.first}{q.first}{q.second}\"
    var total: List[Int] = []
    var seen = \"\"
    for i in range(3):
        set total = list_push(total, i)
        set seen = seen + three(c = note(total, 1), a = note(total, 2), b = note(total, 3))
    set out = out + \" \" + seen
",
    );
    assert_eq!(
        text("arguments", &[("main.gu", &main), ("library.gu", library)]),
        "aa/8/*2 bbb/8/*2 cc./8/*2 dd/1/?1 123124765189 4 5 x 6 -3 off -3 on 789 2001 1999 1 12s 121311222321323331"
    );
}

#[test]
fn arguments_are_evaluated_in_the_order_written() {
    let source = program(
        "fn fail_index(at: Int) -> Int:
    return [0][at]

fn fail_divide() -> Int:
    return 1 // 0

fn two(a: Int, b: Int) -> Int:
    return a + b

fn report() -> Text:
    return f\"{two(b = fail_divide(), a = fail_index(3))}\"
",
    );
    assert_eq!(
        run("order", &[("main.gu", &source)]),
        Outcome::Error("R_DIV_ZERO".to_owned())
    );
}

#[test]
fn parameters_keep_their_places_whatever_the_defaults_are() {
    let source = program(
        "record P:
    by: Map[Int, Text]
    tag: Text

let TABLE = {1: \"one\"}

fn f(a: Int, names: Map[Int, Text] = {2: \"two\"}, p: P = P(tag=\"t\", by={3: \"three\"})) -> Text:
    return f\"{a} {names[2]} {p.by[3]} {p.tag} {TABLE[1]}\"

fn report() -> Text:
    return f(7)
",
    );
    assert_eq!(text("slots", &[("main.gu", &source)]), "7 two three t one");
}

#[test]
fn a_constant_is_shared_and_no_update_of_a_copy_reaches_it() {
    let thousand = (0..1000)
        .map(|i| i.to_string())
        .collect::<Vec<_>>()
        .join(", ");
    let source = program(&format!(
        "record P:
    name: Text
    n: Int

let INTS: List[Int] = [{thousand}]
let FLOATS = [1.5, 2.5, 3.5]
let FLAGS = [true, false]
let WORDS = [\"a\", \"bb\", \"ccc\"]
let PEOPLE = [P(\"ada\", 36), P(\"bo\", 7)]
let ONE = P(\"one\", 1)
let BY_NAME = {{\"a\": [1, 2], \"b\": [3]}}
let BY_ID = {{7: \"seven\"}}
let NESTED: List[List[Int]] = [[], [1], [2, 3]]
let MAYBE: List[Option[Int]] = [None, Some(2)]
let LONG = \"0123456789\" + \"0123456789\" + \"0123456789\" + \"0123456789\" + \"0123456789\" + \"0123456789\" + \"0123456789\"
let SAME = INTS
let PAIRS = [INTS, INTS, SAME]

fn grown(items: List[Int]) -> List[Int]:
    var mine = items
    set mine = list_push(mine, -1)
    set mine = list_set(mine, 0, -5)
    return mine

fn table() -> List[Int]:
    return INTS

fn words() -> List[Text]:
    return WORDS

fn look(i: Int) -> Int:
    return INTS[i] + SAME[i] + len(WORDS[i % 3]) + PEOPLE[i % 2].n + ONE.n

fn square(i: Int) -> Int:
    return look(i)

fn change(rounds: Int) -> Text:
    var total = 0
    var text = \"\"
    for round in range(rounds):
        var ints = INTS
        set ints = list_push(ints, round)
        set ints = list_set(ints, 1, round)
        var other = table()
        set other = list_set(other, 2, round)
        var floats = FLOATS
        set floats = list_set(floats, 0, 9.0)
        var flags = FLAGS
        set flags = list_push(flags, true)
        var words_copy = words()
        set words_copy = list_push(words_copy, f\"w{{round}}\")
        set words_copy = list_set(words_copy, 0, f\"z{{round}}\")
        var people = PEOPLE
        set people = list_push(people, P(f\"p{{round}}\", round))
        var one = ONE
        set one.n = round
        let extended = grown(INTS)
        set total += ints[1] + other[2] + INTS[1] + INTS[2] + table()[0] + len(INTS) + len(ints)
        set total += len(flags) + len(FLAGS) + len(words_copy) + len(WORDS) + len(people) + len(PEOPLE)
        set total += one.n + ONE.n + len(extended) + extended[0] + INTS[0]
        set text = f\"{{words_copy[0]}} {{words()[0]}} {{floats[0]}} {{FLOATS[0]}} {{one.name}}\"
    return f\"{{total}} {{text}}\"

fn report() -> Text:
    var sum = 0
    for i in range(200):
        set sum += look(i)
    let parallel = unwrap(parallel_map(list_range(0, 64), square, 4))
    var by_name = BY_NAME
    set by_name = map_set(by_name, \"c\", [3])
    var nested = NESTED
    set nested = list_push(nested, [4])
    var pairs = PAIRS
    set pairs = list_set(pairs, 0, grown(pairs[0]))
    return f\"{{change(30)}} {{sum}} {{parallel[63]}} {{len(by_name)}} {{len(BY_NAME)}} {{map_has(BY_ID, 7)}} {{len(nested)}} {{len(NESTED)}} {{MAYBE[1]}} {{len(LONG)}} {{len(pairs[0])}} {{len(PAIRS[0])}} {{len(INTS)}} {{FLOATS}} {{PEOPLE[0].name}}\"
"
    ));
    let answer = text("shared", &[("main.gu", &source)]);
    assert_eq!(
        answer,
        "91845 z29 a 9 1.5 one 44699 135 3 2 true 4 3 Some(2) 70 1001 1000 1000 [1.5, 2.5, 3.5] ada"
    );
}

#[test]
fn an_artifact_holds_each_constant_value_once() {
    let table = (0..500)
        .map(|i| format!("\"entry number {i}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let size = |uses: usize| {
        let body = (0..uses)
            .map(|i| format!("fn use{i}() -> Int:\n    return len(T) + len(SAME)\n\n"))
            .collect::<String>();
        let source = program(&format!(
            "let T = [{table}]\nlet SAME = T\n\n{body}fn report() -> Text:\n    return f\"{{len(T)}}\"\n"
        ));
        build("once", &[("main.gu", &source)]).len()
    };
    let (one, twenty) = (size(1), size(20));
    assert!(twenty < one + 19 * 400, "{one} {twenty}");
}

#[test]
fn an_older_format_cannot_hold_a_shared_constant() {
    let source = program("let T = [1, 2]\n\nfn report() -> Text:\n    return f\"{T}\"\n");
    let bytes = build("older", &[("main.gu", &source)]);
    let mut artifact = Artifact::from_bytes(&bytes).unwrap();
    artifact.format_version = 116;
    assert!(artifact.to_bytes().is_err());
}

#[test]
fn a_constant_past_the_limits_is_a_compile_error() {
    let code = |source: String| {
        guion_compiler::compile("main.gu", &program(&source))
            .map(|_| ())
            .map_err(|error| error.code)
    };
    let zeros = |count: usize| vec!["0"; count].join(", ");
    let unused = "\nfn report() -> Text:\n    return \"\"\n";
    assert_eq!(
        code(format!("let T = [{}]\n{unused}", zeros(100_000))),
        Ok(())
    );
    assert_eq!(
        code(format!("let T = [{}]\n{unused}", zeros(100_001))),
        Err("R_COLLECTION_LIMIT".into())
    );
    let thousand = zeros(1000);
    let copies = |count: usize| vec!["A"; count].join(", ");
    assert_eq!(
        code(format!(
            "let A = [{thousand}]\nlet B = [{}]\n{unused}",
            copies(999)
        )),
        Ok(())
    );
    assert_eq!(
        code(format!(
            "let A = [{thousand}]\nlet B = [{}]\n{unused}",
            copies(1000)
        )),
        Err("E_CONST_SIZE".into())
    );
}

#[test]
fn a_list_that_is_updated_from_a_constant_leaves_it_alone_in_machine_code() {
    let source = program(
        "record P:
    name: Text
    n: Int

let INTS = [1, 2, 3]
let LONG = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20]
let WORDS = [\"a\", \"b\"]
let PEOPLE = [P(\"a\", 1), P(\"b\", 2)]
let FLOATS = [2.5, 1.5]

fn pushed(items: List[Int]) -> List[Int]:
    return list_push(items, 99)

fn setted(items: List[Int]) -> List[Int]:
    return list_set(items, 0, -5)

fn both(items: List[Int]) -> Int:
    let a = list_push(items, 7)
    let b = list_set(items, 0, 70)
    return a[0] * 1000 + b[0] + len(items)

fn pushed_words(items: List[Text]) -> List[Text]:
    return list_push(items, \"zz\")

fn table() -> List[Int]:
    return INTS

fn through(i: Int) -> Int:
    let a = pushed(INTS)
    let b = setted(LONG)
    let c = pushed_words(WORDS)
    return a[3] + b[0] + len(c) + both(INTS) + len(pushed(pushed(INTS))) + i

fn read(i: Int) -> Int:
    var t = i
    for x in LONG:
        set t += x
    let xs = LONG
    return t + xs[0] + len(xs)

fn grow(i: Int) -> Int:
    var a = table()
    set a = list_push(a, i)
    var d = INTS
    set d = list_push(d, i)
    var e = LONG
    set e = list_set(e, 1, i)
    var f = FLOATS
    set f = list_set(f, 0, 9.5)
    var w = WORDS
    set w = list_push(w, \"q\")
    return len(a) + len(d) + e[1] + len(w) + len(f)

fn report() -> Text:
    var total = 0
    for i in range(300):
        set total += through(i) + grow(i) + read(i)
    return f\"{total} {INTS} {LONG} {WORDS} {PEOPLE} {FLOATS}\"
",
    );
    assert_eq!(
        text("aliased", &[("main.gu", &source)]),
        "560250 [1, 2, 3] [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20] \
         [a, b] [P(a, 1), P(b, 2)] [2.5, 1.5]"
    );
}
