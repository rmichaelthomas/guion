//! First-class function values (artifact format 66): named top-level functions bound to names,
//! passed, stored and called; no closures; effects and serialization boundaries decided at the
//! forming site; the higher-order builtins that take function values.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

/// The format that introduced function values, and the one before it.
const FORMAT_FUNCTION_VALUES: u32 = 66;
const FORMAT_BEFORE_FUNCTION_VALUES: u32 = 65;

use guion_compiler::{compile, compile_project_with_roots};
use guion_model::{Artifact, Op};
use guion_runtime::{HostPolicy, Runtime};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Output, or the error code, message and trace as (line, column) pairs.
type RunResult = Result<String, (String, String, Vec<(usize, usize)>)>;

fn run_artifact(artifact: Artifact, policy: HostPolicy, runtime: Runtime) -> RunResult {
    let mut instance = runtime.load(artifact, policy).expect("artifact loads");
    match instance.invoke("main", vec![]) {
        Ok(_) => Ok(instance.take_output()),
        Err(error) => Err((
            error.code.to_string(),
            error.message,
            error
                .trace
                .iter()
                .map(|span| (span.line, span.column))
                .collect(),
        )),
    }
}

fn policy() -> HostPolicy {
    HostPolicy {
        max_parallelism: 4,
        instruction_limit: 50_000_000,
        ..HostPolicy::default()
    }
}

fn try_run(source: &str) -> RunResult {
    let artifact = compile("function-values.gu", source)
        .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
    run_artifact(artifact, policy(), Runtime::vm_only())
}

fn run(source: &str) -> String {
    try_run(source).unwrap_or_else(|(code, message, _)| panic!("{code}: {message}"))
}

/// Compile and return the diagnostic code with its line and column.
fn check_error(source: &str) -> (String, usize, usize) {
    match compile("function-values.gu", source) {
        Ok(_) => panic!("expected a compile error for:\n{source}"),
        Err(error) => (error.code.to_string(), error.span.line, error.span.column),
    }
}

fn check_error_code(source: &str) -> String {
    check_error(source).0
}

const DOUBLE: &str = "fn double(x: Int) -> Int:\n    return x * 2\n\n";

#[test]
fn a_function_name_binds_to_a_local_of_function_type() {
    let out = run(&format!(
        "{DOUBLE}fn main() -> Unit:\n    let f = double\n    let g: fn(Int) -> Int = f\n    print(f(4))\n    print(g(5))\n"
    ));
    assert_eq!(out, "8\n10\n");
    // The inferred type is `fn(Int) -> Int`: an annotation that disagrees is rejected.
    assert_eq!(
        check_error_code(&format!(
            "{DOUBLE}fn main() -> Unit:\n    let f: fn(Int) -> Text = double\n    print(f(4))\n"
        )),
        "E_TYPE_ANNOTATION"
    );
    assert_eq!(
        check_error_code(&format!(
            "{DOUBLE}fn main() -> Unit:\n    let f: fn(Int, Int) -> Int = double\n    print(1)\n"
        )),
        "E_TYPE_ANNOTATION"
    );
}

#[test]
fn apply_twice_returns_twelve_for_double_and_three() {
    let out = run(&format!(
        "{DOUBLE}fn apply_twice(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(f(x))\n\nfn main() -> Int:\n    print(apply_twice(double, 3))\n    return apply_twice(double, 3)\n"
    ));
    assert_eq!(out, "12\n");
    let artifact = compile(
        "function-values.gu",
        &format!(
            "{DOUBLE}fn apply_twice(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(f(x))\n\nfn main() -> Int:\n    return apply_twice(double, 3)\n"
        ),
    )
    .unwrap();
    let mut instance = Runtime::vm_only().load(artifact, policy()).unwrap();
    assert_eq!(
        instance.invoke("main", vec![]).unwrap(),
        guion_model::Value::Int(guion_model::BigInt::parse("12").unwrap())
    );
}

#[test]
fn a_user_function_can_return_and_compose_function_values() {
    let out = run(&format!(
        "{DOUBLE}fn add_one(x: Int) -> Int:\n    return x + 1\n\nfn pick(first: Bool) -> fn(Int) -> Int:\n    if first:\n        return double\n    return add_one\n\nfn compose(f: fn(Int) -> Int, g: fn(Int) -> Int, x: Int) -> Int:\n    return f(g(x))\n\nfn main() -> Unit:\n    print(compose(pick(true), pick(false), 5))\n    print(compose(pick(false), pick(true), 5))\n"
    ));
    assert_eq!(out, "12\n11\n");
}

#[test]
fn a_local_shadows_a_function_of_the_same_name() {
    let out = run(&format!(
        "{DOUBLE}fn add_one(x: Int) -> Int:\n    return x + 1\n\nfn apply(double: fn(Int) -> Int, x: Int) -> Int:\n    return double(x)\n\nfn main() -> Unit:\n    print(apply(add_one, 1))\n    print(double(1))\n"
    ));
    assert_eq!(out, "2\n2\n");
}

#[test]
fn sort_by_takes_a_user_key_function_and_a_function_typed_variable() {
    let source = r#"record Person:
    name: Text
    score: Int

fn score_of(person: Person) -> Int:
    return person.score

fn name_of(person: Person) -> Text:
    return person.name

fn names(people: List[Person]) -> Text:
    var out = ""
    for person in people:
        set out = out + person.name
    return out

fn sorted_with(people: List[Person], key: fn(Person) -> Int) -> Text:
    return names(sort_by(people, key))

fn main() -> Unit:
    let people = [Person("c", 3), Person("a", 1), Person("b", 2)]
    print(names(sort_by(people, score_of)))
    let by_name = name_of
    print(names(sort_by(people, by_name)))
    let key = score_of
    print(names(sort_by(people, key)))
    print(sorted_with(people, score_of))
"#;
    assert_eq!(run(source), "abc\nabc\nabc\nabc\n");
}

#[test]
fn sort_by_int_key_merge_and_parallel_map_accept_function_variables() {
    let source = r#"fn negate(x: Int) -> Int:
    return 0 - x

fn square(x: Int) -> Int:
    return x * x

fn main() -> Unit:
    let key = negate
    print(sort_by_int_key([1, 3, 2], key))
    print(merge_sorted_by_int_key([[3, 1], [2]], key))
    let worker = square
    match parallel_map([1, 2, 3], worker, 2):
        Ok(values):
            print(values)
        Err(error):
            print("failed")
"#;
    assert_eq!(run(source), "[3, 2, 1]\n[3, 2, 1]\n[1, 4, 9]\n");
}

#[test]
fn a_comparator_variable_orders_like_a_named_comparator() {
    let source = r#"fn descending(left: Int, right: Int) -> Int:
    return right - left

fn main() -> Unit:
    let compare = descending
    print(sort_by([1, 3, 2], compare))
    print(sort_by([1, 3, 2], descending))
"#;
    assert_eq!(run(source), "[3, 2, 1]\n[3, 2, 1]\n");
}

#[test]
fn calling_a_function_value_with_the_wrong_arity_or_type_is_a_check_error() {
    let two = "fn add(a: Int, b: Int) -> Int:\n    return a + b\n\n";
    assert_eq!(
        check_error_code(&format!(
            "{two}fn main() -> Unit:\n    let f = add\n    print(f(1))\n"
        )),
        "E_CALL_ARITY"
    );
    assert_eq!(
        check_error_code(&format!(
            "{two}fn main() -> Unit:\n    let f = add\n    print(f(1, 2, 3))\n"
        )),
        "E_CALL_ARITY"
    );
    assert_eq!(
        check_error_code(&format!(
            "{two}fn main() -> Unit:\n    let f = add\n    print(f(1, \"two\"))\n"
        )),
        "E_TYPE_ARGUMENT"
    );
    // Passing a function of the wrong shape is a check error too.
    assert_eq!(
        check_error_code(&format!(
            "{two}fn apply(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(x)\n\nfn main() -> Unit:\n    print(apply(add, 1))\n"
        )),
        "E_TYPE_ARGUMENT"
    );
    // Calling a local that is not a function is not a call through a value.
    assert_eq!(
        check_error_code("fn main() -> Unit:\n    let n = 3\n    print(n(1))\n"),
        "E_NAME_UNKNOWN"
    );
}

#[test]
fn comparing_function_values_is_e_fn_compare() {
    for operator in ["==", "!="] {
        let code = check_error(&format!(
            "{DOUBLE}fn main() -> Unit:\n    let f = double\n    let g = double\n    print(f {operator} g)\n"
        ));
        assert_eq!(code.0, "E_FN_COMPARE", "{operator}");
    }
    // A record that holds a function value cannot be compared either.
    let record = check_error(&format!(
        "{DOUBLE}record Box:\n    run: fn(Int) -> Int\n\nfn main() -> Unit:\n    print(Box(double) == Box(double))\n"
    ));
    assert_eq!(record.0, "E_FN_COMPARE");
}

#[test]
fn function_values_live_in_record_fields_and_lists_and_are_called_after_reading() {
    let source = r#"fn double(x: Int) -> Int:
    return x * 2

fn square(x: Int) -> Int:
    return x * x

record Handler:
    name: Text
    run: fn(Int) -> Int

fn main() -> Unit:
    let handler = Handler("double", double)
    let run = handler.run
    print(run(21))
    let table = [Handler("double", double), Handler("square", square)]
    for entry in table:
        let f = entry.run
        print(entry.name + ":" + int_to_text(f(7)))
    let fns = [double, square, double]
    var total = 0
    for f in fns:
        set total = total + f(3)
    print(total)
    let by_name = {"double": double, "square": square}
    match map_get(by_name, "square"):
        Some(f):
            print(f(9))
        None:
            print("missing")
"#;
    assert_eq!(run(source), "42\ndouble:14\nsquare:49\n21\n81\n");
}

struct TempProject(PathBuf);

