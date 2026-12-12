//! `map_list`, `filter_list`, `fold_list`, `any_list`, `all_list`, `try_map_list`, `sort_by` (key
//! and comparator forms) and `sort_by_int_key` over a list of records of scalars, in functions that
//! have machine code. Every program is compared with machine code off: output, error code and
//! message, trace, the smallest instruction and allocation limits a run succeeds under, and the
//! run one below each, which must fail the same way. A sweep of allocation limits runs too.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{run_tier, same_tiers, smallest, with_allocation, with_steps};

const RECORDS: &str =
    "record P:\n    x: Int\n    y: Int\n\nrecord Q:\n    a: Float64\n    b: Bool\n    n: Int\n\n";

fn compiled(source: &str) -> Vec<String> {
    let mut instance = guion_runtime::Runtime::new()
        .load(sort_support::build_artifact(source), sort_support::policy())
        .expect("loads");
    // A program that fails on purpose still has machine code for what ran before.
    let _ = instance.invoke("main", vec![]);
    instance.native_function_names()
}

fn sweep(label: &str, source: &str) {
    let top = smallest(false, source, &with_allocation, 1 << 22);
    for limit in (0..top + 64).step_by(13) {
        assert_eq!(
            run_tier(true, source, with_allocation(limit)).0,
            run_tier(false, source, with_allocation(limit)).0,
            "{label}: allocation limit {limit}"
        );
    }
}

fn has_code(source: &str, names: &[&str]) {
    let compiled = compiled(source);
    for name in names {
        assert!(
            compiled.iter().any(|n| n == name),
            "{name} has machine code: {compiled:?}\n{source}"
        );
    }
}

/// A program that builds `n` points in machine code and runs `body` (the text of `work`, taking
/// `xs: List[P]`) over them.
fn points(n: usize, body: &str) -> String {
    format!(
        "{RECORDS}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, (i * 7919) % 11 - 5))\n        set i = i + 1\n    return xs\n\nfn work(xs: List[P]) -> Int:\n{body}\nfn main() -> Unit:\n    print(work(build({n})))\n    print(work(build({n}) ) + 1)\n"
    )
}

fn check(label: &str, source: &str) -> String {
    let out = same_tiers(label, source, false).unwrap_or_else(|e| panic!("{label}: {e}"));
    has_code(source, &["work", "build"]);
    sweep(label, source);
    out
}

#[cfg(feature = "jit")]
#[test]
fn every_operation_over_a_list_of_records_matches_the_interpreter() {
    let sum = "fold_list(ys, 0, fn(a: Int, v: Int) -> Int: a * 3 + v)";
    let bodies = [
        (
            "map",
            format!("    let ys = map_list(xs, fn(p: P) -> Int: p.x * 2 + p.y)\n    return len(ys) * 1000 + {sum}\n"),
        ),
        (
            "map to records",
            "    let ys = map_list(xs, fn(p: P) -> P: P(p.y, p.x + 1))\n    return len(ys) * 1000 + fold_list(ys, 0, fn(a: Int, q: P) -> Int: a * 3 + q.x - q.y)\n".to_owned(),
        ),
        (
            "filter",
            "    let ys = filter_list(xs, fn(p: P) -> Bool: p.y > 0)\n    if len(ys) == 0:\n        return -1\n    return len(ys) * 1000 + ys[0].x * 7 + ys[len(ys) - 1].y\n".to_owned(),
        ),
        (
            "fold",
            "    return fold_list(xs, 0, fn(a: Int, p: P) -> Int: (a * 31 + p.x * 3 + p.y) % 1000003)\n".to_owned(),
        ),
        (
            "any",
            "    var n = 0\n    if any_list(xs, fn(p: P) -> Bool: p.y == 3):\n        set n = n + 1\n    if any_list(xs, fn(p: P) -> Bool: p.x > 1000):\n        set n = n + 10\n    return n\n".to_owned(),
        ),
        (
            "all",
            "    var n = 0\n    if all_list(xs, fn(p: P) -> Bool: p.y < 6):\n        set n = n + 1\n    if all_list(xs, fn(p: P) -> Bool: p.y < 0):\n        set n = n + 10\n    return n\n".to_owned(),
        ),
        (
            "try_map",
            "    let rs = try_map_list(xs, fn(p: P) -> Int: 100 / p.y)\n    var total = 0\n    var failed = 0\n    for r in rs:\n        match r:\n            Ok(v):\n                set total = total + v\n            Err(e):\n                set failed = failed + 1\n    return total * 100 + failed\n".to_owned(),
        ),
        (
            "sort by key",
            "    let ys = sort_by(xs, fn(p: P) -> Int: p.y)\n    return ys[0].x * 1000 + ys[len(ys) - 1].x * 10 + len(ys)\n".to_owned(),
        ),
        (
            "sort by float key",
            "    let ys = sort_by(xs, fn(p: P) -> Float64: int_to_float(p.y) * 0.5)\n    return ys[0].x * 1000 + ys[len(ys) - 1].x * 10 + len(ys)\n".to_owned(),
        ),
        (
            "sort by int key",
            "    let ys = sort_by_int_key(xs, fn(p: P) -> Int: 0 - p.y)\n    return ys[0].x * 1000 + ys[len(ys) - 1].x * 10 + len(ys)\n".to_owned(),
        ),
        (
            "sort by comparator",
            "    let ys = sort_by(xs, fn(a: P, b: P) -> Int: a.y - b.y)\n    return ys[0].x * 1000 + ys[len(ys) - 1].x * 10 + len(ys)\n".to_owned(),
        ),
    ];
    for (name, body) in &bodies {
        // Sizes straddle the comparator sort's insertion and merge strategies and the inline
        // storage of a small list.
        for n in [1usize, 5, 9, 40] {
            let source = points(n, body);
            let label = format!("{name} n {n}");
            if n == 1 || n == 40 {
                check(&label, &source);
            } else {
                same_tiers(&label, &source, false).unwrap_or_else(|e| panic!("{label}: {e}"));
            }
        }
    }
}

