//! Closures (functions that capture values) as keys, comparators and workers of the sorts and of
//! `parallel_map` and `try_parallel_map`. Every program gives the same output, error, message and
//! trace with machine code on and off.

mod sort_support;

use guion_compiler::{compile, compile_project_with_roots};
use guion_runtime::{CancellationToken, HostPolicy, Runtime};
use sort_support::{both_with, policy, same, BUILD};
use std::collections::HashMap;
use std::path::Path;

#[test]
fn closures_capture_ints_floats_bools_text_lists_and_records_as_sort_keys() {
    let source = "record Weights:\n    scale: Int\n\nfn main() -> Unit:\n    let k = 3\n    let f = 0.5\n    let flip = true\n    let table = [9, 8, 7, 6, 5, 4, 3, 2, 1, 0]\n    let w = Weights(2)\n    let prefix = \"n\"\n    let xs = [4, 9, 1, 7, 2, 8]\n    fn bykey(x: Int) -> Int:\n        if flip:\n            return table[x]\n        return x\n    print(sort_by(xs, fn(x: Int) -> Int: (x * k) % 5))\n    print(sort_by(xs, fn(x: Int) -> Float64: f * int_to_float(x % 3)))\n    print(sort_by(xs, bykey))\n    print(sort_by(xs, fn(x: Int) -> Text: prefix + int_to_text(x % 4)))\n    print(sort_by_int_key(xs, fn(x: Int) -> Int: x * w.scale % 7))\n    print(sort_by(xs, fn(a: Int, b: Int) -> Int: (a - b) * k * w.scale))\n    print(merge_sorted_by_int_key([[1, 5, 9], [2, 3, 8]], fn(x: Int) -> Int: x * k))\n";
    let out = same(source);
    assert!(out.contains("[9, 8, 7"), "{out}");
}

#[test]
fn a_capturing_closure_held_in_a_variable_sorts_too() {
    let source = "fn main() -> Unit:\n    let k = 2\n    let key = fn(x: Int) -> Int: x * k\n    let cmp = fn(a: Int, b: Int) -> Int: a % k - b % k\n    print(sort_by_int_key([3, 1, 2, 9], key))\n    print(sort_by([3, 1, 2, 9], key))\n    print(sort_by([3, 1, 2, 9], cmp))\n    print(merge_sorted_by_int_key([[1, 4], [2, 3]], key))\n";
    same(source);
}

#[test]
fn merge_sorted_by_int_key_with_a_capturing_key_matches_and_reports_unsorted_feeds() {
    let source = "fn main() -> Unit:\n    let k = 10\n    let feeds = [[1, 4, 9], [2, 3, 10], [5]]\n    print(merge_sorted_by_int_key(feeds, fn(x: Int) -> Int: x * k))\n    print(merge_sorted_by_int_key(feeds, fn(x: Int) -> Int: x * k % 7))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap_err().0, "R_SORT_ORDER");
}

#[test]
fn parallel_map_with_a_capturing_closure_matches_the_vm() {
    let source = "fn main() -> Unit:\n    let k = 7\n    let name = \"n\"\n    let table = [10, 20, 30]\n    let items = list_range(0, 40)\n    print(parallel_map(items, fn(x: Int) -> Int: x * k + table[x % 3], 4))\n    print(parallel_map(items, fn(x: Int) -> Text: name + int_to_text(x + k), 3))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    let out = result.native.expect("runs");
    assert!(out.contains("27"), "{out}");
}

#[test]
fn parallel_map_captures_records_lists_text_and_closures() {
    let source = "record Settings:\n    scale: Int\n    label: Text\n\nfn main() -> Unit:\n    let s = Settings(3, \"v\")\n    let xs = [1, 2, 3]\n    let text = \"abc\"\n    let add = fn(a: Int) -> Int: a + s.scale\n    print(parallel_map([1, 2, 3, 4], fn(x: Int) -> Text: s.label + int_to_text(add(x) * len(xs)) + text, 2))\n    print(parallel_map([1.5, 2.5], fn(x: Float64) -> Float64: x * 2.0, 2))\n";
    let out = same(source);
    assert!(out.contains("v12abc"), "{out}");
}

#[test]
fn parallel_map_with_a_failing_item_and_a_capture_reports_the_same_error() {
    let source = "fn main() -> Unit:\n    let k = 100\n    let r = parallel_map([5, 0, 2], fn(x: Int) -> Int: k / x, 2)\n    print(r)\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    result.native.expect("runs");
}

#[test]
fn try_parallel_map_reports_each_failing_item_with_a_capture() {
    let source = "import \"std:process\"\n\nfn main() -> Unit:\n    let k = 100\n    let rs = try_parallel_map([5, 0, 2, 0], fn(x: Int) -> Int: k / x, Workers(2, 0, 0))\n    print(len(rs))\n    print(rs)\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    let out = result.native.expect("runs");
    assert!(out.contains("R_DIV_ZERO"), "{out}");
}

