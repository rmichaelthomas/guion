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

// Sorts of every list kind -----------------------------------------------------------------

#[cfg(feature = "jit")]
#[test]
fn sorts_of_text_ints_floats_and_rows() {
    let output = check(
        "sorts",
        "fn natural_text(xs: List[Text]) -> List[Text]:
    return sort(xs)

fn natural_ints(xs: List[Int]) -> List[Int]:
    return sort(xs)

fn natural_floats(xs: List[Float64]) -> List[Float64]:
    return sort(xs)

fn by_length(xs: List[Text]) -> List[Text]:
    return sort_by(xs, fn(a: Text, b: Text) -> Int: len(a) - len(b))

fn by_key(xs: List[Text]) -> List[Text]:
    return sort_by_int_key(xs, fn(a: Text) -> Int: 0 - len(a))

fn by_float_key(xs: List[Text]) -> List[Text]:
    return sort_by(xs, fn(a: Text) -> Float64: 1.0 / int_to_float(len(a)))

fn rows_by_key(xs: List[List[Int]]) -> List[List[Int]]:
    return sort_by_int_key(xs, fn(r: List[Int]) -> Int: r[0] % 7 * 10 + len(r))

fn rows_by_comparator(xs: List[List[Int]]) -> List[List[Int]]:
    return sort_by(xs, fn(a: List[Int], b: List[Int]) -> Int: len(a) - len(b))

fn float_rows(xs: List[List[Float64]]) -> List[List[Float64]]:
    return sort_by(xs, fn(r: List[Float64]) -> Float64: r[0])

fn bool_rows(xs: List[List[Bool]]) -> List[List[Bool]]:
    return sort_by_int_key(xs, fn(r: List[Bool]) -> Int: len(r))

fn words(n: Int) -> List[Text]:
    var xs: List[Text] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, f\"w{(i * 7919) % 211}\")
        set i = i + 1
    return xs

fn rows(n: Int) -> List[List[Int]]:
    var xs: List[List[Int]] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, [(i * 31) % 97, i])
        if i % 3 == 0:
            set xs = list_push(xs, [i])
        set i = i + 1
    return xs

fn main() -> Unit:
    let ws = words(300)
    print(natural_text(ws)[0])
    print(natural_text([\"pear\", \"apple\", \"fig\"]))
    print(natural_ints([5, 3, 9, 1, 3]))
    print(natural_floats([2.5, -1.0, 2.25]))
    print(by_length([\"ccc\", \"a\", \"bb\", \"dd\"]))
    print(by_length(ws)[299])
    print(by_key([\"ccc\", \"a\", \"bb\", \"dd\"]))
    print(by_float_key([\"ccc\", \"a\", \"bb\", \"dd\"]))
    let rs = rows(200)
    print(rows_by_key(rs)[0])
    print(rows_by_key(rs)[266])
    print(rows_by_comparator([[1, 2, 3], [4], [5, 6]]))
    print(float_rows([[2.5, 1.0], [0.5], [1.5, 9.0]]))
    print(bool_rows([[true, false], [true], []]))
",
        &[
            "natural_text",
            "natural_ints",
            "natural_floats",
            "by_length",
            "by_key",
            "by_float_key",
            "rows_by_key",
            "rows_by_comparator",
            "float_rows",
            "bool_rows",
        ],
    );
    assert!(output.is_ok(), "{output:?}");
}

#[cfg(feature = "jit")]
#[test]
fn sorts_that_fail_fail_the_same() {
    let text = same_tiers(
        "text sort error",
        "fn by(xs: List[Text]) -> List[Text]:
    return sort_by_int_key(xs, fn(a: Text) -> Int: 10 / (len(a) - 2))

fn main() -> Unit:
    print(by([\"abc\", \"a\", \"ab\"]))
",
        false,
    );
    assert!(text.is_err(), "{text:?}");
    let rows = same_tiers(
        "row sort error",
        "fn by(xs: List[List[Int]]) -> List[List[Int]]:
    return sort_by(xs, fn(a: List[Int], b: List[Int]) -> Int: a[1] - b[1])

fn main() -> Unit:
    print(by([[1, 2], [3], [4, 5]]))
",
        false,
    );
    assert!(rows.is_err(), "{rows:?}");
}

#[cfg(feature = "jit")]
#[test]
fn sorts_over_rows_of_text() {
    // The rows are made in machine code (handles into the sorting function's arena); the sorted
    // list is checked from a `main` the interpreter runs, so what the sorts charged shows in the
    // smallest allocation limit.
    let output = check(
        "text rows",
        "fn by_first(l: List[Text], r: List[Text]) -> Int:
    return len(l[0]) - len(r[0])

fn key(r: List[Text]) -> Int:
    return len(r[1])

fn rows(n: Int) -> List[List[Text]]:
    var xs: List[List[Text]] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, [int_to_text((i * 7) % 5), \"abc\" + int_to_text(i * i)])
        if i % 4 == 0:
            set xs = list_push(xs, [\"x\" + int_to_text(i), \"\"])
        set i = i + 1
    return xs

fn sorts(n: Int) -> Int:
    let xs = rows(n)
    let a = sort_by(xs, by_first)
    let b = sort_by_int_key(xs, key)
    let c = sort_by(xs, key)
    let d = sort_by(xs, fn(l: List[Text], r: List[Text]) -> Int: len(l[1]) - len(r[1]))
    let e = sort_by(xs, fn(r: List[Text]) -> Float64: int_to_float(len(r[0])) / 2.0)
    return len(a[0][0]) * 10000 + len(b[len(b) - 1][1]) * 1000 + len(c[0][1]) * 100 + len(d[1][1]) * 10 + len(e[0][0])

fn sorted(n: Int) -> List[List[Text]]:
    return sort_by_int_key(rows(n), key)

fn main() -> Unit:
    print(parallel_map([3, 9, 40], sorts, 1))
    print(sorted(5))
    print(sort_by(rows(6), by_first))
    print(parallel_map([2, 7], fn(n: Int) -> Int: len(sorted(n)), 1))
",
        &["by_first", "key", "rows", "sorts", "sorted"],
    );
    assert_eq!(
        output.expect("runs"),
        "Ok([14041, 15001, 17001])\n[[x0, ], [x4, ], [0, abc0], [2, abc1], [4, abc4], [1, abc9], [3, abc16]]\n\
         [[0, abc0], [2, abc1], [4, abc4], [1, abc9], [3, abc16], [0, abc25], [x0, ], [x4, ]]\nOk([3, 9])\n"
    );
}

#[cfg(feature = "jit")]
#[test]
fn sorts_over_rows_of_text_that_fail_fail_the_same() {
    let rows = same_tiers(
        "text row sort error",
        "fn by(xs: List[List[Text]]) -> List[List[Text]]:
    return sort_by(xs, fn(a: List[Text], b: List[Text]) -> Int: len(a[1]) - len(b[1]))

fn main() -> Unit:
    print(by([[\"a\", \"b\"], [\"c\"], [\"d\", \"e\"]]))
",
        false,
    );
    assert!(rows.is_err(), "{rows:?}");
    let keys = same_tiers(
        "text row key error",
        "fn by(xs: List[List[Text]]) -> List[List[Text]]:
    return sort_by_int_key(xs, fn(a: List[Text]) -> Int: 10 / (len(a) - 1))

fn main() -> Unit:
    print(by([[\"a\", \"b\"], [\"c\"]]))
",
        false,
    );
    assert!(keys.is_err(), "{keys:?}");
}

// A list a closure captured, then updated -------------------------------------------------

#[cfg(feature = "jit")]
#[test]
fn a_list_a_closure_captured_is_copied_at_its_next_update() {
    let output = check(
        "capture then update",
        "fn capture_once(n: Int) -> Int:
    var xs: List[Int] = [1, 2]
    let f = fn(k: Int) -> Int: k + len(xs)
    var i = 0
    var total = 0
    while i < n:
        set xs = list_push(xs, i)
        set total = total + f(i)
        set i = i + 1
    return total + len(xs)

fn capture_each_time(n: Int) -> Int:
    var xs: List[Int] = []
    var i = 0
    var total = 0
    while i < n:
        let f = fn(k: Int) -> Int: k * len(xs)
        set xs = list_push(xs, i)
        set total = total + f(2)
        set i = i + 1
    return total + len(xs)

fn floats(n: Int) -> Float64:
    var xs: List[Float64] = [0.5]
    let f = fn(k: Float64) -> Float64: k + int_to_float(len(xs))
    var i = 0
    while i < n:
        set xs = list_push(xs, int_to_float(i))
        set i = i + 1
    return f(0.25) + xs[n]

fn texts(n: Int) -> Int:
    var xs: List[Text] = [\"a\"]
    let f = fn(k: Int) -> Int: k + len(xs)
    var i = 0
    while i < n:
        set xs = list_push(xs, f\"t{i}\")
        set i = i + 1
    return f(0) * 1000 + len(xs)

fn set_after_capture(n: Int) -> Int:
    var xs: List[Int] = [1, 2, 3, 4]
    let f = fn(k: Int) -> Int: k + xs[0]
    var i = 0
    while i < n:
        set xs = list_set(xs, i % 4, i)
        set i = i + 1
    return f(0) * 100 + xs[0]

fn mapped(n: Int) -> Int:
    var xs: List[Int] = [3, 4]
    let f = fn(k: Int) -> Int: k + len(xs)
    var i = 0
    while i < n:
        set xs = list_push(xs, i)
        set i = i + 1
    let ys = map_list(xs, f)
    return ys[0] + ys[n]

fn made_in_the_loop(n: Int) -> Int:
    var xs: List[Text] = []
    var total = 0
    var i = 0
    while i < n:
        set xs = list_push(xs, f\"b{i}\")
        if i % 7 == 0:
            set xs = [\"c\", \"d\", \"e\"]
        let f = fn(k: Int) -> Int: k + len(xs)
        set total = total + f(1)
        set i = i + 1
    return total + len(xs)

fn main() -> Unit:
    print(made_in_the_loop(200))
    print(capture_once(500))
    print(capture_each_time(300))
    print(floats(200))
    print(texts(100))
    print(set_after_capture(10))
    print(mapped(50))
",
        &[
            "capture_once",
            "capture_each_time",
            "floats",
            "texts",
            "set_after_capture",
            "mapped",
            "made_in_the_loop",
        ],
    );
    assert!(output.is_ok(), "{output:?}");
}
