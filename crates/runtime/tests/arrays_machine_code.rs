//! Every array kernel runs in machine code, calling the same Rust kernel the interpreter calls:
//! a function that builds an array, pushes one onto a list, holds one in a record field, an
//! `Option` or a `Result`, or returns one has machine code, and the output, the errors, the
//! allocation charges and the step charges are the interpreter's, at the limits too.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use guion_model::{ArrayFunction, ElementType};
use sort_support::{same_tiers, with_allocation};

/// Arrays every case reads: `a` and `b` are `Array[f64]`, `i` and `codes` are `Array[i64]`, `m`
/// is `Array[bool]`.
const PARAMS: &str =
    "a: Array[f64], b: Array[f64], i: Array[i64], codes: Array[i64], m: Array[bool]";
const ARGUMENTS: &str = "a, b, i, codes, m";
const SETUP: &str = "    let a = array_f64([1.5, -2.0, 3.0, 4.5])
    let b = array_f64([0.5, 2.0, -1.0, 3.0])
    let i = array_i64([2, 0, 3, 1])
    let codes = array_i64([0, 1, 0, 2])
    let m = array_bool([true, false, true, true])
";

/// (result type, expression) per kernel; the expression names every kernel the case covers.
fn cases() -> Vec<(&'static str, &'static str)> {
    vec![
        ("Array[f64]", "array_f64([1.5, array_get(a, 1), 2.5])"),
        ("Array[i64]", "array_i64([3, 1, 2])"),
        ("Array[bool]", "array_bool([true, false])"),
        ("Array[f32]", "array_to_f32(a)"),
        ("Array[i8]", "array_i8_full([2, 2], 3)"),
        ("Array[f64]", "array_f64_full([2, 2], array_get(a, 0))"),
        ("Array[i64]", "array_i64_zeros([3])"),
        ("Array[u8]", "array_u8_from_bytes(array_to_bytes(a))"),
        ("Array[i64]", "array_i64_range(0, 10, 3)"),
        ("Array[f64]", "array_f64_linspace(0.0, 1.0, 5)"),
        ("Array[f64]", "array_f64_random(7, [3])"),
        ("Array[f64]", "array_f64_normal(7, [5])"),
        ("List[Int]", "array_shape(array_reshape(a, [2, 2]))"),
        ("Int", "array_ndim(array_reshape(a, [2, 2]))"),
        ("Int", "array_size(array_slice(a, 1, 3))"),
        ("Bool", "array_equal(a, array_set(a, 1, -2.0))"),
        ("Float64", "array_get(array_sub_scalar(a, 1.0), 2)"),
        ("Float64", "array_get_at(array_reshape(a, [2, 2]), [1, 0])"),
        ("Array[f64]", "array_set(a, 1, 9.5)"),
        (
            "Array[f64]",
            "array_set_at(array_reshape(a, [2, 2]), [1, 0], 9.5)",
        ),
        ("Array[f64]", "array_reshape(a, [2, 2])"),
        ("Array[f64]", "array_flatten(array_reshape(a, [2, 2]))"),
        ("Array[f64]", "array_transpose(array_reshape(a, [2, 2]))"),
        ("Array[f64]", "array_slice(a, 1, 3)"),
        ("Array[f64]", "array_concat([a, b, a])"),
        ("Array[f64]", "array_stack([a, b])"),
        ("List[Float64]", "array_to_list(a)"),
        ("List[Int]", "array_to_list(i)"),
        ("List[Bool]", "array_to_list(m)"),
        ("Bytes", "array_to_bytes(a)"),
        ("Array[f64]", "array_add(a, b)"),
        ("Array[f64]", "array_sub(a, b)"),
        ("Array[f64]", "array_mul(a, b)"),
        ("Array[f64]", "array_div(a, b)"),
        ("Array[f64]", "array_minimum(a, b)"),
        ("Array[f64]", "array_maximum(a, b)"),
        ("Array[f64]", "array_add_scalar(a, 1.5)"),
        ("Array[f64]", "array_sub_scalar(a, 1.5)"),
        ("Array[f64]", "array_mul_scalar(a, 2.0)"),
        ("Array[f64]", "array_div_scalar(a, 2.0)"),
        ("Array[f64]", "array_neg(a)"),
        ("Array[f64]", "array_abs(a)"),
        ("Array[f64]", "array_clip(a, 0.0, 2.0)"),
        ("Array[f64]", "array_sqrt(array_abs(a))"),
        ("Array[f64]", "array_exp(b)"),
        ("Array[f64]", "array_log(array_abs(a))"),
        ("Array[f64]", "array_log10(array_abs(a))"),
        ("Array[f64]", "array_log2(array_abs(a))"),
        ("Array[f64]", "array_sin(a)"),
        ("Array[f64]", "array_cos(a)"),
        ("Array[f64]", "array_tan(a)"),
        ("Array[f64]", "array_asin(array_clip(b, -1.0, 1.0))"),
        ("Array[f64]", "array_acos(array_clip(b, -1.0, 1.0))"),
        ("Array[f64]", "array_atan(a)"),
        ("Array[f64]", "array_sinh(b)"),
        ("Array[f64]", "array_cosh(b)"),
        ("Array[f64]", "array_tanh(a)"),
        ("Array[f64]", "array_floor(a)"),
        ("Array[f64]", "array_ceil(a)"),
        ("Array[f64]", "array_round(a)"),
        ("Array[f64]", "array_pow(array_abs(a), 2.5)"),
        ("Array[bool]", "array_eq(a, b)"),
        ("Array[bool]", "array_ne(a, b)"),
        ("Array[bool]", "array_lt(a, b)"),
        ("Array[bool]", "array_le(a, b)"),
        ("Array[bool]", "array_gt(a, b)"),
        ("Array[bool]", "array_ge(a, b)"),
        ("Array[bool]", "array_eq_scalar(a, 3.0)"),
        ("Array[bool]", "array_ne_scalar(a, 3.0)"),
        ("Array[bool]", "array_lt_scalar(a, 3.0)"),
        ("Array[bool]", "array_le_scalar(a, 3.0)"),
        ("Array[bool]", "array_gt_scalar(a, 3.0)"),
        ("Array[bool]", "array_ge_scalar(a, 3.0)"),
        ("Array[bool]", "array_and(m, array_gt_scalar(a, 2.0))"),
        ("Array[bool]", "array_or(m, array_gt_scalar(a, 2.0))"),
        ("Array[bool]", "array_not(m)"),
        ("Bool", "array_any(m)"),
        ("Bool", "array_all(m)"),
        ("Int", "array_count(m)"),
        ("Array[f64]", "array_where(m, a, b)"),
        ("Array[f64]", "array_filter(a, m)"),
        ("Float64", "array_sum(a)"),
        ("Float64", "array_prod(a)"),
        ("Float64", "array_min(a)"),
        ("Float64", "array_max(a)"),
        ("Int", "array_argmin(a)"),
        ("Int", "array_argmax(a)"),
        ("Float64", "array_mean(a)"),
        ("Float64", "array_var(a)"),
        ("Float64", "array_std(a)"),
        ("Array[f64]", "array_sum_axis(array_reshape(a, [2, 2]), 0)"),
        ("Array[f64]", "array_min_axis(array_reshape(a, [2, 2]), 1)"),
        ("Array[f64]", "array_max_axis(array_reshape(a, [2, 2]), 0)"),
        ("Array[f64]", "array_mean_axis(array_reshape(a, [2, 2]), 1)"),
        ("Array[f64]", "array_sort(a)"),
        ("Array[i64]", "array_argsort(a)"),
        ("Array[f64]", "array_cumsum(a)"),
        ("Float64", "array_dot(a, b)"),
        (
            "Array[f64]",
            "array_matmul(array_reshape(a, [2, 2]), array_reshape(b, [2, 2]))",
        ),
        ("Array[f64]", "array_take(a, i)"),
        ("Array[i64]", "array_factorize(codes)"),
        ("Array[i64]", "array_first_index(codes, 3)"),
        ("Array[i64]", "array_count_by(codes, 3)"),
        ("Array[f64]", "array_sum_by(a, codes, 3)"),
        ("Array[f64]", "array_min_by(a, codes, 3)"),
        ("Array[f64]", "array_max_by(a, codes, 3)"),
        ("Array[f64]", "array_mean_by(a, codes, 3)"),
        (
            "Array[i64]",
            "array_join_index(codes, array_i64([1, 2, 5]), true)",
        ),
        (
            "Array[i64]",
            "array_join_index(codes, array_i64([1, 2, 5]), false)",
        ),
        (
            "Array[f64]",
            "array_rolling_min(a, array_i64([0, 0, 1, 1, 1, 2, 3, 4, 1, 1, 0, 1]), array_f64([1.0]))",
        ),
        (
            "Array[f64]",
            "array_rolling_max(a, array_i64([0, 0, 1, 1, 1, 2, 3, 4, 1, 1, 0, 1]), array_f64([1.0]))",
        ),
        (
            "Array[f64]",
            "array_rolling_quantile(a, array_i64([0, 0, 1, 1, 1, 2, 3, 4, 1, 1, 0, 1]), array_f64([1.0, 0.5, 0.0]))",
        ),
        (
            "Array[f64]",
            "array_rolling_moments(a, array_i64([0, 0, 1, 1, 1, 2, 3, 4, 1, 1, 0, 1]), array_f64([1.0, 3.0, 1.0]))",
        ),
        (
            "Array[f64]",
            "array_ewm(a, array_f64([1.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0]), array_f64([0.5, 1.0, 0.0, 0.0, 2.0, 0.0, 0.0]))",
        ),
        (
            "Array[f64]",
            "array_select(a, array_i64([3, 0, 2, 2]))",
        ),
        (
            "Array[i64]",
            "array_calendar(codes, 2)",
        ),
        ("Array[i64]", "array_ffill_index(m, 0 - 1, 0)"),
        ("Array[i64]", "array_bfill_index(m, 1, 1)"),
        ("Array[f64]", "array_rank(a, m, 0)"),
        ("Array[f64]", "array_cummax(a)"),
        ("Array[f64]", "array_cummin(a)"),
        ("Array[i64]", "array_cumprod(i)"),
        ("Array[f64]", "array_group_median(a, codes, 3)"),
        ("Array[i64]", "array_group_nunique(a, codes, 3)"),
        ("Array[i64]", "array_hash_mix(i, 32)"),
        ("Array[i64]", "array_merge_index(codes, i, 1)"),
    ]
}

