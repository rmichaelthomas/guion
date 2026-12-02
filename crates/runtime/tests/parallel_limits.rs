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

// Items that write files -------------------------------------------------------------------------

/// What an item that can reach an outside effect (a file written, a request sent) is given: it
/// cannot be run again, so it runs against everything the call may use, and when it is done the
/// call judges it against what the items before it left. A failure there is reported at item
/// level, the same with any worker count. Nothing an item does outside the program happens twice.
fn effect_programs() -> Vec<Program> {
    let build = "fn build(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i * 3)\n        set i = i + 1\n    return xs\n\n";
    let touch = "fn touch(n: Int) -> Int:\n    let path = \"item\" + int_to_text(n) + \".txt\"\n    var old = \"\"\n    let before = read_text(path)\n    if is_ok(before):\n        set old = unwrap(before)\n    let wrote = write_text(path, old + \"x\")\n    if is_ok(wrote):\n        return 1\n    return 0\n\n";
    let make = |name: &'static str, body: &str| Program {
        name,
        source: body.replace("BUILD ", build).replace("TOUCH ", touch),
    };
    vec![
        make(
            "the write comes after the work",
            "TOUCH BUILD fn work(n: Int) -> Int:\n    let size = len(build(n))\n    return size + touch(n)\n\nfn main() -> Unit:\n    print(parallel_map([3, 40, 5, 90, 2, 12, 7, 60], work, WORKERS))\n",
        ),
        make(
            "the write comes before the work",
            "TOUCH BUILD fn work(n: Int) -> Int:\n    let wrote = touch(n)\n    return len(build(n)) + wrote\n\nfn main() -> Unit:\n    print(parallel_map([3, 40, 5, 90, 2, 12, 7, 60], work, WORKERS))\n",
        ),
        make(
            "per-item results with a write in the middle of the work",
            "import \"std:process\"\n\nTOUCH BUILD fn work(n: Int) -> Int:\n    let first = len(build(n))\n    let wrote = touch(n)\n    return first + len(build(n * 2)) + wrote\n\nfn main() -> Unit:\n    let rs = try_parallel_map([3, 30, 5, 60, 2, 12, 7, 40], work, Workers(WORKERS, 0, 0))\n    print(rs)\n",
        ),
    ]
}

fn effect_artifacts(program: &Program) -> Vec<(usize, Artifact)> {
    artifacts(program)
}

fn effect_policy(allocation: u64, instructions: u64, root: &std::path::Path) -> HostPolicy {
    policy(allocation, instructions).with_file_access(root, true, true)
}

/// Runs in a fresh folder; returns the result and what each `itemN.txt` holds afterwards.
fn run_in_folder(
    runtime: &Runtime,
    artifact: &Artifact,
    allocation: u64,
    instructions: u64,
) -> (RunResult, Vec<(String, String)>) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let root = std::env::temp_dir().join(format!(
        "guion-parallel-effects-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).unwrap();
    let result = run(
        runtime,
        artifact,
        effect_policy(allocation, instructions, &root),
    );
    let mut files: Vec<(String, String)> = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| {
            let entry = entry.unwrap();
            (
                entry.file_name().to_string_lossy().into_owned(),
                std::fs::read_to_string(entry.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    let _ = std::fs::remove_dir_all(&root);
    (result, files)
}

fn effect_sweep(program: &Program, allocation: bool) {
    let artifacts = effect_artifacts(program);
    let make = |value: u64| {
        if allocation {
            (value, ROOMY_STEPS)
        } else {
            (ROOMY_ALLOCATION, value)
        }
    };
    let vm = Runtime::vm_only();
    let native = Runtime::new();
    let ceiling = if allocation {
        ROOMY_ALLOCATION
    } else {
        ROOMY_STEPS
    };
    let (low, high) = (0u64, ceiling);
    let (mut low, mut high) = (low, high);
    while low < high {
        let middle = (low + high) / 2;
        let (a, s) = make(middle);
        if within_limits(&run_in_folder(&vm, &artifacts[0].1, a, s).0) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    let edge = low;
    for limit in limits_around(edge) {
        let (a, s) = make(limit);
        let (reference, reference_files) = run_in_folder(&vm, &artifacts[0].1, a, s);
        for (workers, artifact) in &artifacts {
            for (tier, runtime) in [("interpreter", &vm), ("machine code", &native)] {
                for round in 0..2 {
                    let (result, files) = run_in_folder(runtime, artifact, a, s);
                    let what = format!(
                        "{} {} limit {limit} (edge {edge}), {workers} workers on the {tier}, run {round}",
                        program.name,
                        if allocation { "allocation" } else { "instruction" },
                    );
                    assert_eq!(result, reference, "{what}");
                    // No item's write ever happens twice.
                    for (name, content) in &files {
                        assert_eq!(content, "x", "{what}: {name} was written more than once");
                    }
                    // The items up to the failing one wrote, with any worker count; a worker
                    // count above one may also have run items after it, whose writes stay.
                    for (name, _) in &reference_files {
                        assert!(
                            files.iter().any(|(other, _)| other == name),
                            "{what}: {name} is missing"
                        );
                    }
                }
            }
        }
    }
}

#[test]
fn items_that_write_files_fail_the_same_way_and_write_once() {
    for program in effect_programs() {
        effect_sweep(&program, true);
        effect_sweep(&program, false);
    }
}
