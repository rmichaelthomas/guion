//! The functions that change lists, maps and sets (`list_insert`, `set_add`, `map_remove` and the
//! others) and updates of a nested value (`set grid[i][j] = v`) in machine code. Every program
//! runs on both tiers with the same output, errors, positions and limits, and the function that
//! matters is asserted to be machine code.

#![cfg(feature = "jit")]

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{build_artifact, same_tiers};

/// The body of `work(n)`, run as `work(argument)` in both tiers; `work` must be machine code.
fn check(label: &str, declarations: &str, body: &str, argument: i64) -> Result<String, String> {
    let source = format!(
        "{declarations}\nfn work(n: Int) -> Int:\n{body}\n\nfn main() -> Int:\n    print(work({argument}))\n    return 0\n"
    );
    let mut instance = Runtime::new()
        .load(
            build_artifact(&source),
            HostPolicy {
                instruction_limit: 50_000_000,
                ..HostPolicy::default()
            },
        )
        .expect("loads");
    let _ = instance.invoke("main", vec![]);
    let names = instance.native_function_names();
    assert!(
        names.iter().any(|name| name == "work"),
        "{label}: not machine code: {}\n{source}",
        instance.native_compile_profile()
    );
    same_tiers(label, &source, true)
}

fn gives(label: &str, declarations: &str, body: &str, argument: i64, expected: &str) {
    assert_eq!(
        check(label, declarations, body, argument),
        Ok(format!("{expected}\n")),
        "{label}"
    );
}

fn fails(label: &str, declarations: &str, body: &str, argument: i64, code: &str) {
    let error = check(label, declarations, body, argument).expect_err(label);
    assert!(error.starts_with(code), "{label}: {error}");
}

const GRID: &str = "    var grid: List[List[Int]] = []
    for r in range(4):
        var row: List[Int] = []
        for c in range(5):
            set row = list_push(row, r * c)
        set grid = list_push(grid, row)
";

fn on_grid(rest: &str) -> String {
    format!("{GRID}{rest}")
}

#[test]
fn a_matrix_is_updated_in_a_double_loop() {
    gives(
        "matrix",
        "",
        &on_grid(
            "    for k in range(n):
        for i in range(4):
            for j in range(5):
                set grid[i][j] = grid[i][j] + i * j + k
    var t = 0
    for i in range(4):
        for j in range(5):
            set t = t * 3 % 100003 + grid[i][j]
    return t",
        ),
        6,
        "70202",
    );
}

#[test]
fn rows_of_floats_and_bools_are_updated() {
    gives(
        "floats",
        "",
        "    var grid: List[List[Float64]] = [[1.5, 2.5], [0.25, 4.0]]
    for k in range(n):
        set grid[k % 2][1] = grid[k % 2][0] * 2.0 + grid[1 - k % 2][1]
    if grid[0][1] > grid[1][1]:
        return 1
    return 2",
        5,
        "1",
    );
    gives(
        "bools",
        "",
        "    var grid: List[List[Bool]] = [[true, false], [false, false]]
    for k in range(n):
        set grid[k % 2][1] = not grid[k % 2][1]
    var t = 0
    if grid[0][1]:
        set t = t + 1
    if grid[1][1]:
        set t = t + 2
    return t",
        5,
        "1",
    );
}

#[test]
fn a_list_of_rows_with_two_names_is_copied_once() {
    for (label, rest, expected) in [
        (
            "a second name",
            "    let kept = grid
    set grid[1][2] = 100
    set grid[1][3] = 200
    set grid[2][2] = 300
    return kept[1][2] + kept[1][3] + kept[2][2] + grid[1][2] + grid[1][3] + grid[2][2]",
            "609",
        ),
        (
            "the next generation",
            "    for k in range(n):
        var next = grid
        for i in range(4):
            for j in range(5):
                set next[i][j] = grid[(i + 1) % 4][j] + grid[i][(j + 1) % 5]
        set grid = next
    return grid[0][0] + grid[3][4] * 7",
            "237",
        ),
        (
            "a row with a name",
            "    let row = grid[2]
    set grid[2][1] = 50
    return row[1] * 1000 + grid[2][1]",
            "2050",
        ),
        (
            "one row twice in the list",
            "    var row = [1, 2, 3]
    var both: List[List[Int]] = [row, row]
    set both[0][0] = 9
    set both[1][1] = 8
    return both[0][0] * 100 + both[1][0] * 10 + both[1][1] + both[0][1] + row[0]",
            "921",
        ),
        (
            "a row pushed and named",
            "    var row = [1, 2, 3]
    set grid = list_push(grid, row)
    set grid[4][0] = 7
    return row[0] * 10 + grid[4][0]",
            "17",
        ),
        (
            "a row put in another list",
            "    var other: List[List[Int]] = []
    set other = list_push(other, grid[1])
    set grid[1][1] = 70
    set other[0][1] = 80
    return grid[1][1] * 100 + other[0][1]",
            "7080",
        ),
        (
            "swapped rows",
            "    let first = grid[0]
    set grid[0] = grid[3]
    set grid[3] = first
    set grid[0][1] = grid[0][1] + 40
    set grid[3][1] = grid[3][1] + 50
    return grid[0][1] * 100 + grid[3][1]",
            "4350",
        ),
    ] {
        gives(label, "", &on_grid(rest), 4, expected);
    }
}

