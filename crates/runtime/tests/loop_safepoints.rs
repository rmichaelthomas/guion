//! Loops that allocate text, JSON, list and record values run as machine code in functions that
//! something calls. Such a function retires the handles it made as its loop turns, and leaves
//! the handles of the frames above it alone. Every program here runs with machine code on and
//! off, and must agree on output, error, trace, and the smallest instruction and allocation
//! limits (and the run one below each).

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{build_artifact, policy, same_tiers};

/// The names of the functions that ran as machine code in the program, and how many times a loop
/// safepoint retired dead handles on the way.
fn native_run(source: &str) -> (Vec<String>, u64) {
    let mut instance = guion_runtime::Runtime::new()
        .load(build_artifact(source), policy())
        .expect("loads");
    let before = guion_runtime::native_safepoint_reclamations();
    let _ = instance.invoke("main", vec![]);
    let reclaimed = guion_runtime::native_safepoint_reclamations() - before;
    (instance.native_function_names(), reclaimed)
}

fn check(label: &str, source: &str, callee: &str, reclaims: bool) -> String {
    let (names, reclaimed) = native_run(source);
    assert!(
        names.iter().any(|name| name.contains(callee)),
        "{label}: {callee} did not run as machine code: {names:?}\n{source}"
    );
    if reclaims {
        assert!(
            reclaimed > 0,
            "{label}: no safepoint retired a handle\n{source}"
        );
    }
    match same_tiers(label, source, true) {
        Ok(output) => output,
        Err(error) => error,
    }
}

const P: &str = "record P:\n    name: Text\n    n: Int\n\n";

#[cfg(feature = "jit")]
#[test]
fn a_callee_loop_of_texts_leaves_the_callers_handles_alone() {
    let source = "fn churn(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let t = \"item-\" + int_to_text(i) + \"-x\"\n        set total = total + len(t)\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    let a = \"alpha\"\n    let words = [\"w\" + int_to_text(1), \"w\" + int_to_text(2), \"w\" + int_to_text(3)]\n    let b = a + \"-beta\"\n    print(churn(9000))\n    print(a)\n    print(b)\n    print(words)\n    print(churn(5000) + len(b))\n    print(words[2])\n";
    let output = check("texts", source, "churn", true);
    assert!(output.contains("alpha-beta"), "{output}");
    assert!(output.contains("w3"), "{output}");
}

#[cfg(feature = "jit")]
#[test]
fn deep_caller_chains_keep_their_handles_across_the_callees_loop() {
    let source = format!(
        "{P}fn churn(n: Int, seed: Text) -> Int:\n    var total = 0\n    var i = 0\n    var last = seed\n    while i < n:\n        set last = seed + int_to_text(i)\n        set total = total + len(last)\n        set i = i + 1\n    return total + len(last)\n\nfn level_c(tag: Text, rows: List[P]) -> Int:\n    let mine = tag + \"-c\"\n    let t = churn(7000, mine)\n    return t + len(mine) + rows[1].n + len(tag)\n\nfn level_b(tag: Text, rows: List[P]) -> Int:\n    let held = [tag, tag + \"!\", \"b\" + int_to_text(len(rows))]\n    let rec = P(tag + \"-rec\", 41)\n    let t = level_c(tag + \"-b\", rows)\n    print(held)\n    print(rec)\n    return t + rec.n + len(held[1])\n\nfn level_a(rows: List[P]) -> Int:\n    let label = \"a-label\"\n    let ids = [3, 1, 4, 1, 5]\n    let some = Some(label + \"?\")\n    let t = level_b(label, rows)\n    print(label)\n    print(ids)\n    print(some)\n    return t + ids[2]\n\nfn main() -> Unit:\n    let rows = [P(\"x\", 1), P(\"y\", 2), P(\"z\", 3)]\n    let keep = \"kept-in-main\"\n    print(level_a(rows))\n    print(level_a(rows))\n    print(keep)\n    print(rows)\n"
    );
    let output = check("chain", &source, "churn", true);
    assert!(output.contains("kept-in-main"), "{output}");
}

