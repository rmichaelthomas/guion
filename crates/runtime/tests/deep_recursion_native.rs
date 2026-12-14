//! Recursion in machine code under a call depth limit above the 256 levels the thread's own stack
//! is sure to hold: native calls run on a stack sized from the limit, and the limit is still
//! enforced exactly (same code, message and trace as the interpreter), at any depth.

#![cfg(feature = "jit")]

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{build_artifact, run_with, RunResult};

fn deep(limit: usize) -> HostPolicy {
    HostPolicy {
        call_depth_limit: limit,
        instruction_limit: 200_000_000,
        max_parallelism: 4,
        ..HostPolicy::default()
    }
}

fn both(source: &str, policy: HostPolicy) -> (RunResult, RunResult, usize) {
    let (native, calls) = run_with(Runtime::new(), source, policy.clone());
    let (vm, _) = run_with(Runtime::vm_only(), source, policy);
    (native, vm, calls)
}

fn native_names(source: &str, policy: HostPolicy) -> Vec<String> {
    let mut instance = Runtime::new()
        .load(build_artifact(source), policy)
        .expect("artifact loads");
    instance.invoke("main", vec![]).ok();
    instance.native_function_names()
}

const FIB: &str = "fn fib(n: Int) -> Int:\n    if n < 2:\n        return n\n    return fib(n - 1) + fib(n - 2)\n\nfn main() -> Unit:\n    print(fib(22))\n";

#[test]
fn fib_has_machine_code_under_a_limit_of_a_thousand() {
    let (native, vm, calls) = both(FIB, deep(1000));
    assert_eq!(native, vm);
    assert_eq!(native.unwrap(), "17711\n");
    assert!(calls > 0);
    assert!(native_names(FIB, deep(1000)).contains(&"fib".to_owned()));
}

#[test]
fn the_depth_limit_stops_native_recursion_exactly_at_any_limit() {
    let source = "fn down(n: Int) -> Int:\n    if n == 0:\n        return 0\n    return down(n - 1) + 1\n\nfn main() -> Unit:\n    print(down(DEPTH))\n";
    for limit in [257_usize, 300, 1000, 5000, 100_000] {
        for depth in [limit - 3, limit - 2, limit - 1, limit, limit + 5] {
            let program = source.replace("DEPTH", &depth.to_string());
            let (native, vm, calls) = both(&program, deep(limit));
            assert_eq!(native, vm, "limit {limit}, depth {depth}");
            assert!(calls > 0, "limit {limit}: machine code ran");
            if let Err((code, message, _)) = &native {
                assert_eq!(code, "R_CALL_DEPTH");
                assert_eq!(message, &format!("call depth exceeds {limit}"));
            }
        }
    }
}

#[test]
fn runaway_recursion_gives_the_same_error_and_trace() {
    let source = "fn forever(n: Int) -> Int:\n    return forever(n + 1) + 1\n\nfn main() -> Unit:\n    print(1)\n    print(forever(0))\n";
    for limit in [300_usize, 2000, 50_000] {
        let (native, vm, _) = both(source, deep(limit));
        assert_eq!(native, vm, "limit {limit}");
        let (code, _, trace) = native.unwrap_err();
        assert_eq!(code, "R_CALL_DEPTH");
        assert!(trace.len() >= limit, "the trace has every frame");
    }
}

#[test]
fn mutual_recursion_with_lists_text_and_records_matches() {
    let source = "record P:\n    x: Int\n    y: Int\n\nfn even(n: Int, xs: List[Int], t: Text, p: P) -> Int:\n    if n == 0:\n        return len(xs) + len(t) + p.x\n    return odd(n - 1, xs, t, p) + p.y\n\nfn odd(n: Int, xs: List[Int], t: Text, p: P) -> Int:\n    if n == 0:\n        return 0 - len(xs)\n    return even(n - 1, xs, t, p)\n\nfn main() -> Unit:\n    print(even(1500, [1, 2, 3], \"ab\", P(4, 1)))\n    print(odd(4001, [1], \"\", P(0, 2)))\n";
    for limit in [1000_usize, 3000, 10_000] {
        let (native, vm, calls) = both(source, deep(limit));
        assert_eq!(native, vm, "limit {limit}");
        assert!(calls > 0);
    }
}

#[test]
fn recursion_through_a_higher_order_call_matches() {
    // Each level re-enters machine code from the host (map_list runs the function per item), so
    // the nested entries check the stack that is left. The interpreter recurses on the thread's
    // stack for each nested map_list, so both tiers run on a thread with room for that.
    std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(recursion_through_a_higher_order_call)
        .unwrap()
        .join()
        .unwrap();
}

fn recursion_through_a_higher_order_call() {
    let source = "fn depth(n: Int) -> Int:\n    if n == 0:\n        return 0\n    let ys = map_list([n - 1], depth)\n    return ys[0] + 1\n\nfn main() -> Unit:\n    print(depth(DEPTH))\n";
    for (limit, depth) in [
        (1000_usize, 400_usize),
        (1000, 600),
        (4000, 1990),
        (4000, 2100),
    ] {
        let program = source.replace("DEPTH", &depth.to_string());
        let (native, vm, _) = both(&program, deep(limit));
        assert_eq!(native, vm, "limit {limit}, depth {depth}");
    }
}

#[test]
fn deep_recursion_stops_at_the_same_instruction_and_allocation_limits() {
    let source = "fn build(n: Int) -> List[Int]:\n    if n == 0:\n        return []\n    return list_push(build(n - 1), n)\n\nfn main() -> Unit:\n    print(len(build(700)))\n";
    let at = |native: bool, steps: u64, bytes: usize| {
        let policy = HostPolicy {
            instruction_limit: steps,
            allocation_limit_bytes: bytes,
            ..deep(1000)
        };
        let runtime = if native {
            Runtime::new()
        } else {
            Runtime::vm_only()
        };
        run_with(runtime, source, policy).0
    };
    let (full, vm, _) = both(source, deep(1000));
    assert_eq!(full, vm);
    for steps in (0..12_000).step_by(397) {
        assert_eq!(
            at(true, steps, usize::MAX),
            at(false, steps, usize::MAX),
            "steps {steps}"
        );
    }
    for bytes in (0..80_000).step_by(1931) {
        assert_eq!(
            at(true, 200_000_000, bytes),
            at(false, 200_000_000, bytes),
            "bytes {bytes}"
        );
    }
}

#[test]
fn deep_recursion_in_parallel_map_workers_matches() {
    let source = "import \"std:process\"\n\nfn down(n: Int) -> Int:\n    if n == 0:\n        return 0\n    return down(n - 1) + 1\n\nfn main() -> Unit:\n    print(parallel_map([500, 900, 1200, 50], down, 4))\n";
    let (native, vm, _) = both(source, deep(1000));
    assert_eq!(native, vm);
}
