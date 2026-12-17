//! A function the VM calls a few hundred times that costs more to enter in machine code than it
//! saves (its arguments are copied in, its work is a handful of instructions) is run in the VM
//! from then on, in place. Only time changes: this program, which makes 1,500 calls into
//! std:merge's small helpers with a growing sequence, gives the same sequence, snapshot, error
//! and fuel charge with machine code on as with the interpreter alone.

use guion_compiler::compile_project_with_roots;
use guion_model::{BigInt, Value};
use guion_runtime::{HostPolicy, Runtime};
use std::collections::HashMap;
use std::path::PathBuf;

const PROGRAM: &str = r#"import "std:merge"
import "std:types"

fn build(count: Int) -> Fugue:
    var seq = fugue_new()
    var state = 12345
    var at = 0
    while at < count:
        set state = (state * 1103515245 + 12345) % 2147483648
        let index = state % (fugue_length(seq) + 1)
        set seq = unwrap(fugue_insert_at(seq, index, ElementId("w", at), 1, "x")).seq
        set at = at + 1
    return seq

fn main() -> Int:
    return 0

fn snapshot(count: Int) -> Bytes:
    return unwrap(fugue_encode(build(count)))

fn clash(count: Int) -> Int:
    let seq = build(count)
    let op = FugueInsert(ElementId("w", 3), None, "R", 1, "y")
    match fugue_apply_insert(seq, op):
        Ok(_):
            return 0
        Err(error):
            return len(error.code)
"#;

fn instance(runtime: Runtime, instruction_limit: u64) -> guion_runtime::Instance {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let dir = std::env::temp_dir().join(format!(
        "guion-light-entries-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), PROGRAM).unwrap();
    let artifact = compile_project_with_roots(
        &dir.join("main.gu"),
        &dir,
        Some(&root.join("language/stdlib")),
        &HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{error:?}"));
    let _ = std::fs::remove_dir_all(&dir);
    let policy = HostPolicy {
        instruction_limit,
        allocation_limit_bytes: 8 << 30,
        ..HostPolicy::default()
    };
    runtime.load(artifact, policy).unwrap()
}

fn count(value: i64) -> Vec<Value> {
    vec![Value::Int(BigInt::from_i64(value))]
}

#[test]
fn machine_code_and_the_interpreter_give_the_same_sequence_and_the_same_error() {
    let mut native = instance(Runtime::new(), 5_000_000_000);
    let mut plain = instance(Runtime::vm_only(), 5_000_000_000);
    for size in [1, 40, 1_500] {
        let a = native.invoke("snapshot", count(size)).unwrap();
        let b = plain.invoke("snapshot", count(size)).unwrap();
        assert_eq!(a, b, "snapshot of {size} inserts");
    }
    let a = native.invoke("clash", count(300)).unwrap();
    let b = plain.invoke("clash", count(300)).unwrap();
    assert_eq!(a, b);
    assert_ne!(a, Value::Int(BigInt::from_i64(0)), "the clash is an error");
}

#[test]
fn a_small_budget_fails_the_same_way_in_both_tiers() {
    let tight = |runtime: Runtime| {
        let mut loaded = instance(runtime, 2_000_000);
        loaded.invoke("snapshot", count(1_500))
    };
    let a = tight(Runtime::new());
    let b = tight(Runtime::vm_only());
    match (a, b) {
        (Err(a), Err(b)) => {
            assert_eq!(a.code, b.code);
            assert_eq!(a.message, b.message);
        }
        (a, b) => panic!("expected the same failure in both: {a:?} / {b:?}"),
    }
}
