//! Loops that read lines, JSON and XML, make records, options and results, and count in maps
//! run as machine code. Every program here runs with machine code on and off and must agree on
//! output, error, trace, and the smallest instruction and allocation limits.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use guion_runtime::HostPolicy;
use sort_support::{build_artifact, policy, same_tiers, smallest, with_allocation, with_steps};

/// Loops whose work is value bridges are left to the interpreter, which is faster at them. These
/// tests compare the machine code for them all the same.
#[cfg(feature = "jit")]
fn compile_value_bound_loops() {
    guion_runtime::COMPILE_VALUE_BOUND_LOOPS.store(true, std::sync::atomic::Ordering::Relaxed);
}

#[cfg(feature = "jit")]
fn compiled_names(source: &str) -> Vec<String> {
    compile_value_bound_loops();
    let mut instance = guion_runtime::Runtime::new()
        .load(build_artifact(source), policy())
        .expect("loads");
    let _ = instance.invoke("main", vec![]);
    instance.native_function_names()
}

#[cfg(feature = "jit")]
fn check(label: &str, source: &str, names: &[&str]) -> Result<String, String> {
    compile_value_bound_loops();
    let output = same_tiers(label, source, true);
    let compiled = compiled_names(source);
    for name in names {
        assert!(
            compiled
                .iter()
                .any(|compiled| compiled == name || compiled.ends_with(&format!("::{name}"))),
            "{label}: {name} has no machine code; compiled: {compiled:?}"
        );
    }
    output
}

const BUMP: &str = "fn bump(counts: Map[Text, Int], key: Text) -> Map[Text, Int]:
    if map_has(counts, key):
        return map_set(counts, key, counts[key] + 1)
    return map_set(counts, key, 1)

fn wrap(counts: Map[Text, Int], key: Text) -> Map[Text, Int]:
    return bump(counts, key)

fn size(counts: Map[Text, Int]) -> Text:
    var out = \"\"
    for name in counts:
        set out = out + name + \"=\" + int_to_text(counts[name]) + \";\"
    return out

";