#[cfg(feature = "jit")]
#[test]
fn a_callee_loop_keeps_int_and_float_lists_of_its_caller() {
    let source = "fn churn(n: Int, xs: List[Int], ys: List[Float64]) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let t = int_to_text(i) + \"/\" + int_to_text(xs[i % len(xs)])\n        set total = total + len(t)\n        set i = i + 1\n    return total + len(ys)\n\nfn main() -> Unit:\n    var xs: List[Int] = []\n    var ys: List[Float64] = []\n    var i = 0\n    while i < 40:\n        set xs = list_push(xs, i * 3)\n        set ys = list_push(ys, 0.5)\n        set i = i + 1\n    print(churn(8000, xs, ys))\n    print(len(xs) + len(ys))\n    print(xs[39])\n    print(ys[0])\n";
    check("numeric-lists", source, "churn", true);
}

#[cfg(feature = "jit")]
#[test]
fn a_callee_loop_carries_its_own_live_values_across_reclamation() {
    let source = format!(
        "{P}fn pick(opt: Option[Text]) -> Text:\n    match opt:\n        Some(text):\n            return text\n        None:\n            return \"none\"\n\nfn churn(n: Int) -> Text:\n    var acc = \"\"\n    var keep = [\"one\", \"two\", \"three\"]\n    let rec = P(\"rec\", 7)\n    let opt = Some(\"opt\")\n    var i = 0\n    while i < n:\n        let t = \"t\" + int_to_text(i)\n        if i % 1000 == 0:\n            set acc = t\n        set i = i + 1\n    return acc + keep[1] + rec.name + int_to_text(rec.n) + pick(opt)\n\nfn main() -> Unit:\n    let before = \"before\"\n    print(churn(6000))\n    print(churn(12000))\n    print(before)\n"
    );
    let output = check("own-roots", &source, "churn", true);
    assert!(output.contains("t5000tworec7opt"), "{output}");
}

#[cfg(feature = "jit")]
#[test]
fn a_callee_loop_that_appends_to_a_text_list_keeps_its_room() {
    let source = "fn collect(n: Int) -> List[Text]:\n    var out: List[Text] = []\n    var i = 0\n    while i < n:\n        let t = \"cell-\" + int_to_text(i)\n        set out = list_push(out, t)\n        set i = i + 1\n    return out\n\nfn main() -> Unit:\n    let keep = \"kept\"\n    let a = collect(5000)\n    let b = collect(3)\n    print(len(a))\n    print(a[4999])\n    print(b)\n    print(keep)\n";
    check("append-text-list", source, "collect", true);
}

#[cfg(feature = "jit")]
#[test]
fn closures_with_captured_lists_run_inside_a_reclaiming_loop() {
    let source = "fn call(f: fn(Int) -> Text, n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        let s = f(i)\n        set t = t + len(s)\n        set i = i + 1\n    return t\n\nfn outer(names: List[Text], n: Int) -> Int:\n    let tag = \"tag\"\n    let g = fn(i: Int) -> Text: names[i % len(names)] + tag + int_to_text(i)\n    let first = call(g, n)\n    return first + len(names[0]) + len(tag)\n\nfn main() -> Unit:\n    let names = [\"ann\", \"bo\", \"cyd\"]\n    print(outer(names, 6000))\n    print(names)\n    print(outer(names, 20))\n";
    check("closure-captures", source, "call", true);
}

#[cfg(feature = "jit")]
#[test]
fn a_closure_called_after_the_loop_still_sees_its_captures() {
    let source = "fn churn(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + len(int_to_text(i) + \"pad\")\n        set i = i + 1\n    return total\n\nfn run(names: List[Text], n: Int) -> Int:\n    let g = fn(i: Int) -> Text: names[i % len(names)] + \"!\"\n    let before = g(1)\n    let t = churn(n)\n    let after = g(2)\n    print(before)\n    print(after)\n    return t\n\nfn main() -> Unit:\n    let names = [\"p\", \"q\", \"r\"]\n    print(run(names, 7000))\n    print(run(names, 7000))\n";
    check("closure-after", source, "churn", true);
}

