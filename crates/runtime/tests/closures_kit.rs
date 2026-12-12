//! The programs of the function-value benchmark kit (`evaluation/development/closures`) run in
//! machine code: every lane's `main`, closure and loop, has machine code, except the
//! `parallel_map` closure lane, whose `main` calls `parallel_map` (see `native_sorts.rs`).

// Machine code only: these tests check what the `jit` feature compiles.
#![cfg(feature = "jit")]

use guion_compiler::compile;
use guion_runtime::{HostPolicy, Runtime};
use std::path::Path;

#[test]
fn every_kit_main_has_machine_code_except_the_parallel_map_closure_lane() {
    let kit = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evaluation/development/closures");
    let workloads = [
        "map_fold",
        "filter",
        "any_all",
        "call_fn",
        "sort_by_key",
        "sort_by",
        "parallel_map",
    ];
    for workload in workloads {
        for lane in ["closure", "loop"] {
            let path = kit.join(workload).join(format!("{lane}.gu"));
            let source = std::fs::read_to_string(&path).unwrap();
            let artifact = compile(&path.display().to_string(), &source)
                .unwrap_or_else(|error| panic!("{workload}/{lane}: {}", error.message));
            let policy = HostPolicy {
                max_parallelism: 8,
                instruction_limit: 20_000_000_000,
                allocation_limit_bytes: 4 << 30,
                ..HostPolicy::default()
            };
            let mut instance = Runtime::new().load(artifact, policy).unwrap();
            instance.invoke("main", vec![]).unwrap();
            let compiled = instance
                .native_function_names()
                .iter()
                .any(|name| name == "main");
            let expected = !(workload == "parallel_map" && lane == "closure");
            assert_eq!(
                compiled,
                expected,
                "{workload}/{lane}: {}",
                instance.native_compile_profile()
            );
        }
    }
}
