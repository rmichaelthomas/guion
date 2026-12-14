//! Operations and functions that run in machine code with the interpreter's results:
//! `merge_sorted_by_int_key`, `parallel_map` and `try_parallel_map` called from machine code, a
//! list of records read out of a record field, closures with many captures or with captured
//! options, results and lists of records, and updates decided at run time from who holds the
//! list or array. Every program gives the same output, error, message and trace with machine
//! code on and off, and stops at the same instruction and allocation limits.

#![cfg(feature = "jit")]

mod sort_support;

use guion_runtime::Runtime;
use sort_support::{build_artifact, policy, same_tiers};

fn check(label: &str, source: &str, expected: &str) {
    let output = same_tiers(label, source, true).unwrap_or_else(|e| panic!("{label}: {e}"));
    assert_eq!(output, expected, "{label}");
}

fn check_error(label: &str, source: &str, expected: &str) {
    let error = same_tiers(label, source, true).expect_err(label);
    assert_eq!(error, expected, "{label}");
}

fn native_names(source: &str) -> Vec<String> {
    let mut instance = Runtime::new()
        .load(build_artifact(source), policy())
        .expect("artifact loads");
    instance.invoke("main", vec![]).ok();
    instance.native_function_names()
}

fn assert_native(source: &str, name: &str) {
    assert!(
        native_names(source).contains(&name.to_owned()),
        "{name} should have machine code\n{source}"
    );
}

// merge_sorted_by_int_key -----------------------------------------------------------------------

const MERGE: &str = "fn negate(x: Int) -> Int:\n    return 0 - x\n\nfn merged(rows: List[List[Int]]) -> List[Int]:\n    return merge_sorted_by_int_key(rows, negate)\n\nfn main() -> Unit:\n    print(merged([[3, 1], [2], [], [9, 5, 4]]))\n    print(len(merged([[7, 6, 5], [8, 1]])))\n";

#[test]
fn merge_sorted_by_int_key_runs_in_machine_code() {
    check("merge", MERGE, "[9, 5, 4, 3, 2, 1]\n5\n");
    assert_native(MERGE, "merged");
}

#[test]
fn merge_sorted_by_int_key_over_text_floats_and_closures_matches() {
    check(
        "text rows",
        "fn size(t: Text) -> Int:\n    return len(t)\n\nfn merged(rows: List[List[Text]]) -> List[Text]:\n    return merge_sorted_by_int_key(rows, size)\n\nfn main() -> Unit:\n    print(merged([[\"a\", \"bbb\"], [\"cc\", \"dddd\"]]))\n",
        "[a, cc, bbb, dddd]\n",
    );
    check(
        "float rows, function value",
        "fn whole(x: Float64) -> Int:\n    return float_to_int(x)\n\nfn merged(rows: List[List[Float64]], key: fn(Float64) -> Int) -> List[Float64]:\n    return merge_sorted_by_int_key(rows, key)\n\nfn main() -> Unit:\n    print(merged([[1.5, 3.25], [2.0]], whole))\n",
        "[1.5, 2, 3.25]\n",
    );
    check(
        "rows built in the function",
        "fn ident(x: Int) -> Int:\n    return x\n\nfn merged(n: Int) -> Int:\n    var rows: List[List[Int]] = []\n    var i = 0\n    while i < n:\n        set rows = list_push(rows, [i, i + n, i + 2 * n])\n        set i = i + 1\n    let out = merge_sorted_by_int_key(rows, ident)\n    return out[len(out) - 1] + len(out)\n\nfn main() -> Unit:\n    print(merged(30))\n",
        "179\n",
    );
}

#[test]
fn merge_sorted_by_int_key_errors_match() {
    check_error(
        "unsorted feed",
        "fn ident(x: Int) -> Int:\n    return x\n\nfn merged(rows: List[List[Int]]) -> List[Int]:\n    return merge_sorted_by_int_key(rows, ident)\n\nfn main() -> Unit:\n    print(merged([[1, 2], [5, 3]]))\n",
        "R_SORT_ORDER: merge_sorted_by_int_key feeds must already be sorted by key",
    );
    check_error(
        "key fails",
        "fn inverse(x: Int) -> Int:\n    return 100 / x\n\nfn merged(rows: List[List[Int]]) -> List[Int]:\n    return merge_sorted_by_int_key(rows, inverse)\n\nfn main() -> Unit:\n    print(merged([[5, 4], [0]]))\n",
        "R_DIV_ZERO: integer division by zero",
    );
}