impl TempProject {
    fn new(label: &str) -> Self {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = std::env::temp_dir().join(format!(
            "guion-fn-values-{}-{label}-{nonce}",
            std::process::id()
        ));
        std::fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn write(&self, name: &str, source: &str) {
        std::fs::write(self.0.join(name), source).unwrap();
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stdlib_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib")
}

fn compile_project(project: &TempProject) -> Result<Artifact, guion_model::Diagnostic> {
    compile_project_with_roots(
        &project.0.join("main.gu"),
        &project.0,
        Some(&stdlib_root()),
        &HashMap::new(),
    )
}

#[test]
fn an_imported_function_is_a_value() {
    let project = TempProject::new("imported");
    project.write(
        "tools.gu",
        "pub fn triple(x: Int) -> Int:\n    return x * 3\n\npub fn apply_twice(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(f(x))\n",
    );
    project.write(
        "main.gu",
        "import \"tools.gu\"\n\nfn main() -> Unit:\n    let f = triple\n    print(f(2))\n    print(apply_twice(triple, 2))\n    print(map_list([1, 2], triple))\n",
    );
    let artifact = compile_project(&project).expect("project compiles");
    let out = run_artifact(artifact, policy(), Runtime::vm_only()).unwrap();
    assert_eq!(out, "6\n18\n[3, 6]\n");
}

#[test]
fn recursion_through_a_function_value_hits_the_call_depth_limit() {
    let source = r#"fn forever(f: fn(Int) -> Int, n: Int) -> Int:
    return f(n + 1)

fn start(n: Int) -> Int:
    return forever(start, n)

fn main() -> Unit:
    print(start(0))
"#;
    let (code, message, _) = try_run(source).expect_err("the recursion is cut off");
    assert_eq!(code, "R_CALL_DEPTH", "{message}");
    // Through the higher-order builtins, which re-enter the VM, the limit still applies.
    let nested = r#"fn again(x: Int) -> Int:
    return len(map_list([x], again))

fn main() -> Unit:
    print(again(1))
"#;
    let (code, message, _) = try_run(nested).expect_err("the recursion is cut off");
    assert_eq!(code, "R_CALL_DEPTH", "{message}");
}

/// Every recursion through a function value reaches `R_CALL_DEPTH` on a thread with a 2 MiB stack
/// (the size Rust gives a spawned thread) instead of overflowing it. Each level of a recursion
/// through `map_list` or a sort re-enters the VM on the native stack; it cost about 17.9 KiB a
/// level in a release build, 2.2 MiB for the 128 levels allowed, until the instructions that call
/// guest functions ran outside the host's big instruction match.
#[test]
fn recursion_through_higher_order_builtins_fits_a_two_mib_thread() {
    let programs = [
        "fn forever(f: fn(Int) -> Int, n: Int) -> Int:\n    return f(n + 1)\n\nfn start(n: Int) -> Int:\n    return forever(start, n)\n\nfn main() -> Unit:\n    print(start(0))\n",
        "fn again(x: Int) -> Int:\n    return len(map_list([x], again))\n\nfn main() -> Unit:\n    print(again(1))\n",
        "fn key(x: Int) -> Int:\n    return len(sort_by_int_key([x], key))\n\nfn main() -> Unit:\n    print(key(1))\n",
        "fn cmp(a: Int, b: Int) -> Int:\n    return len(sort_by([a, b], cmp))\n\nfn main() -> Unit:\n    print(cmp(1, 2))\n",
    ];
    for source in programs {
        let code = std::thread::Builder::new()
            .stack_size(2 * 1024 * 1024)
            .spawn(move || try_run(source).expect_err("the recursion is cut off").0)
            .unwrap()
            .join()
            .expect("the thread does not overflow its stack");
        assert_eq!(code, "R_CALL_DEPTH", "{source}");
    }
}

#[test]
fn a_function_value_handed_to_a_parallel_map_worker_calls_the_right_function() {
    let source = r#"fn triple(x: Int) -> Int:
    return x * 3

fn square(x: Int) -> Int:
    return x * x

record Job:
    run: fn(Int) -> Int
    n: Int

fn work(job: Job) -> Int:
    let f = job.run
    return f(job.n)

fn main() -> Unit:
    let jobs = [Job(triple, 4), Job(square, 5), Job(triple, 6), Job(square, 7)]
    match parallel_map(jobs, work, 3):
        Ok(values):
            print(values)
        Err(error):
            print("failed")
"#;
    assert_eq!(run(source), "[12, 25, 18, 49]\n");
}

#[test]
fn a_function_value_that_names_no_function_is_r_fn_invalid_and_is_not_reachable_from_source() {
    // No source expression builds a `Value::Function` from an integer; the only way to get
    // one is `MakeFn`. A tampered artifact whose index is out of range is stopped at load
    // (verification) or, if it slips through a worker or host, by `R_FN_INVALID`.
    let artifact = compile(
        "function-values.gu",
        &format!("{DOUBLE}fn main() -> Int:\n    let f = double\n    return f(1)\n"),
    )
    .unwrap();
    let mut forged = artifact.clone();
    for function in &mut forged.functions {
        for instruction in &mut function.code {
            if let Op::MakeFn(index) = &mut instruction.op {
                *index = 99;
            }
        }
    }
    assert!(Runtime::vm_only().load(forged, policy()).is_err());
    assert!(
        check_error_code("fn main() -> Int:\n    let f = 3\n    return f(1)\n") == "E_NAME_UNKNOWN"
    );
}

#[test]
fn function_values_cannot_cross_a_serialization_boundary() {
    let double = DOUBLE;
    let cases: Vec<(&str, String)> = vec![
        (
            "json_set",
            format!(
                "{double}fn main() -> Unit:\n    let f = double\n    print(json_stringify(json_set(json_object(), \"k\", f)))\n"
            ),
        ),
        (
            "json_push of a record holding a function",
            format!(
                "{double}record Box:\n    run: fn(Int) -> Int\n\nfn main() -> Unit:\n    let box = Box(double)\n    print(json_stringify(json_push(json_array(), box)))\n"
            ),
        ),
        (
            "toml",
            format!(
                "{double}fn put(document: TomlDocument) -> Int:\n    let f = double\n    native_toml_put_text(document, [\"a\"], f)\n    return 0\n\nfn main() -> Unit:\n    print(1)\n"
            ),
        ),
        (
            "sqlite parameter",
            format!(
                "{double}fn run_sql(tx: Transaction) -> Int:\n    let f = double\n    native_sqlite_execute(tx, \"select 1\", [f])\n    return 0\n\nfn main() -> Unit:\n    print(1)\n"
            ),
        ),
        (
            "process argument",
            format!(
                "{double}fn main() -> Unit:\n    let f = double\n    native_process_run(\"ls\", [f], \"\")\n"
            ),
        ),
        (
            "http body",
            format!(
                "{double}fn main() -> Unit:\n    let f = double\n    http_request(\"POST\", \"http://localhost\", {{\"a\": \"b\"}}, f)\n"
            ),
        ),
        (
            "print",
            format!("{double}fn main() -> Unit:\n    print(double)\n"),
        ),
        (
            "file write",
            format!("{double}fn main() -> Unit:\n    write_text(\"out.txt\", double)\n"),
        ),
        (
            "csv",
            format!("{double}fn main() -> Unit:\n    print(csv_encode([[double]]))\n"),
        ),
    ];
    for (label, source) in cases {
        let (code, _, _) = check_error(&source);
        assert_eq!(code, "E_FN_NOT_SERIALIZABLE", "{label}");
    }
}

#[test]
fn function_values_cannot_cross_standard_library_wrappers() {
    for (label, call) in [
        (
            "std:process argument",
            "process_run(\"ls\", [double], \"\")",
        ),
        (
            "std:toml value",
            "toml_put_text(unwrap(toml_parse(\"a = 1\")), [\"a\"], double)",
        ),
    ] {
        let project = TempProject::new("std");
        let module = if label.contains("process") {
            "std:process"
        } else {
            "std:toml"
        };
        project.write(
            "main.gu",
            &format!(
                "import \"{module}\"\n\nfn double(x: Int) -> Int:\n    return x * 2\n\nfn main() -> Unit:\n    {call}\n"
            ),
        );
        let error = compile_project(&project).expect_err(label);
        assert_eq!(
            error.code, "E_FN_NOT_SERIALIZABLE",
            "{label}: {}",
            error.message
        );
    }
}

#[test]
fn function_values_inside_lists_records_and_options_stay_inside_the_program() {
    // Nothing here crosses a boundary: the values stay inside one program.
    let source = r#"fn double(x: Int) -> Int:
    return x * 2

record Box:
    items: List[fn(Int) -> Int]

fn main() -> Unit:
    let box = Box([double, double])
    var total = 0
    for f in box.items:
        set total = total + f(5)
    print(total)
    print(len(box.items))
"#;
    assert_eq!(run(source), "20\n2\n");
}

#[test]
fn artifacts_below_format_66_cannot_use_function_values() {
    let source = format!("{DOUBLE}fn main() -> Int:\n    let f = double\n    return f(4)\n");
    let artifact = compile("function-values.gu", &source).unwrap();
    assert_eq!(artifact.format_version, Artifact::CURRENT_VERSION);
    assert!(artifact.functions.iter().any(|function| function
        .code
        .iter()
        .any(|instruction| matches!(instruction.op, Op::MakeFn(_) | Op::CallFn(_)))));
    let bytes = artifact.to_bytes().expect("format 66 writes");
    assert_eq!(
        Artifact::from_bytes(&bytes).unwrap().functions,
        artifact.functions
    );
    let mut old = artifact.clone();
    old.format_version = FORMAT_BEFORE_FUNCTION_VALUES;
    let error = old.to_bytes().expect_err("format 65 cannot hold MakeFn");
    assert_eq!(error.code, "E_ARTIFACT_VERSION");
    // The same bytes with the version field rewritten to 65 are rejected on read.
    let mut patched = bytes.clone();
    patched[4..8].copy_from_slice(&(FORMAT_BEFORE_FUNCTION_VALUES).to_le_bytes());
    let error = Artifact::from_bytes(&patched).expect_err("format 65 cannot hold MakeFn");
    assert_eq!(error.code, "E_ARTIFACT_VERSION");
    // A function type in a signature alone also needs format 66.
    let signature_only = compile(
        "function-values.gu",
        "fn apply(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(x)\n\nfn main() -> Int:\n    return 0\n",
    )
    .unwrap();
    let mut old = signature_only;
    old.format_version = FORMAT_BEFORE_FUNCTION_VALUES;
    assert_eq!(old.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
}

#[test]
fn a_format_65_artifact_still_loads_and_runs() {
    let source = "fn double(x: Int) -> Int:\n    return x * 2\n\nfn main() -> Unit:\n    print(sort([3, 1, 2]))\n    print(double(21))\n";
    let mut artifact = compile("function-values.gu", source).unwrap();
    artifact.format_version = FORMAT_BEFORE_FUNCTION_VALUES;
    let bytes = artifact.to_bytes().expect("format 65 can still be written");
    let reread = Artifact::from_bytes(&bytes).expect("format 65 can still be read");
    assert_eq!(reread.format_version, FORMAT_BEFORE_FUNCTION_VALUES);
    let out = run_artifact(reread, policy(), Runtime::vm_only()).unwrap();
    assert_eq!(out, "[1, 2, 3]\n42\n");
}

#[test]
fn a_function_value_is_never_an_artifact_constant() {
    let mut artifact = compile("function-values.gu", "fn main() -> Unit:\n    print(1)\n").unwrap();
    artifact.functions[0].code.insert(
        0,
        guion_model::Instruction {
            op: Op::Const(guion_model::Value::Function(0)),
            span: Default::default(),
        },
    );
    let error = artifact
        .to_bytes()
        .expect_err("a function constant cannot be written");
    assert_eq!(error.code, "E_ARTIFACT_VALUE");
}

// ---- Effects ----

#[test]
fn a_sort_key_that_forms_an_effectful_function_value_is_rejected() {
    let source = r#"fn loud(x: Int) -> Int:
    print(x)
    return x

fn key(x: Int) -> Int:
    let f = loud
    return f(x)

fn main() -> Unit:
    print(sort_by_int_key([2, 1], key))
"#;
    let error = compile("function-values.gu", source).expect_err("the key reaches print");
    assert_eq!(error.code, "E_SORT_EFFECT");
}

#[test]
fn a_sort_key_may_use_a_pure_function_value_formed_inside_it() {
    let source = r#"fn negate(x: Int) -> Int:
    return 0 - x

fn key(x: Int) -> Int:
    let f = negate
    return f(x)

fn main() -> Unit:
    print(sort_by_int_key([1, 3, 2], key))
"#;
    assert_eq!(run(source), "[3, 2, 1]\n");
}

// ---- The five higher-order builtins ----

fn expect_runtime_error(source: &str) -> (String, String, Vec<(usize, usize)>) {
    try_run(source).expect_err("the program fails at run time")
}

#[test]
fn map_list_applies_a_function_value_to_every_item() {
    let source = format!(
        "{DOUBLE}fn label(x: Int) -> Text:\n    return \"n\" + int_to_text(x)\n\nfn main() -> Unit:\n    print(map_list([1, 2, 3], double))\n    let f = label\n    print(map_list([4, 5], f))\n    let none: List[Int] = []\n    print(len(map_list(none, double)))\n"
    );
    assert_eq!(run(&source), "[2, 4, 6]\n[n4, n5]\n0\n");
}

#[test]
fn map_list_passes_result_values_through_to_the_caller() {
    let source = r#"fn parse(x: Int) -> Result[Int, Text]:
    if x < 0:
        return Err("negative")
    return Ok(x * 10)

fn main() -> Unit:
    let results = map_list([1, -2, 3], parse)
    print(len(results))
    print(is_ok(results[0]))
    print(is_ok(results[1]))
    print(error(results[1]))
    print(unwrap(results[2]))
"#;
    assert_eq!(run(source), "3\ntrue\nfalse\nnegative\n30\n");
}

#[test]
fn a_runtime_error_inside_a_function_value_reports_the_callee_span() {
    let source = r#"fn reciprocal(x: Int) -> Int:
    return 100 / x

fn main() -> Unit:
    print(map_list([5, 0, 2], reciprocal))
"#;
    let (code, _, trace) = expect_runtime_error(source);
    assert_eq!(code, "R_DIV_ZERO");
    // The first span is the division in the callee (line 2); the builtin's own frame follows.
    assert_eq!(trace.first().map(|(line, _)| *line), Some(2), "{trace:?}");
    assert!(
        trace.iter().any(|(line, _)| *line == 5),
        "the builtin's call site stays in the trace: {trace:?}"
    );
}

#[test]
fn filter_list_keeps_items_the_function_accepts() {
    let source = r#"fn big(x: Int) -> Bool:
    return x > 2

fn main() -> Unit:
    print(filter_list([1, 2, 3, 4], big))
    let keep = big
    print(filter_list([5, 1], keep))
    print(len(filter_list([1], big)))
"#;
    assert_eq!(run(source), "[3, 4]\n[5]\n0\n");
}

#[test]
fn filter_list_propagates_a_runtime_error_with_the_callee_span() {
    let source = r#"fn check(x: Int) -> Bool:
    return 10 / x > 1

fn main() -> Unit:
    print(filter_list([5, 0], check))
"#;
    let (code, _, trace) = expect_runtime_error(source);
    assert_eq!(code, "R_DIV_ZERO");
    assert_eq!(trace.first().map(|(line, _)| *line), Some(2), "{trace:?}");
}

#[test]
fn fold_list_threads_an_accumulator_through_the_function() {
    let source = r#"fn add(total: Int, x: Int) -> Int:
    return total + x

fn join(text: Text, x: Int) -> Text:
    return text + int_to_text(x)

fn main() -> Unit:
    print(fold_list([1, 2, 3, 4], 0, add))
    print(fold_list([1, 2, 3], "n", join))
    let none: List[Int] = []
    print(fold_list(none, 7, add))
    let f = add
    print(fold_list([5, 5], 1, f))
"#;
    assert_eq!(run(source), "10\nn123\n7\n11\n");
}

#[test]
fn fold_list_can_fold_results_and_stops_at_a_runtime_error() {
    let source = r#"fn checked(total: Result[Int, Text], x: Int) -> Result[Int, Text]:
    if is_ok(total) == false:
        return total
    if x < 0:
        return Err("negative")
    return Ok(unwrap(total) + x)

fn main() -> Unit:
    let folded = fold_list([1, 2, 3], Ok(0), checked)
    print(unwrap(folded))
    let broken = fold_list([1, -1, 3], Ok(0), checked)
    print(is_ok(broken))
"#;
    // `Ok(0)` needs a Result-returning context, so the folds are built in a helper.
    let _ = source;
    let source = r#"fn start() -> Result[Int, Text]:
    return Ok(0)

fn checked(total: Result[Int, Text], x: Int) -> Result[Int, Text]:
    if is_ok(total) == false:
        return total
    if x < 0:
        return Err("negative")
    return Ok(unwrap(total) + x)

fn main() -> Unit:
    print(unwrap(fold_list([1, 2, 3], start(), checked)))
    print(is_ok(fold_list([1, -1, 3], start(), checked)))
"#;
    assert_eq!(run(source), "6\nfalse\n");
    let failing = r#"fn step(total: Int, x: Int) -> Int:
    return total / x

fn main() -> Unit:
    print(fold_list([1, 0], 10, step))
"#;
    let (code, _, trace) = expect_runtime_error(failing);
    assert_eq!(code, "R_DIV_ZERO");
    assert_eq!(trace.first().map(|(line, _)| *line), Some(2), "{trace:?}");
}

#[test]
fn any_list_and_all_list_short_circuit_and_report_errors() {
    let source = r#"fn even(x: Int) -> Bool:
    return x % 2 == 0

fn positive(x: Int) -> Bool:
    return x > 0

fn main() -> Unit:
    print(any_list([1, 3, 4], even))
    print(any_list([1, 3, 5], even))
    print(all_list([1, 2, 3], positive))
    print(all_list([1, -2, 3], positive))
    let none: List[Int] = []
    print(any_list(none, even))
    print(all_list(none, even))
    let f = positive
    print(all_list([4, 5], f))
"#;
    assert_eq!(run(source), "true\nfalse\ntrue\nfalse\nfalse\ntrue\ntrue\n");
    // A true answer for `any_list` stops before the failing item is reached.
    let stops = r#"fn probe(x: Int) -> Bool:
    return 10 / x > 1

fn main() -> Unit:
    print(any_list([2, 0], probe))
    print(all_list([2, 0], probe))
"#;
    let (code, _, trace) = expect_runtime_error(stops);
    assert_eq!(code, "R_DIV_ZERO");
    assert_eq!(trace.first().map(|(line, _)| *line), Some(2), "{trace:?}");
    let any_stops = r#"fn probe(x: Int) -> Bool:
    return 10 / x > 1

fn main() -> Unit:
    print(any_list([2, 0], probe))
"#;
    assert_eq!(run(any_stops), "true\n");
}

#[test]
fn the_higher_order_builtins_reject_a_function_of_the_wrong_shape() {
    let take_two = "fn add(a: Int, b: Int) -> Int:\n    return a + b\n\nfn text_of(x: Int) -> Text:\n    return int_to_text(x)\n\n";
    for call in [
        "map_list([1], add)",
        "filter_list([1], text_of)",
        "any_list([1], text_of)",
        "all_list([\"a\"], text_of)",
        "fold_list([1], 0, text_of)",
        "fold_list([1], \"x\", add)",
        "map_list(3, text_of)",
        "map_list([1], 3)",
    ] {
        let code = check_error_code(&format!(
            "{take_two}fn main() -> Unit:\n    print({call})\n"
        ));
        assert_eq!(code, "E_TYPE_ARGUMENT", "{call}");
    }
    assert_eq!(
        check_error_code(&format!(
            "{take_two}fn main() -> Unit:\n    print(map_list([1]))\n"
        )),
        "E_CALL_ARITY"
    );
}

// ---- Machine code on and off ----

const NATIVE_SOURCE: &str = r#"fn double(x: Int) -> Int:
    return x * 2

fn add(total: Int, x: Int) -> Int:
    return total + x

fn big(x: Int) -> Bool:
    return x > 4

fn apply_twice(f: fn(Int) -> Int, x: Int) -> Int:
    return f(f(x))

fn plain_loop(n: Int) -> Int:
    var i = 0
    var total = 0
    while i < n:
        set total = total + i
        set i = i + 1
    return total

fn via_values(n: Int) -> Int:
    var total = 0
    var i = 0
    while i < n:
        let f = double
        set total = total + apply_twice(f, i)
        set i = i + 1
    return total

fn main() -> Unit:
    print(plain_loop(1000))
    print(via_values(100))
    print(fold_list(map_list([1, 2, 3, 4, 5], double), 0, add))
    print(filter_list([1, 2, 3, 4, 5, 6, 7], big))
    print(any_list([1, 2], big))
    print(all_list([5, 6], big))
"#;

#[cfg(feature = "jit")]
#[test]
fn programs_with_function_values_give_identical_output_with_machine_code_on_and_off() {
    let artifact = compile("function-values-native.gu", NATIVE_SOURCE).unwrap();
    let mut native = Runtime::new()
        .load(artifact.clone(), policy())
        .expect("native runtime loads");
    let mut vm = Runtime::vm_only()
        .load(artifact, policy())
        .expect("VM runtime loads");
    native.invoke("main", vec![]).expect("native run");
    vm.invoke("main", vec![]).expect("VM run");
    let output = native.take_output();
    assert_eq!(output, vm.take_output());
    assert_eq!(output, "499500\n19800\n30\n[5, 6, 7]\nfalse\ntrue\n");
    // A function that calls a function value compiles, and so does one that makes a function
    // value in a loop (`via_values`); `main` prints lists, so it stays in the interpreter.
    let compiled = native.native_function_names();
    for name in ["apply_twice", "via_values"] {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "`{name}` uses function values and compiles: {compiled:?}"
        );
    }
    assert!(
        !compiled.iter().any(|compiled| compiled == "main"),
        "`main` prints lists and must not be compiled: {compiled:?}"
    );
    assert_eq!(native.native_deoptimizations(), 0);
}

#[test]
fn an_error_inside_a_function_value_is_the_same_with_machine_code_on_and_off() {
    let source = "fn reciprocal(x: Int) -> Int:\n    return 100 / x\n\nfn main() -> Unit:\n    print(map_list([5, 0], reciprocal))\n";
    let artifact = compile("function-values-native.gu", source).unwrap();
    let on = run_artifact(artifact.clone(), policy(), Runtime::new()).unwrap_err();
    let off = run_artifact(artifact, policy(), Runtime::vm_only()).unwrap_err();
    // Code, message and spans (callee first) are the same with machine code on and off.
    assert_eq!(on, off);
    assert_eq!(on.0, "R_DIV_ZERO");
}

#[test]
fn a_format_66_artifact_with_function_values_still_loads_and_runs_at_format_67() {
    let source = format!("{DOUBLE}fn main() -> Unit:\n    let f = double\n    print(f(21))\n");
    let mut artifact = compile("function-values.gu", &source).unwrap();
    artifact.format_version = FORMAT_FUNCTION_VALUES;
    let bytes = artifact.to_bytes().expect("format 66 can still be written");
    let reread = Artifact::from_bytes(&bytes).expect("format 66 can still be read");
    assert_eq!(reread.format_version, FORMAT_FUNCTION_VALUES);
    let out = run_artifact(reread, policy(), Runtime::vm_only()).unwrap();
    assert_eq!(out, "42\n");
}

// Higher-order operations over a list enter machine code once per operation when the target has
// machine code and scalar types. Every program here must give the same result, error, message and
// trace with machine code on and off.

struct Both {
    native: RunResult,
    vm: RunResult,
    native_calls: usize,
}

fn both_with(source: &str, policy: HostPolicy) -> Both {
    let artifact = compile("batch.gu", source)
        .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
    let mut instance = Runtime::new()
        .load(artifact.clone(), policy.clone())
        .expect("native runtime loads");
    let native = match instance.invoke("main", vec![]) {
        Ok(_) => Ok(instance.take_output()),
        Err(error) => Err((
            error.code.to_string(),
            error.message,
            error
                .trace
                .iter()
                .map(|span| (span.line, span.column))
                .collect(),
        )),
    };
    let native_calls = instance.native_calls();
    let vm = run_artifact(artifact, policy, Runtime::vm_only());
    Both {
        native,
        vm,
        native_calls,
    }
}

fn both(source: &str) -> Both {
    both_with(source, policy())
}

fn same(source: &str) -> String {
    let result = both(source);
    assert_eq!(result.native, result.vm);
    result
        .native
        .unwrap_or_else(|(code, message, _)| panic!("{code}: {message}"))
}

const BATCH_PREAMBLE: &str = "fn sq(x: Int) -> Int:\n    return x * x\n\nfn odd(x: Int) -> Bool:\n    return x % 2 == 1\n\nfn add(a: Int, b: Int) -> Int:\n    return a + b\n\nfn big(x: Int) -> Bool:\n    return x > 3\n\nfn build(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    return xs\n\n";

#[cfg(feature = "jit")]
#[test]
fn batched_map_filter_fold_any_all_match_the_vm_for_named_functions_and_literals() {
    let source = format!(
        "{BATCH_PREAMBLE}fn main() -> Unit:\n    let xs = build(40)\n    let k = 3\n    let flag = true\n    print(map_list(xs, sq))\n    print(map_list(xs, fn(x: Int) -> Int: x * 2))\n    print(map_list(xs, fn(x: Int) -> Int: x * k))\n    print(filter_list(xs, odd))\n    print(filter_list(xs, fn(x: Int) -> Bool: x > k and flag))\n    print(fold_list(xs, 0, add))\n    print(fold_list(xs, 100, fn(a: Int, b: Int) -> Int: a + b * k))\n    print(any_list(xs, big))\n    print(any_list(xs, fn(x: Int) -> Bool: x > 1000))\n    print(all_list(xs, fn(x: Int) -> Bool: x >= 0))\n    print(all_list(xs, fn(x: Int) -> Bool: x < k))\n"
    );
    let result = both(&source);
    assert_eq!(result.native, result.vm);
    result.native.expect("runs");
    assert!(result.native_calls > 0);
}

#[test]
fn batched_operations_handle_float_and_bool_elements() {
    let source = "fn main() -> Unit:\n    let scale = 0.5\n    let fs = [1.0, 2.5, 4.0]\n    print(map_list(fs, fn(x: Float64) -> Float64: x * scale))\n    print(filter_list(fs, fn(x: Float64) -> Bool: x > scale + 1.0))\n    print(fold_list(fs, 0.0, fn(a: Float64, b: Float64) -> Float64: a + b))\n    let bs = [true, false, true]\n    print(map_list(bs, fn(b: Bool) -> Bool: not b))\n    print(any_list(bs, fn(b: Bool) -> Bool: b))\n";
    let out = same(source);
    assert!(out.contains("0.5"));
}

#[test]
fn an_empty_list_gives_the_same_result_for_every_operation() {
    let source = format!(
        "{BATCH_PREAMBLE}fn main() -> Unit:\n    let xs: List[Int] = []\n    print(map_list(xs, sq))\n    print(filter_list(xs, odd))\n    print(fold_list(xs, 7, add))\n    print(any_list(xs, odd))\n    print(all_list(xs, odd))\n"
    );
    assert_eq!(same(&source), "[]\n[]\n7\nfalse\ntrue\n");
}

#[test]
fn an_int_overflow_inside_the_function_gives_the_exact_vm_result() {
    // 3037000500 squared passes 64 bits: the machine code gives up on that element and the VM
    // finishes it with an exact integer; the neighbours stay on the fast path.
    let source = format!(
        "{BATCH_PREAMBLE}fn main() -> Unit:\n    let xs = [2, 3037000500, 3]\n    let ys = map_list(xs, sq)\n    print(ys)\n    print(fold_list(ys, 0, add))\n    print(fold_list(xs, 1, fn(a: Int, b: Int) -> Int: a * b * b))\n    print(filter_list(map_list(xs, fn(x: Int) -> Int: x * x * x), fn(x: Int) -> Bool: x > 100))\n"
    );
    let out = same(&source);
    assert!(out.contains("9223372037000250000"), "{out}");
}

#[test]
fn an_error_inside_the_function_keeps_its_message_and_trace() {
    let source = "fn recip(x: Int) -> Int:\n    return 100 / x\n\nfn main() -> Unit:\n    let k = 1\n    print(map_list([5, 0, 2], fn(x: Int) -> Int: recip(x) + k))\n";
    let result = both(source);
    assert_eq!(result.native, result.vm);
    let (code, _, trace) = result.native.unwrap_err();
    assert_eq!(code, "R_DIV_ZERO");
    assert!(!trace.is_empty());
    for operation in [
        "fold_list([1, 0], 0, fn(a: Int, b: Int) -> Int: a + 10 / b)",
        "filter_list([1, 0], fn(x: Int) -> Bool: 10 / x > 1)",
        "any_list([1, 0], fn(x: Int) -> Bool: 10 / x < 1)",
        "all_list([1, 0], fn(x: Int) -> Bool: 10 / x > 1)",
    ] {
        let result = both(&format!("fn main() -> Unit:\n    print({operation})\n"));
        assert_eq!(result.native, result.vm, "{operation}");
        assert_eq!(result.native.unwrap_err().0, "R_DIV_ZERO");
    }
}

#[test]
fn try_map_list_turns_failing_items_into_per_item_errors_identically() {
    let source = "fn main() -> Unit:\n    let k = 100\n    let rs = try_map_list([5, 0, 2, 0], fn(x: Int) -> Int: k / x)\n    print(len(rs))\n    print(rs)\n";
    let result = both(source);
    assert_eq!(result.native, result.vm);
    let out = result.native.expect("runs");
    assert!(out.contains("R_DIV_ZERO"), "{out}");
}

#[test]
fn the_allocation_limit_is_charged_the_same_with_and_without_batching() {
    let source = format!(
        "{BATCH_PREAMBLE}fn main() -> Unit:\n    let xs = build(2000)\n    print(len(map_list(xs, sq)))\n"
    );
    for limit in [2_000_000, 1_000_000, 200_000, 60_000, 30_000, 16_000, 8_000] {
        let result = both_with(
            &source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "limit {limit}");
    }
}

#[test]
fn a_cancelled_run_stops_the_same_way_with_machine_code_on_and_off() {
    use guion_runtime::CancellationToken;
    let source =
        format!("{BATCH_PREAMBLE}fn main() -> Unit:\n    print(len(map_list(build(1000), sq)))\n");
    let artifact = compile("batch.gu", &source).unwrap();
    let mut results = Vec::new();
    for runtime in [Runtime::new(), Runtime::vm_only()] {
        let mut instance = runtime.load(artifact.clone(), policy()).unwrap();
        let token = CancellationToken::new();
        token.cancel();
        results.push(
            instance
                .invoke_with_cancellation("main", vec![], token)
                .map(|_| ())
                .map_err(|error| (error.code.to_string(), error.message)),
        );
    }
    assert_eq!(
        results[0].clone().unwrap_err().0,
        results[1].clone().unwrap_err().0
    );
    assert_eq!(results[0].clone().unwrap_err().0, "R_CANCELLED");
}

#[test]
fn a_function_that_prints_keeps_its_output_order_under_batching() {
    let source = "fn loud(x: Int) -> Int:\n    print(x)\n    return x + 1\n\nfn main() -> Unit:\n    print(map_list([1, 2, 3], loud))\n    print(fold_list([1, 2], 0, fn(a: Int, b: Int) -> Int: a + loud(b)))\n";
    assert_eq!(same(source), "1\n2\n3\n[2, 3, 4]\n1\n2\n5\n");
}

#[test]
fn a_function_that_prints_and_then_overflows_replays_without_repeating_output() {
    let source = "fn loud(x: Int) -> Int:\n    print(x)\n    return x * x\n\nfn main() -> Unit:\n    print(map_list([2, 3037000500, 3], loud))\n";
    let out = same(source);
    assert!(out.starts_with("2\n3037000500\n3\n["), "{out}");
}

#[cfg(feature = "jit")]
#[test]
fn the_output_limit_is_checked_against_output_a_vm_fallback_printed_mid_batch() {
    // Element two overflows 64 bits, so the VM finishes it and prints 3037000500 itself. The
    // elements after it run in machine code and must count those bytes against the output
    // limit, so the limit trips at the same element as in the VM, before the later division
    // by zero would be reached.
    let source = "fn noisy(x: Int) -> Int:\n    print(x)\n    return x * x / (x - 5)\n\nfn main() -> Unit:\n    print(map_list([2, 3037000500, 3, 4, 5, 6], noisy))\n";
    let mut limit_errors = 0;
    for limit in 1..=24 {
        let result = both_with(
            source,
            HostPolicy {
                output_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "limit {limit}");
        if matches!(&result.vm, Err((code, _, _)) if code == "R_OUTPUT_LIMIT") {
            limit_errors += 1;
        }
    }
    assert!(limit_errors > 10);
    assert!(both(source).native_calls > 0);
}

// ---- Function values inside machine code ----

/// Runs `source` with machine code on and off, checks the two agree, and returns the output and
/// the names of the functions that had machine code.
fn same_compiled(source: &str) -> (String, Vec<String>) {
    let artifact = compile("native-fn.gu", source)
        .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
    let mut instance = Runtime::new()
        .load(artifact.clone(), policy())
        .expect("native runtime loads");
    instance.invoke("main", vec![]).expect("native run");
    let output = instance.take_output();
    let names = instance.native_function_names();
    let mut vm = Runtime::vm_only().load(artifact, policy()).unwrap();
    vm.invoke("main", vec![]).expect("VM run");
    assert_eq!(output, vm.take_output());
    (output, names)
}

fn assert_compiled(names: &[String], expected: &[&str]) {
    for name in expected {
        assert!(
            names.iter().any(|candidate| candidate == name),
            "`{name}` should have machine code: {names:?}"
        );
    }
}

#[cfg(feature = "jit")]
#[test]
fn a_local_function_value_called_in_a_loop_is_machine_code_with_and_without_captures() {
    let source = "fn main() -> Unit:\n    let k = 5\n    let f = fn(x: Int) -> Int: x * 3 + k\n    let g = fn(x: Int) -> Int: x + 1\n    var total = 0\n    var i = 0\n    while i < 3000:\n        set total = (total + f(i) + g(i)) % 1000003\n        set i = i + 1\n    print(total)\n";
    let (out, names) = same_compiled(source);
    assert_compiled(&names, &["main", "lambda@3:13#0", "lambda@4:13#1"]);
    assert_eq!(out.trim().parse::<i64>().unwrap(), {
        let mut total = 0_i64;
        for i in 0..3000 {
            total = (total + i * 3 + 5 + i + 1) % 1_000_003;
        }
        total
    });
}

#[cfg(feature = "jit")]
#[test]
fn a_function_value_passed_as_a_parameter_and_called_is_machine_code() {
    let source = "fn apply(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(f(x))\n\nfn run(n: Int, k: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + apply(fn(x: Int) -> Int: x * 2 + k, i)\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(run(10, 3))\n";
    let (out, names) = same_compiled(source);
    assert_compiled(&names, &["apply"]);
    assert_eq!(
        out,
        "225\n".replace("225", &{
            let mut total = 0;
            for i in 0..10 {
                total += (i * 2 + 3) * 2 + 3;
            }
            total.to_string()
        })
    );
}

#[cfg(feature = "jit")]
#[test]
fn a_returned_function_value_round_trips_through_the_bridge() {
    let source = "fn make(k: Int, flag: Bool, scale: Float64) -> fn(Int) -> Int:\n    if flag:\n        return fn(x: Int) -> Int: x + k\n    return fn(x: Int) -> Int: x * k\n\nfn main() -> Unit:\n    let a = make(4, true, 1.5)\n    let b = make(4, false, 1.5)\n    print(a(10))\n    print(b(10))\n";
    let (out, names) = same_compiled(source);
    assert_compiled(&names, &["make"]);
    assert_eq!(out, "14\n40\n");
}

#[cfg(feature = "jit")]
#[test]
fn captured_ints_floats_and_bools_reach_the_callee() {
    let source = "fn main() -> Unit:\n    let n = 7\n    let s = 0.5\n    let up = true\n    let f = fn(x: Float64) -> Float64: x * s + 1.0\n    let g = fn(i: Int) -> Bool: up and i > n\n    var acc = 0.0\n    var j = 0\n    while j < 20:\n        set acc = acc + f(1.0)\n        if g(j):\n            set j = j + 2\n        else:\n            set j = j + 1\n    print(acc)\n    print(j)\n";
    let (_, names) = same_compiled(source);
    assert_compiled(&names, &["main"]);
}

#[cfg(feature = "jit")]
#[test]
fn an_overflow_in_the_callee_gives_the_exact_result_through_a_function_value() {
    let source = "fn main() -> Unit:\n    let f = fn(x: Int) -> Int: x * x\n    var total = 0\n    var x = 3037000490\n    var i = 0\n    while i < 30:\n        set total = total + f(x)\n        set x = x + 1\n        set i = i + 1\n    print(total)\n";
    let (out, names) = same_compiled(source);
    assert_compiled(&names, &["main", "lambda@2:13#0"]);
    assert!(out.trim().len() > 19, "{out}");
}

#[test]
fn an_error_through_a_function_value_keeps_its_code_message_and_trace() {
    let source = "fn main() -> Unit:\n    let k = 100\n    let f = fn(x: Int) -> Int: k / x\n    var i = 3\n    var total = 0\n    while i >= 0:\n        set total = total + f(i)\n        set i = i - 1\n    print(total)\n";
    let result = both(source);
    assert_eq!(result.native, result.vm);
    let (code, _, trace) = result.native.unwrap_err();
    assert_eq!(code, "R_DIV_ZERO");
    assert!(trace.len() >= 2);
}

#[cfg(feature = "jit")]
#[test]
fn a_deopt_in_the_middle_of_a_function_value_loop_finishes_in_the_vm() {
    // The product leaves 64 bits halfway through the loop; the rest runs in the interpreter.
    let source = "fn main() -> Unit:\n    let f = fn(a: Int, b: Int) -> Int: a * b\n    var acc = 1\n    var i = 1\n    while i < 40:\n        set acc = f(acc, i + 1)\n        set i = i + 1\n    print(acc)\n";
    let (out, names) = same_compiled(source);
    assert_compiled(&names, &["main"]);
    assert_eq!(
        out.trim(),
        "815915283247897734345611269596115894272000000000"
    );
}

#[test]
fn the_allocation_limit_through_function_values_matches_the_vm() {
    let source = "fn main() -> Unit:\n    let f = fn(a: Text, b: Int) -> Text: a + \"ab\"\n    var s = \"\"\n    var i = 0\n    while i < 400:\n        set s = f(s, i)\n        set i = i + 1\n    print(len(s))\n";
    for limit in [4_000_000, 400_000, 100_000, 40_000, 10_000, 4_000] {
        let result = both_with(
            source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "limit {limit}");
    }
}

#[test]
fn a_cancelled_run_through_function_values_stops_like_the_vm() {
    use guion_runtime::CancellationToken;
    let source = "fn main() -> Unit:\n    let f = fn(x: Int) -> Int: x + 1\n    var i = 0\n    while i < 100000000:\n        set i = f(i)\n    print(i)\n";
    let artifact = compile("cancel.gu", source).unwrap();
    let mut results = Vec::new();
    for runtime in [Runtime::new(), Runtime::vm_only()] {
        let mut instance = runtime.load(artifact.clone(), policy()).unwrap();
        let token = CancellationToken::new();
        token.cancel();
        results.push(
            instance
                .invoke_with_cancellation("main", vec![], token)
                .map(|_| ())
                .map_err(|error| (error.code.to_string(), error.message)),
        );
    }
    assert_eq!(
        results[0].clone().unwrap_err().0,
        results[1].clone().unwrap_err().0
    );
    assert_eq!(results[0].clone().unwrap_err().0, "R_CANCELLED");
}

#[test]
fn a_target_without_machine_code_is_called_through_the_vm_with_the_right_answer() {
    // `slow` holds its list in a second local, which keeps it in the interpreter.
    let source = "fn slow(x: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < x:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    let ys = xs\n    set xs = list_push(xs, 1)\n    return len(ys)\n\nfn main() -> Unit:\n    let f = slow\n    var total = 0\n    var i = 0\n    while i < 50:\n        set total = total + f(i)\n        set i = i + 1\n    print(total)\n";
    let (out, names) = same_compiled(source);
    assert!(!names.iter().any(|name| name == "slow"), "{names:?}");
    assert_eq!(out, "1225\n");
}

#[test]
fn higher_order_operations_in_a_function_with_function_values_match_the_vm() {
    let source = format!(
        "{BATCH_PREAMBLE}fn work(xs: List[Int], k: Int) -> Int:\n    let ys = map_list(xs, fn(x: Int) -> Int: x * k)\n    let zs = filter_list(ys, fn(x: Int) -> Bool: x % 2 == 0)\n    let total = fold_list(zs, 0, add)\n    if any_list(zs, big) and all_list(xs, fn(x: Int) -> Bool: x >= 0):\n        return total\n    return 0 - total\n\nfn main() -> Unit:\n    print(work(build(20), 3))\n    print(try_map_list([5, 0, 2], fn(x: Int) -> Int: 10 / x))\n"
    );
    let result = both(&source);
    assert_eq!(result.native, result.vm);
    result.native.expect("runs");
}

// ---- Higher-order operations inside machine code ----

#[cfg(feature = "jit")]
#[test]
fn a_function_with_map_and_fold_is_machine_code() {
    let source = "fn f(xs: List[Int], k: Int) -> Int:\n    let ys = map_list(xs, fn(x: Int) -> Int: x * x + k)\n    return fold_list(ys, 0, fn(a: Int, b: Int) -> Int: a + b)\n\nfn main() -> Unit:\n    var total = 0\n    var i = 0\n    while i < 50:\n        set total = total + f([1, 2, 3, i], i)\n        set i = i + 1\n    print(total)\n";
    let (out, names) = same_compiled(source);
    assert_compiled(&names, &["f"]);
    let mut total = 0_i64;
    for i in 0..50 {
        total += [1, 2, 3, i].iter().map(|x| x * x + i).sum::<i64>();
    }
    assert_eq!(out.trim(), total.to_string());
}

const NATIVE_HO_PREAMBLE: &str = "fn sq(x: Int) -> Int:\n    return x * x\n\nfn odd(x: Int) -> Bool:\n    return x % 2 == 1\n\nfn add(a: Int, b: Int) -> Int:\n    return a + b\n\nfn big(x: Int) -> Bool:\n    return x > 3\n\n";

#[cfg(feature = "jit")]
#[test]
fn every_kind_inside_a_native_function_matches_the_vm() {
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn work(xs: List[Int], k: Int) -> Int:\n    let a = map_list(xs, sq)\n    let b = map_list(xs, fn(x: Int) -> Int: x + k)\n    let c = filter_list(a, odd)\n    let d = filter_list(b, fn(x: Int) -> Bool: x > k)\n    let e = fold_list(c, 0, add)\n    let f = fold_list(d, k, fn(p: Int, q: Int) -> Int: p + q * k)\n    let t = try_map_list(xs, fn(x: Int) -> Int: 100 / (x - 2))\n    var score = 0\n    if any_list(xs, big):\n        set score = score + 1\n    if any_list(xs, fn(x: Int) -> Bool: x > k + 100):\n        set score = score + 10\n    if all_list(xs, fn(x: Int) -> Bool: x >= 0):\n        set score = score + 100\n    if all_list(b, odd):\n        set score = score + 1000\n    return e + f + score + len(t) * 10000 + len(a) + len(d)\n\nfn main() -> Unit:\n    var total = 0\n    var i = 0\n    while i < 40:\n        set total = total + work([1, 2, 3, 4, i], i)\n        set i = i + 1\n    print(total)\n    print(work([], 3))\n"
    );
    let result = both(&source);
    assert_eq!(result.native, result.vm);
    result.native.expect("runs");
    let (_, names) = same_compiled(&source);
    assert_compiled(&names, &["work"]);
}

#[cfg(feature = "jit")]
#[test]
fn each_kind_alone_is_machine_code_with_named_captured_and_plain_functions() {
    let kinds = [
        "len(map_list(xs, sq)) + fold_list(map_list(xs, sq), 0, add)",
        "fold_list(map_list(xs, fn(x: Int) -> Int: x * k), 0, add)",
        "fold_list(map_list(xs, fn(x: Int) -> Int: x * 2), 1, fn(a: Int, b: Int) -> Int: a + b)",
        "fold_list(filter_list(xs, odd), 0, add)",
        "fold_list(filter_list(xs, fn(x: Int) -> Bool: x > k), 0, add)",
        "fold_list(xs, k, fn(a: Int, b: Int) -> Int: a * 2 + b + k)",
        "choose_int(any_list(xs, big))",
        "choose_int(any_list(xs, fn(x: Int) -> Bool: x == k))",
        "choose_int(all_list(xs, odd))",
        "choose_int(all_list(xs, fn(x: Int) -> Bool: x < k + 100))",
        "len(try_map_list(xs, fn(x: Int) -> Int: x + k))",
        "len(try_map_list(xs, sq))",
    ];
    for expression in kinds {
        let source = format!(
            "{NATIVE_HO_PREAMBLE}fn choose_int(flag: Bool) -> Int:\n    if flag:\n        return 1\n    return 0\n\nfn work(xs: List[Int], k: Int) -> Int:\n    return {expression}\n\nfn main() -> Unit:\n    var total = 0\n    var i = 0\n    while i < 30:\n        set total = total + work([i, 3, 4, 5], 2 + i % 3)\n        set i = i + 1\n    print(total)\n"
        );
        let result = both(&source);
        assert_eq!(result.native, result.vm, "{expression}");
        result.native.clone().expect("runs");
        let (_, names) = same_compiled(&source);
        assert_compiled(&names, &["work"]);
    }
}

/// The number of times machine code gave a run back to the interpreter.
fn native_deopts(source: &str) -> usize {
    let artifact = compile("native-deopt.gu", source)
        .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
    let mut instance = Runtime::new().load(artifact, policy()).unwrap();
    let _ = instance.invoke("main", vec![]);
    instance.native_deoptimizations()
}

#[test]
fn the_helper_runs_the_elements_without_giving_the_function_back() {
    let source = "fn f(xs: List[Int], k: Int) -> Int:\n    let ys = map_list(xs, fn(x: Int) -> Int: x * x + k)\n    return fold_list(ys, 0, fn(a: Int, b: Int) -> Int: a + b)\n\nfn main() -> Unit:\n    var total = 0\n    var i = 0\n    while i < 50:\n        set total = total + f([1, 2, 3, i], i)\n        set i = i + 1\n    print(total)\n";
    assert_eq!(native_deopts(source), 0);
}

#[cfg(feature = "jit")]
#[test]
fn float_and_bool_lists_run_in_machine_code() {
    let source = "fn fl(xs: List[Float64], s: Float64) -> Float64:\n    let ys = map_list(xs, fn(x: Float64) -> Float64: x * s + 1.0)\n    let zs = filter_list(ys, fn(x: Float64) -> Bool: x > s)\n    return fold_list(zs, 0.5, fn(a: Float64, b: Float64) -> Float64: a + b)\n\nfn bl(xs: List[Bool], flip: Bool) -> Int:\n    let ys = map_list(xs, fn(b: Bool) -> Bool: b != flip)\n    var n = 0\n    if any_list(ys, fn(b: Bool) -> Bool: b):\n        set n = n + 1\n    if all_list(ys, fn(b: Bool) -> Bool: b):\n        set n = n + 2\n    return n + len(filter_list(xs, fn(b: Bool) -> Bool: b == flip))\n\nfn bf(xs: List[Bool]) -> Bool:\n    return fold_list(xs, false, fn(a: Bool, b: Bool) -> Bool: a or b)\n\nfn main() -> Unit:\n    print(fl([1.0, 2.5, 4.0], 0.5))\n    print(fl([], 0.5))\n    print(bl([true, false, true], true))\n    print(bl([], false))\n    print(bf([false, true]))\n    var acc = 0.0\n    var i = 0\n    while i < 20:\n        set acc = acc + fl([1.5, 2.0, 0.25 + 1.0], 1.5)\n        set i = i + 1\n    print(acc)\n";
    let (_, names) = same_compiled(source);
    assert_compiled(&names, &["fl", "bl", "bf"]);
    assert_eq!(native_deopts(source), 0);
}

#[cfg(feature = "jit")]
#[test]
fn an_empty_list_in_a_native_function_matches_the_vm() {
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn work(xs: List[Int]) -> Int:\n    let a = map_list(xs, sq)\n    let b = filter_list(a, odd)\n    var n = fold_list(b, 7, add) + len(a) + len(b)\n    if any_list(xs, odd):\n        set n = n + 100\n    if all_list(xs, odd):\n        set n = n + 1000\n    return n + len(try_map_list(xs, sq))\n\nfn main() -> Unit:\n    let xs: List[Int] = []\n    print(work(xs))\n"
    );
    assert_eq!(same(&source), "1007\n");
    let (_, names) = same_compiled(&source);
    assert_compiled(&names, &["work"]);
}

#[cfg(feature = "jit")]
#[test]
fn an_overflow_in_the_middle_of_the_list_gives_the_exact_result_in_a_native_function() {
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn work(xs: List[Int]) -> Int:\n    let ys = map_list(xs, sq)\n    return fold_list(ys, 0, add)\n\nfn total(xs: List[Int]) -> Int:\n    return fold_list(xs, 1, fn(a: Int, b: Int) -> Int: a * b * b)\n\nfn main() -> Unit:\n    print(work([2, 3037000500, 3]))\n    print(total([2, 3037000500, 3]))\n    print(work([2, 3, 4]))\n"
    );
    let out = same(&source);
    assert!(out.contains("9223372037000250013"), "{out}");
    let (_, names) = same_compiled(&source);
    assert_compiled(&names, &["work", "total"]);
}

