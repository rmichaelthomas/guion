//! Updates whose cost depends on who holds the value, decided in machine code at run time as the
//! interpreter decides them: `list_push` and `list_set` that hand back a list (pushed to or set in
//! a list a call returned, a parameter, a copy of one), in-place array kernels and `array_set` on
//! a local copied from a parameter or on an array a call returned, an array a store replaces, and
//! machine code's own loops for `array_sum` and the element-wise kernels with a scalar. Each
//! program runs on both tiers with the same output, errors, trace and the same smallest
//! allocation and step limits, and the functions named must have machine code. Programs whose `main` stays on the interpreter
//! (it calls `parallel_map`) also check that what machine code charged is what the interpreter
//! charges: the interpreter allocates after the machine-code calls return, so an overcharge
//! would move the smallest allocation limit.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::same_tiers;

#[cfg(feature = "jit")]
fn compiled_names(source: &str) -> Vec<String> {
    use guion_runtime::{HostPolicy, Runtime};
    let artifact = guion_compiler::compile("held.gu", source).expect("program compiles");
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

// `list_push` and `list_set` that hand back a list ---------------------------------------------

#[cfg(feature = "jit")]
#[test]
fn a_list_a_call_returned_is_pushed_to_and_set() {
    let output = check(
        "kit",
        "fn identity_list(xs: List[Int]) -> List[Int]:
    return xs

fn pushes(xs: List[Int]) -> List[Int]:
    let ys = identity_list(xs)
    return list_push(ys, 9)

fn sets(xs: List[Int]) -> List[Int]:
    let ys = identity_list(xs)
    return list_set(ys, 0, 9)

fn main() -> Unit:
    print(pushes([1, 2]))
    print(sets([1, 2]))
    let a = [1, 2, 3]
    print(pushes(a))
    print(sets(a))
    print(a)
    var b = pushes(a)
    set b = list_push(b, 4)
    set b = list_push(b, 5)
    set b = list_push(b, 6)
    print(b)
",
        &["identity_list", "pushes", "sets"],
    );
    assert_eq!(
        output.as_deref(),
        Ok("[1, 2, 9]\n[9, 2]\n[1, 2, 3, 9]\n[9, 2, 3]\n[1, 2, 3]\n[1, 2, 3, 9, 4, 5, 6]\n")
    );
}

#[cfg(feature = "jit")]
#[test]
fn an_update_charges_what_the_interpreter_charges() {
    let output = check(
        "vm tail",
        "fn identity_list(xs: List[Int]) -> List[Int]:
    return xs

fn pushes(xs: List[Int]) -> List[Int]:
    let ys = identity_list(xs)
    return list_push(ys, 9)

fn build(n: Int) -> List[Int]:
    var xs: List[Int] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, i)
        set i = i + 1
    return xs

fn main() -> Unit:
    let r = parallel_map([1, 2], fn(x: Int) -> Int: x + 1, 1)
    var b = pushes(build(300))
    set b = list_push(b, 4)
    print(len(b))
    var c = build(10)
    var d = pushes(c)
    set d = list_push(d, 4)
    set c = list_push(c, 5)
    print(len(d) + len(c))
    print(len(build(200)))
",
        &["pushes", "build"],
    );
    assert_eq!(output.as_deref(), Ok("302\n23\n200\n"));
}

