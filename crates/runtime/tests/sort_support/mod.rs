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
        let dir = std::env::temp_dir().join(format!(
            "guion-sort-parallel-{}-{nonce}",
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