#[cfg(feature = "jit")]
#[test]
fn an_error_inside_a_native_higher_order_operation_keeps_its_trace_through_native_callers() {
    let source = "fn recip(x: Int) -> Int:\n    return 100 / x\n\nfn inner(xs: List[Int], k: Int) -> Int:\n    return fold_list(map_list(xs, fn(x: Int) -> Int: recip(x) + k), 0, fn(a: Int, b: Int) -> Int: a + b)\n\nfn middle(xs: List[Int]) -> Int:\n    return inner(xs, 1) + 1\n\nfn main() -> Unit:\n    print(middle([5, 0, 2]))\n";
    let result = both(source);
    assert_eq!(result.native, result.vm);
    let (code, _, trace) = result.native.unwrap_err();
    assert_eq!(code, "R_DIV_ZERO");
    assert!(trace.len() >= 4, "{trace:?}");
    let (_, names) = {
        let artifact = compile("trace.gu", source).unwrap();
        let mut instance = Runtime::new().load(artifact, policy()).unwrap();
        let _ = instance.invoke("main", vec![]);
        ((), instance.native_function_names())
    };
    assert_compiled(&names, &["inner", "middle"]);
    for body in [
        "return len(filter_list([1, 0], fn(x: Int) -> Bool: 10 / x > 1)) + k",
        "if any_list([1, 0], fn(x: Int) -> Bool: 10 / x < 1):\n        return k\n    return 0",
        "if all_list([1, 0], fn(x: Int) -> Bool: 10 / x > 1):\n        return k\n    return 0",
        "return len(try_map_list([1, 0, 5], fn(x: Int) -> Int: 10 / x)) + k",
        "return fold_list([1, 0], k, fn(a: Int, b: Int) -> Int: a + 10 / b)",
    ] {
        let source = format!(
            "fn work(k: Int) -> Int:\n    {body}\n\nfn main() -> Unit:\n    print(work(1))\n"
        );
        let result = both(&source);
        assert_eq!(result.native, result.vm, "{body}");
    }
}

