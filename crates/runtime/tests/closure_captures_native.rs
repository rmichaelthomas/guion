//! A function that makes a closure capturing text, a list of any kind, a record, an `Array`, an
//! `Option`, a `Result`, a map or another function value has machine code, and the closure runs
//! the same wherever it is called: directly, through a variable and through the batched
//! higher-order operations. Every program is compared with machine code off: output, error code,
//! message and trace, the smallest instruction and allocation limit a run succeeds under, and
//! the run one below it.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{run_tier, same_tiers, smallest, with_allocation};

/// The functions with machine code, and how many times machine code handed a run to the
/// interpreter in the middle of a function (which a closure made or called by the VM would).
fn compiled_with_exits(source: &str) -> (Vec<String>, usize) {
    let mut instance = guion_runtime::Runtime::new()
        .load(sort_support::build_artifact(source), sort_support::policy())
        .expect("loads");
    let _ = instance.invoke("main", vec![]);
    if std::env::var("CAPTURE_TRACE").is_ok() {
        eprintln!("{}", instance.native_deoptimization_sites());
    }
    (
        instance.native_function_names(),
        instance.native_deoptimizations(),
    )
}

/// Runs `source` on both tiers (see `same_tiers`) and checks the functions in `makers` have
/// machine code. Returns the output.
fn check(label: &str, source: &str, makers: &[&str]) -> String {
    let output = same_tiers(label, source, true).unwrap_or_else(|error| error);
    let (names, exits) = compiled_with_exits(source);
    if std::env::var("CAPTURE_TRACE").is_ok() {
        eprintln!("{label}: {exits} exits");
    }
    for maker in makers {
        assert!(
            names.iter().any(|name| name == maker),
            "{label}: `{maker}` has machine code, got {names:?}\n{source}"
        );
    }
    output
}

fn sweep(label: &str, source: &str) {
    let top = smallest(false, source, &with_allocation, 1 << 22);
    for limit in (0..top + 64).step_by(((top / 40) as usize).max(7)) {
        assert_eq!(
            run_tier(true, source, with_allocation(limit)).0,
            run_tier(false, source, with_allocation(limit)).0,
            "{label}: allocation limit {limit}"
        );
    }
}

const RECORDS: &str = "record Person:\n    name: Text\n    age: Int\n\nrecord Bag:\n    items: List[Int]\n    n: Int\n\nrecord Pt:\n    x: Int\n    y: Int\n\nrecord Cells:\n    cells: Array[f64]\n    n: Int\n\n";

#[cfg(feature = "jit")]
#[test]
fn text_captures_run_in_machine_code() {
    let source = "fn m_text(s: Text) -> Int:\n    let f = fn(x: Int) -> Int: x + len(s)\n    return f(1)\n\nfn m_local_text(n: Int) -> Text:\n    let s = \"ab\" + int_to_text(n)\n    let f = fn(x: Int) -> Text: s + int_to_text(x)\n    return f(n)\n\nfn main() -> Unit:\n    print(m_text(\"abc\"))\n    print(m_local_text(7))\n".to_owned();
    let out = check("text", &source, &["m_text", "m_local_text"]);
    assert_eq!(out, "4\nab77\n");
}

#[cfg(feature = "jit")]
#[test]
fn list_captures_of_every_item_kind_run_in_machine_code() {
    let source = format!("{RECORDS}fn m_ints(xs: List[Int]) -> Int:\n    let f = fn(x: Int) -> Int: x + xs[1]\n    return f(1)\n\nfn m_floats(xs: List[Float64]) -> Float64:\n    let f = fn(x: Float64) -> Float64: x + xs[1]\n    return f(1.0)\n\nfn m_bools(xs: List[Bool]) -> Bool:\n    let f = fn(x: Int) -> Bool: xs[x]\n    return f(1)\n\nfn m_texts(xs: List[Text]) -> Text:\n    let f = fn(x: Int) -> Text: xs[x] + \"!\"\n    return f(1)\n\nfn m_rows(xs: List[List[Int]]) -> Int:\n    let f = fn(x: Int) -> Int: xs[x][0]\n    return f(1)\n\nfn m_local_list(n: Int) -> Int:\n    let xs = [n, n * 2, n * 3]\n    let ys = [1.5, 2.5]\n    let f = fn(x: Int) -> Float64: int_to_float(xs[x]) + ys[0]\n    return float_to_int(f(2))\n\nfn m_records(ps: List[Pt]) -> Int:\n    let f = fn(i: Int) -> Int: ps[i].y\n    return f(1)\n\nfn m_text_records(ps: List[Person]) -> Text:\n    let f = fn(i: Int) -> Text: ps[i].name\n    return f(1)\n\nfn main() -> Unit:\n    print(m_ints([1, 2, 3]))\n    print(m_floats([1.0, 2.5]))\n    print(m_bools([true, false]))\n    print(m_texts([\"a\", \"b\"]))\n    print(m_rows([[1], [2, 3]]))\n    print(m_local_list(4))\n    print(m_records([Pt(1, 2), Pt(3, 4)]))\n    print(m_text_records([Person(\"x\", 1), Person(\"y\", 2)]))\n");
    let out = check(
        "lists",
        &source,
        &[
            "m_ints",
            "m_floats",
            "m_bools",
            "m_texts",
            "m_rows",
            "m_local_list",
        ],
    );
    assert_eq!(out, "3\n3.5\nfalse\nb!\n2\n13\n4\ny\n");
}

