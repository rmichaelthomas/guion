//! A program entered at one function has machine code for what pays: the entry, loops,
//! recursion, long functions, functions called through a value, and what those call. A short
//! function with no loop that only interpreted functions call has none, since the interpreter
//! runs it in its caller's frame. The program's output is the same either way.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use guion_runtime::Runtime;
use sort_support::{build_artifact, policy};

const SOURCE: &str = "import \"std:json\"

record Pair:
    name: Text
    count: Int

fn twice(n: Int) -> Int:
    return n + n

fn label(n: Int) -> Text:
    return \"n\" + int_to_text(twice(n))

fn count_up(n: Int) -> Int:
    var total = 0
    var i = 0
    while i < n:
        set total = total + twice(i)
        set i = i + 1
    return total

fn fib(n: Int) -> Int:
    if n < 2:
        return n
    return fib(n - 1) + fib(n - 2)

fn by_count(pair: Pair) -> Int:
    return 0 - pair.count

fn main() -> Int:
    var total = 0
    var pairs: List[Pair] = []
    var i = 0
    while i < 50:
        let parsed = json_parse(\"{\\\"n\\\": \" + int_to_text(i) + \"}\")
        if is_ok(parsed):
            let found = json_get_int_safe(unwrap(parsed), \"n\")
            if is_ok(found):
                set total = total + twice(unwrap(found))
        set pairs = list_push(pairs, Pair(label(i), i % 7))
        set i = i + 1
    let ranked = sort_by(pairs, by_count)
    print(ranked[0].name + \" \" + int_to_text(total))
    print(int_to_text(count_up(1000)) + \" \" + int_to_text(fib(15)))
    return 0
";

#[cfg(feature = "jit")]
fn compiled(runtime: Runtime) -> (Vec<String>, String) {
    let mut instance = runtime
        .load(build_artifact(SOURCE), policy())
        .expect("loads");
    instance.invoke("main", vec![]).expect("runs");
    let mut names = instance.native_function_names();
    names.sort();
    (names, instance.take_output())
}

#[cfg(feature = "jit")]
#[test]
fn an_interpreted_entry_leaves_its_short_helpers_out_of_machine_code() {
    let has = |names: &[String], name: &str| names.iter().any(|known| known == name);
    let (whole, whole_output) = compiled(Runtime::new().with_whole_program_entry());
    // `main` reads JSON in its loop, so the interpreter runs it.
    assert!(!has(&whole, "main"), "{whole:?}");
    for name in ["count_up", "fib", "by_count"] {
        assert!(has(&whole, name), "{name} has no machine code: {whole:?}");
    }
    // `count_up` calls `twice`, so `twice` is machine code with it; only `main` calls `label`.
    assert!(has(&whole, "twice"), "{whole:?}");
    assert!(!has(&whole, "label"), "{whole:?}");

    // Entered anywhere, every function that can be machine code is.
    let (all, all_output) = compiled(Runtime::new());
    assert!(has(&all, "label"), "{all:?}");
    for name in &whole {
        assert!(has(&all, name), "{name}: {all:?}");
    }

    let (none, interpreted_output) = compiled(Runtime::vm_only());
    assert!(none.is_empty(), "{none:?}");
    assert_eq!(whole_output, interpreted_output);
    assert_eq!(all_output, interpreted_output);
    assert_eq!(interpreted_output, "n12 2450\n999000 610\n");
}