/// The program for `cases`: one function per case that takes the arrays as parameters, one that
/// builds them itself, and a `main` that prints both.
fn program(cases: &[(&str, &str)]) -> String {
    let mut source = String::new();
    for (index, (result, expression)) in cases.iter().enumerate() {
        source.push_str(&format!(
            "fn param_{index}({PARAMS}) -> {result}:\n    return {expression}\n\n\
             fn local_{index}() -> {result}:\n{SETUP}    return {expression}\n\n"
        ));
    }
    source.push_str("fn main() -> Unit:\n");
    source.push_str(SETUP);
    for index in 0..cases.len() {
        source.push_str(&format!(
            "    print(param_{index}({ARGUMENTS}))\n    print(local_{index}())\n"
        ));
    }
    source
}

#[cfg(feature = "jit")]
fn compiled_names(source: &str) -> Vec<String> {
    use guion_runtime::{HostPolicy, Runtime};
    let artifact = guion_compiler::compile("arrays.gu", source).expect("program compiles");
    let mut runtime = Runtime::new()
        .load(
            artifact,
            HostPolicy {
                instruction_limit: 50_000_000,
                ..HostPolicy::default()
            },
        )
        .expect("loads");
    runtime.invoke("main", vec![]).expect("runs");
    runtime.native_function_names()
}

