//! Array code and machine code interoperate: functions that build and update arrays compile to
//! machine code along with the functions around them, and the output is the VM's either way.

// Machine code only: these tests check what the `jit` feature compiles.
#![cfg(feature = "jit")]

use guion_compiler::compile;
use guion_runtime::{HostPolicy, Runtime};

const SOURCE: &str = r#"fn count(n: Int) -> Int:
    var i = 0
    var total = 0
    while i < n:
        set total = total + i % 7
        set i = i + 1
    return total

fn fill(n: Int) -> Array[f64]:
    var a = array_f64_zeros([n])
    var i = 0
    while i < n:
        set a = array_set(a, i, int_to_float(count(i % 50)))
        set i = i + 1
    return a

fn scale(n: Int) -> Float64:
    return array_sum(array_mul_scalar(fill(n), 0.5))

fn driver(n: Int) -> Int:
    var i = 0
    var total = 0
    while i < n:
        set total = total + float_to_int(scale(10))
        set i = i + 1
    return total

fn main() -> Int:
    print(count(100000))
    print(scale(2000))
    print(driver(200))
    return 0
"#;

#[test]
fn array_functions_run_in_machine_code_and_match_with_machine_code_on_and_off() {
    let artifact = compile("arrays-native.gu", SOURCE).expect("program compiles");
    let policy = HostPolicy {
        instruction_limit: 1_000_000_000,
        ..HostPolicy::default()
    };
    let mut native = Runtime::new()
        .load(artifact.clone(), policy.clone())
        .expect("native runtime loads");
    let mut vm = Runtime::vm_only()
        .load(artifact, policy)
        .expect("VM runtime loads");
    native.invoke("main", vec![]).expect("native program runs");
    vm.invoke("main", vec![]).expect("VM program runs");
    let output = native.take_output();
    assert_eq!(output, vm.take_output());
    assert_eq!(output.lines().count(), 3, "{output}");

    let compiled = native.native_function_names();
    assert!(
        compiled.iter().any(|name| name == "count"),
        "the integer loop should compile to machine code; compiled: {compiled:?}"
    );
    for name in ["fill", "scale", "driver"] {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "{name} should compile to machine code; compiled: {compiled:?}"
        );
    }
    assert_eq!(native.native_deoptimizations(), 0);
}

/// A function handed to `map_list`, `filter_list` or `fold_list` that calls array functions is
/// run by machine code for every item: the operation does not go back to the interpreter.
#[test]
fn a_function_over_records_with_an_array_field_stays_in_machine_code() {
    let source = r#"record Cells:
    cells: Array[f64]
    n: Int

fn sizes(xs: List[Cells]) -> List[Int]:
    return map_list(xs, fn(c: Cells) -> Int: array_size(c.cells) + c.n)

fn sums(xs: List[Cells]) -> List[Float64]:
    return map_list(xs, fn(c: Cells) -> Float64: array_sum(array_mul_scalar(c.cells, 2.0)))

fn large(xs: List[Cells]) -> Int:
    return len(filter_list(xs, fn(c: Cells) -> Bool: array_max(c.cells) > 2.0))

fn total(xs: List[Cells]) -> Int:
    return fold_list(xs, 0, fn(sum: Int, c: Cells) -> Int: sum + array_size(c.cells))

fn main() -> Unit:
    let cells = [Cells(array_f64([1.0, 2.0]), 3), Cells(array_f64([5.0]), 1)]
    print(sizes(cells))
    print(sums(cells))
    print(large(cells))
    print(total(cells))
"#;
    let artifact = compile("arrays-map.gu", source).expect("program compiles");
    let policy = HostPolicy::default();
    let mut native = Runtime::new()
        .load(artifact.clone(), policy.clone())
        .expect("native runtime loads");
    let mut vm = Runtime::vm_only()
        .load(artifact, policy)
        .expect("VM runtime loads");
    native.invoke("main", vec![]).expect("native program runs");
    vm.invoke("main", vec![]).expect("VM program runs");
    let output = native.take_output();
    assert_eq!(output, vm.take_output());
    assert_eq!(output, "[5, 2]\n[6, 10]\n1\n3\n");
    let compiled = native.native_function_names();
    for name in ["sizes", "sums", "large", "total"] {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "{name} should compile to machine code; compiled: {compiled:?}"
        );
    }
    assert_eq!(native.native_deoptimizations(), 0);
}
