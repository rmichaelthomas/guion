//! Constants in machine code. A function that uses a constant has machine code wherever the same
//! function would with a list, map or record of its own, whatever the constant's size; entering
//! machine code costs nothing in proportion to the constant; and nothing changes a constant. Each
//! program runs on both tiers with the same output, errors, trace and the same smallest
//! allocation and step limits.

#![cfg(feature = "jit")]

mod sort_support;

use guion_model::Value;
use guion_runtime::{HostPolicy, Instance, Runtime};
use sort_support::same_tiers;
use std::time::{Duration, Instant};

fn load(runtime: Runtime, source: &str) -> Instance {
    let artifact = guion_compiler::compile("constants.gu", source)
        .unwrap_or_else(|error| panic!("{} {}\n{source}", error.code, error.message));
    let policy = HostPolicy {
        instruction_limit: 2_000_000_000,
        ..HostPolicy::default()
    };
    runtime.load(artifact, policy).expect("loads")
}

/// Runs `source` on both tiers (results, errors and limits equal) and checks that each of `names`
/// has machine code. Returns the output, or the error as `code: message`.
fn check(label: &str, source: &str, names: &[&str]) -> Result<String, String> {
    let output = same_tiers(label, source, true);
    let mut instance = load(Runtime::new(), source);
    let _ = instance.invoke("main", vec![]);
    let compiled = instance.native_function_names();
    for name in names {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "{label}: {name} has no machine code; compiled: {compiled:?}\n{}",
            instance.native_compile_profile()
        );
    }
    output
}

fn ints(count: usize) -> String {
    let items: Vec<String> = (0..count).map(|i| (i * 7 % 1001).to_string()).collect();
    format!("[{}]", items.join(", "))
}

#[test]
fn scalar_lists_of_any_size_are_read() {
    for count in [0, 1, 8, 9, 256, 257, 3000] {
        let source = format!(
            "let INTS: List[Int] = {}
let FLOATS: List[Float64] = [{}]
let FLAGS: List[Bool] = [{}]

fn total() -> Int:
    var sum = 0
    var i = 0
    while i < len(INTS):
        set sum = sum + INTS[i]
        if FLAGS[i]:
            set sum = sum + 1
        set i = i + 1
    return sum

fn weight() -> Float64:
    var sum = 0.0
    for x in FLOATS:
        set sum = sum + x
    return sum

fn main() -> Int:
    print(total())
    print(weight())
    return 0
",
            ints(count),
            (0..count)
                .map(|i| format!("{i}.5"))
                .collect::<Vec<_>>()
                .join(", "),
            (0..count)
                .map(|i| if i % 3 == 0 { "true" } else { "false" })
                .collect::<Vec<_>>()
                .join(", "),
        );
        check(
            &format!("{count} items"),
            &source,
            &["total", "weight", "main"],
        )
        .unwrap();
    }
}