/// Every array function has a case that names it.
#[test]
fn every_array_function_has_a_case() {
    let cases = cases();
    for function in ArrayFunction::ALL.iter().copied() {
        let named = ElementType::ALL
            .into_iter()
            .filter(|element| function.element_class().accepts(*element))
            .any(|element| {
                cases
                    .iter()
                    .any(|(_, expression)| expression.contains(&function.guest_name_for(element)))
            });
        assert!(named, "{function:?} has no case");
    }
}

#[cfg(feature = "jit")]
#[test]
fn every_array_kernel_has_machine_code_and_matches_the_interpreter() {
    let cases = cases();
    let source = program(&cases);
    // The tiers agree on the output, and on the smallest limits the program runs under.
    let output = same_tiers("all kernels", &source, true).expect("the program runs");
    assert_eq!(output.lines().count(), cases.len() * 2, "{output}");
    let compiled = compiled_names(&source);
    for (index, (_, expression)) in cases.iter().enumerate() {
        for prefix in ["param", "local"] {
            let name = format!("{prefix}_{index}");
            assert!(
                compiled.contains(&name),
                "{name} ({expression}) has no machine code; compiled: {compiled:?}"
            );
        }
    }
}

/// One program per case, so a failing kernel names itself and the limit sweep is small.
#[cfg(feature = "jit")]
#[test]
fn each_kernel_matches_the_interpreter_at_every_limit() {
    for (index, case) in cases().iter().enumerate() {
        let source = program(std::slice::from_ref(case));
        let label = format!("{index} {}", case.1);
        same_tiers(&label, &source, true).unwrap_or_else(|error| panic!("{label}: {error}"));
    }
}

