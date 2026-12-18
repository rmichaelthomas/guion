//! The integer bit operations: `int_and`, `int_or`, `int_xor`, `int_shift_left` and `int_shift_right`
//! (artifact format 83, any width from 111) and the width functions (format 111).

use std::path::PathBuf;
use std::process::{Command, Output};

/// The first artifact format that carries the bit operations.
const BIT_OPS_FIRST_FORMAT: u32 = 83;

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("guion-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Scratch(dir)
    }
}
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(scratch: &Scratch, source: &str) -> Output {
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts")
}

fn stdout_of(name: &str, source: &str) -> String {
    let scratch = Scratch::new(name);
    let output = run(&scratch, source);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn failure_of(name: &str, source: &str) -> String {
    let scratch = Scratch::new(name);
    let output = run(&scratch, source);
    assert!(!output.status.success());
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn and_or_xor_follow_two_complement_rules() {
    let out = stdout_of(
        "bits-logic",
        "fn main() -> Unit:\n    print(int_and(12, 10))\n    print(int_or(12, 10))\n    print(int_xor(12, 10))\n    print(int_and(-1, 255))\n    print(int_or(-8, 3))\n    print(int_xor(-1, 0))\n    print(int_and(9223372036854775807, -1))\n",
    );
    assert_eq!(out, "8\n14\n6\n255\n-5\n-1\n9223372036854775807\n");
}

#[test]
fn shifts_are_arithmetic_and_left_shift_does_not_wrap() {
    let out = stdout_of(
        "bits-shift",
        "fn main() -> Unit:\n    print(int_shift_left(1, 0))\n    print(int_shift_left(1, 10))\n    print(int_shift_left(5, 62))\n    print(int_shift_right(1024, 3))\n    print(int_shift_right(-1, 5))\n    print(int_shift_right(-9, 1))\n    print(int_shift_right(9223372036854775807, 63))\n    print(int_shift_left(-3, 2))\n",
    );
    assert_eq!(out, "1\n1024\n23058430092136939520\n128\n-1\n-5\n0\n-12\n");
}

#[test]
fn a_negative_or_oversized_shift_count_or_width_is_a_typed_error() {
    for (call, label) in [
        ("int_shift_left(1, -1)", "negative left"),
        ("int_shift_left(1, 65537)", "left past the bound"),
        ("int_shift_right(1, -1)", "negative right"),
        ("int_shift_right(1, 65537)", "right past the bound"),
        ("int_shift_right(1, 100000000000000000000)", "huge count"),
        ("int_shift_right_logical(1, -1, 8)", "negative logical"),
        (
            "int_shift_right_logical(1, 65537, 8)",
            "logical past the bound",
        ),
        ("int_rotate_left(1, -1, 8)", "negative rotate"),
        ("int_rotate_right(1, 65537, 8)", "rotate past the bound"),
        ("int_to_unsigned(1, 0)", "width zero"),
        ("int_to_signed(1, -5)", "negative width"),
        ("int_to_unsigned(1, 65537)", "width past the bound"),
        ("int_rotate_left(1, 1, 0)", "rotate width zero"),
        (
            "int_shift_right_logical(1, 1, 65537)",
            "logical width past the bound",
        ),
    ] {
        let err = failure_of(
            "bits-shift-range",
            &format!("fn main() -> Unit:\n    print({call})\n"),
        );
        assert!(err.contains("R_SHIFT_RANGE"), "{label}: {err}");
        assert!(!err.contains("panicked"), "{label}: {err}");
    }
}

#[test]
fn counts_and_widths_up_to_the_bound_work() {
    let out = stdout_of(
        "bits-bound",
        "fn main() -> Unit:\n    print(int_shift_left(1, 64))\n    print(int_shift_right(int_shift_left(1, 13000), 13000))\n    print(int_bit_length(int_to_unsigned(-1, 13000)))\n    print(int_shift_right(5, 65536))\n    print(int_shift_right(-5, 65536))\n",
    );
    assert_eq!(out, "18446744073709551616\n1\n13000\n0\n-1\n");
}

#[test]
fn a_result_past_the_integer_digit_limit_is_that_limit_error() {
    // 2^65536 has 19729 digits; the default limit is 4096.
    let err = failure_of(
        "bits-digit-limit",
        "fn main() -> Unit:\n    print(int_shift_left(1, 65536))\n",
    );
    assert!(err.contains("R_INTEGER_LIMIT"), "{err}");
}

#[test]
fn operands_wider_than_64_bits_follow_infinite_twos_complement() {
    let out = stdout_of(
        "bits-wide",
        "fn main() -> Unit:\n    print(int_and(18446744073709551616, -1))\n    print(int_or(18446744073709551616, 1))\n    print(int_xor(100000000000000000000, -1))\n    print(int_shift_right(-100000000000000000000, 1))\n    print(int_shift_left(100000000000000000000, 1))\n    print(int_and(-18446744073709551616, 18446744073709551615))\n    print(int_not(100000000000000000000))\n",
    );
    assert_eq!(
        out,
        "18446744073709551616\n18446744073709551617\n-100000000000000000001\n-50000000000000000000\n200000000000000000000\n0\n-100000000000000000001\n"
    );
}

#[test]
fn the_width_functions_give_python_answers() {
    let out = stdout_of(
        "bits-width-fns",
        "fn main() -> Unit:\n    print(int_bit_length(0))\n    print(int_bit_length(-256))\n    print(int_bit_count(-255))\n    print(int_to_unsigned(-1, 8))\n    print(int_to_unsigned(-1, 100))\n    print(int_to_signed(255, 8))\n    print(int_to_signed(127, 8))\n    print(int_shift_right_logical(-1, 4, 8))\n    print(int_rotate_left(129, 1, 8))\n    print(int_rotate_right(1, 1, 8))\n    print(int_rotate_left(1, 9, 8))\n",
    );
    assert_eq!(
        out,
        "0\n9\n8\n255\n1267650600228229401496703205375\n-1\n127\n15\n3\n128\n2\n"
    );
}

/// Runs the generator, the program it writes, and compares with Python's `int`.
fn check_against_python(seed: u32, per_function: u32) {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bits/gen_bits.py");
    let generated = Command::new("python3")
        .arg(&script)
        .args([seed.to_string(), per_function.to_string()])
        .output()
        .expect("python3 runs");
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let parsed: guion_json::Value = guion_json::from_slice(&generated.stdout).unwrap();
    let program = parsed["program"].as_str().unwrap();
    let expected = parsed["expected"].as_str().unwrap();
    let out = stdout_of(&format!("bits-python-{seed}"), program);
    let got = out.trim_end_matches('\n');
    let want = expected.trim_end_matches('\n');
    let wrong = got
        .lines()
        .zip(want.lines())
        .position(|(left, right)| left != right);
    assert!(
        got == want,
        "seed {seed}: first difference at case {wrong:?}: got {:?}, python {:?}",
        wrong.and_then(|i| got.lines().nth(i)),
        wrong.and_then(|i| want.lines().nth(i))
    );
}

#[test]
fn random_operands_agree_with_python_int() {
    for seed in 1..=4 {
        check_against_python(seed, 120);
    }
}

#[test]
fn bit_operations_check_their_operand_types() {
    let err = failure_of(
        "bits-types",
        "fn main() -> Unit:\n    print(int_and(1, \"a\"))\n",
    );
    assert!(!err.contains("panicked"), "{err}");
}

#[test]
fn old_format_rejects_bit_operations() {
    use guion_model::{Artifact, CodecFunction, Op};
    let scratch = Scratch::new("bits-old-format");
    std::fs::write(
        scratch.0.join("main.gu"),
        "fn main() -> Unit:\n    print(int_xor(6, 3))\n",
    )
    .unwrap();
    let built = scratch.0.join("main.gub");
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["build", "main.gu", "--output", built.to_str().unwrap()])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert!(output.status.success());
    let current = std::fs::read(&built).unwrap();
    let mut artifact = Artifact::from_bytes(&current).unwrap();
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::Codec(CodecFunction::IntXor)))));
    let previous = BIT_OPS_FIRST_FORMAT - 1;
    artifact.format_version = previous;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    let mut old = current;
    old[4..8].copy_from_slice(&previous.to_le_bytes());
    assert_eq!(
        Artifact::from_bytes(&old).unwrap_err().code,
        "E_ARTIFACT_VERSION"
    );
}