// parallel_map and try_parallel_map ----------------------------------------------------------------

const PARALLEL: &str = "import \"std:process\"\n\nfn double(x: Int) -> Int:\n    return x * 2\n\nfn calls_parallel_map(xs: List[Int]) -> Int:\n    let r = parallel_map(xs, double, 2)\n    return len(unwrap(r))\n\nfn calls_try_parallel_map(xs: List[Int]) -> Int:\n    let rs = try_parallel_map(xs, double, Workers(at_once=2, each_ms=0, all_ms=0))\n    return len(rs)\n\nfn main() -> Unit:\n    print(calls_parallel_map([1, 2, 3]))\n    print(calls_try_parallel_map([1, 2, 3, 4]))\n";

#[test]
fn parallel_map_and_try_parallel_map_run_from_machine_code() {
    check("parallel", PARALLEL, "3\n4\n");
    let names = native_names(PARALLEL);
    for name in ["calls_parallel_map", "calls_try_parallel_map", "double"] {
        assert!(names.contains(&name.to_owned()), "{name}: {names:?}");
    }
}

#[test]
fn parallel_results_and_failures_match() {
    check(
        "values and a sum",
        "import \"std:process\"\n\nfn square(x: Int) -> Int:\n    return x * x\n\nfn total(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    let r = parallel_map(xs, square, 3)\n    let ys = unwrap(r)\n    var t = 0\n    for y in ys:\n        set t = t + y\n    return t\n\nfn main() -> Unit:\n    print(total(40))\n",
        "20540\n",
    );
    check(
        "a failing item gives an Err",
        "import \"std:process\"\n\nfn inverse(x: Int) -> Int:\n    return 100 / x\n\nfn run(xs: List[Int]) -> Bool:\n    let r = parallel_map(xs, inverse, 2)\n    return is_ok(r)\n\nfn main() -> Unit:\n    print(run([1, 2, 4]))\n    print(run([1, 0, 4]))\n",
        "true\nfalse\n",
    );
    check(
        "per-item results",
        "import \"std:process\"\n\nfn inverse(x: Int) -> Int:\n    return 100 / x\n\nfn oks(xs: List[Int]) -> Int:\n    let rs = try_parallel_map(xs, inverse, Workers(at_once=3, each_ms=0, all_ms=0))\n    var n = 0\n    for r in rs:\n        if is_ok(r):\n            set n = n + unwrap(r)\n    return n\n\nfn main() -> Unit:\n    print(oks([1, 0, 4, 5, 0]))\n",
        "145\n",
    );
    check(
        "a closure and text results",
        "import \"std:process\"\n\nfn run(xs: List[Int], tag: Text) -> Int:\n    let f = fn(x: Int) -> Text: f\"{tag}{x}\"\n    let r = parallel_map(xs, f, 2)\n    var n = 0\n    for t in unwrap(r):\n        set n = n + len(t)\n    return n\n\nfn main() -> Unit:\n    print(run([1, 22, 333], \"ab\"))\n",
        "12\n",
    );
    check_error(
        "worker limit above the project's",
        "import \"std:process\"\n\nfn double(x: Int) -> Int:\n    return x * 2\n\nfn run(xs: List[Int]) -> Int:\n    return len(unwrap(parallel_map(xs, double, 64)))\n\nfn main() -> Unit:\n    print(run([1, 2]))\n",
        "R_PARALLEL_LIMIT: worker limit 64 is above this project's limit of 4\n  raise it in guion.toml:   [runtime] max_parallelism = 64",
    );
}

// A list of records read from a record field -------------------------------------------------------