#[test]
fn a_try_map_item_error_inside_a_native_function_keeps_its_task_error() {
    let source = "fn work(xs: List[Int]) -> Int:\n    let rs = try_map_list(xs, fn(x: Int) -> Int: 100 / x)\n    var ok = 0\n    for r in rs:\n        if is_ok(r):\n            set ok = ok + 1\n    return ok\n\nfn main() -> Unit:\n    print(work([5, 0, 2, 0]))\n    let rs = try_map_list([5, 0], fn(x: Int) -> Int: 100 / x)\n    print(rs)\n";
    let result = both(source);
    assert_eq!(result.native, result.vm);
    result.native.expect("runs");
}

#[test]
fn a_printing_function_is_left_to_the_interpreter_and_prints_once() {
    // The operation prints from its elements, so the helper declines before running one: the
    // interpreter runs the whole instruction and every line appears once, in order.
    let source = "fn noisy(x: Int) -> Int:\n    print(x)\n    return x * x\n\nfn work(xs: List[Int], k: Int) -> Int:\n    print(k)\n    let ys = map_list(xs, noisy)\n    print(k + 1)\n    return fold_list(ys, 0, fn(a: Int, b: Int) -> Int: a + b)\n\nfn main() -> Unit:\n    print(work([3, 4, 5], 9))\n    print(work([6], 8))\n";
    let result = both(source);
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap(), "9\n3\n4\n5\n10\n50\n8\n6\n9\n36\n");
    // A function that prints after the operation fell back also prints each line once.
    let source = "fn noisy(x: Int) -> Int:\n    print(x)\n    return x * x / (x - 4)\n\nfn work(xs: List[Int]) -> Int:\n    let ys = map_list(xs, noisy)\n    return len(ys)\n\nfn main() -> Unit:\n    print(work([3, 4, 5]))\n";
    let result = both(source);
    assert_eq!(result.native, result.vm);
    assert!(result.native.unwrap_err().2.len() >= 2);
}

