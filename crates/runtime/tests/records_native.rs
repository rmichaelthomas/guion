//! Records in machine code. Every program here is compared with machine code off: output, error
//! code and message, trace, the smallest instruction limit and the smallest allocation limit a
//! run succeeds under, and the run one below each limit, which must fail the same way in both.

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{policy, run_with, RunResult};

fn run(native: bool, source: &str, policy: HostPolicy) -> (RunResult, usize) {
    let runtime = if native {
        Runtime::new()
    } else {
        Runtime::vm_only()
    };
    run_with(runtime, source, policy)
}

fn with_allocation(limit: u64) -> HostPolicy {
    HostPolicy {
        allocation_limit_bytes: limit as usize,
        ..policy()
    }
}

fn with_steps(limit: u64) -> HostPolicy {
    HostPolicy {
        instruction_limit: limit,
        ..policy()
    }
}

/// The smallest value of a limit (by bisection, the runs being monotone in it) a run succeeds under.
fn smallest(native: bool, source: &str, make: &dyn Fn(u64) -> HostPolicy, ceiling: u64) -> u64 {
    let (mut low, mut high) = (0, ceiling);
    assert!(run(native, source, make(high)).0.is_ok(), "{source}");
    while low < high {
        let middle = (low + high) / 2;
        if run(native, source, make(middle)).0.is_ok() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

/// Runs `source` in both tiers and returns the output, or the error as `code: message`. A
/// successful program must also match on its smallest instruction and allocation limits, and the
/// runs one below them must fail the same way. `native` programs must enter machine code.
fn same(label: &str, source: &str, native: bool) -> Result<String, String> {
    let (machine, calls) = run(true, source, policy());
    let (vm, _) = run(false, source, policy());
    assert_eq!(machine, vm, "{label}: results differ\n{source}");
    if std::env::var("RECORDS_TRACE").is_ok() {
        eprintln!("{label}: native calls {calls}");
    }
    if native {
        assert!(calls > 0, "{label}: no machine code ran\n{source}");
    }
    match vm {
        Err((code, message, _)) => Err(format!("{code}: {message}")),
        Ok(output) => {
            for (name, make) in [
                ("allocation", &with_allocation as &dyn Fn(u64) -> HostPolicy),
                ("instruction", &with_steps as &dyn Fn(u64) -> HostPolicy),
            ] {
                let a = smallest(true, source, make, 1 << 24);
                let b = smallest(false, source, make, 1 << 24);
                assert_eq!(a, b, "{label}: smallest {name} limit\n{source}");
                if a > 0 {
                    let below_native = run(true, source, make(a - 1)).0;
                    let below_vm = run(false, source, make(a - 1)).0;
                    assert!(below_vm.is_err(), "{label}: one below {name} succeeds");
                    assert_eq!(
                        below_native, below_vm,
                        "{label}: one below the {name} limit\n{source}"
                    );
                }
            }
            Ok(output)
        }
    }
}

const POINT: &str = "record P:\n    x: Int\n    y: Int\n\n";

// Stage 0 audit -----------------------------------------------------------------------------

#[test]
fn a_record_local_copied_before_the_constructor_runs_again_keeps_its_value() {
    let source = format!(
        "{POINT}fn walk(n: Int) -> Int:\n    var cur = P(0, 1)\n    var prev = cur\n    var total = 0\n    var i = 0\n    while i < n:\n        set prev = cur\n        set cur = P(cur.y, cur.x + cur.y)\n        set total = (total * 7 + prev.x * 3 + cur.x) % 1000003\n        set i = i + 1\n    return total + prev.y\n\nfn main() -> Unit:\n    print(walk(40))\n"
    );
    assert_eq!(same("alias", &source, true).unwrap(), expected_walk(40));
}

fn expected_walk(n: i64) -> String {
    let (mut x, mut y, mut px, mut py) = (0i64, 1i64, 0i64, 1i64);
    let mut total = 0i64;
    for _ in 0..n {
        px = x;
        py = y;
        let nx = y;
        let ny = x + y;
        x = nx;
        y = ny;
        total = (total * 7 + px * 3 + x) % 1_000_003;
    }
    let _ = px;
    format!("{}\n", total + py)
}

#[test]
fn a_native_layout_record_in_an_option_or_result_matches_the_interpreter() {
    let source = format!(
        "{POINT}fn find(i: Int) -> Option[P]:\n    if i % 3 == 0:\n        return None\n    return Some(P(i, i * 2))\n\nfn check(i: Int) -> Result[P, Text]:\n    if i % 4 == 0:\n        return Err(\"bad \" + int_to_text(i))\n    return Ok(P(i + 1, i * 5))\n\nfn total(n: Int) -> Int:\n    var sum = 0\n    var i = 0\n    while i < n:\n        match find(i):\n            Some(p):\n                set sum = sum + p.x + p.y\n            None:\n                set sum = sum + 1\n        match check(i):\n            Ok(p):\n                set sum = sum + p.x * 2 - p.y\n            Err(message):\n                set sum = sum + len(message)\n        set i = i + 1\n    return sum\n\nfn main() -> Unit:\n    print(total(60))\n"
    );
    same("option-result", &source, true).unwrap();
}

#[test]
fn a_record_held_in_an_option_survives_later_constructors() {
    // The same constructor site runs again while the first Some(..) is still live.
    let source = format!(
        "{POINT}fn make(i: Int) -> Option[P]:\n    return Some(P(i, i + 100))\n\nfn run(n: Int) -> Int:\n    let first = make(1)\n    var i = 2\n    var sum = 0\n    while i < n:\n        let later = make(i)\n        match later:\n            Some(p):\n                set sum = sum + p.x\n            None:\n                set sum = sum - 1000\n        set i = i + 1\n    match first:\n        Some(p):\n            return sum * 1000 + p.x * 10 + p.y\n        None:\n            return -1\n\nfn main() -> Unit:\n    print(run(30))\n"
    );
    same("option-survives", &source, true).unwrap();
}

#[test]
fn a_list_of_records_made_in_machine_code_keeps_its_items() {
    // The same constructor sites run again while the list made by the previous pass is live; a
    // list that kept the address of the constructor's words would read the new values.
    let source = format!(
        "{POINT}fn pick(n: Int) -> Int:\n    var total = 0\n    var prev = [P(100, 100), P(200, 200)]\n    var i = 0\n    while i < n:\n        let cur = [P(i, 1), P(i + 5, 2)]\n        set total = total * 3 + prev[0].x * 1000 + prev[1].x + cur[0].y\n        set prev = cur\n        set i = i + 1\n    return total % 1000000007\n\nfn main() -> Unit:\n    print(pick(10))\n"
    );
    assert_eq!(
        same("list-of-records-live", &source, false).unwrap(),
        "977236238\n"
    );
    let source = format!(
        "{POINT}fn pick(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let xs = [P(i, 2), P(3, i)]\n        let p = xs[i % 2]\n        set total = total + p.x * 7 + p.y + xs[1].x\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(pick(10))\n"
    );
    assert_eq!(same("list-of-records", &source, false).unwrap(), "310\n");
}

#[test]
fn a_list_of_records_built_by_the_interpreter_and_read_in_machine_code_matches() {
    let source = format!(
        "{POINT}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i * i))\n        set i = i + 1\n    return xs\n\nfn sum(xs: List[P]) -> Int:\n    var total = 0\n    var i = 0\n    while i < len(xs):\n        let p = xs[i]\n        set total = total + p.x * 3 + p.y + xs[i].x\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    let xs = build(25)\n    print(sum(xs))\n    print(sum(list_push(xs, P(9, 9))))\n    print(xs[24])\n"
    );
    same("list-of-records-vm-built", &source, false).unwrap();
    let faulting = format!(
        "{POINT}fn at(xs: List[P], i: Int) -> Int:\n    return xs[i].y\n\nfn main() -> Unit:\n    print(at([P(1, 2), P(3, 4)], 1))\n    print(at([P(1, 2), P(3, 4)], 2))\n"
    );
    let error = same("list-of-records-fault", &faulting, false).unwrap_err();
    assert!(error.contains("R_INDEX_BOUNDS"), "{error}");
}

#[test]
fn a_record_stored_beyond_its_constructor_keeps_its_value() {
    // Each program keeps a record past the next run of the constructor that made it: in a list
    // grown by push, a closure capture, a map, a function value call and a returned record.
    let cases = [
        (
            "push",
            "fn pick(n: Int) -> Int:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i + 1))\n        set i = i + 1\n    return xs[0].x * 100 + xs[n - 1].y\n",
        ),
        (
            "capture",
            "fn pick(n: Int) -> Int:\n    var total = 0\n    let first = P(7, 8)\n    let f = fn(a: Int) -> Int: a + first.x * first.y\n    var i = 0\n    while i < n:\n        let q = P(i, i)\n        set total = total + f(q.x)\n        set i = i + 1\n    return total\n",
        ),
        (
            "capture-later",
            "fn pick(n: Int) -> Int:\n    var g = fn(a: Int) -> Int: a\n    var older = g\n    var i = 0\n    while i < n:\n        let q = P(i * 10, i)\n        set older = g\n        set g = fn(a: Int) -> Int: a + q.x - q.y\n        set i = i + 1\n    return g(0) * 1000 + older(0)\n",
        ),
        (
            "map",
            "fn pick(n: Int) -> Int:\n    var m: Map[Text, P] = {}\n    var i = 0\n    while i < n:\n        set m = map_set(m, \"k\" + int_to_text(i), P(i, i * 2))\n        set i = i + 1\n    return m[\"k0\"].y + m[\"k3\"].x * 10 + m[\"k\" + int_to_text(n - 1)].y\n",
        ),
        (
            "passed-through",
            "fn same(p: P) -> P:\n    return p\n\nfn swap(p: P) -> P:\n    return P(p.y, p.x)\n\nfn pick(n: Int) -> Int:\n    var cur = P(1, 2)\n    var seen = cur\n    var i = 0\n    while i < n:\n        set seen = same(cur)\n        set cur = swap(P(cur.y + i, cur.x))\n        i = i + 1\n    return seen.x * 1000 + cur.x + cur.y\n",
        ),
        (
            "mapped",
            "fn pick(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    let ps = map_list(xs, fn(v: Int) -> P: P(v, v * v))\n    return ps[1].y + ps[n - 1].x * 10 + len(ps)\n",
        ),
    ];
    for (label, body) in cases {
        let body = body.replace("        i = i + 1", "        set i = i + 1");
        let source = format!("{POINT}{body}\nfn main() -> Unit:\n    print(pick(12))\n");
        match same(label, &source, false) {
            Ok(_) => {}
            Err(error) => panic!("{label}: {error}\n{source}"),
        }
    }
}

#[test]
fn a_record_with_a_list_field_in_a_list_or_wrapper_matches_the_interpreter() {
    let source = "record Row:\n    id: Int\n    cells: List[Int]\n\nfn row(i: Int) -> Row:\n    return Row(i, [i, i + 1, i + 2])\n\nfn wrapped(i: Int) -> Option[Row]:\n    return Some(row(i))\n\nfn run(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        match wrapped(i):\n            Some(r):\n                set total = total + r.id + r.cells[2]\n            None:\n                set total = 0\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(run(20))\n";
    same("row-in-option", source, false).unwrap();
}
