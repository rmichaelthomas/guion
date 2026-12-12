//! The text operations machine code asks the runtime for (length, find, slice, equality,
//! concatenation, scalars, number-to-text of an Int or a Float64) give the interpreter's results
//! and charges: every program runs with machine code on and off and must agree on output, error,
//! trace, and the smallest instruction and allocation limits (and the run one below each).

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{build_artifact, policy, same_tiers};

fn native_names(source: &str) -> Vec<String> {
    let mut instance = guion_runtime::Runtime::new()
        .load(build_artifact(source), policy())
        .expect("loads");
    let _ = instance.invoke("main", vec![]);
    instance.native_function_names()
}

fn check(label: &str, source: &str, callee: &str) -> String {
    let names = native_names(source);
    assert!(
        names.iter().any(|name| name.contains(callee)),
        "{label}: {callee} did not run as machine code: {names:?}\n{source}"
    );
    match same_tiers(label, source, true) {
        Ok(output) => output,
        Err(error) => error,
    }
}

#[cfg(feature = "jit")]
#[test]
fn ascii_and_non_ascii_slices_and_finds_agree() {
    let source = "fn probe(n: Int, words: List[Text]) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let w = words[i % len(words)]\n        let a = text_slice(w, 0, len(w))\n        let b = text_slice(w, 1, len(w))\n        let c = text_slice(w, 0, 2)\n        set total = total + len(a) + len(b) + len(c) + text_find(w, \"l\", 0) + text_find(w, \"é\", 1)\n        if a == w and b != w:\n            set total = total + 1\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    let words = [\"hello\", \"héllo\", \"ll\", \"日本語ll\", \"\", \"x\"]\n    print(probe(30, words))\n    print(probe(0, words))\n";
    check("slices", source, "probe");
}

#[cfg(feature = "jit")]
#[test]
fn an_out_of_range_slice_and_find_raise_the_same_errors() {
    let source = "fn bad(w: Text, n: Int) -> Text:\n    var out = \"\"\n    var i = 0\n    while i < n:\n        set out = text_slice(w, 0, i)\n        set i = i + 1\n    return out\n\nfn main() -> Unit:\n    print(bad(\"abcd\", 4))\n    print(bad(\"abcd\", 9))\n";
    check("slice-error", source, "bad");
    let source = "fn bad(w: Text, from: Int) -> Int:\n    return text_find(w, \"b\", from)\n\nfn main() -> Unit:\n    print(bad(\"abcd\", 1))\n    print(bad(\"abcd\", 9))\n";
    let _ = same_tiers("find-error", source, true);
}

#[cfg(feature = "jit")]
#[test]
fn text_chars_of_ascii_and_wide_text_agree() {
    let source = "fn spell(n: Int, t: Text) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let cs = text_chars(t + int_to_text(i))\n        set total = total + len(cs) + len(cs[0])\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(spell(40, \"abc\"))\n    print(spell(40, \"日本\"))\n    print(text_chars(\"aé日\"))\n";
    check("chars", source, "spell");
}

#[cfg(feature = "jit")]
#[test]
fn float_text_in_machine_code_matches_the_interpreter() {
    let source = "fn show(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let x = int_to_float(i) * 0.37 - 1.5\n        let t = float_to_text(x)\n        set total = total + len(t)\n        if text_find(t, \".\", 0) >= 0:\n            set total = total + 1\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(show(120))\n    print(float_to_text(1.0e20))\n    print(float_to_text(0.00001234))\n    print(float_to_text(-0.0))\n    print(float_to_text(123456789.125))\n";
    check("float-text", source, "show");
}

#[test]
fn concatenation_over_the_text_limit_raises_the_same_error() {
    let source = "fn grow(n: Int) -> Int:\n    var t = \"x\"\n    var i = 0\n    while i < n:\n        set t = t + t\n        set i = i + 1\n    return len(t)\n\nfn main() -> Unit:\n    print(grow(10))\n    print(grow(40))\n";
    let _ = same_tiers("concat-limit", source, false);
}

#[cfg(feature = "jit")]
#[test]
fn array_filter_take_and_full_run_in_machine_code_like_the_interpreter() {
    let source = "fn pick(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let xs = array_i64_range(0, 20 + i, 1)\n        let mask = array_bool_full([20 + i], true)\n        let kept = array_filter(xs, mask)\n        let rows = array_i64_range(0, 3, 1)\n        let few = array_take(xs, rows)\n        let ones = array_bool_full([4 + i], true)\n        set total = total + array_size(kept) + array_size(few) + array_size(ones) + array_get(kept, 0)\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(pick(12))\n    print(pick(0))\n";
    check("array-select", source, "pick");
}

#[test]
fn array_filter_take_and_full_raise_the_same_errors() {
    let source = "fn bad(k: Int) -> Int:\n    let xs = array_i64_range(0, 5, 1)\n    let mask = array_bool_full([5], false)\n    let all = array_bool_full([k], true)\n    return array_size(array_filter(xs, all)) + array_size(array_filter(xs, mask))\n\nfn main() -> Unit:\n    print(bad(5))\n    print(bad(3))\n";
    let _ = same_tiers("filter-shape", source, false);
    let source = "fn bad(k: Int) -> Int:\n    let xs = array_i64_range(0, 5, 1)\n    return array_size(array_take(xs, array_i64_range(0, k, 1)))\n\nfn main() -> Unit:\n    print(bad(5))\n    print(bad(9))\n";
    let _ = same_tiers("take-index", source, false);
}

#[cfg(feature = "jit")]
#[test]
fn a_function_that_joins_a_list_it_pushed_to_and_takes_rows_from_the_interpreter() {
    let source = "fn lines(keys: List[Text], cells: List[List[Text]], count: Int) -> Text:\n    var lines: List[Text] = []\n    var offset = 0\n    while offset < count:\n        var pieces: List[Text] = []\n        var index = 0\n        while index < len(keys):\n            set pieces = list_push(pieces, keys[index] + cells[index][offset])\n            set index = index + 1\n        set lines = list_push(lines, \"{\" + text_join_native(pieces, \",\") + \"}\")\n        set offset = offset + 1\n    return text_join_native(lines, \"\\n\") + \"\\n\"\n\nfn main() -> Unit:\n    var cells: List[List[Text]] = []\n    var c = 0\n    while c < 3:\n        var column: List[Text] = []\n        var r = 0\n        while r < 40:\n            set column = list_push(column, int_to_text(c * 100 + r))\n            set r = r + 1\n        set cells = list_push(cells, column)\n        set c = c + 1\n    print(lines([\"a:\", \"b:\", \"c:\"], cells, 40))\n    print(lines([\"a:\", \"b:\", \"c:\"], cells, 0))\n    print(lines([\"a:\"], cells, 41))\n";
    let names = native_names(source);
    assert!(
        names.iter().any(|name| name.contains("lines")),
        "lines did not run as machine code: {names:?}"
    );
    let _ = same_tiers("rows-in", source, false);
}