#[test]
fn allocation_and_step_limits_in_native_higher_order_operations_match_the_vm() {
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn work(xs: List[Int], k: Int) -> Int:\n    let ys = map_list(xs, fn(x: Int) -> Int: x * x + k)\n    let zs = filter_list(ys, odd)\n    return fold_list(zs, 0, add) + len(ys)\n\nfn main() -> Unit:\n    var xs: List[Int] = []\n    var i = 0\n    while i < 300:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    var total = 0\n    var round = 0\n    while round < 6:\n        set total = total + work(xs, round)\n        set round = round + 1\n    print(total)\n"
    );
    for limit in [
        4_000_000, 400_000, 60_000, 30_000, 20_000, 12_000, 8_000, 5_000, 3_000,
    ] {
        let result = both_with(
            &source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
    let mut stopped = 0;
    for limit in (200..9_000).step_by(137) {
        let result = both_with(
            &source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
        if result.vm.is_err() {
            stopped += 1;
        }
    }
    assert!(stopped > 10);
}

#[test]
fn a_cancelled_native_higher_order_operation_stops_like_the_vm() {
    use guion_runtime::CancellationToken;
    // Pre-cancelled, and cancelled from another thread while the elements run.
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn work(xs: List[Int], k: Int) -> Int:\n    return fold_list(map_list(xs, fn(x: Int) -> Int: x * x + k), 0, add)\n\nfn main() -> Unit:\n    let xs = list_range(0, 200000)\n    var total = 0\n    var i = 0\n    while i < 100000:\n        set total = total + work(xs, i)\n        set i = i + 1\n    print(total)\n"
    );
    let artifact = compile("cancel.gu", &source).unwrap();
    for early in [true, false] {
        let mut results = Vec::new();
        for runtime in [Runtime::new(), Runtime::vm_only()] {
            let mut instance = runtime
                .load(
                    artifact.clone(),
                    HostPolicy {
                        instruction_limit: u64::MAX / 4,
                        ..policy()
                    },
                )
                .unwrap();
            let token = CancellationToken::new();
            if early {
                token.cancel();
            } else {
                let remote = token.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(60));
                    remote.cancel();
                });
            }
            results.push(
                instance
                    .invoke_with_cancellation("main", vec![], token)
                    .map(|_| ())
                    .map_err(|error| error.code.to_string()),
            );
        }
        assert_eq!(results[0], Err("R_CANCELLED".to_owned()), "early {early}");
        assert_eq!(results[1], Err("R_CANCELLED".to_owned()), "early {early}");
    }
}

