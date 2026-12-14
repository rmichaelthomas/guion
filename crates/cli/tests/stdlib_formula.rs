//! `std:formula`, version 1 core: the syntax, the compiled form, the evaluator, the values and the
//! operators. The expected values of the table tests are written by `fixtures/formula/gen_cases.py`,
//! an independent model of the rules in the header of `language/stdlib/formula.gu`, which does its
//! arithmetic with Python's `decimal` (Context(prec=34, rounding=ROUND_HALF_EVEN, Emin=-6143,
//! Emax=6144)) and reads the ISO 4217 minor units from `currency_data.gu`; the compile-error spans
//! in `errors.tsv` and `limits.tsv` follow the span rules of that header. Nothing here is typed from
//! memory: change a rule, regenerate the tables, and read the diff.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "guion-formula-{name}-{}-{}",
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

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/formula")
}

fn run_in(scratch: &Scratch, args: &[&str]) -> String {
    let output: Output = Command::new(env!("CARGO_BIN_EXE_guion"))
        .arg("run")
        .args(args)
        .arg("main.gu")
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

fn run_source(name: &str, source: &str) -> String {
    let scratch = Scratch::new(name);
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    run_in(&scratch, &[])
}

/// Runs every case of a table through the driver and demands zero mismatches over every line.
fn table(name: &str) {
    let scratch = Scratch::new(name);
    let cases = std::fs::read_to_string(fixtures().join(format!("{name}.tsv"))).unwrap();
    std::fs::write(scratch.0.join("cases.tsv"), &cases).unwrap();
    std::fs::copy(
        fixtures().join("table_driver.gu"),
        scratch.0.join("main.gu"),
    )
    .unwrap();
    let out = run_in(&scratch, &[]);
    let expected = cases.lines().filter(|l| !l.is_empty()).count();
    assert_eq!(
        out.lines().last().unwrap(),
        format!("cases {expected} mismatches 0"),
        "{}",
        out.lines().take(20).collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn every_operator_with_every_pairing_of_kinds() {
    // + - * / // % == != < <= > >= and or over empty, numbers, text, bool, date, money (USD, EUR,
    // JPY and an unknown code) and an error; also unary - and not.
    table("ops");
}

#[test]
fn number_arithmetic_and_comparison_at_the_edges_of_the_context() {
    table("numbers");
}

#[test]
fn money_rounds_half_even_to_the_currency_minor_units() {
    table("money");
}

#[test]
fn dates_are_whole_day_counts() {
    table("dates");
}

#[test]
fn text_compares_by_scalar_value_and_concatenates() {
    table("texts");
}

#[test]
fn sum_skips_in_ranges_and_checks_scalars() {
    table("sums");
}

#[test]
fn control_flow_logic_choose_power_and_errors() {
    table("flow");
}

#[test]
fn math_functions() {
    table("fn_math");
}

#[test]
fn information_functions() {
    table("fn_info");
}

#[test]
fn text_functions() {
    table("fn_text");
}

#[test]
fn date_and_time_functions() {
    table("fn_date");
}

#[test]
fn statistics_criteria_and_database_functions() {
    table("fn_stats");
}

#[test]
fn finance_functions() {
    table("fn_finance");
}

#[test]
fn lookup_functions() {
    table("fn_lookup");
}

#[test]
fn specification_stated_facts_and_formulas() {
    table("fn_spec");
}

#[test]
fn every_compile_error_has_its_exact_span() {
    table("errors");
}

#[test]
fn limits_are_enforced_at_their_edges() {
    table("limits");
}

#[test]
fn api_canonical_source_refs_ranges_error_names_and_equality() {
    let scratch = Scratch::new("api");
    std::fs::copy(fixtures().join("api.gu"), scratch.0.join("main.gu")).unwrap();
    let out = run_in(&scratch, &[]);
    let expected = std::fs::read_to_string(fixtures().join("api.expected")).unwrap();
    assert_eq!(out, expected);
}

#[test]
fn multiline_formulas_and_whitespace() {
    let out = run_source(
        "ws",
        r#"import "std:formula"
import "std:decimal"

fn main() -> Int:
    match formula_compile("1 +\n\t 2\r\n", 1):
        Ok(f):
            let v = formula_eval(f, {}, [], 0, "UTC")
            print(f"{v.kind} {decimal_to_text(v.number)} [{formula_source(f)}]")
        Err(e):
            print(e.code)
    match formula_compile("1 +\n\n   $", 1):
        Ok(f):
            print("ok")
        Err(e):
            print(f"{e.code} {e.start} {e.end}")
    return 0
"#,
    );
    assert_eq!(out, "number 3 [1 + 2]\nE_FORMULA_SYNTAX 8 9\n");
}

#[test]
fn compile_and_evaluation_are_deterministic_and_pure() {
    // The same text compiles to the same canonical form and the same program; evaluation reads only
    // the values it is given, and the clock and zone it is handed do not change an answer of the
    // version 1 core.
    let out = run_source(
        "pure",
        r#"import "std:formula"
import "std:decimal"

fn main() -> Int:
    let src = "if(ref(\"a\") > 2, ref(\"a\") * 1.5, sum(1, 2, 3))"
    let f = unwrap(formula_compile(src, 1))
    let g = unwrap(formula_compile(src, 1))
    print(formula_source(f) == formula_source(g))
    print(f.ops == g.ops and f.dsts == g.dsts and f.as_ == g.as_ and f.bs == g.bs and f.cs == g.cs and f.args == g.args)
    let values: Map[Text, FValue] = {"a": fv_number(unwrap(decimal_from_int(4)))}
    let one = formula_eval(f, values, [], 0, "UTC")
    let two = formula_eval(f, values, [], 99999999, "Europe/Paris")
    let three = formula_eval(g, values, [], 0, "UTC")
    print(fv_equal(one, two) and fv_equal(one, three))
    print(decimal_to_text(one.number))
    let before = decimal_to_text(unwrap(decimal_from_int(4)))
    print(before)
    return 0
"#,
    );
    assert_eq!(out, "true\ntrue\ntrue\n6\n4\n");
}

#[test]
fn a_compiled_formula_is_reusable_across_value_sets() {
    let out = run_source(
        "reuse",
        r#"import "std:formula"
import "std:decimal"

fn main() -> Int:
    let f = unwrap(formula_compile("ref(\"a\") + ref(\"b\")", 1))
    var i = 0
    while i < 3:
        let values: Map[Text, FValue] = {"a": fv_number(unwrap(decimal_from_int(i))), "b": fv_number(unwrap(decimal_from_int(10)))}
        print(decimal_to_text(formula_eval(f, values, [], 0, "UTC").number))
        set i = i + 1
    print(formula_eval(f, {}, [], 0, "UTC").text)
    return 0
"#,
    );
    assert_eq!(out, "10\n11\n12\nR_FORMULA_REF\n");
}

/// Runs the spreadsheet-notation tables (`sheet_random.tsv`, `sheet_hand.tsv`, written by
/// `fixtures/formula/gen_sheet.py`) through `sheet_driver.gu`: zero mismatches over every line.
#[test]
fn spreadsheet_notation_both_ways_with_round_trips() {
    let scratch = Scratch::new("sheet");
    for (from, to) in [
        ("sheet_random.tsv", "random.tsv"),
        ("sheet_hand.tsv", "hand.tsv"),
        ("sheet_driver.gu", "main.gu"),
    ] {
        std::fs::copy(fixtures().join(from), scratch.0.join(to)).unwrap();
    }
    let out = run_in(&scratch, &[]);
    let count = |name: &str| -> usize {
        std::fs::read_to_string(fixtures().join(name))
            .unwrap()
            .lines()
            .filter(|l| !l.is_empty())
            .count()
    };
    let lines: Vec<&str> = out.lines().collect();
    let n = lines.len();
    assert_eq!(
        &lines[n - 2..],
        [
            format!("random {} mismatches 0", count("sheet_random.tsv")),
            format!("hand {} mismatches 0", count("sheet_hand.tsv")),
        ],
        "{}",
        lines
            .iter()
            .take(20)
            .cloned()
            .collect::<Vec<_>>()
            .join("\n")
    );
    assert!(count("sheet_random.tsv") >= 3000);
}

#[test]
#[ignore = "timing; run by hand: cargo test -p guion-cli --test stdlib_formula -- --ignored --nocapture"]
fn speed_gates() {
    let scratch = Scratch::new("bench");
    std::fs::copy(fixtures().join("bench_eval.gu"), scratch.0.join("main.gu")).unwrap();
    let out = run_in(&scratch, &["--allow-clock", "--record", "t.tape"]);
    println!("{out}");
    let mix = out.lines().find(|l| l.contains("mix evals")).unwrap();
    let ms: u64 = mix
        .split(": ")
        .nth(1)
        .unwrap()
        .split(' ')
        .next()
        .unwrap()
        .parse()
        .unwrap();
    assert!(ms < 50, "10,000 mixed evaluations took {ms} ms");
}
