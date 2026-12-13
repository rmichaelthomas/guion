//! Text, lists and crossings in machine code: text built piece by piece, records pushed onto
//! lists, text appended to a local in place, sorts of every list kind, lists a call returned
//! pushed to or set, array kernels that may update in place, and lists a closure captured. Each
//! program runs on both tiers with the same output, errors, trace and the same smallest
//! allocation and step limits, and the functions named must have machine code.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::same_tiers;

#[cfg(feature = "jit")]
fn compiled_names(source: &str) -> Vec<String> {
    use guion_runtime::{HostPolicy, Runtime};
    let artifact = guion_compiler::compile("crossings.gu", source).expect("program compiles");
    let mut runtime = Runtime::new()
        .load(
            artifact,
            HostPolicy {
                instruction_limit: 50_000_000,
                ..HostPolicy::default()
            },
        )
        .expect("loads");
    let _ = runtime.invoke("main", vec![]);
    runtime.native_function_names()
}

/// Runs `body` on both tiers (results, errors and limits equal) and checks each of `names` has
/// machine code. Returns the output or the error as `code: message`.
#[cfg(feature = "jit")]
fn check(label: &str, body: &str, names: &[&str]) -> Result<String, String> {
    let output = same_tiers(label, body, true);
    let compiled = compiled_names(body);
    for name in names {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "{label}: {name} has no machine code; compiled: {compiled:?}"
        );
    }
    output
}

// Text built from pieces, and records pushed onto lists ----------------------------------------

#[cfg(feature = "jit")]
#[test]
fn text_built_from_pieces_in_a_loop() {
    let output = check(
        "f-text pieces",
        "fn build(n: Int) -> List[Text]:
    var xs: List[Text] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, f\"item{i}-{i * 3}/{0 - i}\")
        set i = i + 1
    return xs

fn chain(n: Int) -> Int:
    var total = 0
    var i = 0
    while i < n:
        let t = \"a\" + int_to_text(i) + \"b\" + int_to_text(i * i)
        set total = total + len(t)
        set i = i + 1
    return total

fn main() -> Unit:
    let xs = build(3000)
    print(len(xs))
    print(xs[0])
    print(xs[2999])
    print(chain(2500))
",
        &["build", "chain"],
    );
    assert_eq!(
        output.as_deref(),
        Ok("3000\nitem0-0/0\nitem2999-8997/-2999\n29927\n")
    );
}

#[cfg(feature = "jit")]
#[test]
fn text_pieces_past_the_text_limit_fail_the_same() {
    let output = same_tiers(
        "f-text limit",
        "fn grow(n: Int) -> Int:
    var s = \"x\"
    var i = 0
    while i < n:
        let t = s + int_to_text(i)
        set s = t + t
        set i = i + 1
    return len(s)

fn main() -> Unit:
    print(grow(40))
",
        false,
    );
    assert!(output.is_err(), "{output:?}");
}

#[cfg(feature = "jit")]
#[test]
fn records_and_text_pushed_in_one_loop() {
    let output = check(
        "record pushes",
        "record Point:
    x: Int
    y: Int

record Pair:
    a: Point
    b: Float64

fn build(n: Int) -> List[Point]:
    var xs: List[Point] = []
    var names: List[Text] = []
    var i = 0
    while i < n:
        set names = list_push(names, f\"p{i}\")
        set xs = list_push(xs, Point(i, len(names)))
        set i = i + 1
    return xs

fn pairs(n: Int) -> List[Pair]:
    var xs: List[Pair] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, Pair(Point(i, 0 - i), 0.5 * int_to_float(i)))
        set i = i + 1
    return xs

fn inner(n: Int) -> Int:
    let xs = build(n)
    return xs[n - 1].y + len(pairs(n))

fn outer(n: Int) -> Int:
    var total = 0
    var r = 0
    while r < 3:
        set total = total + inner(n + r)
        set r = r + 1
    return total

fn main() -> Unit:
    let xs = build(20000)
    print(len(xs))
    print(xs[19999].x + xs[19999].y)
    let ps = pairs(9000)
    print(ps[8999].a.y)
    print(ps[100].b)
    print(outer(5000))
",
        &["build", "pairs", "inner", "outer", "main"],
    );
    assert_eq!(output.as_deref(), Ok("20000\n39999\n-8999\n50\n30006\n"));
}

// Text appended to a local in place --------------------------------------------------------

#[cfg(feature = "jit")]
#[test]
fn text_appended_to_a_local() {
    let output = check(
        "text append",
        "fn build(n: Int) -> Int:
    var s = \"\"
    var i = 0
    while i < n:
        set s = s + \"ab\"
        set s = s + int_to_text(i % 10)
        set i = i + 1
    return len(s)

fn twice(n: Int) -> Text:
    var s = \"x\"
    var i = 0
    while i < n:
        set s = s + s
        set i = i + 1
    return s

fn ends_with_piece(n: Int) -> Text:
    var s = \"start\"
    var i = 0
    while i < n:
        if s == \"never\":
            print(s)
        set s = s + f\"<{i}>\"
        set i = i + 1
    return s + \"!\"

fn main() -> Unit:
    print(build(4000))
    print(len(twice(10)))
    let t = ends_with_piece(300)
    print(len(t))
    print(text_slice(t, 0, 12))
",
        &["build", "twice", "ends_with_piece"],
    );
    assert_eq!(output.as_deref(), Ok("12000\n1024\n1396\nstart<0><1><\n"));
}

/// A text local that is copied, passed on or stored keeps its function in the interpreter,
/// which counts who holds the text; both tiers agree.
#[cfg(feature = "jit")]
#[test]
fn shared_text_locals_agree_across_tiers() {
    let output = same_tiers(
        "shared text",
        "fn keep(n: Int) -> List[Text]:
    var s = \"\"
    var kept: List[Text] = []
    var i = 0
    while i < n:
        set s = s + \"z\"
        set kept = list_push(kept, s)
        set i = i + 1
    return kept

fn alias(n: Int) -> Int:
    var s = \"a\"
    var i = 0
    var t = s
    while i < n:
        set s = s + \"b\"
        set t = s
        set i = i + 1
    return len(s) + len(t)

fn main() -> Unit:
    let kept = keep(50)
    print(kept[3])
    print(kept[49])
    print(alias(40))
",
        false,
    );
    assert!(output.is_ok(), "{output:?}");
}

#[cfg(feature = "jit")]
#[test]
fn text_appends_past_the_text_limit_fail_the_same() {
    let output = same_tiers(
        "append limit",
        "fn grow(n: Int) -> Int:
    var s = \"\"
    var i = 0
    while i < n:
        set s = s + \"0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef\"
        set i = i + 1
    return len(s)

fn main() -> Unit:
    print(grow(100000000))
",
        false,
    );
    assert!(output.is_err(), "{output:?}");
}