#[test]
fn try_parallel_map_deadlines_with_a_capture_stop_the_slow_item() {
    let source = "import \"std:process\"\n\nfn main() -> Unit:\n    let step = 1\n    fn spin(n: Int) -> Int:\n        var i = 0\n        while i < n:\n            set i = i + step\n        return i\n    let rs = try_parallel_map([10, 4000000000, 20], spin, Workers(at_once=3, each_ms=400, all_ms=0))\n    print(len(rs))\n    print(rs[0])\n    print(rs[2])\n    print(is_ok(rs[1]))\n";
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    let out = result.native.expect("runs");
    assert!(out.ends_with("false\n"), "{out}");
}

#[test]
fn a_parallel_closure_cannot_capture_a_task_or_a_native_resource() {
    // A task made in a `together:` block cannot be sent to a worker thread.
    let source = "fn work(n: Int) -> Int:\n    return n + 1\n\nfn main() -> Unit:\n    together:\n        let t = start(work, 1)\n        let r = parallel_map([1, 2], fn(x: Int) -> Int: x + len([t]), 2)\n        print(r)\n";
    let error = compile("refuse.gu", source).expect_err("a captured task is refused");
    assert_eq!(error.code, "E_FN_CLOSURE");
    assert!(error.message.contains("`t`"), "{}", error.message);
    assert!(error.message.contains("Task"), "{}", error.message);
}

#[test]
fn a_native_resource_capture_is_refused_by_name_in_a_literal_and_when_the_call_runs_otherwise() {
    let prefix = "import \"std:toml\"\n\nfn main() -> Unit:\n    let parsed = toml_parse(\"a = 1\")\n    let doc = unwrap(parsed)\n";
    let literal = format!(
        "{prefix}    print(parallel_map([1, 2], fn(x: Int) -> Int: x + len(unwrap(toml_keys(doc, []))), 2))\n"
    );
    let dir = std::env::temp_dir().join(format!("guion-resource-capture-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), &literal).unwrap();
    let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let error =
        compile_project_with_roots(&dir.join("main.gu"), &dir, Some(&stdlib), &HashMap::new())
            .expect_err("a captured resource is refused");
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(error.code, "E_FN_CLOSURE");
    assert!(error.message.contains("`doc`"), "{}", error.message);
    assert!(error.message.contains("TomlDocument"), "{}", error.message);

    let through_variable = format!(
        "{prefix}    let f = fn(x: Int) -> Int: x + len(unwrap(toml_keys(doc, [])))\n    print(parallel_map([1, 2], f, 2))\n"
    );
    let result = both_with(&through_variable, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap_err().0, "R_FN_CLOSURE");
}

#[test]
fn a_capturing_key_error_keeps_its_code_message_and_trace() {
    let source = format!(
        "{BUILD}fn main() -> Unit:\n    let k = 5\n    print(sort_by_int_key(build(60), fn(x: Int) -> Int: 100 / (x - 50) + k))\n"
    );
    let result = both_with(&source, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap_err().0, "R_DIV_ZERO");
}

#[test]
fn capturing_step_and_allocation_limits_in_sorts_match_the_vm() {
    let source = format!(
        "{BUILD}fn key(x: Int) -> Int:\n    return x % 10\n\nfn main() -> Unit:\n    let k = 3\n    let xs = build(120)\n    print(len(sort_by(xs, key)))\n    print(len(sort_by(xs, fn(a: Int, b: Int) -> Int: a % k - b % k)))\n    print(len(sort_by_int_key(xs, fn(x: Int) -> Int: x + k)))\n"
    );
    let mut stopped = 0;
    for limit in (200..20_000).step_by(211) {
        let result = both_with(
            &source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
        if result.vm.is_err() {
            stopped += 1;
        }
    }
    assert!(stopped > 10);
    for limit in [2_000_000, 200_000, 40_000, 20_000, 10_000, 6_000, 3_000] {
        let result = both_with(
            &source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
}

#[test]
fn capturing_a_cancelled_sort_stops_with_machine_code_on_and_off() {
    let source = format!(
        "{BUILD}fn main() -> Unit:\n    let k = 3\n    print(len(sort_by(build(5000), fn(a: Int, b: Int) -> Int: a % k - b % k)))\n"
    );
    let artifact = compile("sort.gu", &source).unwrap();
    for runtime in [Runtime::new(), Runtime::vm_only()] {
        let mut instance = runtime.load(artifact.clone(), policy()).unwrap();
        let token = CancellationToken::new();
        token.cancel();
        let error = instance
            .invoke_with_cancellation("main", vec![], token)
            .unwrap_err();
        assert_eq!(error.code, "R_CANCELLED");
    }
}
