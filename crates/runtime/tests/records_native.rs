//! Records in machine code. Every program here is compared with machine code off: output, error
//! code and message, trace, the smallest instruction limit and the smallest allocation limit a
//! run succeeds under, and the run one below each limit, which must fail the same way in both.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use guion_runtime::HostPolicy;
use sort_support::{policy, RunResult};

fn run(native: bool, source: &str, policy: HostPolicy) -> (RunResult, usize) {
    sort_support::run_tier(native, source, policy)
}

fn with_allocation(limit: u64) -> HostPolicy {
    sort_support::with_allocation(limit)
}

/// See `sort_support::same_tiers`.
fn same(label: &str, source: &str, native: bool) -> Result<String, String> {
    sort_support::same_tiers(label, source, native)
}

const POINT: &str = "record P:\n    x: Int\n    y: Int\n\n";

// Stage 0 audit -----------------------------------------------------------------------------

#[cfg(feature = "jit")]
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

#[cfg(feature = "jit")]
#[test]
fn a_native_layout_record_in_an_option_or_result_matches_the_interpreter() {
    let source = format!(
        "{POINT}fn find(i: Int) -> Option[P]:\n    if i % 3 == 0:\n        return None\n    return Some(P(i, i * 2))\n\nfn check(i: Int) -> Result[P, Text]:\n    if i % 4 == 0:\n        return Err(\"bad \" + int_to_text(i))\n    return Ok(P(i + 1, i * 5))\n\nfn total(n: Int) -> Int:\n    var sum = 0\n    var i = 0\n    while i < n:\n        match find(i):\n            Some(p):\n                set sum = sum + p.x + p.y\n            None:\n                set sum = sum + 1\n        match check(i):\n            Ok(p):\n                set sum = sum + p.x * 2 - p.y\n            Err(message):\n                set sum = sum + len(message)\n        set i = i + 1\n    return sum\n\nfn main() -> Unit:\n    print(total(60))\n"
    );
    same("option-result", &source, true).unwrap();
}

#[cfg(feature = "jit")]
#[test]
fn a_record_held_in_an_option_survives_later_constructors() {
    // The same constructor site runs again while the first Some(..) is still live.
    let source = format!(
        "{POINT}fn make(i: Int) -> Option[P]:\n    return Some(P(i, i + 100))\n\nfn run(n: Int) -> Int:\n    let first = make(1)\n    var i = 2\n    var sum = 0\n    while i < n:\n        let later = make(i)\n        match later:\n            Some(p):\n                set sum = sum + p.x\n            None:\n                set sum = sum - 1000\n        set i = i + 1\n    match first:\n        Some(p):\n            return sum * 1000 + p.x * 10 + p.y\n        None:\n            return -1\n\nfn main() -> Unit:\n    print(run(30))\n"
    );
    same("option-survives", &source, true).unwrap();
}