const FIELD: &str = "record Point:\n    x: Int\n    y: Int\n\nrecord Cloud:\n    points: List[Point]\n    label: Text\n\nfn record_list_field_read(c: Cloud) -> Int:\n    var total = 0\n    var i = 0\n    while i < len(c.points):\n        set total = total + c.points[i].x\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    var pts: List[Point] = []\n    var i = 0\n    while i < 60:\n        set pts = list_push(pts, Point(i, i * 2))\n        set i = i + 1\n    print(record_list_field_read(Cloud(pts, \"c\")))\n    print(record_list_field_read(Cloud([], \"e\")))\n";

#[test]
fn a_list_of_records_read_from_a_field_is_shared_in_machine_code() {
    check("field read", FIELD, "1770\n0\n");
    assert_native(FIELD, "record_list_field_read");
}

#[test]
fn a_list_read_from_a_field_and_updated_is_copied_as_the_interpreter_copies_it() {
    // Pushing records onto a list read from a field stays on the interpreter (an update of a
    // list of records is not decided at run time in machine code); both tiers must agree.
    let output = same_tiers(
        "push and set on a field's list",
        "record Point:\n    x: Int\n    y: Int\n\nrecord Cloud:\n    points: List[Point]\n    label: Text\n\nfn grow(c: Cloud, n: Int) -> Int:\n    var ps = c.points\n    var i = 0\n    while i < n:\n        set ps = list_push(ps, Point(i, i))\n        set i = i + 1\n    set ps = list_set(ps, 0, Point(99, 99))\n    return len(ps) * 1000 + len(c.points) * 100 + c.points[0].x + ps[0].x\n\nfn main() -> Unit:\n    let c = Cloud([Point(1, 2), Point(3, 4)], \"c\")\n    print(grow(c, 5))\n    print(c.points)\n",
        false,
    )
    .unwrap();
    assert_eq!(output, "7300\n[Point(1, 2), Point(3, 4)]\n");
    check(
        "results and text records in fields",
        "record Named:\n    name: Text\n    n: Int\n\nrecord Box:\n    items: List[Named]\n    outcomes: List[Result[Int, Text]]\n\nfn read(b: Box) -> Int:\n    var t = 0\n    for it in b.items:\n        set t = t + len(it.name) + it.n\n    var i = 0\n    while i < len(b.outcomes):\n        if is_ok(b.outcomes[i]):\n            set t = t + unwrap(b.outcomes[i])\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(read(Box([Named(\"ab\", 1), Named(\"cde\", 2)], [Ok(10), Err(\"no\"), Ok(5)])))\n",
        "23\n",
    );
    check(
        "many records, each field read many times",
        "record Point:\n    x: Int\n    y: Int\n\nrecord Cloud:\n    points: List[Point]\n    label: Text\n\nfn sum(cs: List[Cloud]) -> Int:\n    var t = 0\n    for c in cs:\n        var i = 0\n        while i < len(c.points):\n            set t = t + c.points[i].y\n            set i = i + 1\n    return t\n\nfn main() -> Unit:\n    var cs: List[Cloud] = []\n    var k = 0\n    while k < 40:\n        set cs = list_push(cs, Cloud([Point(k, k), Point(1, 2), Point(k, 3)], \"c\"))\n        set k = k + 1\n    print(sum(cs))\n",
        "980\n",
    );
    let nested = "record Inner:\n    a: Int\n    b: Float64\n\nrecord P:\n    i: Inner\n    ok: Bool\n\nrecord Box:\n    ps: List[P]\n    n: Int\n\nfn total(b: Box) -> Float64:\n    var t = 0.0\n    for p in b.ps:\n        if p.ok:\n            set t = t + p.i.b + int_to_float(p.i.a)\n    return t\n\nfn main() -> Unit:\n    var ps: List[P] = []\n    var k = 0\n    while k < 30:\n        set ps = list_push(ps, P(Inner(k, 0.5), k % 3 != 0))\n        set k = k + 1\n    let b = Box(ps, 1)\n    var s = 0.0\n    var r = 0\n    while r < 20:\n        set s = s + total(b)\n        set r = r + 1\n    print(s)\n";
    let output = same_tiers("records of nested records in a field", nested, true).unwrap();
    assert_eq!(output, "6200\n");
    assert_native(nested, "total");
}

// Closures with many captures, and captures of options, results and lists of records -----------