#[cfg(feature = "jit")]
#[test]
fn an_error_partway_through_a_reclaiming_callee_loop_matches() {
    let source = "fn churn(items: List[Text], n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let t = \"v\" + int_to_text(i)\n        set total = total + len(t) + len(items[(i / 7000) * 5])\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    let items = [\"a\", \"b\", \"c\"]\n    let keep = \"kept\"\n    print(keep)\n    print(churn(items, 9000))\n";
    let output = check("error-partway", source, "churn", false);
    assert!(
        output.contains("index") || output.contains("R_"),
        "{output}"
    );
}

#[cfg(feature = "jit")]
#[test]
fn json_values_in_a_callee_loop_are_retired_and_the_callers_survive() {
    let source = "fn churn(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let name = json_text(\"n\" + int_to_text(i))\n        set total = total + len(json_stringify(name)) + len(json_stringify(json_int(i))) + len(json_stringify(json_object()))\n        set i = i + 1\n    return total\n\nfn work() -> Int:\n    let held = json_text(\"held-value\")\n    let size = churn(5000)\n    print(json_stringify(held))\n    let again = churn(3000)\n    print(json_stringify(held))\n    return size + again\n\nfn main() -> Unit:\n    print(work())\n";
    check("json", source, "churn", true);
}

#[cfg(feature = "jit")]
#[test]
fn map_and_filter_inside_a_callee_loop() {
    let source = "fn pass(xs: List[Int], k: Int, names: List[Text]) -> Int:\n    var total = 0\n    var i = 0\n    while i < k:\n        let sums = map_list(xs, fn(x: Int) -> Int: x * 2 + 1)\n        let big = filter_list(xs, fn(x: Int) -> Bool: x > 2)\n        let label = names[i % len(names)] + int_to_text(i)\n        set total = total + len(sums) + len(big) + len(label) + sums[0]\n        set i = i + 1\n    return total\n\nfn work(k: Int) -> Int:\n    let xs = [1, 2, 3, 4, 5]\n    let names = [\"a\", \"bb\", \"ccc\"]\n    let first = pass(xs, k, names)\n    return first + len(xs) + len(names[2])\n\nfn main() -> Unit:\n    print(work(3000))\n    print(work(5))\n";
    check("map-filter", source, "pass", true);
}

#[cfg(feature = "jit")]
#[test]
fn text_lists_the_callee_reads_in_its_loop_stay_valid() {
    let source = "fn churn(parts: List[Text], n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let t = parts[i % len(parts)] + int_to_text(i)\n        set total = total + len(t)\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    let parts = text_chars(\"hello world\")\n    print(churn(parts, 8000))\n    print(parts)\n    print(churn(text_chars(\"abc\"), 6000))\n";
    check("text-list-reads", source, "churn", true);
}

#[cfg(feature = "jit")]
#[test]
fn a_callee_that_returns_a_text_it_built_in_its_loop() {
    let source = "fn build(n: Int) -> Text:\n    var last = \"\"\n    var i = 0\n    while i < n:\n        set last = \"row-\" + int_to_text(i)\n        set i = i + 1\n    return last\n\nfn main() -> Unit:\n    let a = build(5000)\n    let b = build(7000)\n    print(a)\n    print(b)\n    print(a + b)\n";
    check("returns-text", source, "build", true);
}

#[cfg(feature = "jit")]
#[test]
fn two_callee_loops_in_a_row_each_retire_their_own_handles() {
    let source = "fn first(n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        set t = t + len(\"f\" + int_to_text(i))\n        set i = i + 1\n    return t\n\nfn second(n: Int, tag: Text) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        set t = t + len(tag + int_to_text(i))\n        set i = i + 1\n    return t + first(n)\n\nfn main() -> Unit:\n    let tag = \"second\"\n    print(second(4000, tag))\n    print(first(4000))\n    print(tag)\n";
    check("sequential", source, "second", true);
}

#[cfg(feature = "jit")]
#[test]
fn case_mapping_and_number_text_charge_as_the_interpreter_does() {
    let source = "import \"std:text\"\n\nfn shout(n: Int, word: Text) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        let up = text_upper(word + int_to_text(i))\n        set t = t + len(up) + len(text_lower(up))\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(shout(3000, \"Straße\"))\n    print(text_upper(\"Straße\"))\n    print(text_lower(\"ΑΣ\"))\n";
    check("case-mapping", source, "shout", true);
}

