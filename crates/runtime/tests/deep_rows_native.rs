//! Rows of text, and lists three deep, updated in machine code (`set rows[i][j] = text`,
//! `set c[i][j][k] = v`), with rows and planes that have names of their own. Every program runs on
//! both tiers with the same output, errors and charges; `work` is asserted to be machine code and
//! is not left while it runs.

#![cfg(feature = "jit")]

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{build_artifact, same_tiers};

fn run(label: &str, body: &str, argument: i64, leaves: bool) -> Result<String, String> {
    let source = format!(
        "fn work(n: Int) -> Int:\n{body}\n\nfn main() -> Int:\n    print(work({argument}))\n    return 0\n"
    );
    let mut instance = Runtime::new()
        .load(build_artifact(&source), HostPolicy::default())
        .expect("loads");
    let _ = instance.invoke("main", vec![]);
    assert!(
        instance
            .native_function_names()
            .iter()
            .any(|name| name == "work"),
        "{label}: not machine code: {}\n{source}",
        instance.native_compile_profile()
    );
    if !leaves {
        assert_eq!(
            instance.native_deoptimizations(),
            0,
            "{label}: machine code is left: {}",
            instance.native_deoptimization_sites()
        );
    }
    same_tiers(label, &source, true)
}

fn gives(label: &str, body: &str, argument: i64, expected: i64) {
    assert_eq!(
        run(label, body, argument, false),
        Ok(format!("{expected}\n")),
        "{label}"
    );
}

#[test]
fn an_item_of_a_row_of_text_is_updated() {
    gives(
        "in place",
        "    var rows = [[\"a\", \"b\"], [\"c\", \"dd\"]]\n    for k in range(n):\n        set rows[k % 2][1] = int_to_text(k)\n    return len(rows[0][1]) * 100 + len(rows[1][1]) * 10 + len(rows[1][0])",
        11,
        211,
    );
    gives(
        "a row with a name",
        "    let rows = [[\"a\", \"b\"], [\"c\", \"dd\"]]\n    var t = 0\n    for k in range(n):\n        var row = rows[k % 2]\n        set row[0] = \"zz\"\n        set row = list_push(row, int_to_text(k))\n        set t += len(row[0]) * 10 + len(row) + len(rows[0][0])\n    return t",
        5,
        120,
    );
    gives(
        "a list of rows with two names",
        "    var rows = [[\"a\", \"b\"], [\"c\", \"dd\"]]\n    var t = 0\n    for k in range(n):\n        let old = rows\n        set rows[0][0] = rows[0][0] + \"x\"\n        set t += len(rows[0][0]) * 10 + len(old[0][0])\n    return t",
        4,
        150,
    );
    gives(
        "rows put in and pushed",
        "    var rows: List[List[Text]] = []\n    var row = [\"r\"]\n    for k in range(n):\n        set rows = list_push(rows, row)\n        set row[0] = int_to_text(k)\n        set rows[k] = [\"new\", row[0]]\n        set rows[0][0] = \"long\"\n    return len(rows) * 100 + len(rows[0][0]) * 10 + len(rows[n - 1])",
        6,
        642,
    );
}

#[test]
fn a_list_three_deep_is_updated() {
    let cube = "    var c = [[[1, 2], [3, 4]], [[5, 6], [7, 8]]]\n";
    gives(
        "in place",
        &format!("{cube}    for k in range(n):\n        set c[k % 2][1][0] = c[0][k % 2][1] + 1\n        set c[0][0][1] += k\n    return c[0][0][0] * 1000 + c[0][1][0] * 100 + c[1][1][0]"),
        4,
        1405,
    );
    gives(
        "built by pushes",
        "    var c: List[List[List[Int]]] = []\n    for i in range(n):\n        var p: List[List[Int]] = []\n        for j in range(3):\n            set p = list_push(p, [i, j])\n        set c = list_push(c, p)\n        set c[i][0][0] = 9\n    return c[n - 1][2][0] * 100 + c[1][0][0] * 10 + len(c)",
        5,
        495,
    );
    gives(
        "the list, a plane and a row with names",
        &format!("{cube}    var t = 0\n    for k in range(n):\n        let old = c\n        var plane = c[k % 2]\n        var row = plane[1]\n        set row[0] = 50\n        set plane[0][1] = k\n        set c[k % 2][1][1] = k * 2\n        set t += old[k % 2][1][1] + row[0] + plane[0][1] + plane[1][0]\n        if k == 2:\n            set c[0] = plane\n    return t * 100 + c[0][0][1] * 10 + c[1][1][1]"),
        5,
        29726,
    );
    gives(
        "floats and text",
        "    var f = [[[0.5], [1.5]], [[2.5], [3.5]]]\n    var s = [[[\"a\"], [\"b\"]], [[\"c\"], [\"d\"]]]\n    for k in range(n):\n        set f[k % 2][1][0] = int_to_float(k)\n        set s[k % 2][0][0] = s[k % 2][0][0] + \"x\"\n    if f[0][1][0] == 4.0 and f[1][1][0] == 3.0 and f[0][0][0] == 0.5:\n        return len(s[0][0][0]) * 10 + len(s[1][0][0])\n    return 0",
        5,
        43,
    );
}