#[test]
fn a_closure_with_more_than_eight_captures_is_called_in_machine_code() {
    let source = "fn run(k: Int) -> Int:\n    let a = 1\n    let b = 2\n    let c = 3\n    let d = 4\n    let e = 5\n    let f = 6\n    let g = 7\n    let h = 8\n    let i = 9\n    let j = 10\n    let xs = [1, 2, 3]\n    let add = fn(x: Int) -> Int: x + a + b + c + d + e + f + g + h + i + j + len(xs)\n    var t = 0\n    var n = 0\n    while n < k:\n        set t = t + add(n)\n        set n = n + 1\n    return t\n\nfn main() -> Unit:\n    print(run(50))\n    print(run(2))\n";
    check("eleven captures", source, "4125\n117\n");
    assert_native(source, "run");
}

#[test]
fn closures_capturing_options_results_and_record_lists_are_called_in_machine_code() {
    check(
        "Option[List]",
        "fn run(k: Int, o: Option[List[Int]]) -> Int:\n    let f = fn(x: Int) -> Int: x + len(unwrap(o))\n    var t = 0\n    var i = 0\n    while i < k:\n        set t = t + f(i)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(run(20, Some([1, 2, 3])))\n",
        "250\n",
    );
    check(
        "Result[List]",
        "fn run(k: Int, r: Result[List[Text], Text]) -> Int:\n    let f = fn(x: Int) -> Int: x * len(unwrap(r))\n    var t = 0\n    var i = 0\n    while i < k:\n        set t = t + f(i)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(run(10, Ok([\"a\", \"b\"])))\n",
        "90\n",
    );
    check(
        "List of text records",
        "record Named:\n    name: Text\n    n: Int\n\nfn run(k: Int, rs: List[Named]) -> Int:\n    let f = fn(x: Int) -> Int: x + len(rs[x % len(rs)].name) + rs[0].n\n    var t = 0\n    var i = 0\n    while i < k:\n        set t = t + f(i)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(run(12, [Named(\"ab\", 1), Named(\"cde\", 2)]))\n",
        "108\n",
    );
    check(
        "captured rows",
        "fn run(k: Int, rows: List[List[Int]]) -> Int:\n    let f = fn(x: Int) -> Int: x + len(rows[x % len(rows)])\n    var t = 0\n    var i = 0\n    while i < k:\n        set t = t + f(i)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(run(9, [[1], [2, 3], [4, 5, 6]]))\n",
        "54\n",
    );
}

// Functions that decide their updates at run time, called through function values -------------

#[test]
fn an_update_decided_at_run_time_through_a_function_value_matches() {
    check(
        "a held list is copied",
        "fn grow(xs: List[Int], n: Int) -> List[Int]:\n    return list_push(xs, n)\n\nfn run(k: Int) -> Int:\n    let f = grow\n    var acc: List[Int] = []\n    var i = 0\n    while i < k:\n        set acc = f(acc, i)\n        set i = i + 1\n    return len(acc) + acc[k - 1]\n\nfn main() -> Unit:\n    print(run(40))\n",
        "79\n",
    );
    check(
        "a fresh list is updated in place",
        "fn fresh(n: Int) -> List[Int]:\n    return [n, n]\n\nfn grow(xs: List[Int], n: Int) -> List[Int]:\n    return list_push(xs, n)\n\nfn run(k: Int) -> Int:\n    let f = grow\n    var t = 0\n    var i = 0\n    while i < k:\n        set t = t + len(f(fresh(i), i))\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(run(30))\n",
        "90\n",
    );
    check(
        "a closure over a list in a batch",
        "fn run(base: List[Int]) -> Int:\n    let f = fn(x: Int) -> Int: len(list_push(base, x))\n    let ys = map_list([1, 2, 3, 4], f)\n    return ys[0] + ys[3] + len(base)\n\nfn main() -> Unit:\n    print(run([5, 6]))\n",
        "8\n",
    );
    check(
        "an array copied from a parameter, through a value",
        "fn bump(a: Array[f64]) -> Array[f64]:\n    var b = a\n    set b = array_add_scalar(b, 1.0)\n    return b\n\nfn run(k: Int) -> Float64:\n    let f = bump\n    var a = array_f64([1.0, 2.0])\n    var i = 0\n    while i < k:\n        set a = f(a)\n        set i = i + 1\n    return array_sum(a) + array_sum(f(array_f64([0.5])))\n\nfn main() -> Unit:\n    print(run(10))\n",
        "24.5\n",
    );
}