#[cfg(feature = "jit")]
#[test]
fn timestamps_parsed_in_a_callee_loop_match() {
    let source = "import \"std:time\"\n\nfn parse_many(n: Int, text: Text) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let parsed = parse_timestamp_with(text, \"%Y-%m-%d %H:%M:%S\")\n        match parsed:\n            Ok(t):\n                set total = total + 1\n            Err(e):\n                set total = total - 1\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    let value = \"2024-03-15 12:30:45\"\n    print(parse_many(120, value))\n    print(parse_many(10, \"not a time\"))\n    print(value)\n    print(parse_timestamp_with(\"15 Mar 2024 01:02:03.25 +02:00\", \"%d %b %Y %H:%M:%S.%f %z\"))\n    print(parse_timestamp_with(\"2024-13-01\", \"%Y-%m-%d\"))\n";
    check("timestamps", source, "parse_timestamp_with", false);
}

#[cfg(feature = "jit")]
#[test]
fn time_zone_lookups_and_one_value_parses_in_a_callee_loop_match() {
    let source = r#"import "std:time"

fn zones(n: Int, base: Int) -> Int:
    var total = 0
    var i = 0
    while i < n:
        let at = Instant(base + i * 3600000000)
        match time_local_datetime(at, "Europe/Paris"):
            Ok(local):
                set total = total + local.hour + local.day
            Err(e):
                set total = total - 1
        match time_zone_offset(at, "America/New_York"):
            Ok(offset):
                set total = total + offset
            Err(e):
                set total = total - 1
        match time_zone_offset(at, "Mars/Olympus"):
            Ok(offset):
                set total = total + offset
            Err(e):
                set total = total + 1
        match parse_timestamp_with("15/03/2024 10:11", "%d/%m/%Y %H:%M"):
            Ok(t):
                set total = total + 1
            Err(e):
                set total = total - 1
        set i = i + 1
    return total

fn main() -> Unit:
    print(zones(200, 1710000000000000))
    print(zones(3, 4102444800000000))
    print(format_instant_with(Instant(1710000000000000), "%a %d %b %Y %H:%M %z", "Asia/Kolkata"))
    print(time_local_datetime(Instant(0), "Nowhere/Land"))
"#;
    check("time-zones", source, "zones", false);
}

#[cfg(feature = "jit")]
#[test]
fn a_callee_carries_maps_json_and_closures_across_reclamation() {
    let source = "fn churn(n: Int, f: fn(Int) -> Int) -> Int:\n    let doc = json_text(\"kept-json\")\n    let tags = [\"p\", \"q\"]\n    var total = 0\n    var i = 0\n    while i < n:\n        let t = \"k\" + int_to_text(i)\n        set total = total + f(len(t)) + len(json_stringify(doc)) + len(tags[i % 2])\n        set i = i + 1\n    return total + f(2) + len(json_stringify(doc))\n\nfn work() -> Int:\n    let scale = 3\n    let names = [\"x\", \"yy\"]\n    let a = churn(6000, fn(x: Int) -> Int: x * scale + len(names[1]))\n    return a + len(names[0])\n\nfn main() -> Unit:\n    print(work())\n";
    check("maps-json-closures", source, "churn", true);
}

#[cfg(feature = "jit")]
#[test]
fn a_callee_reached_through_a_function_value_reclaims_for_itself() {
    let source = "fn churn(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + len(\"z\" + int_to_text(i))\n        set i = i + 1\n    return total\n\nfn via(f: fn(Int) -> Int, n: Int, tag: Text) -> Int:\n    let words = [tag, tag + tag]\n    let t = f(n)\n    return t + len(words[1]) + len(tag)\n\nfn work() -> Int:\n    let a = via(churn, 7000, \"hold\")\n    let b = via(churn, 3000, \"again\")\n    return a + b\n\nfn main() -> Unit:\n    print(work())\n";
    check("function-value", source, "churn", true);
}