#[test]
fn base32_style_packing_round_trips_with_the_operations() {
    // Five bytes into eight 5-bit groups and back, the shape the beacons package uses.
    let out = stdout_of(
        "bits-pack",
        "fn main() -> Unit:\n    let word = int_or(int_shift_left(int_and(171, 255), 8), int_and(205, 255))\n    print(word)\n    print(int_and(int_shift_right(word, 3), 31))\n    print(int_and(word, 7))\n",
    );
    assert_eq!(out, "43981\n25\n5\n");
}

#[test]
fn format_110_refuses_the_new_functions() {
    use guion_model::{Artifact, CodecFunction, Op};
    let scratch = Scratch::new("bits-format-111");
    for (call, function) in [
        ("int_not(5)", CodecFunction::IntNot),
        ("int_bit_length(5)", CodecFunction::IntBitLength),
        ("int_bit_count(5)", CodecFunction::IntBitCount),
        ("int_to_unsigned(5, 8)", CodecFunction::IntToUnsigned),
        ("int_to_signed(5, 8)", CodecFunction::IntToSigned),
        (
            "int_shift_right_logical(5, 1, 8)",
            CodecFunction::IntShiftRightLogical,
        ),
        ("int_rotate_left(5, 1, 8)", CodecFunction::IntRotateLeft),
        ("int_rotate_right(5, 1, 8)", CodecFunction::IntRotateRight),
    ] {
        std::fs::write(
            scratch.0.join("main.gu"),
            format!("fn main() -> Unit:\n    print({call})\n"),
        )
        .unwrap();
        let built = scratch.0.join("main.gub");
        let output = Command::new(env!("CARGO_BIN_EXE_guion"))
            .args(["build", "main.gu", "--output", built.to_str().unwrap()])
            .current_dir(&scratch.0)
            .output()
            .expect("guion starts");
        assert!(output.status.success(), "{call}");
        let current = std::fs::read(&built).unwrap();
        let mut artifact = Artifact::from_bytes(&current).unwrap();
        assert_eq!(artifact.format_version, Artifact::CURRENT_VERSION);
        assert!(artifact.functions.iter().any(|f| f
            .code
            .iter()
            .any(|i| matches!(i.op, Op::Codec(found) if found == function))));
        artifact.format_version = 110;
        assert_eq!(
            artifact.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION",
            "{call}"
        );
        let mut old = current;
        old[4..8].copy_from_slice(&110u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&old).unwrap_err().code,
            "E_ARTIFACT_VERSION",
            "{call}"
        );
    }
}