#[cfg(feature = "jit")]
#[test]
fn a_function_value_parameter_is_the_target_of_a_native_higher_order_operation() {
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn apply_all(xs: List[Int], f: fn(Int) -> Int, g: fn(Int, Int) -> Int) -> Int:\n    return fold_list(map_list(xs, f), 0, g)\n\nfn make(k: Int) -> fn(Int) -> Int:\n    return fn(x: Int) -> Int: x * k\n\nfn pick(flag: Bool) -> fn(Int, Int) -> Int:\n    if flag:\n        return add\n    return fn(a: Int, b: Int) -> Int: a * 2 + b\n\nfn main() -> Unit:\n    print(apply_all([1, 2, 3], sq, add))\n    print(apply_all([1, 2, 3], make(5), pick(true)))\n    print(apply_all([1, 2, 3], make(5), pick(false)))\n    var i = 0\n    var total = 0\n    while i < 30:\n        set total = total + apply_all([i, 2, 3], make(i), pick(i % 2 == 0))\n        set i = i + 1\n    print(total)\n"
    );
    let (_, names) = same_compiled(&source);
    assert_compiled(&names, &["apply_all"]);
    assert_eq!(native_deopts(&source), 0);
}

#[cfg(feature = "jit")]
#[test]
fn a_fold_inside_a_loop_is_machine_code_and_an_abandoned_run_gives_back_its_charges() {
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn work(xs: List[Int], n: Int) -> Int:\n    let g = fn(a: Int, b: Int) -> Int: a + b * n\n    var total = 0\n    var i = 0\n    while i < n:\n        set total = total + fold_list(xs, i, g)\n        set i = i + 1\n    return total\n\nfn blow(xs: List[Int]) -> Int:\n    let t = fold_list(map_list(xs, sq), 1, fn(a: Int, b: Int) -> Int: a * b + 1)\n    return t * t * t * t\n\nfn main() -> Unit:\n    print(work([1, 2, 3, 4], 100))\n    print(blow([3037000500, 2, 5]))\n    print(blow([30, 20, 5]))\n"
    );
    let (_, names) = same_compiled(&source);
    assert_compiled(&names, &["work", "blow"]);
    for limit in (300..6_000).step_by(97) {
        let result = both_with(
            &source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
    for limit in [100_000, 20_000, 6_000, 3_000, 1_500, 900] {
        let result = both_with(
            &source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
}

#[test]
fn step_limits_through_an_unresolved_function_value_call_match_the_vm() {
    // `slow` builds a list with `list_push`, so it has no machine code and the call through the
    // function value goes back to the interpreter.
    let source = "fn slow(x: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < x:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    return len(xs)\n\nfn main() -> Unit:\n    let f = slow\n    var total = 0\n    var i = 0\n    while i < 50:\n        set total = total + f(i)\n        set i = i + 1\n    print(total)\n";
    let mut stopped = 0;
    for limit in (50..3_000).step_by(61) {
        let result = both_with(
            source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
        if result.vm.is_err() {
            stopped += 1;
        }
    }
    assert!(stopped > 10);
}

// ---- Function values that capture nothing are words ----

#[cfg(feature = "jit")]
#[test]
fn making_a_named_function_value_in_a_loop_is_machine_code() {
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn twice(x: Int) -> Int:\n    return x * 2\n\nfn run(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let f = twice\n        let g = fn(x: Int) -> Int: x + 7\n        set total = total + f(i) + g(i) + fold_list([i, 1, 2], 0, add)\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(run(5000))\n"
    );
    let (out, names) = same_compiled(&source);
    assert_compiled(&names, &["run"]);
    let expected: i64 = (0..5000).map(|i| i * 2 + i + 7 + i + 3).sum();
    assert_eq!(out.trim(), expected.to_string());
    assert_eq!(native_deopts(&source), 0);
    // The step and allocation limits stop it where the interpreter stops.
    for limit in (300..4_000).step_by(211) {
        let result = both_with(
            &source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
    for limit in [100_000, 20_000, 6_000, 1_500, 600] {
        let result = both_with(
            &source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
}

#[cfg(feature = "jit")]
#[test]
fn a_plain_function_value_crosses_between_the_interpreter_and_machine_code_unchanged() {
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn pick(flag: Bool) -> fn(Int) -> Int:\n    if flag:\n        return sq\n    return fn(x: Int) -> Int: x + 100\n\nfn named(flag: Bool) -> fn(Int) -> Int:\n    let f = sq\n    if flag:\n        return f\n    return f\n\nfn pass_through(f: fn(Int) -> Int) -> fn(Int) -> Int:\n    return f\n\nfn call_it(f: fn(Int) -> Int, x: Int) -> Int:\n    return f(x) + f(x + 1)\n\nfn main() -> Unit:\n    let a = pick(true)\n    let b = pick(false)\n    let c = named(true)\n    let d = pass_through(a)\n    print(a(7))\n    print(b(7))\n    print(c(7))\n    print(d(7))\n    print(call_it(pass_through(c), 3))\n    print(call_it(sq, 4))\n    print(map_list([1, 2, 3], pass_through(sq)))\n    print(len(map_list([1, 2, 3], named(false))))\n"
    );
    let (out, names) = same_compiled(&source);
    assert_compiled(&names, &["pick", "named", "pass_through", "call_it"]);
    assert_eq!(out, "49\n107\n49\n49\n25\n41\n[1, 4, 9]\n3\n");
    assert_eq!(native_deopts(&source), 0);
}

// ---- The helper's declines, overflow and charges ----

#[test]
fn a_decline_that_will_recur_is_remembered_and_the_function_runs_in_the_interpreter() {
    // The target prints, so the helper declines on every call. After the first the function is
    // started in the interpreter, so the machine code is not entered and left 300 times.
    let source = "fn noisy(x: Int) -> Int:\n    if x == 99:\n        print(x)\n    return x * 2\n\nfn work(xs: List[Int]) -> Int:\n    let ys = map_list(xs, noisy)\n    return len(ys)\n\nfn main() -> Unit:\n    var total = 0\n    var i = 0\n    while i < 300:\n        set total = total + work([1, 2, 99])\n        set i = i + 1\n    print(total)\n";
    let result = both(source);
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap().lines().count(), 301);
    assert!(
        native_deopts(source) <= 3,
        "deopts: {}",
        native_deopts(source)
    );
    // A step limit and an allocation limit stop at the same place as in the interpreter.
    for limit in (300..4_000).step_by(211) {
        let result = both_with(
            source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
    for limit in [200_000, 20_000, 8_000, 3_000, 1_200] {
        let result = both_with(
            source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
}

#[cfg(feature = "jit")]
#[test]
fn a_factorial_fold_past_64_bits_resumes_the_interpreter_with_the_result() {
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn fact(xs: List[Int]) -> Int:\n    let r = fold_list(xs, 1, fn(a: Int, b: Int) -> Int: a * b)\n    return r + len(xs)\n\nfn grow(xs: List[Int]) -> Int:\n    let ys = map_list(xs, fn(x: Int) -> Int: x * x * x * x)\n    return fold_list(ys, 0, add)\n\nfn main() -> Unit:\n    var i = 0\n    var last = 0\n    while i < 40:\n        set last = fact([1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21 + i, 22, 23])\n        set i = i + 1\n    print(last)\n    print(fact([3, 4]))\n    print(grow([100000, 3, 4000000000]))\n    print(grow([2, 3]))\n"
    );
    let result = both(&source);
    assert_eq!(result.native, result.vm);
    let out = result.native.expect("runs");
    assert!(
        out.contains("256000000000000000100000000000000000081"),
        "{out}"
    );
    let (_, names) = same_compiled(&source);
    assert_compiled(&names, &["fact", "grow"]);
    // Steps and allocation, charged where the interpreter charges them.
    for limit in (200..12_000).step_by(131) {
        let result = both_with(
            &source,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
    for limit in [
        400_000, 60_000, 20_000, 9_000, 6_000, 4_000, 2_500, 1_500, 900,
    ] {
        let result = both_with(
            &source,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
}

#[cfg(feature = "jit")]
#[test]
fn a_native_fold_past_64_bits_beside_a_task_that_allocates_matches_the_vm() {
    // The task charges the shared allocation pool while the parent folds. What the fold's
    // elements charged is counted from the parent's own charges, not from the pool.
    let source = format!(
        "{NATIVE_HO_PREAMBLE}fn churn(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    return len(xs)\n\nfn fact(xs: List[Int], k: Int) -> Int:\n    let r = fold_list(xs, 1, fn(a: Int, b: Int) -> Int: a * b + k)\n    return r - r + len(xs)\n\nfn main() -> Unit:\n    var total = 0\n    together:\n        let t = start(churn, 4000)\n        var i = 0\n        while i < 300:\n            set total = total + fact([2, 3037000500, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30], i)\n            set i = i + 1\n        let r = wait(t)\n        if is_ok(r):\n            set total = total + unwrap(r)\n    print(total)\n"
    );
    let generous = HostPolicy {
        allocation_limit_bytes: 400_000_000,
        ..policy()
    };
    for _ in 0..5 {
        let result = both_with(&source, generous.clone());
        assert_eq!(result.native, result.vm);
        assert_eq!(result.native.expect("runs"), "13000\n");
    }
    let (_, names) = same_compiled(&source);
    assert_compiled(&names, &["fact"]);
    // A limit nothing fits under stops both runs with the same error.
    let tiny = HostPolicy {
        allocation_limit_bytes: 300,
        ..policy()
    };
    let result = both_with(&source, tiny);
    // The message says how many bytes remain, which depends on whether the task has charged the
    // shared pool yet; that differs from run to run on the interpreter too. The code and the
    // place the error is raised do not.
    match (&result.native, &result.vm) {
        (Err((native_code, _, native_trace)), Err((vm_code, _, vm_trace))) => {
            assert_eq!(native_code, "R_ALLOCATION_LIMIT");
            assert_eq!(vm_code, "R_ALLOCATION_LIMIT");
            assert_eq!(native_trace, vm_trace);
        }
        other => panic!("both runs must stop at the limit: {other:?}"),
    }
}

// ---- Higher-order operations read and write native lists as words ----

const RAW_PROGRAM: &str = "fn build(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i * 7 % 13)\n        set i = i + 1\n    return xs\n\nfn main() -> Unit:\n    let xs = build(300)\n    let k = 5\n    let fs = map_list(xs, fn(x: Int) -> Float64: 0.5 * 3.0)\n    let bs = map_list(xs, fn(x: Int) -> Bool: x > k)\n    let ys = map_list(xs, fn(x: Int) -> Int: x * x + k)\n    let zs = filter_list(ys, fn(y: Int) -> Bool: y % 3 == 0)\n    print(len(fs) + len(bs) + len(zs))\n    print(fold_list(ys, 0, fn(a: Int, b: Int) -> Int: a + b))\n    print(fold_list(fs, 0.0, fn(a: Float64, b: Float64) -> Float64: a + b))\n    print(any_list(bs, fn(b: Bool) -> Bool: b))\n    print(all_list(zs, fn(y: Int) -> Bool: y > 0))\n    print(fold_list(xs, 1, fn(a: Int, b: Int) -> Int: a * (b + 3000000000) % 4000000007))\n";

#[cfg(feature = "jit")]
#[test]
fn raw_higher_order_operations_match_the_vm_at_every_step_and_allocation_limit() {
    let baseline = both(RAW_PROGRAM);
    assert_eq!(baseline.native, baseline.vm);
    baseline.native.expect("runs");
    assert!(baseline.native_calls > 0);
    for limit in (200..6000).step_by(137) {
        let result = both_with(
            RAW_PROGRAM,
            HostPolicy {
                instruction_limit: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "step limit {limit}");
    }
    for limit in (2_000..60_000).step_by(1_900) {
        let result = both_with(
            RAW_PROGRAM,
            HostPolicy {
                allocation_limit_bytes: limit,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "allocation limit {limit}");
    }
}

#[test]
fn a_collection_limit_on_a_raw_map_result_is_the_interpreters_error() {
    let source = format!(
        "{BATCH_PREAMBLE}fn main() -> Unit:\n    let xs = build(200)\n    print(len(map_list(xs, sq)))\n    print(len(filter_list(xs, odd)))\n"
    );
    for items in [50, 150, 199, 200] {
        let result = both_with(
            &source,
            HostPolicy {
                max_collection_items: items,
                ..policy()
            },
        );
        assert_eq!(result.native, result.vm, "items {items}");
    }
}