// Calls through function values reach only functions of the value's type ------------------------

const VALUE_TYPED: &str = "fn double(x: Int) -> Int:\n    return x * 2\n\nfn apply_all(f: fn(Int) -> Int, n: Int) -> List[Text]:\n    var out: List[Text] = []\n    var i = 0\n    while i < n:\n        set out = list_push(out, int_to_text(f(i)))\n        set i = i + 1\n    return out\n\nfn size(t: Text) -> Int:\n    return len(apply_all(double, len(t)))\n\nfn main() -> Unit:\n    let g = size\n    print(apply_all(double, 4))\n    print(g(\"abc\"))\n";

#[test]
fn a_call_through_a_function_value_reaches_only_functions_of_its_type() {
    // `size` is made into a value and calls `apply_all`, but it is not a `fn(Int) -> Int`, so the
    // call through `f` cannot reach it: `apply_all` is not recursive and its loop that allocates
    // runs in machine code.
    check("typed function values", VALUE_TYPED, "[0, 2, 4, 6]\n3\n");
    assert_native(VALUE_TYPED, "apply_all");
    assert_native(VALUE_TYPED, "size");
}

#[test]
fn recursion_through_a_function_value_of_the_same_type_is_still_found() {
    // `step` is a `fn(Int) -> Int` value that calls `apply`, which calls a `fn(Int) -> Int` value:
    // recursion through the value, which the depth limit stops as the interpreter does.
    let source = "fn apply(f: fn(Int) -> Int, x: Int) -> Int:\n    var out: List[Text] = []\n    set out = list_push(out, int_to_text(x))\n    return f(x) + len(out)\n\nfn step(x: Int) -> Int:\n    if x <= 0:\n        return 0\n    return apply(step, x - 1)\n\nfn main() -> Unit:\n    print(apply(step, 20))\n    print(apply(step, 100000))\n";
    check_error(
        "recursion through a value",
        source,
        "R_CALL_DEPTH: call depth exceeds 128",
    );
    check(
        "within the limit",
        "fn apply(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(x) + 1\n\nfn step(x: Int) -> Int:\n    if x <= 0:\n        return 0\n    return apply(step, x - 1)\n\nfn main() -> Unit:\n    print(apply(step, 20))\n",
        "21\n",
    );
}

// Pushes to a list local decided at run time -----------------------------------------------------

const KEPT: &str = "fn same(xs: List[Int]) -> List[Int]:\n    return xs\n\nfn run(k: Int) -> Int:\n    var ys: List[Int] = [1, 2, 3]\n    let zs = same(ys)\n    set ys = list_push(ys, k)\n    set ys = list_push(ys, k + 1)\n    return len(ys) * 100 + len(zs) * 10 + zs[2]\n\nfn main() -> Unit:\n    print(run(20))\n";

const FIELD_PUSH: &str = "record Cloud:\n    points: List[Int]\n    flags: List[Bool]\n\nfn grow(c: Cloud, p: Int) -> Int:\n    var ps = c.points\n    set ps = list_push(ps, p)\n    set ps = list_push(ps, p + 1)\n    var fs = c.flags\n    set fs = list_push(fs, true)\n    return len(ps) * 100 + len(c.points) * 10 + len(fs) + len(c.flags)\n\nfn main() -> Unit:\n    let c = Cloud([1, 2], [false])\n    print(grow(c, 5))\n    print(c.points)\n";