/// Programs that end in an error: both tiers raise the same code and message, with the same
/// trace, and stop at the same limits on the way.
#[cfg(feature = "jit")]
#[test]
fn array_kernel_errors_match_the_interpreter() {
    let wrap = |body: &str| {
        format!(
            "fn f({PARAMS}, k: Int) -> Int:\n{body}\nfn main() -> Unit:\n{SETUP}    print(f({ARGUMENTS}, 1))\n    print(f({ARGUMENTS}, 9))\n"
        )
    };
    let cases = [
        ("slice past the end", "    return array_size(array_slice(a, 1, k + 3))\n", "R_ARRAY_INDEX"),
        ("slice start above end", "    return array_size(array_slice(a, k + 2, 1))\n", "R_ARRAY_INDEX"),
        ("slice negative", "    return array_size(array_slice(a, 0 - k, 2))\n", ""),
        ("length mismatch add", "    return array_size(array_add(a, array_slice(b, 0, 5 - k - k)))\n", "R_ARRAY_SHAPE"),
        ("length mismatch mul", "    return array_size(array_mul(a, array_slice(b, 0, 4 - k)))\n", "R_ARRAY_SHAPE"),
        ("reshape that does not fit", "    return array_size(array_reshape(a, [k + 1, 2]))\n", "R_ARRAY_SHAPE"),
        ("get out of range", "    return float_to_int(array_get(array_neg(a), k + 2))\n", "R_ARRAY_INDEX"),
        ("take out of range", "    return array_size(array_take(a, array_add(i, array_i64_full([4], k))))\n", "R_ARRAY_INDEX"),
        ("set out of range", "    return array_size(array_set(a, k + 3, 1.0))\n", "R_ARRAY_INDEX"),
        ("concat shape", "    return array_size(array_concat([a, array_reshape(b, [2, 2])]))\n", ""),
        ("division by zero", "    return array_size(array_div(a, array_sub_scalar(b, float_of(k + 1) - 0.5 - 1.5)))\n", ""),
        ("log of a negative", "    return array_size(array_log(array_sub_scalar(a, float_of(k))))\n", ""),
        ("matmul mismatch", "    return array_size(array_matmul(array_reshape(a, [2, 2]), array_reshape(a, [4, 1])))\n", "R_ARRAY_SHAPE"),
        ("clip bounds", "    return array_size(array_clip(a, float_of(k), 0.0))\n", ""),
        ("full too big", "    return array_size(array_f64_full([k * 1000000000, 1000000000], 0.0))\n", ""),
        ("set a local out of range", "    var w = array_f64_zeros([3])\n    var j = 0\n    while j < k + 3:\n        set w = array_set(w, j, 1.5)\n        set j = j + 1\n    return array_size(w)\n", "R_ARRAY_INDEX"),
        ("axis out of range", "    return array_size(array_sum_axis(array_reshape(a, [2, 2]), k + 1))\n", ""),
    ];
    for (label, body, code) in cases {
        let source = wrap(body).replace("float_of(", "int_to_float(");
        match same_tiers(label, &source, true) {
            Err(error) => assert!(error.contains(code), "{label}: {error}"),
            Ok(output) => assert!(code.is_empty(), "{label} should fail with {code}: {output}"),
        }
    }
}