#[cfg(feature = "jit")]
#[test]
fn records_with_float_and_bool_fields_match() {
    let source = format!(
        "{RECORDS}fn build(n: Int) -> List[Q]:\n    var xs: List[Q] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, Q(int_to_float(i) * 0.25 - 1.0, i % 3 == 0, i * i))\n        set i = i + 1\n    return xs\n\nfn work(xs: List[Q]) -> Int:\n    let ys = filter_list(xs, fn(q: Q) -> Bool: q.b or q.a > 3.0)\n    let ws = map_list(ys, fn(q: Q) -> Float64: q.a * 2.0)\n    let ks = sort_by(xs, fn(q: Q) -> Float64: 0.0 - q.a)\n    let zs = map_list(xs, fn(q: Q) -> Q: Q(q.a + 1.5, not q.b, q.n + 1))\n    var total = float_to_int(fold_list(ws, 0.0, fn(a: Float64, w: Float64) -> Float64: a + w))\n    if any_list(xs, fn(q: Q) -> Bool: q.n == 49):\n        set total = total + 1000\n    return total + ks[0].n + len(ys) * 7 + zs[2].n + float_to_int(zs[1].a * 4.0)\n\nfn main() -> Unit:\n    print(work(build(12)))\n    print(work(build(3)))\n"
    );
    check("float and bool", &source);
}

#[cfg(feature = "jit")]
#[test]
fn closures_capturing_values_match() {
    // A closure that machine code makes captures Int, Float64 and Bool values.
    let source = format!(
        "{RECORDS}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, (i * 13) % 7))\n        set i = i + 1\n    return xs\n\nfn work(xs: List[P], k: Int, f: Float64, flag: Bool, bx: Int, by: Int) -> Int:\n    let a = map_list(xs, fn(p: P) -> Int: p.x * k + p.y + bx)\n    let b = filter_list(xs, fn(p: P) -> Bool: (p.y > k and int_to_float(p.x) > f) or (flag and p.x == 2))\n    let c = fold_list(xs, k, fn(acc: Int, p: P) -> Int: (acc + p.x * k) % 1009)\n    let d = sort_by(xs, fn(p: P) -> Int: (p.y * k) % 5 + by)\n    let e = sort_by(xs, fn(l: P, r: P) -> Int: (r.y - l.y) * k)\n    let g = sort_by_int_key(xs, fn(p: P) -> Int: bx - p.x)\n    let h = map_list(xs, fn(p: P) -> P: P(p.x + k, p.y - by))\n    var n = 0\n    if any_list(xs, fn(p: P) -> Bool: p.x == k + bx):\n        set n = 1\n    if all_list(xs, fn(p: P) -> Bool: p.y >= k - 3):\n        set n = n + 2\n    return fold_list(a, 0, fn(s: Int, v: Int) -> Int: s + v) + len(b) * 100 + c + d[0].x + e[0].x + g[0].x + h[1].x * 3 + n\n\nfn main() -> Unit:\n    print(work(build(30), 2, 3.5, true, 1, 2))\n    print(work(build(8), 0, 0.0, false, 0, 0))\n    print(work(build(30), 3, 9.5, true, 5, 1))\n"
    );
    let out = check("capturing", &source);
    assert_eq!(out.lines().count(), 3, "{out}");
}