#[test]
fn a_push_after_handing_the_list_to_a_call_that_returns_it_is_decided_at_run_time() {
    check("kept result", KEPT, "533\n");
    assert_native(KEPT, "run");
    // The same pushes, ending in an error: both tiers stop at the same allocation and
    // instruction limits all the way through, so the copies are charged alike.
    check_error(
        "kept result, then an error",
        &KEPT.replace("zs[2]", "zs[2] / (k - 20)"),
        "R_DIV_ZERO: integer division by zero",
    );
    // A list nothing else holds is pushed to in place.
    let alone = "fn same(xs: List[Int]) -> List[Int]:\n    return xs\n\nfn run(k: Int) -> Int:\n    var ys: List[Int] = [1, 2, 3]\n    let n = len(same(ys))\n    set ys = list_push(ys, k)\n    return len(ys) * 10 + n + 1 / (k - 20)\n\nfn main() -> Unit:\n    print(run(20))\n";
    check_error("not kept", alone, "R_DIV_ZERO: integer division by zero");
}

#[test]
fn a_push_to_a_list_read_from_a_record_field_copies_as_the_interpreter_does() {
    check("field pushes", FIELD_PUSH, "423\n[1, 2]\n");
    assert_native(FIELD_PUSH, "grow");
    check_error(
        "field pushes, then an error",
        &FIELD_PUSH.replace("+ len(c.flags)", "+ len(c.flags) / (p - 5)"),
        "R_DIV_ZERO: integer division by zero",
    );
}

#[test]
fn a_push_in_a_loop_to_a_list_another_name_holds_still_matches() {
    // Copies made in a loop would be kept until the call returns: the interpreter runs it.
    let source = "fn same(xs: List[Int]) -> List[Int]:\n    return xs\n\nfn run(k: Int) -> Int:\n    var ys: List[Int] = []\n    var s = 0\n    var i = 0\n    while i < k:\n        set ys = list_push(ys, i)\n        let zs = same(ys)\n        set s = s + len(zs)\n        set i = i + 1\n    return s + len(ys)\n\nfn main() -> Unit:\n    print(run(20))\n";
    let output = same_tiers("kept in a loop", source, false).unwrap();
    assert_eq!(output, "230\n");
}

// In-place array kernels on arrays read from list items and from records a local holds ------------

const HELD_ARRAYS: &str = "record Box:\n    a: Array[f64]\n    n: Int\n\nfn first_neg(rows: List[Array[f64]], k: Int) -> Float64:\n    var b = rows[0]\n    var i = 0\n    while i < k:\n        set b = array_neg(b)\n        set b = array_add_scalar(b, 1.0)\n        set i = i + 1\n    return array_sum(b) * 100.0 + array_sum(rows[0])\n\nfn local_rec(k: Int) -> Float64:\n    let r = Box(array_f64([1.0, 2.0]), k)\n    var b = r.a\n    set b = array_neg(b)\n    set b = array_mul_scalar(b, 3.0)\n    return array_sum(b) + array_sum(r.a)\n\nfn built(k: Int) -> Float64:\n    var rows: List[Array[f64]] = []\n    set rows = list_push(rows, array_f64([1.0, 2.0, 3.0]))\n    set rows = list_push(rows, array_f64([4.0]))\n    var b = rows[1]\n    set b = array_add_scalar(b, 1.0)\n    let boxes = [Box(array_f64([5.0]), 1)]\n    var c = boxes[0].a\n    set c = array_neg(c)\n    return array_sum(b) + array_sum(rows[1]) * 10.0 + array_sum(c) + array_sum(boxes[0].a) * 100.0 + int_to_float(k)\n\nfn main() -> Unit:\n    print(first_neg([array_f64([1.0, 2.0])], 3))\n    print(local_rec(3))\n    print(built(1))\n";

#[test]
fn an_in_place_kernel_on_an_array_read_from_a_list_item_or_a_held_record_copies_as_the_interpreter_does(
) {
    check("held arrays", HELD_ARRAYS, "-97\n-6\n541\n");
    for name in ["first_neg", "local_rec", "built"] {
        assert_native(HELD_ARRAYS, name);
    }
    check_error(
        "held arrays, then an error",
        &HELD_ARRAYS.replace("+ int_to_float(k)", "+ int_to_float(1 / (k - 1))"),
        "R_DIV_ZERO: integer division by zero",
    );
    // A container replaced in a loop may let go of the array before the update: the interpreter
    // runs that, and both tiers agree.
    let replaced = "fn run(k: Int) -> Float64:\n    var t = 0.0\n    var i = 0\n    while i < k:\n        let rows = [array_f64([1.0, int_to_float(i)])]\n        var b = rows[0]\n        set b = array_neg(b)\n        set t = t + array_sum(b) + array_sum(rows[0])\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(run(4))\n";
    let output = same_tiers("container in a loop", replaced, false).unwrap();
    assert_eq!(output, "0\n");
}