#[cfg(feature = "jit")]
#[test]
fn record_captures_of_every_shape_run_in_machine_code() {
    let source = format!(
        "{RECORDS}fn m_scalar(p: Pt) -> Int:\n    let f = fn(x: Int) -> Int: x + p.x * p.y\n    return f(1)\n\nfn m_text_field(p: Person) -> Int:\n    let f = fn(x: Int) -> Int: x + p.age + len(p.name)\n    return f(1)\n\nfn m_list_field(b: Bag) -> Int:\n    let f = fn(x: Int) -> Int: x + b.items[1] + b.n\n    return f(1)\n\nfn m_array_field(c: Cells) -> Float64:\n    let f = fn(i: Int) -> Float64: array_get(c.cells, i)\n    return f(1)\n\nfn m_local_record(n: Int) -> Int:\n    let p = Pt(n, n + 1)\n    let f = fn(x: Int) -> Int: x + p.x + p.y\n    return f(1)\n\nfn m_local_bag(n: Int) -> Int:\n    let b = Bag([n, n + 1], n)\n    let f = fn(x: Int) -> Int: x + b.items[0] + b.n\n    return f(1)\n\nfn main() -> Unit:\n    print(m_scalar(Pt(3, 4)))\n    print(m_text_field(Person(\"abc\", 5)))\n    print(m_list_field(Bag([1, 2], 3)))\n    print(m_array_field(Cells(array_f64([1.5, 2.5]), 2)))\n    print(m_local_record(5))\n    print(m_local_bag(5))\n"
    );
    let out = check(
        "records",
        &source,
        &["m_scalar", "m_local_record", "m_local_bag"],
    );
    assert_eq!(out, "13\n9\n6\n2.5\n12\n11\n");
}

#[cfg(feature = "jit")]
#[test]
fn array_option_result_map_and_function_captures_run_in_machine_code() {
    let source = "fn m_array(a: Array[f64]) -> Float64:\n    let f = fn(i: Int) -> Float64: array_get(a, i)\n    return f(2)\n\nfn m_option(o: Option[Int]) -> Int:\n    let f = fn(x: Int) -> Int: x + unwrap(o)\n    return f(1)\n\nfn m_option_list(o: Option[List[Int]]) -> Int:\n    let f = fn(x: Int) -> Int: x + len(unwrap(o))\n    return f(1)\n\nfn m_result(r: Result[Int, Text]) -> Int:\n    let f = fn(x: Int) -> Int: x + unwrap(r)\n    return f(1)\n\nfn m_map(m: Map[Text, Int]) -> Int:\n    let f = fn(k: Text) -> Int: m[k]\n    return f(\"b\")\n\nfn m_local_option(n: Int) -> Int:\n    let o = Some(n)\n    let f = fn(x: Int) -> Int: x + unwrap(o)\n    return f(1)\n\nfn m_local_result(n: Int) -> Int:\n    let r: Result[Int, Text] = Ok(n)\n    let f = fn(x: Int) -> Int: x + unwrap(r)\n    return f(2)\n\nfn double(x: Int) -> Int:\n    return x * 2\n\nfn m_function(g: fn(Int) -> Int) -> Int:\n    let f = fn(x: Int) -> Int: g(x) + 1\n    return f(5)\n\nfn m_closure_in_closure(k: Int) -> Int:\n    let inner = fn(x: Int) -> Int: x + k\n    let outer = fn(x: Int) -> Int: inner(x) * 2\n    return outer(1)\n\nfn main() -> Unit:\n    print(m_array(array_f64([1.0, 2.0, 3.5])))\n    print(m_option(Some(4)))\n    print(m_option_list(Some([1, 2, 3])))\n    print(m_result(Ok(6)))\n    print(m_map({\"a\": 1, \"b\": 2}))\n    print(m_local_option(8))\n    print(m_local_result(8))\n    print(m_function(double))\n    print(m_closure_in_closure(3))\n".to_owned();
    let out = check(
        "others",
        &source,
        &[
            "m_array",
            "m_local_option",
            "m_local_result",
            "m_function",
            "m_closure_in_closure",
        ],
    );
    assert_eq!(out, "3.5\n5\n4\n7\n2\n9\n10\n11\n8\n");
}

