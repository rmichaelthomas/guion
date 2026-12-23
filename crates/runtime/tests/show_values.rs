//! Showing values (artifact format 117): enum values print as written, `to_text`, f-text holes of
//! any printable value with format specs, the text padding functions, and what a failed `assert`
//! says. Every program runs on the VM, with machine code and from its artifact bytes, and the
//! three must agree on the output and on each error's code and message.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

use guion_compiler::compile;
use guion_model::{Artifact, Value};
use guion_runtime::{HostPolicy, Runtime};

type RunResult = Result<String, (String, String)>;

fn policy() -> HostPolicy {
    HostPolicy {
        instruction_limit: 1_000_000_000,
        ..HostPolicy::default()
    }
}

fn run_with(runtime: Runtime, artifact: Artifact) -> RunResult {
    let mut instance = runtime.load(artifact, policy()).expect("artifact loads");
    match instance.invoke("main", vec![]) {
        Ok(_) => Ok(instance.take_output()),
        Err(error) => Err((error.code.to_string(), error.message)),
    }
}

fn build(source: &str) -> Artifact {
    compile("show-values.gu", source)
        .unwrap_or_else(|error| panic!("{} {}\n{source}", error.code, error.message))
}

fn try_run(source: &str) -> RunResult {
    let artifact = build(source);
    let vm = run_with(Runtime::vm_only(), artifact.clone());
    let bytes = artifact.to_bytes().expect("artifact encodes");
    let read = Artifact::from_bytes(&bytes).expect("artifact decodes");
    assert_eq!(read.records, artifact.records, "round trip of records");
    let round = run_with(Runtime::vm_only(), read);
    assert_eq!(vm, round, "the round-tripped artifact disagrees:\n{source}");
    let native = run_with(Runtime::new(), artifact);
    assert_eq!(vm, native, "the VM and machine code disagree:\n{source}");
    vm
}

fn run(source: &str) -> String {
    try_run(source).unwrap_or_else(|(code, message)| panic!("{code}: {message}\n{source}"))
}

fn fault(source: &str) -> (String, String) {
    match try_run(source) {
        Ok(output) => panic!("expected a runtime error, got {output:?} for:\n{source}"),
        Err(error) => error,
    }
}

fn compile_error(source: &str) -> (String, String) {
    match compile("show-values.gu", source) {
        Ok(_) => panic!("expected a compile error for:\n{source}"),
        Err(error) => (error.code.to_string(), error.message),
    }
}

fn main_of(prelude: &str, body: &str) -> String {
    let mut source = format!("{prelude}fn main() -> Unit:\n");
    for line in body.lines() {
        source.push_str("    ");
        source.push_str(line);
        source.push('\n');
    }
    source
}

const SHAPES: &str = "enum Shape:
    Circle(r: Int)
    Rect(w: Float64, h: Float64)
    Dot

enum Odd:
    A
    A_b(x: Text, y: List[Int])

record Box:
    shape: Shape
    size: Int

";

#[test]
fn an_enum_prints_as_written_at_any_depth() {
    let out = run(&main_of(
        SHAPES,
        "print(Circle(3))\nprint(Dot)\nprint(Rect(1.5, 2.0))\nprint([Circle(1), Dot])\nprint({\"a\": Dot})\nprint(Some(Circle(2)))\nlet r: Result[Int, Shape] = Err(Dot)\nprint(r)\nprint(Box(Circle(9), 1))\nprint([Box(Dot, 2)])\nprint(A_b(\"hi\", [1, 2]))\nprint(A)",
    ));
    assert_eq!(
        out,
        "Circle(3)\nDot\nRect(1.5, 2)\n[Circle(1), Dot]\n{\"a\": Dot}\nSome(Circle(2))\nErr(Dot)\nBox(Circle(9), 1)\n[Box(Dot, 2)]\nA_b(hi, [1, 2])\nA\n"
    );
}

#[test]
fn an_enum_prints_in_a_loop_and_on_stderr() {
    let source = format!(
        "{SHAPES}fn show(n: Int) -> Unit:\n    var i: Int = 0\n    while i < n:\n        print(Circle(i))\n        print(Box(Dot, i))\n        eprint(Dot)\n        set i = i + 1\n\nfn main() -> Unit:\n    show(3)\n"
    );
    assert_eq!(
        run(&source),
        "Circle(0)\nBox(Dot, 0)\nCircle(1)\nBox(Dot, 1)\nCircle(2)\nBox(Dot, 2)\n"
    );
}

