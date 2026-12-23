//! Updates inside maps and lists of records (`set m[k][i] = v`, `set m[k][i] += v`,
//! `set m[k].field = v`, `set xs[i].field = v`) in machine code. Every program runs on both tiers
//! with the same output, errors, positions and limits; `work` is asserted to be machine code and
//! is not left while it runs.

#![cfg(feature = "jit")]

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{build_artifact, same_tiers};

const RECORDS: &str = "record P:
    n: Int
    items: List[Int]
    s: Text

record Q:
    a: Int
    b: Text

record Dot:
    x: Int
    y: Int

record E:
    d: Dot
    s: Text

record Seg:
    d: Dot
    f: Float64

fn dots(n: Int) -> List[Dot]:
    var made: List[Dot] = []
    for i in range(n):
        set made = list_push(made, Dot(i, i * 2))
    return made
";

/// The body of `work(n)`, run as `work(argument)`; `leaves` says that the program ends in an
/// error, which the interpreter raises.
fn run(label: &str, body: &str, argument: i64, leaves: bool) -> Result<String, String> {
    let source = format!(
        "{RECORDS}\nfn work(n: Int) -> Int:\n{body}\n\nfn main() -> Int:\n    print(work({argument}))\n    return 0\n"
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

fn gives(label: &str, body: &str, argument: i64, expected: &str) {
    assert_eq!(
        run(label, body, argument, false),
        Ok(format!("{expected}\n")),
        "{label}"
    );
}

fn fails(label: &str, body: &str, argument: i64, code: &str) {
    let error = run(label, body, argument, true).expect_err(label);
    assert!(error.starts_with(code), "{label}: {error}");
}

#[test]
fn an_item_of_a_list_in_a_map_is_updated() {
    let lists = "    var m: Map[Text, List[Int]] = {}\n    set m[\"a\"] = [1, 2, 3]\n    set m[\"b\"] = [4, 5, 6]\n";
    gives(
        "set and add",
        &format!("{lists}    for k in range(n):\n        set m[\"a\"][k % 3] = k\n        set m[\"b\"][k % 3] += k\n    return m[\"a\"][0] * 10000 + m[\"a\"][2] * 1000 + m[\"b\"][0] * 100 + m[\"b\"][1]"),
        8,
        "66317",
    );
    // The map as it was keeps its lists: the first update copies the map and the list in it.
    gives(
        "a map with two names",
        &format!("{lists}    let old = m\n    for k in range(n):\n        set m[\"a\"][0] += k\n    return m[\"a\"][0] * 100 + old[\"a\"][0] * 10 + len(old)"),
        5,
        "1112",
    );
    gives(
        "whole numbers for keys, floats for items",
        "    var m: Map[Int, List[Float64]] = {}\n    set m[0] = [1.5, 2.0]\n    set m[1] = [0.5, 0.25]\n    for k in range(n):\n        set m[k % 2][0] += 0.5\n        set m[1][1] = 4.0\n    if m[0][0] == 3.0 and m[1][0] == 1.5 and m[1][1] == 4.0:\n        return 1\n    return 0",
        5,
        "1",
    );
    gives(
        "rows in a map",
        "    var m: Map[Text, List[List[Int]]] = {}\n    set m[\"a\"] = [[1, 2], [3, 4]]\n    for k in range(n):\n        set m[\"a\"][k % 2][1] = k\n    return m[\"a\"][0][1] * 10 + m[\"a\"][1][1]",
        6,
        "45",
    );
    gives(
        "text",
        "    var m: Map[Text, List[Text]] = {}\n    set m[\"a\"] = [\"x\", \"y\"]\n    for k in range(n):\n        set m[\"a\"][0] += \"z\"\n        set m[\"a\"][1] = int_to_text(k)\n    return len(m[\"a\"][0]) * 100 + len(m[\"a\"][1])",
        12,
        "1302",
    );
}

/// One item of a list in a map, and the list's length, are read where the map holds them.
#[test]
fn an_item_of_a_list_in_a_map_is_read() {
    gives(
        "items, lengths and keys made for the lookup",
        "    var m: Map[Text, List[Int]] = {}\n    var f: Map[Int, List[Float64]] = {}\n    var b: Map[Text, List[Bool]] = {}\n    var t = 0\n    for k in range(n):\n        set m[int_to_text(k)] = [k, k * 2]\n        set f[k] = [0.5, 2.5]\n        set b[\"a\"] = [k > 2, true]\n        set t += m[int_to_text(k)][1] + len(m[int_to_text(k)]) + len(f[k]) * 10\n        if f[k][1] > 2.0 and b[\"a\"][0]:\n            set t += 100\n    let at = 1\n    return t * 10 + m[\"1\"][at]",
        5,
        "3302",
    );
    gives(
        "fields of records",
        "    var m: Map[Text, Dot] = {}\n    var q: Map[Text, Q] = {}\n    var s: Map[Text, Seg] = {}\n    var t = 0\n    for k in range(n):\n        set m[int_to_text(k)] = Dot(k, k * 2)\n        set q[\"a\"] = Q(k, \"bb\")\n        set s[\"a\"] = Seg(Dot(k, 1), 1.5)\n        set t += m[int_to_text(k)].y + q[\"a\"].a * 10 + len(q[\"a\"].b)\n        if s[\"a\"].f > 1.0:\n            set t += s[\"a\"].d.x * 100\n    return t",
        5,
        "1130",
    );
    fails(
        "past the end",
        "    var m: Map[Text, List[Int]] = {}\n    set m[\"a\"] = [1, 2]\n    var t = 0\n    for k in range(n):\n        set t += m[\"a\"][k]\n    return t",
        5,
        "R_INDEX",
    );
    fails(
        "no such key",
        "    var m: Map[Text, List[Int]] = {}\n    set m[\"a\"] = [1, 2]\n    var t = 0\n    for k in range(n):\n        set t += len(m[int_to_text(k)])\n    return t",
        5,
        "R_",
    );
}

#[test]
fn a_map_or_record_in_a_map_is_updated() {
    gives(
        "a map of maps",
        "    var m: Map[Text, Map[Text, Int]] = {}\n    set m[\"a\"] = {}\n    for k in range(n):\n        set m[\"a\"][int_to_text(k % 4)] = k\n    return len(m[\"a\"]) * 100 + m[\"a\"][\"1\"]",
        10,
        "409",
    );
    gives(
        "a field of a record",
        "    var m: Map[Text, P] = {}\n    set m[\"a\"] = P(1, [1, 2], \"s\")\n    for k in range(n):\n        set m[\"a\"].n += k\n        set m[\"a\"].items[k % 2] = k\n    return m[\"a\"].n * 100 + m[\"a\"].items[0] * 10 + m[\"a\"].items[1]",
        6,
        "1645",
    );
    gives(
        "a list of records",
        "    var m: Map[Text, List[Q]] = {}\n    set m[\"a\"] = [Q(1, \"p\"), Q(2, \"q\")]\n    for k in range(n):\n        set m[\"a\"][k % 2].a = k\n        set m[\"a\"][0].b = int_to_text(k)\n    return m[\"a\"][0].a * 100 + m[\"a\"][1].a * 10 + len(m[\"a\"][0].b)",
        12,
        "1112",
    );
}

#[test]
fn an_error_inside_a_map_is_the_interpreters() {
    let lists = "    var m: Map[Text, List[Int]] = {}\n    set m[\"a\"] = [1, 2, 3]\n";
    fails(
        "past the end",
        &format!(
            "{lists}    for k in range(n):\n        set m[\"a\"][k] = k\n    return m[\"a\"][0]"
        ),
        6,
        "R_LIST_INDEX",
    );
    let error = run(
        "no such key",
        &format!("{lists}    for k in range(n):\n        set m[\"a\"][0] = k\n    set m[\"zz\"][0] = 1\n    return m[\"a\"][0]"),
        3,
        true,
    );
    assert!(error.is_err(), "{error:?}");
}

/// A list put in a map or a record under a name, or a list read out of a map under a name, and
/// changed later: the results and charges are the interpreter's, wherever the function runs.
#[test]
fn a_list_shared_with_a_map_is_copied_where_the_interpreter_copies_it() {
    for (label, expected, body) in [
        (
            "a named list in a map",
            "[6, 4, 5]\n13",
            "    var li = [1, 2, 3]\n    var m: Map[Text, List[Int]] = {}\n    for k in range(n):\n        set m[\"a\"] = li\n        set li[k % 3] = k\n        set m[\"a\"][0] += 10\n    print(li)\n    return m[\"a\"][0]",
        ),
        (
            "a named list in a record",
            "1599",
            "    var li = [1, 2, 3]\n    var t = 0\n    for k in range(n):\n        let p = P(k, li, \"s\")\n        set li[k % 3] = k\n        set t = t * 3 + p.items[k % 3] + li[0]\n    return t",
        ),
        (
            "a list read out under a name",
            "1599",
            "    var m: Map[Text, List[Int]] = {}\n    var t = 0\n    set m[\"a\"] = [1, 2, 3]\n    for k in range(n):\n        let c = m[\"a\"]\n        set m[\"a\"][k % 3] = k\n        set t = t * 3 + c[k % 3] + m[\"a\"][0]\n    return t",
        ),
        (
            "one list under two keys",
            "6989",
            "    let li = [1, 2, 3]\n    var m: Map[Text, List[Int]] = {}\n    var t = 0\n    set m[\"a\"] = li\n    set m[\"b\"] = li\n    for k in range(n):\n        set m[\"a\"][k % 3] += k\n        set m[\"b\"][0] += 1\n        set t = t * 3 + m[\"a\"][k % 3] + m[\"b\"][0] + li[1]\n    return t",
        ),
    ] {
        let source = format!("{RECORDS}\nfn work(n: Int) -> Int:\n{body}\n\nfn main() -> Int:\n    print(work(7))\n    return 0\n");
        assert_eq!(
            same_tiers(label, &source, false),
            Ok(format!("{expected}\n")),
            "{label}"
        );
    }
}

#[test]
fn a_field_of_a_record_in_a_list_is_updated() {
    gives(
        "numbers",
        "    var xs = [Dot(1, 2), Dot(3, 4)]\n    for k in range(n):\n        set xs[k % 2].x = xs[k % 2].x + k\n    return xs[0].x * 100 + xs[1].x * 10 + xs[1].y",
        7,
        "1424",
    );
    gives(
        "a record with a text",
        "    var xs = [Q(1, \"a\"), Q(3, \"b\")]\n    for k in range(n):\n        set xs[k % 2].a += k\n        set xs[0].b = int_to_text(k)\n    return xs[0].a * 100 + xs[1].a * 10 + len(xs[0].b)",
        12,
        "3492",
    );
    gives(
        "a record in a record",
        "    var xs = [E(Dot(1, 2), \"a\"), E(Dot(3, 4), \"b\")]\n    for k in range(n):\n        set xs[k % 2].d.y = k\n    return xs[0].d.y * 100 + xs[1].d.y * 10 + xs[1].d.x",
        6,
        "453",
    );
    // The list as it was, and a record read out of it, stay as they were.
    gives(
        "a list with another name",
        "    var xs = [Dot(1, 2), Dot(3, 4)]\n    var t = 0\n    for k in range(n):\n        let ys = xs\n        let p = xs[0]\n        set xs[0].x = k\n        set t = t * 3 + ys[0].x + p.x + xs[0].x\n    return t",
        5,
        "256",
    );
    fails(
        "past the end",
        "    var xs = [Dot(1, 2), Dot(3, 4)]\n    for k in range(n):\n        set xs[k].x = k\n    return xs[0].x",
        4,
        "R_LIST_INDEX",
    );
}

#[test]
fn an_item_of_a_list_of_texts_or_records_is_updated() {
    gives(
        "texts",
        "    var xs = [\"a\", \"b\"]\n    let ys = xs\n    for k in range(n):\n        set xs[k % 2] = int_to_text(k * 50)\n    return len(xs[0]) * 100 + len(xs[1]) * 10 + len(ys[0])",
        5,
        "331",
    );
    // A name another list is read under for thousands of turns: what is copied is let go of.
    gives(
        "a long loop",
        "    var xs = [Q(1, \"a\"), Q(2, \"b\")]\n    var ys = xs\n    for k in range(n):\n        set xs[0] = Q(k, \"zz\")\n        if k % 50 == 0:\n            set ys = xs\n    return xs[0].a * 10000 + ys[0].a * 10 + len(ys[0].b)",
        3000,
        "30019502",
    );
}

#[test]
fn a_list_of_texts_or_records_with_another_name_is_pushed_to() {
    gives(
        "texts",
        "    var t = 0\n    for i in range(n):\n        var xs = [\"a\"]\n        let ys = xs\n        for k in range(6):\n            set xs = list_push(xs, \"b\")\n        set t = t + len(xs) * 10 + len(ys)\n    return t",
        4,
        "284",
    );
    gives(
        "records",
        "    var t = 0\n    for i in range(n):\n        var xs = [Dot(1, 2)]\n        var ys = xs\n        for k in range(6):\n            set xs = list_push(xs, Dot(k, i))\n        set ys[0] = Dot(9, 9)\n        set t = t + xs[5].x * 10 + xs[0].x + ys[0].x + len(ys)\n    return t",
        4,
        "204",
    );
}

/// A number outgrows a machine word while two names hold one list, so machine code is left with
/// both: the interpreter still finds the second holder, whether it is used again or not.
#[test]
fn a_list_with_two_names_has_both_when_machine_code_is_left() {
    for (label, before, change, result) in [
        (
            "text",
            "    var a = [\"a\", \"b\", \"c\"]\n    var b = a\n",
            "set b[0] = \"q\"",
            "len(a[0]) + len(b[0])",
        ),
        (
            "a name not used again",
            "    var a = [\"a\", \"b\", \"c\"]\n    let b = a\n    print(len(b))\n",
            "set a[1] = \"r\"",
            "len(a[0])",
        ),
        (
            "records of numbers",
            "    var a = [Dot(1, 2), Dot(3, 4)]\n    var b = a\n",
            "set b[0] = Dot(5, 6)",
            "a[0].x + b[0].x",
        ),
        (
            "a field",
            "    var a = [Q(1, \"p\"), Q(3, \"r\")]\n    var b = a\n",
            "set b[0].a = 9",
            "a[0].a + b[0].a",
        ),
        (
            "a push",
            "    var a = [\"a\", \"b\"]\n    let b = a\n",
            "set a = list_push(a, \"q\")",
            "len(a) + len(b)",
        ),
    ] {
        let body = format!(
            "{before}    var z = 1\n    for k in range(n):\n        print(k)\n        set z = z * 1000003\n        if k == 7:\n            {change}\n    print(z)\n    return {result}"
        );
        run(label, &body, 12, true).expect(label);
    }
}

/// The same where the second holder is a local the loop gives its value after the place machine
/// code is left at.
#[test]
fn a_holder_from_the_turn_before_is_there_when_machine_code_is_left() {
    for (label, before, change, result) in [
        (
            "an option",
            "    var m = {\"a\": 1}\n",
            "        set m[\"a\"] = k\n        let held = Some(m)\n",
            "m[\"a\"]",
        ),
        (
            "a list of maps",
            "    var m = {\"a\": 1}\n",
            "        set m[\"a\"] = k\n        let held = [m, m]\n",
            "m[\"a\"]",
        ),
        (
            "a list in a map",
            "    var m: Map[Text, List[Int]] = {}\n    set m[\"a\"] = [1, 2]\n",
            "        set m[\"a\"][0] = k\n        let held = Some(m)\n",
            "m[\"a\"][0]",
        ),
        (
            "a list",
            "    var m = [\"a\", \"b\"]\n",
            "        set m[0] = int_to_text(k)\n        let held = m\n",
            "len(m[0])",
        ),
    ] {
        let body = format!(
            "{before}    var z = 1\n    for k in range(n):\n        set z = z * 1000003\n{change}    print(z)\n    return {result}"
        );
        run(label, &body, 12, true).expect(label);
    }
}

/// Records of two types kept in turn each go to a block of their own type that has room, so
/// memory follows how many are kept: a few thousand took over a hundred megabytes before.
#[test]
fn records_of_two_types_are_kept_in_turn() {
    gives(
        "pushes and updates",
        "    var x: List[Dot] = []\n    var e = [Seg(Dot(1, 2), 0.5), Seg(Dot(3, 4), 1.5)]\n    for k in range(n):\n        set x = list_push(x, Dot(k, 1))\n        set e[k % 2] = Seg(Dot(k, 1), 2.5)\n        set e[0].d.y = k\n    return len(x) + e[0].d.y + e[1].d.x",
        3000,
        "8998",
    );
}

/// The record an update replaces, and the lists an update copies, are let go of while the loop
/// runs.
#[test]
fn what_an_update_replaces_is_let_go_of() {
    for (label, body, expected) in [
        (
            "a field",
            "    var xs = [Dot(1, 2), Dot(3, 4)]\n    for k in range(n):\n        set xs[k % 2].x = k\n    return xs[0].x + xs[1].y",
            "200002",
        ),
        (
            "two record types and a second name",
            "    var xs = [Dot(1, 2), Dot(3, 4)]\n    var es = [Seg(Dot(1, 2), 0.5), Seg(Dot(3, 4), 1.5)]\n    for k in range(n):\n        let ys = xs\n        set xs[0].x = k\n        set es[k % 2].d = xs[0]\n    return xs[0].x + es[0].d.x",
            "399997",
        ),
    ] {
        let source = format!("{RECORDS}\nfn work(n: Int) -> Int:\n{body}\n\nfn main() -> Int:\n    print(work(200000))\n    return 0\n");
        let policy = HostPolicy {
            instruction_limit: 100_000_000,
            allocation_limit_bytes: 1 << 30,
            ..HostPolicy::default()
        };
        let mut instance = Runtime::new()
            .load(build_artifact(&source), policy)
            .expect("loads");
        let before = guion_runtime::native_safepoint_reclamations();
        instance.invoke("main", vec![]).expect(label);
        assert_eq!(instance.take_output(), format!("{expected}\n"), "{label}");
        assert_eq!(instance.native_deoptimizations(), 0, "{label}");
        let reclaimed = guion_runtime::native_safepoint_reclamations() - before;
        assert!(reclaimed > 5, "{label}: {reclaimed} reclamations");
    }
}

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

/// One statement that updates, copies or reads the maps and lists of records of a program.
fn statement(dice: &mut Dice) -> String {
    let key = dice.pick(&["\"a\"", "\"b\"", "\"c\"", "kk"]);
    let at = dice.pick(&["0", "1", "k % 2", "(k + 1) % 2"]);
    let m = dice.pick(&["m", "m", "m2"]);
    let z = dice.pick(&["z", "z", "z2"]);
    match dice.roll(17) {
        0 => format!("set {m}[{key}][{at}] = k"),
        1 | 2 => format!("set {m}[{key}][{at}] += k"),
        3 => format!("set {m}[{key}] = list_push({m}[{key}], k)"),
        4 => format!("set {m}[{key}] = [k, 1]"),
        5 => "set m2 = m".to_owned(),
        6 => format!("set o[{key}][kk] = k"),
        7 => format!("set o[{key}] = map_remove(o[{key}], \"a\")"),
        8 => format!("set q[{key}].n += k"),
        9 => format!("set q[{key}].items[{at}] = k"),
        10 => format!("set q[{key}].s = int_to_text(k)"),
        11 => format!("set {z}[{key}][{at}] = Q(k, \"n\")"),
        12 | 13 => format!("set {z}[{key}][{at}].a = k"),
        14 => "set z2 = z".to_owned(),
        15 => format!("set t[{key}][{at}] = int_to_text(k)"),
        _ => format!(
            "set total = (total * 7 + {m}[{key}][{at}] + {z}[{key}][{at}].a + q[{key}].n) % 1000003"
        ),
    }
}

/// Random programs with updates inside maps, a few of each kind of value.
#[test]
fn random_updates_agree_with_the_interpreter() {
    let programs = std::env::var("COLLECTIONS_PROGRAMS")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(30_u64);
    for seed in 0..programs {
        let mut dice = Dice(seed * 7919 + 3);
        for _ in 0..4 {
            dice.roll(2);
        }
        let mut body = String::from("    var total = 0\n    var m: Map[Text, List[Int]] = {}\n    var o: Map[Text, Map[Text, Int]] = {}\n    var q: Map[Text, P] = {}\n    var z: Map[Text, List[Q]] = {}\n    var t: Map[Text, List[Text]] = {}\n");
        for key in ["a", "b", "c"] {
            body.push_str(&format!("    set m[\"{key}\"] = [1, 2]\n    set o[\"{key}\"] = {{}}\n    set q[\"{key}\"] = P(1, [1, 2], \"s\")\n    set z[\"{key}\"] = [Q(1, \"p\"), Q(2, \"q\")]\n    set t[\"{key}\"] = [\"x\", \"y\"]\n"));
        }
        body.push_str("    var m2 = m\n    var z2 = z\n    for k in range(n):\n        let kk = [\"a\", \"b\", \"c\"][k % 3]\n");
        for _ in 0..3 + dice.roll(6) {
            body.push_str(&format!("        {}\n", statement(&mut dice)));
        }
        body.push_str("    for kk in [\"a\", \"b\", \"c\"]:\n        set total = (total * 7 + m[kk][0] + m2[kk][1] * 3 + z[kk][0].a * 5 + z2[kk][1].a + q[kk].n + q[kk].items[1] + len(o[kk]) + len(t[kk][0])) % 1000003\n    return total");
        let result = run(&format!("random program {seed}"), &body, 6, false);
        assert!(result.is_ok(), "{seed}: {result:?}\n{body}");
    }
}

/// One statement on the lists of texts and records `x`, `y` and `t`, each with a second name.
fn list_statement(dice: &mut Dice) -> String {
    let at = dice.pick(&["0", "1", "k % 2", "(k + 1) % 2"]);
    let from = dice.pick(&["0", "1", "k % 2"]);
    let x = dice.pick(&["x", "x2"]);
    let y = dice.pick(&["y", "y2"]);
    let t = dice.pick(&["t", "t2"]);
    match dice.roll(16) {
        0 | 1 => format!("set {x}[{at}].x += k"),
        2 => format!("set {x}[{at}] = Dot(k, 1)"),
        3 => format!("set {x} = list_push({x}, Dot(k, k))"),
        4 => format!("set {y}[{at}].a = k"),
        5 => format!("set {y}[{at}].b = int_to_text(k)"),
        6 => format!("set {y}[{at}] = {y}[{from}]"),
        7 => format!("set {y} = list_push({y}, Q(k, \"n\"))"),
        8 => format!("set {t}[{at}] = int_to_text(k)"),
        9 => format!("set {t} = list_push({t}, \"p\")"),
        10 => "set x = x2".to_owned(),
        11 => "set y2 = y".to_owned(),
        12 => "set t2 = t".to_owned(),
        13 => "set x = [Dot(k, 0), Dot(0, k)]".to_owned(),
        14 => format!("for e in {x}:\n            set {x}[{at}].y = e.x + k"),
        _ => format!(
            "set total = (total * 7 + {x}[{at}].x + {y}[{at}].a + len({t}[{at}])) % 1000003"
        ),
    }
}

/// Random programs that update lists of texts and records under two names each.
#[test]
fn random_list_updates_agree_with_the_interpreter() {
    let programs = std::env::var("COLLECTIONS_PROGRAMS")
        .ok()
        .and_then(|count| count.parse().ok())
        .unwrap_or(25_u64);
    for seed in 0..programs {
        let mut dice = Dice(seed * 7919 + 5);
        for _ in 0..4 {
            dice.roll(2);
        }
        let mut body = String::from("    var total = 0\n    var x = [Dot(1, 2), Dot(3, 4)]\n    var x2 = x\n    var y = [Q(1, \"a\"), Q(2, \"b\")]\n    var y2 = y\n    var t = [\"c\", \"d\"]\n    var t2 = t\n    for k in range(n):\n");
        for _ in 0..3 + dice.roll(6) {
            body.push_str(&format!("        {}\n", list_statement(&mut dice)));
        }
        body.push_str("    for i in range(2):\n        set total = (total * 7 + x[i].x + x2[i].y * 3 + y[i].a + len(y2[i].b) + len(t[i]) + len(t2[i])) % 1000003\n    return total * 100 + len(x) + len(y2) + len(t)");
        let result = run(&format!("random program {seed}"), &body, 6, false);
        assert!(result.is_ok(), "{seed}: {result:?}\n{body}");
    }
}