#[cfg(feature = "jit")]
#[test]
fn many_mixed_captures_and_the_limit_of_eight() {
    let source = "fn m_mixed(s: Text, xs: List[Int], k: Int, f: Float64, ok: Bool) -> Float64:\n    let g = fn(x: Int) -> Float64: int_to_float(x + k + len(s) + xs[0]) + f\n    if ok:\n        return g(1)\n    return 0.0\n\nfn m_nine(a: Int, b: Int, c: Int, d: Int, e: Int, f: Int, g: Int, h: Int, i: Int) -> Int:\n    let z = fn(x: Int) -> Int: x + a + b + c + d + e + f + g + h + i\n    return z(1)\n\nfn main() -> Unit:\n    print(m_mixed(\"ab\", [5], 1, 0.5, true))\n    print(m_nine(1, 2, 3, 4, 5, 6, 7, 8, 9))\n".to_owned();
    let out = check("mixed", &source, &["m_mixed"]);
    assert_eq!(out, "9.5\n46\n");
}

#[cfg(feature = "jit")]
#[test]
fn captured_closures_work_through_every_batched_operation() {
    let source = format!(
        "{RECORDS}fn batches(xs: List[Int], s: Text, ws: List[Int], p: Pt) -> List[Int]:\n    let mapped = map_list(xs, fn(x: Int) -> Int: x + len(s) + ws[0])\n    let kept = filter_list(xs, fn(x: Int) -> Bool: x > len(ws) + p.x)\n    let total = fold_list(xs, len(s), fn(acc: Int, x: Int) -> Int: acc + x * ws[1] + p.y)\n    let some = any_list(xs, fn(x: Int) -> Bool: x == len(s) + p.x)\n    let every = all_list(xs, fn(x: Int) -> Bool: x < ws[2] * 10)\n    let sorted = sort_by_int_key(xs, fn(x: Int) -> Int: (x - ws[0]) * (x - ws[0]))\n    let cmp = sort_by(xs, fn(a: Int, b: Int) -> Int: (b - a) * ws[1])\n    let tried = try_map_list(xs, fn(x: Int) -> Int: ws[x])\n    var bad = 0\n    for r in tried:\n        if not is_ok(r):\n            set bad = bad + 1\n    var flags = 0\n    if some:\n        set flags = flags + 1\n    if every:\n        set flags = flags + 2\n    return [list_sum(mapped), list_sum(kept), total, flags, sorted[0], cmp[0], bad]\n\nfn main() -> Unit:\n    print(batches([0, 1, 2, 3, 4], \"abc\", [10, 20, 30], Pt(1, 2)))\n"
    );
    let out = check("batches", &source, &["batches"]);
    assert_eq!(out, "[75, 0, 213, 3, 4, 4, 2]\n");
    sweep("batches", &source);
}

#[cfg(feature = "jit")]
#[test]
fn a_closure_held_in_a_variable_and_called_from_machine_code() {
    let source = "fn call_all(f: fn(Int) -> Int, n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + f(i)\n        set i = i + 1\n    return total\n\nfn run(s: Text, xs: List[Int], o: Option[Int]) -> Int:\n    let f = fn(i: Int) -> Int: len(s) + xs[i % len(xs)] + unwrap(o)\n    return call_all(f, 10)\n\nfn main() -> Unit:\n    print(run(\"abc\", [1, 2, 3], Some(2)))\n".to_owned();
    let out = check("through a variable", &source, &["run", "call_all"]);
    assert_eq!(out, "69\n");
}