/// Loops long enough to let go of what they leave behind: the lists stay where they are, with
/// every name of each.
#[test]
fn rows_and_planes_stay_where_they_are_while_a_loop_runs() {
    for (label, body, expected) in [
        ("text", "    var rows = [[\"a\", \"b\"], [\"c\", \"dd\"]]\n    var same = rows[1]\n    for k in range(n):\n        set rows[k % 2][1] = int_to_text(k)\n        if k % 1000 == 999:\n            set same = rows[0]\n            set same[0] = \"new\"\n    return len(rows[0][1]) * 100 + len(rows[0][0]) * 10 + len(same[0])", 513),
        ("planes", "    var c = [[[1, 2], [3, 4]], [[5, 6], [7, 8]]]\n    var p = c[1]\n    for k in range(n):\n        let old = c\n        set c[k % 2][1][0] = k\n        set p[0][0] = old[0][1][0] % 10\n    return c[0][1][0] + p[0][0]", 19998 + 8),
    ] {
        let source = format!("fn work(n: Int) -> Int:\n{body}\n\nfn main() -> Int:\n    print(work(20000))\n    return 0\n");
        let policy = || HostPolicy {
            instruction_limit: 100_000_000,
            allocation_limit_bytes: 1 << 30,
            ..HostPolicy::default()
        };
        let mut instance = Runtime::new()
            .load(build_artifact(&source), policy())
            .expect("loads");
        let before = guion_runtime::native_safepoint_reclamations();
        instance.invoke("main", vec![]).expect(label);
        assert_eq!(instance.take_output(), format!("{expected}\n"), "{label}");
        assert_eq!(instance.native_deoptimizations(), 0, "{label}");
        assert!(
            guion_runtime::native_safepoint_reclamations() > before,
            "{label}: nothing was let go of"
        );
    }
}

#[test]
fn leaving_machine_code_keeps_every_name_of_a_row() {
    for (label, before, change) in [
        ("text rows", "    var rows = [[\"a\"], [\"b\"]]\n    let row = rows[1]\n    print(len(row))\n", "set rows[1][0] = \"q\""),
        ("planes", "    var rows = [[[1], [2]], [[3], [4]]]\n    let plane = rows[1]\n    print(len(plane))\n", "set rows[1][0][0] = 7"),
    ] {
        let body = format!("{before}    var z = 1\n    for k in range(n):\n        set z = z * 1000003\n        if k == 7:\n            {change}\n    print(z)\n    return len(rows[1])");
        run(label, &body, 12, true).expect(label);
    }
}

/// A function that names a row may print it, and may keep lists in a map as well.
#[test]
fn a_named_row_beside_maps_and_prints() {
    let printed = run(
        "printed",
        "    let g = [[1, 2], [5, 6]]\n    var r = g[1]\n    for k in range(n):\n        set r[0] = k\n        if k == 2:\n            print(r)\n            print(g)\n    return 0",
        4,
        false,
    );
    assert_eq!(printed, Ok("[2, 6]\n[[1, 2], [5, 6]]\n0\n".to_owned()));
    gives(
        "a map of lists",
        "    var g = [[1, 2], [5, 6]]\n    var r = g[1]\n    var m: Map[Text, List[Int]] = {}\n    set m[\"a\"] = [1, 2]\n    for k in range(n):\n        set r[0] = k\n        set m[\"a\"][1] += k\n        set g[k % 2] = r\n        set g[0][1] = m[\"a\"][1]\n    return g[0][1] * 100 + r[0] * 10 + g[1][0]",
        4,
        833,
    );
    gives(
        "a map literal of lists",
        "    let g = [[1, 2], [5, 6]]\n    var r = g[1]\n    var q = {0: [1, 2], 1: [5, 6]}\n    for k in range(n):\n        set r[0] = k\n        set q[k % 2][0] = r[0] + g[1][0]\n    return q[0][0] * 10 + q[1][0]",
        4,
        78,
    );
}
