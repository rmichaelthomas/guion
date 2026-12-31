//! `std:decimal`: exact decimal numbers written in Guion. Every expected value below was computed with
//! Python's `decimal` module (Context(prec=34, rounding=ROUND_HALF_EVEN, Emin=-6143, Emax=6144), and a
//! context of large precision for exact intermediate values) by a script that drives the same inputs,
//! never written from memory; display texts follow the module's documented display rule. The
//! 1,600,000-case cross-check against Python and the General Decimal Arithmetic test files is in
//! `scripts/verify-decimal-and-formula-crosscheck.py`; these tests are the readable, fixed subset.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "guion-decimal-{name}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::SeqCst)
        ));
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

fn run(name: &str, source: &str) -> String {
    let scratch = Scratch::new(name);
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let output: Output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&scratch.0)
        .output()
        .expect("guion starts");
    assert!(
        output.status.success(),
        "stdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

const PRELUDE: &str = r####"import "std:types"
import "std:decimal"

fn p(t: Text) -> Decimal:
    match decimal_parse(t):
        Ok(d):
            return d
        Err(e):
            print("BAD OPERAND " + t)
            return decimal_zero()

fn q(c: Int, e: Int) -> Decimal:
    return Decimal(c, e)

fn show(r: Result[Decimal, StdError]) -> Text:
    match r:
        Ok(d):
            return decimal_to_text(d)
        Err(e):
            return e.code

fn raw(r: Result[Decimal, StdError]) -> Text:
    match r:
        Ok(d):
            return f"{d.coefficient},{d.exponent}"
        Err(e):
            return e.code

fn raw_plain(d: Decimal) -> Text:
    return f"{d.coefficient},{d.exponent}"

fn bool_text(b: Bool) -> Text:
    if b:
        return "true"
    return "false"

fn float_text(r: Result[Float64, StdError]) -> Text:
    match r:
        Ok(x):
            return float_to_text(x)
        Err(e):
            return e.code
"####;

/// Runs each expression (a `Text`) in one program and compares what it prints with the expected text.
fn check(cases: &[(&str, &str)]) {
    let mut source = String::from(PRELUDE);
    source.push_str("\nfn main() -> Int:\n");
    for (expression, _) in cases {
        source.push_str(&format!("    print({expression})\n"));
    }
    source.push_str("    return 0\n");
    let output = run("check", &source);
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines.len(), cases.len(), "one line per case:\n{output}");
    let mut wrong = Vec::new();
    for ((expression, expected), actual) in cases.iter().zip(lines) {
        if *expected != actual {
            wrong.push(format!(
                "{expression}\n    expected {expected}\n    got      {actual}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} differ:\n{}",
        wrong.len(),
        cases.len(),
        wrong.join("\n")
    );
}

#[test]
fn parse_reads_decimal_numbers() {
    // Expected values: Python's decimal, Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144), create_decimal; the display rule is the module's (plain from e-40 to e40).
    check(&[
        (r####"show(decimal_parse("0"))"####, r####"0"####),
        (r####"show(decimal_parse("-0"))"####, r####"0"####),
        (r####"show(decimal_parse("+5"))"####, r####"5"####),
        (r####"show(decimal_parse("1.50"))"####, r####"1.5"####),
        (r####"show(decimal_parse("00012"))"####, r####"12"####),
        (r####"show(decimal_parse(".5"))"####, r####"0.5"####),
        (r####"show(decimal_parse("5."))"####, r####"5"####),
        (r####"show(decimal_parse("-.5e1"))"####, r####"-5"####),
        (r####"show(decimal_parse("1e5"))"####, r####"100000"####),
        (r####"show(decimal_parse("1E-5"))"####, r####"0.00001"####),
        (
            r####"show(decimal_parse("123.456e2"))"####,
            r####"12345.6"####,
        ),
        (r####"show(decimal_parse("0.000"))"####, r####"0"####),
        (r####"show(decimal_parse("0e5"))"####, r####"0"####),
        (r####"show(decimal_parse("0E-7000"))"####, r####"0"####),
        (
            r####"show(decimal_parse("1111111111111111111111111111111111"))"####,
            r####"1111111111111111111111111111111111"####,
        ),
        (
            r####"show(decimal_parse("1111111111111111111111111111111115"))"####,
            r####"1111111111111111111111111111111115"####,
        ),
        (
            r####"show(decimal_parse("1234567890123456789012345678901234.5"))"####,
            r####"1234567890123456789012345678901234"####,
        ),
        (
            r####"show(decimal_parse("1234567890123456789012345678901235.5"))"####,
            r####"1234567890123456789012345678901236"####,
        ),
        (
            r####"show(decimal_parse("12345678901234567890123456789012345"))"####,
            r####"12345678901234567890123456789012340"####,
        ),
        (
            r####"show(decimal_parse("99999999999999999999999999999999999"))"####,
            r####"100000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_parse("9999999999999999999999999999999999.5"))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_parse("9.99e6144"))"####,
            r####"9.99e+6144"####,
        ),
        (r####"show(decimal_parse("1e6144"))"####, r####"1e+6144"####),
        (
            r####"show(decimal_parse("1e-6143"))"####,
            r####"1e-6143"####,
        ),
        (
            r####"show(decimal_parse("1e-6176"))"####,
            r####"1e-6176"####,
        ),
        (
            r####"show(decimal_parse("6e-6177"))"####,
            r####"1e-6176"####,
        ),
        (r####"show(decimal_parse("4e-6177"))"####, r####"0"####),
        (r####"show(decimal_parse("5e-6177"))"####, r####"0"####),
        (
            r####"show(decimal_parse("15e-6177"))"####,
            r####"2e-6176"####,
        ),
        (
            r####"show(decimal_parse("25e-6177"))"####,
            r####"2e-6176"####,
        ),
        (r####"show(decimal_parse("0.1"))"####, r####"0.1"####),
        (r####"show(decimal_parse("100"))"####, r####"100"####),
        (r####"show(decimal_parse("100.00"))"####, r####"100"####),
        (r####"show(decimal_parse("-12.50"))"####, r####"-12.5"####),
        (
            r####"show(decimal_parse("10000000000000000000000000000000000000000"))"####,
            r####"10000000000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_parse("00000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000007"))"####,
            r####"7"####,
        ),
        (
            r####"show(decimal_parse("7.0000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"))"####,
            r####"7"####,
        ),
        (
            r####"show(decimal_parse("10000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001e-99"))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_parse("10000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001"))"####,
            r####"1e+121"####,
        ),
        (
            r####"show(decimal_parse("123456789012345678901234567890123450000e-4"))"####,
            r####"12345678901234567890123456789012340"####,
        ),
    ]);
}

#[test]
fn parse_rejects_what_is_not_a_decimal_number() {
    // Validity is the grammar of the header comment; Python's decimal accepts more (spaces, underscores, names, other digits), which is why the grammar is checked with a regular expression in the cross-check. Overflow values: Python's decimal.
    check(&[
        (
            r####"show(decimal_parse(""))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse(" "))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("+"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("-"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("."))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("+."))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("e5"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1e"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1e+"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1e-"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1e5.5"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1.2.3"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("--1"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("+-1"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse(" 1"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1 "))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1_000"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("0x10"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("inf"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("Infinity"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("nan"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1,5"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1ee5"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1d5"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1.5é"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("٣"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("１２"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1e٣"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("−1"))"####,
            r####"E_DECIMAL_PARSE"####,
        ),
        (
            r####"show(decimal_parse("1e6145"))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_parse("-9.99999999999999999999999999999999995e6144"))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_parse("1e99999999999999999999999999999999"))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_parse("1e-99999999999999999999999999999999"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_parse("0e99999999999999999999999999999999"))"####,
            r####"0"####,
        ),
    ]);
}

#[test]
fn to_text_plain_and_scientific() {
    // The display rule is the module's contract (plain notation for exponents -40 to 40 after normalizing, scientific otherwise); the expected texts come from the cross-check's independent Python implementation of that rule, and the coefficients and exponents are checked against Python's decimal (normalization).
    check(&[
        (r####"decimal_to_text(q(0, 0))"####, r####"0"####),
        (r####"decimal_to_text(q(0, 5))"####, r####"0"####),
        (r####"decimal_to_text(q(5, 0))"####, r####"5"####),
        (r####"decimal_to_text(q(-5, 0))"####, r####"-5"####),
        (r####"decimal_to_text(q(1050, 0))"####, r####"1050"####),
        (r####"decimal_to_text(q(42, -4))"####, r####"0.0042"####),
        (r####"decimal_to_text(q(-125, -1))"####, r####"-12.5"####),
        (
            r####"decimal_to_text(q(1, 40))"####,
            r####"10000000000000000000000000000000000000000"####,
        ),
        (r####"decimal_to_text(q(1, 41))"####, r####"1e+41"####),
        (
            r####"decimal_to_text(q(15, 40))"####,
            r####"150000000000000000000000000000000000000000"####,
        ),
        (
            r####"decimal_to_text(q(15, 39))"####,
            r####"15000000000000000000000000000000000000000"####,
        ),
        (
            r####"decimal_to_text(q(1, -40))"####,
            r####"0.0000000000000000000000000000000000000001"####,
        ),
        (r####"decimal_to_text(q(1, -41))"####, r####"1e-41"####),
        (r####"decimal_to_text(q(15, -41))"####, r####"1.5e-40"####),
        (
            r####"decimal_to_text(q(123, -40))"####,
            r####"0.0000000000000000000000000000000000000123"####,
        ),
        (r####"decimal_to_text(q(123, -42))"####, r####"1.23e-40"####),
        (r####"decimal_to_text(q(-1, 41))"####, r####"-1e+41"####),
        (r####"decimal_to_text(q(1, -6176))"####, r####"1e-6176"####),
        (
            r####"decimal_to_text(q(-999, 6142))"####,
            r####"-9.99e+6144"####,
        ),
        (
            r####"decimal_to_text(q(1000000000000000000000000000000000, 0))"####,
            r####"1000000000000000000000000000000000"####,
        ),
        (
            r####"decimal_to_text(q(1000000000000000000000000000000001, -33))"####,
            r####"1.000000000000000000000000000000001"####,
        ),
        (r####"decimal_to_text(q(12345, -5))"####, r####"0.12345"####),
        (r####"decimal_to_text(q(100, -2))"####, r####"1"####),
        (r####"decimal_to_text(q(1000, -3))"####, r####"1"####),
        (r####"decimal_to_text(q(5, -1))"####, r####"0.5"####),
        (
            r####"decimal_to_text(q(5, -40))"####,
            r####"0.0000000000000000000000000000000000000005"####,
        ),
        (
            r####"decimal_to_text(q(5, -39))"####,
            r####"0.000000000000000000000000000000000000005"####,
        ),
        (r####"decimal_to_text(q(1, 6144))"####, r####"1e+6144"####),
        (
            r####"decimal_to_text(q(9000000000000000000000000000000000, 6111))"####,
            r####"9e+6144"####,
        ),
        (
            r####"decimal_to_text(q(123456, 38))"####,
            r####"12345600000000000000000000000000000000000000"####,
        ),
        (
            r####"decimal_to_text(q(123456, -45))"####,
            r####"1.23456e-40"####,
        ),
        (r####"decimal_to_text(q(7, -6143))"####, r####"7e-6143"####),
    ]);
}

#[test]
fn add_rounds_once_and_normalizes() {
    // Expected values: Python's decimal (context of the header comment), compared as normalized values.
    check(&[
        (
            r####"show(decimal_add(p("1.1"), p("2.2")))"####,
            r####"3.3"####,
        ),
        (
            r####"show(decimal_add(p("0.1"), p("0.2")))"####,
            r####"0.3"####,
        ),
        (
            r####"show(decimal_add(p("1.10"), p("2.205")))"####,
            r####"3.305"####,
        ),
        (r####"show(decimal_add(p("-5"), p("5")))"####, r####"0"####),
        (
            r####"show(decimal_add(p("100"), p("-0.01")))"####,
            r####"99.99"####,
        ),
        (r####"show(decimal_add(p("0"), p("0")))"####, r####"0"####),
        (
            r####"show(decimal_add(p("0"), p("-3.50")))"####,
            r####"-3.5"####,
        ),
        (
            r####"show(decimal_add(p("1e30"), p("1")))"####,
            r####"1000000000000000000000000000001"####,
        ),
        (
            r####"show(decimal_add(p("1e34"), p("1")))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_add(p("1e34"), p("0.5")))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_add(p("1e34"), p("1.5")))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_add(p("1e34"), p("2.5")))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_add(p("1234567890123456789012345678901234"), p("0.5")))"####,
            r####"1234567890123456789012345678901234"####,
        ),
        (
            r####"show(decimal_add(p("1234567890123456789012345678901234"), p("1.5")))"####,
            r####"1234567890123456789012345678901236"####,
        ),
        (
            r####"show(decimal_add(p("9999999999999999999999999999999999"), p("1")))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_add(p("9999999999999999999999999999999999"), p("0.4")))"####,
            r####"9999999999999999999999999999999999"####,
        ),
        (
            r####"show(decimal_add(p("9999999999999999999999999999999999"), p("0.5")))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_add(p("1e6144"), p("1e6144")))"####,
            r####"2e+6144"####,
        ),
        (
            r####"show(decimal_add(p("9.999999999999999999999999999999999e6144"), p("1e6111")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_add(p("9.999999999999999999999999999999999e6144"), p("4e6110")))"####,
            r####"9.999999999999999999999999999999999e+6144"####,
        ),
        (
            r####"show(decimal_add(p("1e-6176"), p("1e-6176")))"####,
            r####"2e-6176"####,
        ),
        (
            r####"show(decimal_add(p("1e-6176"), p("-1e-6176")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_add(p("3e-6176"), q(5, -6177)))"####,
            r####"4e-6176"####,
        ),
        (
            r####"show(decimal_add(p("1e1000"), p("1e-1000")))"####,
            r####"1e+1000"####,
        ),
        (
            r####"show(decimal_add(p("1e1000"), p("-1e-1000")))"####,
            r####"1e+1000"####,
        ),
        (
            r####"show(decimal_add(p("12345678901234567890123456789012.34"), p("0.005")))"####,
            r####"12345678901234567890123456789012.34"####,
        ),
        (
            r####"show(decimal_add(p("12345678901234567890123456789012.34"), p("0.0051")))"####,
            r####"12345678901234567890123456789012.35"####,
        ),
        (
            r####"show(decimal_add(p("-1e-50"), p("1")))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_add(q(10000000000000000000000000000000000000000, 0), q(1, 0)))"####,
            r####"10000000000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_add(q(1000, -3), q(2000, -3)))"####,
            r####"3"####,
        ),
        (r####"show(decimal_add(q(0, 9), q(1, 0)))"####, r####"1"####),
        (
            r####"show(decimal_add(q(5, 1), q(5, -1)))"####,
            r####"50.5"####,
        ),
    ]);
}

#[test]
fn sub_is_add_of_the_negative() {
    // Expected values: Python's decimal.
    check(&[
        (
            r####"show(decimal_sub(p("1.1"), p("2.2")))"####,
            r####"-1.1"####,
        ),
        (
            r####"show(decimal_sub(p("0.1"), p("0.2")))"####,
            r####"-0.1"####,
        ),
        (
            r####"show(decimal_sub(p("1.10"), p("2.205")))"####,
            r####"-1.105"####,
        ),
        (
            r####"show(decimal_sub(p("-5"), p("5")))"####,
            r####"-10"####,
        ),
        (
            r####"show(decimal_sub(p("100"), p("-0.01")))"####,
            r####"100.01"####,
        ),
        (r####"show(decimal_sub(p("0"), p("0")))"####, r####"0"####),
        (
            r####"show(decimal_sub(p("0"), p("-3.50")))"####,
            r####"3.5"####,
        ),
        (
            r####"show(decimal_sub(p("1e30"), p("1")))"####,
            r####"999999999999999999999999999999"####,
        ),
        (
            r####"show(decimal_sub(p("1e34"), p("1")))"####,
            r####"9999999999999999999999999999999999"####,
        ),
        (
            r####"show(decimal_sub(p("1e34"), p("0.5")))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_sub(p("1e34"), p("1.5")))"####,
            r####"9999999999999999999999999999999998"####,
        ),
        (
            r####"show(decimal_sub(p("1e34"), p("2.5")))"####,
            r####"9999999999999999999999999999999998"####,
        ),
        (
            r####"show(decimal_sub(p("1234567890123456789012345678901234"), p("0.5")))"####,
            r####"1234567890123456789012345678901234"####,
        ),
        (
            r####"show(decimal_sub(p("1234567890123456789012345678901234"), p("1.5")))"####,
            r####"1234567890123456789012345678901232"####,
        ),
        (
            r####"show(decimal_sub(p("9999999999999999999999999999999999"), p("1")))"####,
            r####"9999999999999999999999999999999998"####,
        ),
        (
            r####"show(decimal_sub(p("9999999999999999999999999999999999"), p("0.4")))"####,
            r####"9999999999999999999999999999999999"####,
        ),
        (
            r####"show(decimal_sub(p("9999999999999999999999999999999999"), p("0.5")))"####,
            r####"9999999999999999999999999999999998"####,
        ),
        (
            r####"show(decimal_sub(p("1e6144"), p("1e6144")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_sub(p("9.999999999999999999999999999999999e6144"), p("1e6111")))"####,
            r####"9.999999999999999999999999999999998e+6144"####,
        ),
        (
            r####"show(decimal_sub(p("9.999999999999999999999999999999999e6144"), p("4e6110")))"####,
            r####"9.999999999999999999999999999999999e+6144"####,
        ),
        (
            r####"show(decimal_sub(p("1e-6176"), p("1e-6176")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_sub(p("1e-6176"), p("-1e-6176")))"####,
            r####"2e-6176"####,
        ),
        (
            r####"show(decimal_sub(p("3e-6176"), q(5, -6177)))"####,
            r####"2e-6176"####,
        ),
        (
            r####"show(decimal_sub(p("1e1000"), p("1e-1000")))"####,
            r####"1e+1000"####,
        ),
        (
            r####"show(decimal_sub(p("1e1000"), p("-1e-1000")))"####,
            r####"1e+1000"####,
        ),
        (
            r####"show(decimal_sub(p("12345678901234567890123456789012.34"), p("0.005")))"####,
            r####"12345678901234567890123456789012.34"####,
        ),
        (
            r####"show(decimal_sub(p("12345678901234567890123456789012.34"), p("0.0051")))"####,
            r####"12345678901234567890123456789012.33"####,
        ),
        (
            r####"show(decimal_sub(p("-1e-50"), p("1")))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_sub(q(10000000000000000000000000000000000000000, 0), q(1, 0)))"####,
            r####"10000000000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_sub(q(1000, -3), q(2000, -3)))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_sub(q(0, 9), q(1, 0)))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_sub(q(5, 1), q(5, -1)))"####,
            r####"49.5"####,
        ),
    ]);
}

#[test]
fn mul_rounds_once_and_normalizes() {
    // Expected values: Python's decimal.
    check(&[
        (
            r####"show(decimal_mul(p("12.5"), p("8")))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_mul(p("0.1"), p("0.1")))"####,
            r####"0.01"####,
        ),
        (
            r####"show(decimal_mul(p("-3"), p("7")))"####,
            r####"-21"####,
        ),
        (
            r####"show(decimal_mul(p("0"), p("123.45")))"####,
            r####"0"####,
        ),
        (r####"show(decimal_mul(p("-0"), p("-1")))"####, r####"0"####),
        (
            r####"show(decimal_mul(p("1e3000"), p("1e3000")))"####,
            r####"1e+6000"####,
        ),
        (
            r####"show(decimal_mul(p("1e3000"), p("1e-3000")))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_mul(p("123456789012345678901234567890"), p("123456789012345678901234567890")))"####,
            r####"15241578753238836750495351562536200000000000000000000000000"####,
        ),
        (
            r####"show(decimal_mul(p("9999999999999999999999999999999999"), p("9999999999999999999999999999999999")))"####,
            r####"99999999999999999999999999999999980000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_mul(p("1e-3100"), p("1e-3100")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_mul(p("1e-3000"), p("5e-3000")))"####,
            r####"5e-6000"####,
        ),
        (
            r####"show(decimal_mul(p("2e-3100"), p("5e-3077")))"####,
            r####"1e-6176"####,
        ),
        (
            r####"show(decimal_mul(p("1.5"), p("1e6144")))"####,
            r####"1.5e+6144"####,
        ),
        (
            r####"show(decimal_mul(p("9.999999999999999999999999999999999e6144"), q(10000000000000000000000000000000005, -34)))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_mul(q(10000000000000000000000000000000001, 0), q(1, 0)))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_mul(q(5, -1), q(5, -1)))"####,
            r####"0.25"####,
        ),
        (
            r####"show(decimal_mul(p("1e-6176"), p("0.4")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_mul(p("1e-6176"), p("0.5")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_mul(p("1e-6176"), p("0.6")))"####,
            r####"1e-6176"####,
        ),
        (
            r####"show(decimal_mul(p("1e-6176"), p("1.5")))"####,
            r####"2e-6176"####,
        ),
        (
            r####"show(decimal_mul(p("1e-6176"), p("2.5")))"####,
            r####"2e-6176"####,
        ),
    ]);
}

#[test]
fn div_rounds_to_34_digits() {
    // Expected values: Python's decimal; a zero divisor, 0 / 0 included, is R_DIV_ZERO (plan call 3).
    check(&[
        (
            r####"show(decimal_div(p("1"), p("3")))"####,
            r####"0.3333333333333333333333333333333333"####,
        ),
        (
            r####"show(decimal_div(p("2"), p("3")))"####,
            r####"0.6666666666666666666666666666666667"####,
        ),
        (
            r####"show(decimal_div(p("-100"), p("3")))"####,
            r####"-33.33333333333333333333333333333333"####,
        ),
        (
            r####"show(decimal_div(p("100"), p("8")))"####,
            r####"12.5"####,
        ),
        (
            r####"show(decimal_div(p("1"), p("8")))"####,
            r####"0.125"####,
        ),
        (
            r####"show(decimal_div(p("10"), p("4")))"####,
            r####"2.5"####,
        ),
        (r####"show(decimal_div(p("0"), p("5")))"####, r####"0"####),
        (
            r####"show(decimal_div(p("5"), p("0")))"####,
            r####"R_DIV_ZERO"####,
        ),
        (
            r####"show(decimal_div(p("0"), p("0")))"####,
            r####"R_DIV_ZERO"####,
        ),
        (
            r####"show(decimal_div(p("-5"), p("0")))"####,
            r####"R_DIV_ZERO"####,
        ),
        (
            r####"show(decimal_div(p("1"), p("7")))"####,
            r####"0.1428571428571428571428571428571429"####,
        ),
        (
            r####"show(decimal_div(p("22"), p("7")))"####,
            r####"3.142857142857142857142857142857143"####,
        ),
        (
            r####"show(decimal_div(p("1e3000"), p("1e-3000")))"####,
            r####"1e+6000"####,
        ),
        (
            r####"show(decimal_div(p("1e-3000"), p("1e3000")))"####,
            r####"1e-6000"####,
        ),
        (
            r####"show(decimal_div(p("1"), p("1e-6144")))"####,
            r####"1e+6144"####,
        ),
        (
            r####"show(decimal_div(p("1e6144"), p("1e-1")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_div(p("9999999999999999999999999999999999"), p("1e-10")))"####,
            r####"99999999999999999999999999999999990000000000"####,
        ),
        (
            r####"show(decimal_div(p("1"), p("3e-6176")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_div(p("5e-6176"), p("2")))"####,
            r####"2e-6176"####,
        ),
        (
            r####"show(decimal_div(p("5e-6176"), p("10")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_div(p("15e-6176"), p("10")))"####,
            r####"2e-6176"####,
        ),
        (
            r####"show(decimal_div(p("25e-6176"), p("10")))"####,
            r####"2e-6176"####,
        ),
        (
            r####"show(decimal_div(p("1234567890123456789012345678901234"), p("1")))"####,
            r####"1234567890123456789012345678901234"####,
        ),
        (
            r####"show(decimal_div(q(1000000000000000000000000000000000000, 0), q(3, 0)))"####,
            r####"333333333333333333333333333333333300"####,
        ),
        (
            r####"show(decimal_div(q(10000000000000000000000000000000000000005, 0), q(10000000000000000000000000000000000, 0)))"####,
            r####"1000000"####,
        ),
        (
            r####"show(decimal_div(p("123456789"), p("1000")))"####,
            r####"123456.789"####,
        ),
        (
            r####"show(decimal_div(p("1"), p("-3")))"####,
            r####"-0.3333333333333333333333333333333333"####,
        ),
        (
            r####"show(decimal_div(p("-1"), p("-3")))"####,
            r####"0.3333333333333333333333333333333333"####,
        ),
        (
            r####"show(decimal_div(p("1e34"), p("3")))"####,
            r####"3333333333333333333333333333333333"####,
        ),
        (
            r####"show(decimal_div(q(1000, -3), q(4, 0)))"####,
            r####"0.25"####,
        ),
        (
            r####"show(decimal_div(q(6, 3), q(3, 2)))"####,
            r####"20"####,
        ),
        (
            r####"show(decimal_div(q(5877137844, -7), q(51554545337, 6137)))"####,
            r####"1.1399844195274199514176582563623e-6145"####,
        ),
        (
            r####"show(decimal_div(q(7, -6100), q(3, 70)))"####,
            r####"2.333333e-6170"####,
        ),
        (
            r####"show(decimal_div(q(7, -6100), q(3, 76)))"####,
            r####"2e-6176"####,
        ),
        (
            r####"show(decimal_div(q(7, -6100), q(3, 77)))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_div(q(1, 6000), q(3, -150)))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_div(q(1, 6000), q(3, -144)))"####,
            r####"3.333333333333333333333333333333333e+6143"####,
        ),
        (
            r####"show(decimal_div(q(1, 6000), q(3, -143)))"####,
            r####"3.333333333333333333333333333333333e+6142"####,
        ),
    ]);
}

#[test]
fn div_floor_rounds_toward_minus_infinity() {
    // Expected values: Python's decimal; Python's // truncates, so the floor is computed from its truncated quotient and remainder (exactly, in a context of large precision). A quotient whose integer part has more than 34 digits is R_DECIMAL_OVERFLOW (plan call 3).
    check(&[
        (
            r####"show(decimal_div_floor(p("7"), p("2")))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_div_floor(p("-7"), p("2")))"####,
            r####"-4"####,
        ),
        (
            r####"show(decimal_div_floor(p("7"), p("-2")))"####,
            r####"-4"####,
        ),
        (
            r####"show(decimal_div_floor(p("-7"), p("-2")))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_div_floor(p("7.5"), p("2")))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_div_floor(p("-7.5"), p("2")))"####,
            r####"-4"####,
        ),
        (
            r####"show(decimal_div_floor(p("1"), p("3")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_div_floor(p("-1"), p("3")))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_div_floor(p("1"), p("-3")))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_div_floor(p("0"), p("5")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_div_floor(p("5"), p("0")))"####,
            r####"R_DIV_ZERO"####,
        ),
        (
            r####"show(decimal_div_floor(p("0"), p("0")))"####,
            r####"R_DIV_ZERO"####,
        ),
        (
            r####"show(decimal_div_floor(p("6"), p("3")))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_div_floor(p("-6"), p("3")))"####,
            r####"-2"####,
        ),
        (
            r####"show(decimal_div_floor(p("10"), p("0.3")))"####,
            r####"33"####,
        ),
        (
            r####"show(decimal_div_floor(p("-10"), p("0.3")))"####,
            r####"-34"####,
        ),
        (
            r####"show(decimal_div_floor(p("0.5"), p("0.2")))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_div_floor(p("1e30"), p("7")))"####,
            r####"142857142857142857142857142857"####,
        ),
        (
            r####"show(decimal_div_floor(p("1e33"), p("1")))"####,
            r####"1000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_div_floor(p("9999999999999999999999999999999999"), p("1")))"####,
            r####"9999999999999999999999999999999999"####,
        ),
        (
            r####"show(decimal_div_floor(p("1e34"), p("1")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_div_floor(p("-9999999999999999999999999999999999"), p("1")))"####,
            r####"-9999999999999999999999999999999999"####,
        ),
        (
            r####"show(decimal_div_floor(p("-999999999999999999999999999999999.5"), p("1")))"####,
            r####"-1000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_div_floor(p("1e35"), p("1")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_div_floor(p("1e-30"), p("1e30")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_div_floor(p("-1e-30"), p("1e30")))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_div_floor(p("1e1000"), p("1e-1000")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_div_floor(p("1e-1000"), p("-1e1000")))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_div_floor(p("12.34"), p("5.67")))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_div_floor(p("-12.34"), p("5.67")))"####,
            r####"-3"####,
        ),
        (
            r####"show(decimal_div_floor(p("12.34"), p("-5.67")))"####,
            r####"-3"####,
        ),
        (
            r####"show(decimal_div_floor(p("12345678901234567890123456789012"), p("0.001")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_div_floor(p("1e1000"), p("3")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_div_floor(q(1000, -3), q(3, 0)))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_div_floor(p("1e40"), p("1e30")))"####,
            r####"10000000000"####,
        ),
        (
            r####"show(decimal_div_floor(p("1e-6176"), p("3e-6176")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_div_floor(p("-1e-6176"), p("3e-6176")))"####,
            r####"-1"####,
        ),
    ]);
}

#[test]
fn rem_has_the_sign_of_the_divisor() {
    // Expected values: Python's decimal; Python's % takes the sign of the dividend, so the remainder with the divisor's sign is computed from its exact truncated remainder.
    check(&[
        (r####"show(decimal_rem(p("7"), p("2")))"####, r####"1"####),
        (r####"show(decimal_rem(p("-7"), p("2")))"####, r####"1"####),
        (r####"show(decimal_rem(p("7"), p("-2")))"####, r####"-1"####),
        (
            r####"show(decimal_rem(p("-7"), p("-2")))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_rem(p("7.5"), p("2")))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_rem(p("-7.5"), p("2")))"####,
            r####"0.5"####,
        ),
        (r####"show(decimal_rem(p("1"), p("3")))"####, r####"1"####),
        (r####"show(decimal_rem(p("-1"), p("3")))"####, r####"2"####),
        (r####"show(decimal_rem(p("1"), p("-3")))"####, r####"-2"####),
        (r####"show(decimal_rem(p("0"), p("5")))"####, r####"0"####),
        (
            r####"show(decimal_rem(p("5"), p("0")))"####,
            r####"R_DIV_ZERO"####,
        ),
        (
            r####"show(decimal_rem(p("0"), p("0")))"####,
            r####"R_DIV_ZERO"####,
        ),
        (r####"show(decimal_rem(p("6"), p("3")))"####, r####"0"####),
        (r####"show(decimal_rem(p("-6"), p("3")))"####, r####"0"####),
        (
            r####"show(decimal_rem(p("10"), p("0.3")))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_rem(p("-10"), p("0.3")))"####,
            r####"0.2"####,
        ),
        (
            r####"show(decimal_rem(p("0.5"), p("0.2")))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_rem(p("1e30"), p("7")))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_rem(p("1e33"), p("1")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_rem(p("9999999999999999999999999999999999"), p("1")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_rem(p("1e34"), p("1")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_rem(p("-9999999999999999999999999999999999"), p("1")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_rem(p("-999999999999999999999999999999999.5"), p("1")))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_rem(p("1e35"), p("1")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_rem(p("1e-30"), p("1e30")))"####,
            r####"0.000000000000000000000000000001"####,
        ),
        (
            r####"show(decimal_rem(p("-1e-30"), p("1e30")))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_rem(p("1e1000"), p("1e-1000")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_rem(p("1e-1000"), p("-1e1000")))"####,
            r####"-1e+1000"####,
        ),
        (
            r####"show(decimal_rem(p("12.34"), p("5.67")))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_rem(p("-12.34"), p("5.67")))"####,
            r####"4.67"####,
        ),
        (
            r####"show(decimal_rem(p("12.34"), p("-5.67")))"####,
            r####"-4.67"####,
        ),
        (
            r####"show(decimal_rem(p("12345678901234567890123456789012"), p("0.001")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_rem(p("1e1000"), p("3")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_rem(q(1000, -3), q(3, 0)))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_rem(p("1e40"), p("1e30")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_rem(p("1e-6176"), p("3e-6176")))"####,
            r####"1e-6176"####,
        ),
        (
            r####"show(decimal_rem(p("-1e-6176"), p("3e-6176")))"####,
            r####"2e-6176"####,
        ),
    ]);
}

#[test]
fn round_in_all_six_modes() {
    // Expected values: Python's decimal, quantize in each mode, in a context of large precision, then the module's rounding of the result.
    check(&[
        (
            r####"show(decimal_round(p("2.5"), 0, "half_even"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "half_up"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "down"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "up"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "floor"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "ceiling"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 1, "half_even"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 1, "half_up"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 1, "down"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 1, "up"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 1, "floor"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 1, "ceiling"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 2, "down"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 2, "up"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 2, "floor"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 2, "ceiling"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), -1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), -1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), -1, "ceiling"))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), -2, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), -2, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), -2, "ceiling"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 40, "half_even"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 0, "half_even"))"####,
            r####"-2"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 0, "half_up"))"####,
            r####"-3"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 0, "down"))"####,
            r####"-2"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 0, "up"))"####,
            r####"-3"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 0, "floor"))"####,
            r####"-3"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 0, "ceiling"))"####,
            r####"-2"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 1, "half_even"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 1, "half_up"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 1, "down"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 1, "up"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 1, "floor"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 1, "ceiling"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), 2, "floor"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), -1, "floor"))"####,
            r####"-10"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), -1, "ceiling"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), -2, "floor"))"####,
            r####"-100"####,
        ),
        (
            r####"show(decimal_round(p("-2.5"), -2, "ceiling"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 0, "half_even"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 0, "half_up"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 0, "down"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 0, "up"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 0, "floor"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 0, "ceiling"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 1, "half_even"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 1, "half_up"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 1, "down"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 1, "up"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 1, "floor"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 1, "ceiling"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 2, "half_up"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 2, "up"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), -1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), -1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), -1, "up"))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), -2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), -2, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), -2, "up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 40, "up"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 40, "ceiling"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 0, "half_even"))"####,
            r####"-2"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 0, "half_up"))"####,
            r####"-2"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 0, "down"))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 0, "up"))"####,
            r####"-2"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 0, "floor"))"####,
            r####"-2"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 0, "ceiling"))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 1, "half_even"))"####,
            r####"-1.5"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 1, "half_up"))"####,
            r####"-1.5"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 1, "down"))"####,
            r####"-1.5"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 1, "up"))"####,
            r####"-1.5"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 1, "floor"))"####,
            r####"-1.5"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 1, "ceiling"))"####,
            r####"-1.5"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 40, "down"))"####,
            r####"-1.5"####,
        ),
        (
            r####"show(decimal_round(p("-1.5"), 40, "floor"))"####,
            r####"-1.5"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 0, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 0, "half_up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 0, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 0, "up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 0, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 0, "ceiling"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 1, "half_even"))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 1, "half_up"))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 1, "down"))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 1, "up"))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 1, "floor"))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 1, "ceiling"))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 2, "half_even"))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 2, "half_up"))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), -1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), -1, "up"))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), -1, "ceiling"))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), -2, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), -2, "up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), -2, "ceiling"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 40, "down"))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_round(p("0.5"), 40, "up"))"####,
            r####"0.5"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 0, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 0, "half_up"))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 0, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 0, "up"))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 0, "floor"))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 0, "ceiling"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 1, "half_even"))"####,
            r####"-0.5"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 1, "half_up"))"####,
            r####"-0.5"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 1, "down"))"####,
            r####"-0.5"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 1, "up"))"####,
            r####"-0.5"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 1, "floor"))"####,
            r####"-0.5"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 1, "ceiling"))"####,
            r####"-0.5"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 2, "down"))"####,
            r####"-0.5"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), -1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), -1, "up"))"####,
            r####"-10"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), -2, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), -2, "up"))"####,
            r####"-100"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 40, "floor"))"####,
            r####"-0.5"####,
        ),
        (
            r####"show(decimal_round(p("-0.5"), 40, "ceiling"))"####,
            r####"-0.5"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 0, "half_even"))"####,
            r####"4"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 0, "half_up"))"####,
            r####"4"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 0, "down"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 0, "up"))"####,
            r####"4"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 0, "floor"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 0, "ceiling"))"####,
            r####"4"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 1, "half_even"))"####,
            r####"3.5"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 1, "half_up"))"####,
            r####"3.5"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 1, "down"))"####,
            r####"3.5"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 1, "up"))"####,
            r####"3.5"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 1, "floor"))"####,
            r####"3.5"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 1, "ceiling"))"####,
            r####"3.5"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 2, "ceiling"))"####,
            r####"3.5"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 40, "half_even"))"####,
            r####"3.5"####,
        ),
        (
            r####"show(decimal_round(p("3.5"), 40, "half_up"))"####,
            r####"3.5"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 0, "half_even"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 0, "half_up"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 0, "down"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 0, "up"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 0, "floor"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 0, "ceiling"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 1, "half_even"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 1, "half_up"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 1, "down"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 1, "up"))"####,
            r####"2.6"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 1, "floor"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 1, "ceiling"))"####,
            r####"2.6"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 2, "half_up"))"####,
            r####"2.51"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), -1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), -2, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("2.51"), 40, "floor"))"####,
            r####"2.51"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 0, "half_even"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 0, "half_up"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 0, "down"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 0, "up"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 0, "floor"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 0, "ceiling"))"####,
            r####"3"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 1, "half_even"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 1, "half_up"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 1, "down"))"####,
            r####"2.4"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 1, "up"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 1, "floor"))"####,
            r####"2.4"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 1, "ceiling"))"####,
            r####"2.5"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 2, "down"))"####,
            r####"2.49"####,
        ),
        (
            r####"show(decimal_round(p("2.49"), 40, "floor"))"####,
            r####"2.49"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 0, "half_even"))"####,
            r####"-3"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 0, "half_up"))"####,
            r####"-3"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 0, "down"))"####,
            r####"-2"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 0, "up"))"####,
            r####"-3"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 0, "floor"))"####,
            r####"-3"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 0, "ceiling"))"####,
            r####"-2"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 1, "half_even"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 1, "half_up"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 1, "down"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 1, "up"))"####,
            r####"-2.6"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 1, "floor"))"####,
            r####"-2.6"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 1, "ceiling"))"####,
            r####"-2.5"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 2, "half_even"))"####,
            r####"-2.51"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), -1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), -2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-2.51"), 40, "half_up"))"####,
            r####"-2.51"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 0, "half_even"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 0, "half_up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 0, "down"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 0, "up"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 0, "floor"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 0, "ceiling"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 1, "half_even"))"####,
            r####"1.2"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 1, "half_up"))"####,
            r####"1.3"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 1, "down"))"####,
            r####"1.2"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 1, "up"))"####,
            r####"1.3"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 1, "floor"))"####,
            r####"1.2"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 1, "ceiling"))"####,
            r####"1.3"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 2, "half_even"))"####,
            r####"1.25"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 2, "half_up"))"####,
            r####"1.25"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), -1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), -1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), -2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), -2, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.25"), 40, "ceiling"))"####,
            r####"1.25"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 0, "half_even"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 0, "half_up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 0, "down"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 0, "up"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 0, "floor"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 0, "ceiling"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 1, "half_even"))"####,
            r####"1.4"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 1, "half_up"))"####,
            r####"1.4"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 1, "down"))"####,
            r####"1.3"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 1, "up"))"####,
            r####"1.4"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 1, "floor"))"####,
            r####"1.3"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 1, "ceiling"))"####,
            r####"1.4"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 2, "half_even"))"####,
            r####"1.35"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 2, "half_up"))"####,
            r####"1.35"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 2, "down"))"####,
            r####"1.35"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 2, "up"))"####,
            r####"1.35"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), -1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), -2, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 40, "down"))"####,
            r####"1.35"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 40, "up"))"####,
            r####"1.35"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 40, "floor"))"####,
            r####"1.35"####,
        ),
        (
            r####"show(decimal_round(p("1.35"), 40, "ceiling"))"####,
            r####"1.35"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 0, "half_even"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 0, "half_up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 0, "down"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 0, "up"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 0, "floor"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 0, "ceiling"))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 1, "half_even"))"####,
            r####"1.3"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 1, "half_up"))"####,
            r####"1.3"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 1, "down"))"####,
            r####"1.2"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 1, "up"))"####,
            r####"1.3"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 1, "floor"))"####,
            r####"1.2"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 1, "ceiling"))"####,
            r####"1.3"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 2, "half_even"))"####,
            r####"1.25"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 2, "half_up"))"####,
            r####"1.25"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 2, "up"))"####,
            r####"1.26"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), -1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), -1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), -1, "up"))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), -2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), -2, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), -2, "up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("1.2500001"), 40, "ceiling"))"####,
            r####"1.2500001"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 0, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 0, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 0, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 0, "up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 0, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 0, "ceiling"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 1, "half_up"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 1, "up"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 1, "ceiling"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 2, "ceiling"))"####,
            r####"0.05"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), -1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), -1, "up"))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), -1, "ceiling"))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), -2, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), -2, "up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), -2, "ceiling"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 40, "half_even"))"####,
            r####"0.05"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 40, "half_up"))"####,
            r####"0.05"####,
        ),
        (
            r####"show(decimal_round(p("0.05"), 40, "up"))"####,
            r####"0.05"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 0, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 0, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 0, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 0, "up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 0, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 0, "ceiling"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 1, "up"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 1, "ceiling"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 2, "half_up"))"####,
            r####"0.04"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 2, "down"))"####,
            r####"0.04"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), -1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), -1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), -1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), -2, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), -2, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), -2, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.04"), 40, "floor"))"####,
            r####"0.04"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 0, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 0, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 0, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 0, "up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 0, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 0, "ceiling"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 1, "half_even"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 1, "half_up"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 1, "up"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 1, "ceiling"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 2, "down"))"####,
            r####"0.06"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 2, "up"))"####,
            r####"0.06"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 2, "ceiling"))"####,
            r####"0.06"####,
        ),
        (
            r####"show(decimal_round(p("0.06"), 40, "floor"))"####,
            r####"0.06"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 0, "half_even"))"####,
            r####"123"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 0, "half_up"))"####,
            r####"123"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 0, "down"))"####,
            r####"123"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 0, "up"))"####,
            r####"124"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 0, "floor"))"####,
            r####"123"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 0, "ceiling"))"####,
            r####"124"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 1, "half_even"))"####,
            r####"123.5"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 1, "half_up"))"####,
            r####"123.5"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 1, "down"))"####,
            r####"123.4"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 1, "up"))"####,
            r####"123.5"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 1, "floor"))"####,
            r####"123.4"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 1, "ceiling"))"####,
            r####"123.5"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 2, "down"))"####,
            r####"123.45"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 2, "up"))"####,
            r####"123.46"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 2, "ceiling"))"####,
            r####"123.46"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), -1, "down"))"####,
            r####"120"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), -1, "up"))"####,
            r####"130"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), -1, "ceiling"))"####,
            r####"130"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), -2, "down"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), -2, "up"))"####,
            r####"200"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), -2, "ceiling"))"####,
            r####"200"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 40, "half_even"))"####,
            r####"123.456"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 40, "floor"))"####,
            r####"123.456"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 0, "half_even"))"####,
            r####"-123"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 0, "half_up"))"####,
            r####"-123"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 0, "down"))"####,
            r####"-123"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 0, "up"))"####,
            r####"-124"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 0, "floor"))"####,
            r####"-124"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 0, "ceiling"))"####,
            r####"-123"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 1, "half_even"))"####,
            r####"-123.5"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 1, "half_up"))"####,
            r####"-123.5"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 1, "down"))"####,
            r####"-123.4"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 1, "up"))"####,
            r####"-123.5"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 1, "floor"))"####,
            r####"-123.5"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 1, "ceiling"))"####,
            r####"-123.4"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), -1, "up"))"####,
            r####"-130"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), -1, "floor"))"####,
            r####"-130"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), -2, "up"))"####,
            r####"-200"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), -2, "floor"))"####,
            r####"-200"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 40, "half_up"))"####,
            r####"-123.456"####,
        ),
        (
            r####"show(decimal_round(p("-123.456"), 40, "down"))"####,
            r####"-123.456"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 0, "half_even"))"####,
            r####"1000"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 0, "half_up"))"####,
            r####"1000"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 0, "down"))"####,
            r####"999"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 0, "up"))"####,
            r####"1000"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 0, "floor"))"####,
            r####"999"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 0, "ceiling"))"####,
            r####"1000"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 1, "half_even"))"####,
            r####"999.5"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 1, "half_up"))"####,
            r####"999.5"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 1, "down"))"####,
            r####"999.5"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 1, "up"))"####,
            r####"999.5"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 1, "floor"))"####,
            r####"999.5"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 1, "ceiling"))"####,
            r####"999.5"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 2, "half_even"))"####,
            r####"999.5"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 2, "half_up"))"####,
            r####"999.5"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), -1, "half_even"))"####,
            r####"1000"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), -2, "half_even"))"####,
            r####"1000"####,
        ),
        (
            r####"show(decimal_round(p("999.5"), 40, "floor"))"####,
            r####"999.5"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 0, "half_even"))"####,
            r####"-1000"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 0, "half_up"))"####,
            r####"-1000"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 0, "down"))"####,
            r####"-999"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 0, "up"))"####,
            r####"-1000"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 0, "floor"))"####,
            r####"-1000"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 0, "ceiling"))"####,
            r####"-999"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 1, "half_even"))"####,
            r####"-999.5"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 1, "half_up"))"####,
            r####"-999.5"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 1, "down"))"####,
            r####"-999.5"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 1, "up"))"####,
            r####"-999.5"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 1, "floor"))"####,
            r####"-999.5"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 1, "ceiling"))"####,
            r####"-999.5"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 2, "floor"))"####,
            r####"-999.5"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), -1, "floor"))"####,
            r####"-1000"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), -2, "floor"))"####,
            r####"-1000"####,
        ),
        (
            r####"show(decimal_round(p("-999.5"), 40, "down"))"####,
            r####"-999.5"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 0, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 0, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 0, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 0, "up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 0, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 0, "ceiling"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 1, "up"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 1, "ceiling"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 2, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 2, "up"))"####,
            r####"0.01"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), -1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), -1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), -1, "up"))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), -2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), -2, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), -2, "up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 40, "up"))"####,
            r####"0.001"####,
        ),
        (
            r####"show(decimal_round(p("0.001"), 40, "ceiling"))"####,
            r####"0.001"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 0, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 0, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 0, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 0, "up"))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 0, "floor"))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 0, "ceiling"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 1, "up"))"####,
            r####"-0.1"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 1, "floor"))"####,
            r####"-0.1"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 1, "ceiling"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 2, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), -1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), -1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), -2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), -2, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 40, "up"))"####,
            r####"-0.001"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 40, "floor"))"####,
            r####"-0.001"####,
        ),
        (
            r####"show(decimal_round(p("-0.001"), 40, "ceiling"))"####,
            r####"-0.001"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "ceiling"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 1, "up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 1, "ceiling"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), -1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), -1, "ceiling"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), -2, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), -2, "ceiling"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 40, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 40, "up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("0"), 40, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("100"), 0, "half_even"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 0, "half_up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 0, "down"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 0, "up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 0, "floor"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 0, "ceiling"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 1, "half_even"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 1, "half_up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 1, "down"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 1, "up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 1, "floor"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 1, "ceiling"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 2, "half_even"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 2, "half_up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 2, "ceiling"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), -1, "half_even"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), -1, "half_up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), -1, "ceiling"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), -2, "half_even"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), -2, "half_up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), -2, "ceiling"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 40, "half_even"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 40, "half_up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("100"), 40, "up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("15"), 0, "half_even"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 0, "half_up"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 0, "down"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 0, "up"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 0, "floor"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 0, "ceiling"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 1, "half_even"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 1, "half_up"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 1, "down"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 1, "up"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 1, "floor"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 1, "ceiling"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 2, "down"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 2, "up"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), -1, "half_even"))"####,
            r####"20"####,
        ),
        (
            r####"show(decimal_round(p("15"), -1, "half_up"))"####,
            r####"20"####,
        ),
        (
            r####"show(decimal_round(p("15"), -1, "down"))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_round(p("15"), -1, "up"))"####,
            r####"20"####,
        ),
        (
            r####"show(decimal_round(p("15"), -2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("15"), -2, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("15"), -2, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("15"), -2, "up"))"####,
            r####"100"####,
        ),
        (
            r####"show(decimal_round(p("15"), 40, "up"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("15"), 40, "ceiling"))"####,
            r####"15"####,
        ),
        (
            r####"show(decimal_round(p("25"), 0, "half_even"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 0, "half_up"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 0, "down"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 0, "up"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 0, "floor"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 0, "ceiling"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 1, "half_even"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 1, "half_up"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 1, "down"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 1, "up"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 1, "floor"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 1, "ceiling"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 2, "floor"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 2, "ceiling"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), -1, "half_even"))"####,
            r####"20"####,
        ),
        (
            r####"show(decimal_round(p("25"), -2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("25"), 40, "floor"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("25"), 40, "ceiling"))"####,
            r####"25"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 0, "half_even"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 0, "half_up"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 0, "down"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 0, "up"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 0, "floor"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 0, "ceiling"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 1, "half_even"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 1, "half_up"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 1, "down"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 1, "up"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 1, "floor"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 1, "ceiling"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 2, "up"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 2, "ceiling"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), -1, "down"))"####,
            r####"-10"####,
        ),
        (
            r####"show(decimal_round(p("-15"), -1, "up"))"####,
            r####"-20"####,
        ),
        (
            r####"show(decimal_round(p("-15"), -2, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-15"), -2, "up"))"####,
            r####"-100"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 40, "half_even"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-15"), 40, "half_up"))"####,
            r####"-15"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 0, "half_even"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 0, "half_up"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 0, "down"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 0, "up"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 0, "floor"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 0, "ceiling"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 1, "half_even"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 1, "half_up"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 1, "down"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 1, "up"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 1, "floor"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 1, "ceiling"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 2, "down"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 2, "up"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 2, "floor"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), 2, "ceiling"))"####,
            r####"-25"####,
        ),
        (
            r####"show(decimal_round(p("-25"), -1, "half_even"))"####,
            r####"-20"####,
        ),
        (
            r####"show(decimal_round(p("-25"), -1, "half_up"))"####,
            r####"-30"####,
        ),
        (
            r####"show(decimal_round(p("-25"), -2, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("-25"), -2, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 0, "half_even"))"####,
            r####"1234"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 0, "half_up"))"####,
            r####"1235"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 0, "down"))"####,
            r####"1234"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 0, "up"))"####,
            r####"1235"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 0, "floor"))"####,
            r####"1234"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 0, "ceiling"))"####,
            r####"1235"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 1, "half_even"))"####,
            r####"1234.5"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 1, "half_up"))"####,
            r####"1234.5"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 1, "down"))"####,
            r####"1234.5"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 1, "up"))"####,
            r####"1234.5"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 1, "floor"))"####,
            r####"1234.5"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 1, "ceiling"))"####,
            r####"1234.5"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 2, "half_even"))"####,
            r####"1234.5"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 2, "half_up"))"####,
            r####"1234.5"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), -1, "half_even"))"####,
            r####"1230"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), -1, "half_up"))"####,
            r####"1230"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), -2, "half_even"))"####,
            r####"1200"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), -2, "half_up"))"####,
            r####"1200"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 40, "floor"))"####,
            r####"1234.5"####,
        ),
        (
            r####"show(decimal_round(p("1234.5"), 40, "ceiling"))"####,
            r####"1234.5"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 0, "half_even"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 0, "half_up"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 0, "down"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 0, "up"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 0, "floor"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 0, "ceiling"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 1, "half_even"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 1, "half_up"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 1, "down"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 1, "up"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 1, "floor"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 1, "ceiling"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 2, "down"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 2, "up"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 2, "floor"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 2, "ceiling"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), -1, "down"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), -1, "up"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), -2, "down"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), -2, "up"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 40, "half_even"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("1e30"), 40, "half_up"))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 0, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 0, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 0, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 0, "up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 0, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 0, "ceiling"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 1, "up"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 1, "ceiling"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 2, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), -1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), -2, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 40, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e-6176"), 40, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 0, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 0, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 0, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 0, "up"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 0, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 0, "ceiling"))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 1, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 1, "half_up"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 1, "down"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 1, "up"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 1, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 1, "ceiling"))"####,
            r####"0.1"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 40, "up"))"####,
            r####"0.0000000000000000000000000000000000000001"####,
        ),
        (
            r####"show(decimal_round(q(1, -6177), 40, "floor"))"####,
            r####"0"####,
        ),
    ]);
}

#[test]
fn round_limits_places_and_unknown_modes() {
    // Expected values: Python's decimal as above; an unknown mode is E_DECIMAL_MODE, checked before anything else (the six modes are the module's contract).
    check(&[
        (
            r####"show(decimal_round(p("9.99999999999999999999999999999999e6144"), -6114, "up"))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_round(p("9.999999999999999999999999999999999e6144"), -6144, "half_up"))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_round(p("9.999999999999999999999999999999999e6144"), -6144, "down"))"####,
            r####"9e+6144"####,
        ),
        (
            r####"show(decimal_round(p("5e6143"), -6144, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("5e6143"), -6144, "half_up"))"####,
            r####"1e+6144"####,
        ),
        (
            r####"show(decimal_round(p("4e6143"), -6144, "ceiling"))"####,
            r####"1e+6144"####,
        ),
        (
            r####"show(decimal_round(p("-4e6143"), -6144, "floor"))"####,
            r####"-1e+6144"####,
        ),
        (
            r####"show(decimal_round(p("-4e6143"), -6144, "up"))"####,
            r####"-1e+6144"####,
        ),
        (
            r####"show(decimal_round(p("1e5"), -1000000000000000000000000000000, "floor"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("1e5"), -1000000000000000000000000000000, "ceiling"))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_round(p("-1e5"), 1000000000000000000000000000000, "ceiling"))"####,
            r####"-100000"####,
        ),
        (
            r####"show(decimal_round(p("1.5"), 1000000000000000000000000000000, "up"))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_round(p("1234567890123456789012345678901234"), -3, "half_even"))"####,
            r####"1234567890123456789012345678901000"####,
        ),
        (
            r####"show(decimal_round(p("1234567890123456789012345678901234"), -3, "up"))"####,
            r####"1234567890123456789012345678902000"####,
        ),
        (
            r####"show(decimal_round(p("1e6144"), 0, "half_even"))"####,
            r####"1e+6144"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 6176, "down"))"####,
            r####"123.456"####,
        ),
        (
            r####"show(decimal_round(p("123.456"), 7000, "down"))"####,
            r####"123.456"####,
        ),
        (
            r####"show(decimal_round(p("1e-6176"), 6176, "up"))"####,
            r####"1e-6176"####,
        ),
        (
            r####"show(decimal_round(p("1e-6176"), 6175, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(q(5, -6177), 6176, "half_even"))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, ""))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, ""))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "half-even"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "half-even"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "HALF_EVEN"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "HALF_EVEN"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "round"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "round"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "half_down"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "half_down"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "05up"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "05up"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "banker"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "banker"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("2.5"), 0, "nearest"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
        (
            r####"show(decimal_round(p("0"), 0, "nearest"))"####,
            r####"E_DECIMAL_MODE"####,
        ),
    ]);
}

#[test]
fn pow_int_is_the_exact_power_rounded_once() {
    // Expected values: Python's decimal; the exact power is formed with Python's own integers (c**n at the exponent e*n) and rounded once with decimal's context, a negative exponent by one division of 1 by it (plan call 4). 0^0 and 0 to a negative power are R_DIV_ZERO. A result of too many digits for Int to hold is computed by the module from bounds and is still the correctly rounded one.
    check(&[
        (
            r####"show(decimal_pow_int(p("1.05"), 10))"####,
            r####"1.62889462677744140625"####,
        ),
        (
            r####"show(decimal_pow_int(p("1.05"), 30))"####,
            r####"4.321942375150662009157288198886473"####,
        ),
        (
            r####"show(decimal_pow_int(p("1.05"), -10))"####,
            r####"0.6139132535407593743585468986044903"####,
        ),
        (
            r####"show(decimal_pow_int(p("2"), 10))"####,
            r####"1024"####,
        ),
        (
            r####"show(decimal_pow_int(p("2"), -3))"####,
            r####"0.125"####,
        ),
        (r####"show(decimal_pow_int(p("2"), 0))"####, r####"1"####),
        (
            r####"show(decimal_pow_int(p("0"), 0))"####,
            r####"R_DIV_ZERO"####,
        ),
        (r####"show(decimal_pow_int(p("0"), 5))"####, r####"0"####),
        (
            r####"show(decimal_pow_int(p("0"), -1))"####,
            r####"R_DIV_ZERO"####,
        ),
        (r####"show(decimal_pow_int(p("-2"), 3))"####, r####"-8"####),
        (r####"show(decimal_pow_int(p("-2"), 4))"####, r####"16"####),
        (
            r####"show(decimal_pow_int(p("-2"), -3))"####,
            r####"-0.125"####,
        ),
        (
            r####"show(decimal_pow_int(p("10"), 100))"####,
            r####"1e+100"####,
        ),
        (
            r####"show(decimal_pow_int(p("10"), -100))"####,
            r####"1e-100"####,
        ),
        (
            r####"show(decimal_pow_int(p("0.1"), 6144))"####,
            r####"1e-6144"####,
        ),
        (
            r####"show(decimal_pow_int(p("0.1"), 6176))"####,
            r####"1e-6176"####,
        ),
        (
            r####"show(decimal_pow_int(p("0.1"), 6177))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_pow_int(p("10"), 6144))"####,
            r####"1e+6144"####,
        ),
        (
            r####"show(decimal_pow_int(p("10"), 6145))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_pow_int(p("10"), 1000000000))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_pow_int(p("0.1"), 1000000000))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_pow_int(p("1"), 1000000000))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_pow_int(p("-1"), 1000000001))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_pow_int(p("5"), 50))"####,
            r####"88817841970012523233890533447265620"####,
        ),
        (
            r####"show(decimal_pow_int(p("5"), -50))"####,
            r####"1.125899906842624e-35"####,
        ),
        (
            r####"show(decimal_pow_int(p("3"), 100))"####,
            r####"515377520732011331036461129765621300000000000000"####,
        ),
        (
            r####"show(decimal_pow_int(p("3"), -100))"####,
            r####"1.94032521748263283758850602880465e-48"####,
        ),
        (
            r####"show(decimal_pow_int(p("1.0001"), 5000))"####,
            r####"1.648680055931175769628200045451049"####,
        ),
        (
            r####"show(decimal_pow_int(p("1.0001"), -5000))"####,
            r####"0.6065458221578347578405131291196676"####,
        ),
        (
            r####"show(decimal_pow_int(p("0.99"), 1000))"####,
            r####"0.00004317124741065825098863282863525974"####,
        ),
        (
            r####"show(decimal_pow_int(p("7"), 7000))"####,
            r####"4.856015896898185296022621995585753e+5915"####,
        ),
        (
            r####"show(decimal_pow_int(p("7"), -7000))"####,
            r####"2.059301331033032891947171636801481e-5916"####,
        ),
        (
            r####"show(decimal_pow_int(p("7"), 8000))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_pow_int(p("1.5"), 20000))"####,
            r####"6.686226948453785587010966088493568e+3521"####,
        ),
        (
            r####"show(decimal_pow_int(p("1.5"), -20000))"####,
            r####"1.495611811727769207644098615246296e-3522"####,
        ),
        (
            r####"show(decimal_pow_int(p("0.5"), 25000))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_pow_int(p("0.5"), 21000))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_pow_int(p("2"), 20000))"####,
            r####"3.980276840337966592354307206191202e+6020"####,
        ),
        (
            r####"show(decimal_pow_int(p("2"), -20000))"####,
            r####"2.51238805769874458518013504213361e-6021"####,
        ),
        (
            r####"show(decimal_pow_int(p("2"), 21000))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_pow_int(p("1.000136986301369863013698630136986"), 10950))"####,
            r####"4.481228688524515247752280085812697"####,
        ),
        (
            r####"show(decimal_pow_int(p("1.000136986301369863013698630136986"), -10950))"####,
            r####"0.223153083564065767912380369588103"####,
        ),
        (
            r####"show(decimal_pow_int(p("1234567890123456789012345678901234"), 3))"####,
            r####"1.881676372353657772546716040595284e+99"####,
        ),
        (
            r####"show(decimal_pow_int(p("1234567890123456789012345678901234"), -3))"####,
            r####"5.314410143489072597152206260044985e-100"####,
        ),
        (
            r####"show(decimal_pow_int(p("9.5"), 6000))"####,
            r####"2.195996952506709216195918129045403e+5866"####,
        ),
        (
            r####"show(decimal_pow_int(p("9"), 6400))"####,
            r####"1.41925493062266074813783585491933e+6107"####,
        ),
        (
            r####"show(decimal_pow_int(p("99999"), 1230))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_pow_int(p("1e-5"), 1230))"####,
            r####"1e-6150"####,
        ),
        (
            r####"show(decimal_pow_int(p("1e-5"), 1231))"####,
            r####"1e-6155"####,
        ),
        (
            r####"show(decimal_pow_int(p("1e-5"), -1229))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_pow_int(p("1e-5"), -1230))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
    ]);
}

#[test]
fn compare_orders_values_whatever_the_exponents() {
    // Expected values: Python's decimal comparison.
    check(&[
        (
            r####"int_to_text(decimal_compare(p("1"), p("2")))"####,
            r####"-1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("2"), p("1")))"####,
            r####"1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("1.0"), p("1.00")))"####,
            r####"0"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("-1"), p("1")))"####,
            r####"-1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("0"), p("-0")))"####,
            r####"0"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("0"), p("0.001")))"####,
            r####"-1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("-0.001"), p("0")))"####,
            r####"-1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("1e30"), p("1e29")))"####,
            r####"1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("1e-30"), p("1e-31")))"####,
            r####"1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("-1e30"), p("-1e29")))"####,
            r####"-1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("1e6144"), p("9.99e6143")))"####,
            r####"1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("1e-6176"), p("0")))"####,
            r####"1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("123.456"), p("123.4561")))"####,
            r####"-1"####,
        ),
        (
            r####"int_to_text(decimal_compare(q(1000, -3), q(1, 0)))"####,
            r####"0"####,
        ),
        (
            r####"int_to_text(decimal_compare(q(10, 0), q(1, 1)))"####,
            r####"0"####,
        ),
        (
            r####"int_to_text(decimal_compare(q(0, 5), q(0, -5)))"####,
            r####"0"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("1e100"), p("1e-100")))"####,
            r####"1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("-1e100"), p("-1e-100")))"####,
            r####"-1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("5"), q(50000000000000000000000000000000000000000000000000001, -52)))"####,
            r####"-1"####,
        ),
        (
            r####"int_to_text(decimal_compare(q(100000000000000000000000000000000000000000000000000, 0), q(1, 50)))"####,
            r####"0"####,
        ),
        (
            r####"int_to_text(decimal_compare(q(100000000000000000000000000000000000000000000000001, 0), q(1, 50)))"####,
            r####"1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("99"), p("100")))"####,
            r####"-1"####,
        ),
        (
            r####"int_to_text(decimal_compare(p("-99"), p("-100")))"####,
            r####"1"####,
        ),
    ]);
}

#[test]
fn neg_and_abs_normalize_and_never_fail() {
    // Expected values: Python's decimal (negation and absolute value, normalized). neg and abs do not round.
    check(&[
        (r####"raw_plain(decimal_neg(p("5")))"####, r####"-5,0"####),
        (r####"raw_plain(decimal_abs(p("5")))"####, r####"5,0"####),
        (r####"raw_plain(decimal_neg(p("-5")))"####, r####"5,0"####),
        (r####"raw_plain(decimal_abs(p("-5")))"####, r####"5,0"####),
        (r####"raw_plain(decimal_neg(p("0")))"####, r####"0,0"####),
        (r####"raw_plain(decimal_abs(p("0")))"####, r####"0,0"####),
        (
            r####"raw_plain(decimal_neg(p("1.50")))"####,
            r####"-15,-1"####,
        ),
        (
            r####"raw_plain(decimal_abs(p("1.50")))"####,
            r####"15,-1"####,
        ),
        (
            r####"raw_plain(decimal_neg(p("-1e30")))"####,
            r####"1,30"####,
        ),
        (
            r####"raw_plain(decimal_abs(p("-1e30")))"####,
            r####"1,30"####,
        ),
        (
            r####"raw_plain(decimal_neg(p("1e-30")))"####,
            r####"-1,-30"####,
        ),
        (
            r####"raw_plain(decimal_abs(p("1e-30")))"####,
            r####"1,-30"####,
        ),
        (
            r####"raw_plain(decimal_neg(q(1000, -3)))"####,
            r####"-1,0"####,
        ),
        (
            r####"raw_plain(decimal_abs(q(1000, -3)))"####,
            r####"1,0"####,
        ),
        (r####"raw_plain(decimal_neg(q(0, 7)))"####, r####"0,0"####),
        (r####"raw_plain(decimal_abs(q(0, 7)))"####, r####"0,0"####),
        (
            r####"raw_plain(decimal_neg(q(-12300, 2)))"####,
            r####"123,4"####,
        ),
        (
            r####"raw_plain(decimal_abs(q(-12300, 2)))"####,
            r####"123,4"####,
        ),
        (
            r####"raw_plain(decimal_neg(q(10000000000000000000000000000000000000000, 0)))"####,
            r####"-1,40"####,
        ),
        (
            r####"raw_plain(decimal_abs(q(10000000000000000000000000000000000000000, 0)))"####,
            r####"1,40"####,
        ),
        (
            r####"raw_plain(decimal_neg(p("-0.5")))"####,
            r####"5,-1"####,
        ),
        (
            r####"raw_plain(decimal_abs(p("-0.5")))"####,
            r####"5,-1"####,
        ),
    ]);
}

#[test]
fn is_integer_and_to_int() {
    // Expected values: Python's decimal (to_integral_value with ROUND_DOWN and equality with it).
    check(&[
        (
            r####"bool_text(decimal_is_integer(p("5")))"####,
            r####"true"####,
        ),
        (r####"int_to_text(decimal_to_int(p("5")))"####, r####"5"####),
        (
            r####"bool_text(decimal_is_integer(p("5.0")))"####,
            r####"true"####,
        ),
        (
            r####"int_to_text(decimal_to_int(p("5.0")))"####,
            r####"5"####,
        ),
        (
            r####"bool_text(decimal_is_integer(p("5.5")))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(p("5.5")))"####,
            r####"5"####,
        ),
        (
            r####"bool_text(decimal_is_integer(p("-5.5")))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(p("-5.5")))"####,
            r####"-5"####,
        ),
        (
            r####"bool_text(decimal_is_integer(p("0")))"####,
            r####"true"####,
        ),
        (r####"int_to_text(decimal_to_int(p("0")))"####, r####"0"####),
        (
            r####"bool_text(decimal_is_integer(p("0.001")))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(p("0.001")))"####,
            r####"0"####,
        ),
        (
            r####"bool_text(decimal_is_integer(p("1e30")))"####,
            r####"true"####,
        ),
        (
            r####"int_to_text(decimal_to_int(p("1e30")))"####,
            r####"1000000000000000000000000000000"####,
        ),
        (
            r####"bool_text(decimal_is_integer(p("1e-30")))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(p("1e-30")))"####,
            r####"0"####,
        ),
        (
            r####"bool_text(decimal_is_integer(q(1000, -3)))"####,
            r####"true"####,
        ),
        (
            r####"int_to_text(decimal_to_int(q(1000, -3)))"####,
            r####"1"####,
        ),
        (
            r####"bool_text(decimal_is_integer(q(1050, -2)))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(q(1050, -2)))"####,
            r####"10"####,
        ),
        (
            r####"bool_text(decimal_is_integer(q(12345, -4)))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(q(12345, -4)))"####,
            r####"1"####,
        ),
        (
            r####"bool_text(decimal_is_integer(q(-7, -1)))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(q(-7, -1)))"####,
            r####"0"####,
        ),
        (
            r####"bool_text(decimal_is_integer(q(10000000000000000000000000000000000000000, -40)))"####,
            r####"true"####,
        ),
        (
            r####"int_to_text(decimal_to_int(q(10000000000000000000000000000000000000000, -40)))"####,
            r####"1"####,
        ),
        (
            r####"bool_text(decimal_is_integer(q(10000000000000000000000000000000000000001, -40)))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(q(10000000000000000000000000000000000000001, -40)))"####,
            r####"1"####,
        ),
        (
            r####"bool_text(decimal_is_integer(q(1, -6000)))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(q(1, -6000)))"####,
            r####"0"####,
        ),
        (
            r####"bool_text(decimal_is_integer(p("123456789012345678901234567890.9999")))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(p("123456789012345678901234567890.9999")))"####,
            r####"123456789012345678901234567890"####,
        ),
        (
            r####"bool_text(decimal_is_integer(p("-0.9999")))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(p("-0.9999")))"####,
            r####"0"####,
        ),
        (
            r####"bool_text(decimal_is_integer(p("999.999")))"####,
            r####"false"####,
        ),
        (
            r####"int_to_text(decimal_to_int(p("999.999")))"####,
            r####"999"####,
        ),
    ]);
}

#[test]
fn from_int_rounds_above_34_digits() {
    // Expected values: Python's decimal, create_decimal of the integer (rounds to 34 digits half to even).
    check(&[
        (r####"show(decimal_from_int(0))"####, r####"0"####),
        (r####"show(decimal_from_int(5))"####, r####"5"####),
        (r####"show(decimal_from_int(-5))"####, r####"-5"####),
        (
            r####"show(decimal_from_int(1000000000000000000000000000000000))"####,
            r####"1000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_from_int(9999999999999999999999999999999999))"####,
            r####"9999999999999999999999999999999999"####,
        ),
        (
            r####"show(decimal_from_int(10000000000000000000000000000000000))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_from_int(10000000000000000000000000000000005))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_from_int(12345678901234567890123456789012345))"####,
            r####"12345678901234567890123456789012340"####,
        ),
        (
            r####"show(decimal_from_int(50000000000000000000000000000000005))"####,
            r####"50000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_from_int(123456789012345678901234567890123450000))"####,
            r####"123456789012345678901234567890123400000"####,
        ),
        (
            r####"show(decimal_from_int(10000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000))"####,
            r####"1e+100"####,
        ),
        (
            r####"show(decimal_from_int(-10000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001))"####,
            r####"-1e+100"####,
        ),
        (
            r####"show(decimal_from_int(1000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000))"####,
            r####"1e+3000"####,
        ),
        (
            r####"show(decimal_from_int(1000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001))"####,
            r####"1e+3000"####,
        ),
        (
            r####"show(decimal_from_int(350000000000000000000000000000000005))"####,
            r####"350000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_from_int(355000000000000000000000000000000000))"####,
            r####"355000000000000000000000000000000000"####,
        ),
    ]);
}

#[test]
fn float_conversions() {
    // Expected values: Python's float() (correct rounding of the text) and repr (the shortest text that reads back); from_float inputs have a unique shortest text.
    check(&[
        (
            r####"float_text(decimal_to_float(p("0.1")))"####,
            r####"0.1"####,
        ),
        (
            r####"float_text(decimal_to_float(p("0.5")))"####,
            r####"0.5"####,
        ),
        (
            r####"float_text(decimal_to_float(p("1")))"####,
            r####"1"####,
        ),
        (
            r####"float_text(decimal_to_float(p("-2.5")))"####,
            r####"-2.5"####,
        ),
        (
            r####"float_text(decimal_to_float(p("1e22")))"####,
            r####"10000000000000000000000"####,
        ),
        (
            r####"float_text(decimal_to_float(p("1e23")))"####,
            r####"100000000000000000000000"####,
        ),
        (
            r####"float_text(decimal_to_float(p("123456789.123456789")))"####,
            r####"123456789.12345679"####,
        ),
        (
            r####"float_text(decimal_to_float(p("0")))"####,
            r####"0"####,
        ),
        (
            r####"float_text(decimal_to_float(p("5e-324")))"####,
            r####"0.000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000005"####,
        ),
        (
            r####"float_text(decimal_to_float(p("1.7976931348623157e308")))"####,
            r####"179769313486231570000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"####,
        ),
        (
            r####"float_text(decimal_to_float(p("1e-400")))"####,
            r####"0"####,
        ),
        (
            r####"float_text(decimal_to_float(p("-1e-400")))"####,
            r####"-0"####,
        ),
        (
            r####"float_text(decimal_to_float(p("2.2250738585072014e-308")))"####,
            r####"0.000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000022250738585072014"####,
        ),
        (
            r####"float_text(decimal_to_float(p("0.3")))"####,
            r####"0.3"####,
        ),
        (
            r####"float_text(decimal_to_float(p("100")))"####,
            r####"100"####,
        ),
        (
            r####"float_text(decimal_to_float(p("1e308")))"####,
            r####"100000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000"####,
        ),
        (
            r####"float_text(decimal_to_float(p("9007199254740993")))"####,
            r####"9007199254740992"####,
        ),
        (
            r####"float_text(decimal_to_float(p("4.35")))"####,
            r####"4.35"####,
        ),
        (
            r####"float_text(decimal_to_float(p("1e309")))"####,
            r####"R_FLOAT_NONFINITE"####,
        ),
        (
            r####"float_text(decimal_to_float(p("-1e309")))"####,
            r####"R_FLOAT_NONFINITE"####,
        ),
        (
            r####"float_text(decimal_to_float(p("1e400")))"####,
            r####"R_FLOAT_NONFINITE"####,
        ),
        (
            r####"float_text(decimal_to_float(p("1.7976931348623159e308")))"####,
            r####"R_FLOAT_NONFINITE"####,
        ),
        (
            r####"float_text(decimal_to_float(p("9e6144")))"####,
            r####"R_FLOAT_NONFINITE"####,
        ),
        (
            r####"float_text(decimal_to_float(p("-9e6144")))"####,
            r####"R_FLOAT_NONFINITE"####,
        ),
        (r####"raw(decimal_from_float(0.1))"####, r####"1,-1"####),
        (
            r####"raw(decimal_from_float(0.30000000000000004))"####,
            r####"30000000000000004,-17"####,
        ),
        (r####"raw(decimal_from_float(1.0e22))"####, r####"1,22"####),
        (
            r####"raw(decimal_from_float(5.0e-324))"####,
            r####"5,-324"####,
        ),
        (
            r####"raw(decimal_from_float(1.7976931348623157e308))"####,
            r####"17976931348623157,292"####,
        ),
        (
            r####"raw(decimal_from_float(123456789.125))"####,
            r####"123456789125,-3"####,
        ),
        (r####"raw(decimal_from_float(-0.0))"####, r####"0,0"####),
        (r####"raw(decimal_from_float(0.0))"####, r####"0,0"####),
        (r####"raw(decimal_from_float(2.5))"####, r####"25,-1"####),
        (
            r####"raw(decimal_from_float(0.3333333333333333))"####,
            r####"3333333333333333,-16"####,
        ),
        (r####"raw(decimal_from_float(100.0))"####, r####"1,2"####),
        (r####"raw(decimal_from_float(4.35))"####, r####"435,-2"####),
        (r####"raw(decimal_from_float(1.0e-7))"####, r####"1,-7"####),
        (
            r####"raw(decimal_from_float(1.2345678901234568e20))"####,
            r####"12345678901234568,4"####,
        ),
        (
            r####"raw(decimal_from_float(-1.5e-10))"####,
            r####"-15,-11"####,
        ),
    ]);
}

#[test]
fn results_are_normalized() {
    // Expected values: Python's decimal, normalized (trailing zeros stripped, zero is 0,0): coefficient and exponent are compared, so == on two Decimals is equality of value.
    check(&[
        (
            r####"raw(decimal_add(p("1.50"), p("2.50")))"####,
            r####"4,0"####,
        ),
        (
            r####"raw(decimal_sub(p("1.50"), p("2.50")))"####,
            r####"-1,0"####,
        ),
        (
            r####"raw(decimal_mul(p("1.50"), p("2.50")))"####,
            r####"375,-2"####,
        ),
        (
            r####"raw(decimal_add(p("0.5"), p("0.5")))"####,
            r####"1,0"####,
        ),
        (
            r####"raw(decimal_sub(p("0.5"), p("0.5")))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_mul(p("0.5"), p("0.5")))"####,
            r####"25,-2"####,
        ),
        (
            r####"raw(decimal_add(q(10, 2), q(10, 2)))"####,
            r####"2,3"####,
        ),
        (
            r####"raw(decimal_sub(q(10, 2), q(10, 2)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_mul(q(10, 2), q(10, 2)))"####,
            r####"1,6"####,
        ),
        (
            r####"raw(decimal_add(q(5, -1), q(-5, -1)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_sub(q(5, -1), q(-5, -1)))"####,
            r####"1,0"####,
        ),
        (
            r####"raw(decimal_mul(q(5, -1), q(-5, -1)))"####,
            r####"-25,-2"####,
        ),
        (
            r####"raw(decimal_add(q(1000, -3), q(1000, -3)))"####,
            r####"2,0"####,
        ),
        (
            r####"raw(decimal_sub(q(1000, -3), q(1000, -3)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_mul(q(1000, -3), q(1000, -3)))"####,
            r####"1,0"####,
        ),
        (
            r####"raw(decimal_add(q(0, 9), q(0, -9)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_sub(q(0, 9), q(0, -9)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_mul(q(0, 9), q(0, -9)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_add(p("1e30"), p("1e30")))"####,
            r####"2,30"####,
        ),
        (
            r####"raw(decimal_sub(p("1e30"), p("1e30")))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_mul(p("1e30"), p("1e30")))"####,
            r####"1,60"####,
        ),
        (
            r####"raw(decimal_add(q(100, 0), q(1, 0)))"####,
            r####"101,0"####,
        ),
        (
            r####"raw(decimal_sub(q(100, 0), q(1, 0)))"####,
            r####"99,0"####,
        ),
        (
            r####"raw(decimal_mul(q(100, 0), q(1, 0)))"####,
            r####"1,2"####,
        ),
        (
            r####"raw(decimal_div(p("1"), p("4")))"####,
            r####"25,-2"####,
        ),
        (
            r####"raw(decimal_div(p("100"), p("4")))"####,
            r####"25,0"####,
        ),
        (r####"raw(decimal_div(p("0"), p("7")))"####, r####"0,0"####),
        (
            r####"raw(decimal_div(q(50, 0), q(5, 0)))"####,
            r####"1,1"####,
        ),
        (
            r####"raw(decimal_div(q(1000, -3), q(10, 0)))"####,
            r####"1,-1"####,
        ),
        (
            r####"raw(decimal_div(p("1"), p("3")))"####,
            r####"3333333333333333333333333333333333,-34"####,
        ),
        (
            r####"raw(decimal_div(p("6"), p("-4")))"####,
            r####"-15,-1"####,
        ),
        (
            r####"raw(decimal_div_floor(p("100"), p("30")))"####,
            r####"3,0"####,
        ),
        (
            r####"raw(decimal_rem(p("100"), p("30")))"####,
            r####"1,1"####,
        ),
        (
            r####"raw(decimal_div_floor(p("0"), p("3")))"####,
            r####"0,0"####,
        ),
        (r####"raw(decimal_rem(p("0"), p("3")))"####, r####"0,0"####),
        (
            r####"raw(decimal_div_floor(p("7"), p("7")))"####,
            r####"1,0"####,
        ),
        (r####"raw(decimal_rem(p("7"), p("7")))"####, r####"0,0"####),
        (
            r####"raw(decimal_div_floor(q(50, 1), q(2, 0)))"####,
            r####"25,1"####,
        ),
        (
            r####"raw(decimal_rem(q(50, 1), q(2, 0)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_div_floor(p("-7"), p("2")))"####,
            r####"-4,0"####,
        ),
        (r####"raw(decimal_rem(p("-7"), p("2")))"####, r####"1,0"####),
        (
            r####"raw(decimal_round(p("2.50"), 0, "half_even"))"####,
            r####"2,0"####,
        ),
        (
            r####"raw(decimal_round(p("2.5"), 1, "down"))"####,
            r####"25,-1"####,
        ),
        (
            r####"raw(decimal_round(p("1234.5"), -2, "half_up"))"####,
            r####"12,2"####,
        ),
        (
            r####"raw(decimal_round(p("0.4"), 0, "half_even"))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_round(p("-0.4"), 0, "half_even"))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_round(p("1500"), -3, "half_even"))"####,
            r####"2,3"####,
        ),
        (
            r####"raw(decimal_round(q(1000, -3), 5, "down"))"####,
            r####"1,0"####,
        ),
        (r####"raw(decimal_parse("0"))"####, r####"0,0"####),
        (r####"raw(decimal_parse("-0"))"####, r####"0,0"####),
        (r####"raw(decimal_parse("0.00"))"####, r####"0,0"####),
        (r####"raw(decimal_parse("0e100"))"####, r####"0,0"####),
        (r####"raw(decimal_parse("-0e-100"))"####, r####"0,0"####),
        (r####"raw(decimal_parse("100"))"####, r####"1,2"####),
        (r####"raw(decimal_parse("1.0"))"####, r####"1,0"####),
        (r####"raw(decimal_parse("0.10"))"####, r####"1,-1"####),
        (r####"raw(decimal_parse("1e2"))"####, r####"1,2"####),
        (r####"raw(decimal_parse("-100.00"))"####, r####"-1,2"####),
        (r####"raw(decimal_parse("12300e-2"))"####, r####"123,0"####),
        (
            r####"raw(decimal_parse("100000000000000000000"))"####,
            r####"1,20"####,
        ),
        (
            r####"raw(decimal_parse("0.000000001000"))"####,
            r####"1,-9"####,
        ),
        (r####"raw(decimal_pow_int(p("10"), 3))"####, r####"1,3"####),
        (
            r####"raw(decimal_pow_int(p("0.1"), 3))"####,
            r####"1,-3"####,
        ),
        (r####"raw(decimal_pow_int(p("2"), 3))"####, r####"8,0"####),
        (
            r####"raw(decimal_pow_int(p("-10"), 3))"####,
            r####"-1,3"####,
        ),
        (r####"raw(decimal_pow_int(p("5"), -1))"####, r####"2,-1"####),
        (
            r####"raw(decimal_pow_int(p("4"), -1))"####,
            r####"25,-2"####,
        ),
        (r####"raw(decimal_pow_int(p("1"), 5))"####, r####"1,0"####),
        (r####"raw(decimal_pow_int(p("-1"), 5))"####, r####"-1,0"####),
        (r####"raw(decimal_pow_int(p("-1"), 4))"####, r####"1,0"####),
        (r####"raw_plain(decimal_zero())"####, r####"0,0"####),
        (r####"raw(decimal_from_int(1000))"####, r####"1,3"####),
        (r####"raw(decimal_from_int(0))"####, r####"0,0"####),
        (r####"raw(decimal_from_int(-120))"####, r####"-12,1"####),
    ]);
}

#[test]
fn unnormalized_inputs_are_accepted() {
    // Expected values: Python's decimal on the same coefficient and exponent.
    check(&[
        (
            r####"raw(decimal_add(q(1000, -3), q(2000, -3)))"####,
            r####"3,0"####,
        ),
        (
            r####"raw(decimal_mul(q(1000, -3), q(2000, -3)))"####,
            r####"2,0"####,
        ),
        (
            r####"raw(decimal_sub(q(1000, -3), q(2000, -3)))"####,
            r####"-1,0"####,
        ),
        (
            r####"raw(decimal_add(q(10, 0), q(1, 1)))"####,
            r####"2,1"####,
        ),
        (
            r####"raw(decimal_mul(q(10, 0), q(1, 1)))"####,
            r####"1,2"####,
        ),
        (
            r####"raw(decimal_sub(q(10, 0), q(1, 1)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_add(q(0, 100), q(0, -100)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_mul(q(0, 100), q(0, -100)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_sub(q(0, 100), q(0, -100)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_add(q(5, 6144), q(5, 6144)))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"raw(decimal_mul(q(5, 6144), q(5, 6144)))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"raw(decimal_sub(q(5, 6144), q(5, 6144)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_add(q(1, 6145), q(0, 0)))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"raw(decimal_mul(q(1, 6145), q(0, 0)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_sub(q(1, 6145), q(0, 0)))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"raw(decimal_add(q(10000000000000000000000000000000000000000, -40), q(1, 0)))"####,
            r####"2,0"####,
        ),
        (
            r####"raw(decimal_mul(q(10000000000000000000000000000000000000000, -40), q(1, 0)))"####,
            r####"1,0"####,
        ),
        (
            r####"raw(decimal_sub(q(10000000000000000000000000000000000000000, -40), q(1, 0)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_add(q(123, 5000), q(1, -5000)))"####,
            r####"123,5000"####,
        ),
        (
            r####"raw(decimal_mul(q(123, 5000), q(1, -5000)))"####,
            r####"123,0"####,
        ),
        (
            r####"raw(decimal_sub(q(123, 5000), q(1, -5000)))"####,
            r####"123,5000"####,
        ),
    ]);
}

#[test]
fn range_edges() {
    // Expected values: Python's decimal (Emin -6143, Emax 6144): the largest and the smallest numbers, subnormal results rounded to a multiple of 1e-6176, and overflow.
    check(&[
        (
            r####"raw(decimal_add(p("9.999999999999999999999999999999999e6144"), p("0.0000000000000000000000000000000005e6144")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"raw(decimal_add(p("9.999999999999999999999999999999999e6144"), p("0.0000000000000000000000000000000004e6144")))"####,
            r####"9999999999999999999999999999999999,6111"####,
        ),
        (
            r####"raw(decimal_add(p("1e-6176"), q(1, -6177)))"####,
            r####"1,-6176"####,
        ),
        (
            r####"raw(decimal_add(p("1e-6176"), q(4, -6177)))"####,
            r####"1,-6176"####,
        ),
        (
            r####"raw(decimal_add(p("1e-6176"), q(5, -6177)))"####,
            r####"2,-6176"####,
        ),
        (
            r####"raw(decimal_add(p("0"), q(1, -6177)))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_div(p("1e-6176"), p("10")))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_div(p("1e-6176"), p("3")))"####,
            r####"0,0"####,
        ),
        (
            r####"raw(decimal_div(p("4e-6176"), p("3")))"####,
            r####"1,-6176"####,
        ),
        (
            r####"raw(decimal_div(p("5e-6176"), p("7")))"####,
            r####"1,-6176"####,
        ),
        (
            r####"raw(decimal_div(p("1e-6176"), p("0.5")))"####,
            r####"2,-6176"####,
        ),
        (
            r####"raw(decimal_div(p("1e-6176"), p("-0.5")))"####,
            r####"-2,-6176"####,
        ),
    ]);
}

#[test]
fn the_header_comment_names_every_error_code_and_function() {
    let source = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib/decimal.gu"),
    )
    .unwrap();
    let header: String = source
        .lines()
        .take_while(|line| {
            line.starts_with('#')
                || line.is_empty()
                || line.starts_with("import")
                || line.starts_with("pub import")
        })
        .collect::<Vec<_>>()
        .join("\n");
    for code in [
        "E_DECIMAL_PARSE",
        "E_DECIMAL_MODE",
        "R_DECIMAL_OVERFLOW",
        "R_DIV_ZERO",
        "R_FLOAT_NONFINITE",
        "R_DECIMAL_DOMAIN",
    ] {
        assert!(header.contains(code), "the header does not name {code}");
    }
    for name in [
        "decimal_from_int",
        "decimal_parse",
        "decimal_to_text",
        "decimal_add",
        "decimal_sub",
        "decimal_mul",
        "decimal_div",
        "decimal_div_floor",
        "decimal_rem",
        "decimal_neg",
        "decimal_abs",
        "decimal_compare",
        "decimal_round",
        "decimal_pow_int",
        "decimal_is_integer",
        "decimal_to_int",
        "decimal_to_float",
        "decimal_from_float",
        "decimal_sqrt",
        "decimal_exp",
        "decimal_ln",
        "decimal_log10",
        "decimal_pow",
        "decimal_sin",
        "decimal_cos",
        "decimal_tan",
        "decimal_asin",
        "decimal_acos",
        "decimal_atan",
        "decimal_atan2",
        "decimal_pi",
        "decimal_log",
    ] {
        assert!(header.contains(name), "the header does not describe {name}");
        assert!(
            source.contains(&format!("pub fn {name}(")),
            "{name} is not a public function"
        );
    }
    assert!(source.contains("pub record Decimal:"));
}

#[test]
fn division_identity_holds_for_seeded_random_operands() {
    // a == b x div_floor(a, b) + rem(a, b), and the remainder has the divisor's sign and is smaller than
    // the divisor, for 3,000 operands drawn from Guion's own seeded generator (every value is exact here,
    // so the identity is checked as an equality of decimals).
    let source = format!(
        r####"import "std:random"
{PRELUDE}
fn unwrap(r: Result[Decimal, StdError]) -> Decimal:
    match r:
        Ok(d):
            return d
        Err(e):
            print("UNEXPECTED " + e.code)
            return decimal_zero()

fn main() -> Int:
    var rng = random_new(20261213)
    var bad = 0
    var count = 0
    while count < 3000:
        let ac = random_next_range(rng, -1000000000000, 1000000000000)
        set rng = ac.rng
        let ae = random_next_range(rng, -6, 4)
        set rng = ae.rng
        let bc = random_next_range(rng, -100000, 100000)
        set rng = bc.rng
        let be = random_next_range(rng, -6, 4)
        set rng = be.rng
        if bc.value != 0:
            let a = q(ac.value, ae.value)
            let b = q(bc.value, be.value)
            let f = unwrap(decimal_div_floor(a, b))
            let r = unwrap(decimal_rem(a, b))
            let back = unwrap(decimal_add(unwrap(decimal_mul(b, f)), r))
            if decimal_compare(back, a) != 0:
                set bad = bad + 1
            let zero = decimal_zero()
            if decimal_compare(r, zero) != 0:
                if (decimal_compare(r, zero) < 0) != (decimal_compare(b, zero) < 0):
                    set bad = bad + 1
                if decimal_compare(decimal_abs(r), decimal_abs(b)) >= 0:
                    set bad = bad + 1
        set count = count + 1
    print(bad)
    return 0
"####
    );
    assert_eq!(run("identity", &source).trim(), "0");
}

#[test]
fn compare_and_equality_agree_on_normalized_values() {
    // == on two results is equality of value: the sum 0.1 + 0.2 equals the parse of 0.3 as records.
    let source = format!(
        r####"{PRELUDE}
fn main() -> Int:
    match decimal_add(p("0.1"), p("0.2")):
        Ok(sum):
            print(sum == p("0.3"))
            print(decimal_compare(sum, p("0.3")))
        Err(e):
            print(e.code)
    match decimal_sub(p("1.50"), p("0.5")):
        Ok(d):
            print(d == p("1"))
            print(d == decimal_zero())
        Err(e):
            print(e.code)
    print(decimal_zero() == q(0, 0))
    return 0
"####
    );
    assert_eq!(run("equality", &source), "true\n0\ntrue\nfalse\ntrue\n");
}

/// A power of ten or a digit count near the Int limit used to recurse once per 40 (or 34) digits and could
/// abort with R_CALL_DEPTH; it is now a loop, and a value past the limit is the runtime's R_INTEGER_LIMIT.
#[test]
fn huge_exponents_and_digit_counts_do_not_recurse() {
    check(&[
        ("decimal_to_int(q(1, 4000)) % 1000000007", "391944154"),
        ("decimal_to_int(q(7, 4090)) % 1000", "0"),
    ]);
    // 10^5200 is beyond the Int limit: the outcome is R_INTEGER_LIMIT, not R_CALL_DEPTH.
    let source = format!(
        "{PRELUDE}\nfn main() -> Int:\n    print(decimal_to_int(q(1, 5200)))\n    return 0\n"
    );
    let scratch = Scratch::new("limit");
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(["run", "main.gu"])
        .current_dir(&scratch.0)
        .output()
        .unwrap();
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("R_INTEGER_LIMIT"), "{stderr}");
    assert!(!stderr.contains("R_CALL_DEPTH"), "{stderr}");
}

#[test]
fn elementary_sqrt() {
    // Expected values: Python decimal sqrt in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144), rounded once from a bound at 60+ digits
    check(&[
        (
            r####"show(decimal_sqrt(p("2")))"####,
            r####"1.414213562373095048801688724209698"####,
        ),
        (r####"show(decimal_sqrt(p("4")))"####, r####"2"####),
        (r####"show(decimal_sqrt(p("0.0001")))"####, r####"0.01"####),
        (
            r####"show(decimal_sqrt(p("1e-6176")))"####,
            r####"1e-3088"####,
        ),
        (
            r####"show(decimal_sqrt(p("9.99e6144")))"####,
            r####"3.1606961258558216545204213985699e+3072"####,
        ),
        (r####"show(decimal_sqrt(p("0")))"####, r####"0"####),
        (
            r####"show(decimal_sqrt(p("-1")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (r####"show(decimal_sqrt(p("1.21")))"####, r####"1.1"####),
        (
            r####"show(decimal_sqrt(p("1e1")))"####,
            r####"3.162277660168379331998893544432719"####,
        ),
        (
            r####"show(decimal_sqrt(p("12345678901234567890123456789012.34")))"####,
            r####"3513641828820144.253111222381699882"####,
        ),
    ]);
}

#[test]
fn elementary_exp() {
    // Expected values: Python decimal exp in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144), rounded once from a bound at 60+ digits
    check(&[
        (
            r####"show(decimal_exp(p("1")))"####,
            r####"2.718281828459045235360287471352662"####,
        ),
        (r####"show(decimal_exp(p("0")))"####, r####"1"####),
        (
            r####"show(decimal_exp(p("-1")))"####,
            r####"0.3678794411714423215955237701614609"####,
        ),
        (
            r####"show(decimal_exp(p("0.5")))"####,
            r####"1.648721270700128146848650787814164"####,
        ),
        (r####"show(decimal_exp(p("1e-40")))"####, r####"1"####),
        (r####"show(decimal_exp(p("-1e-40")))"####, r####"1"####),
        (
            r####"show(decimal_exp(p("14149.72")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_exp(p("14150")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_exp(p("-14220")))"####,
            r####"2e-6176"####,
        ),
        (r####"show(decimal_exp(p("-14250")))"####, r####"0"####),
        (
            r####"show(decimal_exp(p("100000")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (r####"show(decimal_exp(p("-100000")))"####, r####"0"####),
        (
            r####"show(decimal_exp(p("2.302585092994045684017991454684364")))"####,
            r####"9.999999999999999999999999999999998"####,
        ),
        (r####"show(decimal_exp(p("1e-6000")))"####, r####"1"####),
    ]);
}

#[test]
fn elementary_ln() {
    // Expected values: Python decimal ln in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144), rounded once from a bound at 60+ digits
    check(&[
        (
            r####"show(decimal_ln(p("10")))"####,
            r####"2.302585092994045684017991454684364"####,
        ),
        (
            r####"show(decimal_ln(p("2")))"####,
            r####"0.6931471805599453094172321214581766"####,
        ),
        (
            r####"show(decimal_ln(p("0.5")))"####,
            r####"-0.6931471805599453094172321214581766"####,
        ),
        (
            r####"show(decimal_ln(p("1.000000000000000000000000000000001")))"####,
            r####"9.999999999999999999999999999999995e-34"####,
        ),
        (
            r####"show(decimal_ln(p("0.9999999999999999999999999999999999")))"####,
            r####"-0.0000000000000000000000000000000001"####,
        ),
        (
            r####"show(decimal_ln(p("1e-6176")))"####,
            r####"-14220.76553433122614449511522413063"####,
        ),
        (
            r####"show(decimal_ln(p("9.999999999999999999999999999999999e6144")))"####,
            r####"14149.38539644841072829055748903542"####,
        ),
        (
            r####"show(decimal_ln(p("0")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (
            r####"show(decimal_ln(p("-2")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (r####"show(decimal_ln(p("1")))"####, r####"0"####),
    ]);
}

#[test]
fn elementary_log10() {
    // Expected values: Python decimal log10 in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144), rounded once from a bound at 60+ digits
    check(&[
        (r####"show(decimal_log10(p("1000")))"####, r####"3"####),
        (
            r####"show(decimal_log10(p("1e-6176")))"####,
            r####"-6176"####,
        ),
        (
            r####"show(decimal_log10(p("2")))"####,
            r####"0.301029995663981195213738894724493"####,
        ),
        (
            r####"show(decimal_log10(p("0.5")))"####,
            r####"-0.301029995663981195213738894724493"####,
        ),
        (
            r####"show(decimal_log10(p("1.000000000000000000000000000000001")))"####,
            r####"4.342944819032518276511289189166049e-34"####,
        ),
        (
            r####"show(decimal_log10(p("0")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (
            r####"show(decimal_log10(p("-10")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (r####"show(decimal_log10(p("1")))"####, r####"0"####),
    ]);
}

#[test]
fn elementary_sin() {
    // Expected values: the cross-check script's oracle (Python decimal series at 60 and 75 digits, pi from Machin's formula), rounded once in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144)
    check(&[
        (
            r####"show(decimal_sin(p("1")))"####,
            r####"0.841470984807896506652502321630299"####,
        ),
        (
            r####"show(decimal_sin(p("-1")))"####,
            r####"-0.841470984807896506652502321630299"####,
        ),
        (
            r####"show(decimal_sin(p("3.141592653589793238462643383279503")))"####,
            r####"-1.158028306006248941790250554076922e-34"####,
        ),
        (
            r####"show(decimal_sin(p("1e22")))"####,
            r####"-0.8522008497671888017727058937530294"####,
        ),
        (
            r####"show(decimal_sin(p("1e6000")))"####,
            r####"-0.7249266534376325863453460198136025"####,
        ),
        (
            r####"show(decimal_sin(p("1e-20")))"####,
            r####"0.00000000000000000001"####,
        ),
        (r####"show(decimal_sin(p("0")))"####, r####"0"####),
        (
            r####"show(decimal_sin(p("0.5")))"####,
            r####"0.4794255386042030002732879352155714"####,
        ),
        (
            r####"show(decimal_sin(p("100")))"####,
            r####"-0.5063656411097587936565576104597854"####,
        ),
        (
            r####"show(decimal_sin(p("1.570796326794896619231321691639751")))"####,
            r####"1"####,
        ),
    ]);
}

#[test]
fn elementary_cos() {
    // Expected values: the cross-check script's oracle (Python decimal series at 60 and 75 digits, pi from Machin's formula), rounded once in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144)
    check(&[
        (
            r####"show(decimal_cos(p("1")))"####,
            r####"0.5403023058681397174009366074429766"####,
        ),
        (r####"show(decimal_cos(p("0")))"####, r####"1"####),
        (
            r####"show(decimal_cos(p("3.141592653589793238462643383279503")))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_cos(p("1.570796326794896619231321691639751")))"####,
            r####"4.420985846996875529104874722961539e-34"####,
        ),
        (
            r####"show(decimal_cos(p("1e22")))"####,
            r####"0.5232147853951389454975944733847095"####,
        ),
        (
            r####"show(decimal_cos(p("-0.5")))"####,
            r####"0.8775825618903727161162815826038297"####,
        ),
        (r####"show(decimal_cos(p("1e-20")))"####, r####"1"####),
    ]);
}

#[test]
fn elementary_tan() {
    // Expected values: the cross-check script's oracle (Python decimal series at 60 and 75 digits, pi from Machin's formula), rounded once in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144)
    check(&[
        (
            r####"show(decimal_tan(p("1")))"####,
            r####"1.55740772465490223050697480745836"####,
        ),
        (
            r####"show(decimal_tan(p("0.5")))"####,
            r####"0.5463024898437905132551794657802854"####,
        ),
        (
            r####"show(decimal_tan(p("1.570796326794896619231321691639751")))"####,
            r####"2261938930836633226244288822199802"####,
        ),
        (
            r####"show(decimal_tan(p("-1e-30")))"####,
            r####"-0.000000000000000000000000000001"####,
        ),
        (r####"show(decimal_tan(p("0")))"####, r####"0"####),
        (
            r####"show(decimal_tan(p("100")))"####,
            r####"-0.5872139151569290766778096356445879"####,
        ),
    ]);
}

#[test]
fn elementary_asin() {
    // Expected values: the cross-check script's oracle (Python decimal series at 60 and 75 digits, pi from Machin's formula), rounded once in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144)
    check(&[
        (
            r####"show(decimal_asin(p("0.5")))"####,
            r####"0.5235987755982988730771072305465838"####,
        ),
        (
            r####"show(decimal_asin(p("-0.5")))"####,
            r####"-0.5235987755982988730771072305465838"####,
        ),
        (
            r####"show(decimal_asin(p("1")))"####,
            r####"1.570796326794896619231321691639751"####,
        ),
        (
            r####"show(decimal_asin(p("-1")))"####,
            r####"-1.570796326794896619231321691639751"####,
        ),
        (r####"show(decimal_asin(p("0")))"####, r####"0"####),
        (
            r####"show(decimal_asin(p("0.9999999999999999999999999999999999")))"####,
            r####"1.570796326794896605089186067908801"####,
        ),
        (
            r####"show(decimal_asin(p("1.5")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (
            r####"show(decimal_asin(p("1e-30")))"####,
            r####"0.000000000000000000000000000001"####,
        ),
    ]);
}

#[test]
fn elementary_acos() {
    // Expected values: the cross-check script's oracle (Python decimal series at 60 and 75 digits, pi from Machin's formula), rounded once in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144)
    check(&[
        (
            r####"show(decimal_acos(p("0.5")))"####,
            r####"1.047197551196597746154214461093168"####,
        ),
        (
            r####"show(decimal_acos(p("-0.5")))"####,
            r####"2.094395102393195492308428922186335"####,
        ),
        (r####"show(decimal_acos(p("1")))"####, r####"0"####),
        (
            r####"show(decimal_acos(p("-1")))"####,
            r####"3.141592653589793238462643383279503"####,
        ),
        (
            r####"show(decimal_acos(p("0")))"####,
            r####"1.570796326794896619231321691639751"####,
        ),
        (
            r####"show(decimal_acos(p("0.9999999999999999999999999999999999")))"####,
            r####"1.414213562373095048801688724209698e-17"####,
        ),
        (
            r####"show(decimal_acos(p("-1.0000001")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
    ]);
}

#[test]
fn elementary_atan() {
    // Expected values: the cross-check script's oracle (Python decimal series at 60 and 75 digits, pi from Machin's formula), rounded once in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144)
    check(&[
        (
            r####"show(decimal_atan(p("1")))"####,
            r####"0.7853981633974483096156608458198757"####,
        ),
        (
            r####"show(decimal_atan(p("-1")))"####,
            r####"-0.7853981633974483096156608458198757"####,
        ),
        (
            r####"show(decimal_atan(p("0.5")))"####,
            r####"0.4636476090008061162142562314612144"####,
        ),
        (
            r####"show(decimal_atan(p("1e30")))"####,
            r####"1.570796326794896619231321691638751"####,
        ),
        (
            r####"show(decimal_atan(p("-1e-30")))"####,
            r####"-0.000000000000000000000000000001"####,
        ),
        (
            r####"show(decimal_atan(p("1e6000")))"####,
            r####"1.570796326794896619231321691639751"####,
        ),
        (r####"show(decimal_atan(p("0")))"####, r####"0"####),
        (
            r####"show(decimal_atan(p("2")))"####,
            r####"1.107148717794090503017065460178537"####,
        ),
    ]);
}

#[test]
fn elementary_pow() {
    // Expected values: Python decimal power at 60+ digits (exact results flagged exact), rounded once in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144); 0^0 and 0 to a negative power are R_DIV_ZERO, a negative base with a fractional exponent R_DECIMAL_DOMAIN
    check(&[
        (
            r####"show(decimal_pow(p("2"), p("0.5")))"####,
            r####"1.414213562373095048801688724209698"####,
        ),
        (r####"show(decimal_pow(p("4"), p("0.5")))"####, r####"2"####),
        (
            r####"show(decimal_pow(p("8"), p("0.3333333333333333333333333333333333")))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_pow(p("100"), p("1.5")))"####,
            r####"1000"####,
        ),
        (
            r####"show(decimal_pow(p("1e-6"), p("0.5")))"####,
            r####"0.001"####,
        ),
        (
            r####"show(decimal_pow(p("2"), p("10")))"####,
            r####"1024"####,
        ),
        (r####"show(decimal_pow(p("-2"), p("3")))"####, r####"-8"####),
        (
            r####"show(decimal_pow(p("-2"), p("0.5")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (r####"show(decimal_pow(p("0"), p("0.5")))"####, r####"0"####),
        (
            r####"show(decimal_pow(p("0"), p("-0.5")))"####,
            r####"R_DIV_ZERO"####,
        ),
        (
            r####"show(decimal_pow(p("0"), p("0")))"####,
            r####"R_DIV_ZERO"####,
        ),
        (r####"show(decimal_pow(p("5"), p("0")))"####, r####"1"####),
        (
            r####"show(decimal_pow(p("1.0000000000000001"), p("1e20")))"####,
            r####"8.806818225658518178148665647996769e+4342"####,
        ),
        (
            r####"show(decimal_pow(p("10"), p("6145")))"####,
            r####"R_DECIMAL_OVERFLOW"####,
        ),
        (
            r####"show(decimal_pow(p("10"), p("-6177")))"####,
            r####"0"####,
        ),
        (
            r####"show(decimal_pow(p("1.5"), p("-2.5")))"####,
            r####"0.3628873693012115701033013444008728"####,
        ),
        (
            r####"show(decimal_pow(p("-1"), p("1e30")))"####,
            r####"1"####,
        ),
        (
            r####"show(decimal_pow(p("-1"), p("1000000000001")))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_pow(p("16"), p("0.25")))"####,
            r####"2"####,
        ),
        (
            r####"show(decimal_pow(p("1e10"), p("0.1")))"####,
            r####"10"####,
        ),
        (
            r####"show(decimal_pow(p("2"), p("-1074.5")))"####,
            r####"3.49357168525656604003256723284954e-324"####,
        ),
        (
            r####"show(decimal_pow(p("2.5"), p("3.5")))"####,
            r####"24.70529422006546353124135581588061"####,
        ),
    ]);
}

#[test]
fn elementary_atan2() {
    // Expected values: the cross-check script's oracle (atan by Euler's series at 60 and 75 digits), rounded once in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144); atan2(y, x), (0, 0) is R_DECIMAL_DOMAIN
    check(&[
        (
            r####"show(decimal_atan2(p("1"), p("1")))"####,
            r####"0.7853981633974483096156608458198757"####,
        ),
        (
            r####"show(decimal_atan2(p("1"), p("-1")))"####,
            r####"2.356194490192344928846982537459627"####,
        ),
        (
            r####"show(decimal_atan2(p("-1"), p("-1")))"####,
            r####"-2.356194490192344928846982537459627"####,
        ),
        (
            r####"show(decimal_atan2(p("0"), p("-1")))"####,
            r####"3.141592653589793238462643383279503"####,
        ),
        (r####"show(decimal_atan2(p("0"), p("1")))"####, r####"0"####),
        (
            r####"show(decimal_atan2(p("1"), p("0")))"####,
            r####"1.570796326794896619231321691639751"####,
        ),
        (
            r####"show(decimal_atan2(p("-1"), p("0")))"####,
            r####"-1.570796326794896619231321691639751"####,
        ),
        (
            r####"show(decimal_atan2(p("0"), p("0")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (
            r####"show(decimal_atan2(p("1e-6000"), p("-1")))"####,
            r####"3.141592653589793238462643383279503"####,
        ),
        (
            r####"show(decimal_atan2(p("1e6000"), p("1e-6000")))"####,
            r####"1.570796326794896619231321691639751"####,
        ),
        (
            r####"show(decimal_atan2(p("3"), p("4")))"####,
            r####"0.6435011087932843868028092287173226"####,
        ),
    ]);
}

#[test]
fn elementary_pi_and_exact_cases() {
    // pi: floor(pi x 10^60) from Machin's formula, rounded once to 34 digits (Python). The square roots
    // and the power below are exactly halfway between two 34-digit results ((10^34 + 5)^2 and
    // (10^34 + 15)^2 have 70 digits; their roots have 35), so they round half to even; Python's decimal
    // sqrt and power at 80 digits give the exact roots.
    check(&[
        (
            r####"decimal_to_text(decimal_pi())"####,
            r####"3.141592653589793238462643383279503"####,
        ),
        (
            r####"show(decimal_sqrt(q(100000000000000000000000000000000100000000000000000000000000000000025, 0)))"####,
            r####"10000000000000000000000000000000000"####,
        ),
        (
            r####"show(decimal_sqrt(q(100000000000000000000000000000000300000000000000000000000000000000225, 0)))"####,
            r####"10000000000000000000000000000000020"####,
        ),
        (
            r####"show(decimal_pow(q(100000000000000000000000000000000100000000000000000000000000000000025, 0), p("0.5")))"####,
            r####"10000000000000000000000000000000000"####,
        ),
    ]);
}

#[test]
fn elementary_log() {
    // Expected values: Python decimal ln(x) / ln(base) at 60+ digits within three units of the last place,
    // rounded once in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144); exact quotients (log(8, 2))
    // round to themselves. A base or value that is not positive, or the base 1, is R_DECIMAL_DOMAIN.
    check(&[
        (r####"show(decimal_log(p("8"), p("2")))"####, r####"3"####),
        (r####"show(decimal_log(p("2"), p("4")))"####, r####"0.5"####),
        (
            r####"show(decimal_log(p("1000"), p("100")))"####,
            r####"1.5"####,
        ),
        (
            r####"show(decimal_log(p("0.5"), p("2")))"####,
            r####"-1"####,
        ),
        (
            r####"show(decimal_log(p("10"), p("3")))"####,
            r####"2.095903274289384604296567522021401"####,
        ),
        (
            r####"show(decimal_log(p("1e-30"), p("1e3")))"####,
            r####"-10"####,
        ),
        (
            r####"show(decimal_log(p("1e-30"), p("1e7")))"####,
            r####"-4.285714285714285714285714285714286"####,
        ),
        (
            r####"show(decimal_log(p("5"), p("1")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (
            r####"show(decimal_log(p("0"), p("2")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (
            r####"show(decimal_log(p("2"), p("0")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (
            r####"show(decimal_log(p("-8"), p("2")))"####,
            r####"R_DECIMAL_DOMAIN"####,
        ),
        (r####"show(decimal_log(p("1"), p("7")))"####, r####"0"####),
        (
            r####"show(decimal_log(p("100"), p("1.000000000000000000000000000000001")))"####,
            r####"4605170185988091368035982909368731"####,
        ),
        (
            r####"show(decimal_log(p("1.000000000000000000000000000000001"), p("10")))"####,
            r####"4.342944819032518276511289189166049e-34"####,
        ),
    ]);
}

#[test]
fn elementary_tiny_halfway_arguments() {
    // A 35-digit argument ending in 5 (built directly) is halfway between two results; sin x lies below
    // x and tan x above it (the cubic term of the series), which decides the rounding. The atan2 quotient
    // -5796210876818978450781534933027607e-2101 / 2e-1815 is also halfway; atan lies toward zero.
    // Expected values: the cross-check script's oracle (series at 60 to 830 digits, then the sign of the
    // cubic term), rounded once in Context(prec=34, ROUND_HALF_EVEN, Emin=-6143, Emax=6144).
    check(&[
        (
            r####"show(decimal_sin(q(10000000000000000000000000000000005, -3000)))"####,
            r####"1e-2966"####,
        ),
        (
            r####"show(decimal_tan(q(10000000000000000000000000000000005, -3000)))"####,
            r####"1.000000000000000000000000000000001e-2966"####,
        ),
        (
            r####"show(decimal_atan2(q(-5796210876818978450781534933027607, -2101), q(2, -1815)))"####,
            r####"-2.898105438409489225390767466513803e-253"####,
        ),
    ]);
}

/// Fixed places: every expected text is Python's `Decimal.quantize` written with format(.., "f"),
/// except that a zero has no minus sign (the module has no negative zero).
#[test]
fn a_fixed_number_of_places() {
    let source = format!(
        "{PRELUDE}\nfn t(r: Result[Text, StdError]) -> Text:\n    match r:\n        Ok(text):\n            return text\n        Err(e):\n            return e.code\n\nfn main() -> Int:\n{}    return 0\n",
        concat!(
            r##"    print(t(decimal_to_text_places(p("12.5"), 2, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("12"), 2, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("0"), 2, "half_up")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("0"), 0, "half_up")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("-0.001"), 2, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("-0.001"), 2, "floor")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("0.001"), 2, "ceiling")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("2.675"), 2, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("2.675"), 2, "half_up")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("-2.665"), 2, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("2.679"), 2, "down")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("2.671"), 2, "up")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("1234567.891"), 0, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("1250"), -2, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("1350"), -2, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("0.000000123"), 10, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("1e40"), 2, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("-1e-50"), 3, "floor")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("999.995"), 2, "half_up")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("-5"), 4, "down")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("9999999999999999999999999999999999"), 2, "half_even")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("1"), 7000, "nearest")))"##,
            "\n",
            r##"    print(t(decimal_to_text_places(p("1"), 7000, "down")))"##,
            "\n",
        )
    );
    assert_eq!(
        run("places", &source),
        concat!(
            "12.50\n",
            "12.00\n",
            "0.00\n",
            "0\n",
            "0.00\n",
            "-0.01\n",
            "0.01\n",
            "2.68\n",
            "2.68\n",
            "-2.66\n",
            "2.67\n",
            "2.68\n",
            "1234568\n",
            "1200\n",
            "1400\n",
            "0.0000001230\n",
            "10000000000000000000000000000000000000000.00\n",
            "-0.001\n",
            "1000.00\n",
            "-5.0000\n",
            "9999999999999999999999999999999999.00\n",
            "E_DECIMAL_MODE\n",
            "E_DECIMAL_PLACES\n",
        )
    );
}