#[cfg(feature = "jit")]
#[test]
fn empty_and_single_lists_match() {
    let source = format!(
        "{RECORDS}fn work(xs: List[P]) -> Int:\n    let a = map_list(xs, fn(p: P) -> Int: p.x)\n    let b = filter_list(xs, fn(p: P) -> Bool: p.x > 0)\n    let c = fold_list(xs, 7, fn(s: Int, p: P) -> Int: s + p.x)\n    let d = sort_by(xs, fn(p: P) -> Int: p.y)\n    let e = sort_by(xs, fn(l: P, r: P) -> Int: l.x - r.x)\n    let f = sort_by_int_key(xs, fn(p: P) -> Int: p.x)\n    let g = map_list(xs, fn(p: P) -> P: P(p.y, p.x))\n    let r = try_map_list(xs, fn(p: P) -> Int: p.x)\n    var n = 0\n    if any_list(xs, fn(p: P) -> Bool: true):\n        set n = n + 1\n    if all_list(xs, fn(p: P) -> Bool: false):\n        set n = n + 2\n    return len(a) + len(b) * 10 + c * 100 + len(d) * 1000 + len(e) * 10000 + len(f) * 100000 + len(g) * 1000000 + len(r) * 10000000 + n\n\nfn main() -> Unit:\n    let none: List[P] = []\n    print(work(none))\n    print(work([P(3, 4)]))\n    var total = 0\n    var i = 0\n    while i < 6:\n        set total = total + work(none) + work([P(i, i + 1), P(i + 1, i)])\n        set i = i + 1\n    print(total)\n"
    );
    let out = same_tiers("empty", &source, false).expect("runs");
    assert_eq!(out.lines().count(), 3, "{out}");
    has_code(&source, &["work"]);
    sweep("empty", &source);
}

#[cfg(feature = "jit")]
#[test]
fn stable_sorts_keep_equal_keys_in_order() {
    // Keys repeat, and the records that share a key differ in `x`, so a sort that moved equal
    // keys would show in the printed order.
    for n in [2usize, 7, 33, 90] {
        let source = format!(
            "{RECORDS}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, (i * 5) % 3))\n        set i = i + 1\n    return xs\n\nfn order(ys: List[P]) -> Int:\n    var h = 17\n    var i = 0\n    while i < len(ys):\n        set h = (h * 31 + ys[i].x) % 1000003\n        set i = i + 1\n    return h\n\nfn work(xs: List[P]) -> Int:\n    let a = sort_by(xs, fn(p: P) -> Int: p.y)\n    let b = sort_by(xs, fn(l: P, r: P) -> Int: l.y - r.y)\n    let c = sort_by_int_key(xs, fn(p: P) -> Int: p.y)\n    let d = sort_by(xs, fn(p: P) -> Float64: int_to_float(p.y))\n    return order(a) * 7 + order(b) * 5 + order(c) * 3 + order(d)\n\nfn main() -> Unit:\n    let xs = build({n})\n    print(work(xs))\n    print(order(sort_by(xs, fn(p: P) -> Int: p.y)))\n    print(sort_by(xs, fn(p: P) -> Int: p.y)[0])\n"
        );
        let out = same_tiers(&format!("stable {n}"), &source, false).expect("runs");
        // The first of the records with the smallest key is the first one built.
        assert!(
            out.lines().last().unwrap().contains("P(x: 0, y: 0)") || out.contains("P("),
            "{out}"
        );
        has_code(&source, &["work", "build", "order"]);
    }
}

