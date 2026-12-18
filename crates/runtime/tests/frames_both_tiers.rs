//! The `frames` package's own tests, run once with machine code on and once with it off. Every
//! test must give the same result and output in both; the tests that map and apply closures over
//! columns must also succeed under the same smallest instruction and allocation limits, and
//! fail the same way one below them.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

use guion_compiler::compile_project_with_roots;
use guion_model::Artifact;
use guion_runtime::{HostPolicy, Prototype, Runtime};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

fn package_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/frames")
}

/// The package's test files: `tests.gu` and every `tests_*.gu`, in name order.
const TEST_FILES: [&str; 3] = ["tests.gu", "tests_frame.gu", "tests_kernels.gu"];

fn artifact(file: &str) -> Artifact {
    let root = package_root().canonicalize().unwrap();
    let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    compile_project_with_roots(&root.join(file), &root, Some(&stdlib), &HashMap::new())
        .unwrap_or_else(|error| panic!("{} {}", error.code, error.message))
}

/// A program loaded, verified and compiled once, to make one instance per test from.
struct Loaded {
    artifact: Artifact,
    prototype: Prototype,
}

fn loaded(file: &str) -> Loaded {
    let artifact = artifact(file);
    let mut prototype = Runtime::new()
        .load_prototype(artifact.clone(), HostPolicy::default())
        .expect("loads");
    prototype.prepare();
    Loaded {
        artifact,
        prototype,
    }
}

type Outcome = Result<String, (String, String)>;

fn run_test(
    loaded: &Loaded,
    name: &str,
    native: bool,
    allocation: Option<u64>,
    steps: Option<u64>,
) -> (Outcome, usize) {
    let root = package_root().canonicalize().unwrap();
    let scratch = std::env::temp_dir().join(format!(
        "frames-both-{}-{name}-{native}",
        std::process::id()
    ));
    std::fs::create_dir_all(&scratch).unwrap();
    let mut policy = HostPolicy {
        instruction_limit: steps.unwrap_or(u64::MAX),
        ..HostPolicy::default()
    }
    .with_file_access(&root, true, true)
    .with_file_root_alias("temp:", &scratch);
    if let Some(limit) = allocation {
        policy.allocation_limit_bytes = limit as usize;
    }
    let runtime = if native {
        Runtime::new()
    } else {
        Runtime::vm_only()
    };
    let mut instance = runtime.fork(&loaded.prototype, policy).expect("loads");
    let outcome = match instance.invoke(name, vec![]) {
        Ok(_) => Ok(instance.take_output()),
        Err(error) => Err((error.code.to_string(), error.message)),
    };
    let calls = instance.native_calls();
    let _ = std::fs::remove_dir_all(&scratch);
    (outcome, calls)
}

fn smallest(
    loaded: &Loaded,
    name: &str,
    native: bool,
    make: &dyn Fn(u64) -> (Option<u64>, Option<u64>),
    ceiling: u64,
) -> u64 {
    let run = |limit: u64| {
        let (allocation, steps) = make(limit);
        run_test(loaded, name, native, allocation, steps).0.is_ok()
    };
    assert!(run(ceiling), "{name} fails at the ceiling");
    let (mut low, mut high) = (0, ceiling);
    while low < high {
        let middle = (low + high) / 2;
        if run(middle) {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

#[test]
fn every_frames_test_gives_the_same_result_with_machine_code_on_and_off() {
    let mut total = 0;
    let mut native_calls = 0;
    for file in TEST_FILES {
        let loaded = loaded(file);
        let mut names: Vec<String> = loaded
            .artifact
            .functions
            .iter()
            .filter(|function| function.name.starts_with("test_"))
            .map(|function| function.name.to_string())
            .collect();
        names.sort();
        assert!(names.len() >= 10, "{file}: {} tests", names.len());
        for name in &names {
            let (native, calls) = run_test(&loaded, name, true, None, None);
            let (vm, _) = run_test(&loaded, name, false, None, None);
            assert_eq!(native, vm, "{file}: {name}");
            assert!(vm.is_ok(), "{file}: {name}: {vm:?}");
            native_calls += calls;
        }
        total += names.len();
    }
    eprintln!("frames tests: {total} tests, {native_calls} machine-code calls");
}

#[test]
fn frames_tests_that_map_and_apply_match_on_every_limit() {
    let loaded = loaded("tests.gu");
    for name in [
        "test_column_map_and_apply_cross_chunk_boundaries",
        "test_frame_apply_reads_the_named_columns_per_row",
        "test_float_cell_writes_plain_and_exponent_forms_at_the_boundaries",
        "test_write_jsonl_matches_pandas_and_reads_back",
        "test_timestamp_show_csv_and_jsonl",
    ] {
        for (label, make) in [
            (
                "allocation",
                &(|limit| (Some(limit), None)) as &dyn Fn(u64) -> (Option<u64>, Option<u64>),
            ),
            ("instruction", &|limit| (None, Some(limit))),
        ] {
            // The interpreter's smallest limit, then machine code at it and one below it.
            let a = smallest(&loaded, name, false, make, 1 << 28);
            let (allocation, steps) = make(a);
            assert!(
                run_test(&loaded, name, true, allocation, steps).0.is_ok(),
                "{name}: machine code fails at the interpreter's smallest {label} limit"
            );
            if a > 0 {
                let (allocation, steps) = make(a - 1);
                let native = run_test(&loaded, name, true, allocation, steps).0;
                let vm = run_test(&loaded, name, false, allocation, steps).0;
                assert!(vm.is_err(), "{name}: one below {label} succeeds");
                assert_eq!(native, vm, "{name}: one below the {label} limit");
            }
        }
    }
}

#[cfg(feature = "jit")]
#[test]
fn the_cell_text_and_json_cell_functions_run_as_machine_code() {
    let artifact = artifact("tests.gu");
    let root = package_root().canonicalize().unwrap();
    let scratch = std::env::temp_dir().join(format!("frames-names-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    let policy = HostPolicy::default()
        .with_file_access(&root, true, true)
        .with_file_root_alias("temp:", &scratch);
    let mut instance = Runtime::new().load(artifact, policy).expect("loads");
    for name in [
        "test_float_cell_writes_plain_and_exponent_forms_at_the_boundaries",
        "test_write_jsonl_matches_pandas_and_reads_back",
        "test_timestamp_show_csv_and_jsonl",
    ] {
        instance.invoke(name, vec![]).expect(name);
    }
    let names = instance.native_function_names();
    let _ = std::fs::remove_dir_all(&scratch);
    for function in [
        "float_cell",
        "json_cells",
        // The flat kinds of `column_cell_text` go through `scalar_cell_text`; the nested kinds
        // (lists, structs, maps, bytes) are written by the interpreter's recursion.
        "scalar_cell_text",
        "column_timestamp_texts",
        "timestamp_style",
        "json_dictionary",
        "jsonl_lines",
    ] {
        assert!(
            names.iter().any(|name| name.contains(function)),
            "{function} did not run as machine code: {names:?}"
        );
    }
}
