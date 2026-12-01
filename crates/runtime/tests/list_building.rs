//! Functions that build lists in machine code: `list_push` into a local in a loop, `list_set` on
//! it, lists made fresh each round, and `list_argsort`. Every program gives the same output,
//! error, message and trace with machine code on and off, and the same allocation and step
//! charges (a limit sweep stops both at the same place).

#![allow(dead_code)]

mod sort_support;

use guion_compiler::compile;
use guion_runtime::{HostPolicy, Runtime};
use sort_support::{both_with, policy};

/// Runs `source` with machine code on and off, checks the two agree, and returns the output and
/// the names of the functions that had machine code.
fn same_compiled(source: &str) -> (String, Vec<String>) {
    let artifact = compile("list-building.gu", source)
        .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
    let mut instance = Runtime::new()
        .load(artifact.clone(), policy())
        .expect("native runtime loads");
    instance.invoke("main", vec![]).expect("native run");
    let output = instance.take_output();
    let names = instance.native_function_names();
    let mut vm = Runtime::vm_only().load(artifact, policy()).unwrap();
    vm.invoke("main", vec![]).expect("VM run");
    assert_eq!(output, vm.take_output());
    (output, names)
}

fn assert_compiled(names: &[String], expected: &[&str]) {
    for name in expected {
        assert!(
            names.iter().any(|candidate| candidate == name),
            "`{name}` should have machine code: {names:?}"
        );
    }
}

/// Runs the source under a sweep of step and allocation limits and requires the two tiers to
/// stop at the same place with the same error.
fn sweep_limits(source: &str, steps: std::ops::Range<u64>, step_by: usize, allocations: &[usize]) {
    for limit in steps.step_by(step_by) {
        let result = both_with(
            source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
    for limit in allocations {
        let result = both_with(
            source,
            HostPolicy {
                allocation_limit_bytes: *limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
}

// ---- Allocation counted from the thread's own charges ----

#[test]
fn a_bridged_list_operation_beside_a_task_that_allocates_matches_the_vm() {
    // The task charges the shared allocation pool while the parent runs list operations through
    // the bridge. What those operations charged is counted from the parent's own charges, not
    // from the difference of the pool, so a replay gives back exactly that much.
    let source = "fn churn(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    return len(xs)\n\nfn joined(a: List[Int], b: List[Int], k: Int) -> Int:\n    let both = list_concat(a, b)\n    let r = list_reverse(both)\n    return len(r) + list_sum(r) + k * 3037000500 * 3037000500 - k * 3037000500 * 3037000500\n\nfn main() -> Unit:\n    var total = 0\n    together:\n        let t = start(churn, 4000)\n        var i = 0\n        while i < 300:\n            set total = total + joined([1, 2, 3, i], [4, 5], i)\n            set i = i + 1\n        let r = wait(t)\n        if is_ok(r):\n            set total = total + unwrap(r)\n    print(total)\n";
    let generous = HostPolicy {
        allocation_limit_bytes: 400_000_000,
        ..policy()
    };
    for _ in 0..5 {
        let result = both_with(source, generous.clone());
        assert_eq!(result.native, result.vm);
        result.native.expect("runs");
    }
    for limit in [900_000, 200_000, 80_000, 30_000, 9_000, 2_000, 300] {
        let result = both_with(
            source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(
            result.native.is_ok(),
            result.vm.is_ok(),
            "allocation limit {limit}"
        );
        if let (Err(native), Err(vm)) = (&result.native, &result.vm) {
            assert_eq!(native.0, vm.0, "allocation limit {limit}");
        }
    }
}