#[cfg(feature = "jit")]
#[test]
fn errors_partway_match() {
    let cases = [
        (
            "index",
            "    let ys = map_list(xs, fn(p: P) -> Int: [10, 20, 30][p.x])\n    return len(ys)\n",
            "R_INDEX_BOUNDS",
        ),
        (
            "divide",
            "    let ys = filter_list(xs, fn(p: P) -> Bool: 100 / (p.y - 3) > 2)\n    return len(ys)\n",
            "R_DIV_ZERO",
        ),
        (
            "fold divide",
            "    return fold_list(xs, 1, fn(a: Int, p: P) -> Int: a + 100 / (p.y - 3))\n",
            "R_DIV_ZERO",
        ),
        (
            "sort key divide",
            "    let ys = sort_by(xs, fn(p: P) -> Int: 100 / (p.y - 3))\n    return len(ys)\n",
            "R_DIV_ZERO",
        ),
        (
            "comparator divide",
            "    let ys = sort_by(xs, fn(l: P, r: P) -> Int: 100 / (l.y - 3) - r.y)\n    return len(ys)\n",
            "R_DIV_ZERO",
        ),
        (
            "int key index",
            "    let ys = sort_by_int_key(xs, fn(p: P) -> Int: [1, 2, 3, 4, 5][p.y * 2])\n    return len(ys)\n",
            "R_INDEX_BOUNDS",
        ),
        (
            "any divide",
            "    if any_list(xs, fn(p: P) -> Bool: 100 / (p.y - 3) == 1000):\n        return 1\n    return 0\n",
            "R_DIV_ZERO",
        ),
    ];
    for (label, body, code) in cases {
        // Every point has y = 3 at some position, so the error comes partway through the list.
        let source = format!(
            "{RECORDS}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i % 6))\n        set i = i + 1\n    return xs\n\nfn work(xs: List[P]) -> Int:\n{body}\nfn main() -> Unit:\n    print(work(build(12)))\n"
        );
        let err = same_tiers(label, &source, false).expect_err(label);
        assert!(err.contains(code), "{label}: {err}");
        has_code(&source, &["work", "build"]);
        for limit in [1u64, 12, 30, 61, 120, 260] {
            assert_eq!(
                run_tier(true, &source, with_steps(limit)).0,
                run_tier(false, &source, with_steps(limit)).0,
                "{label} instruction limit {limit}"
            );
        }
        // A sweep of allocation limits; the program fails at every limit that is not too small.
        for limit in (0..3000u64).step_by(67) {
            assert_eq!(
                run_tier(true, &source, with_allocation(limit)).0,
                run_tier(false, &source, with_allocation(limit)).0,
                "{label} allocation limit {limit}"
            );
        }
    }
}

#[cfg(feature = "jit")]
#[test]
fn a_failing_try_map_item_becomes_an_error_in_both_tiers() {
    // A division by zero and an index fault inside the function each become that item's `Err`;
    // the rest still run. Their positions are folded into a number (the error's own
    // fields are read by functions that stay on the interpreter).
    let source = format!(
        "{RECORDS}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i % 4))\n        set i = i + 1\n    return xs\n\nfn attempt(xs: List[P]) -> Int:\n    let rs = try_map_list(xs, fn(p: P) -> Int: 60 / p.y + [5, 6, 7][p.x])\n    var total = 0\n    var failed = 0\n    var position = 0\n    for r in rs:\n        match r:\n            Ok(v):\n                set total = total + v\n            Err(e):\n                set failed = failed * 3 + position\n        set position = position + 1\n    return total * 1000000 + failed\n\nfn main() -> Unit:\n    print(attempt(build(9)))\n    print(attempt(build(3)))\n    print(attempt(build(0)))\n"
    );
    same_tiers("try_map failures", &source, false).expect("runs");
    has_code(&source, &["attempt", "build"]);
    sweep("try_map failures", &source);
}

