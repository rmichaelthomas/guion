//! Lists in machine code (known issue 50): lists of rows through filters and
//! `try_map_list`, loops that push, lists returned by functions that did not make them, rows
//! and `Option`/`Result` values kept live across a loop safepoint. Each program runs on both
//! tiers with the same output, errors, trace and the same smallest allocation and step limits,
//! and the functions named must have machine code.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::{build_artifact, policy, same_tiers};

#[cfg(feature = "jit")]
fn compiled_names(source: &str) -> Vec<String> {
    use guion_runtime::{HostPolicy, Runtime};
    let artifact = guion_compiler::compile("lists.gu", source).expect("program compiles");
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

/// Runs `body` on both tiers (results, errors and limits equal) and checks each of `names`, and
/// `main`, has machine code. Returns the output or the error as `code: message`.
#[cfg(feature = "jit")]
fn check(label: &str, body: &str, names: &[&str]) -> Result<String, String> {
    let output = same_tiers(label, body, true);
    let compiled = compiled_names(body);
    for name in names.iter().chain(&["main"]) {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "{label}: {name} has no machine code; compiled: {compiled:?}"
        );
    }
    output
}

#[cfg(feature = "jit")]
#[test]
fn rows_through_filter_and_try_map() {
    let output = check(
        "rows",
        "fn keep(xs: List[List[Int]]) -> List[List[Int]]:
    return filter_list(xs, fn(r: List[Int]) -> Bool: len(r) > 1)

fn keep_text(xs: List[List[Text]]) -> List[List[Text]]:
    return filter_list(xs, fn(r: List[Text]) -> Bool: len(r) > 1)

fn tried(xs: List[List[Int]]) -> Int:
    return len(try_map_list(xs, fn(r: List[Int]) -> Int: 100 / len(r)))

fn main() -> Unit:
    let rows = [[1, 2], [3], [4, 5, 6]]
    print(keep(rows))
    print(keep_text([[\"a\", \"b\"], [\"c\"]]))
    print(tried(rows))
    print(tried([[1], [2, 3]]))
",
        &["keep", "keep_text", "tried"],
    );
    assert!(output.is_ok(), "{output:?}");
}

/// A sort over rows would convert each row to the interpreter's value and back on every call,
/// about twice the interpreter's own cost, so it stays there; both tiers agree.
#[cfg(feature = "jit")]
#[test]
fn sorts_over_rows_agree_across_tiers() {
    let output = same_tiers(
        "sorts of rows",
        "fn sorted(xs: List[List[Int]]) -> List[List[Int]]:
    return sort_by_int_key(xs, fn(r: List[Int]) -> Int: len(r))

fn sorted_text(xs: List[List[Text]]) -> List[List[Text]]:
    return sort_by_int_key(xs, fn(r: List[Text]) -> Int: len(r))

fn sorted_float(xs: List[List[Float64]]) -> List[List[Float64]]:
    return sort_by(xs, fn(r: List[Float64]) -> Int: len(r))

fn sorted_cmp(xs: List[List[Int]]) -> List[List[Int]]:
    return sort_by(xs, fn(a: List[Int], b: List[Int]) -> Int: len(b) - len(a))

fn main() -> Unit:
    let rows = [[1, 2], [3], [4, 5, 6]]
    print(sorted(rows))
    print(sorted_cmp(rows))
    print(sorted_text([[\"a\", \"b\"], [\"c\"]]))
    print(sorted_float([[1.5, 2.5], [3.5]]))
",
        false,
    );
    assert!(output.is_ok(), "{output:?}");
}

#[cfg(feature = "jit")]
#[test]
fn a_sort_over_rows_fails_the_same() {
    let output = same_tiers(
        "rows error",
        "fn sorted(xs: List[List[Int]]) -> List[List[Int]]:
    return sort_by_int_key(xs, fn(r: List[Int]) -> Int: 100 / len(r))

fn main() -> Unit:
    print(sorted([[1], [], [2, 3]]))
",
        false,
    );
    assert!(output.is_err());
}

#[cfg(feature = "jit")]
#[test]
fn for_loops_that_push() {
    let output = check(
        "for push",
        "fn doubled(xs: List[Int]) -> List[Int]:
    var ys: List[Int] = []
    for x in xs:
        set ys = list_push(ys, x * 2)
    return ys

fn texts(xs: List[Text]) -> List[Text]:
    var ys: List[Text] = []
    for x in xs:
        set ys = list_push(ys, x + \"!\")
    return ys

fn floats(xs: List[Float64]) -> List[Float64]:
    var ys: List[Float64] = []
    for x in xs:
        set ys = list_push(ys, x * 0.5)
    return ys

fn pairs(xs: List[Int]) -> List[List[Int]]:
    var ys: List[List[Int]] = []
    for x in xs:
        set ys = list_push(ys, [x, x + 1])
    return ys

fn nested(xs: List[Int]) -> Int:
    var total = 0
    for x in xs:
        var ys: List[Int] = []
        for y in xs:
            set ys = list_push(ys, x * y)
        set total = total + len(ys)
    return total

fn counted(n: Int) -> List[Int]:
    var xs: List[Int] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, i)
        set i = i + 1
    return xs

fn main() -> Unit:
    let big = counted(300)
    print(doubled([1, 2, 3]))
    print(len(doubled(big)))
    print(texts([\"a\", \"b\"]))
    print(floats([1.0, 2.5]))
    print(pairs([1, 2]))
    print(nested([1, 2, 3, 4]))
",
        &["doubled", "texts", "floats", "pairs", "nested"],
    );
    assert!(output.is_ok(), "{output:?}");
}

#[cfg(feature = "jit")]
#[test]
fn rows_kept_live_across_a_loop() {
    for n in [3, 700, 20000] {
        let output = check(
            "rows live",
            &format!(
                "fn int_rows(n: Int) -> Int:
    var rows: List[List[Int]] = []
    var total = 0
    var i = 0
    while i < n:
        set rows = list_push(rows, [i, i + 1])
        set total = total + len(rows)
        set i = i + 1
    return total + len(rows[0])

fn float_rows(n: Int) -> Int:
    var rows: List[List[Float64]] = []
    var total = 0
    var i = 0
    while i < n:
        set rows = list_push(rows, [int_to_float(i), 0.5])
        set total = total + len(rows)
        set i = i + 1
    return total + len(rows[0])

fn bool_rows(n: Int) -> Int:
    var rows: List[List[Bool]] = []
    var total = 0
    var i = 0
    while i < n:
        set rows = list_push(rows, [i % 2 == 0, true])
        set total = total + len(rows)
        set i = i + 1
    return total + len(rows[0])

fn text_rows(n: Int) -> Int:
    var rows: List[List[Text]] = []
    var total = 0
    var i = 0
    while i < n:
        set rows = list_push(rows, [f\"a{{i}}\", \"b\"])
        set total = total + len(rows)
        set i = i + 1
    return total + len(rows[0])

fn returned_rows(n: Int) -> List[List[Int]]:
    var rows: List[List[Int]] = []
    var i = 0
    while i < n:
        set rows = list_push(rows, [i])
        set i = i + 1
    return rows

fn main() -> Unit:
    print(int_rows({n}))
    print(float_rows({n}))
    print(bool_rows({n}))
    print(text_rows({n}))
    print(len(returned_rows({n})))
"
            ),
            &[
                "int_rows",
                "float_rows",
                "bool_rows",
                "text_rows",
                "returned_rows",
            ],
        );
        assert!(output.is_ok(), "{output:?}");
    }
}

/// The names of the functions that ran as machine code, and how many times a loop safepoint
/// retired dead handles on the way.
#[cfg(feature = "jit")]
fn native_run(source: &str) -> (Vec<String>, u64) {
    let mut instance = guion_runtime::Runtime::new()
        .load(build_artifact(source), policy())
        .expect("loads");
    let before = guion_runtime::native_safepoint_reclamations();
    let _ = instance.invoke("main", vec![]);
    let reclaimed = guion_runtime::native_safepoint_reclamations() - before;
    (instance.native_function_names(), reclaimed)
}

/// Runs `source` on both tiers, and checks `callee` ran as machine code and a loop safepoint
/// retired handles while it kept its values live.
#[cfg(feature = "jit")]
fn check_reclaims(label: &str, source: &str, callee: &str) -> String {
    let (names, reclaimed) = native_run(source);
    assert!(
        names.iter().any(|name| name == callee),
        "{label}: {callee} did not run as machine code: {names:?}"
    );
    assert!(reclaimed > 0, "{label}: no safepoint retired a handle");
    same_tiers(label, source, true).unwrap_or_else(|error| panic!("{label}: {error}"))
}

#[cfg(feature = "jit")]
#[test]
fn rows_survive_a_safepoint() {
    let source = "fn churn(n: Int) -> Int:
    var ints: List[List[Int]] = []
    var floats: List[List[Float64]] = []
    var bools: List[List[Bool]] = []
    var total = 0
    var i = 0
    while i < n:
        let t = \"item-\" + int_to_text(i)
        set ints = list_push(ints, [i, len(t)])
        set floats = list_push(floats, [int_to_float(i), 0.5])
        set bools = list_push(bools, [i % 2 == 0])
        set total = total + len(t)
        set i = i + 1
    return total + len(ints) + len(floats) + len(bools) + ints[n - 1][0] + len(floats[3]) + len(bools[2])

fn main() -> Unit:
    let keep = [[1, 2], [3]]
    print(churn(9000))
    print(keep)
    print(churn(12000))
    print(keep)
";
    let output = check_reclaims("rows safepoint", source, "churn");
    assert!(output.contains("[[1, 2], [3]]"), "{output}");
}

#[cfg(feature = "jit")]
#[test]
fn rows_a_caller_holds_survive_a_callees_safepoint() {
    let source = "fn churn(n: Int, rows: List[List[Int]]) -> Int:
    var more: List[List[Int]] = []
    var total = 0
    var i = 0
    while i < n:
        let t = \"item-\" + int_to_text(i)
        set more = list_push(more, [len(t)])
        set total = total + len(t) + len(rows)
        set i = i + 1
    return total + len(more) + rows[1][0]

fn main() -> Unit:
    let rows = [[1, 2], [3]]
    print(churn(9000, rows))
    print(rows)
";
    check_reclaims("rows of the caller", source, "churn");
}

/// A list given a second name and then pushed to is shared in the interpreter, which copies it
/// and charges for the copy; the function stays where that count is exact, and both tiers agree.
#[cfg(feature = "jit")]
#[test]
fn a_second_name_for_a_list_that_is_then_pushed_to() {
    let output = same_tiers(
        "alias push",
        "fn aliased(n: Int) -> Int:
    var a: List[Int] = []
    var i = 0
    while i < n:
        set a = list_push(a, i)
        set i = i + 1
    let b = a
    set a = list_push(a, 99)
    set a = list_push(a, 100)
    return len(a) * 1000 + len(b)

fn loop_alias(xs: List[Int]) -> Int:
    var ys: List[Int] = []
    for x in xs:
        set ys = list_push(ys, x)
        set ys = list_push(ys, x)
    var zs: List[Int] = []
    for y in ys:
        set zs = list_push(zs, y + 1)
    return len(zs)

fn main() -> Unit:
    print(aliased(5))
    print(loop_alias([1, 2, 3]))
",
        false,
    )
    .expect("runs");
    assert_eq!(output, "7005\n6\n");
}

#[cfg(feature = "jit")]
#[test]
fn options_and_results_that_hold_lists() {
    let output = check(
        "unwrap lists",
        "fn rows_in_an_option(n: Int) -> Int:
    var total = 0
    var i = 0
    let found: Option[List[List[Int]]] = Some([[1, 2], [3]])
    while i < n:
        set total = total + len(unwrap(found))
        set i = i + 1
    return total

fn rows_in_a_result(found: Result[List[List[Int]], Text], n: Int) -> Int:
    var total = 0
    var i = 0
    while i < n:
        set total = total + len(unwrap(found))
        set i = i + 1
    return total

fn ints_in_an_option(xs: Option[List[Int]]) -> Int:
    return len(unwrap(xs)) + unwrap(xs)[0]

fn floats_in_a_result(xs: Result[List[Float64], Text]) -> Float64:
    return unwrap(xs)[1]

fn text_in_an_option(xs: Option[List[Text]]) -> Text:
    return unwrap(xs)[0]

fn bools_in_an_option(xs: Option[List[Bool]]) -> Bool:
    return unwrap(xs)[0]

fn wraps(xs: List[Int]) -> Option[List[Int]]:
    return Some([xs[0], xs[1]])

fn wraps_ok(n: Int) -> Result[List[Int], Text]:
    return Ok([n, n + 1, n + 2])

fn wraps_rows() -> Result[List[List[Int]], Text]:
    return Ok([[1], [2, 3]])

fn main() -> Unit:
    print(rows_in_an_option(4))
    print(rows_in_a_result(Ok([[1], [2], [3]]), 5))
    print(ints_in_an_option(Some([7, 8, 9])))
    print(floats_in_a_result(Ok([0.5, 1.5])))
    print(len(text_in_an_option(Some([\"a\", \"b\"]))))
    print(bools_in_an_option(Some([true, false])))
    print(len(unwrap(wraps([4, 5]))))
    print(unwrap(wraps([4, 5]))[1])
    print(unwrap(wraps_ok(3)))
    print(unwrap(wraps_rows())[1])
",
        &[
            "rows_in_an_option",
            "rows_in_a_result",
            "ints_in_an_option",
            "floats_in_a_result",
            "text_in_an_option",
            "bools_in_an_option",
            "wraps",
            "wraps_ok",
            "wraps_rows",
        ],
    );
    assert!(output.is_ok(), "{output:?}");
}

#[cfg(feature = "jit")]
#[test]
fn unwrapping_the_wrong_variant_fails_the_same() {
    let output = check(
        "unwrap error",
        "fn first(xs: Option[List[Int]]) -> Int:
    return unwrap(xs)[0]

fn main() -> Unit:
    print(first(Some([1])))
    print(first(None))
",
        &["first"],
    );
    assert!(output.is_err());
}

#[cfg(feature = "jit")]
#[test]
fn options_and_results_with_lists_survive_a_safepoint() {
    let source = "fn churn(n: Int) -> Int:
    let found: Option[List[List[Int]]] = Some([[1, 2], [3]])
    let ints: Option[List[Int]] = Some([4, 5, 6])
    let floats: Result[List[Float64], Text] = Ok([0.5, 1.5])
    var total = 0
    var i = 0
    while i < n:
        let t = \"item-\" + int_to_text(i)
        set total = total + len(t) + len(unwrap(found)) + len(unwrap(ints)) + len(unwrap(floats))
        set i = i + 1
    return total + unwrap(found)[0][1] + unwrap(ints)[2]

fn main() -> Unit:
    print(churn(9000))
    print(churn(12000))
";
    check_reclaims("option safepoint", source, "churn");
}

#[cfg(feature = "jit")]
#[test]
fn a_list_bound_from_an_unwrap_is_read_in_machine_code() {
    let output = check(
        "bound unwrap",
        "fn total(o: Option[List[Int]]) -> Int:
    let xs = unwrap(o)
    return len(xs) + xs[0]

fn from_result(r: Result[List[Int], Text]) -> Int:
    let xs = unwrap(r)
    return len(xs)

fn main() -> Unit:
    print(total(Some([5, 6, 7])))
    print(from_result(Ok([1, 2])))
",
        &["total", "from_result"],
    );
    assert_eq!(output.unwrap(), "8\n2\n");
}

#[cfg(feature = "jit")]
#[test]
fn pushing_to_a_list_bound_from_an_unwrap_agrees_across_tiers() {
    // The Option still holds the list, so the push copies it; machine code leaves this to the
    // interpreter, where the holder count is exact.
    let output = same_tiers(
        "push after unwrap",
        "fn grow(o: Option[List[Int]]) -> Int:
    let xs = unwrap(o)
    let ys = list_push(xs, 9)
    return len(ys) + len(unwrap(o))

fn main() -> Unit:
    print(grow(Some([1, 2, 3])))
",
        false,
    );
    assert_eq!(output.unwrap(), "7\n");
}

#[cfg(feature = "jit")]
#[test]
fn a_function_that_returns_a_list_it_did_not_make() {
    let output = check(
        "returns a parameter",
        "fn identity_list(xs: List[Int]) -> List[Int]:
    return xs

fn identity_rows(xs: List[List[Int]]) -> List[List[Int]]:
    return xs

fn through(xs: List[Int]) -> List[Int]:
    return identity_list(identity_list(xs))

fn first_or(xs: List[Int], ys: List[Int], pick: Bool) -> List[Int]:
    if pick:
        return xs
    return ys

fn captured(xs: List[Int]) -> Int:
    fn get(i: Int) -> List[Int]:
        return xs
    return len(get(0))

fn reads(xs: List[Int]) -> Int:
    let ys = identity_list(xs)
    return len(ys) + ys[0]

fn main() -> Unit:
    let a = [3, 4, 5]
    print(identity_list(a))
    print(identity_rows([[1], [2, 3]]))
    print(through(a))
    print(first_or(a, [9], true))
    print(first_or(a, [9], false))
    print(captured(a))
    print(reads(a))
",
        &[
            "identity_list",
            "identity_rows",
            "through",
            "first_or",
            "captured",
            "reads",
        ],
    );
    assert_eq!(
        output.unwrap(),
        "[3, 4, 5]\n[[1], [2, 3]]\n[3, 4, 5]\n[3, 4, 5]\n[9]\n3\n6\n"
    );
}

#[cfg(feature = "jit")]
#[test]
fn updates_to_a_list_a_function_returned_agree_across_tiers() {
    // The returned list is the argument, still held by the caller: the update copies it. The
    // interpreter counts the holders; machine code leaves these functions to it.
    let output = same_tiers(
        "update returned",
        "fn identity_list(xs: List[Int]) -> List[Int]:
    return xs

fn pushes(xs: List[Int]) -> List[Int]:
    let ys = identity_list(xs)
    return list_push(ys, 9)

fn sets(xs: List[Int]) -> List[Int]:
    let ys = identity_list(xs)
    return list_set(ys, 0, 9)

fn pushes_fresh() -> List[Int]:
    let ys = identity_list([1, 2])
    return list_push(ys, 9)

fn main() -> Unit:
    let a = [3, 4, 5]
    let b = pushes(a)
    print(b)
    print(a)
    print(sets(a))
    print(a)
    print(pushes_fresh())
",
        false,
    );
    assert_eq!(
        output.unwrap(),
        "[3, 4, 5, 9]\n[3, 4, 5]\n[9, 4, 5]\n[3, 4, 5]\n[1, 2, 9]\n"
    );
}
