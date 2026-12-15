//! The VM runs a callee in place, inside its caller's execution, when the call would only
//! build a VM frame (see `VmHost::starts_vm_frame_directly`). A profiled run takes every
//! call through the frame loop instead, so each program here runs both ways and must give
//! the same value, or the same error code, message and trace, under every limit.

use guion_compiler::compile;
use guion_model::{Artifact, BigInt, RuntimeError, Value};
use guion_runtime::{HostPolicy, Runtime};

fn run(artifact: &Artifact, policy: &HostPolicy, profiled: bool) -> Result<Value, RuntimeError> {
    let runtime = if profiled {
        Runtime::vm_only().with_sampled_runtime_profile()
    } else {
        Runtime::vm_only()
    };
    let mut instance = runtime.load(artifact.clone(), policy.clone()).unwrap();
    instance.invoke("main", vec![])
}

/// Runs `main` in place and through the frame loop; returns the in-place result.
fn same_both_ways(
    label: &str,
    artifact: &Artifact,
    policy: &HostPolicy,
) -> Result<Value, RuntimeError> {
    let in_place = run(artifact, policy, false);
    let looped = run(artifact, policy, true);
    match (&in_place, &looped) {
        (Ok(a), Ok(b)) => assert_eq!(a, b, "{label}: values differ"),
        (Err(a), Err(b)) => {
            assert_eq!(a.code, b.code, "{label}: error codes differ");
            assert_eq!(a.message, b.message, "{label}: messages differ");
            assert_eq!(a.trace, b.trace, "{label}: traces differ");
        }
        _ => panic!("{label}: in place {in_place:?}, through the frame loop {looped:?}"),
    }
    in_place
}

fn artifact(name: &str, source: &str) -> Artifact {
    compile(name, source).unwrap_or_else(|error| panic!("{name}: {error:?}"))
}

const CHAIN: &str = "fn down(n: Int, d: Int) -> Int:\n    if n == 0:\n        return 100 / d\n    return down(n - 1, d) + 1\n\nfn main() -> Int:\n    return down(DEPTH, DIVISOR)\n";

fn chain(depth: usize, divisor: i64) -> Artifact {
    artifact(
        "chain.gu",
        &CHAIN
            .replace("DEPTH", &depth.to_string())
            .replace("DIVISOR", &divisor.to_string()),
    )
}

#[test]
fn deep_call_chains_return_the_same_value() {
    let policy = HostPolicy {
        call_depth_limit: 5_000,
        ..HostPolicy::default()
    };
    // Shallower than one in-place run, exactly at it, just past it, and many times past it.
    for depth in [1, 5, 11, 12, 13, 24, 25, 100, 4_000] {
        let value = same_both_ways(&format!("depth {depth}"), &chain(depth, 4), &policy).unwrap();
        assert_eq!(
            value,
            Value::Int(BigInt::from_i64(25 + depth as i64)),
            "depth {depth}"
        );
    }
}

#[test]
fn an_error_deep_in_a_chain_has_the_same_trace() {
    let policy = HostPolicy {
        call_depth_limit: 5_000,
        ..HostPolicy::default()
    };
    for depth in [0, 3, 11, 12, 13, 30, 300] {
        let error = same_both_ways(&format!("depth {depth}"), &chain(depth, 0), &policy)
            .expect_err("dividing by zero fails");
        // The failing instruction, one call site per level, and main's own call.
        assert!(
            error.trace.len() > depth,
            "depth {depth}: trace {:?}",
            error.trace
        );
    }
}

#[test]
fn the_call_depth_limit_is_reached_at_the_same_call() {
    for limit in [2, 5, 12, 13, 14, 25, 64] {
        let policy = HostPolicy {
            call_depth_limit: limit,
            ..HostPolicy::default()
        };
        let error = same_both_ways(&format!("limit {limit}"), &chain(200, 4), &policy)
            .expect_err("the chain is deeper than the limit");
        assert_eq!(error.code, "R_CALL_DEPTH", "limit {limit}");
    }
}

#[test]
fn instruction_and_allocation_limits_stop_at_the_same_point() {
    let source = "fn leaf(xs: List[Int], i: Int) -> List[Int]:\n    return list_push(xs, i * 3)\n\nfn middle(xs: List[Int], i: Int) -> List[Int]:\n    if i % 7 == 0:\n        return leaf(leaf(xs, i), i + 1)\n    return leaf(xs, i)\n\nfn grow(xs: List[Int], n: Int) -> List[Int]:\n    if n == 0:\n        return xs\n    return grow(middle(xs, n), n - 1)\n\nfn main() -> Int:\n    var total = 0\n    var round = 0\n    while round < 20:\n        let xs = grow([], 40)\n        set total = total + len(xs) + xs[0]\n        set round = round + 1\n    return total\n";
    let program = artifact("limits.gu", source);
    let unlimited = same_both_ways("no limit", &program, &HostPolicy::default()).unwrap();
    assert!(matches!(unlimited, Value::Int(_)));
    let mut stopped = 0;
    for instruction_limit in (1..=60).map(|step| step * 997) {
        let policy = HostPolicy {
            instruction_limit,
            ..HostPolicy::default()
        };
        if same_both_ways(
            &format!("{instruction_limit} instructions"),
            &program,
            &policy,
        )
        .is_err()
        {
            stopped += 1;
        }
    }
    assert!(stopped > 0, "some instruction limits stop the program");
    stopped = 0;
    for allocation_limit_bytes in (1..=40).map(|step| step * 512) {
        let policy = HostPolicy {
            allocation_limit_bytes,
            ..HostPolicy::default()
        };
        if same_both_ways(
            &format!("{allocation_limit_bytes} bytes"),
            &program,
            &policy,
        )
        .is_err()
        {
            stopped += 1;
        }
    }
    assert!(stopped > 0, "some allocation limits stop the program");
}

#[test]
fn callbacks_and_function_values_inside_in_place_calls() {
    let source = "fn twice(x: Int) -> Int:\n    return x * 2\n\nfn apply(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(x)\n\nfn level(n: Int) -> Int:\n    if n == 0:\n        let ys = map_list([1, 2, 3], twice)\n        return ys[0] + ys[1] + ys[2] + apply(twice, 5)\n    return level(n - 1) + n\n\nfn main() -> Int:\n    return level(30)\n";
    let program = artifact("callbacks.gu", source);
    let value = same_both_ways("callbacks", &program, &HostPolicy::default()).unwrap();
    assert_eq!(value, Value::Int(BigInt::from_i64(12 + 10 + 465)));
}
