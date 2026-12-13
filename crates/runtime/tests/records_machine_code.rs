//! Lists of records with a Text, list or Array field, `==` on them, the higher-order operations
//! and sorts over them, record accumulators and results, and building such a list in a loop run
//! in machine code with the interpreter's results, errors, allocation charges and step charges,
//! at the limits too.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::same_tiers;

const RECORDS: &str = "record Person:
    name: Text
    age: Int

record Bag:
    items: List[Int]
    n: Int

record Cells:
    cells: Array[f64]
    n: Int

record Pt:
    x: Int
    y: Int

record Wrap:
    who: Person
    tag: Int

record Holder:
    bag: Bag
    label: Text

";

#[cfg(feature = "jit")]
fn compiled_names(source: &str) -> Vec<String> {
    use guion_runtime::{HostPolicy, Runtime};
    let artifact = guion_compiler::compile("records.gu", source).expect("program compiles");
    let mut runtime = Runtime::new()
        .load(
            artifact,
            HostPolicy {
                instruction_limit: 50_000_000,
                ..HostPolicy::default()
            },
        )
        .expect("loads");
    runtime.invoke("main", vec![]).expect("runs");
    runtime.native_function_names()
}

/// Runs `source` on both tiers (results, errors and limits equal) and checks each of `names` has
/// machine code.
#[cfg(feature = "jit")]
fn check(label: &str, body: &str, names: &[&str]) -> String {
    let source = format!("{RECORDS}{body}");
    if let Ok(dir) = std::env::var("RECORDS_DUMP") {
        let name: String = label.chars().filter(|c| c.is_alphanumeric()).collect();
        std::fs::write(format!("{dir}/{name}.gu"), &source).expect("dump");
    }
    let output =
        same_tiers(label, &source, true).unwrap_or_else(|error| panic!("{label}: {error}"));
    let compiled = compiled_names(&source);
    // `main` builds the lists and calls the rest, so what it calls runs as machine code too.
    for name in names.iter().chain(&["main"]) {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "{label}: {name} has no machine code; compiled: {compiled:?}"
        );
    }
    output
}