#[cfg(feature = "jit")]
#[test]
fn updates_that_are_not_returned_and_every_item_kind() {
    let output = check(
        "non-return forms",
        "fn fresh(n: Int) -> List[Int]:
    var xs: List[Int] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, i)
        set i = i + 1
    return xs

fn f(n: Int) -> Int:
    let ys = list_push(fresh(n), 7)
    let zs = list_push(ys, 8)
    let ws = list_set(fresh(n), 0, 3)
    return len(ys) + len(zs) + ws[0]

fn g(xs: List[Float64]) -> List[Float64]:
    let ys = list_push(xs, 1.5)
    return list_push(ys, 2.5)

fn h(xs: List[Text]) -> List[Text]:
    return list_push(xs, \"z\")

fn main() -> Unit:
    let r = parallel_map([1, 2], fn(x: Int) -> Int: x + 1, 1)
    print(f(40))
    let a = [1.0, 2.0]
    print(g(a))
    print(g([3.0]))
    var e: List[Float64] = []
    set e = list_push(e, 1.0)
    print(g(e))
    print(h([\"a\"]))
    let t = [\"q\", \"r\"]
    print(h(t))
    print(t)
    var u = h(t)
    set u = list_push(u, \"w\")
    print(u)
",
        &["fresh", "f", "g", "h"],
    );
    assert!(output.is_ok(), "{output:?}");
}

#[cfg(feature = "jit")]
#[test]
fn machine_code_callers_mark_the_lists_they_hold() {
    let output = check(
        "native caller",
        "fn identity_list(xs: List[Int]) -> List[Int]:
    return xs

fn pushes(xs: List[Int]) -> List[Int]:
    let ys = identity_list(xs)
    return list_push(ys, 9)

fn build(n: Int) -> List[Int]:
    var xs: List[Int] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, i)
        set i = i + 1
    return xs

fn rec(xs: List[Int], n: Int) -> List[Int]:
    if n == 0:
        return xs
    return rec(list_push(xs, n), n - 1)

fn direct(xs: List[Int]) -> List[Int]:
    return list_push(identity_list(xs), 1)

fn caller(n: Int) -> Int:
    let a = build(n)
    let b = pushes(a)
    let c = pushes(build(n))
    var d = pushes(build(n))
    set d = list_push(d, 1)
    let e = pushes(identity_list(a))
    let f = direct(build(n))
    let g = direct(a)
    return len(a) + len(b) + len(c) + len(d) + a[0] + len(e) + len(f) + len(g)

fn looped(xs: List[Int], n: Int) -> Int:
    var ys = xs
    var i = 0
    while i < n:
        let zs = list_push(ys, i)
        set ys = zs
        set i = i + 1
    return len(ys) + len(xs)

fn main() -> Unit:
    let r = parallel_map([1, 2], fn(x: Int) -> Int: x + 1, 1)
    print(len(rec(build(3), 5)))
    let a = build(3)
    print(len(rec(a, 3)))
    print(len(a))
    print(caller(5))
    print(caller(9))
    print(looped([1, 2], 50))
    let q = build(4)
    print(looped(q, 20))
    print(len(q))
    print(len(build(100)))
",
        &["pushes", "direct", "caller", "looped"],
    );
    assert!(output.is_ok(), "{output:?}");
}

#[cfg(feature = "jit")]
#[test]
fn closures_function_values_bools_and_floats() {
    let output = check(
        "closures and values",
        "fn pushes(xs: List[Int]) -> List[Int]:
    return list_push(xs, 9)

fn captured(xs: List[Int]) -> List[Int]:
    let g = fn(k: Int) -> Int: len(xs) + k
    return list_push(xs, g(1))

fn bools(xs: List[Bool]) -> List[Bool]:
    let ys = list_set(xs, 0, false)
    return list_push(ys, true)

fn floats(xs: List[Float64]) -> List[Float64]:
    return list_set(xs, 0, 9.5)

fn main() -> Unit:
    let f = pushes
    let a = [1, 2]
    print(f(a))
    print(f([3]))
    print(captured(a))
    print(captured([4, 5]))
    print(bools([true, true]))
    let bs = [true]
    print(bools(bs))
    print(bs)
    let fl = [1.5, 2.5]
    print(floats(fl))
    print(fl)
    var fb: List[Float64] = []
    set fb = list_push(fb, 1.0)
    var fc = floats(fb)
    set fc = list_push(fc, 2.0)
    set fc = list_push(fc, 3.0)
    print(fc)
    print(floats([7.5]))
",
        &["bools", "floats"],
    );
    assert!(output.is_ok(), "{output:?}");
}

// Array kernels and `array_set` whose holders are counted at run time ----------------------------

#[cfg(feature = "jit")]
#[test]
fn array_kernels_on_a_copy_of_a_parameter_or_a_returned_parameter() {
    let output = check(
        "arrays",
        "fn same(a: Array[f64]) -> Array[f64]:
    return a

fn from_param(a: Array[f64]) -> Array[f64]:
    var b = a
    set b = array_add_scalar(b, 1.0)
    set b = array_mul_scalar(b, 2.0)
    return b

fn from_call(a: Array[f64]) -> Array[f64]:
    var b = same(a)
    set b = array_add_scalar(b, 1.0)
    set b = array_add(b, b)
    return b

fn sets_param(a: Array[f64]) -> Array[f64]:
    var b = a
    set b = array_set(b, 0, 7.0)
    set b = array_set(b, 1, 8.0)
    return b

fn fresh(n: Int) -> Array[f64]:
    return array_f64([1.0, 2.0, 3.0, 4.0])

fn caller(n: Int) -> Float64:
    let a = fresh(n)
    let b = from_param(a)
    let c = from_param(fresh(n))
    let d = sets_param(fresh(n))
    let e = sets_param(a)
    let f = from_call(a)
    return array_sum(a) + array_sum(b) + array_sum(c) + array_sum(d) + array_sum(e) + array_sum(f)

fn size(n: Int) -> Int:
    return len(array_to_list(from_param(fresh(n)))) + len(array_to_list(sets_param(fresh(n))))

fn main() -> Unit:
    let a = array_f64([1.0, 2.0, 3.0, 4.0])
    print(array_sum(from_param(a)))
    print(array_sum(from_call(a)))
    print(array_sum(sets_param(a)))
    print(array_sum(a))
    print(array_sum(from_param(array_f64([1.0, 2.0]))))
    print(caller(1))
    print(parallel_map([1, 2, 3], size, 1))
    print(array_sum(from_param(array_f64([5.0, 6.0]))))
",
        &[
            "same",
            "from_param",
            "from_call",
            "sets_param",
            "fresh",
            "caller",
            "size",
        ],
    );
    assert_eq!(
        output.expect("runs"),
        "28\n28\n22\n10\n10\n138\nOk([8, 8, 8])\n26\n"
    );
}

#[cfg(feature = "jit")]
#[test]
fn array_updates_on_a_held_array_raise_the_interpreters_errors() {
    for (label, body, expected) in [
        (
            "index",
            "    var b = a\n    set b = array_set(b, 9, 1.0)\n    return b\n",
            "R_ARRAY_INDEX",
        ),
        (
            "divides by zero",
            "    var b = a\n    set b = array_add_scalar(b, 1.0)\n    set b = array_div_scalar(b, 0.0)\n    return b\n",
            "R_DIV_ZERO",
        ),
        (
            "not finite",
            "    var b = a\n    set b = array_add_scalar(b, 1.0)\n    set b = array_mul_scalar(b, 1.0e308)\n    return b\n",
            "R_FLOAT_NONFINITE",
        ),
    ] {
        let source = format!(
            "fn update(a: Array[f64]) -> Array[f64]:\n{body}\nfn main() -> Unit:\n    let a = array_f64([1.0, 2.0])\n    print(array_sum(update(a)))\n    print(array_sum(update(array_f64([3.0]))))\n"
        );
        let output = check(label, &source, &[]);
        let error = output.expect_err("raises");
        assert!(error.starts_with(expected), "{label}: {error}");
    }
}

// Machine code's own loops for `array_sum` and the element-wise kernels with a scalar ----------

#[cfg(feature = "jit")]
#[test]
fn sums_and_scalar_kernels_of_every_length_match_the_kernels() {
    // Lengths on each side of the sum's three orders of addition (one running sum under 8,
    // eight up to 128, halves beyond), with values whose sums depend on that order.
    let output = check(
        "own loops",
        "fn values(n: Int) -> Array[f64]:
    var xs: List[Float64] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, int_to_float((i * 7919) % 1013) / 7.0 + 1.0e-9 * int_to_float(i))
        set i = i + 1
    return array_f64(xs)

fn work(n: Int) -> Float64:
    let a = values(n)
    var b = array_add_scalar(a, 0.1)
    set b = array_mul_scalar(array_sub_scalar(b, 0.3), 1.7)
    set b = array_div_scalar(b, 3.0)
    var total = 0.0
    var i = 0
    while i < 3:
        set total = total + array_sum(array_add_scalar(a, 1.5)) + array_sum(b)
        set b = array_mul_scalar(array_add_scalar(b, 0.5), 0.5)
        set i = i + 1
    return total + array_sum(a) * 1.0e-3

fn main() -> Unit:
    print(parallel_map([0, 1, 7, 8, 9, 15, 16, 17, 127, 128, 129, 130, 255, 300, 1000], work, 1))
    print(work(64))
    print(work(129))
",
        &["values", "work"],
    );
    assert!(output.is_ok(), "{output:?}");
}

#[cfg(feature = "jit")]
#[test]
fn own_loops_raise_the_kernels_errors() {
    for (label, body, expected) in [
        (
            "not finite in a copy",
            "    let b = array_mul_scalar(a, 1.0e300)\n    return array_sum(b)\n",
            "R_FLOAT_NONFINITE",
        ),
        (
            "not finite in place",
            "    var b = array_add_scalar(a, 0.0)\n    set b = array_mul_scalar(b, 1.0e300)\n    return array_sum(b)\n",
            "R_FLOAT_NONFINITE",
        ),
        (
            "divides by zero",
            "    return array_sum(array_div_scalar(a, 0.0))\n",
            "R_DIV_ZERO",
        ),
        (
            "divides by negative zero in place",
            "    var b = array_add_scalar(a, 1.0)\n    set b = array_div_scalar(b, -0.0)\n    return array_sum(b)\n",
            "R_DIV_ZERO",
        ),
        (
            "a sum that is not finite",
            "    return array_sum(array_mul_scalar(a, 1.0e305))\n",
            "R_FLOAT_NONFINITE",
        ),
    ] {
        let source = format!(
            "fn run(a: Array[f64]) -> Float64:\n{body}\nfn make(n: Int) -> Array[f64]:\n    return array_f64([1.0, 2.0, 1.0e10, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0])\n\nfn main() -> Unit:\n    print(run(make(1)))\n"
        );
        let output = check(label, &source, &["run", "make"]);
        let error = output.expect_err("raises");
        assert!(error.starts_with(expected), "{label}: {error}");
    }
}

#[cfg(feature = "jit")]
#[test]
fn a_replaced_array_is_let_go_of_only_when_nothing_else_holds_it() {
    let output = check(
        "released on store",
        "fn same(a: Array[f64]) -> Array[f64]:
    return a

fn steps(a: Array[f64], n: Int) -> Float64:
    var b = array_add_scalar(a, 1.0)
    var c = b
    var i = 0
    var total = 0.0
    while i < n:
        set b = array_mul_scalar(array_add_scalar(b, 0.5), 0.5)
        set total = total + array_sum(c) + array_sum(b)
        set c = same(b)
        set i = i + 1
    return total + array_sum(a) + array_sum(c)

fn outer(n: Int) -> Float64:
    let a = array_f64([1.0, 2.0, 3.0])
    var x = array_add_scalar(a, 2.0)
    let y = steps(x, n)
    set x = array_add_scalar(x, 1.0)
    return y + array_sum(x) + steps(x, 2) + array_sum(x)

fn main() -> Unit:
    print(parallel_map([0, 1, 5, 40], outer, 1))
    print(outer(3))
",
        &["same", "steps", "outer"],
    );
    assert!(output.is_ok(), "{output:?}");
}