#[test]
fn a_list_of_rows_handed_in_is_copied_when_the_caller_holds_it() {
    let source = "fn work(given: List[List[Int]]) -> Int:
    var grid = given
    for i in range(len(grid)):
        set grid[i][0] = grid[i][0] + 10
    return grid[0][0] * 100 + given[0][0]

fn make(n: Int) -> List[List[Int]]:
    var rows: List[List[Int]] = []
    for i in range(n):
        set rows = list_push(rows, [i, i + 1])
    return rows

fn main() -> Int:
    let held = make(3)
    print(work(held))
    print(held[0][0])
    print(work(make(2)))
    print(work([[5, 6], [7, 8]]))
    return 0
";
    assert_eq!(
        same_tiers("handed in", source, true),
        Ok("1000\n0\n1000\n1505\n".to_owned())
    );
}

#[test]
fn a_constant_never_changes() {
    for (label, declarations, body, expected) in [
        (
            "constant rows",
            "let TABLE = [[1, 2], [3, 4]]",
            "    var t = 0
    for k in range(n):
        var grid = TABLE
        set grid[1][0] = grid[1][0] + k
        set t = t + grid[1][0] + TABLE[1][0]
    return t",
            "21",
        ),
        (
            "constant list",
            "let NUMBERS = [1, 2, 3]",
            "    var xs = NUMBERS
    set xs = list_insert(xs, 1, 9)
    set xs = list_remove(xs, 0)
    return xs[0] * 100 + len(NUMBERS) * 10 + NUMBERS[1]",
            "932",
        ),
        (
            "constant set",
            "let SEEN = set_of([1, 2])",
            "    var s = SEEN
    for k in range(n):
        set s = set_add(s, k)
    set s = set_remove(s, 1)
    return len(s) * 10 + len(SEEN)",
            "22",
        ),
        (
            "constant map",
            "let AGES = {\"a\": 1, \"b\": 2}",
            "    var m = AGES
    set m = map_remove(m, \"a\")
    return len(m) * 10 + len(AGES)",
            "12",
        ),
    ] {
        gives(label, declarations, body, 3, expected);
    }
}

#[test]
fn list_insert_and_list_remove() {
    for (item, first, second, test) in [
        ("Int", "5", "7", "xs[0] == 7"),
        ("Float64", "5.5", "7.25", "xs[0] == 7.25"),
        ("Bool", "true", "false", "not xs[0]"),
        ("Text", "\"é\"", "\"zz\"", "xs[0] == \"zz\""),
        ("List[Int]", "[1, 2]", "[3]", "len(xs[0]) == 1"),
    ] {
        gives(
            item,
            "",
            &format!(
                "    var xs: List[{item}] = []
    for k in range(n):
        set xs = list_insert(xs, k // 2, {first})
        set xs = list_insert(xs, len(xs), {second})
        set xs = list_remove(xs, 0)
        if k % 3 == 2:
            set xs = list_remove(xs, len(xs) - 1)
    if len(xs) > 0 and {test}:
        return len(xs)
    return 0 - len(xs)"
            ),
            4,
            "-3",
        );
    }
}

#[test]
fn a_list_with_another_name_is_copied_by_an_update() {
    for (label, body, expected) in [
        (
            "after a loop over it",
            "    var xs: List[Int] = []
    for i in range(n):
        set xs = list_push(xs, i * 3)
    var t = 0
    for i, x in enumerate(xs):
        set t = t + i * x
    set xs = list_push(xs, 1)
    set xs[0] = 5
    set xs = list_insert(xs, 1, 6)
    set xs = list_remove(xs, 2)
    return t * 100 + xs[0] + xs[1] + len(xs)",
            "4216",
        ),
        (
            "within a loop over it",
            "    var xs = [1, 2, 3, 4]
    var t = 0
    for k in range(n):
        for i, x in enumerate(xs):
            set xs[i] = x + k
            set t = t + xs[i]
    return t",
            "80",
        ),
        (
            "two names",
            "    var xs = [1, 2, 3]
    var ys = xs
    for k in range(n):
        set ys[0] = ys[0] + 1
        set xs = list_push(xs, k)
        if k % 2 == 1:
            set ys = xs
    return ys[0] * 100 + xs[0] * 10 + len(xs) + len(ys)",
            "124",
        ),
        (
            "a copy beside the list",
            "    var xs = [1, 2, 3]
    let ys = list_insert(xs, 0, 9)
    let zs = list_remove(xs, 0)
    set xs[0] = 4
    return ys[1] * 100 + zs[0] * 10 + xs[0]",
            "124",
        ),
    ] {
        gives(label, "", body, 4, expected);
    }
}

#[test]
fn map_functions() {
    for (label, body, expected) in [
        (
            "map_remove",
            "    var m: Map[Text, Int] = {}
    for i in range(n):
        set m = map_set(m, int_to_text(i), i)
    for i in range(n // 2):
        set m = map_remove(m, int_to_text(i * 2))
    set m = map_remove(m, \"absent\")
    return len(m) * 100 + m[\"3\"]",
            "403",
        ),
        (
            "map_remove with another name",
            "    var m: Map[Text, Int] = {}
    set m = map_set(m, \"a\", 1)
    set m = map_set(m, \"b\", 2)
    let kept = m
    set m = map_remove(m, \"a\")
    set m = map_remove(m, \"b\")
    let other = map_remove(kept, \"a\")
    return len(m) * 100 + len(kept) * 10 + len(other)",
            "21",
        ),
        (
            "map_values",
            "    var m: Map[Text, Int] = {}
    var t = 0
    for i in range(n):
        set m = map_set(m, int_to_text(i % 3), i)
        for v in map_values(m):
            set t = t + v
    return t",
            "64",
        ),
        (
            "an Int map",
            "    var m: Map[Int, Float64] = {}
    for i in range(n):
        set m = map_set(m, (i * 7) % 11 - 4, 0.5)
    set m = map_remove(m, 3)
    var t = 0
    for k in map_keys(m):
        set t = t * 3 + k
    for k, v in m:
        if v > 0.0:
            set t = t + k
    return t * 10 + len(map_values(m))",
            "-34093",
        ),
        (
            "text values",
            "    var m: Map[Text, Text] = {}
    set m = map_set(m, \"a\", \"x\")
    set m = map_set(m, \"b\", \"yy\")
    let vs = map_values(m)
    return len(vs[0]) + len(vs[1]) + n",
            "11",
        ),
    ] {
        gives(label, "", body, 8, expected);
    }
}

#[test]
fn set_functions() {
    for (label, body, expected) in [
        (
            "numbers",
            "    var s: Set[Int] = set_new()
    var t = 0
    for i in range(n):
        set s = set_add(s, i * i % 7)
        if i in s:
            set t = t + 1
        if (i + 1) not in s:
            set t = t + 10
        set s = set_remove(s, i % 4)
    for x in s:
        set t = t * 2 + x
    return t * 10 + len(s)",
            "5903",
        ),
        (
            "texts",
            "    var s: Set[Text] = set_of([\"b\", \"a\"])
    for i in range(n):
        set s = set_add(s, int_to_text(i % 3))
    set s = set_remove(s, \"b\")
    var t = 0
    for x in s:
        set t = t * 10 + len(x)
    if \"a\" in s:
        return t
    return 0",
            "1111",
        ),
        (
            "two sets",
            "    let a = set_of([1, 2, 3, n])
    let b = set_of([2, 3, 4])
    let u = set_union(a, b)
    let i = set_intersection(a, b)
    let d = set_difference(a, b)
    return len(u) * 100 + len(i) * 10 + len(d)",
            "522",
        ),
        (
            "in place, with other names",
            "    var a: Set[Int] = set_of([1, 2])
    let kept = a
    var b = a
    for i in range(n):
        set a = set_union(a, set_of([i, i + 1]))
        set b = set_intersection(a, b)
        set a = set_difference(a, set_of([i]))
    return len(a) * 100 + len(b) * 10 + len(kept)",
            "102",
        ),
    ] {
        gives(label, "", body, 8, expected);
    }
}

#[test]
fn an_error_is_the_interpreters() {
    let grid = |rest: &str| on_grid(&format!("{rest}\n    return 0"));
    for (label, body, code) in [
        (
            "no such row",
            grid("    set grid[1][1] = 5\n    set grid[n][0] = 1"),
            "R_LIST_INDEX",
        ),
        (
            "no such item",
            grid("    set grid[1][1] = 5\n    set grid[0][n] = 1"),
            "R_LIST_INDEX",
        ),
        (
            "a negative row",
            grid("    set grid[0 - n][0] = 1"),
            "R_LIST_INDEX",
        ),
        (
            "list_insert past the end",
            "    var xs = [1]\n    set xs = list_insert(xs, n, 1)\n    return 0".to_owned(),
            "R_LIST_INDEX",
        ),
        (
            "list_remove past the end",
            "    var xs = [1]\n    set xs = list_remove(xs, 1)\n    return 0".to_owned(),
            "R_LIST_INDEX",
        ),
    ] {
        fails(label, "", &body, 8, code);
    }
}

#[test]
fn a_big_number_is_put_in_a_row() {
    let result = check(
        "a big number",
        "",
        &on_grid(
            "    for k in range(n):
        set grid[1][1] = grid[1][1] * 1000000007 + 1
    return grid[1][1] % 1000",
        ),
        6,
    );
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn what_reads_a_list_map_or_set_stays_in_machine_code() {
    for (label, body, expected) in [
        (
            "slices",
            "    let xs = list_range(0, n)
    var t = 0
    for i in range(n):
        let part = xs[i:n]
        set t = t + len(part) + len(xs[:i])
    return t",
            "64",
        ),
        (
            "in a list",
            "    let xs = [1, 3, 5]
    var t = 0
    for i in range(n):
        if i in xs:
            set t = t + 1
        if i not in xs:
            set t = t + 10
    return t",
            "53",
        ),
        (
            "map entries",
            "    var m: Map[Text, Int] = {}
    set m = map_set(m, \"b\", 2)
    set m = map_set(m, \"a\", 1)
    var t = n
    for k, v in m:
        set t = t * 10 + v + len(k)
    return t",
            "823",
        ),
    ] {
        gives(label, "", body, 8, expected);
    }
    gives(
        "tuples",
        "fn pair(a: Int, b: Int) -> (Int, Int):\n    return (b, a + b)\n",
        "    var a = 0
    var b = 1
    for i in range(n):
        let x, y = pair(a, b)
        set a = x
        set b = y
    return a",
        8,
        "21",
    );
}

/// A row read out of a list of rows and given a name.
#[test]
fn a_row_is_read_under_a_name() {
    for (label, rest, expected) in [
        (
            "for row in grid",
            "    var t = 0
    for k in range(n):
        for row in grid:
            for x in row:
                set t = t + x * k
    return t",
            "360",
        ),
        (
            "kept while the list changes",
            "    let row = grid[3]
    var t = 0
    for k in range(n):
        let first = grid[k % 4]
        set grid[k % 4] = [k]
        set grid = list_push(grid, first)
        set t = t + len(first) + len(grid[k % 4])
    return t * 100 + row[4] + len(grid)",
            "2420",
        ),
        (
            "put in another list",
            "    var other: List[List[Int]] = []
    for k in range(n):
        let row = grid[k % 4]
        set other = list_push(other, row)
        set grid[k % 4][0] = k
        set other[0][1] = other[0][1] + 5
    return other[1][0] * 100 + other[0][1] * 10 + grid[1][0]",
            "201",
        ),
        (
            "handed to a function",
            "    var t = 0
    for i, row in enumerate(grid):
        set t = t + total(row) * i
        let more = with_one(row)
        set t = t + len(more)
    return t",
            "164",
        ),
    ] {
        gives(
            label,
            "fn total(xs: List[Int]) -> Int:
    var t = 0
    for x in xs:
        set t = t + x
    return t

fn with_one(xs: List[Int]) -> List[Int]:
    return list_push(xs, 1)
",
            &on_grid(rest),
            4,
            expected,
        );
    }
}

/// A long loop leaves nothing behind: with a limit on live memory far under what the copies of
/// every turn come to, the program still finishes, and as the interpreter does.
#[test]
fn a_long_loop_lets_go_of_what_it_copied() {
    for (label, body) in [
        (
            "rows",
            "    var grid: List[List[Int]] = [list_range(0, 64), list_range(0, 64)]
    var t = 0
    for k in range(n):
        let kept = grid
        set grid[k % 2][k % 64] = k
        set t = (t + kept[k % 2][k % 64]) % 1000003
    return t + grid[1][1]",
        ),
        (
            "lists",
            "    var xs = list_range(0, 64)
    var t = 0
    for k in range(n):
        let kept = xs
        set xs[k % 64] = k
        set xs = list_insert(xs, 0, k)
        set xs = list_remove(xs, 1)
        set t = (t + kept[k % 64]) % 1000003
    return t + xs[1]",
        ),
        (
            "sets",
            "    var s: Set[Int] = set_of([1, 2, 3, 4, 5, 6, 7, 8])
    var t = 0
    for k in range(n):
        let kept = s
        set s = set_add(s, k % 50)
        set s = set_remove(s, (k + 7) % 50)
        if (k % 50) in kept:
            set t = t + 1
    return t + len(s)",
        ),
    ] {
        let source = format!(
            "fn work(n: Int) -> Int:\n{body}\n\nfn main() -> Int:\n    print(work(60000))\n    return 0\n"
        );
        let run = |runtime: Runtime| {
            let mut instance = runtime
                .load(
                    build_artifact(&source),
                    HostPolicy {
                        instruction_limit: 100_000_000,
                        allocation_limit_bytes: 1 << 34,
                        ..HostPolicy::default()
                    },
                )
                .expect("loads");
            let result = instance.invoke("main", vec![]);
            assert!(result.is_ok(), "{label}: {result:?}");
            (
                instance.take_output(),
                instance
                    .native_function_names()
                    .contains(&"work".to_owned()),
                instance.native_deoptimizations(),
            )
        };
        let (native, machine_code, left) = run(Runtime::new());
        let (vm, _, _) = run(Runtime::vm_only());
        assert_eq!(native, vm, "{label}");
        assert!(machine_code, "{label}: not machine code");
        assert_eq!(left, 0, "{label}: left machine code");
    }
}

/// Small pseudo-random numbers, the same on every run.
struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) % sides
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.roll(from.len() as u64) as usize]
    }
}

/// One statement that updates, copies or reads the lists, rows, sets and maps of a program.
fn statement(dice: &mut Dice, depth: usize, out: &mut String, names: &mut usize) {
    let indent = "    ".repeat(depth);
    let (xs, grid, set) = (
        dice.pick(&["a", "b"]),
        dice.pick(&["g", "h"]),
        dice.pick(&["s", "q"]),
    );
    let (i, j, v) = (dice.roll(3), dice.roll(2), dice.roll(9));
    let line = match dice.roll(if depth < 3 { 25 } else { 22 }) {
        0 => format!("set {xs}[{i} % len({xs})] = k + {v}"),
        1 => format!("set {xs} = list_push({xs}, k * {v})"),
        2 => format!("set {xs} = list_insert({xs}, {i} % len({xs}), t % 100)"),
        3 => {
            format!("if len({xs}) > 2:\n{indent}    set {xs} = list_remove({xs}, {i} % len({xs}))")
        }
        4 => "set a = b".to_owned(),
        5 => "set b = a".to_owned(),
        6 | 7 => format!("set {grid}[{i}][{j}] = {grid}[{i}][{j}] + k + {v}"),
        8 => "set g = h".to_owned(),
        9 => "set h = g".to_owned(),
        10 => format!("set {grid}[{i}] = [k, {v}, t % 7]"),
        11 => {
            let other = dice.pick(&["g", "h"]);
            format!("set {grid}[{i}] = {other}[{}]", dice.roll(3))
        }
        12 => {
            *names += 1;
            format!(
                "let r{names} = {grid}[{i}]\n{indent}set {grid}[{i}][0] = {v}\n{indent}set t = (t * 3 + r{names}[0]) % 10007"
            )
        }
        13 => format!("set {set} = set_add({set}, (k + {v}) % 8)"),
        14 => format!("set {set} = set_remove({set}, (k * {v}) % 8)"),
        15 => dice
            .pick(&["set s = q", "set q = s", "set s = set_union(s, q)"])
            .to_owned(),
        16 => format!("if {v} in {set}:\n{indent}    set t = t + 1"),
        17 => format!(
            "set m = map_set(m, int_to_text({v}), k)\n{indent}set m = map_remove(m, \"{i}\")"
        ),
        18 => format!("set {xs} = {grid}[{i}]\n{indent}set {xs}[{j}] = k + {v}"),
        19 => format!("set {grid}[{i}] = {xs}"),
        20 => {
            *names += 1;
            format!(
                "var r{names} = {grid}[{i}]\n{indent}set r{names}[{j}] = {v}\n{indent}set {grid}[{}] = r{names}\n{indent}set r{names}[0] = t % 50",
                dice.roll(3)
            )
        }
        21 => format!("set {grid} = list_push({grid}, {xs})"),
        22 => {
            *names += 1;
            let mut inner = format!("for z{names} in range({}):", 1 + dice.roll(3));
            for _ in 0..1 + dice.roll(3) {
                inner.push('\n');
                statement(dice, depth + 1, &mut inner, names);
            }
            inner
        }
        23 => {
            *names += 1;
            let mut inner = format!("for x{names} in list_slice({xs}, 0, 2):\n{indent}    set t = (t * 5 + x{names}) % 10007");
            inner.push('\n');
            statement(dice, depth + 1, &mut inner, names);
            inner
        }
        _ => {
            *names += 1;
            format!("for i{names}, x{names} in enumerate({xs}):\n{indent}    set t = (t + i{names} * x{names}) % 10007")
        }
    };
    out.push_str(&indent);
    out.push_str(&line);
}

#[test]
fn random_programs_agree_with_the_interpreter() {
    // More of them with COLLECTIONS_PROGRAMS, for a longer search.
    let programs = std::env::var("COLLECTIONS_PROGRAMS")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(40_u64);
    let mut in_machine_code = 0_u64;
    for seed in 0..programs {
        let mut dice = Dice(seed * 7919 + 1);
        for _ in 0..4 {
            dice.roll(2);
        }
        let mut body = String::new();
        let mut names = 0;
        for _ in 0..4 + dice.roll(6) {
            statement(&mut dice, 2, &mut body, &mut names);
            body.push('\n');
        }
        let source = format!(
            "fn work(n: Int) -> Int:
    var a = [1, 2, 3]
    var b = [4, 5]
    var g: List[List[Int]] = [[1, 2], [3, 4], [5, 6]]
    var h: List[List[Int]] = [[7, 8], [9, 10], [11, 12]]
    var s = set_of([1, 2])
    var q = set_of([3])
    var m: Map[Text, Int] = {{}}
    var t = 0
    for k in range(n):
{body}    for i in range(3):
        set t = (t * 7 + g[i][0] + g[i][1] * 3 + h[i][0] * 5 + h[i][1]) % 1000003
    for x in a:
        set t = (t * 7 + x) % 1000003
    for x in b:
        set t = (t * 7 + x) % 1000003
    for x in s:
        set t = (t * 7 + x) % 1000003
    for x in q:
        set t = (t * 7 + x) % 1000003
    return t * 100 + len(m)

fn main() -> Int:
    print(work(4))
    return 0
"
        );
        let mut instance = Runtime::new()
            .load(build_artifact(&source), HostPolicy::default())
            .expect("loads");
        let _ = instance.invoke("main", vec![]);
        if instance
            .native_function_names()
            .contains(&"work".to_owned())
        {
            in_machine_code += 1;
        } else if std::env::var("COLLECTIONS_TRACE").is_ok() {
            eprintln!("{seed}: {}\n{source}", instance.native_compile_profile());
        }
        let result = same_tiers(&format!("random program {seed}"), &source, false);
        assert!(result.is_ok(), "{seed}: {result:?}\n{source}");
    }
    assert!(
        in_machine_code * 10 >= programs * 9,
        "{in_machine_code} of {programs} in machine code"
    );
}

/// A map is updated in place beside a set or a record that holds other maps, and copied when that
/// record holds the map itself.
#[test]
fn a_map_is_updated_beside_values_that_hold_maps() {
    let source = |before: &str, line: &str| {
        format!(
            "record Held:
    names: Map[Text, Int]

fn work(n: Int) -> Int:
    var m: Map[Text, Int] = {{}}
{before}
    for k in range(n):
        set m = map_set(m, int_to_text(k), k)
{line}
    return len(m)

fn main() -> Int:
    print(work(30))
    return 0
"
        )
    };
    for (name, before, line) in [
        ("a set", "    let q = set_of([3])", "        if k in q:\n            print(k)"),
        ("a record", "    let h = Held({\"a\": 1})", "        if k == 9:\n            print(len(h.names))"),
        ("the map itself", "    var h = Held(m)", "        set h = Held(m)\n        if k == 9:\n            print(len(h.names))"),
        ("a map let go of", "    let e: Map[Text, Int] = {}\n    var h = Held(m)", "        set h = Held(m)\n        set h = Held(e)\n        set m = map_set(m, \"x\", k)"),
        ("a second name", "    var p = m", "        if k % 5 == 0:\n            set p = m"),
        ("a record of one turn", "    var t = 0", "        let h = Held(m)\n        set t = t + len(h.names)\n        set m = map_set(m, \"x\", k)"),
        ("a closure", "    var f = fn() -> Int: len(m)", "        if k == 9:\n            let kept = m\n            set f = fn() -> Int: len(kept)\n        if k > 27:\n            print(f())"),
        ("an earlier map", "    var h = Held(m)", "        if k == 9:\n            set h = Held(m)\n        if k > 27:\n            print(len(h.names))"),
    ] {
        let result = same_tiers(name, &source(before, line), false);
        assert!(result.is_ok(), "{name}: {result:?}");
    }
}

/// A row read out of a list of rows and given a name is held by the list too: an update of the
/// name copies the row, unless the list has let go of it, and the next one does not.
#[test]
fn a_named_row_is_updated() {
    let grid = "    var g = [[1, 2, 3], [4, 5, 6], [7, 8, 9]]\n    var t = 0\n";
    for (label, rest, expected) in [
        (
            "let",
            "    for k in range(n):\n        var r = g[k % 3]\n        set r[k % 2] = k * 10\n        set t = t + r[0] + r[1]\n    return t * 1000 + g[0][0] + g[2][1]",
            "177009",
        ),
        (
            "put back",
            "    var r = [0, 0, 0]\n    for k in range(n):\n        set r = g[k % 3]\n        set r[k % 2] = r[k % 2] + k\n        set g[k % 3] = r\n    return g[0][0] * 10000 + g[1][1] * 100 + g[2][0]",
            "10609",
        ),
        (
            "let go of",
            "    var r = g[0]\n    set g[0] = [9, 9, 9]\n    for k in range(n):\n        set r[1] = r[1] + k\n    set g = [[r[1]]]\n    return r[1] + g[0][0]",
            "34",
        ),
        (
            "pushed",
            "    var r = [n, 2]\n    for k in range(n):\n        set r[1] = k\n        set g = list_push(g, r)\n        set r = list_push(r, k)\n    return len(g) * 100 + len(g[5]) * 10 + g[5][1]",
            "942",
        ),
        (
            "two names",
            "    var r = g[1]\n    var s = r\n    set s[0] = n\n    set r[2] = n + 1\n    var h = g\n    set h[1] = s\n    return r[0] + r[2] * 10 + s[0] * 100 + g[1][0] * 1000 + h[1][0] * 10000",
            "64674",
        ),
        (
            "insert and remove",
            "    var r = g[n % 3]\n    set r = list_insert(r, 1, n)\n    set r = list_remove(r, 0)\n    set g[0] = r\n    set r = list_remove(r, 0)\n    return len(r) * 1000 + len(g[0]) * 100 + g[0][0]",
            "2306",
        ),
    ] {
        gives(label, "", &format!("{grid}{rest}"), 6, expected);
    }
    fails(
        "past its end",
        "",
        &format!("{grid}    for k in range(n):\n        var r = g[k % 3]\n        set r[k] = 1\n        set t = t + r[k]\n    return t"),
        6,
        "R_LIST_INDEX",
    );
    // A number too big for a word sends the function to the interpreter half way.
    gives(
        "big number",
        "",
        &format!("{grid}    var z = 1\n    var r = g[0]\n    for k in range(n):\n        set z = z * 1000003\n        set r[0] = k\n        set g[1] = r\n        set r[1] = k\n    return z % 1000 + g[1][1] + r[1]"),
        6,
        "738",
    );
    // Rows of floats handed in by a caller.
    let source = "fn work(g: List[List[Float64]], n: Int) -> Float64:
    var r = g[0]
    for k in range(n):
        set r[k % 2] = r[0] + 1.5
    return r[0] + g[0][0]

fn main() -> Int:
    let g = [[1.0, 2.0], [3.0, 4.0]]
    print(work(g, 5))
    print(g)
    return 0
";
    assert_eq!(
        same_tiers("floats handed in", source, true),
        Ok("6.5\n[[1, 2], [3, 4]]\n".to_owned())
    );
}

/// Who holds a map or set is found in every local, in what the function has on its stack, and in
/// the lists, options, records and maps those hold: an update is in place exactly where the
/// interpreter makes it in place, at any depth of calls, with its charges.
#[test]
fn a_map_or_set_is_updated_beside_containers_that_may_hold_it() {
    for (name, native, source) in CONTAINERS {
        let mut instance = Runtime::new()
            .load(build_artifact(source), HostPolicy::default())
            .expect("loads");
        let _ = instance.invoke("main", vec![]);
        let names = instance.native_function_names();
        assert!(
            names.iter().any(|made| made == native),
            "{name}: {native} is not machine code: {}",
            instance.native_compile_profile()
        );
        assert_eq!(
            instance.native_deoptimizations(),
            0,
            "{name}: machine code is left: {}",
            instance.native_deoptimization_sites()
        );
        let result = same_tiers(name, source, true);
        assert!(result.is_ok(), "{name}: {result:?}");
    }
}

/// A name, the function that must be machine code, and the program.
const CONTAINERS: &[(&str, &str, &str)] = &[
    (
        "list_local_rem",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(n: Int) -> Int:
    var m: Map[Text, Int] = {}
    let xs = [m]
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_remove(m, "a")
    set m = map_remove(m, "b")
    return len(m) + len(xs)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(k)
    print(t)
    return 0
"#,
    ),
    (
        "list_local_set",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(n: Int) -> Int:
    var m: Map[Text, Int] = {}
    let xs = [m]
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_set(m, "d", n)
    set m = map_set(m, "e", n)
    set m = map_set(m, "f", n)
    set m = map_set(m, "g", n)
    set m = map_set(m, "h", n)
    return len(m) + len(xs)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(k)
    print(t)
    return 0
"#,
    ),
    (
        "list_other_rem",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(n: Int) -> Int:
    var m: Map[Text, Int] = {}
    let e: Map[Text, Int] = {}
    let xs = [e, e]
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_remove(m, "a")
    set m = map_remove(m, "b")
    return len(m) + len(xs)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(k)
    print(t)
    return 0
"#,
    ),
    (
        "list_other_set",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(n: Int) -> Int:
    var m: Map[Text, Int] = {}
    let e: Map[Text, Int] = {}
    let xs = [e, e]
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_set(m, "d", n)
    set m = map_set(m, "e", n)
    set m = map_set(m, "f", n)
    set m = map_set(m, "g", n)
    set m = map_set(m, "h", n)
    return len(m) + len(xs)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(k)
    print(t)
    return 0
"#,
    ),
    (
        "list_rem",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(xs: List[Map[Text, Int]], n: Int) -> Int:
    var m: Map[Text, Int] = {}
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_remove(m, "a")
    set m = map_remove(m, "b")
    return len(m) + len(xs)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work([{"q": 1}], k)
    print(t)
    return 0
"#,
    ),
    (
        "list_set",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(xs: List[Map[Text, Int]], n: Int) -> Int:
    var m: Map[Text, Int] = {}
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_set(m, "d", n)
    set m = map_set(m, "e", n)
    set m = map_set(m, "f", n)
    set m = map_set(m, "g", n)
    set m = map_set(m, "h", n)
    return len(m) + len(xs)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work([{"q": 1}], k)
    print(t)
    return 0
"#,
    ),
    (
        "listidx_rem",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(xs: List[Map[Text, Int]], n: Int) -> Int:
    var m = xs[0]
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_remove(m, "a")
    set m = map_remove(m, "b")
    return len(m) + len(xs)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work([{"q": 1}], k)
    print(t)
    return 0
"#,
    ),
    (
        "listidx_set",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(xs: List[Map[Text, Int]], n: Int) -> Int:
    var m = xs[0]
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_set(m, "d", n)
    set m = map_set(m, "e", n)
    set m = map_set(m, "f", n)
    set m = map_set(m, "g", n)
    set m = map_set(m, "h", n)
    return len(m) + len(xs)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work([{"q": 1}], k)
    print(t)
    return 0
"#,
    ),
    (
        "opt_rem",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(o: Option[Map[Text, Int]], n: Int) -> Int:
    var m: Map[Text, Int] = {}
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_remove(m, "a")
    set m = map_remove(m, "b")
    match o:
        Some(x):
            return len(m) + len(x)
        None:
            return len(m)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(Some({"q": 1}), k)
    print(t)
    return 0
"#,
    ),
    (
        "opt_set",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(o: Option[Map[Text, Int]], n: Int) -> Int:
    var m: Map[Text, Int] = {}
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_set(m, "d", n)
    set m = map_set(m, "e", n)
    set m = map_set(m, "f", n)
    set m = map_set(m, "g", n)
    set m = map_set(m, "h", n)
    match o:
        Some(x):
            return len(m) + len(x)
        None:
            return len(m)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(Some({"q": 1}), k)
    print(t)
    return 0
"#,
    ),
    (
        "opt_un_rem",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(o: Option[Map[Text, Int]], n: Int) -> Int:
    match o:
        Some(x):
            var m = x
            set m = map_set(m, "a", n)
            set m = map_set(m, "b", n)
            set m = map_set(m, "c", n)
            set m = map_remove(m, "a")
            set m = map_remove(m, "b")
            return len(m) + len(x)
        None:
            return 0

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(Some({"q": 1}), k)
    print(t)
    return 0
"#,
    ),
    (
        "opt_un_set",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(o: Option[Map[Text, Int]], n: Int) -> Int:
    match o:
        Some(x):
            var m = x
            set m = map_set(m, "a", n)
            set m = map_set(m, "b", n)
            set m = map_set(m, "c", n)
            set m = map_set(m, "d", n)
            set m = map_set(m, "e", n)
            set m = map_set(m, "f", n)
            set m = map_set(m, "g", n)
            set m = map_set(m, "h", n)
            return len(m) + len(x)
        None:
            return 0

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(Some({"q": 1}), k)
    print(t)
    return 0
"#,
    ),
    (
        "param_only_rem",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(m0: Map[Text, Int], n: Int) -> Int:
    var m = m0
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_remove(m, "a")
    set m = map_remove(m, "b")
    return len(m)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work({"q": 1}, k)
    print(t)
    return 0
"#,
    ),
    (
        "param_only_set",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(m0: Map[Text, Int], n: Int) -> Int:
    var m = m0
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_set(m, "d", n)
    set m = map_set(m, "e", n)
    set m = map_set(m, "f", n)
    set m = map_set(m, "g", n)
    set m = map_set(m, "h", n)
    return len(m)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work({"q": 1}, k)
    print(t)
    return 0
"#,
    ),
    (
        "param_rem",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(m0: Map[Text, Int], n: Int) -> Int:
    var m = m0
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_remove(m, "a")
    set m = map_remove(m, "b")
    return len(m) + len(m0)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work({"q": 1}, k)
    print(t)
    return 0
"#,
    ),
    (
        "param_set",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(m0: Map[Text, Int], n: Int) -> Int:
    var m = m0
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_set(m, "c", n)
    set m = map_set(m, "d", n)
    set m = map_set(m, "e", n)
    set m = map_set(m, "f", n)
    set m = map_set(m, "g", n)
    set m = map_set(m, "h", n)
    return len(m) + len(m0)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work({"q": 1}, k)
    print(t)
    return 0
"#,
    ),
    (
        "r_chain",
        "outer",
        r#"fn outer(k: Int) -> Int:
    var m: Map[Text, Int] = {}
    set m = map_set(map_set(map_set(m, "a", k), "b", k), "c", k)
    let p = map_set(map_set(m, "d", k), "e", k)
    return len(m) + len(p)

fn main() -> Int:
    var t = 0
    for k in range(60):
        set t = t + outer(k)
    print(t)
    return 0
"#,
    ),
    (
        "r_nested",
        "outer",
        r#"fn outer(k: Int) -> Int:
    var o: Map[Text, Map[Text, Int]] = {}
    var m: Map[Text, Int] = {}
    set m = map_set(m, "a", k)
    set o = map_set(o, "x", m)
    set m = map_set(m, "b", k)
    set o = map_set(o, "y", m)
    set m = map_set(m, "c", k)
    return len(m) + len(o)

fn main() -> Int:
    var t = 0
    for k in range(60):
        set t = t + outer(k)
    print(t)
    return 0
"#,
    ),
    (
        "r_nested_back",
        "outer",
        r#"fn outer(k: Int) -> Int:
    var o: Map[Text, Map[Text, Int]] = {}
    let e: Map[Text, Int] = {}
    set o = map_set(o, "x", e)
    for i in range(4):
        var m = o["x"]
        set m = map_set(m, int_to_text(i), k)
        set o = map_set(o, "x", m)
    return len(o["x"]) + len(o)

fn main() -> Int:
    var t = 0
    for k in range(60):
        set t = t + outer(k)
    print(t)
    return 0
"#,
    ),
    (
        "r_param_nested",
        "outer",
        r#"fn work(m0: Map[Text, Int], n: Int) -> Int:
    var m = m0
    set m = map_set(m, "a", n)
    set m = map_set(m, "b", n)
    set m = map_remove(m, "b")
    return len(m) + len(m0)

fn outer(k: Int) -> Int:
    var m: Map[Text, Int] = {}
    set m = map_set(m, "a", k)
    var t = 0
    for i in range(3):
        set t = t + work(m, i)
    return t

fn main() -> Int:
    var t = 0
    for k in range(60):
        set t = t + outer(k)
    print(t)
    return 0
"#,
    ),
    (
        "set_inlist",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(n: Int) -> Int:
    var s = set_of([1])
    let xs = [s]
    set s = set_add(s, n + 5)
    set s = set_add(s, n + 6)
    set s = set_remove(s, 1)
    return len(s) + len(xs)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(k)
    print(t)
    return 0
"#,
    ),
    (
        "set_list",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(n: Int) -> Int:
    var s = set_of([1])
    let e = set_of([2])
    let xs = [e]
    set s = set_add(s, n + 5)
    set s = set_add(s, n + 6)
    set s = set_remove(s, 1)
    return len(s) + len(xs)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(k)
    print(t)
    return 0
"#,
    ),
    (
        "set_opt",
        "work",
        r#"record Held:
    names: Map[Text, Int]

fn work(o: Option[Set[Int]], n: Int) -> Int:
    var s = set_of([1])
    set s = set_add(s, n + 5)
    set s = set_add(s, n + 6)
    match o:
        Some(x):
            return len(s) + len(x)
        None:
            return len(s)

fn main() -> Int:
    var t = 0
    for k in range(5):
        set t = t + work(Some(set_of([1])), k)
    print(t)
    return 0
"#,
    ),
    (
        "const_inner",
        "work",
        r#"let TABLE: Map[Text, Map[Text, Int]] = {"a": {"q": 1}, "b": {"r": 2}}

fn work(k: Int) -> Int:
    var m = TABLE["a"]
    set m = map_set(m, "x", k)
    set m = map_set(m, "y", k)
    return len(m) + len(TABLE["a"])

fn main() -> Int:
    var t = 0
    for k in range(4):
        set t = t + work(k)
    print(t)
    return 0
"#,
    ),
    (
        "set_in_map",
        "work",
        r#"fn work(k: Int) -> Int:
    var by: Map[Text, Set[Int]] = {}
    set by = map_set(by, "a", set_of([1]))
    var s = by["a"]
    set s = set_add(s, k + 2)
    set s = set_add(s, k + 3)
    set by = map_set(by, "a", s)
    set s = set_add(s, k + 4)
    return len(s) + len(by["a"])

fn main() -> Int:
    var t = 0
    for k in range(4):
        set t = t + work(k)
    print(t)
    return 0
"#,
    ),
    (
        "in_loop",
        "work",
        r#"fn work(k: Int) -> Int:
    var m: Map[Text, Int] = {}
    let o: Option[Map[Text, Int]] = Some(m)
    var t = 0
    for i in range(3000):
        set m = map_set(m, int_to_text(i % 7), k)
        if i % 1000 == 0:
            set m = map_remove(m, "3")
    match o:
        Some(x):
            set t = len(x)
        None:
            set t = 1
    return t + len(m)

fn main() -> Int:
    var t = 0
    for k in range(4):
        set t = t + work(k)
    print(t)
    return 0
"#,
    ),
    (
        "list_in_loop",
        "work",
        r#"fn work(k: Int) -> Int:
    var m: Map[Text, Int] = {}
    var xs: List[Map[Text, Int]] = []
    set xs = list_push(xs, {})
    set xs = list_push(xs, m)
    for i in range(300):
        set m = map_set(m, int_to_text(i % 9), k)
        if i % 100 == 50:
            set m = xs[i % 2]
        if i % 100 == 70:
            set m = map_remove(m, "3")
    return len(m) + len(xs[0]) + len(xs[1])

fn main() -> Int:
    var t = 0
    for k in range(4):
        set t = t + work(k)
    print(t)
    return 0
"#,
    ),
];
