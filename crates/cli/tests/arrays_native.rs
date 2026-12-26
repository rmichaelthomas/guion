//! Element reads from a numeric array inside a loop compiled to machine code.

use std::path::PathBuf;
use std::process::{Command, Output};

struct Scratch(PathBuf);
impl Scratch {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("guion-arrays-native-{name}-{}", std::process::id()));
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

fn guion(scratch: &Scratch, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_guion"))
        .args(args)
        .current_dir(&scratch.0)
        .env("GUION_NO_PROMPT", "1")
        .output()
        .expect("guion starts")
}

fn write(scratch: &Scratch, source: &str) {
    std::fs::write(scratch.0.join("main.gu"), source).unwrap();
}

fn loop_over(make: &str, bound: &str, zero: &str) -> String {
    format!(
        "fn main() -> Unit:\n    let n = 1000\n    let a = {make}\n    var total = {zero}\n    var i = 0\n    while i < {bound}:\n        set total = total + array_get(a, i)\n        set i = i + 1\n    print(total)\n"
    )
}

/// The native-backend section of `guion run --json`.
fn native_report(scratch: &Scratch) -> guion_json::Value {
    let output = guion(scratch, &["run", "--json", "--no-cache", "main.gu"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report: guion_json::Value = guion_json::from_slice(&output.stdout).expect("a JSON report");
    report["native_backend"].clone()
}

fn stdout_of(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[test]
fn array_get_f64_loop_runs_native() {
    let scratch = Scratch::new("f64-native");
    write(
        &scratch,
        &loop_over("array_f64_linspace(0.0, 1.0, n)", "n", "0.0"),
    );
    let native = native_report(&scratch);
    let compiled: Vec<&str> = native["compiled_functions"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|entry| entry["name"].as_str().or_else(|| entry.as_str()))
        .collect();
    assert!(
        compiled.contains(&"main"),
        "main did not compile to machine code: {}",
        native["compile_profile"]["rejected_functions"]
    );
    assert_eq!(native["deoptimizations"], 0, "the loop left machine code");
    let output = guion(&scratch, &["run", "main.gu"]);
    assert_eq!(stdout_of(&output).trim(), "499.9999999999999");
    assert_eq!(stdout_of(&output), stdout_of(&vm_run(&scratch)));
}

/// The VM is the reference: a tape recording runs on it.
fn vm_run(scratch: &Scratch) -> Output {
    guion(scratch, &["run", "--record", "vm.tape", "main.gu"])
}

fn out_of_bounds_program(make: &str, start: &str) -> String {
    format!(
        "fn main() -> Unit:\n    let n = 10\n    let a = {make}\n    var total = 0.0\n    var i = {start}\n    while i <= n:\n        set total = total + array_get(a, i)\n        set i = i + 1\n    print(total)\n"
    )
}

#[test]
fn native_array_get_out_of_bounds_matches_vm() {
    for (name, start) in [("past-end", "0"), ("negative", "0 - 1")] {
        let scratch = Scratch::new(name);
        write(
            &scratch,
            &out_of_bounds_program("array_f64_linspace(0.0, 1.0, n)", start),
        );
        let native = guion(&scratch, &["run", "main.gu"]);
        let vm = vm_run(&scratch);
        assert!(!native.status.success(), "{name}: expected a runtime error");
        assert_eq!(native.status.code(), vm.status.code(), "{name}: exit code");
        let native_error = String::from_utf8_lossy(&native.stderr).into_owned();
        assert!(
            native_error.contains("R_ARRAY_INDEX"),
            "{name}: {native_error}"
        );
        assert_eq!(
            native_error,
            String::from_utf8_lossy(&vm.stderr),
            "{name}: message"
        );
        assert_eq!(stdout_of(&native), stdout_of(&vm), "{name}: output");
    }
}

#[test]
fn non_f64_array_get_guards_the_vm_path_and_error_parity() {
    // This guards the VM path and output/error parity, not native code: i64 reads share the f64
    // lowering, but no narrower or unsigned array (u8 included) reaches native code today, so
    // these programs run through the runtime. Every one must give the VM's answer.
    let cases = [
        ("array_i64_range(0, n, 1)", "0", "499500"),
        ("array_i32_zeros([n])", "0", "0"),
        ("array_u8_full([n], 200)", "0", "200000"),
        (
            "array_u64_full([n], 18446744073709551615)",
            "0",
            "18446744073709551615000",
        ),
        ("array_f32_full([n], 0.5)", "0.0", "500"),
        ("array_bool_full([n], true)", "0", ""),
    ];
    for (index, (make, zero, expected)) in cases.iter().enumerate() {
        if expected.is_empty() {
            continue; // a Bool sum is a type error; covered by the VM's own tests
        }
        let scratch = Scratch::new(&format!("other-{index}"));
        write(&scratch, &loop_over(make, "n", zero));
        let native = guion(&scratch, &["run", "main.gu"]);
        let vm = vm_run(&scratch);
        assert_eq!(stdout_of(&native), stdout_of(&vm), "{make}");
        assert_eq!(
            String::from_utf8_lossy(&native.stderr),
            String::from_utf8_lossy(&vm.stderr),
            "{make}"
        );
        assert_eq!(stdout_of(&native).trim(), *expected, "{make}");
    }
}

#[test]
fn two_dimensional_array_get_guards_the_vm_path_and_output_parity() {
    // This guards the VM path and output parity, not native code: no 2-D array reaches native
    // code today, so the program runs through the runtime and must match the VM's answer.
    let scratch = Scratch::new("two-d");
    write(
        &scratch,
        &loop_over("array_f64_full([10, 100], 0.25)", "n", "0.0"),
    );
    let native = guion(&scratch, &["run", "main.gu"]);
    let vm = vm_run(&scratch);
    assert_eq!(stdout_of(&native), stdout_of(&vm));
    assert_eq!(stdout_of(&native).trim(), "250");
}

#[test]
fn native_array_kernels_charge_the_same_budget_as_the_vm() {
    // A 1,000,000-element f64 array is 8 MB; with the limit at 4 MiB native code and the VM
    // must both stop with the same error.
    let scratch = Scratch::new("budget");
    std::fs::write(
        scratch.0.join("guion.toml"),
        "[package]\nname = \"limited\"\nversion = \"0.1.0\"\n\n[runtime]\nallocation_limit_bytes = 4194304\n",
    )
    .unwrap();
    write(
        &scratch,
        &loop_over("array_f64_linspace(0.0, 1.0, 1000000)", "n", "0.0"),
    );
    let native = guion(&scratch, &["run", "main.gu"]);
    let vm = vm_run(&scratch);
    assert!(!native.status.success());
    let native_error = String::from_utf8_lossy(&native.stderr).into_owned();
    assert!(
        native_error.contains("R_ALLOCATION_LIMIT"),
        "{native_error}"
    );
    let vm_error = String::from_utf8_lossy(&vm.stderr).into_owned();
    assert!(vm_error.contains("R_ALLOCATION_LIMIT"), "{vm_error}");
    // The "in use" figure differs between a recorded and a plain run; the request does not.
    assert!(
        native_error.contains("requested 8000064 more"),
        "{native_error}"
    );
    assert!(vm_error.contains("requested 8000064 more"), "{vm_error}");
}

#[test]
fn frames_column_kernels_run_native() {
    let scratch = Scratch::new("frames-kernels");
    write(
        &scratch,
        r#"import "std:types.gu"

fn moments(a: Array[f64]) -> Array[f64]:
    return native_moments(a)

fn rounded(a: Array[f64], scale: Float64, up: Bool) -> Array[f64]:
    return native_round_even(a, scale, up)

fn extreme(a: Array[f64], valid: Array[bool], largest: Bool) -> Array[f64]:
    return native_running_extreme(a, valid, largest)

fn arrow(bodies: List[Bytes], plan: Array[i64]) -> Bool:
    let parts = native_arrow_column(bodies, plan, 0, 1024)
    return parts.ok

fn gathered(data: Bytes, reverse: Bool) -> Int:
    match native_bytes_gather(data, 0, 2, 2, 2, reverse):
        Ok(out):
            return len(out)
        Err(error):
            return -1

fn main() -> Unit:
    let values = array_f64([2.5, 0.0, 1.5])
    let valid = array_bool_full([3], true)
    let abcd = bytes_from_text("abcd")
    var i = 0
    var total = 0.0
    var bytes = 0
    while i < 50:
        set total = total + array_get(moments(values), 0) + array_get(rounded(values, 1.0, true), 0)
        set total = total + array_get(extreme(values, valid, true), 2)
        set bytes = bytes + gathered(abcd, true)
        set i = i + 1
    if arrow([bytes_from_text("")], array_i64([0])):
        set bytes = bytes + 50
    print(total)
    print(bytes)
"#,
    );
    let native = native_report(&scratch);
    let compiled: Vec<&str> = native["compiled_functions"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|entry| entry["name"].as_str().or_else(|| entry.as_str()))
        .collect();
    for name in ["moments", "rounded", "extreme", "arrow", "gathered"] {
        assert!(
            compiled.contains(&name),
            "{name} did not compile to machine code: {}",
            native["compile_profile"]["rejected_functions"]
        );
    }
    assert_eq!(native["deoptimizations"], 0, "a kernel left machine code");
    let output = guion(&scratch, &["run", "main.gu"]);
    assert_eq!(stdout_of(&output), stdout_of(&vm_run(&scratch)));
}

/// A two-dimensional transpose large enough to be split among threads puts every element where
/// `array_get` expects it.
#[test]
fn a_large_transpose_moves_every_element() {
    let scratch = Scratch::new("transpose");
    write(
        &scratch,
        "fn main() -> Unit:\n    let rows = 100003\n    let flat = array_i64_range(0, rows * 3, 1)\n    let grid = array_reshape(flat, [rows, 3])\n    let turned = array_reshape(array_transpose(grid), [rows * 3])\n    var wrong = 0\n    var i = 0\n    while i < rows * 3:\n        if array_get(turned, i) != (i % rows) * 3 + i // rows:\n            set wrong = wrong + 1\n        set i = i + 1\n    print(wrong)\n    let back = array_transpose(array_transpose(grid))\n    print(array_sum(array_reshape(back, [rows * 3])))\n",
    );
    let output = guion(&scratch, &["run", "main.gu"]);
    assert_eq!(
        stdout_of(&output),
        "0\n45002550036\n",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Byte conversions and row gathering give the same values when they are split among threads.
#[test]
fn large_byte_columns_round_trip() {
    let scratch = Scratch::new("bytes");
    write(
        &scratch,
        "fn main() -> Unit:\n    let n = 100003\n    let a = array_i64_range(0, n, 1)\n    let data = array_to_bytes(a)\n    print(len(data))\n    print(array_sum(array_i64_from_bytes(data)))\n    match native_bytes_gather(data, 0, 16, 8, n // 2, false):\n        Ok(out):\n            print(array_sum(array_i64_from_bytes(out)))\n        Err(error):\n            print(\"refused\")\n    match native_bytes_gather(data, 1, 8, 7, n, false):\n        Ok(out):\n            print(len(out))\n            print(out[7 * 70000])\n        Err(error):\n            print(\"refused\")\n",
    );
    let output = guion(&scratch, &["run", "main.gu"]);
    assert_eq!(
        stdout_of(&output),
        "800024\n5000250003\n2500050000\n700021\n17\n",
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The XML row walk of `frames` reads a document the host holds; a compiled function calls it and
/// stays in machine code.
#[test]
fn compiled_functions_call_the_xml_row_walk() {
    let scratch = Scratch::new("xml-rows");
    write(
        &scratch,
        r#"import "std:types"
import "std:xml"

fn walked(doc: XmlDocument, nodes: List[Int]) -> Int:
    match native_xml_rows(doc, nodes, false, false, false, 1000):
        Ok(found):
            return found.rows + len(found.names)
        Err(problem):
            return -1

fn total_of(doc: XmlDocument, nodes: List[Int]) -> Int:
    var i = 0
    var total = 0
    while i < 50:
        set total = total + walked(doc, nodes)
        set i = i + 1
    return total

fn main() -> Unit:
    let doc = unwrap(xml_parse(bytes_from_text("<r><a id='1'><b>2</b></a><a><c>3</c></a></r>")))
    let nodes = native_xml_children(doc, xml_root(doc).id)
    print(total_of(doc, nodes))
"#,
    );
    let native = native_report(&scratch);
    let compiled: Vec<&str> = native["compiled_functions"]
        .as_array()
        .expect("a list")
        .iter()
        .filter_map(|entry| entry["name"].as_str().or_else(|| entry.as_str()))
        .collect();
    assert!(
        compiled.contains(&"walked"),
        "walked did not compile to machine code: {}",
        native["compile_profile"]["rejected_functions"]
    );
    assert_eq!(native["deoptimizations"], 0, "the walk left machine code");
    let output = guion(&scratch, &["run", "main.gu"]);
    assert_eq!(stdout_of(&output), "250\n");
    assert_eq!(stdout_of(&output), stdout_of(&vm_run(&scratch)));
}

/// A list a compiled function was handed goes to a `Frames` function as the list it is.
#[test]
fn a_list_parameter_reaches_a_frames_function_from_machine_code() {
    let scratch = Scratch::new("xlsx-list");
    write(
        &scratch,
        r#"import "std:types"

fn scanned(part: Bytes, limits: List[Int], classes: List[Int], shared: List[Text]) -> Int:
    match native_xlsx_sheet(part, limits, classes, shared, 1000):
        Ok(found):
            return found.rows + found.cols
        Err(problem):
            return -1

fn main() -> Unit:
    let limits = [1073741824, 512, 1024, 4096, 16777216, 10000000]
    let part = bytes_from_text("<w><row r='2'><c r='B2' t='s'><v>0</v></c></row></w>")
    let classes = native_classes()
    var i = 0
    var total = 0
    while i < 50:
        set total = total + scanned(part, limits, classes, ["a"])
        set i = i + 1
    print(total)

fn native_classes() -> List[Int]:
    var out: List[Int] = []
    set out = list_push(out, 0)
    set out = list_push(out, 1)
    return out
"#,
    );
    let native = native_report(&scratch);
    assert_eq!(native["deoptimizations"], 0, "the scan left machine code");
    let output = guion(&scratch, &["run", "main.gu"]);
    assert_eq!(stdout_of(&output), "200\n");
    assert_eq!(stdout_of(&output), stdout_of(&vm_run(&scratch)));
}