/// An array that is a list item, a record field, the payload of an `Option` or a `Result`, or
/// the result of a function, built in machine code.
#[cfg(feature = "jit")]
#[test]
fn arrays_held_by_lists_records_options_and_results_match_the_interpreter() {
    let source = "record Box:
    a: Array[f64]
    n: Int

record Pair:
    left: Array[f64]
    right: Array[i64]
    label: Text

fn pushes(a: Array[f64]) -> List[Array[f64]]:
    var xs: List[Array[f64]] = []
    set xs = list_push(xs, a)
    set xs = list_push(xs, array_add_scalar(a, 1.0))
    set xs = list_push(xs, array_neg(a))
    return xs

fn sums_a_list(a: Array[f64]) -> Float64:
    let xs = pushes(a)
    var total = 0.0
    for x in xs:
        set total = total + array_sum(x)
    return total + array_get(xs[1], 2)

fn boxes(a: Array[f64]) -> Box:
    return Box(array_mul_scalar(a, 3.0), 3)

fn boxes_a_parameter(a: Array[f64]) -> Box:
    return Box(a, 4)

fn reads_a_box(a: Array[f64]) -> Float64:
    let b = Box(array_sort(a), 3)
    return array_sum(b.a) + array_get(b.a, 0)

fn makes_pair(a: Array[f64]) -> Pair:
    return Pair(array_cumsum(a), array_argsort(a), \"p\")

fn reads_pair(a: Array[f64]) -> Int:
    let p = makes_pair(a)
    return array_get(p.right, 0) + array_size(p.left)

fn maybe(a: Array[f64], keep: Bool) -> Option[Array[f64]]:
    if keep:
        return Some(array_abs(a))
    return None

fn tried(a: Array[f64], ok: Bool) -> Result[Array[f64], Text]:
    if ok:
        return Ok(array_sqrt(array_abs(a)))
    return Err(\"no\")

fn unwraps(a: Array[f64]) -> Float64:
    let first = maybe(a, true)
    let second = tried(a, true)
    return array_sum(unwrap(first)) + array_sum(unwrap(second))

fn returns_built(a: Array[f64]) -> Array[f64]:
    let t = array_mul_scalar(a, 2.0)
    return array_add(t, a)

fn returns_a_parameter(a: Array[f64]) -> Array[f64]:
    return a

fn main() -> Unit:
    let a = array_f64([1.5, -2.0, 3.0, 4.5])
    print(pushes(a))
    print(sums_a_list(a))
    print(boxes(a))
    print(boxes_a_parameter(a))
    print(reads_a_box(a))
    print(makes_pair(a))
    print(reads_pair(a))
    print(maybe(a, true))
    print(maybe(a, false))
    print(tried(a, true))
    print(tried(a, false))
    print(unwraps(a))
    print(returns_built(a))
    print(returns_a_parameter(a))
";
    let output = same_tiers("held arrays", source, true).expect("runs");
    assert_eq!(output.lines().count(), 14, "{output}");
    let compiled = compiled_names(source);
    for name in [
        "pushes",
        "sums_a_list",
        "boxes",
        "boxes_a_parameter",
        "reads_a_box",
        "makes_pair",
        "reads_pair",
        "maybe",
        "tried",
        "unwraps",
        "returns_built",
        "returns_a_parameter",
    ] {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "{name} has no machine code; compiled: {compiled:?}"
        );
    }
}

/// Kernels that update an array in place when nothing else holds it charge nothing when they
/// do and a whole copy when they do not; machine code finds the same holder count as the
/// interpreter in every shape the analysis accepts, and leaves the functions it cannot prove.
#[cfg(feature = "jit")]
#[test]
fn in_place_kernels_charge_as_the_interpreter_does() {
    let source = "fn chain(n: Int) -> Float64:
    let a = array_f64_linspace(0.0, 1.0, n)
    return array_sum(array_add_scalar(array_mul_scalar(array_neg(a), 2.0), 1.0))

fn rebinds(n: Int) -> Float64:
    var a = array_f64_linspace(0.0, 1.0, n)
    var i = 0
    while i < 5:
        set a = array_add_scalar(a, 1.5)
        set a = array_mul(a, a)
        set a = array_clip(a, 0.0, 100.0)
        set i = i + 1
    return array_sum(a)

fn shares(n: Int) -> Float64:
    var a = array_f64_linspace(0.0, 1.0, n)
    let b = array_neg(a)
    set a = array_add(a, b)
    set a = array_sub(a, a)
    return array_sum(a) + array_sum(b)

fn two_names(n: Int) -> Float64:
    var a = array_f64_linspace(0.0, 1.0, n)
    var i = 0
    var total = 0.0
    while i < 3:
        let c = array_add_scalar(a, 1.0)
        set a = array_mul_scalar(a, 2.0)
        set total = total + array_sum(c) + array_sum(a)
        set i = i + 1
    return total

fn from_a_call(n: Int) -> Float64:
    return array_sum(array_mul_scalar(build(n), 0.5))

fn build(n: Int) -> Array[f64]:
    let a = array_f64_linspace(0.0, 1.0, n)
    return array_add_scalar(a, 2.0)

fn built_twice(n: Int) -> Float64:
    var a = build(n)
    set a = array_neg(a)
    return array_sum(a)

fn in_place_on_a_parameter(a: Array[f64]) -> Float64:
    var b = a
    set b = array_neg(b)
    return array_sum(b) + array_sum(a)

fn set_in_a_loop(n: Int) -> Float64:
    var a = array_f64_zeros([n])
    var i = 0
    while i < n:
        set a = array_set(a, i, int_to_float(i))
        set i = i + 1
    return array_sum(array_set(a, 0, 5.0))

fn main() -> Unit:
    print(chain(8))
    print(rebinds(8))
    print(shares(8))
    print(two_names(8))
    print(from_a_call(8))
    print(built_twice(8))
    print(in_place_on_a_parameter(array_f64([1.0, 2.0])))
    print(set_in_a_loop(8))
";
    same_tiers("in place", source, true).expect("runs");
    let compiled = compiled_names(source);
    for name in [
        "chain",
        "rebinds",
        "shares",
        "two_names",
        "from_a_call",
        "build",
        "built_twice",
        "set_in_a_loop",
    ] {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "{name} has no machine code; compiled: {compiled:?}"
        );
    }
}