/// Loops over random operands, one per bit function, written so that every function compiles to
/// machine code: the totals are Python's, and `inspect --speed` says each loop is machine code.
#[test]
fn machine_code_loops_agree_with_python_int() {
    let script =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/bits/gen_bits_machine.py");
    for seed in [3, 5, 8] {
        let generated = Command::new("python3")
            .arg(&script)
            .args([seed.to_string(), "1500".to_owned()])
            .output()
            .expect("python3 runs");
        assert!(
            generated.status.success(),
            "{}",
            String::from_utf8_lossy(&generated.stderr)
        );
        let parsed: guion_json::Value = guion_json::from_slice(&generated.stdout).unwrap();
        let program = parsed["program"].as_str().unwrap();
        let expected = parsed["expected"].as_str().unwrap();
        let out = stdout_of(&format!("bits-machine-{seed}"), program);
        assert_eq!(out, expected, "seed {seed}");
        if seed == 3 {
            let scratch = Scratch::new("bits-machine-speed");
            std::fs::write(scratch.0.join("main.gu"), program).unwrap();
            let report = Command::new(env!("CARGO_BIN_EXE_guion"))
                .args(["inspect", "--speed", "--json", "main.gu"])
                .current_dir(&scratch.0)
                .output()
                .expect("guion starts");
            let report: guion_json::Value = guion_json::from_slice(&report.stdout).unwrap();
            for name in parsed["functions"].as_array().unwrap() {
                let row = report["functions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|row| row["function"] == *name)
                    .unwrap_or_else(|| panic!("{name} is listed"));
                assert_eq!(row["runs_as"], "machine code", "{name}");
            }
        }
    }
}
