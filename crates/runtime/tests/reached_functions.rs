//! A program entered at functions known beforehand is only made into machine code as far as they
//! reach. What they reach must be machine code wherever it is when the whole program is looked
//! at, but for the short functions with no loop that only interpreted functions call: compared
//! here over the packages' tests, the language's examples and small programs.

#![cfg(feature = "jit")]

use guion_compiler::{compile, compile_project_with_roots};
use guion_model::{Artifact, Function, Op};
use guion_runtime::{HostPolicy, Runtime};
use guion_vm_core::forwarded_host_operation;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

fn project(file: &Path, root: &Path) -> Option<Artifact> {
    let stdlib = repository().join("language/stdlib");
    compile_project_with_roots(file, root, Some(&stdlib), &HashMap::new()).ok()
}

/// Whether a call of `function` becomes the one operation it is made of when a program is loaded.
fn is_put_in_place(function: &Function) -> bool {
    let operation = function.code.get(function.parameters.len());
    match operation.map(|instruction| &instruction.op) {
        Some(Op::MakeSome | Op::MakeNone) => false,
        Some(Op::TextFind | Op::TextReplace | Op::TextSplit | Op::TextJoin | Op::TextTrim) => {
            function.code.len() == function.parameters.len() + 2
        }
        _ => forwarded_host_operation(function).is_some(),
    }
}

/// The names of what `entries` can come to run.
fn reached(artifact: &Artifact, entries: &[&str]) -> HashSet<String> {
    let mut seen = vec![false; artifact.functions.len()];
    let mut pending: Vec<usize> = (0..artifact.functions.len())
        .filter(|at| entries.contains(&artifact.functions[*at].name.as_str()))
        .collect();
    while let Some(at) = pending.pop() {
        if std::mem::replace(&mut seen[at], true) {
            continue;
        }
        for instruction in &artifact.functions[at].code {
            match instruction.op {
                // Loading a program puts the operation of such a function where it is called.
                Op::Call(target, _) if is_put_in_place(&artifact.functions[target]) => {}
                Op::Call(target, _)
                | Op::MakeFn(target)
                | Op::MakeClosure(target, _)
                | Op::ParallelMap(target)
                | Op::SortBy(target)
                | Op::SortByKey(target)
                | Op::SortByIntKey(target)
                | Op::MergeSortedByIntKey(target) => pending.push(target),
                _ => {}
            }
        }
    }
    let names = artifact.functions.iter().zip(seen);
    names
        .filter(|(_, seen)| *seen)
        .map(|(function, _)| function.name.clone())
        .collect()
}

/// How many functions the entries reach are machine code, after checking that none of them is
/// only when the whole program is looked at.
fn compare(name: &str, artifact: &Artifact, entries: &[&str]) -> usize {
    let prepared = |entries: Option<&[&str]>| {
        let mut prototype = Runtime::new()
            .load_prototype(artifact.clone(), HostPolicy::default())
            .unwrap_or_else(|error| panic!("{name}: {} {}", error.code, error.message));
        match entries {
            Some(entries) => prototype.prepare_entries(entries.iter().copied()),
            None => prototype.prepare(),
        }
        prototype
            .native_function_names()
            .into_iter()
            .collect::<HashSet<_>>()
    };
    let reached = reached(artifact, entries);
    let whole: HashSet<_> = prepared(None)
        .into_iter()
        .filter(|function| reached.contains(function))
        .collect();
    let some = prepared(Some(entries));
    // A short function with no loop that only interpreted functions call is left out: the
    // interpreter runs it in its caller's frame.
    let short = |function: &&String| {
        artifact
            .functions
            .iter()
            .find(|known| known.name == **function)
            .is_some_and(|known| {
                known.code.len() <= guion_vm_core::INLINED_CALL_INSTRUCTIONS
                    && !known.code.iter().enumerate().any(|(at, instruction)| {
                        matches!(instruction.op, Op::Jump(to) | Op::JumpIfFalse(to) if to <= at)
                    })
            })
    };
    let mut lost: Vec<_> = whole
        .difference(&some)
        .filter(|function| !short(function))
        .collect();
    lost.sort();
    assert!(lost.is_empty(), "{name}: no longer machine code: {lost:?}");
    let beyond: Vec<_> = some.difference(&reached).collect();
    assert!(beyond.is_empty(), "{name}: not reached: {beyond:?}");
    some.len()
}

