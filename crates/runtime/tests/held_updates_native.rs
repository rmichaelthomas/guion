//! Updates of a list or an array that something else may hold run as machine code and are made
//! as the interpreter makes them: a list parameter updated through a second name, a list read out
//! of a map, a list a record or map literal also holds, `list_insert` and `list_remove` on a list
//! of records, a map printed in a loop, and an array read out of a temporary list. Every program
//! runs with machine code on and off and must agree on output, error, trace, and the smallest
//! instruction and allocation limits.

#![cfg(feature = "jit")]

mod sort_support;

use sort_support::{build_artifact, policy, same_tiers};

/// The output of `source` in both tiers; every function of `names` must have machine code.
fn check(label: &str, source: &str, names: &[&str]) -> String {
    guion_runtime::COMPILE_VALUE_BOUND_LOOPS.store(true, std::sync::atomic::Ordering::Relaxed);
    let mut instance = guion_runtime::Runtime::new()
        .load(build_artifact(source), policy())
        .expect("loads");
    let ran = instance.invoke("main", vec![]);
    // A shape that has machine code and leaves it at run time is not running there. (The
    // instruction that raises an error is the interpreter's to run.)
    assert!(
        ran.is_err() || instance.native_deoptimizations() == 0,
        "{label}: machine code gave up: {:?}",
        instance.native_deoptimization_sites()
    );
    let compiled = instance.native_function_names();
    for name in names {
        assert!(
            compiled
                .iter()
                .any(|compiled| compiled == name || compiled.ends_with(&format!("::{name}"))),
            "{label}: {name} has no machine code; compiled: {compiled:?}"
        );
    }
    same_tiers(label, source, true).unwrap_or_else(|error| error)
}

#[test]
fn a_list_parameter_is_updated_through_a_second_name() {
    let source = "fn set_only(xs: List[Int], k: Int) -> Int:
    var ys = xs
    set ys[0] = k
    return ys[0] * 10 + xs[0]

fn push_only(xs: List[Int], k: Int) -> Int:
    var ys = xs
    set ys = list_push(ys, k)
    return len(ys) * 10 + len(xs)

fn push_then_set(xs: List[Int], k: Int) -> Int:
    var ys = xs
    set ys = list_push(ys, k)
    set ys[0] = 5
    set ys[1] = 6
    return len(ys) * 100 + len(xs) * 10 + ys[0] + xs[0] + ys[1]

fn set_then_push(xs: List[Bool], k: Bool) -> Int:
    var ys = xs
    set ys[0] = k
    set ys = list_push(ys, k)
    set ys[1] = k
    var n = len(ys) * 10 + len(xs)
    if ys[0]:
        set n = n + 100
    if xs[0]:
        set n = n + 1000
    return n

fn big(n: Int) -> List[Int]:
    var xs: List[Int] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, i)
        set i = i + 1
    return xs

fn main() -> Unit:
    print(set_only([1, 2, 3], 4))
    print(push_only([1, 2, 3], 4))
    print(push_then_set([1, 2, 3], 4))
    print(set_then_push([false, false], true))
    let zs = [1, 2, 3]
    print(set_only(zs, 4))
    print(push_only(zs, 4))
    print(push_then_set(zs, 4))
    print(zs)
    let large = big(3000)
    print(set_only(large, 7))
    print(push_then_set(large, 7))
    print(push_then_set(big(3000), 7))
    print(len(large) + large[0])
";
    assert_eq!(
        check(
            "second name",
            source,
            &["set_only", "push_only", "push_then_set", "set_then_push"]
        ),
        "41\n43\n442\n132\n41\n43\n442\n[1, 2, 3]\n70\n330111\n330111\n3000\n"
    );
}

#[test]
fn a_set_past_the_end_through_a_second_name_fails_as_in_the_interpreter() {
    let source = "fn set_far(xs: List[Int], k: Int) -> Int:
    var ys = xs
    set ys = list_push(ys, k)
    set ys[k] = 1
    return ys[0] + xs[0]

fn main() -> Unit:
    print(set_far([1, 2, 3], 3))
    print(set_far([1, 2, 3], 9))
";
    let outcome = check("second name, index error", source, &["set_far"]);
    assert!(outcome.starts_with("R_"), "{outcome}");
}