/// A map handed to a function that updates and returns it is changed in place only when nothing
/// outside holds it, as the interpreter decides: under another name, in a list, from a caller's
/// caller, or not at all.
#[cfg(feature = "jit")]
#[test]
fn a_returned_map_update_keeps_what_others_hold() {
    let source = format!(
        "{BUMP}fn kept(counts: Map[Text, Int]) -> Text:
    let other = wrap(counts, \"k\")
    return size(counts) + size(other)

fn main() -> Int:
    var a: Map[Text, Int] = {{}}
    var held: List[Map[Text, Int]] = []
    var i = 0
    while i < 40:
        set a = bump(a, \"x\" + int_to_text(i % 3))
        let b = bump(a, \"x\")
        let c = wrap(a, \"y\")
        var d = a
        set a = wrap(a, \"z\")
        set held = list_push(held, a)
        set a = bump(a, \"w\")
        set d = bump(d, \"q\")
        print(kept(a))
        print(size(a) + size(b) + size(c) + size(d) + size(held[i]))
        set a = bump(held[i], \"h\")
        print(size(held[i]) + size(a))
        set i = i + 1
    return 0
"
    );
    check("map-holders", &source, &["bump", "wrap", "kept", "main"]).unwrap();
}

#[cfg(feature = "jit")]
#[test]
fn a_log_summary_loop_runs_as_machine_code() {
    let source = format!(
        "import \"std:json\"

{BUMP}fn field_text(value: Json, name: Text) -> Text:
    let found = json_get_text_safe(value, name)
    if is_ok(found):
        return unwrap(found)
    return \"-\"

fn main() -> Int:
    var by_path: Map[Text, Int] = {{}}
    var total = 0
    var bad = 0
    var i = 0
    while i < 4000:
        var line = \"{{\\\"status\\\": \" + int_to_text(200 + i % 5 * 100) + \", \\\"path\\\": \\\"/p\" + int_to_text(i % 4) + \"\\\"}}\"
        if i % 97 == 0:
            set line = \"nonsense\"
        set i = i + 1
        let parsed = json_parse(line)
        if not is_ok(parsed):
            set bad = bad + 1
            continue
        let record = unwrap(parsed)
        let status = json_get_int_safe(record, \"status\")
        if is_ok(status):
            set total = total + unwrap(status)
        set by_path = bump(by_path, field_text(record, \"path\"))
        set by_path = bump(by_path, field_text(record, \"missing\"))
        if i == 3900:
            break
    print(total)
    print(bad)
    print(size(by_path))
    return 0
"
    );
    check("log-summary", &source, &["bump", "field_text", "main"]).unwrap();
}

#[cfg(feature = "jit")]
#[test]
fn an_xml_stream_loop_runs_as_machine_code() {
    let source = "import \"std:encoding\"
import \"std:xml\"

fn feed() -> Bytes:
    var out = \"<sheet>\"
    var i = 0
    while i < 600:
        set out = out + \"<row r=\\\"\" + int_to_text(i) + \"\\\"><c t=\\\"n\\\">\" + int_to_text(i * 3) + \"</c></row>\"
        set i = i + 1
    return encoding_utf8_encode(out + \"</sheet>\")

fn main() -> Int:
    let opened = xml_reader(feed(), xml_limits_default())
    if not is_ok(opened):
        return 1
    let reader = unwrap(opened)
    var rows = 0
    var total = 0
    var texts = \"\"
    while true:
        let step = xml_next(reader)
        if not is_ok(step):
            break
        let event = unwrap(step)
        if event.kind == \"eof\":
            break
        if event.kind == \"start\" and event.name.local == \"row\":
            set rows = rows + 1
        if event.kind == \"text\":
            let value = text_parse_int(event.text)
            if is_ok(value):
                set total = total + unwrap(value)
            set texts = event.text
    print(rows)
    print(total)
    print(texts)
    return 0
";
    check("xml-stream", source, &["main", "xml_next"]).unwrap();
}

/// An error raised by a host operation inside a compiled callee names the calls above it.
#[cfg(feature = "jit")]
#[test]
fn a_limit_reached_in_a_compiled_callee_keeps_the_callers_in_its_trace() {
    let source = "import \"std:json\"

fn field_text(value: Json, name: Text) -> Text:
    let found = json_get_text_safe(value, name)
    if is_ok(found):
        return unwrap(found)
    return \"-\"

fn main() -> Int:
    var out = \"\"
    var i = 0
    while i < 30:
        set i = i + 1
        let parsed = json_parse(\"{\\\"s\\\": \\\"abcdefghijklmnopqrstuvwxyz\\\"}\")
        if is_ok(parsed):
            set out = field_text(unwrap(parsed), \"s\")
    print(out)
    return 0
";
    check("callee-trace", source, &["field_text", "main"]).unwrap();
    let edge = sort_support::smallest(false, source, &sort_support::with_allocation, 1 << 24);
    for limit in (0..edge).step_by(7) {
        assert_eq!(
            sort_support::run_tier(true, source, sort_support::with_allocation(limit)).0,
            sort_support::run_tier(false, source, sort_support::with_allocation(limit)).0,
            "limit {limit}"
        );
    }
}

/// `return a + b` extends `a` in place where nothing else holds it. Through a function value
/// that depends on whether the caller still holds the argument, so the two tiers must charge the
/// same for a held text and for a temporary one.
#[cfg(feature = "jit")]
#[test]
fn a_returned_concatenation_is_charged_as_the_interpreter_charges_it() {
    for (label, call, native) in [
        ("held-through-a-value", "f(s, i)", false),
        ("temporary-through-a-value", "s + f(grown(40), i)", false),
        ("direct", "add(add(\"\", i) + s, i)", false),
    ] {
        let source = format!(
            "fn add(a: Text, b: Int) -> Text:
    return a + \"ab\"

fn grown(n: Int) -> Text:
    var t = \"\"
    for i in range(0, n):
        set t = t + \"x\"
    return t

fn main() -> Int:
    let f = add
    var s = \"\"
    var i = 0
    while i < 30:
        set s = {call}
        set i = i + 1
    print(len(s) + len(f(s, 0)))
    return 0
"
        );
        compile_value_bound_loops();
        same_tiers(label, &source, native).unwrap();
        for make in [&with_allocation as &dyn Fn(u64) -> HostPolicy, &with_steps] {
            assert_eq!(
                smallest(true, &source, make, 1 << 26),
                smallest(false, &source, make, 1 << 26),
                "{label}"
            );
        }
    }
}