/// Allocation limits across a loop of small array operations: the tiers stop on the same
/// iteration.
#[cfg(feature = "jit")]
#[test]
fn array_loops_stop_on_the_same_allocation_limit() {
    let source = "fn work(n: Int) -> Float64:
    let a = array_f64_linspace(0.0, 1.0, 16)
    var i = 0
    var total = 0.0
    while i < n:
        set total = total + array_sum(array_add_scalar(a, 1.5))
        set i = i + 1
    return total

fn main() -> Unit:
    print(work(200))
";
    let output = same_tiers("small array loop", source, true).expect("runs");
    assert!(!output.is_empty());
    for limit in (0..60_000_u64).step_by(997) {
        let machine = sort_support::run_tier(true, source, with_allocation(limit)).0;
        let interpreter = sort_support::run_tier(false, source, with_allocation(limit)).0;
        assert_eq!(machine, interpreter, "allocation limit {limit}");
    }
}

/// A kernel that could overwrite its operand, handed an array read out of a record, a list or an
/// `Option` that a local holds, finds it held more than once and copies it, as the interpreter
/// does; the original is unchanged afterwards.
#[cfg(feature = "jit")]
#[test]
fn kernels_on_arrays_read_out_of_containers_copy_them() {
    let source = "record Box:
    a: Array[f64]
    n: Int

fn on_a_field(a: Array[f64]) -> Float64:
    let b = Box(array_mul_scalar(a, 2.0), 1)
    return array_sum(array_neg(b.a)) + array_sum(b.a)

fn on_a_list_item(a: Array[f64]) -> Float64:
    let xs = [array_add_scalar(a, 1.0), a]
    return array_sum(array_neg(xs[0])) + array_sum(xs[0]) + array_sum(array_abs(xs[1]))

fn on_an_unwrapped(a: Array[f64]) -> Float64:
    let o = Some(array_add_scalar(a, 3.0))
    return array_sum(array_neg(unwrap(o))) + array_sum(unwrap(o))

fn main() -> Unit:
    let a = array_f64([1.5, -2.0, 3.0, 4.5])
    print(on_a_field(a))
    print(on_a_list_item(a))
    print(on_an_unwrapped(a))
";
    same_tiers("read out of containers", source, true).expect("runs");
    let compiled = compiled_names(source);
    for name in ["on_a_field", "on_a_list_item", "on_an_unwrapped"] {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "{name} has no machine code; compiled: {compiled:?}"
        );
    }
}