#[test]
fn texts_maps_records_and_nested_values_are_read() {
    let output = check(
        "shapes",
        "record Point:
    x: Int
    y: Float64

record Place:
    name: Text
    at: Point
    tags: List[Text]
    marks: List[Int]
    by: Map[Text, Int]

record Curve:
    xs: List[Int]
    ys: List[Float64]
    on: Bool

let WORDS = [\"one\", \"two\", \"three\"]
let PRICES = {\"tea\": 3, \"jam\": 5}
let POINTS = [Point(1, 1.5), Point(2, 2.5)]
let GRID: List[List[Int]] = [[1, 2, 3], [4, 5, 6], []]
let FLAGS = [[true, false], [true]]
let NAMES = [[\"a\", \"b\"], [\"c\"]]
let CUBE = [[[1, 2], [3]], [[4]]]
let TABLES = [{\"a\": 1}, {\"b\": 2}]
let ROWS = {\"low\": [1, 2], \"high\": [30, 40]}
let HOME = Place(\"home\", Point(7, 7.5), [\"x\", \"yy\"], [4, 5, 6], {\"k\": 9})
let PLACES = [HOME, Place(\"away\", Point(8, 8.5), [], [1], {})]
let LINE = Curve([10, 20], [0.5, 1.5], true)
let LINES = [LINE, Curve([], [], false)]
let MAYBE: List[Option[Int]] = [Some(4), None]
let DONE: Result[List[Int], Text] = Ok([1, 2, 3])
let LONG = \"0123456789012345678901234567890123456789012345678901234567890123456789\"

fn words(i: Int) -> Int:
    return len(WORDS[i]) + len(LONG)

fn price(key: Text) -> Int:
    if map_has(PRICES, key):
        return PRICES[key]
    return 0 - 1

fn point(i: Int) -> Float64:
    let p = POINTS[i]
    return p.y + int_to_float(p.x)

fn grid() -> Int:
    var sum = 0
    var i = 0
    while i < len(GRID):
        var j = 0
        while j < len(GRID[i]):
            set sum = sum + GRID[i][j]
            set j = j + 1
        set i = i + 1
    return sum

fn flags(i: Int, j: Int) -> Bool:
    return FLAGS[i][j]

fn name(i: Int, j: Int) -> Text:
    return NAMES[i][j]

fn cube(i: Int, j: Int, k: Int) -> Int:
    return CUBE[i][j][k]

fn table(i: Int, key: Text) -> Int:
    return TABLES[i][key]

fn row(key: Text, i: Int) -> Int:
    return ROWS[key][i]

fn home() -> Int:
    return HOME.at.x + len(HOME.tags) + HOME.marks[2] + HOME.by[\"k\"] + len(HOME.name)

fn place(i: Int) -> Int:
    let p = PLACES[i]
    return p.at.x + len(p.name) + p.marks[0]

fn line(i: Int) -> Float64:
    if LINE.on:
        return LINE.ys[i] + int_to_float(LINE.xs[i]) + int_to_float(len(LINES[1].xs))
    return 0.0

fn maybe(i: Int) -> Int:
    let found = MAYBE[i]
    if is_some(found):
        return unwrap(found)
    return 0

fn done(i: Int) -> Int:
    if is_ok(DONE):
        let xs = unwrap(DONE)
        return xs[i]
    return 0

fn main() -> Int:
    print(words(2))
    print(price(\"jam\"))
    print(price(\"ham\"))
    print(point(1))
    print(grid())
    print(flags(0, 1))
    print(name(1, 0))
    print(cube(1, 0, 0))
    print(table(1, \"b\"))
    print(row(\"high\", 1))
    print(home())
    print(place(1))
    print(line(1))
    print(maybe(0) + maybe(1))
    print(done(2))
    return 0
",
        &[
            "words", "price", "point", "grid", "flags", "name", "cube", "table", "row", "home",
            "place", "line", "maybe", "done",
        ],
    )
    .unwrap();
    assert_eq!(
        output,
        "75\n5\n-1\n4.5\n21\nfalse\nc\n4\n2\n40\n28\n13\n21.5\n4\n3\n"
    );
}

#[test]
fn an_update_changes_a_copy_and_never_the_constant() {
    let output = check(
        "updates",
        "record P:
    x: Int
    y: Int

let INTS = [1, 2, 3]
let LONG = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
let FLOATS = [1.5, 2.5]
let FLAGS = [true, false]
let WORDS = [\"a\", \"b\"]
let POINTS = [P(1, 2)]
let COUNTS = {\"a\": 1}

fn set_ints() -> Int:
    var xs = INTS
    set xs = list_set(xs, 0, 100)
    set xs = list_set(xs, 1, 200)
    return xs[0] + xs[1] + INTS[0]

fn set_long() -> Int:
    var xs = LONG
    var ys = LONG
    set xs = list_set(xs, 9, 100)
    set ys = list_set(ys, 8, 1000)
    return xs[9] + xs[8] + ys[8] + ys[9] + LONG[8] + LONG[9]

fn set_floats() -> Float64:
    var xs = FLOATS
    set xs = list_set(xs, 1, 0.25)
    return xs[1] + FLOATS[1]

fn set_flags() -> Bool:
    var xs = FLAGS
    set xs = list_set(xs, 1, true)
    return xs[1] and not FLAGS[1]

fn push_ints(n: Int) -> Int:
    var xs = INTS
    var i = 0
    while i < n:
        set xs = list_push(xs, i)
        set i = i + 1
    return len(xs) * 100 + len(INTS)

fn push_floats() -> Int:
    var xs = FLOATS
    set xs = list_push(xs, 4.0)
    set xs = list_push(xs, 5.0)
    return len(xs) * 100 + len(FLOATS)

fn push_words() -> Text:
    var xs = WORDS
    set xs = list_push(xs, \"c\")
    set xs = list_push(xs, \"d\")
    return xs[0] + xs[2] + xs[3]

fn push_points() -> Int:
    var xs = POINTS
    set xs = list_push(xs, P(5, 6))
    set xs = list_push(xs, P(7, 8))
    return xs[0].x + xs[1].y + xs[2].x + len(POINTS)

fn repeated(n: Int) -> Int:
    var sum = 0
    var i = 0
    while i < n:
        var xs = LONG
        set xs = list_set(xs, 0, i)
        set sum = sum + xs[0] + LONG[0]
        set i = i + 1
    return sum

fn maps() -> Int:
    var m = COUNTS
    set m = map_set(m, \"b\", 5)
    set m = map_set(m, \"a\", 7)
    return m[\"a\"] * 100 + m[\"b\"] * 10 + COUNTS[\"a\"]

fn main() -> Int:
    var round = 0
    while round < 2:
        print(set_ints())
        print(set_long())
        print(set_floats())
        print(set_flags())
        print(push_ints(0))
        print(push_ints(5))
        print(push_floats())
        print(push_words())
        print(push_points())
        print(repeated(5))
        print(maps())
        set round = round + 1
    print(INTS)
    print(LONG)
    print(FLOATS)
    print(FLAGS)
    print(WORDS)
    print(len(POINTS))
    print(COUNTS[\"a\"])
    return 0
",
        &[
            "set_ints",
            "set_long",
            "set_floats",
            "set_flags",
            "push_ints",
            "push_floats",
            "push_words",
            "push_points",
            "repeated",
            "maps",
        ],
    )
    .unwrap();
    let round = "301\n1138\n2.75\ntrue\n303\n803\n402\nacd\n15\n15\n751\n";
    assert_eq!(
        output,
        format!(
            "{round}{round}[1, 2, 3]\n[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]\n[1.5, 2.5]\n[true, false]\n[a, b]\n1\n1\n"
        )
    );
}

#[test]
fn returned_and_passed_constants_stay_valid_and_unchanged() {
    let output = check(
        "crossings",
        "record Curve:
    xs: List[Int]
    on: Bool

let INTS = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
let FLOATS = [0.5, 1.5]
let FLAGS = [true, false]
let WORDS = [\"a\", \"b\"]
let GRID = [[1, 2], [3, 4]]
let MARKS = [[true], [false]]
let CURVE = Curve([4, 5], true)
let COUNTS = {\"a\": 1}

fn table() -> List[Int]:
    return INTS

fn through_local() -> List[Int]:
    let xs = INTS
    return xs

fn either(first: Bool) -> List[Int]:
    if first:
        return INTS
    return [1, 2]

fn floats() -> List[Float64]:
    return FLOATS

fn flags() -> List[Bool]:
    return FLAGS

fn words() -> List[Text]:
    return WORDS

fn grid() -> List[List[Int]]:
    return GRID

fn marks() -> List[List[Bool]]:
    return MARKS

fn curve() -> Curve:
    return CURVE

fn counts() -> Map[Text, Int]:
    return COUNTS

fn sum(xs: List[Int]) -> Int:
    var total = 0
    for x in xs:
        set total = total + x
    return total

fn pushed(xs: List[Int]) -> List[Int]:
    return list_push(xs, 99)

fn native_caller() -> Int:
    var xs = table()
    set xs = list_push(xs, 11)
    set xs = list_push(xs, 12)
    var ys = either(true)
    set ys = list_set(ys, 0, 50)
    return sum(xs) + sum(ys) + sum(INTS) + sum(table()) + len(pushed(INTS))

fn main() -> Int:
    var xs = table()
    set xs = list_push(xs, 1)
    var ys = through_local()
    set ys = list_set(ys, 0, 1000)
    print(xs)
    print(ys)
    print(INTS)
    print(either(false))
    print(floats())
    print(flags())
    print(words())
    print(grid())
    print(marks())
    print(curve())
    print(counts()[\"a\"])
    print(sum(INTS))
    print(sum(GRID[1]))
    print(pushed(INTS))
    print(native_caller())
    print(native_caller())
    print(table())
    return 0
",
        &[
            "table",
            "through_local",
            "either",
            "floats",
            "flags",
            "words",
            "grid",
            "marks",
            "curve",
            "counts",
            "sum",
            "pushed",
            "native_caller",
        ],
    )
    .unwrap();
    assert!(
        output.ends_with("55\n7\n[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 99]\n303\n303\n[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]\n"),
        "{output}"
    );
}

#[test]
fn higher_order_and_list_functions_take_constants() {
    let output = check(
        "toolkit",
        "record Item:
    name: Text
    n: Int

record P:
    x: Int
    y: Int

let INTS = [3, 1, 2]
let POINTS = [P(3, 1), P(1, 2)]
let ITEMS = [Item(\"c\", 3), Item(\"a\", 1)]
let GRID = [[3, 4], [1, 2]]

fn double(x: Int) -> Int:
    return x * 2

fn point_x(p: P) -> Int:
    return p.x

fn item_n(item: Item) -> Int:
    return item.n

fn big(item: Item) -> Bool:
    return item.n > 1

fn kit() -> Int:
    let doubled = map_list(INTS, double)
    let xs = map_list(POINTS, point_x)
    let ns = map_list(ITEMS, item_n)
    let kept = filter_list(ITEMS, big)
    let sliced = list_slice(INTS, 1, 3)
    return doubled[0] + xs[0] * 10 + ns[1] * 100 + len(kept) * 1000 + sliced[1] * 10000 + len(kept[0].name)

fn captured(n: Int) -> List[Int]:
    let table = INTS
    return map_list([0, 1, 2], fn(i: Int) -> Int: table[i] + n)

fn main() -> Int:
    print(kit())
    print(captured(10))
    print(INTS)
    return 0
",
        &["kit", "captured"],
    )
    .unwrap();
    assert_eq!(output, "21137\n[13, 11, 12]\n[3, 1, 2]\n");
}

#[test]
fn loops_that_retire_handles_keep_constants() {
    let output = check(
        "safepoints",
        "record Item:
    name: Text
    n: Int

let INTS = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
let WORDS = [\"a\", \"bb\"]
let COUNTS = {\"a\": 1, \"bb\": 2}
let ITEMS = [Item(\"a\", 1), Item(\"b\", 2)]

fn churn(n: Int) -> Int:
    let xs = INTS
    let words = WORDS
    let counts = COUNTS
    let items = ITEMS
    var sum = 0
    var i = 0
    while i < n:
        let word = words[i % 2] + \"\"
        var ys = INTS
        set ys = list_set(ys, 0, i)
        set sum = sum + len(word) + xs[i % 10] + counts[\"a\"] + items[i % 2].n + ys[0] % 3 + len(WORDS[0])
        set i = i + 1
    return sum

fn main() -> Int:
    print(churn(9000))
    print(INTS)
    return 0
",
        &["churn"],
    )
    .unwrap();
    assert!(output.ends_with("[1, 2, 3, 4, 5, 6, 7, 8, 9, 10]\n"));
}

#[test]
fn errors_with_constants_are_the_interpreters() {
    for (body, code) in [
        ("return INTS[n]", "R_"),
        ("return PRICES[f\"{n}\"]", "R_"),
        ("return INTS[0] // (n - 5)", "R_"),
        (
            "var xs = INTS\n    set xs = list_set(xs, n, 1)\n    return xs[0]",
            "R_",
        ),
    ] {
        let source = format!(
            "let INTS = [1, 2, 3]\nlet PRICES = {{\"a\": 1}}\n\nfn look(n: Int) -> Int:\n    {body}\n\nfn main() -> Int:\n    print(look(5))\n    return 0\n"
        );
        let error = check(body, &source, &["look"]).unwrap_err();
        assert!(error.starts_with(code), "{error}");
    }
}

#[test]
fn a_constant_past_a_limit_raises_the_interpreters_error() {
    let source = format!(
        "let T: List[Int] = {}\n\nfn look(i: Int) -> Int:\n    return T[i]\n\nfn main() -> Int:\n    return look(1)\n",
        ints(600)
    );
    let run = |runtime: Runtime, items: usize| {
        let artifact = guion_compiler::compile("limit.gu", &source).unwrap();
        let policy = HostPolicy {
            max_collection_items: items,
            ..HostPolicy::default()
        };
        let mut instance = runtime.load(artifact, policy).unwrap();
        instance
            .invoke("main", vec![])
            .map(|value| value.to_string())
            .map_err(|error| (error.code.to_string(), error.message, error.trace.len()))
    };
    for items in [599, 600] {
        let native = run(Runtime::new(), items);
        assert_eq!(native, run(Runtime::vm_only(), items));
        assert_eq!(native.is_ok(), items == 600);
    }
}

#[test]
fn integers_past_a_machine_word_keep_to_the_interpreter() {
    let output = same_tiers(
        "wide",
        "let WIDE = [9223372036854775807, 0 - 9223372036854775807]
let WIDER = [9223372036854775808, 1]

fn wide(i: Int) -> Int:
    return WIDE[i]

fn wider(i: Int) -> Int:
    return WIDER[i]

fn main() -> Int:
    print(wide(0))
    print(wide(1))
    print(wider(0))
    print(wider(1))
    return 0
",
        false,
    )
    .unwrap();
    assert_eq!(
        output,
        "9223372036854775807\n-9223372036854775807\n9223372036854775808\n1\n"
    );
}

/// The quickest of five runs of `call` in one loaded program.
fn quickest(instance: &mut Instance, call: &str, argument: i64) -> Duration {
    (0..5)
        .map(|_| {
            let started = Instant::now();
            instance
                .invoke(
                    call,
                    vec![Value::Int(guion_model::BigInt::from_i64(argument))],
                )
                .unwrap();
            started.elapsed()
        })
        .min()
        .unwrap()
}

#[test]
fn entering_machine_code_does_not_cost_the_constants_size() {
    // A list handed back by a function value and then updated keeps `drive` in the interpreter, so every call of `look`,
    // `sum_two` and `table` crosses from it into machine code.
    let program = |count: usize| {
        format!(
            "let T: List[Int] = {}

pub fn look(i: Int) -> Int:
    return T[i]

pub fn sum_two(xs: List[Int]) -> Int:
    return xs[0] + xs[1]

pub fn table() -> List[Int]:
    return T

pub fn drive(n: Int) -> Int:
    let one = fn() -> List[Int]: [1]
    var row = one()
    set row = list_push(row, 2)
    var sum = len(row)
    for i in range(n):
        set sum = sum + look(i % 10) + sum_two(T) + len(table())
    return sum

fn main() -> Int:
    return drive(10)
",
            ints(count)
        )
    };
    let mut small = load(Runtime::new(), &program(10));
    let mut large = load(Runtime::new(), &program(100_000));
    quickest(&mut small, "drive", 10);
    quickest(&mut large, "drive", 10);
    let compiled = large.native_function_names();
    for name in ["look", "sum_two", "table"] {
        assert!(compiled.iter().any(|known| known == name), "{compiled:?}");
    }
    assert!(!compiled.iter().any(|known| known == "drive"));
    let (few, many) = (
        quickest(&mut small, "drive", 2000),
        quickest(&mut large, "drive", 2000),
    );
    // A copy of the constant at each entry would make this thousands of times slower.
    assert!(
        many < few * 5 + Duration::from_millis(20),
        "10 items {few:?}, 100,000 items {many:?}"
    );
}

#[test]
fn constants_are_shared_by_threads_and_forked_instances() {
    let source = "let T = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10]
let WORDS = [\"a\", \"bb\", \"ccc\"]

fn work(n: Int) -> Int:
    var xs = T
    set xs = list_set(xs, 0, n)
    set xs = list_push(xs, n)
    var sum = 0
    var i = 0
    while i < 2000:
        set sum = sum + T[i % 10] + len(WORDS[i % 3])
        set i = i + 1
    return sum + xs[0] + xs[10]

fn main() -> Int:
    let results = parallel_map(list_range(0, 64), work, 4)
    var sum = 0
    for r in unwrap(results):
        set sum = sum + r
    print(sum)
    print(T)
    return 0
";
    check("threads", source, &["work"]).unwrap();
    let artifact = guion_compiler::compile("fork.gu", source).unwrap();
    let mut prototype = Runtime::new()
        .load_prototype(artifact, sort_support::policy())
        .unwrap();
    prototype.prepare();
    let outputs: Vec<String> = (0..3)
        .map(|_| {
            let mut instance = Runtime::new()
                .fork(&prototype, sort_support::policy())
                .unwrap();
            instance.invoke("main", vec![]).unwrap();
            instance.take_output()
        })
        .collect();
    assert!(outputs.iter().all(|output| *output == outputs[0]));
}
