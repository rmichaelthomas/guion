//! A division by zero in machine code carries the message the interpreter gives for that
//! operand type: "division by zero" for Float64, "integer division by zero" for Int.

// Machine code only: these tests check what the `jit` feature compiles.
#![cfg(feature = "jit")]

mod sort_support;

use sort_support::{both_with, policy};

fn check(source: &str, message: &str) {
    let result = both_with(source, policy());
    assert!(result.native_calls > 0, "the function should run natively");
    assert_eq!(result.native, result.vm);
    let (code, text, _) = result.vm.expect_err("divides by zero");
    assert_eq!(code, "R_DIV_ZERO");
    assert_eq!(text, message);
}

#[test]
fn float_division_by_zero_in_machine_code_says_division_by_zero() {
    check(
        "fn inv(x: Float64) -> Float64:\n    return 1.0 / x\n\nfn main() -> Unit:\n    var t = 0.0\n    var i = 0\n    while i < 3:\n        set t = t + inv(2.0 - int_to_float(i))\n        set i = i + 1\n    print(t)\n",
        "division by zero",
    );
}

#[test]
fn int_division_and_remainder_by_zero_in_machine_code_say_integer_division_by_zero() {
    for operator in ["/", "%"] {
        check(
            &format!("fn inv(x: Int) -> Int:\n    return 7 {operator} x\n\nfn main() -> Unit:\n    var t = 0\n    var i = 0\n    while i < 3:\n        set t = t + inv(2 - i)\n        set i = i + 1\n    print(t)\n"),
            "integer division by zero",
        );
    }
}