/// A loop that keeps pushing arrays onto a list reaches loop safepoints, which carry the list of
/// arrays over; the tiers agree on the result and on where the allocation limit stops them.
#[cfg(feature = "jit")]
#[test]
fn loops_that_push_arrays_onto_a_list_match_the_interpreter() {
    let source = "fn collect(a: Array[f64], n: Int) -> List[Array[f64]]:
    var xs: List[Array[f64]] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, array_add_scalar(a, int_to_float(i)))
        set i = i + 1
    return xs

fn total(a: Array[f64], n: Int) -> Float64:
    let xs = collect(a, n)
    var sum = 0.0
    for x in xs:
        set sum = sum + array_sum(x)
    return sum + int_to_float(len(xs))

fn main() -> Unit:
    let a = array_f64([1.5, -2.0, 3.0, 4.5])
    print(total(a, 20))
    print(total(a, 3000))
";
    same_tiers("pushes in a loop", source, true).expect("runs");
    let compiled = compiled_names(source);
    for name in ["collect", "total"] {
        assert!(
            compiled.iter().any(|compiled| compiled == name),
            "{name} has no machine code; compiled: {compiled:?}"
        );
    }
}

/// A kernel whose result does not fit a machine-code value (a sum past 64 bits) leaves machine
/// code for the interpreter to run again, so the temporary it read must still be there.
#[cfg(feature = "jit")]
#[test]
fn a_result_that_leaves_machine_code_replays_with_its_temporary_intact() {
    let source = "fn big() -> Int:
    return array_sum(array_i64([9223372036854775807, 1]))

fn main() -> Unit:
    print(big())
    print(array_prod(array_i64([4294967296, 4294967296])))
";
    same_tiers("big results", source, true).expect("runs");
}
