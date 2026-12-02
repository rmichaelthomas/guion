//! The allocation and instruction limits of `parallel_map` and `try_parallel_map` are
//! deterministic: the items count against the budget in index order, as if they had run one after
//! the other, so the same program under the same limits gives the same output, error, trace and
//! charges on every run, with any number of workers, in machine code and on the interpreter.
//! Each program is swept across the edge of its limits; every run at a limit is compared with the
//! single-worker interpreter run at that limit.

mod sort_support;

use guion_model::Artifact;
use guion_runtime::{HostPolicy, Runtime};
use sort_support::{build_artifact, RunResult};

fn policy(allocation: u64, instructions: u64) -> HostPolicy {
    HostPolicy {
        max_parallelism: 8,
        allocation_limit_bytes: allocation as usize,
        instruction_limit: instructions,
        ..HostPolicy::default()
    }
}

const ROOMY_ALLOCATION: u64 = 64 * 1024 * 1024;
const ROOMY_STEPS: u64 = 50_000_000;

/// Whether a run got through without a limit stopping any part of it. A program that reports
/// each item's result succeeds as a program when an item hits a limit, so the output decides.
fn within_limits(result: &RunResult) -> bool {
    match result {
        Ok(output) => !output.contains("_LIMIT"),
        Err(_) => false,
    }
}

fn run(runtime: &Runtime, artifact: &Artifact, policy: HostPolicy) -> RunResult {
    let mut instance = runtime
        .load(artifact.clone(), policy)
        .expect("artifact loads");
    match instance.invoke("main", vec![]) {
        Ok(_) => Ok(instance.take_output()),
        Err(error) => Err((
            error.code.to_string(),
            error.message,
            error
                .trace
                .iter()
                .map(|span| (span.line, span.column))
                .collect(),
        )),
    }
}

struct Program {
    name: &'static str,
    source: String,
}

fn programs() -> Vec<Program> {
    let build = "fn build(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i * 3)\n        set i = i + 1\n    return xs\n\n";
    let text = "fn shout(n: Int) -> Text:\n    var s = \"\"\n    var i = 0\n    while i < n:\n        set s = s + \"ab\"\n        set i = i + 1\n    return s\n\n";
    let make = |name: &'static str, body: &str| Program {
        name,
        source: body.replace("BUILD ", build).replace("TEXT ", text),
    };
    vec![
        make(
            "items of differing sizes",
            "BUILD fn work(n: Int) -> Int:\n    return len(build(n))\n\nfn main() -> Unit:\n    print(parallel_map([1, 40, 3, 90, 5, 12, 2, 70], work, WORKERS))\n",
        ),
        make(
            "a failing item in the middle",
            "BUILD fn work(n: Int) -> Int:\n    let xs = build(n)\n    return 100 / (len(xs) - 5)\n\nfn main() -> Unit:\n    print(parallel_map([1, 40, 5, 90, 3, 12, 2, 70], work, WORKERS))\n",
        ),
        make(
            "text built in the items",
            "TEXT fn work(n: Int) -> Int:\n    return len(shout(n))\n\nfn main() -> Unit:\n    print(parallel_map([3, 30, 1, 60, 8, 2, 45, 4], work, WORKERS))\n",
        ),
        make(
            "a closure with captures",
            "BUILD fn main() -> Unit:\n    let k = 7\n    let table = build(5)\n    let name = \"n\"\n    let r = parallel_map([2, 30, 4, 55, 1, 9], fn(x: Int) -> Int: len(build(x)) * k + table[x % 3] + len(name), WORKERS)\n    print(r)\n",
        ),
        make(
            "output written by the items",
            "BUILD fn work(n: Int) -> Int:\n    print(n)\n    return len(build(n))\n\nfn main() -> Unit:\n    print(parallel_map([4, 25, 2, 60, 7, 1], work, WORKERS))\n",
        ),
        make(
            "per-item results with a fault in the middle",
            "import \"std:process\"\n\nBUILD fn work(n: Int) -> Int:\n    let xs = build(n)\n    return 100 / (len(xs) - 6)\n\nfn main() -> Unit:\n    let rs = try_parallel_map([1, 50, 6, 90, 2, 30, 3, 70], work, Workers(WORKERS, 0, 0))\n    print(rs)\n",
        ),
        make(
            "per-item results, items of differing sizes",
            "import \"std:process\"\n\nBUILD fn work(n: Int) -> Int:\n    return len(build(n))\n\nfn main() -> Unit:\n    let rs = try_parallel_map([2, 80, 5, 120, 1, 9, 3, 60], work, Workers(WORKERS, 0, 0))\n    print(rs)\n    print(len(rs))\n",
        ),
        make(
            "a parallel call inside an item",
            "BUILD fn inner(n: Int) -> Int:\n    return len(build(n))\n\nfn outer(n: Int) -> Int:\n    let r = parallel_map([n, n + 2, 1, n * 2], inner, 2)\n    if is_ok(r):\n        return len(unwrap(r))\n    return 0 - 1\n\nfn main() -> Unit:\n    print(parallel_map([3, 20, 2, 30, 4], outer, WORKERS))\n",
        ),
        make(
            "records and floats",
            "record Pt:\n    x: Int\n    y: Int\n\nBUILD fn work(n: Int) -> Pt:\n    return Pt(len(build(n)), n)\n\nfn half(x: Float64) -> Float64:\n    return x * 0.5\n\nfn main() -> Unit:\n    print(parallel_map([2, 33, 4, 21], work, WORKERS))\n    print(parallel_map([1.5, 2.5, 3.5], half, WORKERS))\n",
        ),
    ]
}