#[test]
fn unwrapping_an_err_names_the_variant() {
    let (code, message) = fault(&main_of(
        SHAPES,
        "let r: Result[Int, Shape] = Err(Circle(4))\nprint(unwrap(r))",
    ));
    assert_eq!(code, "R_RESULT_UNWRAP");
    assert_eq!(message, "cannot unwrap an Err result: Circle(4)");
}

#[test]
fn an_enum_given_to_invoke_by_name_prints_as_written() {
    let source = format!("{SHAPES}fn show(s: Shape) -> Unit:\n    print(s)\n");
    let artifact = build(&format!("{source}\nfn main() -> Unit:\n    pass\n"));
    let dot = Value::Record(
        "Shape".into(),
        guion_model::Shared::new(vec![
            Value::Int(guion_model::BigInt::from_i64(2)),
            Value::Int(guion_model::BigInt::from_i64(0)),
            Value::Float64(guion_model::Float64::new(0.0).unwrap()),
            Value::Float64(guion_model::Float64::new(0.0).unwrap()),
        ]),
    );
    for runtime in [Runtime::vm_only(), Runtime::new()] {
        let mut instance = runtime.load(artifact.clone(), policy()).expect("loads");
        instance.invoke("show", vec![dot.clone()]).expect("runs");
        assert_eq!(instance.take_output(), "Dot\n");
    }
}

#[test]
fn format_116_cannot_carry_variant_names() {
    let mut artifact = build(&main_of(SHAPES, "print(Dot)"));
    artifact.format_version = 116;
    assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
}

#[test]
fn to_text_gives_the_text_print_shows() {
    let out = run(&main_of(
        SHAPES,
        "print(to_text(3))\nprint(to_text(2.0))\nprint(to_text(true))\nprint(to_text(\"s\") + \"|\")\nprint(to_text([Dot, Circle(1)]))\nprint(to_text(Box(Dot, 1)))\nlet m: Option[Int] = None\nprint(to_text(m))\nprint(to_text({\"k\": [1.5]}))",
    ));
    assert_eq!(
        out,
        "3\n2\ntrue\ns|\n[Dot, Circle(1)]\nBox(Dot, 1)\nNone\n{\"k\": [1.5]}\n"
    );
}

#[test]
fn a_function_of_your_own_replaces_the_library_name() {
    let prelude = "fn to_text(n: Int) -> Text:\n    return \"mine\"\n\nfn text_repeat(n: Int) -> Int:\n    return n + 1\n\n";
    assert_eq!(
        run(&main_of(
            prelude,
            "print(to_text(1))\nprint(text_repeat(1))"
        )),
        "mine\n2\n"
    );
}

#[test]
fn f_text_holes_take_any_printable_value() {
    let out = run(&main_of(
        SHAPES,
        "let flag = true\nlet xs = [1, 2]\nlet s = Circle(5)\nprint(f\"{flag} {xs} {s} {Dot} {1.5} {2} {{x}}\")",
    ));
    assert_eq!(out, "true [1, 2] Circle(5) Dot 1.5 2 {x}\n");
}

/// Each expected text is what Python's `format` gives for the same value and format.
#[test]
fn f_text_formats_follow_python() {
    let cases: &[(&str, &str, &str)] = &[
        ("3.14159", ".2f", "3.14"),
        ("2.675", ".2f", "2.67"),
        ("0.125", ".2f", "0.12"),
        ("0.375", ".2f", "0.38"),
        ("2.5", ".0f", "2"),
        ("3.5", ".0f", "4"),
        ("-0.001", ".2f", "-0.00"),
        ("7", ".2f", "7.00"),
        ("7", ".0f", "7"),
        ("1234567", ",", "1,234,567"),
        ("-1234567", ",", "-1,234,567"),
        ("100", ",", "100"),
        ("1234567.5", ",", "1,234,567.5"),
        ("1234567.891", ",.2f", "1,234,567.89"),
        ("42", "6", "    42"),
        ("42", "06", "000042"),
        ("-42", "06", "-00042"),
        ("-42", "<6", "-42   "),
        ("42", "^8", "   42   "),
        ("7", "^8", "   7    "),
        ("42", "*>6", "****42"),
        ("42", "=6", "    42"),
        ("-42", "*=6", "-***42"),
        ("42", "+", "+42"),
        ("42", " d", " 42"),
        ("1234", "010,", "00,001,234"),
        ("1234", "08,", "0,001,234"),
        ("-1234", "09,", "-0,001,234"),
        ("1234.5", "012,.2f", "0,001,234.50"),
        ("1234.5", ">12,.2f", "    1,234.50"),
        ("42", "<06", "420000"),
        (
            "123456789012345678901234567890",
            ",",
            "123,456,789,012,345,678,901,234,567,890",
        ),
        ("\"ab\"", "6", "ab    "),
        ("\"ab\"", ">6", "    ab"),
        ("\"ab\"", "^6", "  ab  "),
        ("\"ab\"", "-<6s", "ab----"),
        ("\"abcdef\"", "3", "abcdef"),
        ("\"é€\"", ">4", "  é€"),
        ("true", "6", "true  "),
        ("[1, 2]", ">8", "  [1, 2]"),
    ];
    let mut body = String::new();
    let mut expected = String::new();
    for (index, (value, spec, shown)) in cases.iter().enumerate() {
        body.push_str(&format!(
            "let v{index} = {value}\nprint(f\"|{{v{index}:{spec}}}|\")\n"
        ));
        expected.push_str(&format!("|{shown}|\n"));
    }
    assert_eq!(run(&main_of("", &body)), expected);
}