#[cfg(feature = "jit")]
#[test]
fn text_field_records_in_lists_and_equality() {
    let output = check(
        "text records",
        "fn builds(n: Int) -> List[Person]:
    var xs: List[Person] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, Person(f\"p{i}\", i % 7))
        set i = i + 1
    return xs

fn same(a: Person, b: Person) -> Bool:
    return a == b

fn differs(a: Person, b: Person) -> Bool:
    return a != b

fn counts_equal(n: Int) -> Int:
    let a = Person(\"ann\", 30)
    var hits = 0
    var i = 0
    while i < n:
        let b = Person(\"ann\", 30 + i % 2)
        if a == b:
            set hits = hits + 1
        set i = i + 1
    return hits

fn main() -> Unit:
    let xs = builds(40)
    print(len(xs))
    print(xs[3].age + len(xs[3].name))
    print(same(xs[1], xs[1]))
    print(same(xs[1], xs[2]))
    print(differs(xs[1], xs[8]))
    print(counts_equal(9))
",
        &["builds", "same", "differs", "counts_equal"],
    );
    assert_eq!(output.lines().next(), Some("40"));
}

#[cfg(feature = "jit")]
#[test]
fn higher_order_operations_over_text_field_records() {
    check(
        "text record higher-order",
        "fn builds(n: Int) -> List[Person]:
    var xs: List[Person] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, Person(f\"p{i}\", i % 7))
        set i = i + 1
    return xs

fn maps(xs: List[Person]) -> List[Int]:
    return map_list(xs, fn(p: Person) -> Int: p.age + len(p.name))

fn filters(xs: List[Person]) -> List[Person]:
    return filter_list(xs, fn(p: Person) -> Bool: p.age > 3)

fn folds(xs: List[Person]) -> Int:
    return fold_list(xs, 0, fn(a: Int, p: Person) -> Int: a + p.age)

fn anys(xs: List[Person]) -> Bool:
    return any_list(xs, fn(p: Person) -> Bool: p.age > 5)

fn alls(xs: List[Person]) -> Bool:
    return all_list(xs, fn(p: Person) -> Bool: p.age >= 0)

fn try_maps(xs: List[Person]) -> Int:
    let rs = try_map_list(xs, fn(p: Person) -> Int: 100 / p.age)
    return len(rs)

fn sorts_by_key(xs: List[Person]) -> List[Person]:
    return sort_by_int_key(xs, fn(p: Person) -> Int: 10 - p.age)

fn sorts_by_comparator(xs: List[Person]) -> List[Person]:
    return sort_by(xs, fn(a: Person, b: Person) -> Int: a.age - b.age)

fn digest(xs: List[Person]) -> Int:
    var total = 0
    for p in xs:
        set total = (total * 31 + p.age * 7 + len(p.name)) % 1000003
    return total

fn sum_of(xs: List[Int]) -> Int:
    return fold_list(xs, 0, fn(a: Int, v: Int) -> Int: (a * 31 + v) % 1000003)

fn main() -> Unit:
    let xs = builds(40)
    print(sum_of(maps(xs)))
    print(len(filters(xs)))
    print(digest(filters(xs)))
    print(folds(xs))
    print(anys(xs))
    print(alls(xs))
    print(try_maps(filters(xs)))
    print(try_maps(xs))
    print(digest(sorts_by_key(xs)))
    print(digest(sorts_by_comparator(xs)))
",
        &[
            "builds",
            "maps",
            "filters",
            "folds",
            "anys",
            "alls",
            "try_maps",
            "sorts_by_key",
            "sorts_by_comparator",
            "digest",
            "sum_of",
        ],
    );
}

#[cfg(feature = "jit")]
#[test]
fn records_with_list_array_and_nested_fields() {
    check(
        "list and array fields",
        "fn bags() -> List[Bag]:
    return [Bag([1, 2], 3), Bag([4], 1), Bag([], 2), Bag([7, 8, 9], 5)]

fn cells() -> List[Cells]:
    return [Cells(array_f64([1.0, 2.0]), 3), Cells(array_f64([5.0]), 1), Cells(array_f64([2.5, 3.5, 4.5]), 2)]

fn holders() -> List[Holder]:
    return [Holder(Bag([1], 2), \"a\"), Holder(Bag([2, 3], 1), \"bb\"), Holder(Bag([], 4), \"c\")]

fn wraps() -> List[Wrap]:
    return [Wrap(Person(\"x\", 4), 1), Wrap(Person(\"yy\", 2), 2), Wrap(Person(\"z\", 9), 3)]

fn maps_bags(xs: List[Bag]) -> List[Int]:
    return map_list(xs, fn(b: Bag) -> Int: len(b.items) + b.n)

fn filters_bags(xs: List[Bag]) -> List[Bag]:
    return filter_list(xs, fn(b: Bag) -> Bool: b.n > 1)

fn folds_bags(xs: List[Bag]) -> Int:
    return fold_list(xs, 0, fn(a: Int, b: Bag) -> Int: a + len(b.items))

fn anys_bags(xs: List[Bag]) -> Bool:
    return any_list(xs, fn(b: Bag) -> Bool: len(b.items) == 0)

fn alls_bags(xs: List[Bag]) -> Bool:
    return all_list(xs, fn(b: Bag) -> Bool: b.n > 0)

fn sorts_bags(xs: List[Bag]) -> List[Bag]:
    return sort_by_int_key(xs, fn(b: Bag) -> Int: b.n)

fn sorts_bags_by(xs: List[Bag]) -> List[Bag]:
    return sort_by(xs, fn(a: Bag, b: Bag) -> Int: b.n - a.n)

fn try_maps_bags(xs: List[Bag]) -> Int:
    return len(try_map_list(xs, fn(b: Bag) -> Int: 10 / (b.n - 1)))

fn maps_cells(xs: List[Cells]) -> List[Int]:
    return map_list(xs, fn(c: Cells) -> Int: array_size(c.cells) + c.n)

fn filters_cells(xs: List[Cells]) -> List[Cells]:
    return filter_list(xs, fn(c: Cells) -> Bool: c.n > 1)

fn folds_cells(xs: List[Cells]) -> Float64:
    return fold_list(xs, 0.0, fn(a: Float64, c: Cells) -> Float64: a + array_sum(c.cells))

fn sorts_cells(xs: List[Cells]) -> List[Cells]:
    return sort_by_int_key(xs, fn(c: Cells) -> Int: c.n)

fn maps_holders(xs: List[Holder]) -> List[Int]:
    return map_list(xs, fn(h: Holder) -> Int: len(h.bag.items) + len(h.label))

fn filters_holders(xs: List[Holder]) -> List[Holder]:
    return filter_list(xs, fn(h: Holder) -> Bool: h.bag.n > 1)

fn maps_wraps(xs: List[Wrap]) -> List[Int]:
    return map_list(xs, fn(w: Wrap) -> Int: w.who.age + len(w.who.name) + w.tag)

fn sorts_wraps(xs: List[Wrap]) -> List[Wrap]:
    return sort_by_int_key(xs, fn(w: Wrap) -> Int: w.who.age)

fn eq_bags(a: Bag, b: Bag) -> Bool:
    return a == b

fn eq_holders(a: Holder, b: Holder) -> Bool:
    return a == b

fn bag_digest(xs: List[Bag]) -> Int:
    var total = 0
    for b in xs:
        set total = (total * 31 + b.n * 7 + len(b.items)) % 1000003
    return total

fn sum_of(xs: List[Int]) -> Int:
    return fold_list(xs, 0, fn(a: Int, v: Int) -> Int: (a * 31 + v) % 1000003)

fn main() -> Unit:
    let bs = bags()
    print(sum_of(maps_bags(bs)))
    print(bag_digest(filters_bags(bs)))
    print(folds_bags(bs))
    print(anys_bags(bs))
    print(alls_bags(bs))
    print(bag_digest(sorts_bags(bs)))
    print(bag_digest(sorts_bags_by(bs)))
    print(try_maps_bags(filters_bags(bs)))
    print(try_maps_bags(bs))
    let cs = cells()
    print(sum_of(maps_cells(cs)))
    print(len(filters_cells(cs)))
    print(folds_cells(cs))
    print(len(sorts_cells(cs)))
    let hs = holders()
    print(sum_of(maps_holders(hs)))
    print(len(filters_holders(hs)))
    let ws = wraps()
    print(sum_of(maps_wraps(ws)))
    print(sorts_wraps(ws)[0].tag)
    print(eq_bags(bs[0], bs[0]))
    print(eq_bags(bs[0], bs[1]))
    print(eq_holders(hs[0], hs[0]))
    print(eq_holders(hs[0], hs[1]))
",
        &[
            "bags",
            "cells",
            "holders",
            "wraps",
            "maps_bags",
            "filters_bags",
            "folds_bags",
            "anys_bags",
            "alls_bags",
            "sorts_bags",
            "sorts_bags_by",
            "try_maps_bags",
            "maps_cells",
            "filters_cells",
            "folds_cells",
            "sorts_cells",
            "maps_holders",
            "filters_holders",
            "maps_wraps",
            "sorts_wraps",
            "eq_bags",
            "eq_holders",
            "bag_digest",
            "sum_of",
        ],
    );
}

#[cfg(feature = "jit")]
#[test]
fn record_accumulators_and_results() {
    check(
        "record results",
        "fn pts() -> List[Pt]:
    return [Pt(3, 4), Pt(1, 2), Pt(2, 0), Pt(5, 5)]

fn people() -> List[Person]:
    return [Person(\"a\", 3), Person(\"bb\", 1), Person(\"ccc\", 2)]

fn fold_pts(xs: List[Pt]) -> Pt:
    return fold_list(xs, Pt(0, 0), fn(a: Pt, p: Pt) -> Pt: Pt(a.x + p.x, a.y + p.y))

fn fold_people(xs: List[Person]) -> Person:
    return fold_list(xs, Person(\"\", 0), fn(a: Person, p: Person) -> Person: Person(a.name + p.name, a.age + p.age))

fn fold_bags(xs: List[Bag]) -> Bag:
    return fold_list(xs, Bag([], 0), fn(a: Bag, b: Bag) -> Bag: Bag(b.items, a.n + b.n))

fn fold_wraps(xs: List[Wrap]) -> Wrap:
    return fold_list(xs, Wrap(Person(\"\", 0), 0), fn(a: Wrap, w: Wrap) -> Wrap: Wrap(w.who, a.tag + w.tag))

fn map_to_pts(xs: List[Pt]) -> List[Pt]:
    return map_list(xs, fn(p: Pt) -> Pt: Pt(p.y, p.x))

fn map_to_people(xs: List[Person]) -> List[Person]:
    return map_list(xs, fn(p: Person) -> Person: Person(p.name + \"!\", p.age * 2))

fn map_to_wraps(xs: List[Person]) -> List[Wrap]:
    return map_list(xs, fn(p: Person) -> Wrap: Wrap(p, p.age))

fn try_map_pts(xs: List[Pt]) -> Int:
    let rs = try_map_list(xs, fn(p: Pt) -> Pt: Pt(100 / p.y, p.x))
    return len(rs)

fn try_map_pts_ok(xs: List[Pt]) -> Int:
    let rs = try_map_list(xs, fn(p: Pt) -> Pt: Pt(100 / (p.y + 1), p.x))
    return len(rs)

fn try_map_people(xs: List[Person]) -> Int:
    let rs = try_map_list(xs, fn(p: Person) -> Person: Person(p.name, 10 / (p.age - 1)))
    return len(rs)

fn sort_pts(xs: List[Pt]) -> List[Pt]:
    return sort_by(xs, fn(a: Pt, b: Pt) -> Int: a.x - b.x)

fn digest_pts(xs: List[Pt]) -> Int:
    var total = 0
    for p in xs:
        set total = (total * 31 + p.x * 7 + p.y) % 1000003
    return total

fn digest_people(xs: List[Person]) -> Int:
    var total = 0
    for p in xs:
        set total = (total * 31 + p.age * 7 + len(p.name)) % 1000003
    return total

fn main() -> Unit:
    let ps = pts()
    let pe = people()
    let f = fold_pts(ps)
    print(f.x * 100 + f.y)
    let g = fold_people(pe)
    print(len(g.name) * 100 + g.age)
    let h = fold_bags([Bag([1], 2), Bag([2, 3], 4)])
    print(len(h.items) * 100 + h.n)
    let w = fold_wraps([Wrap(Person(\"q\", 1), 5), Wrap(Person(\"rr\", 2), 6)])
    print(w.tag * 100 + len(w.who.name))
    print(digest_pts(map_to_pts(ps)))
    print(digest_people(map_to_people(pe)))
    print(len(map_to_wraps(pe)))
    print(try_map_pts_ok(ps))
    print(try_map_pts(ps))
    print(try_map_people(pe))
    print(digest_pts(sort_pts(ps)))
",
        &[
            "pts",
            "people",
            "fold_pts",
            "fold_people",
            "fold_bags",
            "fold_wraps",
            "map_to_pts",
            "map_to_people",
            "map_to_wraps",
            "try_map_pts",
            "try_map_pts_ok",
            "try_map_people",
            "sort_pts",
            "digest_pts",
            "digest_people",
        ],
    );
}

/// Programs that end in an error: both tiers raise the same code, message and trace, and stop at
/// the same limits on the way.
#[cfg(feature = "jit")]
#[test]
fn record_operation_errors_match_the_interpreter() {
    let cases = [
        (
            "map divides by zero",
            "fn f(xs: List[Person]) -> Int:
    return len(map_list(xs, fn(p: Person) -> Int: 10 / p.age))
",
            "R_DIV_ZERO",
        ),
        (
            "filter divides by zero",
            "fn f(xs: List[Person]) -> Int:
    return len(filter_list(xs, fn(p: Person) -> Bool: 10 / p.age > 1))
",
            "R_DIV_ZERO",
        ),
        (
            "fold divides by zero",
            "fn f(xs: List[Person]) -> Int:
    return fold_list(xs, 1, fn(a: Int, p: Person) -> Int: a + 10 / p.age)
",
            "R_DIV_ZERO",
        ),
        (
            "any divides by zero",
            "fn f(xs: List[Person]) -> Bool:
    return any_list(xs, fn(p: Person) -> Bool: 10 / p.age < 0)
",
            "R_DIV_ZERO",
        ),
        (
            "key sort divides by zero",
            "fn f(xs: List[Person]) -> Int:
    return len(sort_by_int_key(xs, fn(p: Person) -> Int: 10 / p.age))
",
            "R_DIV_ZERO",
        ),
        (
            "comparator divides by zero",
            "fn f(xs: List[Person]) -> Int:
    return len(sort_by(xs, fn(a: Person, b: Person) -> Int: 10 / (a.age * b.age)))
",
            "R_DIV_ZERO",
        ),
        (
            "fold record accumulator divides by zero",
            "fn f(xs: List[Person]) -> Int:
    let r = fold_list(xs, Pt(0, 0), fn(a: Pt, p: Person) -> Pt: Pt(a.x + 10 / p.age, a.y))
    return r.x
",
            "R_DIV_ZERO",
        ),
        (
            "map to records divides by zero",
            "fn f(xs: List[Person]) -> Int:
    return len(map_list(xs, fn(p: Person) -> Person: Person(p.name, 10 / p.age)))
",
            "R_DIV_ZERO",
        ),
        (
            "index past the end of a filtered list",
            "fn f(xs: List[Person]) -> Int:
    let ys = filter_list(xs, fn(p: Person) -> Bool: p.age > 100)
    return ys[0].age
",
            "R_INDEX_BOUNDS",
        ),
        (
            "index past the end of a mapped list",
            "fn f(xs: List[Person]) -> Int:
    let ys = map_list(xs, fn(p: Person) -> Person: p)
    return ys[len(ys)].age
",
            "R_INDEX_BOUNDS",
        ),
    ];
    for (label, function, code) in cases {
        let source = format!(
            "{RECORDS}{function}
fn main() -> Unit:
    let xs = [Person(\"a\", 3), Person(\"bb\", 1), Person(\"ccc\", 0), Person(\"dd\", 2)]
    print(f(xs))
"
        );
        match same_tiers(label, &source, true) {
            Err(error) => assert!(error.contains(code), "{label}: {error}"),
            Ok(output) => panic!("{label} should fail with {code}: {output}"),
        }
    }
}

/// A loop that keeps a list of records holding JSON and text.
#[cfg(feature = "jit")]
#[test]
fn a_loop_that_collects_records_that_hold_json() {
    let source = "import \"std:json\"

record Row:
    value: Json
    raw: Text

fn rows(lines: List[Text]) -> Int:
    var objects: List[Row] = []
    var i = 0
    while i < len(lines):
        let parsed = json_parse(lines[i])
        if is_ok(parsed):
            set objects = list_push(objects, Row(unwrap(parsed), lines[i]))
        set i = i + 1
    return len(objects)

fn main() -> Unit:
    print(rows([\"{\\\"a\\\":1}\", \"nope\", \"{\\\"b\\\":[1,2]}\", \"[]\"]))
";
    let output = same_tiers("json rows", source, true).expect("runs");
    assert_eq!(output.trim(), "3");
}

/// A loop that reads a JSONL file into a list of records holding JSON and text.
#[cfg(feature = "jit")]
#[test]
fn a_loop_that_reads_a_file_into_records() {
    use guion_runtime::HostPolicy;
    use sort_support::{run_tier, smallest};
    let dir = std::env::temp_dir().join(format!("guion-records-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("rows.jsonl"),
        "{\"a\":1}\n\n{\"a\":2,\"b\":[1,2]}\n{\"c\":\"x\"}\n{\"d\":1}\n{\"e\":1}\n{\"f\":2}\n{\"g\":3}\n",
    )
    .unwrap();
    let source = format!(
        "import \"std:json\"
import \"std:jsonl\"

record Row:
    value: Json
    raw: Text

fn rows(path: Text) -> Int:
    let got = collect(path)
    if is_ok(got):
        return len(unwrap(got))
    return 0 - 5

fn collect(path: Text) -> Result[List[Row], Text]:
    let opened = jsonl_open(path)
    if not is_ok(opened):
        return Err(\"open\")
    let reader = unwrap(opened)
    var objects: List[Row] = []
    var done = false
    while not done:
        let next = jsonl_next(reader)
        if not is_ok(next):
            return Err(\"next\")
        let maybe = unwrap(next)
        if is_some(maybe):
            let line = unwrap(maybe)
            if text_trim_native(line.raw) != \"\":
                if not is_some(line.value):
                    return Err(\"value\")
                if text_slice(json_stringify(unwrap(line.value)), 0, 1) != \"{{\":
                    return Err(\"object\")
                set objects = list_push(objects, Row(unwrap(line.value), line.raw))
        else:
            set done = true
    let closed = jsonl_close(reader)
    if not is_ok(closed):
        return Err(\"close\")
    return Ok(objects)

fn main() -> Unit:
    print(rows(\"{}\"))
",
        "rows.jsonl"
    );
    let policy = |allocation: Option<u64>| {
        let mut policy = HostPolicy {
            instruction_limit: 50_000_000,
            ..HostPolicy::default()
        }
        .with_file_access(&dir, true, true);
        if let Some(limit) = allocation {
            policy.allocation_limit_bytes = limit as usize;
        }
        policy
    };
    let (machine, calls) = run_tier(true, &source, policy(None));
    let (vm, _) = run_tier(false, &source, policy(None));
    assert_eq!(machine, vm);
    assert_eq!(vm.as_ref().map(|out| out.trim()), Ok("7"));
    assert!(calls > 0);
    let make = |limit: u64| policy(Some(limit));
    let a = smallest(false, &source, &make, 1 << 24);
    let b = smallest(true, &source, &make, 1 << 24);
    assert_eq!(a, b, "smallest allocation limit");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A loop over a list of records that hold arrays and text, with a map built beside it, ending in
/// a record that holds the list.
#[cfg(feature = "jit")]
#[test]
fn a_loop_over_records_that_hold_arrays_and_returns_a_record_of_the_list() {
    check(
        "columns",
        "record Col:
    name: Text
    ints: Array[i64]
    dictionary: List[Text]

record Table:
    columns: List[Col]
    rows: Int

fn col_len(c: Col) -> Int:
    return array_size(c.ints)

fn table(columns: List[Col]) -> Result[Table, Text]:
    var rows = 0
    if len(columns) > 0:
        set rows = col_len(columns[0])
    var seen: Map[Text, Int] = {}
    for column in columns:
        if map_has(seen, column.name):
            return Err(\"duplicate \" + column.name)
        set seen = map_set(seen, column.name, 1)
        if col_len(column) != rows:
            return Err(\"shape \" + column.name)
    return Ok(Table(columns, rows))

fn width(columns: List[Col]) -> Int:
    let made = table(columns)
    if is_ok(made):
        let t = unwrap(made)
        return t.rows
    return 0 - 1

fn make() -> Int:
    let a = Col(\"a\", array_i64([1, 2, 3]), [\"x\"])
    let b = Col(\"b\", array_i64([4, 5, 6]), [])
    let c = Col(\"a\", array_i64([4, 5, 6]), [])
    let d = Col(\"d\", array_i64([4]), [])
    return width([a, b]) * 1000 + width([a, c]) * 100 + width([a, d]) * 10 + width([])

fn main() -> Unit:
    print(make())
",
        &["col_len", "table", "width", "make"],
    );
}

/// A loop that keeps a map of the names it has seen, in a function a machine-code caller calls:
/// the map is the function's own, so it is updated in place and charged as the interpreter charges.
#[cfg(feature = "jit")]
#[test]
fn a_map_a_called_function_builds_in_a_loop_is_updated_in_place() {
    check(
        "map in a called loop",
        "fn names(names: List[Text]) -> Int:
    var seen: Map[Text, Int] = {}
    for name in names:
        if map_has(seen, name):
            return 0 - 1
        set seen = map_set(seen, name, 1)
    return len(names)

fn by_record(people: List[Person]) -> Int:
    var seen: Map[Text, Int] = {}
    for person in people:
        if map_has(seen, person.name):
            return 0 - 1
        set seen = map_set(seen, person.name, person.age)
    return len(people)

fn make() -> Int:
    let a = names([\"a\", \"b\", \"c\", \"d\", \"e\", \"f\"])
    let b = names([\"a\", \"b\", \"a\"])
    let c = by_record([Person(\"x\", 1), Person(\"y\", 2), Person(\"z\", 3)])
    let d = by_record([Person(\"x\", 1), Person(\"x\", 2)])
    return a * 1000 + b * 100 + c * 10 + d

fn main() -> Unit:
    print(make())
",
        &["names", "by_record", "make"],
    );
}

/// The raw batch over records held as values reads each record in place: the function gets a
/// borrowed handle, its Text fields are handed out the same way, and what it keeps, passes on or
/// builds from the record works as on the interpreter. Comparator sorts of both sizes (insertion
/// up to 32 items, merge beyond), key sorts through `sort_by`, closures, calls into other
/// functions and functions that leave values behind are covered at the limits too.
#[cfg(feature = "jit")]
#[test]
fn records_held_as_values_are_read_in_place() {
    check(
        "records read in place",
        "fn builds(n: Int) -> List[Person]:
    var xs: List[Person] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, Person(f\"p{i % 5}\", (i * 7) % 11))
        set i = i + 1
    return xs

fn age_of(p: Person) -> Int:
    return p.age

fn named(xs: List[Person], name: Text) -> Int:
    return len(filter_list(xs, fn(p: Person) -> Bool: p.name == name))

fn kept_in_lists(xs: List[Person]) -> Int:
    return len(filter_list(xs, fn(p: Person) -> Bool: len([p, p]) == 2 and p.age > 4))

fn appended(xs: List[Person]) -> List[Int]:
    return map_list(xs, fn(p: Person) -> Int: len(p.name + \"xy\") + p.age)

fn through_a_call(xs: List[Person]) -> List[Person]:
    return sort_by_int_key(xs, fn(p: Person) -> Int: age_of(p) * 3)

fn by_float(xs: List[Person]) -> List[Person]:
    return sort_by(xs, fn(p: Person) -> Int: 0 - p.age * 2)

fn by_comparator(xs: List[Person]) -> List[Person]:
    return sort_by(xs, fn(a: Person, b: Person) -> Int: (a.age - b.age) * 2 + len(a.name) - len(b.name))

fn by_name_length(xs: List[Person], base: Int) -> List[Person]:
    return sort_by(xs, fn(a: Person, b: Person) -> Int: base + a.age - b.age - base)

fn scaled(xs: List[Person], k: Int) -> Int:
    return fold_list(xs, 0, fn(acc: Int, p: Person) -> Int: (acc + p.age * k) % 1000003)

fn still_held(xs: List[Person]) -> Bool:
    return all_list(xs, fn(p: Person) -> Bool: p == p)

fn try_named(xs: List[Person]) -> Int:
    let rs = try_map_list(xs, fn(p: Person) -> Int: len(p.name) * 10 / (p.age % 3))
    var total = 0
    for r in rs:
        match r:
            Ok(v):
                set total = total + v
            Err(e):
                set total = total + 1000
    return total

fn digest(xs: List[Person]) -> Int:
    var total = 0
    for p in xs:
        set total = (total * 31 + p.age * 7 + len(p.name)) % 1000003
    return total

fn sum_of(xs: List[Int]) -> Int:
    return fold_list(xs, 0, fn(a: Int, v: Int) -> Int: (a * 31 + v) % 1000003)

fn main() -> Unit:
    let small = builds(20)
    let large = builds(70)
    print(named(large, \"p3\"))
    print(kept_in_lists(large))
    print(sum_of(appended(small)))
    print(digest(through_a_call(large)))
    print(digest(by_float(large)))
    print(digest(by_comparator(small)))
    print(digest(by_comparator(large)))
    print(digest(by_name_length(small, 7)))
    print(scaled(large, 3))
    print(still_held(small))
    print(try_named(small))
    print(digest(filter_list(by_comparator(large), fn(p: Person) -> Bool: p.age > 2)))
",
        &[
            "builds",
            "named",
            "kept_in_lists",
            "appended",
            "through_a_call",
            "by_float",
            "by_comparator",
            "by_name_length",
            "scaled",
            "still_held",
            "try_named",
            "digest",
        ],
    );
}

/// A loop that keeps a list of records of scalars live while it allocates (a `List[Text]` beside
/// it) runs in machine code: at a safepoint the list's records are copied into one block and the
/// list carried over them, so nothing is registered again record by record. The kept list is read,
/// filtered, sorted and returned afterwards; two lists share records (a filter's result) and a
/// local names the same list as another.
#[cfg(feature = "jit")]
#[test]
fn scalar_record_lists_live_across_a_loop_safepoint() {
    let source = format!(
        "{RECORDS}fn build(n: Int) -> List[Pt]:
    var xs: List[Pt] = []
    var names: List[Text] = []
    var i = 0
    while i < n:
        set names = list_push(names, f\"p{{i}}\")
        set xs = list_push(xs, Pt(i, len(names)))
        set i = i + 1
    return xs

fn kept_beside(n: Int) -> Int:
    var xs: List[Pt] = []
    var evens: List[Pt] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, Pt(i % 97, i))
        let label = f\"row {{i}}\"
        if i % 500 == 0:
            set evens = filter_list(xs, fn(p: Pt) -> Bool: p.x % 2 == 0)
        set i = i + len(label) - len(label) + 1
    let same = xs
    return len(xs) * 1000 + len(evens) + same[n - 1].y % 1000

fn digest(xs: List[Pt]) -> Int:
    var total = 0
    for p in xs:
        set total = (total * 31 + p.x * 7 + p.y) % 1000003
    return total

fn main() -> Unit:
    let xs = build(6000)
    print(len(xs))
    print(xs[5999].y)
    print(digest(xs))
    print(digest(sort_by_int_key(xs, fn(p: Pt) -> Int: 0 - p.x)))
    print(kept_beside(5000))
"
    );
    let before = guion_runtime::native_safepoint_reclamations();
    let names = compiled_names(&source);
    let reclaimed = guion_runtime::native_safepoint_reclamations() - before;
    for name in ["build", "kept_beside", "main"] {
        assert!(
            names.iter().any(|compiled| compiled == name),
            "{name} has no machine code: {names:?}"
        );
    }
    assert!(reclaimed > 0, "no safepoint retired a handle");
    same_tiers("scalar record list across a safepoint", &source, true)
        .unwrap_or_else(|error| panic!("{error}"));
    // The list carried over has the room the list had, so a push after it is charged as the
    // interpreter charges it.
    let source = format!(
        "{RECORDS}fn build(n: Int) -> List[Pt]:
    var xs: List[Pt] = []
    var names: List[Text] = []
    var i = 0
    while i < n:
        set names = list_push(names, f\"p{{i}}\")
        set xs = list_push(xs, Pt(i, len(names)))
        set i = i + 1
    return xs

fn main() -> Unit:
    for n in [6000, 4097, 5]:
        var xs = build(n)
        set xs = list_push(xs, Pt(1, 2))
        print(len(xs))
"
    );
    same_tiers(
        "a push onto a list carried across a safepoint",
        &source,
        true,
    )
    .unwrap_or_else(|error| panic!("{error}"));
}

/// `print` of a record (of words, held as a value, or with a list field) and of a list of
/// records, and `list_slice` over lists of records, in machine code, with the interpreter's
/// output, errors and charges.
#[cfg(feature = "jit")]
#[test]
fn printing_and_slicing_records() {
    check(
        "print and slice records",
        "fn people(n: Int) -> List[Person]:
    var xs: List[Person] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, Person(f\"p{i}\", i))
        set i = i + 1
    return xs

fn pts(n: Int) -> List[Pt]:
    var xs: List[Pt] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, Pt(i, i * i))
        set i = i + 1
    return xs

fn shows(xs: List[Person], ps: List[Pt]) -> Int:
    print(xs[1])
    print(ps[2])
    print(Bag([1, 2], 3))
    print(Wrap(xs[0], 9))
    print(list_slice(xs, 1, 3))
    print(list_slice(ps, 0, 2))
    let middle = list_slice(ps, 2, 5)
    print(middle[0].y + len(middle))
    let none = list_slice(xs, 2, 2)
    print(len(none))
    print(none)
    return len(list_slice(xs, 0, len(xs)))

fn main() -> Unit:
    let xs = people(6)
    let ps = pts(6)
    print(shows(xs, ps))
    print(xs)
    print(ps)
    print(list_slice(map_list(xs, fn(p: Person) -> Person: Person(p.name + \"!\", p.age)), 4, 6))
",
        &["people", "pts", "shows"],
    );
    check(
        "print lists of scalars, text and rows",
        "fn ints(n: Int) -> List[Int]:
    var xs: List[Int] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, i * i - 3)
        set i = i + 1
    return xs

fn shows_lists(n: Int) -> Int:
    let xs = ints(n)
    print(xs)
    print([0.5, 0.0 - 2.25, 1.0e21, 3.0])
    print([true, false, n > 2])
    print([\"a\", \"b c\", f\"n{n}\", \"\"])
    print(list_slice(xs, 1, 3))
    let empty: List[Int] = []
    print(empty)
    let rows: List[List[Int]] = [[1, 2], [3], []]
    print(rows)
    print([[\"x\"], [\"y\", \"z\"]])
    print([[true], [false, true]])
    print([[1.5], [2.0, 0.25]])
    return len(xs)

fn main() -> Unit:
    print(shows_lists(5))
    print(ints(3))
",
        &["ints", "shows_lists"],
    );
    for (label, call, code) in [
        (
            "slice past the end",
            "list_slice(xs, 2, 9)",
            "R_INDEX_BOUNDS",
        ),
        (
            "slice start after end",
            "list_slice(xs, 3, 1)",
            "R_INDEX_BOUNDS",
        ),
        (
            "slice negative",
            "list_slice(xs, 0 - 1, 1)",
            "R_INDEX_INVALID",
        ),
    ] {
        let source = format!(
            "{RECORDS}fn f(xs: List[Person]) -> Int:
    return len({call})

fn main() -> Unit:
    let xs = [Person(\"a\", 3), Person(\"bb\", 1), Person(\"ccc\", 0)]
    print(f(xs))
"
        );
        match same_tiers(label, &source, true) {
            Err(error) => assert!(error.contains(code), "{label}: {error}"),
            Ok(output) => panic!("{label} should fail with {code}: {output}"),
        }
    }
}

/// A function the interpreter calls with a `List[Record]` argument enters machine code: records
/// of words are registered in the entry's arena, any other record is held as its value.
#[cfg(feature = "jit")]
#[test]
fn the_interpreter_enters_machine_code_with_lists_of_records() {
    use guion_model::{BigInt, Shared, SharedText, Value};
    use guion_runtime::{HostPolicy, Runtime};
    let source = format!(
        "{RECORDS}fn people_total(xs: List[Person]) -> Int:
    var total = 0
    for p in xs:
        set total = total + p.age * 10 + len(p.name)
    let older = filter_list(xs, fn(p: Person) -> Bool: p.age > 1)
    return total * 100 + len(older)

fn pts_total(xs: List[Pt]) -> Int:
    let sorted = sort_by_int_key(xs, fn(p: Pt) -> Int: p.y)
    return sorted[0].x * 1000 + fold_list(xs, 0, fn(a: Int, p: Pt) -> Int: a + p.x * p.y)

fn pts_loop(xs: List[Pt]) -> Int:
    var total = 0
    for p in xs:
        set total = total * 7 + p.x - p.y
    return total

fn people_loop(xs: List[Person]) -> Int:
    var total = 0
    for p in xs:
        set total = total * 7 + len(p.name) + p.age
    return total

fn bags_total(xs: List[Bag]) -> Int:
    var total = 0
    for b in xs:
        set total = total + len(b.items) + b.n
    return total

fn main() -> Unit:
    print(0)
"
    );
    let person = |name: &str, age: i64| {
        Value::Record(
            "Person".into(),
            Shared::new(vec![
                Value::Text(SharedText::from(name)),
                Value::Int(BigInt::from_i64(age)),
            ]),
        )
    };
    let pt = |x: i64, y: i64| {
        Value::Record(
            "Pt".into(),
            Shared::new(vec![
                Value::Int(BigInt::from_i64(x)),
                Value::Int(BigInt::from_i64(y)),
            ]),
        )
    };
    let bag = |items: &[i64], n: i64| {
        Value::Record(
            "Bag".into(),
            Shared::new(vec![
                Value::List(Shared::new(
                    items
                        .iter()
                        .map(|item| Value::Int(BigInt::from_i64(*item)))
                        .collect(),
                )),
                Value::Int(BigInt::from_i64(n)),
            ]),
        )
    };
    // The `_loop` functions and `bags_total` call no function value, so a native call is the
    // entry itself.
    let calls: Vec<(&str, Value)> = vec![
        (
            "people_loop",
            Value::List(Shared::new(vec![person("ann", 3), person("bo", 1)])),
        ),
        (
            "pts_loop",
            Value::List(Shared::new(vec![pt(4, 9), pt(2, 1), pt(7, 5)])),
        ),
        (
            "people_total",
            Value::List(Shared::new(vec![
                person("ann", 3),
                person("bo", 1),
                person("cy", 2),
            ])),
        ),
        (
            "pts_total",
            Value::List(Shared::new(vec![pt(4, 9), pt(2, 1), pt(7, 5)])),
        ),
        (
            "bags_total",
            Value::List(Shared::new(vec![bag(&[1, 2, 3], 4), bag(&[], 5)])),
        ),
        ("people_total", Value::List(Shared::new(Vec::new()))),
    ];
    for (name, argument) in calls {
        let run = |runtime: Runtime| {
            let artifact = guion_compiler::compile("entry.gu", &source).expect("compiles");
            let mut instance = runtime
                .load(
                    artifact,
                    HostPolicy {
                        instruction_limit: 1_000_000,
                        ..HostPolicy::default()
                    },
                )
                .expect("loads");
            let result = instance
                .invoke(name, vec![argument.clone()])
                .map_err(|error| (error.code.to_string(), error.message));
            (result, instance.native_calls())
        };
        let (native, calls) = run(Runtime::new());
        let (vm, _) = run(Runtime::vm_only());
        assert_eq!(native, vm, "{name}");
        assert!(calls > 0, "{name} did not enter machine code");
    }
}

/// A map whose function makes a record of scalars, a fold whose accumulator is one, and a
/// comparator sort over them run as raw calls, with the interpreter's results, errors and
/// charges: an Int past 64 bits in a made record, a fault in the function, short and long sorts.
#[cfg(feature = "jit")]
#[test]
fn records_of_scalars_made_by_maps_folds_and_comparators() {
    check(
        "records of scalars made raw",
        "record Seg:
    a: Pt
    b: Pt

fn pts(n: Int) -> List[Pt]:
    var xs: List[Pt] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, Pt((i * 7919) % 101, i))
        set i = i + 1
    return xs

fn swapped(xs: List[Pt]) -> List[Pt]:
    return map_list(xs, fn(p: Pt) -> Pt: Pt(p.y, p.x + 1))

fn shifted(xs: List[Pt], k: Int) -> List[Pt]:
    return map_list(xs, fn(p: Pt) -> Pt: Pt(p.x + k, p.y - k))

fn segs(xs: List[Pt]) -> List[Seg]:
    return map_list(xs, fn(p: Pt) -> Seg: Seg(p, Pt(p.y, p.x)))

fn from_ints(xs: List[Int]) -> List[Pt]:
    return map_list(xs, fn(n: Int) -> Pt: Pt(n, n * n))

fn faulty(xs: List[Pt]) -> List[Pt]:
    return map_list(xs, fn(p: Pt) -> Pt: Pt(100 / (p.y - 7), p.x))

fn summed(xs: List[Pt]) -> Pt:
    return fold_list(xs, Pt(0, 0), fn(a: Pt, p: Pt) -> Pt: Pt((a.x + p.x) % 1000003, a.y + p.y))

fn summed_ints(xs: List[Int]) -> Pt:
    return fold_list(xs, Pt(1, 0), fn(a: Pt, n: Int) -> Pt: Pt(a.x * 3 % 1009, a.y + n))

fn summed_faulty(xs: List[Pt]) -> Pt:
    return fold_list(xs, Pt(0, 0), fn(a: Pt, p: Pt) -> Pt: Pt(a.x + 10 / (p.y - 9), a.y))

fn ordered(xs: List[Pt]) -> List[Pt]:
    return sort_by(xs, fn(a: Pt, b: Pt) -> Int: a.x - b.x)

fn ordered_by(xs: List[Pt], k: Int) -> List[Pt]:
    return sort_by(xs, fn(a: Pt, b: Pt) -> Int: (b.y % k) - (a.y % k))

fn ordered_faulty(xs: List[Pt]) -> List[Pt]:
    return sort_by(xs, fn(a: Pt, b: Pt) -> Int: a.x / (b.y - 3) - 1)

fn digest(xs: List[Pt]) -> Int:
    var total = 0
    for p in xs:
        set total = (total * 31 + p.x * 7 + p.y) % 1000003
    return total

fn main() -> Unit:
    let short = pts(20)
    let long = pts(300)
    print(digest(swapped(short)))
    print(digest(swapped(long)))
    print(digest(shifted(long, 5)))
    let s = segs(short)
    print(s[3].a.x * 1000 + s[3].b.x)
    print(digest(from_ints([1, 2, 3, 4])))
    print(digest(ordered(short)))
    print(digest(ordered(long)))
    print(digest(ordered_by(long, 13)))
    let f = summed(long)
    print(f.x * 1000 + f.y)
    let g = summed_ints([5, 6, 7])
    print(g.x * 1000 + g.y)
",
        &[
            "pts",
            "swapped",
            "shifted",
            "segs",
            "from_ints",
            "summed",
            "summed_ints",
            "ordered",
            "ordered_by",
        ],
    );
    // A record whose Int no longer fits 64 bits comes back through the interpreter, and the
    // rest of the operation goes on with values.
    let source = format!(
        "{RECORDS}fn pts(n: Int) -> List[Pt]:
    var xs: List[Pt] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, Pt(i, i))
        set i = i + 1
    return xs

fn huge(xs: List[Pt]) -> List[Pt]:
    return map_list(xs, fn(p: Pt) -> Pt: Pt(p.x * 4611686018427387904 * 4, p.y))

fn summed_huge(xs: List[Pt]) -> Pt:
    return fold_list(xs, Pt(4611686018427387904, 0), fn(a: Pt, p: Pt) -> Pt: Pt(a.x * 2, a.y + p.y))

fn swapped(xs: List[Pt]) -> List[Pt]:
    return map_list(xs, fn(p: Pt) -> Pt: Pt(p.y, p.x + 1))

fn main() -> Unit:
    let short = pts(20)
    for n in [300, 20, 1]:
        var grown = swapped(pts(n))
        set grown = list_push(grown, Pt(1, 2))
        print(len(grown))
    let h = huge(short)
    print(h[2].x)
    let b = summed_huge(short)
    print(b.x)
    print(b.y)
"
    );
    let output = same_tiers("records of scalars past 64 bits", &source, true)
        .unwrap_or_else(|error| panic!("{error}"));
    assert!(output.contains("36893488147419103232"), "{output}");
    let pts = "fn pts(n: Int) -> List[Pt]:
    var xs: List[Pt] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, Pt(i, i))
        set i = i + 1
    return xs
";
    for (label, function, call) in [
        (
            "a map that makes records of scalars and faults",
            "fn f(xs: List[Pt]) -> Int:
    return len(map_list(xs, fn(p: Pt) -> Pt: Pt(100 / (p.y - 7), p.x)))
",
            "f(pts(40))",
        ),
        (
            "a fold over records of scalars that faults",
            "fn f(xs: List[Pt]) -> Int:
    return fold_list(xs, Pt(0, 0), fn(a: Pt, p: Pt) -> Pt: Pt(a.x + 10 / (p.y - 9), a.y)).x
",
            "f(pts(40))",
        ),
        (
            "a comparator over records of scalars that faults",
            "fn f(xs: List[Pt]) -> Int:
    return len(sort_by(xs, fn(a: Pt, b: Pt) -> Int: a.x / (b.y - 3) - 1))
",
            "f(pts(40))",
        ),
        (
            "a short comparator sort over records of scalars that faults",
            "fn f(xs: List[Pt]) -> Int:
    return len(sort_by(xs, fn(a: Pt, b: Pt) -> Int: a.x / (b.y - 3) - 1))
",
            "f(pts(8))",
        ),
    ] {
        let source = format!(
            "{RECORDS}{pts}{function}
fn main() -> Unit:
    print({call})
"
        );
        match same_tiers(label, &source, true) {
            Err(error) => assert!(error.contains("R_DIV_ZERO"), "{label}: {error}"),
            Ok(output) => panic!("{label} should fail: {output}"),
        }
    }
}
