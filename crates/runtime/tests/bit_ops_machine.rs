//! The integer bit operations in machine code give the interpreter's answers, errors, traces and
//! instruction counts: operands and results that fit a word are computed inline, and anything else
//! (a count or width out of range, a result past 64 bits, an operand past a word) replays in the VM.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{both_with, policy};

/// Every function over edge values: the extremes of a word, powers of two, and counts and widths at
/// and around 0, 1, 63, 64, 65 and the bound 65536.
fn program(extra: &str) -> String {
    format!(
        "fn edges() -> List[Int]:
    return [0, 1, -1, 2, -2, 255, -256, 4294967295, -4294967296, 9223372036854775807, -9223372036854775807, -9223372036854775807 - 1, 4611686018427387904, -4611686018427387905, 12345678901]

fn counts() -> List[Int]:
    return [0, 1, 7, 8, 31, 32, 62, 63, 64, 65, 100, 1000]

fn widths() -> List[Int]:
    return [1, 2, 8, 31, 32, 63, 64, 65, 128]

fn two(a: Int, c: Int, which: Int) -> Int:
    if which == 0:
        return int_and(a, c)
    if which == 1:
        return int_or(a, c)
    if which == 2:
        return int_xor(a, c)
    if which == 3:
        return int_shift_left(a, c)
    if which == 4:
        return int_shift_right(a, c)
    if which == 5:
        return int_to_unsigned(a, c)
    return int_to_signed(a, c)

fn one(a: Int, which: Int) -> Int:
    if which == 0:
        return int_not(a)
    if which == 1:
        return int_bit_length(a)
    return int_bit_count(a)

fn three(a: Int, c: Int, w: Int, which: Int) -> Int:
    if which == 0:
        return int_shift_right_logical(a, c, w)
    if which == 1:
        return int_rotate_left(a, c, w)
    return int_rotate_right(a, c, w)

fn sweep() -> Int:
    var total = 0
    var checks = 0
    for a in edges():
        var k1 = 0
        while k1 < 3:
            set total = total + one(a, k1)
            set k1 = k1 + 1
        for c in edges():
            var k2 = 0
            while k2 < 3:
                set checks = checks + int_and(two(a, c, k2), 1023)
                set k2 = k2 + 1
        for c in counts():
            var k3 = 3
            while k3 < 5:
                set total = total + int_bit_length(two(a, c, k3))
                set k3 = k3 + 1
        for w in widths():
            var k4 = 5
            while k4 < 7:
                set total = total + int_bit_length(two(a, w, k4))
                set k4 = k4 + 1
            for c in counts():
                var k5 = 0
                while k5 < 3:
                    set total = total + int_bit_length(three(a, c, w, k5))
                    set k5 = k5 + 1
    return total + checks

fn main() -> Unit:
    print(sweep())
{extra}"
    )
}

#[cfg(feature = "jit")]
#[test]
fn edge_values_agree_between_machine_code_and_the_interpreter() {
    let source = program("");
    let result = both_with(&source, policy());
    assert_eq!(result.native, result.vm);
    result.native.expect("runs");
    assert!(result.native_calls > 0, "machine code ran");
}

/// Each error is the interpreter's, with the same code, message and trace.
#[cfg(feature = "jit")]
#[test]
fn out_of_range_counts_and_widths_fail_the_same_way() {
    for (call, code) in [
        ("int_shift_left(3, 65537)", "R_SHIFT_RANGE"),
        ("int_shift_right(3, 0 - 1)", "R_SHIFT_RANGE"),
        ("int_to_unsigned(3, 0)", "R_SHIFT_RANGE"),
        ("int_to_signed(3, 65537)", "R_SHIFT_RANGE"),
        ("int_rotate_left(3, 1, 0)", "R_SHIFT_RANGE"),
        ("int_shift_right_logical(3, 65537, 8)", "R_SHIFT_RANGE"),
    ] {
        let source = format!(
            "fn work(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + {call} + i\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(work(3))\n"
        );
        let result = both_with(&source, policy());
        assert_eq!(result.native, result.vm, "{call}");
        let error = result.native.expect_err("an error");
        assert_eq!(error.0, code, "{call}");
    }
}

/// A hot loop of bit operations is machine code and costs the interpreter's instruction count.
#[cfg(feature = "jit")]
#[test]
fn a_loop_of_bit_operations_costs_the_same_instructions_in_both_tiers() {
    use guion_runtime::Runtime;
    let source = "fn mix(n: Int) -> Int:\n    var x = 88172645463325252\n    var total = 0\n    var i = 0\n    while i < n:\n        set x = int_xor(x, int_shift_left(int_and(x, 1048575), 13))\n        set x = int_xor(x, int_shift_right(x, 7))\n        set total = total + int_bit_count(x) + int_bit_length(int_rotate_left(x, 5, 32))\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(mix(20000))\n";
    let artifact = sort_support::build_artifact(source);
    let steps = |runtime: Runtime| {
        let mut instance = runtime
            .load(artifact.clone(), policy())
            .expect("artifact loads");
        instance.invoke("main", vec![]).expect("runs");
        (
            instance.take_output(),
            instance.steps_used(),
            instance.native_calls(),
        )
    };
    let machine = steps(Runtime::new());
    let vm = steps(Runtime::vm_only());
    assert_eq!(machine.0, vm.0);
    assert_eq!(machine.1, vm.1, "instruction counts");
    assert!(machine.2 > 0, "machine code ran");
}

/// `cargo test --release -p guion-runtime --test bit_ops_machine -- --ignored --nocapture`: a tight
/// loop of bit operations with machine code and with the interpreter only.
#[cfg(feature = "jit")]
#[test]
#[ignore = "a measurement, not a check"]
fn bit_loop_speed() {
    use guion_runtime::Runtime;
    let source = "fn mix(n: Int) -> Int:\n    var x = 88172645463325252\n    var total = 0\n    var i = 0\n    while i < n:\n        set x = int_xor(x, int_shift_left(int_and(x, 1048575), 13))\n        set x = int_xor(x, int_shift_right(x, 7))\n        set total = total + int_bit_count(x) + int_bit_length(int_rotate_left(x, 5, 32))\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(mix(3000000))\n";
    let artifact = sort_support::build_artifact(source);
    for (label, machine) in [("machine code", true), ("interpreter only", false)] {
        let mut best = f64::MAX;
        for _ in 0..5 {
            let runtime = if machine {
                Runtime::new()
            } else {
                Runtime::vm_only()
            };
            let mut policy = policy();
            policy.instruction_limit = u64::MAX / 4;
            let mut instance = runtime.load(artifact.clone(), policy).expect("loads");
            let started = std::time::Instant::now();
            instance.invoke("main", vec![]).expect("runs");
            best = best.min(started.elapsed().as_secs_f64());
        }
        println!(
            "{label}: {:.1} ms for 3,000,000 iterations of 8 bit operations",
            best * 1000.0
        );
    }
}