#[test]
fn f_text_formats_work_in_a_loop() {
    let source = "fn show(n: Int) -> Unit:\n    var i: Int = 0\n    var price: Float64 = 0.5\n    while i < n:\n        print(f\"{i:>3}|{price:.2f}|{i:03}\")\n        set price = price + 1.25\n        set i = i + 1\n\nfn main() -> Unit:\n    show(3)\n";
    assert_eq!(run(source), "  0|0.50|000\n  1|1.75|001\n  2|3.00|002\n");
}

#[test]
fn a_bad_format_is_a_compile_error() {
    for (value, spec) in [
        ("1", ".2"),
        ("1", "q"),
        ("1", "2.f"),
        ("1", ".2d"),
        ("1.5", "d"),
        ("1", "s"),
        ("\"a\"", ".2f"),
        ("\"a\"", ","),
        ("\"a\"", "06"),
        ("\"a\"", "=6"),
        ("\"a\"", "+"),
        ("true", ".1f"),
        ("1", "99999999"),
        ("1.5", ".5000f"),
        ("1", ""),
    ] {
        let source = main_of("", &format!("let v = {value}\nprint(f\"{{v:{spec}}}\")"));
        let (code, message) = compile_error(&source);
        assert_eq!(code, "E_FSTRING_FORMAT", "{spec}: {message}");
    }
}

#[test]
fn library_formatting_functions() {
    let out = run(&main_of(
        "",
        "print(format_float(2.675, 2))\nprint(format_float(1.0, 0))\nprint(format_float(-1.5, 3))\nprint(text_repeat(\"ab\", 3))\nprint(text_repeat(\"ab\", 0) + \"|\")\nprint(text_repeat(\"ab\", -2) + \"|\")\nprint(text_pad_left(\"é\", 3) + \"|\")\nprint(text_pad_right(\"é\", 3) + \"|\")\nprint(text_pad_left(\"long\", 2) + \"|\")",
    ));
    assert_eq!(out, "2.67\n1\n-1.500\nababab\n|\n|\n  é|\né  |\nlong|\n");
    let (code, _) = fault(&main_of("", "print(format_float(1.0, -1))"));
    assert_eq!(code, "R_FORMAT_ARGUMENT");
    let (code, _) = fault(&main_of("", "print(text_repeat(\"ab\", 1000000000))"));
    assert_eq!(code, "R_TEXT_LIMIT");
    let (code, _) = fault(&main_of("", "print(text_pad_left(\"a\", 1000000000))"));
    assert_eq!(code, "R_TEXT_LIMIT");
}

fn failed(prelude: &str, body: &str) -> String {
    let (code, message) = fault(&main_of(prelude, body));
    assert_eq!(code, "R_ASSERTION", "{message}");
    message
}

