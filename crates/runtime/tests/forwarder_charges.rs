//! Machine code and the interpreter agree on every charge, limit and trace for the shapes the
//! review probed: forwarders entered directly and through function values, captured values,
//! lists of rows, in-place list updates and records.

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{policy, run_with, RunResult};

fn run_tier(native: bool, source: &str, policy: HostPolicy) -> (RunResult, usize) {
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
fn smallest(native: bool, source: &str, make: &dyn Fn(u64) -> HostPolicy, ceiling: u64) -> u64 {
    let (mut low, mut high) = (0, ceiling);
    assert!(run_tier(native, source, make(high)).0.is_ok(), "{source}");
    while low < high {
        let middle = (low + high) / 2;
        if run_tier(native, source, make(middle)).0.is_ok() {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

fn names(source: &str) -> Vec<String> {
    let mut instance = guion_runtime::Runtime::new()
        .load(sort_support::build_artifact(source), policy())
        .expect("loads");
    let _ = instance.invoke("main", vec![]);
    instance.native_function_names()
}

/// Returns a list of differences instead of panicking.
fn diff(label: &str, source: &str, sweep_steps: bool) -> Vec<String> {
    let mut out = Vec::new();
    let (n, calls) = run_tier(true, source, policy());
    let (v, _) = run_tier(false, source, policy());
    eprintln!("[{label}] native calls {calls} names {:?}", names(source));
    eprintln!("[{label}] vm: {v:?}");
    if n != v {
        out.push(format!(
            "{label}: default run differs\n native {n:?}\n vm {v:?}"
        ));
        return out;
    }
    if v.is_err() {
        // Sweep steps anyway on error programs.
    } else {
        for (name, make) in [
            (
                "allocation",
                &with_allocation as &dyn Fn(u64) -> guion_runtime::HostPolicy,
            ),
            ("steps", &with_steps),
        ] {
            let a = smallest(true, source, make, 1 << 24);
            let b = smallest(false, source, make, 1 << 24);
            if a != b {
                out.push(format!("{label}: smallest {name}: native {a} vm {b}"));
            }
            let lo = a.min(b);
            if lo > 0 {
                let x = run_tier(true, source, make(lo - 1)).0;
                let y = run_tier(false, source, make(lo - 1)).0;
                if x != y {
                    out.push(format!(
                        "{label}: one below {name} {lo}: native {x:?} vm {y:?}"
                    ));
                }
            }
        }
        let top = smallest(false, source, &with_allocation, 1 << 24);
        let stride = (top / 300).max(1);
        let mut limit = 0;
        while limit < top + 64 {
            let x = run_tier(true, source, with_allocation(limit)).0;
            let y = run_tier(false, source, with_allocation(limit)).0;
            if x != y {
                out.push(format!(
                    "{label}: allocation {limit}: native {x:?} vm {y:?}"
                ));
                break;
            }
            limit += stride;
        }
    }
    if sweep_steps {
        let top = if v.is_ok() {
            smallest(false, source, &with_steps, 1 << 24).min(20_000)
        } else {
            3000
        };
        let stride = (top / 400).max(1);
        let mut limit = 0;
        while limit <= top + 2 {
            let x = run_tier(true, source, with_steps(limit)).0;
            let y = run_tier(false, source, with_steps(limit)).0;
            if x != y {
                out.push(format!("{label}: steps {limit}: native {x:?} vm {y:?}"));
                break;
            }
            limit += stride;
        }
    }
    out
}

const P: &str = "record P:\n    x: Int\n    y: Int\n\n";

fn programs() -> Vec<(&'static str, String)> {
    vec![
        ("records-push-big", format!("{P}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i * 2))\n        set i = i + 1\n    return xs\n\nfn main() -> Unit:\n    let xs = build(5000)\n    print(len(xs))\n    print(xs[4999].y + xs[0].x)\n")),
        ("records-push-two-lists", format!("{P}fn build(n: Int) -> Int:\n    var xs: List[P] = []\n    var ys: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i * 2))\n        set ys = list_push(ys, i)\n        set i = i + 1\n    var t = 0\n    var j = 0\n    while j < n:\n        set t = t + xs[j].y - ys[j]\n        set j = j + 1\n    return t\n\nfn main() -> Unit:\n    print(build(5000))\n")),
        ("some-text-via-fn-value", "fn wrap(t: Text) -> Option[Text]:\n    return Some(t)\n\nfn go(f: fn(Text) -> Option[Text], n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        match f(\"ab\"):\n            Some(q):\n                set total = total + len(q)\n            None:\n                set total = total - 1\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(go(wrap, 20))\n".to_string()),
        ("some-direct-native", format!("{P}fn wrap(p: P) -> Option[P]:\n    return Some(p)\n\nfn go(n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        match wrap(P(i, i + 1)):\n            Some(q):\n                set total = total + q.x + q.y\n            None:\n                set total = total - 1\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(go(20))\n")),
        ("capture-big-list-push", "fn call(f: fn(Int) -> List[Int], n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        let ys = f(i)\n        set t = t + len(ys) + ys[len(ys) - 1] + ys[0]\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    let cap = list_range(0, 40)\n    let names = [\"a\", \"b\", \"c\", \"d\", \"e\", \"f\", \"g\", \"h\", \"i\", \"j\"]\n    print(call(fn(i: Int) -> List[Int]: list_push(cap, i + len(names[i % 10])), 30))\n    print(cap)\n    print(call(fn(i: Int) -> List[Int]: cap, 30))\n".to_string()),
        ("alias-set-through-idl", "fn idl(a: List[Int]) -> List[Int]:\n    return a\n\nfn via(f: fn(List[Int]) -> List[Int], n: Int) -> Int:\n    var xs = [1, 2, 3]\n    set xs = list_push(xs, n)\n    var ys = idl(f(xs))\n    set ys = list_set(ys, 0, 99)\n    return xs[0] * 1000 + ys[0]\n\nfn main() -> Unit:\n    print(via(fn(a: List[Int]) -> List[Int]: a, 0))\n    print(via(fn(a: List[Int]) -> List[Int]: a, 1))\n".to_string()),
        ("alias-push-through-idl", "fn idl(a: List[Int]) -> List[Int]:\n    return a\n\nfn via(f: fn(List[Int]) -> List[Int], n: Int) -> Int:\n    var xs = [1, 2, 3]\n    set xs = list_push(xs, n)\n    var ys = idl(f(xs))\n    set ys = list_push(ys, 7)\n    return len(xs) * 1000 + len(ys)\n\nfn main() -> Unit:\n    print(via(fn(a: List[Int]) -> List[Int]: a, 0))\n    print(via(fn(a: List[Int]) -> List[Int]: a, 1))\n".to_string()),
        ("alias-set-direct", "fn via(f: fn(List[Int]) -> List[Int], n: Int) -> Int:\n    var xs = [1, 2, 3]\n    set xs = list_push(xs, n)\n    var ys = f(xs)\n    let t = ys[0]\n    set xs = list_set(xs, 1, 50)\n    return xs[1] * 1000 + ys[1] + t\n\nfn main() -> Unit:\n    print(via(fn(a: List[Int]) -> List[Int]: a, 0))\n".to_string()),
        ("alias-records-set", format!("{P}fn via(f: fn(List[P]) -> List[P], n: Int) -> Int:\n    var xs = [P(1, 2), P(3, 4)]\n    set xs = list_push(xs, P(n, n))\n    let ys = f(xs)\n    set xs = list_push(xs, P(9, 9))\n    return len(xs) * 1000 + len(ys) + ys[0].x\n\nfn main() -> Unit:\n    print(via(fn(a: List[P]) -> List[P]: a, 0))\n")),
        ("alias-callee-pushes-arg", "fn via(f: fn(List[Int]) -> List[Int], n: Int) -> Int:\n    var xs = [1, 2, 3]\n    set xs = list_push(xs, n)\n    let ys = f(xs)\n    return len(xs) * 1000 + len(ys)\n\nfn grow(a: List[Int]) -> List[Int]:\n    var b = a\n    set b = list_push(b, 1)\n    return b\n\nfn main() -> Unit:\n    print(via(grow, 0))\n    print(via(fn(a: List[Int]) -> List[Int]: list_push(a, 5), 0))\n".to_string()),
        ("alias-arg-set-after", "fn via(f: fn(List[Int]) -> List[Int], n: Int) -> Int:\n    var xs = [1, 2, 3]\n    let ys = f(xs)\n    set xs = list_set(xs, 0, 50)\n    return xs[0] * 1000 + ys[0] + n\n\nfn main() -> Unit:\n    print(via(fn(a: List[Int]) -> List[Int]: a, 0))\n".to_string()),
        ("alias-arg-push-after", "fn via(f: fn(List[Int]) -> List[Int], n: Int) -> Int:\n    var xs = [1, 2, 3]\n    let ys = f(xs)\n    set xs = list_push(xs, n)\n    return len(xs) * 1000 + len(ys)\n\nfn main() -> Unit:\n    print(via(fn(a: List[Int]) -> List[Int]: a, 0))\n".to_string()),
        ("alias-arg-push-loop", "fn via(f: fn(List[Int]) -> List[Int], n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    let ys = f(xs)\n    set xs = list_push(xs, n)\n    return len(xs) * 1000 + len(ys)\n\nfn main() -> Unit:\n    print(via(fn(a: List[Int]) -> List[Int]: a, 5))\n".to_string()),
        ("alias-capture-closure-push-after", "fn call(f: fn(Int) -> List[Int]) -> Int:\n    return len(f(0))\n\nfn via(n: Int) -> Int:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    let g = fn(k: Int) -> List[Int]: xs\n    set xs = list_push(xs, n)\n    return len(xs) * 1000 + call(g)\n\nfn main() -> Unit:\n    print(via(5))\n".to_string()),
        ("batch-array-capture", "fn work(xs: List[Int], a: Array[f64]) -> Float64:\n    let ys = map_list(xs, fn(i: Int) -> Float64: array_get(a, i) * 2.0)\n    return fold_list(ys, 0.0, fn(s: Float64, y: Float64) -> Float64: s + y)\n\nfn main() -> Unit:\n    let a = array_f64_linspace(0.0, 1.0, 6)\n    print(work([0, 1, 2, 3, 4, 5], a))\n    print(work([0, 1, 2, 3, 4, 5, 2, 1], a))\n    print(work([0, 1, 6], a))\n".to_string()),
        ("batch-array-capture-ok", "fn work(xs: List[Int], a: Array[i64], b: Array[f64]) -> Int:\n    let ys = map_list(xs, fn(i: Int) -> Int: array_get(a, i % array_size(a)) + float_to_int(array_get(b, i % 3)))\n    let zs = filter_list(xs, fn(i: Int) -> Bool: array_get(a, i % 4) > 1)\n    return fold_list(ys, len(zs), fn(s: Int, y: Int) -> Int: s * 3 + y)\n\nfn main() -> Unit:\n    let a = array_i64_range(0, 8, 1)\n    let b = array_f64_linspace(0.0, 4.0, 3)\n    var k = 0\n    while k < 3:\n        print(work(list_range(0, 20 + k), a, b))\n        set k = k + 1\n".to_string()),
        ("text-records", "record R:\n    name: Text\n    v: Int\n\nfn build(n: Int) -> List[R]:\n    var xs: List[R] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, R(\"n\" + int_to_text(i % 3), i))\n        set i = i + 1\n    return xs\n\nfn count(xs: List[R]) -> Int:\n    var c = 0\n    var i = 1\n    while i < len(xs):\n        if xs[i] == xs[i - 1]:\n            set c = c + 1\n        if xs[i].name == xs[0].name:\n            set c = c + 10\n        set i = i + 1\n    return c\n\nfn main() -> Unit:\n    let xs = build(40)\n    print(count(xs))\n    print(xs[5])\n    print(R(\"a\", 1) == R(\"a\", 1))\n".to_string()),
        ("records-via-fn-value", format!("{P}fn mk(n: Int) -> List[P]:\n    return [P(n, 1), P(n + 1, 2)]\n\nfn via(f: fn(Int) -> List[P], n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        let ys = f(i)\n        set t = t + ys[0].x + ys[1].y + len(ys)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    let cap = [P(7, 7)]\n    print(via(mk, 30))\n    print(via(fn(i: Int) -> List[P]: list_push(cap, P(i, i)), 30))\n    print(cap)\n")),
        ("some-text-direct", "fn wrap(t: Text) -> Option[Text]:\n    return Some(t)\n\nfn main() -> Unit:\n    match wrap(\"ab\"):\n        Some(q):\n            print(q)\n        None:\n            print(\"none\")\n".to_string()),
        ("some-option-via-fn-value", format!("{P}fn wrap(p: Option[P]) -> Option[Option[P]]:\n    return Some(p)\n\nfn go(f: fn(Option[P]) -> Option[Option[P]], n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        match f(Some(P(i, 1))):\n            Some(q):\n                set total = total + 1\n            None:\n                set total = total - 1\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(go(wrap, 12))\n    print(wrap(Some(P(1, 2))) == Some(Some(P(1, 2))))\n")),
        ("some-direct-and-indirect", format!("{P}fn wrap(p: P) -> Option[P]:\n    return Some(p)\n\nfn go(f: fn(P) -> Option[P], n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        match f(P(i, i + 1)):\n            Some(q):\n                set total = total + q.x\n            None:\n                set total = total - 1\n        match wrap(P(i, 1)):\n            Some(q):\n                set total = total + q.y\n            None:\n                set total = total - 1\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(go(wrap, 15))\n")),
        ("some-via-filter-fold", format!("{P}fn wrap(p: P) -> Option[P]:\n    return Some(p)\n\nfn keep(os: List[Option[P]]) -> Int:\n    return len(os)\n\nfn go(ps: List[P]) -> Int:\n    let os = map_list(ps, wrap)\n    let n = fold_list(os, 0, fn(a: Int, o: Option[P]) -> Int: a + 1)\n    return keep(os) + n\n\nfn main() -> Unit:\n    print(go([P(1, 2), P(3, 4), P(5, 6)]))\n    print(go([P(1, 2)]))\n")),
        // Forwarder Some(p) reached through a function value.
        ("some-via-fn-value", format!("{P}fn wrap(p: P) -> Option[P]:\n    return Some(p)\n\nfn go(f: fn(P) -> Option[P], n: Int) -> Int:\n    var total = 0\n    var i = 0\n    while i < n:\n        match f(P(i, i + 1)):\n            Some(q):\n                set total = total + q.x + q.y\n            None:\n                set total = total - 1\n        set i = i + 1\n    return total\n\nfn main() -> Unit:\n    print(go(wrap, 20))\n    print(go(wrap, 3))\n")),
        ("some-via-map", format!("{P}fn wrap(p: P) -> Option[P]:\n    return Some(p)\n\nfn go(ps: List[P]) -> Int:\n    let os = map_list(ps, wrap)\n    return len(os)\n\nfn main() -> Unit:\n    print(go([P(1, 2), P(3, 4), P(5, 6)]))\n")),
        // Long loop of record pushes: safepoint reclaim with a List[P] root.
        ("records-reclaim", format!("{P}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i * 2))\n        let t = int_to_text(i) + \"x\"\n        set i = i + len(t) - len(t) + 1\n    return xs\n\nfn main() -> Unit:\n    let xs = build(3000)\n    print(len(xs))\n    print(xs[2999].y + xs[0].x + xs[1500].y)\n")),
        ("records-reclaim-read", format!("{P}fn build(n: Int) -> Int:\n    var xs: List[P] = []\n    var s = \"\"\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i * 2))\n        set s = int_to_text(i)\n        set i = i + 1\n    var t = 0\n    var j = 0\n    while j < len(xs):\n        set t = t + xs[j].y\n        set j = j + 1\n    return t + len(s)\n\nfn main() -> Unit:\n    print(build(4000))\n")),
        ("records-eq", format!("{P}fn eqs(n: Int) -> Int:\n    var xs: List[P] = []\n    var ys: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, 1))\n        set ys = list_push(ys, P(i, 1))\n        set i = i + 1\n    var c = 0\n    if xs == ys:\n        set c = c + 1\n    if xs[0] == ys[0]:\n        set c = c + 10\n    if xs[0] == xs[1]:\n        set c = c + 100\n    return c\n\nfn main() -> Unit:\n    print(eqs(5))\n")),
        ("records-literal-list-ret", format!("{P}fn mk(i: Int) -> List[P]:\n    return [P(i, 1), P(i + 1, 2), P(i + 2, 3)]\n\nfn use_it(n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        var a = mk(i)\n        set a = list_push(a, P(9, 9))\n        let b = mk(i + 100)\n        set t = t + a[0].x + b[2].y + len(a)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(use_it(50))\n    print(mk(3))\n")),
        ("records-push-limit", format!("{P}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i * 2))\n        set i = i + 1\n    return xs\n\nfn main() -> Unit:\n    print(len(build(70)))\n")),
        // Closure capturing a list, returning it; caller pushes.
        ("capture-return-push", "fn via(f: fn(Int) -> List[Int], i: Int) -> List[Int]:\n    let ys = f(i)\n    return ys\n\nfn outer(cap: List[Int], n: Int) -> Int:\n    var zs = via(fn(i: Int) -> List[Int]: cap, 0)\n    var i = 0\n    while i < n:\n        set zs = list_push(zs, i)\n        set i = i + 1\n    return len(cap) * 100 + len(zs)\n\nfn main() -> Unit:\n    let cap = [1, 2, 3]\n    print(outer(cap, 4))\n    print(outer(cap, 2))\n    print(cap)\n".to_string()),
        ("capture-push-in-callee", "fn call(f: fn(Int) -> List[Int], n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        let ys = f(i)\n        set t = t + len(ys) + ys[len(ys) - 1]\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    let cap = [1, 2, 3]\n    let word = \"abc\"\n    print(call(fn(i: Int) -> List[Int]: list_push(cap, i + len(word)), 30))\n    print(cap)\n    print(call(fn(i: Int) -> List[Int]: list_push(list_push(cap, i), i), 30))\n    print(cap)\n".to_string()),
        ("capture-text-many", "fn call(f: fn(Int) -> Text, n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        let s = f(i)\n        set t = t + len(s)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    var k = 0\n    var tot = 0\n    while k < 40:\n        let w = int_to_text(k * 1000)\n        let xs = [k, k + 1]\n        set tot = tot + call(fn(i: Int) -> Text: w + int_to_text(xs[i % 2]), 50)\n        set k = k + 1\n    print(tot)\n".to_string()),
        ("capture-text-reclaim", "fn call(f: fn(Int) -> Text, n: Int) -> Int:\n    var t = 0\n    var acc = \"\"\n    var i = 0\n    while i < n:\n        let s = f(i)\n        set acc = s + int_to_text(i)\n        set t = t + len(s) + len(acc)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    let w = \"word\"\n    let xs = [5, 6, 7]\n    print(call(fn(i: Int) -> Text: w + int_to_text(xs[i % 3]), 5000))\n".to_string()),
        // Two closures alternate; error inside second.
        ("capture-error", "fn alt(f: fn(Int) -> Int, g: fn(Int) -> Int, n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        set t = t + f(i) + g(i)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    let a = [1, 2, 3, 4, 5]\n    let b = [9, 8]\n    let w = \"hey\"\n    print(alt(fn(i: Int) -> Int: a[i] + len(w), fn(i: Int) -> Int: b[i % 2], 5))\n    print(alt(fn(i: Int) -> Int: a[i] + len(w), fn(i: Int) -> Int: b[i], 5))\n".to_string()),
        // Closure capturing function value & list, calling through.
        ("capture-fn", "fn call(f: fn(Int) -> Int, n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        set t = t + f(i)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    let xs = [3, 4, 5]\n    let g = fn(i: Int) -> Int: xs[i % 3] * 2\n    let h = fn(i: Int) -> Int: g(i) + xs[0]\n    print(call(h, 20))\n    print(call(fn(i: Int) -> Int: h(i) + g(i), 20))\n".to_string()),
        // Indirect entry into a ListPushLocal function.
        ("indirect-push", "fn build(n: Int) -> List[Int]:\n    var xs: List[Int] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, i * i)\n        set i = i + 1\n    return xs\n\nfn call(f: fn(Int) -> List[Int], n: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < n:\n        let ys = f(i)\n        set t = t + len(ys)\n        if len(ys) > 0:\n            set t = t + ys[len(ys) - 1]\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(call(build, 40))\n    print(len(map_list([1, 2, 3], build)))\n".to_string()),
        ("indirect-push-records", format!("{P}fn build(n: Int) -> List[P]:\n    var xs: List[P] = []\n    var i = 0\n    while i < n:\n        set xs = list_push(xs, P(i, i * i))\n        set i = i + 1\n    return xs\n\nfn call(f: fn(Int) -> List[P], n: Int) -> Int:\n    var t = 0\n    var i = 1\n    while i < n:\n        let ys = f(i)\n        set t = t + len(ys) + ys[len(ys) - 1].y\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(call(build, 40))\n")),
        // Row maps.
        ("rows-fold-list-carry", "fn work(rows: List[List[Int]]) -> Int:\n    let last = fold_list(rows, [0], fn(acc: List[Int], r: List[Int]) -> List[Int]: r)\n    return len(last)\n\nfn main() -> Unit:\n    print(work([[1, 2], [3, 4, 5], [6]]))\n".to_string()),
        ("rows-fold-text", "fn work(rows: List[List[Text]]) -> Int:\n    return fold_list(rows, 0, fn(acc: Int, r: List[Text]) -> Int: acc + len(r[0] + r[len(r) - 1]))\n\nfn main() -> Unit:\n    print(work([[\"a\", \"bb\"], [\"ccc\"], [\"d\", \"e\", \"f\"]]))\n".to_string()),
        ("rows-filter-then-index", "fn work(rows: List[List[Int]], k: Int) -> Int:\n    let kept = filter_list(rows, fn(r: List[Int]) -> Bool: len(r) > k)\n    let again = filter_list(kept, fn(r: List[Int]) -> Bool: r[0] > 0)\n    return len(kept) * 100 + len(again) * 10 + kept[0][0]\n\nfn main() -> Unit:\n    print(work([[1, 2], [3, 4, 5], [6], [-1, 2, 3]], 1))\n    print(work([[1, 2], [3, 4, 5], [6]], 5))\n".to_string()),
        ("rows-step-error", "fn work(rows: List[List[Int]]) -> Int:\n    let s = map_list(rows, fn(r: List[Int]) -> Int: r[0] + r[1])\n    return fold_list(s, 0, fn(a: Int, x: Int) -> Int: a + x)\n\nfn main() -> Unit:\n    print(work([[1, 2], [3, 4, 5], [6, 7]]))\n    print(work([[1, 2], [3, 4, 5], [6]]))\n".to_string()),
        ("rows-nested-capture", "fn work(rows: List[List[Int]], scale: List[Int]) -> Int:\n    let s = map_list(rows, fn(r: List[Int]) -> Int: fold_list(r, 0, fn(a: Int, x: Int) -> Int: a + x * scale[0]))\n    let t = any_list(rows, fn(r: List[Int]) -> Bool: all_list(r, fn(x: Int) -> Bool: x > scale[1]))\n    var b = 0\n    if t:\n        set b = 1\n    return fold_list(s, b, fn(a: Int, x: Int) -> Int: a + x)\n\nfn main() -> Unit:\n    print(work([[1, 2], [3, 4, 5], [6, 7]], [2, 2]))\n".to_string()),
        ("rows-float", "fn work(rows: List[List[Float64]]) -> Float64:\n    let s = map_list(rows, fn(r: List[Float64]) -> Float64: r[0] / r[1])\n    return fold_list(s, 0.0, fn(a: Float64, x: Float64) -> Float64: a + x)\n\nfn main() -> Unit:\n    print(work([[1.0, 2.0], [3.0, 4.0], [6.0, 7.0]]))\n    print(work([[1.0, 0.0]]))\n".to_string()),
        ("rows-map-returns-row", "fn work(rows: List[List[Int]]) -> Int:\n    let s = map_list(rows, fn(r: List[Int]) -> List[Int]: list_push(r, 1))\n    return len(s) + len(s[0])\n\nfn main() -> Unit:\n    print(work([[1, 2], [3, 4, 5], [6, 7]]))\n".to_string()),
        // Arrays captured & returned.
        ("array-capture", "fn call(f: fn(Int) -> Float64, n: Int) -> Float64:\n    var t = 0.0\n    var i = 0\n    while i < n:\n        set t = t + f(i)\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    let a = array_f64_linspace(0.0, 1.0, 5)\n    print(call(fn(i: Int) -> Float64: array_get(a, i % 5), 12))\n    print(call(fn(i: Int) -> Float64: array_get(a, i), 12))\n".to_string()),
        ("array-mutate-after", "fn first(a: Array[i64]) -> Array[i64]:\n    return a\n\nfn go(a: Array[i64]) -> Int:\n    var b = first(a)\n    set b = array_set(b, 0, 99)\n    return array_get(a, 0) * 1000 + array_get(b, 0)\n\nfn main() -> Unit:\n    let a = array_i64_range(0, 5, 1)\n    print(go(a))\n    print(go(a))\n    print(a)\n".to_string()),
    ]
}

#[test]
fn machine_code_matches_the_interpreter() {
    let only = std::env::var("PROBE").ok();
    let mut all = Vec::new();
    for (label, source) in programs() {
        if only.as_deref().is_some_and(|o| o != label) {
            continue;
        }
        let sweep = !label.starts_with("records-reclaim") && !label.starts_with("capture-text");
        let found = diff(label, &source, sweep);
        for f in &found {
            eprintln!("DIFF {f}");
        }
        all.extend(found);
    }
    assert!(all.is_empty(), "{}", all.join("\n"));
}