/// The program with `workers` workers.
fn with_workers(program: &Program, workers: usize) -> String {
    let mut source = program.source.replace("WORKERS", &workers.to_string());
    // `Workers(1, 0, 0)` and a bare `1` are both valid; nothing else to adapt.
    source.shrink_to_fit();
    source
}

fn artifacts(program: &Program) -> Vec<(usize, Artifact)> {
    [1, 2, 4, 8]
        .into_iter()
        .map(|workers| (workers, build_artifact(&with_workers(program, workers))))
        .collect()
}

/// The smallest value of one limit under which the single-worker interpreter run succeeds.
fn smallest(artifact: &Artifact, allocation: bool) -> u64 {
    let make = |value: u64| {
        if allocation {
            policy(value, ROOMY_STEPS)
        } else {
            policy(ROOMY_ALLOCATION, value)
        }
    };
    let vm = Runtime::vm_only();
    let ceiling = if allocation {
        ROOMY_ALLOCATION
    } else {
        ROOMY_STEPS
    };
    assert!(
        within_limits(&run(&vm, artifact, make(ceiling))),
        "the program runs under roomy limits"
    );
    let (mut low, mut high) = (0, ceiling);
    while low < high {
        let middle = (low + high) / 2;
        if within_limits(&run(&vm, artifact, make(middle))) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

/// Limits to try for a program whose edge is `edge`: every one near it, and some far below.
fn limits_around(edge: u64) -> Vec<u64> {
    let mut limits: Vec<u64> = (edge.saturating_sub(32)..=edge + 4).collect();
    for fraction in [0u64, 1, 2, 4, 8] {
        limits.push(edge * fraction / 8);
    }
    limits.sort_unstable();
    limits.dedup();
    limits
}

fn sweep(label: &str, program: &Program, allocation: bool, repeats: usize) {
    let artifacts = artifacts(program);
    let edge = smallest(&artifacts[0].1, allocation);
    let make = |value: u64| {
        if allocation {
            policy(value, ROOMY_STEPS)
        } else {
            policy(ROOMY_ALLOCATION, value)
        }
    };
    let vm = Runtime::vm_only();
    let native = Runtime::new();
    for limit in limits_around(edge) {
        let reference = run(&vm, &artifacts[0].1, make(limit));
        for (workers, artifact) in &artifacts {
            for (tier, runtime) in [("interpreter", &vm), ("machine code", &native)] {
                for round in 0..repeats {
                    assert_eq!(
                        run(runtime, artifact, make(limit)),
                        reference,
                        "{label}: {} {} limit {limit} (edge {edge}), {workers} workers on the {tier}, run {round}",
                        program.name,
                        if allocation { "allocation" } else { "instruction" },
                    );
                }
            }
        }
        assert_eq!(
            within_limits(&reference),
            limit >= edge,
            "{label}: {} limit {limit} (edge {edge}): {reference:?}",
            program.name
        );
    }
}

#[test]
fn allocation_limits_give_the_same_outcome_with_any_worker_count_and_tier() {
    for program in programs() {
        sweep("allocation", &program, true, 2);
    }
}

#[test]
fn instruction_limits_give_the_same_outcome_with_any_worker_count_and_tier() {
    for program in programs() {
        sweep("instruction", &program, false, 2);
    }
}

#[test]
fn the_edge_is_stable_over_many_runs() {
    // The two limits the reviewer found to disagree between runs: sweep the smallest successful
    // one many times with the most workers.
    for program in programs().into_iter().take(3) {
        let artifacts = artifacts(&program);
        let edge = smallest(&artifacts[0].1, true);
        let (_, widest) = artifacts.last().unwrap();
        let vm = Runtime::vm_only();
        let native = Runtime::new();
        for runtime in [&vm, &native] {
            for round in 0..20 {
                for limit in [edge - 1, edge] {
                    let result = run(runtime, widest, policy(limit, ROOMY_STEPS));
                    assert_eq!(
                        within_limits(&result),
                        limit == edge,
                        "{} limit {limit} (edge {edge}), run {round}: {result:?}",
                        program.name
                    );
                }
            }
        }
    }
}

#[test]
fn a_failure_reports_the_numbers_of_a_sequential_run() {
    // Under a limit the items cannot all fit, the error names the first item that does not fit
    // and what was left after the ones before it, whatever the worker count.
    let program = &programs()[0];
    let artifacts = artifacts(program);
    let edge = smallest(&artifacts[0].1, true);
    let limit = edge - 30;
    let vm = Runtime::vm_only();
    let reference = run(&vm, &artifacts[0].1, policy(limit, ROOMY_STEPS));
    let output = reference.clone().expect("the failure is the call's result");
    assert!(output.contains("R_ALLOCATION_LIMIT"), "{output}");
    for (workers, artifact) in &artifacts {
        for _ in 0..10 {
            assert_eq!(
                run(&vm, artifact, policy(limit, ROOMY_STEPS)),
                reference,
                "{workers} workers"
            );
        }
    }
}
