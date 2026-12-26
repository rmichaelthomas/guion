//! Helpers shared by the sort and parallel tests: run a program with machine code on and off.

#![allow(dead_code)]

use guion_compiler::{compile, compile_project_with_roots};
use guion_model::Artifact;
use guion_runtime::{HostPolicy, Runtime};
use std::collections::HashMap;
use std::path::Path;

pub type RunResult = Result<String, (String, String, Vec<(usize, usize)>)>;

pub fn policy() -> HostPolicy {
    HostPolicy {
        max_parallelism: 4,
        instruction_limit: 50_000_000,
        ..HostPolicy::default()
    }
}

pub struct Both {
    pub native: RunResult,
    pub vm: RunResult,
    pub native_calls: usize,
}

/// A source that imports `std:process` needs a project on disk.
pub fn build_artifact(source: &str) -> Artifact {
    let compiled = if source.contains("import ") {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        // Threads of one test process can read the same clock value: a counter keeps their
        // folders apart.
        static FOLDERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let folder = FOLDERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!(
            "guion-sort-parallel-{}-{nonce}-{folder}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("main.gu"), source).unwrap();
        let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
        let result =
            compile_project_with_roots(&dir.join("main.gu"), &dir, Some(&stdlib), &HashMap::new());
        let _ = std::fs::remove_dir_all(&dir);
        result
    } else {
        compile("sort.gu", source)
    };
    compiled.unwrap_or_else(|error| panic!("{} {}", error.code, error.message))
}

pub fn run_with(runtime: Runtime, source: &str, policy: HostPolicy) -> (RunResult, usize) {
    let artifact = build_artifact(source);
    let mut instance = runtime.load(artifact, policy).expect("artifact loads");
    let result = match instance.invoke("main", vec![]) {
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
    };
    (result, instance.native_calls())
}

/// How many times machine code gave a function of `source` back to the interpreter in a run
/// with ample limits. A shape that has machine code and leaves it at every call is not running
/// there.
pub fn deoptimizations(source: &str) -> usize {
    let artifact = build_artifact(source);
    let mut instance = Runtime::new()
        .load(artifact, policy())
        .expect("artifact loads");
    let _ = instance.invoke("main", vec![]);
    instance.native_deoptimizations()
}

pub fn both_with(source: &str, policy: HostPolicy) -> Both {
    let (native, native_calls) = run_with(Runtime::new(), source, policy.clone());
    let (vm, _) = run_with(Runtime::vm_only(), source, policy);
    Both {
        native,
        vm,
        native_calls,
    }
}

pub fn same(source: &str) -> String {
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    result
        .native
        .unwrap_or_else(|(code, message, _)| panic!("{code}: {message}"))
}

pub const BUILD: &str = "fn build(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, (i * 7919) % 101)\n        set i = i + 1\n    return xs\n\n";

// Both tiers on one program, with limits ------------------------------------------------------

pub fn run_tier(native: bool, source: &str, policy: HostPolicy) -> (RunResult, usize) {
    let runtime = if native {
        Runtime::new()
    } else {
        Runtime::vm_only()
    };
    run_with(runtime, source, policy)
}

pub fn with_allocation(limit: u64) -> HostPolicy {
    HostPolicy {
        allocation_limit_bytes: limit as usize,
        ..policy()
    }
}

pub fn with_steps(limit: u64) -> HostPolicy {
    HostPolicy {
        instruction_limit: limit,
        ..policy()
    }
}

/// The smallest value of a limit (by bisection, the runs being monotone in it) a run succeeds under.
pub fn smallest(native: bool, source: &str, make: &dyn Fn(u64) -> HostPolicy, ceiling: u64) -> u64 {
    let (mut low, mut high) = (0, ceiling);
    assert!(run_tier(native, source, make(high)).0.is_ok(), "{source}");
    while low < high {
        let middle = (low + high) / 2;
        if run_tier(native, source, make(middle)).0.is_ok() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

/// Runs `source` in both tiers and returns the output, or the error as `code: message`. A
/// successful program must also match on its smallest instruction and allocation limits, and the
/// runs one below them must fail the same way. `native` programs must enter machine code.
pub fn same_tiers(label: &str, source: &str, native: bool) -> Result<String, String> {
    let (machine, calls) = run_tier(true, source, policy());
    let (vm, _) = run_tier(false, source, policy());
    assert_eq!(machine, vm, "{label}: results differ\n{source}");
    if std::env::var("RECORDS_TRACE").is_ok() {
        eprintln!("{label}: native calls {calls}");
    }
    if native {
        assert!(calls > 0, "{label}: no machine code ran\n{source}");
    }
    match vm {
        Err((code, message, trace)) => {
            // A program that ends in an error is swept too: at every limit below the one where it
            // reaches its own error, both tiers must stop the same way, and at the limits around
            // that one exactly.
            let failure: RunResult = Err((code.clone(), message.clone(), trace));
            for (name, make) in [
                ("allocation", &with_allocation as &dyn Fn(u64) -> HostPolicy),
                ("instruction", &with_steps as &dyn Fn(u64) -> HostPolicy),
            ] {
                let reaches = |limit: u64| run_tier(false, source, make(limit)).0 == failure;
                let (mut low, mut high) = (0, 1u64 << 24);
                while low < high {
                    let middle = (low + high) / 2;
                    if reaches(middle) {
                        high = middle;
                    } else {
                        low = middle + 1;
                    }
                }
                let edge = low;
                let step = (edge / 48).max(1);
                let mut limits: Vec<u64> = (0..edge + 3).step_by(step as usize).collect();
                limits.extend(edge.saturating_sub(2)..edge + 3);
                for limit in limits {
                    assert_eq!(
                        run_tier(true, source, make(limit)).0,
                        run_tier(false, source, make(limit)).0,
                        "{label}: {name} limit {limit} (the error is reached from {edge})\n{source}"
                    );
                }
            }
            Err(format!("{code}: {message}"))
        }
        Ok(output) => {
            for (name, make) in [
                ("allocation", &with_allocation as &dyn Fn(u64) -> HostPolicy),
                ("instruction", &with_steps as &dyn Fn(u64) -> HostPolicy),
            ] {
                let a = smallest(true, source, make, 1 << 24);
                let b = smallest(false, source, make, 1 << 24);
                assert_eq!(a, b, "{label}: smallest {name} limit\n{source}");
                if a > 0 {
                    let below_native = run_tier(true, source, make(a - 1)).0;
                    let below_vm = run_tier(false, source, make(a - 1)).0;
                    assert!(below_vm.is_err(), "{label}: one below {name} succeeds");
                    assert_eq!(
                        below_native, below_vm,
                        "{label}: one below the {name} limit\n{source}"
                    );
                }
            }
            Ok(output)
        }
    }
}