fn package(folder: &str, wanted: impl Fn(&str) -> bool) {
    let root = repository().join("packages").join(folder);
    let mut files: Vec<PathBuf> = std::fs::read_dir(&root)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name.starts_with("tests") && name.ends_with(".gu") && wanted(&name)
        })
        .collect();
    files.sort();
    assert!(!files.is_empty());
    for file in files {
        let name = file.display().to_string();
        let artifact = project(&file, &root).unwrap_or_else(|| panic!("{name} compiles"));
        let tests: Vec<&str> = artifact
            .functions
            .iter()
            .map(|function| function.name.as_str())
            .filter(|function| function.starts_with("test_"))
            .collect();
        let native = compare(&name, &artifact, &tests);
        assert!(native > 0, "{name}");
        // One test alone reaches less.
        compare(&format!("{name} {}", tests[0]), &artifact, &tests[..1]);
    }
}

#[test]
fn frames_keeps_its_machine_code() {
    let every = std::env::var("REACHED_ALL").is_ok();
    package("frames", |name| {
        every
            || matches!(
                name,
                "tests_frame.gu" | "tests_orc.gu" | "tests_cells_native.gu"
            )
    });
}

#[test]
fn the_other_packages_keep_their_machine_code() {
    for folder in ["web", "terms"] {
        package(folder, |_| true);
    }
}

#[test]
fn the_examples_keep_their_machine_code() {
    let root = repository().join("language/examples");
    let mut compared = 0;
    let mut native = 0;
    for entry in std::fs::read_dir(&root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_none_or(|extension| extension != "gu") {
            continue;
        }
        // Some need a package or Python.
        let Some(artifact) = project(&path, &root) else {
            continue;
        };
        native += compare(&path.display().to_string(), &artifact, &["main"]);
        compared += 1;
    }
    assert!(compared > 10 && native > compared, "{compared} {native}");
}

#[test]
fn a_function_left_out_still_runs() {
    let source = "fn double(x: Int) -> Int:
    return x * 2

fn test_one() -> Int:
    return double(4)

fn test_two() -> Int:
    let twice = fn(x: Int) -> Int: double(double(x))
    return twice(3)

fn other(x: Int) -> Int:
    return double(x) + 1

fn main() -> Int:
    return 0
";
    let artifact = compile("reached.gu", source).unwrap();
    assert_eq!(compare("small", &artifact, &["test_one"]), 2);
    let mut prototype = Runtime::new()
        .load_prototype(artifact, HostPolicy::default())
        .unwrap();
    prototype.prepare_entries(["test_one"]);
    for (entry, arguments, expected) in [
        ("test_one", vec![], 8),
        ("test_two", vec![], 12),
        ("other", vec![5], 11),
    ] {
        let mut instance = Runtime::new()
            .fork(&prototype, HostPolicy::default())
            .unwrap();
        let int = |value: i64| guion_model::Value::Int(guion_model::BigInt::from_i64(value));
        let arguments = arguments.into_iter().map(int).collect();
        let answer = instance.invoke(entry, arguments).unwrap();
        assert_eq!(answer, int(expected), "{entry}");
    }
}

/// Code nothing reaches may jump past the end of its function, which is still machine code.
#[test]
fn a_function_that_ends_in_a_match_is_machine_code() {
    let artifact = compile(
        "ends.gu",
        "fn sign(x: Int) -> Int:
    while x > 0:
        if x > 10:
            return 2
        else:
            return 1
    return 0

fn first(xs: List[Int], wanted: Int) -> Int:
    for i, x in enumerate(xs):
        if x == wanted:
            return i
        else:
            continue
    return 0 - 1

fn main() -> Int:
    return sign(4) + first([1, 2, 3], 3)
",
    )
    .unwrap();
    assert_eq!(compare("ends", &artifact, &["main"]), 3);
}