#[cfg(feature = "jit")]
#[test]
fn a_captured_list_that_the_function_changes_afterwards_stays_as_it_was() {
    let source = "fn run(n: Int) -> Int:\n    var xs = [1, 2, 3]\n    let f = fn(i: Int) -> Int: xs[i] + len(xs)\n    set xs = list_push(xs, n)\n    set xs = list_push(xs, n + 1)\n    return f(0) * 100 + len(xs) * 10 + f(2)\n\nfn run_text(n: Int) -> Text:\n    var s = \"a\"\n    let f = fn() -> Text: s\n    set s = s + int_to_text(n)\n    return f() + \"|\" + s\n\nfn run_copy(n: Int) -> Int:\n    let xs = [1, 2, 3]\n    let f = fn(i: Int) -> Int: len(list_push(xs, i)) + xs[0]\n    let ys = list_push(xs, n)\n    return f(1) + len(ys) + len(xs)\n\nfn main() -> Unit:\n    print(run(9))\n    print(run_text(5))\n    print(run_copy(7))\n".to_owned();
    let out = check("mutation after capture", &source, &[]);
    assert_eq!(out, "456\na|a5\n12\n");
    sweep("mutation after capture", &source);
}

#[cfg(feature = "jit")]
#[test]
fn large_captured_values_are_charged_as_on_the_interpreter() {
    let source = "fn build(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    return xs\n\nfn run(n: Int) -> Int:\n    let xs = build(n)\n    let s = \"x\" + \"y\"\n    let f = fn(i: Int) -> Int: xs[i] + len(s)\n    var total = 0\n    var i = 0\n    while i < 40:\n        set total = total + f(i)\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(run(3000))\n".to_owned();
    let out = check("large", &source, &["run"]);
    assert_eq!(out, "860\n");
    sweep("large", &source);
}

#[cfg(feature = "jit")]
#[test]
fn errors_inside_a_closure_keep_code_message_and_trace() {
    let source = "fn run(xs: List[Int], s: Text) -> Int:\n    let f = fn(i: Int) -> Int: xs[i] + len(s)\n    return f(1) + f(7)\n\nfn main() -> Unit:\n    print(run([1, 2, 3], \"ab\"))\n".to_owned();
    let out = check("error in closure", &source, &["run"]);
    assert!(out.starts_with("R_"), "{out}");
    let source = "fn run(xs: List[Int], d: Int) -> Int:\n    return len(map_list(xs, fn(x: Int) -> Int: 10 / (x - d)))\n\nfn main() -> Unit:\n    print(run([1, 2, 3], 2))\n".to_owned();
    let out = check("error in batched closure", &source, &["run"]);
    assert!(out.starts_with("R_"), "{out}");
}

#[cfg(feature = "jit")]
#[test]
fn containers_built_in_machine_code_are_captured_whole() {
    let source = format!(
        "{RECORDS}fn m_option_list(n: Int) -> Int:\n    let o = Some([n, n + 1, n + 2])\n    let f = fn(x: Int) -> Int: x + len(unwrap(o)) + unwrap(o)[1]\n    return f(1)\n\nfn m_result_rows(n: Int) -> Int:\n    let r: Result[List[List[Int]], Text] = Ok([[n], [n, n]])\n    let f = fn(x: Int) -> Int: x + len(unwrap(r)[1])\n    return f(1)\n\nfn m_option_record(n: Int) -> Int:\n    let o = Some(Pt(n, n + 1))\n    let f = fn(x: Int) -> Int: x + unwrap(o).y\n    return f(1)\n\nfn m_rows(n: Int) -> Int:\n    let rows = [[n, 1], [2]]\n    let words = [\"a\", \"bc\"]\n    let f = fn(x: Int) -> Int: x + rows[0][0] + len(words[1])\n    return f(1)\n\nfn m_record_list(n: Int) -> Int:\n    let ps = [Pt(n, 1), Pt(2, n)]\n    let f = fn(i: Int) -> Int: ps[i].x + ps[i].y\n    return f(0) + f(1)\n\nfn main() -> Unit:\n    print(m_option_list(5))\n    print(m_result_rows(5))\n    print(m_option_record(5))\n    print(m_rows(5))\n    print(m_record_list(5))\n"
    );
    let out = check(
        "containers",
        &source,
        &[
            "m_option_list",
            "m_result_rows",
            "m_option_record",
            "m_rows",
            "m_record_list",
        ],
    );
    assert_eq!(out, "10\n3\n7\n8\n13\n");
}