#[cfg(feature = "jit")]
#[test]
fn a_caller_that_appends_to_its_text_list_while_its_callee_reclaims() {
    let source = "fn churn(n: Int, seed: Text) -> Text:\n    var last = seed\n    var i = 0\n    while i < n:\n        set last = seed + int_to_text(i)\n        set i = i + 1\n    return last\n\nfn collect(rounds: Int) -> List[Text]:\n    var out: List[Text] = []\n    var r = 0\n    while r < rounds:\n        set out = list_push(out, churn(3000, \"r\" + int_to_text(r) + \"-\"))\n        set r = r + 1\n    return out\n\nfn work() -> Int:\n    let first = collect(6)\n    let second = collect(3)\n    print(first)\n    print(second)\n    return len(first) + len(second[2])\n\nfn main() -> Unit:\n    print(work())\n";
    check("caller-appends", source, "churn", true);
}

// Regression tests from an independent review of the loop safepoints.
#[cfg(feature = "jit")]
#[test]
fn a_list_of_text_rows_live_across_a_reclaim_is_not_handed_back_as_a_value_index() {
    let source = r#"fn churn(n: Int) -> Text:
    var grid: List[List[Text]] = [["a"]]
    var i = 0
    while i < n:
        let line = "x" + int_to_text(i) + ",y,z"
        if i % 900 == 0:
            set grid = [text_split_native(line, ","), text_split_native("p,q", ",")]
        set i = i + 1
    return grid[0][0] + grid[1][1]

fn main() -> Unit:
    print(churn(7000))
    print(churn(2))
"#;
    check("rows", source, "churn", true);
}

#[test]
fn a_list_of_text_rows_live_in_main_across_a_reclaim_matches() {
    let source = "fn main() -> Unit:\n    var grid: List[List[Text]] = [[\"a\"]]\n    var i = 0\n    while i < 7000:\n        let t = \"x\" + int_to_text(i)\n        if i % 50 == 0:\n            set grid = [[t], [\"b\"]]\n        set i = i + 1\n    print(grid[0][0] + grid[1][0])\n";
    let output = match same_tiers("rows-main", source, false) {
        Ok(output) => output,
        Err(error) => error,
    };
    assert!(output.contains("x6950b"), "{output}");
}

#[test]
fn an_option_of_text_rows_live_across_a_reclaim_matches() {
    let source = "fn main() -> Unit:\n    var grid: Option[List[List[Text]]] = None\n    var i = 0\n    while i < 7000:\n        let t = \"x\" + int_to_text(i)\n        if i % 50 == 0:\n            set grid = Some([[t], [\"b\"]])\n        set i = i + 1\n    match grid:\n        Some(g):\n            print(g[0][0] + g[1][0])\n        None:\n            print(\"none\")\n";
    let _ = same_tiers("option-rows", source, false);
}

#[test]
fn a_text_list_pushed_to_across_a_call_into_the_interpreter_charges_alike_q11() {
    let source = r#"fn vm_only(n: Int) -> Int:
    var s = "x"
    set s = s + "y"
    set s = s + int_to_text(n)
    return len(s)

fn main() -> Unit:
    let f = vm_only
    var acc = 0
    var keep: List[Text] = []
    var i = 0
    while i < 50:
        set keep = list_push(keep, "o" + int_to_text(i))
        set acc = acc + len(keep[i])
        set acc = acc + f(40)
        set i = i + 1
    print(acc)
"#;
    let _ = same_tiers("q11", source, false);
}