#[cfg(feature = "jit")]
#[test]
fn a_list_of_records_made_in_machine_code_keeps_its_items() {
    // The same constructor sites run again while the list made by the previous pass is live; a
    // list that kept the address of the constructor's words would read the new values.
    let source = format!(
        "{POINT}fn pick(n: Int) -> Int:\n    var total = 0\n    var prev = [P(100, 100), P(200, 200)]\n    var i = 0\n    while i < n:\n        let cur = [P(i, 1), P(i + 5, 2)]\n        set total = total * 3 + prev[0].x * 1000 + prev[1].x + cur[0].y\n        set prev = cur\n        set i = i + 1\n    return total % 1000000007\n\nfn main() -> Unit:\n    print(pick(10))\n"
    );
    assert_eq!(
        same("list-of-records-live", &source, true).unwrap(),
        "977236238\n"
    );
    let source = format!(
        "{POINT}fn pick(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let xs = [P(i, 2), P(3, i)]\n        let p = xs[i % 2]\n        set total = total + p.x * 7 + p.y + xs[1].x\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(pick(10))\n"
    );
    assert_eq!(same("list-of-records", &source, true).unwrap(), "310\n");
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

// Stage 1: the boundary ------------------------------------------------------------------------

const MIXED: &str = "record Inner:\n    n: Int\n    ok: Bool\n\nrecord Mixed:\n    a: Int\n    f: Float64\n    flag: Bool\n    inner: Inner\n    z: Int\n\n";

#[cfg(feature = "jit")]
#[test]
fn records_cross_from_the_interpreter_into_machine_code_and_back() {
    let source = format!(
        "{MIXED}fn bump(m: Mixed, k: Int) -> Mixed:\n    return Mixed(m.a + k, m.f * 0.5 + 1.25, not m.flag, Inner(m.inner.n - k, m.inner.ok and m.flag), m.z * 2 % 1000)\n\nfn weigh(m: Mixed) -> Int:\n    var w = m.a + m.z + m.inner.n\n    if m.flag:\n        set w = w + 1\n    if m.inner.ok:\n        set w = w + 2\n    return w + float_to_int(m.f)\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    var m = Mixed(1, 2.5, true, Inner(4611686018427387904, true), 3)\n    var total = 0\n    var i = 0\n    while i < 40:\n        set m = bump(m, i - 20)\n        set total = total + weigh(m) % 1000\n        list_push(sink, i)\n        set i = i + 1\n    print(total)\n    print(m)\n    print(weigh(Mixed(-9223372036854775807, -0.0, false, Inner(-1, false), 0)))\n"
    );
    let output = same("boundary", &source, true).unwrap();
    assert!(output.contains("Mixed"), "{output}");
}

#[test]
fn an_int_field_beyond_64_bits_never_wraps_at_the_boundary() {
    // As an argument and as a result: the value is a 70-bit integer, so machine code must not
    // see it as a word, and a function that makes one must leave the interpreter to do it.
    let source = format!(
        "{POINT}fn widen(p: P) -> P:\n    return P(p.x * 1000000007, p.y + p.x)\n\nfn grow(p: P) -> P:\n    return P(p.x + 9223372036854775807, p.y)\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    var p = P(3, 4)\n    var i = 0\n    while i < 6:\n        set p = widen(p)\n        set p = grow(p)\n        list_push(sink, i)\n        set i = i + 1\n    print(p)\n    print(widen(P(18446744073709551616, 5)))\n"
    );
    let output = same("beyond64", &source, false).unwrap();
    assert!(output.contains("P("), "{output}");
}

#[test]
fn a_fault_in_a_function_taking_a_record_matches_the_interpreter() {
    let source = format!(
        "{POINT}fn share(p: P, d: Int) -> P:\n    return P(p.x // d, p.y % d)\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    var i = 3\n    while i >= 0:\n        list_push(sink, i)\n        print(share(P(10, 7), i))\n        set i = i - 1\n"
    );
    let error = same("fault", &source, false).unwrap_err();
    assert!(error.contains("R_DIV_ZERO"), "{error}");
}

#[cfg(feature = "jit")]
#[test]
fn utc_datetime_matches_the_interpreter_from_both_kinds_of_caller() {
    let instants = "[-62135596800000000, -1, 0, 1, 951782400000000, 1700000000123456, 253402300799999999, 253402300800000000, 99999999999999999]";
    let from_vm = format!(
        "import \"std:time\"\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    let instants = {instants}\n    var i = 0\n    while i < len(instants):\n        let d = utc_datetime(Instant(instants[i]))\n        print(d)\n        list_push(sink, i)\n        set i = i + 1\n"
    );
    let output = same("utc-vm-caller", &from_vm, false).unwrap();
    assert!(output.contains("LocalDateTime"), "{output}");
    let from_native = format!(
        "import \"std:time\"\n\nfn total(instants: List[Int]) -> Int:\n    var t = 0\n    var i = 0\n    while i < len(instants):\n        let d = utc_datetime(Instant(instants[i]))\n        set t = (t * 31 + d.year + d.month * 7 + d.day * 11 + d.hour * 13 + d.minute * 17 + d.second * 19 + d.microsecond) % 1000003\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(total({instants}))\n"
    );
    same("utc-native-caller", &from_native, true).unwrap();
}

#[cfg(feature = "jit")]
#[test]
fn several_record_arguments_each_keep_their_own_words() {
    let source = format!(
        "{POINT}fn mix(a: P, k: Int, b: P, c: P) -> Int:\n    return a.x + a.y * 10 + b.x * 100 + b.y * 1000 + k * 10000 + c.x * 100000 + c.y * 1000000\n\nfn pair(a: P, b: P) -> P:\n    return P(a.x - b.x, a.y * b.y)\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    var total = 0\n    var i = 0\n    while i < 12:\n        set total = total + mix(P(i, 1), i % 3, P(2, i + 3), P(i * 2, 5))\n        let q = pair(P(i, i + 1), P(3, i + 2))\n        set total = total + q.x * 7 + q.y\n        list_push(sink, i)\n        set i = i + 1\n    print(total)\n"
    );
    same("several-records", &source, true).unwrap();
}

// Stage 2: equality -----------------------------------------------------------------------------

#[cfg(feature = "jit")]
#[test]
fn record_equality_in_machine_code_matches_the_interpreter() {
    let source = format!(
        "{MIXED}fn make(i: Int) -> Mixed:\n    return Mixed(i % 3, int_to_float(i % 2) - 0.0, i % 4 < 2, Inner(i % 2, i % 5 == 0), i % 3)\n\nfn count(n: Int) -> Int:\n    var same = 0\n    var different = 0\n    var i = 0\n    while i < n:\n        let a = make(i)\n        let b = make(i + 6)\n        let c = make(i + 1)\n        if a == b:\n            set same = same + 1\n        if a != c:\n            set different = different + 1\n        if a == a and not (a != a):\n            set same = same + 100\n        if Inner(i % 2, true) == Inner(1, true):\n            set same = same + 1000\n        set i = i + 1\n    return same * 100000 + different\n\nfn main() -> Unit:\n    print(count(50))\n"
    );
    let output = same("record-equality", &source, true).unwrap();
    assert!(!output.is_empty());
}

#[cfg(feature = "jit")]
#[test]
fn float_fields_compare_as_ieee_numbers() {
    let source = "record F:\n    x: Float64\n    n: Int\n\nfn test(a: Float64, b: Float64) -> Int:\n    var r = 0\n    if F(a, 1) == F(b, 1):\n        set r = r + 1\n    if F(a, 1) != F(b, 1):\n        set r = r + 10\n    if F(a, 1) == F(b, 2):\n        set r = r + 100\n    return r\n\nfn main() -> Unit:\n    print(test(0.0, -0.0))\n    print(test(1.5, 1.5))\n    print(test(1.5, 2.5))\n    print(test(-0.0, 0.0))\n";
    assert_eq!(
        same("float-equality", source, true).unwrap(),
        "1\n1\n10\n1\n"
    );
}

#[test]
fn equality_on_records_with_a_list_or_text_field_stays_on_the_interpreter() {
    let source = "record L:\n    xs: List[Int]\n    n: Int\n\nrecord T:\n    name: Text\n    n: Int\n\nfn test(i: Int) -> Int:\n    var r = 0\n    if L([i, 2], 1) == L([i, 2], 1):\n        set r = r + 1\n    if T(\"a\", i) != T(\"a\", 3):\n        set r = r + 10\n    return r\n\nfn main() -> Unit:\n    print(test(1))\n    print(test(3))\n";
    assert_eq!(
        same("list-text-equality", source, false).unwrap(),
        "11\n1\n"
    );
}

// Stage 3: records inside Option and Result ------------------------------------------------------

#[cfg(feature = "jit")]
#[test]
fn records_in_option_and_result_made_in_machine_code_match_the_interpreter() {
    let source = format!(
        "{MIXED}fn make(i: Int) -> Mixed:\n    return Mixed(i, int_to_float(i) * 0.25, i % 2 == 0, Inner(i * 3, i % 3 == 0), i % 7)\n\nfn maybe(i: Int) -> Option[Mixed]:\n    if i % 4 == 0:\n        return None\n    return Some(make(i))\n\nfn checked(i: Int) -> Result[Mixed, Text]:\n    if i % 5 == 0:\n        return Err(\"no \" + int_to_text(i))\n    return Ok(make(i + 100))\n\nfn failed(i: Int) -> Result[Text, Inner]:\n    if i % 2 == 0:\n        return Ok(\"fine\")\n    return Err(Inner(i, i % 3 == 0))\n\nfn walk(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let o = maybe(i)\n        if is_some(o):\n            let m = unwrap(o)\n            set total = total + m.a + m.inner.n + m.z\n            if m.flag:\n                set total = total + 1\n            if m == make(i):\n                set total = total + 1000\n        match checked(i):\n            Ok(m):\n                set total = total + m.a * 2 + float_to_int(m.f)\n            Err(message):\n                set total = total + len(message)\n        match failed(i):\n            Ok(text):\n                set total = total + len(text)\n            Err(inner):\n                set total = total + inner.n * 3\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(walk(40))\n"
    );
    same("option-result-records", &source, true).unwrap();
}

#[cfg(feature = "jit")]
#[test]
fn a_record_option_returned_to_and_taken_from_the_interpreter_matches() {
    let source = format!(
        "{POINT}fn maybe(i: Int) -> Option[P]:\n    if i % 3 == 0:\n        return None\n    return Some(P(i, i * i))\n\nfn failed(i: Int) -> Result[P, Text]:\n    if i % 3 == 0:\n        return Err(\"bad\")\n    return Ok(P(i + 1, i - 1))\n\nfn read(o: Option[P], r: Result[P, Text]) -> Int:\n    var t = 0\n    match o:\n        Some(p):\n            set t = t + p.x * 10 + p.y\n        None:\n            set t = t + 1\n    match r:\n        Ok(p):\n            set t = t + p.x * 100\n        Err(m):\n            set t = t + len(m)\n    return t\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    var total = 0\n    var i = 0\n    while i < 12:\n        let o = maybe(i)\n        let r = failed(i)\n        set total = total + read(o, r)\n        print(o)\n        print(r)\n        list_push(sink, i)\n        set i = i + 1\n    print(total)\n"
    );
    same("option-record-boundary", &source, true).unwrap();
}

#[cfg(feature = "jit")]
#[test]
fn a_record_in_an_option_stays_unchanged_while_the_constructor_runs_again() {
    let source = format!(
        "{POINT}fn make(i: Int) -> Option[P]:\n    return Some(P(i, i + 100))\n\nfn run(n: Int) -> Int:\n    var held = make(0)\n    var older = held\n    var i = 1\n    var sum = 0\n    while i < n:\n        set older = held\n        set held = make(i)\n        match older:\n            Some(p):\n                set sum = sum * 3 + p.x + p.y\n            None:\n                set sum = -1\n        i = i + 1\n    match held:\n        Some(p):\n            return sum * 1000 + p.x\n        None:\n            return -2\n\nfn main() -> Unit:\n    print(run(25))\n"
    ).replace("        i = i + 1\n", "        set i = i + 1\n");
    same("option-live", &source, true).unwrap();
}

#[test]
fn a_record_with_an_int_beyond_64_bits_in_an_option_never_wraps() {
    let source = format!(
        "{POINT}fn big(i: Int) -> Option[P]:\n    return Some(P(i * 9223372036854775807, i))\n\nfn run(n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        match big(i):\n            Some(p):\n                set t = t + p.x % 1000 + p.y\n            None:\n                set t = 0\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(run(5))\n    print(big(3))\n"
    );
    same("option-beyond64", &source, false).unwrap();
}

#[cfg(feature = "jit")]
#[test]
fn a_long_loop_that_makes_records_in_options_matches_the_interpreter() {
    // Enough iterations to reach the arena's reclaim points while records in wrappers are live.
    let source = format!(
        "{POINT}fn make(i: Int) -> Option[P]:\n    return Some(P(i % 1000, i % 7))\n\nfn pair(i: Int) -> Result[P, P]:\n    if i % 2 == 0:\n        return Ok(P(i % 11, 1))\n    return Err(P(2, i % 13))\n\nfn run(n: Int) -> Int:\n    var held = make(0)\n    var older = held\n    var keep = P(0, 0)\n    var sum = 0\n    var i = 1\n    while i < n:\n        set older = held\n        set held = make(i)\n        match older:\n            Some(p):\n                set sum = (sum * 3 + p.x + p.y) % 1000003\n                set keep = p\n            None:\n                set sum = -1\n        match pair(i):\n            Ok(p):\n                set sum = (sum + p.x * 5) % 1000003\n            Err(p):\n                set sum = (sum + p.y * 7 + keep.x) % 1000003\n        set i = i + 1\n    return sum * 1000 + keep.y\n\nfn main() -> Unit:\n    print(run(300000))\n"
    );
    let (machine, calls) = run(true, &source, policy());
    let (vm, _) = run(false, &source, policy());
    assert_eq!(machine, vm);
    assert!(vm.is_ok(), "{vm:?}");
    assert!(calls > 0);
    // The allocation limit stops both tiers at the same place with the same error.
    for limit in [20_000, 400_000, 3_000_000] {
        let machine = run(true, &source, with_allocation(limit)).0;
        let vm = run(false, &source, with_allocation(limit)).0;
        assert_eq!(machine, vm, "allocation limit {limit}");
    }
}

// List literals and pushes of records of scalars ----------------------------------------------------

#[cfg(feature = "jit")]
#[test]
fn list_literals_of_records_hold_copies_while_the_constructor_runs_again() {
    // The reproducer: the constructor runs again while the list it fed is live, the items come
    // from locals, parameters and a nested constructor, and the list is returned and compared.
    let source = format!(
        "{MIXED}fn make(i: Int) -> Mixed:\n    return Mixed(i, int_to_float(i) * 0.5, i % 2 == 0, Inner(i * 3, i % 3 == 0), i % 7)\n\nfn pair(m: Mixed, k: Int) -> List[Mixed]:\n    let later = make(k)\n    return [m, later, make(k + 1), m]\n\nfn run(n: Int) -> Int:\n    var held = pair(make(0), 0)\n    var older = held\n    var total = 0\n    var i = 1\n    while i < n:\n        set older = held\n        set held = pair(make(i), i)\n        total = (total * 5 + older[0].a + older[1].inner.n + older[2].z + len(held)) % 1000003\n        if older[0] == older[3]:\n            set total = total + 1\n        if older[1] != held[1]:\n            set total = total + 2\n        set i = i + 1\n    return total * 1000 + held[2].a\n\nfn main() -> Unit:\n    print(run(40))\n    print(pair(make(5), 6))\n"
    ).replace("        total = (", "        set total = (");
    let output = same("list-literal-records", &source, true).unwrap();
    assert!(output.contains("Mixed"), "{output}");
}

#[cfg(feature = "jit")]
#[test]
fn records_pushed_to_a_list_in_machine_code_match_the_interpreter() {
    let source = format!(
        "{POINT}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        let p = P(i, i * i)\n        set xs = list_push(xs, p)\n        set xs = list_push(xs, P(p.y, p.x))\n        set i = i + 1\n    return xs\n\nfn sum(xs: List[P]) -> Int:\n    var total = 0\n    var i = 0\n    while i < len(xs):\n        set total = total + xs[i].x * 3 + xs[i].y\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    let xs = build(30)\n    print(sum(xs))\n    print(xs[59])\n    print(len(build(0)))\n"
    );
    same("push-records", &source, true).unwrap();
}

#[cfg(feature = "jit")]
#[test]
fn a_list_of_records_survives_a_long_allocating_loop() {
    // Enough iterations to reach reclaim points while lists of records are live.
    let source = format!(
        "{POINT}fn run(n: Int) -> Int:\n    var keep = [P(1, 2), P(3, 4)]\n    var acc: List[P] = []\n    var sum = 0\n    var i = 0\n    while i < n:\n        let cur = [P(i % 100, 1), P(i % 7, 2)]\n        set sum = (sum * 3 + keep[0].x + keep[1].y + cur[1].x) % 1000003\n        if i % 1000 == 0:\n            set keep = cur\n            set acc = list_push(acc, cur[0])\n        set i = i + 1\n    return sum * 1000 + len(acc) + acc[len(acc) - 1].x\n\nfn main() -> Unit:\n    print(run(200000))\n"
    );
    let (machine, calls) = run(true, &source, policy());
    let (vm, _) = run(false, &source, policy());
    assert_eq!(machine, vm);
    assert!(vm.is_ok(), "{vm:?}");
    assert!(calls > 0);
    for limit in [20_000, 400_000, 3_000_000] {
        let machine = run(true, &source, with_allocation(limit)).0;
        let vm = run(false, &source, with_allocation(limit)).0;
        assert_eq!(machine, vm, "allocation limit {limit}");
    }
}

#[test]
fn a_list_literal_of_records_with_an_int_beyond_64_bits_stays_correct() {
    let source = format!(
        "{POINT}fn pick(i: Int) -> Int:\n    let xs = [P(i * 9223372036854775807, i), P(1, 2)]\n    return xs[0].x % 1000 + xs[1].y\n\nfn main() -> Unit:\n    print(pick(5))\n    print([P(3 * 9223372036854775807, 1)])\n"
    );
    same("list-beyond64", &source, false).unwrap();
}

#[test]
fn a_list_of_records_with_a_list_field_still_matches() {
    let source = "record Row:\n    id: Int\n    cells: List[Int]\n\nfn rows(i: Int) -> List[Row]:\n    return [Row(i, [i, i + 1]), Row(i + 1, [i * 2])]\n\nfn run(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        let rs = rows(i)\n        set total = total + rs[0].cells[1] + rs[1].cells[0] + rs[1].id\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(run(20))\n";
    same("rows-in-list", source, false).unwrap();
}

// Records with a Text field ----------------------------------------------------------------------

const TIME_ERROR: &str = "record TimeError:\n    code: Text\n    message: Text\n\n";

#[test]
fn a_record_with_text_fields_survives_a_long_allocating_loop() {
    // 10^5 iterations that allocate while a TimeError-shaped record (and a copy of it) is live
    // across the arena's reclaim points; the live record must read the same at the end.
    let source = format!(
        "{TIME_ERROR}fn tag(i: Int) -> Text:\n    return \"item-\" + int_to_text(i % 97)\n\nfn run(n: Int) -> Int:\n    let held = TimeError(\"E_FIRST\", \"first message\")\n    var kept = held\n    var sum = 0\n    var i = 0\n    while i < n:\n        let t = tag(i)\n        let fresh = TimeError(t, t + \"!\")\n        set sum = (sum * 3 + len(fresh.message) + len(held.code)) % 1000003\n        if i % 5000 == 0:\n            set kept = fresh\n        set i = i + 1\n    if kept == held:\n        return -1\n    return sum * 1000 + len(held.message) + len(kept.code)\n\nfn main() -> Unit:\n    print(run(100000))\n"
    );
    let (machine, calls) = run(true, &source, policy());
    let (vm, _) = run(false, &source, policy());
    assert_eq!(machine, vm);
    assert!(vm.is_ok(), "{vm:?}");
    // Loops that build Text stay on the interpreter on purpose (the arena cannot reclaim them),
    // so this pins the result and the limits, not machine code.
    let _ = calls;
    for limit in [20_000, 400_000, 3_000_000, 30_000_000] {
        let machine = run(true, &source, with_allocation(limit)).0;
        let vm = run(false, &source, with_allocation(limit)).0;
        assert_eq!(machine, vm, "allocation limit {limit}");
    }
}

#[test]
fn records_with_text_fields_in_wrappers_and_lists_compare_like_the_interpreter() {
    let source = format!(
        "{TIME_ERROR}fn fail(i: Int) -> Result[Int, TimeError]:\n    if i % 3 == 0:\n        return Err(TimeError(\"E_\" + int_to_text(i % 2), \"bad \" + int_to_text(i)))\n    return Ok(i)\n\nfn maybe(i: Int) -> Option[TimeError]:\n    if i % 4 == 0:\n        return None\n    return Some(TimeError(\"C\", int_to_text(i % 3)))\n\nfn run(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    let probe = TimeError(\"E_0\", \"bad 3\")\n    while i < n:\n        match fail(i):\n            Ok(v):\n                set total = total + v\n            Err(e):\n                set total = total + len(e.message)\n                if e == probe:\n                    set total = total + 1000\n        let o = maybe(i)\n        if is_some(o):\n            let e = unwrap(o)\n            if e != probe:\n                set total = total + len(e.code) + len(e.message)\n        let xs = [TimeError(\"a\", int_to_text(i)), probe, TimeError(\"b\", \"c\")]\n        if xs[1] == probe and xs[0] != xs[2]:\n            set total = total + len(xs[0].message)\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(run(60))\n    print(fail(3))\n    print(maybe(5))\n"
    );
    same("text-records", &source, false).unwrap();
}

// The constructor lambda of Some(p), Ok(p) and Err(p) ----------------------------------------------

/// The smallest allocation limit a program succeeds under, in each tier.
fn smallest_allocation(source: &str) -> (u64, u64) {
    (
        sort_support::smallest(true, source, &with_allocation, 1 << 24),
        sort_support::smallest(false, source, &with_allocation, 1 << 24),
    )
}

#[test]
fn wrapping_a_record_in_some_ok_or_err_charges_what_the_interpreter_charges() {
    let cases = [
        (
            "plain",
            format!("{POINT}fn f(p: P) -> Int:\n    let o = Some(p)\n    match o:\n        Some(w):\n            return w.x\n        None:\n            return 0\n\nfn main() -> Unit:\n    print(f(P(3, 4)))\n"),
        ),
        (
            "local",
            format!("{POINT}fn f(n: Int) -> Int:\n    let p = P(n, 4)\n    let o = Some(p)\n    match o:\n        Some(w):\n            return w.y + w.x\n        None:\n            return 0\n\nfn main() -> Unit:\n    print(f(7))\n"),
        ),
        (
            "result",
            format!("{POINT}record Q:\n    a: P\n    b: Int\n\nfn f(q: Q) -> Int:\n    let r: Result[Q, Text] = Ok(q)\n    let e: Result[Int, Q] = Err(q)\n    var t = 0\n    match r:\n        Ok(w):\n            set t = w.b\n        Err(m):\n            set t = len(m)\n    match e:\n        Ok(v):\n            set t = t + v\n        Err(w):\n            set t = t + w.a.x\n    return t\n\nfn main() -> Unit:\n    print(f(Q(P(1, 2), 3)))\n"),
        ),
        (
            "nested-field",
            format!("{POINT}record Q:\n    a: P\n    b: Int\n\nfn f(q: Q, n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        let o = Some(q.a)\n        match o:\n            Some(w):\n                set t = t + w.x + i\n            None:\n                set t = 0\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(f(Q(P(2, 5), 3), 8000))\n"),
        ),
        (
            "map_list",
            format!("{POINT}fn wrap(i: Int) -> Int:\n    let p = P(i, i + 1)\n    let o = Some(p)\n    match o:\n        Some(w):\n            return w.x * 2 + w.y\n        None:\n            return 0\n\nfn main() -> Unit:\n    print(map_list(list_range(0, 50), wrap))\n"),
        ),
        (
            "wrapper-of-wrapper",
            "fn f(o: Option[Int]) -> Int:\n    let w = Some(o)\n    match w:\n        Some(inner):\n            if is_some(inner):\n                return unwrap(inner)\n            return 7\n        None:\n            return 0\n\nfn main() -> Unit:\n    print(f(Some(3)))\n    print(f(None))\n".to_owned(),
        ),
    ];
    for (label, source) in cases {
        let (native, vm) = smallest_allocation(&source);
        assert_eq!(native, vm, "{label}: smallest allocation limit\n{source}");
        same(label, &source, false).unwrap_or_else(|error| panic!("{label}: {error}"));
        let stride = ((vm + 40) / 40).max(1) as usize;
        for limit in (0..vm + 40).step_by(stride) {
            assert_eq!(
                run(true, &source, with_allocation(limit)).0,
                run(false, &source, with_allocation(limit)).0,
                "{label}: allocation limit {limit}"
            );
        }
    }
}