#[test]
fn a_failed_comparison_shows_both_values() {
    for (body, left, right) in [
        ("assert(1 == 2)", "1", "2"),
        ("assert(2 != 2)", "2", "2"),
        ("assert(3 < 2)", "3", "2"),
        ("assert(3 <= 2)", "3", "2"),
        ("assert(1 > 2)", "1", "2"),
        ("assert(1 >= 2)", "1", "2"),
        ("let x = 3.0\nassert(x == 4.0)", "3.0", "4.0"),
        ("assert(\"a\\nb\" == \"c\")", "\"a\\nb\"", "\"c\""),
        (
            "let m: Option[Int] = None\nassert(m == Some(1))",
            "None",
            "Some(1)",
        ),
        ("let xs = [1, 2]\nassert(xs == [3])", "[1, 2]", "[3]"),
        ("assert([\"a\"] == [\"b\"])", "[\"a\"]", "[\"b\"]"),
        (
            "assert({\"a\": 1.0} == {\"a\": 2.0})",
            "{\"a\": 1.0}",
            "{\"a\": 2.0}",
        ),
    ] {
        assert_eq!(
            failed("", body),
            format!("assertion failed\n  left: {left}\n  right: {right}"),
            "{body}"
        );
    }
    let prelude = format!("{SHAPES}record Point:\n    x: Float64\n    name: Text\n\n");
    assert_eq!(
        failed(&prelude, "assert(Point(1.0, \"a\") == Point(2.0, \"b\"))"),
        "assertion failed\n  left: Point(x: 1.0, name: \"a\")\n  right: Point(x: 2.0, name: \"b\")"
    );
    assert_eq!(
        failed(&prelude, "assert(Circle(1) == Dot)"),
        "assertion failed\n  left: Circle(1)\n  right: Dot"
    );
    assert_eq!(
        failed(&prelude, "assert([Box(Rect(1.0, 2.0), 1)] == [Box(Dot, 2)])"),
        "assertion failed\n  left: [Box(shape: Rect(1.0, 2.0), size: 1)]\n  right: [Box(shape: Dot, size: 2)]"
    );
}

#[test]
fn each_operand_is_evaluated_once() {
    let prelude = "fn left() -> Int:\n    print(\"left\")\n    return 1\n\nfn right() -> Int:\n    print(\"right\")\n    return 1\n\n";
    assert_eq!(
        run(&main_of(
            prelude,
            "assert(left() == right())\nassert(left() <= 2)"
        )),
        "left\nright\nleft\n"
    );
    let source = main_of(prelude, "assert(left() != right())");
    let artifact = build(&source);
    for runtime in [Runtime::vm_only(), Runtime::new()] {
        let mut instance = runtime.load(artifact.clone(), policy()).expect("loads");
        let error = instance.invoke("main", vec![]).expect_err("fails");
        assert_eq!(error.message, "assertion failed\n  left: 1\n  right: 1");
        assert_eq!(instance.take_output(), "left\nright\n");
    }
}

#[test]
fn a_long_value_is_cut_at_500_bytes() {
    let message = failed("", "assert(text_repeat(\"é\", 2000) == \"\")");
    let left = message
        .lines()
        .nth(1)
        .unwrap()
        .strip_prefix("  left: ")
        .unwrap();
    assert_eq!(left, format!("\"{}...", "é".repeat(249)));
    let message = failed("", "assert(list_range(0, 5000) == [1])");
    let left = message
        .lines()
        .nth(1)
        .unwrap()
        .strip_prefix("  left: ")
        .unwrap();
    assert_eq!(left.len(), 503);
}

#[test]
fn a_message_is_shown_and_built_only_on_failure() {
    let prelude =
        "fn explain(n: Int) -> Text:\n    print(\"explaining\")\n    return f\"n was {n}\"\n\n";
    assert_eq!(
        run(&main_of(
            prelude,
            "let n = 1\nassert(n > 0, explain(n))\nassert(true, explain(n))\nprint(\"ok\")"
        )),
        "ok\n"
    );
    assert_eq!(
        failed(prelude, "assert(false, \"nothing left\")"),
        "assertion failed: nothing left"
    );
    assert_eq!(
        failed(prelude, "let ok = false\nassert(ok, explain(2))"),
        "assertion failed: n was 2"
    );
    assert_eq!(
        failed(prelude, "let n = 1\nassert(n == 2, \"count\")"),
        "assertion failed: count\n  left: 1\n  right: 2"
    );
    assert_eq!(
        compile_error(&main_of("", "assert(true, 1)")).0,
        "E_TYPE_ARGUMENT"
    );
    assert_eq!(
        compile_error(&main_of("", "assert(true, \"a\", \"b\")")).0,
        "E_CALL_ARITY"
    );
    assert_eq!(
        compile_error(&main_of("", "assert(1 == \"a\")")).0,
        "E_TYPE_OPERATOR"
    );
}