#[test]
fn a_list_read_out_of_a_map_is_named_and_updated() {
    let source = "fn from_a_local(k: Int) -> Int:
    var m: Map[Text, List[Int]] = {\"a\": [1, 2, 3]}
    var xs = m[\"a\"]
    set xs = list_push(xs, k)
    set xs[0] = 7
    return len(xs) * 100 + len(m[\"a\"]) * 10 + xs[0] + m[\"a\"][0]

fn from_a_parameter(m: Map[Text, List[Int]], k: Int) -> Int:
    var xs = m[\"a\"]
    set xs[1] = k
    set xs = list_push(xs, k)
    set xs = list_push(xs, k)
    return len(xs) * 100 + len(m[\"a\"]) * 10 + xs[1] + m[\"a\"][1]

fn rows(n: Int) -> Map[Text, List[Int]]:
    var xs: List[Int] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, i)
        set i = i + 1
    return {\"a\": xs}

fn main() -> Unit:
    print(from_a_local(4))
    let m = {\"a\": [1, 2, 3], \"b\": [4]}
    print(from_a_parameter(m, 9))
    print(m)
    print(from_a_parameter(rows(2000), 9))
";
    assert_eq!(
        check(
            "list out of a map",
            source,
            &["from_a_local", "from_a_parameter"]
        ),
        "438\n541\n{\"a\": [1, 2, 3], \"b\": [4]}\n220210\n"
    );
}

#[test]
fn a_list_that_a_literal_holds_is_copied_by_its_next_update() {
    let source = "record Bag:
    id: Int
    items: List[Int]

fn held_by_a_record(k: Int) -> Int:
    var xs: List[Int] = [1, 2, 3]
    set xs = list_push(xs, k)
    let b = Bag(1, xs)
    set xs = list_push(xs, k)
    set xs[0] = 9
    set xs = list_push(xs, k)
    return len(xs) * 100 + len(b.items) * 10 + xs[0] + b.items[0]

fn held_by_a_map(k: Int) -> Int:
    var xs: List[Int] = [1, 2, 3]
    let m = {\"a\": xs}
    set xs = list_push(xs, k)
    set xs[0] = 9
    return len(xs) * 100 + len(m[\"a\"]) * 10 + xs[0] + m[\"a\"][0]

fn set_only(k: Int) -> Int:
    var xs: List[Int] = [1, 2, 3]
    let b = Bag(1, xs)
    set xs[0] = k
    set xs[1] = k
    return xs[0] * 100 + b.items[0] * 10 + xs[1]

fn big(n: Int) -> List[Int]:
    var xs: List[Int] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, i)
        set i = i + 1
    return xs

fn long_list(n: Int) -> Int:
    var xs = big(n)
    let b = Bag(n, xs)
    set xs = list_push(xs, n)
    set xs[0] = n
    return len(xs) + len(b.items) + xs[0] + b.items[0]

fn main() -> Unit:
    print(held_by_a_record(4))
    print(held_by_a_map(4))
    print(set_only(4))
    print(long_list(3000))
";
    assert_eq!(
        check(
            "held by a literal",
            source,
            &["held_by_a_record", "held_by_a_map", "set_only", "long_list"]
        ),
        "650\n440\n414\n9001\n"
    );
}

#[test]
fn list_insert_and_list_remove_run_on_lists_of_records() {
    let source = "record Pt:
    x: Int
    y: Int

record Named:
    name: Text
    n: Int

fn numbers(k: Int) -> Int:
    var ps: List[Pt] = [Pt(1, 2), Pt(3, 4)]
    let qs = ps
    set ps = list_insert(ps, 1, Pt(k, k))
    set ps = list_remove(ps, 0)
    set ps = list_insert(ps, 0, Pt(k + 1, k))
    return len(ps) * 1000 + len(qs) * 100 + ps[0].x * 10 + ps[1].x + qs[0].x

fn texts(k: Int) -> Int:
    var ps: List[Named] = [Named(\"a\", 2), Named(\"b\", 4)]
    let qs = ps
    set ps = list_insert(ps, 1, Named(\"c\" + int_to_text(k), k))
    set ps = list_remove(ps, 0)
    return len(ps) * 100 + len(qs) * 10 + ps[0].n + len(ps[0].name)

fn alone(n: Int) -> Int:
    var ps: List[Pt] = []
    var i = 0
    while i < n:
        set ps = list_insert(ps, 0, Pt(i, i + 1))
        set i = i + 1
    var total = 0
    while len(ps) > 1:
        set total = total + ps[0].x + ps[len(ps) - 1].y
        set ps = list_remove(ps, 0)
    return total + len(ps)

fn main() -> Unit:
    print(numbers(4))
    print(texts(4))
    print(alone(60))
";
    assert_eq!(
        check(
            "insert and remove on records",
            source,
            &["numbers", "texts", "alone"]
        ),
        "3255\n226\n1830\n"
    );
}

#[test]
fn a_list_insert_past_the_end_of_a_list_of_records_fails_as_in_the_interpreter() {
    let source = "record Pt:
    x: Int
    y: Int

fn far(k: Int) -> Int:
    var ps: List[Pt] = [Pt(1, 2), Pt(3, 4)]
    let qs = ps
    set ps = list_insert(ps, k, Pt(k, k))
    return len(ps) + len(qs)

fn main() -> Unit:
    print(far(2))
    print(far(7))
";
    let outcome = check("insert past the end", source, &["far"]);
    assert!(outcome.starts_with("R_"), "{outcome}");
}

#[test]
fn a_map_is_printed_in_a_loop() {
    let source = "fn prints(n: Int) -> Int:
    var m: Map[Text, Int] = {\"a\": 1}
    var names: Map[Text, Text] = {}
    var i = 0
    while i < n:
        set m = map_set(m, \"k\" + int_to_text(i), i)
        set names = map_set(names, int_to_text(i), \"v\" + int_to_text(i * i))
        print(m)
        print(names)
        set i = i + 1
    return len(m)

fn main() -> Unit:
    print(prints(3))
";
    assert_eq!(
        check("print of a map", source, &["prints"]),
        "{\"a\": 1, \"k0\": 0}\n{\"0\": v0}\n{\"a\": 1, \"k0\": 0, \"k1\": 1}\n{\"0\": v0, \"1\": v1}\n{\"a\": 1, \"k0\": 0, \"k1\": 1, \"k2\": 2}\n{\"0\": v0, \"1\": v1, \"2\": v4}\n4\n"
    );
}

#[test]
fn an_array_read_out_of_a_temporary_list_is_updated_in_place() {
    let source = "fn make_rows(n: Int) -> List[Array[f64]]:
    return [array_f64_full([n], 1.0), array_f64_full([n], 2.0)]

fn kernel_on_a_temporary(n: Int) -> Float64:
    return array_sum(array_neg(make_rows(n)[1]))

fn set_on_a_temporary(n: Int) -> Float64:
    var b = make_rows(n)[0]
    set b = array_set(b, 0, 7.0)
    set b = array_neg(b)
    return array_sum(b)

fn main() -> Unit:
    print(kernel_on_a_temporary(4))
    print(set_on_a_temporary(4))
    print(kernel_on_a_temporary(20000))
    print(set_on_a_temporary(20000))
";
    assert_eq!(
        check(
            "array out of a temporary list",
            source,
            &["kernel_on_a_temporary", "set_on_a_temporary"]
        ),
        "-8\n-10\n-40000\n-20006\n"
    );
}

/// A small generator: `next` is a xorshift step.
struct Draw(u64);

impl Draw {
    fn next(&mut self, below: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % below
    }
}

/// A function that takes a list by a first name of a random kind (a second name of a parameter,
/// a list read out of a map, a list made here) and then pushes to it, sets items of it and puts
/// it in record and map literals in a random order, and a `main` that calls it with a list it
/// keeps and with one it does not.
fn held_update_program(seed: u64) -> String {
    let mut draw = Draw(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let mut body = String::new();
    let source = draw.next(3);
    body.push_str(match source {
        0 => "    var ys = xs\n",
        1 => "    var ys = m[\"a\"]\n",
        _ => "    var ys: List[Int] = [k, 1, 2]\n",
    });
    let mut tail = String::from("len(ys) * 1000 + len(xs) * 100 + ys[0] + xs[0] + len(m[\"a\"])");
    let (mut bag, mut map) = (false, false);
    for step in 0..1 + draw.next(5) {
        match draw.next(10) {
            8 => body.push_str(&format!(
                "    set ys = list_insert(ys, {}, k + {step})\n",
                draw.next(3)
            )),
            9 => body.push_str("    set ys = list_remove(ys, 1)\n"),
            0..=2 => body.push_str(&format!("    set ys = list_push(ys, k + {step})\n")),
            3 | 4 => body.push_str(&format!("    set ys[{}] = {step}\n", draw.next(3))),
            5 if !bag => {
                bag = true;
                body.push_str(&format!("    let b = Bag({step}, ys)\n"));
                tail.push_str(" + len(b.items) * 7 + b.items[0] + b.id");
            }
            6 if !map => {
                map = true;
                body.push_str("    let held = {\"a\": ys}\n");
                tail.push_str(" + len(held[\"a\"]) * 11 + held[\"a\"][0]");
            }
            // Past the end now and then: both tiers stop with the same error.
            7 if draw.next(6) == 0 => body.push_str("    set ys[40] = 1\n"),
            _ => body.push_str(&format!("    set ys[{}] = k\n", draw.next(3))),
        }
    }
    format!(
        "record Bag:
    id: Int
    items: List[Int]

fn updates(xs: List[Int], m: Map[Text, List[Int]], k: Int) -> Int:
{body}    return {tail}

fn outer(k: Int) -> Int:
    let made = [k, 2, 3]
    let n = updates(made, {{\"a\": [k, 1, 2]}}, k)
    return n + len(made) + made[0]

fn main() -> Unit:
    let kept = [5, 6, 7]
    let table = {{\"a\": [8, 9, 10], \"b\": [1]}}
    print(updates(kept, table, 2))
    print(updates(kept, table, 3))
    print(kept)
    print(table)
    print(updates([1, 2, 3], {{\"a\": [4, 5, 6]}}, 4))
    print(outer(6))
"
    )
}

#[test]
fn random_updates_of_held_lists_agree_with_the_interpreter() {
    guion_runtime::COMPILE_VALUE_BOUND_LOOPS.store(true, std::sync::atomic::Ordering::Relaxed);
    let seeds: u64 = std::env::var("HELD_UPDATES_SEEDS")
        .ok()
        .and_then(|seeds| seeds.parse().ok())
        .unwrap_or(120);
    let (mut compiled, mut callers, mut stayed) = (0, 0, 0);
    for seed in 1..=seeds {
        let source = held_update_program(seed);
        let mut instance = guion_runtime::Runtime::new()
            .load(build_artifact(&source), policy())
            .expect("loads");
        let ran = instance.invoke("main", vec![]);
        let names = instance.native_function_names();
        stayed += usize::from(ran.is_ok() && instance.native_deoptimizations() == 0);
        compiled += usize::from(names.iter().any(|name| name == "updates"));
        callers += usize::from(names.iter().any(|name| name == "outer"));
        let _ = same_tiers(&format!("held updates, seed {seed}"), &source, false);
    }
    println!(
        "held updates: {compiled} of {seeds} programs ran `updates` as machine code, {callers} with its caller `outer` too; {stayed} ran to the end without machine code giving up"
    );
    assert!(
        compiled as u64 * 2 >= seeds,
        "only {compiled} of {seeds} programs reached machine code"
    );
}