#[test]
fn a_text_list_pushed_to_across_a_call_into_the_interpreter_charges_alike_q14() {
    let source = r#"fn vm_only(n: Int) -> Int:
    var s = "x"
    set s = s + "y"
    set s = s + int_to_text(n)
    return len(s)

fn main() -> Unit:
    let f = vm_only
    var acc = 0
    var keep: List[Text] = []
    set keep = list_push(keep, "o" + int_to_text(0))
    set acc = acc + f(40)
    set keep = list_push(keep, "o" + int_to_text(1))
    set acc = acc + f(40)
    set keep = list_push(keep, "o" + int_to_text(2))
    set acc = acc + f(40)
    set keep = list_push(keep, "o" + int_to_text(3))
    set acc = acc + f(40)
    set keep = list_push(keep, "o" + int_to_text(4))
    set acc = acc + f(40)
    set keep = list_push(keep, "o" + int_to_text(5))
    set acc = acc + f(40)
    set keep = list_push(keep, "o" + int_to_text(6))
    set acc = acc + f(40)
    set keep = list_push(keep, "o" + int_to_text(7))
    set acc = acc + f(40)
    set keep = list_push(keep, "o" + int_to_text(8))
    set acc = acc + f(40)
    print(acc + len(keep))
"#;
    let _ = same_tiers("q14", source, false);
}

#[test]
fn a_text_list_pushed_to_across_a_call_into_the_interpreter_charges_alike_q16() {
    let source = "fn vm_only(n: Int) -> Int:\n    var s = \"x\"\n    set s = s + \"y\"\n    return len(s) + n\n\nfn main() -> Unit:\n    let f = vm_only\n    var acc = 0\n    var keep: List[Text] = []\n    set keep = list_push(keep, \"o\" + \"a\")\n    set acc = acc + f(40)\n    set keep = list_push(keep, \"o\" + \"b\")\n    set acc = acc + f(40)\n    set keep = list_push(keep, \"o\" + \"c\")\n    set acc = acc + f(40)\n    print(acc + len(keep))\n";
    let _ = same_tiers("q16", source, false);
}

#[test]
fn a_text_list_pushed_to_across_a_call_into_the_interpreter_charges_alike_p19() {
    let source = r#"fn inner(n: Int) -> Int:
    var t = 0
    var i = 0
    while i < n:
        set t = t + len("q" + int_to_text(i))
        set i = i + 1
    return t

fn vm_only(n: Int) -> Int:
    var s = "x"
    set s = s + "y"
    set s = s + int_to_text(n)
    return inner(n) + len(s)

fn outer(f: fn(Int) -> Int, n: Int) -> Int:
    var acc = 0
    var keep: List[Text] = []
    var i = 0
    while i < n:
        set keep = list_push(keep, "o" + int_to_text(i))
        set acc = acc + f(400) + len(keep[i])
        set i = i + 1
    return acc + len(keep)

fn main() -> Unit:
    print(outer(vm_only, 50))
    print(outer(inner, 50))
"#;
    let _ = same_tiers("p19", source, false);
}

#[cfg(feature = "jit")]
#[test]
fn json_built_in_machine_code_is_handed_back_with_the_rest_when_a_run_leaves_it() {
    // A Json value made natively was charged to the budget but not counted with the arena's own
    // charges, so a run that fell back to the interpreter on its last allocation started over
    // with it still paid for and failed too soon.
    let source = "fn churn(n: Int) -> Int:\n    let doc = json_text(\"kept-json\")\n    let obj = json_object()\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + len(json_stringify(doc)) + len(json_stringify(obj)) + len(json_stringify(json_int(i)))\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(churn(300))\n";
    check("json-charges", source, "churn", false);
}

#[cfg(feature = "jit")]
#[test]
fn json_row_writer_of_frames_in_a_callee_loop_match() {
    let source = r#"record CsvColumn:
    name: Text
    kind: Text
    ints: Array[i64]
    floats: Array[f64]
    flags: Array[bool]
    codes: Array[i64]
    dictionary: List[Text]
    valid: Array[bool]

fn kernels(n: Int) -> Int:
    var total = 0
    var i = 0
    while i < n:
        let no_floats: List[Array[f64]] = []
        let no_entries: List[List[Text]] = [[]]
        let rows = native_render_rows([array_i64([0, 2, 0, 1, 2, 1, -1, -1, -1, 0]), array_i64([i, 2])], no_floats, [array_bool_full([2], true)], no_entries, [",", "\\n", ",", "\\n", "NA", ""])
        set total = total + len(rows)
        set i = i + 1
    return total

fn main() -> Unit:
    print(kernels(300))
    print(kernels(3))
"#;
    check("json-row-writer", source, "kernels", false);
}

