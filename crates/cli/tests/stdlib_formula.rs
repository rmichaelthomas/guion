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

// ---- the formula-1 conformance corpus ----------------------------------------------------------------
//
// `language/conformance/formula-1/cases.jsonl` is the frozen record of version 1: a case's expected
// result never changes (see the README there). The corpus is written by `gen_corpus.py` beside it from
// the independent Python models; this test only reads it.

fn corpus() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/conformance/formula-1")
}

/// Runs every case of the corpus through `formula_compile(source, version)` and `formula_eval` (the
/// driver reads the file a line at a time with std:json) and fails on any difference, naming the case id.
#[test]
fn formula_1_corpus_passes_every_case() {
    let scratch = Scratch::new("corpus");
    std::fs::copy(
        fixtures().join("corpus_driver.gu"),
        scratch.0.join("main.gu"),
    )
    .unwrap();
    let root = corpus().canonicalize().unwrap();
    let out = run_in(&scratch, &["--file-root", root.to_str().unwrap()]);
    let expected = std::fs::read_to_string(corpus().join("cases.jsonl"))
        .unwrap()
        .lines()
        .filter(|l| !l.is_empty())
        .count();
    assert!(
        expected >= 33_000,
        "the corpus only ever grows; cases.jsonl has {expected} cases"
    );
    assert_eq!(
        out.lines().last().unwrap(),
        format!("cases {expected} mismatches 0"),
        "differences from the formula-1 corpus (first 25 lines):\n{}",
        out.lines().take(25).collect::<Vec<_>>().join("\n")
    );
}

/// functions.txt is the version 1 function list: sorted, lowercase, one per line, and exactly the names
/// of the registry (`formula_registry.gu`); every name also resolves through `ff_lookup`.
#[test]
fn formula_1_function_list_is_the_registry() {
    let registry = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib/formula_registry.gu"),
    )
    .unwrap();
    let mut from_registry: Vec<String> = registry
        .lines()
        .filter_map(|l| l.trim_start().strip_prefix("return Some(FnInfo("))
        .map(|rest| {
            let after_id = rest.split_once(", \"").unwrap().1;
            after_id.split_once('"').unwrap().0.to_string()
        })
        .collect();
    from_registry.sort();
    let listed = std::fs::read_to_string(corpus().join("functions.txt")).unwrap();
    let from_file: Vec<String> = listed.lines().map(str::to_string).collect();
    assert!(listed.ends_with('\n') && !listed.contains("\n\n"));
    assert_eq!(from_file.len(), 110);
    assert!(
        from_file.windows(2).all(|w| w[0] < w[1]),
        "functions.txt must be sorted, without repeats"
    );
    assert!(from_file.iter().all(|n| n
        .chars()
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')));
    assert_eq!(
        from_file, from_registry,
        "functions.txt and the registry differ: a new function is a new version"
    );
    let source = r#"import "std:formula_registry"
import "std:fs"

fn main() -> Int:
    var missing = 0
    var total = 0
    match fs_read_text("functions.txt"):
        Ok(text):
            for name in text_split_native(text, "\n"):
                if name == "":
                    continue
                set total = total + 1
                match ff_lookup(name):
                    Some(info):
                        if info.name != name:
                            set missing = missing + 1
                    None:
                        set missing = missing + 1
        Err(e):
            return 1
    print(f"names {total} unresolved {missing}")
    return 0
"#;
    let scratch = Scratch::new("functions");
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
    let root = corpus().canonicalize().unwrap();
    let out = run_in(&scratch, &["--file-root", root.to_str().unwrap()]);
    assert_eq!(out.trim(), "names 110 unresolved 0");
}

// ---- version 2 ---------------------------------------------------------------------------------------
//
// `functions2.txt` lists the functions and `gen_registry2.py` writes the registry and the help from it.
// `cases2.txt` holds a small sheet and at least one formula for every function; `table2.tsv` holds their
// answers, which `compare2.py` compares with a LibreOffice that is installed (run by hand; it prints the
// formulas whose answers differ, each a known difference between LibreOffice and other spreadsheets).

#[test]
fn version_2_known_answers_and_round_trips() {
    let scratch = Scratch::new("table2");
    for (from, to) in [
        ("cases2.txt", "cases2.txt"),
        ("table2_driver.gu", "main.gu"),
    ] {
        std::fs::copy(fixtures().join(from), scratch.0.join(to)).unwrap();
    }
    let out = run_in(&scratch, &[]);
    let expected = std::fs::read_to_string(fixtures().join("table2.tsv")).unwrap();
    let wrong: Vec<String> = out
        .lines()
        .zip(expected.lines())
        .filter(|(a, b)| a != b)
        .take(20)
        .map(|(a, b)| format!("got {a}\nnot {b}"))
        .collect();
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    assert_eq!(out.lines().count(), expected.lines().count());
}

#[test]
fn version_2_notation_kinds_asks_and_formats() {
    let scratch = Scratch::new("api2");
    std::fs::copy(fixtures().join("api2.gu"), scratch.0.join("main.gu")).unwrap();
    let out = run_in(&scratch, &[]);
    let expected = std::fs::read_to_string(fixtures().join("api2.expected")).unwrap();
    assert_eq!(out, expected);
}

/// Every function that people can name has a known answer, a registry entry and its words.
#[test]
fn version_2_functions_are_all_covered() {
    let list = std::fs::read_to_string(fixtures().join("functions2.txt")).unwrap();
    let cases = std::fs::read_to_string(fixtures().join("cases2.txt")).unwrap();
    let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let registry = std::fs::read_to_string(stdlib.join("formula2_registry.gu")).unwrap();
    let help = std::fs::read_to_string(stdlib.join("formula2_help.gu")).unwrap();
    let mut names = 0;
    for line in list.lines() {
        if line == "@-" {
            break;
        }
        if line.is_empty() || line.starts_with(['#', '@']) {
            continue;
        }
        let name = line.split(' ').nth(1).unwrap();
        names += 1;
        assert!(cases.contains(&format!("{name}(")), "no case for {name}");
        let key = name.to_lowercase().replace('.', "_");
        assert!(registry.contains(&format!("\"{key}\"")), "{name}");
        assert!(help.contains(&format!("\"{name}\"")), "{name}");
    }
    assert_eq!(names, 417);
}