// A list updated in place and also handed to a call --------------------------------------------

const HANDED: &str = "fn grow(xs: List[Int], n: Int) -> List[Int]:\n    return list_push(xs, n)\n\nfn total(xs: List[Int]) -> Int:\n    var t = 0\n    for x in xs:\n        set t = t + x\n    return t\n\nfn run(k: Int) -> Int:\n    var ys: List[Int] = []\n    var s = 0\n    var i = 0\n    while i < k:\n        set ys = list_push(ys, i)\n        let zs = grow(ys, i)\n        set s = s + len(zs) + total(ys)\n        set i = i + 1\n    set ys = grow(ys, 7)\n    return s + len(ys)\n\nfn main() -> Unit:\n    print(run(30))\n";

#[test]
fn a_list_updated_in_place_and_handed_to_a_call_is_tracked() {
    check("handed to a call", HANDED, "5021\n");
    assert_native(HANDED, "run");
}

// An in-place array kernel on an array read from a record field ----------------------------------

const FIELD_ARRAY: &str = "record Holder:\n    a: Array[f64]\n    n: Int\n\nrecord Outer:\n    h: Holder\n    k: Int\n\nfn update(h: Holder, k: Int) -> Float64:\n    var b = h.a\n    var i = 0\n    while i < k:\n        set b = array_neg(b)\n        set b = array_add_scalar(b, 1.0)\n        set i = i + 1\n    return array_sum(b) * 100.0 + array_sum(h.a)\n\nfn nested(o: Outer) -> Float64:\n    var b = o.h.a\n    set b = array_mul_scalar(b, 2.0)\n    return array_sum(b) + array_sum(o.h.a)\n\nfn main() -> Unit:\n    let h = Holder(array_f64([1.0, 2.0, 3.0]), 1)\n    print(update(h, 3))\n    print(update(h, 0))\n    print(nested(Outer(h, 2)))\n    print(array_sum(h.a))\n";

#[test]
fn an_in_place_kernel_on_an_array_read_from_a_field_copies_as_the_interpreter_does() {
    let output = same_tiers("kernel on a field's array", FIELD_ARRAY, true).unwrap();
    assert_eq!(output, "-294\n606\n18\n6\n");
    assert_native(FIELD_ARRAY, "update");
    assert_native(FIELD_ARRAY, "nested");
}

#[test]
fn lists_and_arrays_whose_holders_cannot_be_followed_still_match() {
    // The callee may hand back the caller's own list, which the caller then keeps.
    let output = same_tiers(
        "a call that returns its argument",
        "fn same(xs: List[Int]) -> List[Int]:\n    return xs\n\nfn run(k: Int) -> Int:\n    var ys: List[Int] = []\n    var s = 0\n    var i = 0\n    while i < k:\n        set ys = list_push(ys, i)\n        let zs = same(ys)\n        set s = s + len(zs)\n        set i = i + 1\n    return s + len(ys)\n\nfn main() -> Unit:\n    print(run(20))\n",
        false,
    )
    .unwrap();
    assert_eq!(output, "230\n");
    // The record parameter is replaced, so its array may have no other holder at the update.
    let output = same_tiers(
        "a field of a replaced record",
        "record Holder:\n    a: Array[f64]\n    n: Int\n\nfn update(h: Holder) -> Float64:\n    var r = h\n    var b = r.a\n    set r = Holder(array_f64([0.0]), 0)\n    set b = array_neg(b)\n    return array_sum(b) + array_sum(r.a)\n\nfn main() -> Unit:\n    print(update(Holder(array_f64([1.0, 2.0]), 1)))\n",
        false,
    )
    .unwrap();
    assert_eq!(output, "-3\n");
}