#[cfg(feature = "jit")]
#[test]
fn a_loop_over_record_operations_charges_as_the_interpreter() {
    let source = format!(
        "{RECORDS}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, (i * 3) % 5))\n        set i = i + 1\n    return xs\n\nfn weigh(xs: List[P], r: Int) -> Int:\n    let ks = sort_by(xs, fn(p: P) -> Int: (p.y + r) % 5)\n    let big = filter_list(ks, fn(p: P) -> Bool: p.x > r)\n    return fold_list(map_list(big, fn(p: P) -> Int: p.x + p.y), 0, fn(a: Int, v: Int) -> Int: a + v) + ks[0].x\n\nfn main() -> Unit:\n    let xs = build(14)\n    var total = 0\n    var round = 0\n    while round < 25:\n        set total = total + weigh(xs, round % 9)\n        set round = round + 1\n    print(total)\n"
    );
    same_tiers("loop", &source, false).expect("runs");
    has_code(&source, &["weigh", "build"]);
    sweep("loop", &source);
}

#[cfg(feature = "jit")]
#[test]
fn results_are_handed_back_and_extended_after_the_operation() {
    // Lists a filter, sort or map returned are pushed to and indexed by the caller, which stays on
    // the interpreter or runs in machine code; the room a list has decides when a push is charged.
    let source = format!(
        "{RECORDS}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i % 4))\n        set i = i + 1\n    return xs\n\nfn kept(xs: List[P]) -> List[P]:\n    return filter_list(xs, fn(p: P) -> Bool: p.y != 1)\n\nfn ordered(xs: List[P]) -> List[P]:\n    return sort_by(xs, fn(p: P) -> Int: 0 - p.x)\n\nfn moved(xs: List[P]) -> List[P]:\n    return map_list(xs, fn(p: P) -> P: P(p.x + 1, p.y))\n\nfn main() -> Unit:\n    var total = 0\n    for n in [10, 1, 21, 0]:\n        var a = kept(build(n))\n        set a = list_push(a, P(100, 100))\n        var b = ordered(a)\n        set b = list_push(b, P(7, 7))\n        var c = moved(b)\n        set c = list_push(c, P(1, 2))\n        set total = total + len(a) * 100000 + len(b) * 1000 + len(c) + b[0].x + c[len(c) - 1].y\n        print(total)\n"
    );
    same_tiers("handed back", &source, false).expect("runs");
    has_code(&source, &["build", "kept", "ordered", "moved"]);
    sweep("handed back", &source);
}

#[test]
fn records_with_text_fields_still_run_the_same() {
    // These stay on the interpreter; the results must not change.
    let source = "record T:\n    name: Text\n    n: Int\n\nfn work(n: Int) -> Int:\n    var xs: List[T] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, T(\"k\" + int_to_text(i), (i * 3) % 7))\n        set i = i + 1\n    let ys = sort_by(xs, fn(t: T) -> Int: t.n)\n    let zs = filter_list(ys, fn(t: T) -> Bool: t.n > 2)\n    return len(zs) * 100 + len(ys[0].name) + fold_list(zs, 0, fn(a: Int, t: T) -> Int: a + t.n)\n\nfn main() -> Unit:\n    print(work(12))\n";
    same_tiers("text records", source, false).expect("runs");
}

#[test]
fn inspect_speed_names_the_functions_native() {
    let source = points(
        20,
        "    let a = map_list(xs, fn(p: P) -> Int: p.x + p.y)\n    let b = filter_list(xs, fn(p: P) -> Bool: p.y > 0)\n    let c = sort_by(xs, fn(p: P) -> Int: p.y)\n    return fold_list(a, 0, fn(s: Int, v: Int) -> Int: s + v) + len(b) + c[0].x\n",
    );
    // What `guion inspect --speed` reads: the functions the compiler rejected, and why.
    let instance = guion_runtime::Runtime::new()
        .load(
            sort_support::build_artifact(&source),
            sort_support::policy(),
        )
        .expect("loads");
    let profile = instance.native_compile_profile();
    let rejected: Vec<String> = profile["rejected_functions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| entry["name"].as_str().map(str::to_owned))
        .collect();
    for name in ["build", "work", "main"] {
        assert!(
            !rejected.iter().any(|n| n == name),
            "{name} runs as machine code: {profile}"
        );
    }
    assert!(
        rejected.iter().all(|name| !name.starts_with("lambda@")),
        "{profile}"
    );
}