#[cfg(feature = "jit")]
#[test]
fn column_readers_of_frames_in_a_callee_loop_match() {
    let source = r#"import "std:csv"

fn kernels(json: Bytes, csv: Bytes, options: Map[Text, Text], n: Int) -> Int:
    var total = 0
    var i = 0
    while i < n:
        if is_ok(native_json_read_columns(json, options)):
            set total = total + 1
        if is_ok(csv_read_columns_bytes(csv, options)):
            set total = total + 10
        set i = i + 1
    return total

fn main() -> Unit:
    let options: Map[Text, Text] = {}
    let json = bytes_from_text("[{\"a\":1,\"b\":\"x\"},{\"a\":2,\"b\":\"y\"}]")
    let csv = bytes_from_text("a,b\n1,x\n2,y\n")
    print(kernels(json, csv, options, 300))
    print(kernels(json, csv, options, 3))
"#;
    check("column-readers", source, "kernels", false);
}

#[cfg(feature = "jit")]
#[test]
fn text_kernels_of_frames_in_a_callee_loop_match() {
    let source = r#"record TextMapping:
    codes: Array[i64]
    unique: List[Text]

fn kernels(n: Int) -> Int:
    var total = 0
    var i = 0
    while i < n:
        let words = ["ab-" + int_to_text(i), "cd-e", "ab-" + int_to_text(i), "x"]
        let found = native_text_dictionary(words)
        set total = total + array_size(found.codes) + len(found.unique)
        let lengths = native_text_entry_ints(words, 0)
        set total = total + array_get(lengths, 0)
        let mapped = native_text_entry_map(words, 0, "-", "+", [-1])
        set total = total + len(mapped.unique[0])
        match native_text_entry_mask(words, "^ab", 0):
            Ok(hits):
                set total = total + array_count(hits)
            Err(message):
                set total = total - 1
        match native_format_instants(array_i64([i * 86400000000, 0]), "%Y-%m-%d"):
            Some(dates):
                set total = total + len(dates.unique)
            None:
                set total = total - 1
        set i = i + 1
    return total

fn main() -> Unit:
    print(kernels(300))
    print(kernels(3))
"#;
    check("text-kernels", source, "kernels", false);
}

const HOLDER: &str = "record Cell:\n    name: Text\n    parts: List[Int]\n\nrecord Holder:\n    cells: List[Cell]\n\nfn holder(size: Int) -> Holder:\n    var cells: List[Cell] = []\n    var at = 0\n    while at < size:\n        set cells = list_push(cells, Cell(\"c\" + int_to_text(at), [at]))\n        set at = at + 1\n    return Holder(cells)\n\n";

/// Reading a list of 2,048 records or more out of a record's field, in a loop, makes its native
/// list once. That list alone used to make a reclamation due, which retired it, so every turn made
/// it again, item by item (a list of 20,000 read 20,000 times took nine seconds).
#[cfg(feature = "jit")]
#[test]
fn a_big_list_in_a_record_field_is_made_once_for_a_loop() {
    let source = format!(
        "{HOLDER}fn walk(held: Holder, rounds: Int) -> Int:\n    var total = 0\n    var at = 0\n    while at < rounds:\n        set total = total + held.cells[at].parts[0]\n        set at = at + 1\n    return total\n\nfn main() -> Unit:\n    let held = holder(3000)\n    print(walk(held, 3000))\n"
    );
    let (names, reclaimed) = native_run(&source);
    assert!(names.iter().any(|name| name.contains("walk")), "{names:?}");
    assert!(reclaimed < 30, "{reclaimed} reclamations for one list");
    let output = check("field-list", &source, "walk", false);
    assert!(output.contains("4498500"), "{output}");
}

/// The same loop with texts made on the way still retires them, and reads the right items after.
#[cfg(feature = "jit")]
#[test]
fn garbage_made_beside_a_big_field_list_is_still_retired() {
    let source = format!(
        "{HOLDER}fn walk(held: Holder, rounds: Int) -> Int:\n    var total = 0\n    var at = 0\n    while at < rounds:\n        let t = held.cells[at % 2500].name + \"-\" + int_to_text(at)\n        set total = total + len(t) + held.cells[at % 2500].parts[0]\n        set at = at + 1\n    return total\n\nfn main() -> Unit:\n    let held = holder(2500)\n    print(walk(held, 40000))\n    print(held.cells[2499].name)\n"
    );
    let output = check("field-list-garbage", &source, "walk", true);
    assert!(output.contains("c2499"), "{output}");
}