#[test]
fn a_passing_assert_is_a_value_and_stays_in_machine_code() {
    let source = "fn check(n: Int) -> Int:\n    var i: Int = 0\n    var total: Int = 0\n    while i < n:\n        assert(i >= 0)\n        assert(i < n)\n        assert(i * 2 == i + i, \"doubling\")\n        assert(total != -1)\n        set total = total + i\n        set i = i + 1\n    let done: Unit = assert(total >= 0)\n    return total\n\nfn main() -> Unit:\n    print(check(100000))\n";
    assert_eq!(run(source), "4999950000\n");
    let mut instance = Runtime::new().load(build(source), policy()).expect("loads");
    instance.invoke("main", vec![]).expect("runs");
    #[cfg(feature = "jit")]
    assert!(
        instance.native_function_count() > 0,
        "check is machine code"
    );
}

#[test]
fn a_late_failure_in_machine_code_reports_the_values() {
    let source = "fn check(n: Int) -> Unit:\n    var i: Int = 0\n    while i < n:\n        assert(i < 50000)\n        set i = i + 1\n\nfn main() -> Unit:\n    check(100000)\n";
    let (code, message) = fault(source);
    assert_eq!(code, "R_ASSERTION");
    assert_eq!(message, "assertion failed\n  left: 50000\n  right: 50000");
}

/// The loops above are only worth their name if machine code runs them.
#[cfg(feature = "jit")]
#[test]
fn printing_and_formatting_loops_are_machine_code() {
    for body in [
        "print(Circle(i))\n        print(Box(Dot, i))",
        "print(f\"{i:>3}|{price:.2f}|{true}\")",
        "print(to_text(i) + to_text(price) + to_text(\"s\") + to_text(i > 0))",
        "print(format_float(price, 2) + text_repeat(\"-\", i) + text_pad_left(\"a\", 3) + text_pad_right(\"b\", i))",
    ] {
        let source = format!(
            "{SHAPES}fn show(n: Int) -> Unit:\n    var i: Int = 0\n    var price: Float64 = 0.5\n    while i < n:\n        {body}\n        set price = price + 1.25\n        set i = i + 1\n\nfn main() -> Unit:\n    show(20)\n"
        );
        run(&source);
        let mut instance = Runtime::new()
            .load(build(&source), policy())
            .expect("loads");
        instance.invoke("main", vec![]).expect("runs");
        assert!(instance.native_function_count() > 0, "{body}");
    }
}

/// Comparisons pass without a branch. Text equality, record equality and number comparisons are
/// machine code; list comparisons and text ordering run in the interpreter, as in an `if`.
#[test]
fn passing_comparisons_of_every_kind_run() {
    let native = "record P:\n    x: Float64\n    name: Text\n\nfn check(n: Int) -> Int:\n    let p = P(1.5, \"a\")\n    var i: Int = 0\n    while i < n:\n        assert(\"a\" + \"b\" == \"ab\")\n        assert(p == P(1.5, \"a\"))\n        assert(p.x < 2.0)\n        set i = i + 1\n    return i\n\nfn main() -> Unit:\n    print(check(1000))\n";
    assert_eq!(run(native), "1000\n");
    #[cfg(feature = "jit")]
    {
        let mut instance = Runtime::new().load(build(native), policy()).expect("loads");
        instance.invoke("main", vec![]).expect("runs");
        assert!(
            instance.native_function_count() > 0,
            "check is machine code"
        );
    }
    let others = "fn check(n: Int) -> Int:\n    let words = [\"a\", \"b\"]\n    let numbers = [1, 2]\n    var i: Int = 0\n    while i < n:\n        assert(words == words)\n        assert(numbers != [3])\n        assert(words[0] <= words[1])\n        set i = i + 1\n    return i\n\nfn main() -> Unit:\n    print(check(1000))\n";
    assert_eq!(run(others), "1000\n");
}

/// An artifact written before format 117 has no variant names: it loads and prints the record
/// behind the enum, as it did.
#[test]
fn an_older_artifact_prints_the_record_as_before() {
    let mut artifact = build(&main_of(SHAPES, "print([Circle(3), Dot])"));
    for record in &mut artifact.records {
        record.name = guion_model::RecordName::from(record.name.to_string());
    }
    artifact.format_version = 116;
    let bytes = artifact.to_bytes().expect("encodes as format 116");
    let older = Artifact::from_bytes(&bytes).expect("an older artifact loads");
    for runtime in [Runtime::vm_only(), Runtime::new()] {
        let printed = run_with(runtime, older.clone()).expect("runs");
        assert!(printed.starts_with("[Shape("), "{printed}");
    }
}
