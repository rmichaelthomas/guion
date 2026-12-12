//! Under a `max_integer_digits` below what a 64-bit word holds, machine code must give the
//! results the interpreter gives: the limit is enforced on every integer a program makes.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

use guion_compiler::compile;
use guion_model::{BigInt, Value};
use guion_runtime::{HostPolicy, Runtime};

const SOURCE: &str = r#"fn sq(x: Int) -> Int:
    return x * x

fn add(x: Int, y: Int) -> Int:
    return x + y

fn sub(x: Int, y: Int) -> Int:
    return x - y

fn neg(x: Int) -> Int:
    return -x

fn big_literal() -> Int:
    return 12345

fn grow(n: Int) -> Int:
    var total = 1
    var i = 0
    while i < n:
        set total = total * 10
        set i = i + 1
    return total

fn floor_div(x: Int, y: Int) -> Int:
    return x / y

fn main() -> Int:
    return sq(41)
"#;

fn int(value: i64) -> Value {
    Value::Int(BigInt::from_i64(value))
}

fn run(runtime: Runtime, digits: usize, name: &str, args: Vec<Value>) -> (String, usize) {
    let artifact = compile("integer-limit.gu", SOURCE).expect("source compiles");
    let policy = HostPolicy {
        max_integer_digits: digits,
        ..HostPolicy::default()
    };
    let mut instance = runtime.load(artifact, policy).expect("loads");
    let result = format!("{:?}", instance.invoke(name, args));
    (result, instance.native_function_names().len())
}

#[test]
fn a_digit_limit_below_a_word_gives_the_same_results_in_machine_code_as_in_the_interpreter() {
    let cases: Vec<(&str, Vec<Value>, Option<&str>)> = vec![
        ("sq", vec![int(41)], Some("R_INTEGER_LIMIT")),
        ("sq", vec![int(31)], None),
        ("add", vec![int(999), int(1)], Some("R_INTEGER_LIMIT")),
        ("add", vec![int(500), int(499)], None),
        ("sub", vec![int(-999), int(1)], Some("R_INTEGER_LIMIT")),
        ("sub", vec![int(5), int(7)], None),
        ("neg", vec![int(-999)], None),
        ("big_literal", vec![], Some("R_INTEGER_LIMIT")),
        ("grow", vec![int(2)], None),
        ("grow", vec![int(3)], Some("R_INTEGER_LIMIT")),
        ("floor_div", vec![int(900), int(3)], None),
        ("main", vec![], Some("R_INTEGER_LIMIT")),
    ];
    for digits in [1usize, 3, 18] {
        for (name, args, _) in &cases {
            let (vm, _) = run(Runtime::vm_only(), digits, name, args.clone());
            let (native, compiled) = run(Runtime::new(), digits, name, args.clone());
            assert_eq!(native, vm, "{name} with {args:?} under {digits} digits");
            assert_eq!(
                compiled, 0,
                "{name} must not have machine code under {digits} digits"
            );
        }
    }
    for (name, args, expected) in &cases {
        let (vm, _) = run(Runtime::vm_only(), 3, name, args.clone());
        if let Some(code) = expected {
            assert!(vm.contains(code), "{name} {args:?}: {vm}");
        }
    }
}

#[cfg(feature = "jit")]
#[test]
fn the_default_limit_still_gets_machine_code() {
    let (result, compiled) = run(Runtime::new(), 4096, "sq", vec![int(41)]);
    assert!(result.contains("1681"), "{result}");
    assert!(compiled > 0);
}