/// More field lists than the arena remembers, read in turn and twice over, give their own items.
#[cfg(feature = "jit")]
#[test]
fn more_field_lists_than_the_arena_remembers_are_read_right() {
    let source = format!(
        "{HOLDER}fn walk(all: List[Holder], rounds: Int) -> Int:\n    var total = 0\n    var at = 0\n    while at < rounds:\n        let cells = all[at % len(all)].cells\n        set total = total + cells[at % len(cells)].parts[0] * (at % 7 + 1)\n        set at = at + 1\n    return total\n\nfn main() -> Unit:\n    var all: List[Holder] = []\n    while len(all) < 70:\n        set all = list_push(all, holder(len(all) + 3))\n    print(walk(all, 5000))\n    print(all[69].cells[71].name)\n"
    );
    let output = check("many-field-lists", &source, "walk", false);
    assert!(output.contains("c71"), "{output}");
}

const WORDS: &str = "record Words:\n    counts: List[Int]\n    flags: List[Bool]\n    parts: List[Float64]\n\nfn words(size: Int, first: Int) -> Words:\n    var counts: List[Int] = []\n    var flags: List[Bool] = []\n    var parts: List[Float64] = []\n    for i in range(0, size):\n        set counts = list_push(counts, first + i)\n        set flags = list_push(flags, i % 3 == 0)\n        set parts = list_push(parts, int_to_float(i) / 2.0)\n    return Words(counts, flags, parts)\n\n";

/// A list of numbers or flags in a record's field is made for machine code once, however often a
/// loop reads it: at 20,000 items read 20,000 times three over, a copy on every read would move
/// 9 GB for each run, and `check` makes about a hundred of them.
#[cfg(feature = "jit")]
#[test]
fn a_big_list_of_words_in_a_record_field_is_made_once_for_a_loop() {
    let source = format!(
        "{WORDS}fn walk(held: Words, rounds: Int) -> Float64:\n    var total = 0.0\n    var at = 0\n    while at < rounds:\n        if held.flags[at]:\n            set total = total + int_to_float(held.counts[at])\n        set total = total + held.parts[at]\n        set at = at + 1\n    return total\n\nfn main() -> Unit:\n    let held = words(20000, 5)\n    print(walk(held, 20000))\n"
    );
    let started = std::time::Instant::now();
    let output = check("word-field-list", &source, "walk", false);
    assert!(
        started.elapsed() < std::time::Duration::from_secs(30),
        "{:?}",
        started.elapsed()
    );
    assert!(output.contains("166691668"), "{output}");
}

/// The list read out of a field is not the field's to change: a name for it that is updated has
/// a list of its own, two fields never answer for each other, and a list made while texts pile
/// up around it is still right once those are retired.
#[cfg(feature = "jit")]
#[test]
fn a_list_of_words_from_a_field_is_copied_before_it_changes() {
    let source = format!(
        "{WORDS}fn walk(one: Words, two: Words, rounds: Int) -> Int:\n    var total = 0\n    var at = 0\n    while at < rounds:\n        var mine = one.counts\n        set mine[at % len(mine)] = -1\n        let said = \"n\" + int_to_text(at)\n        set total = total + mine[at % len(mine)] + one.counts[at % len(one.counts)] * (at % 7 + 1) + two.counts[at % len(two.counts)] + len(said)\n        if two.flags[at % len(two.flags)]:\n            set total = total + 1\n        set at = at + 1\n    return total\n\nfn main() -> Unit:\n    let one = words(60, 0)\n    let two = words(99, 69000)\n    print(walk(one, two, 3000))\n    print(one.counts[59])\n"
    );
    let output = check("word-field-lists", &source, "walk", false);
    assert!(output.ends_with("59\n"), "{output}");
}
