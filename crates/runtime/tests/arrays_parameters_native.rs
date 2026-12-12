//! Functions that take an `Array[...]` parameter have machine code: the array is read through its
//! view, and the results, errors, charges and limits are the interpreter's.

// Some helpers serve only the tests that need the `jit` feature.
#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::same_tiers as same;

#[cfg(feature = "jit")]
#[test]
fn an_array_parameter_is_read_in_machine_code_from_both_kinds_of_caller() {
    let source = "fn weigh(a: Array[f64], n: Int) -> Float64:\n    var s = 0.0\n    var i = 0\n    while i < n:\n        set s = s + array_get(a, i) * 2.0 - 1.0\n        set i = i + 1\n    return s\n\nfn tally(a: Array[i64]) -> Int:\n    var t = 0\n    var i = 0\n    while i < array_size(a):\n        set t = (t * 31 + array_get(a, i)) % 1000003\n        set i = i + 1\n    return t + array_sum(a) + array_argmax(a)\n\nfn spread(a: Array[f64]) -> Float64:\n    return array_mean(a) + array_var(a) + array_max(a) - array_min(a)\n\nfn through(a: Array[f64], k: Int) -> Float64:\n    if k == 0:\n        return weigh(a, array_size(a))\n    return through(a, k - 1) + spread(a)\n\nfn native_caller(n: Int) -> Float64:\n    let a = array_f64_linspace(0.5, 9.5, n)\n    let b = array_i64_range(3, 3 + n, 2)\n    return through(a, 3) + int_to_float(tally(b))\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    let a = array_f64_linspace(1.0, 4.0, 7)\n    let b = array_i64_range(0, 40, 3)\n    var i = 0\n    while i < 3:\n        print(weigh(a, 7))\n        print(tally(b))\n        print(through(a, i))\n        list_push(sink, i)\n        set i = i + 1\n    print(native_caller(12))\n    print(a)\n    print(b)\n";
    let output = same("array-param", source, true).unwrap();
    assert!(output.contains('['), "{output}");
}

#[test]
fn an_array_parameter_fault_matches_the_interpreter() {
    let source = "fn at(a: Array[f64], i: Int) -> Float64:\n    return array_get(a, i)\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    let a = array_f64_linspace(0.0, 1.0, 5)\n    print(at(a, 4))\n    list_push(sink, 1)\n    print(at(a, 5))\n";
    let error = same("array-index", source, false).unwrap_err();
    assert!(error.contains("R_ARRAY_INDEX"), "{error}");
    let source = "fn smallest(a: Array[f64]) -> Float64:\n    return array_min(a)\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    print(smallest(array_f64_linspace(0.0, 1.0, 5)))\n    list_push(sink, 1)\n    print(smallest(array_f64_zeros([0])))\n";
    let error = same("array-empty", source, false).unwrap_err();
    assert!(error.contains("R_ARRAY_EMPTY"), "{error}");
}

#[cfg(feature = "jit")]
#[test]
fn an_array_passed_to_machine_code_is_still_the_callers_afterwards() {
    // The caller keeps and changes its array around calls that read it.
    let source = "fn first(a: Array[i64]) -> Int:\n    return array_get(a, 0) + array_size(a)\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    var a = array_i64_range(0, 6, 1)\n    var i = 0\n    while i < 4:\n        print(first(a))\n        set a = array_set(a, 0, i * 10)\n        print(a)\n        list_push(sink, i)\n        set i = i + 1\n";
    same("array-kept", source, true).unwrap();
}

const COLUMN: &str = "record Col:\n    name: Text\n    kind: Text\n    ints: Array[i64]\n    floats: Array[f64]\n    flags: Array[bool]\n    names: List[Text]\n\nfn col(n: Int) -> Col:\n    return Col(\"c\", \"f64\", array_i64_range(0, n, 1), array_f64_linspace(0.0, 1.0, n), array_bool_zeros([n]), [\"a\", \"b\"])\n\n";

#[cfg(feature = "jit")]
#[test]
fn array_fields_of_a_record_the_arena_holds_are_read_in_machine_code() {
    let source = format!(
        "{COLUMN}fn floats_of(c: Col) -> Array[f64]:\n    return c.floats\n\nfn size_of_col(c: Col) -> Int:\n    return array_size(c.ints) + array_size(floats_of(c))\n\nfn total(c: Col) -> Float64:\n    let f = c.floats\n    return array_sum(f) + array_mean(c.floats) + int_to_float(array_sum(c.ints))\n\nfn pick(c: Col, i: Int) -> Float64:\n    return array_get(c.floats, i) + int_to_float(array_get(c.ints, i))\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    let c = col(9)\n    var i = 0\n    while i < 4:\n        print(size_of_col(c))\n        print(total(c))\n        print(pick(c, i * 2))\n        list_push(sink, i)\n        set i = i + 1\n    print(pick(c, 9))\n"
    );
    let error = same("array-fields", &source, false).unwrap_err();
    assert!(error.contains("R_ARRAY_INDEX"), "{error}");
    let ok = source.replace("    print(pick(c, 9))\n", "    print(c)\n");
    same("array-fields-ok", &ok, true).unwrap();
}

#[cfg(feature = "jit")]
#[test]
fn arrays_returned_from_machine_code_are_the_same_values_and_charges() {
    let source = format!(
        "{COLUMN}fn same_array(a: Array[f64]) -> Array[f64]:\n    return a\n\nfn ints_of(c: Col) -> Array[i64]:\n    return c.ints\n\nfn flags_of(c: Col) -> Array[bool]:\n    return c.flags\n\nfn chained(c: Col) -> Float64:\n    let a = same_array(c.floats)\n    let b = same_array(same_array(a))\n    return array_sum(b) + int_to_float(array_sum(ints_of(c)) + array_size(flags_of(c)))\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    let c = col(11)\n    var i = 0\n    while i < 3:\n        print(ints_of(c))\n        print(same_array(c.floats))\n        print(flags_of(c))\n        print(chained(c))\n        list_push(sink, i)\n        set i = i + 1\n    print(array_equal(ints_of(c), c.ints))\n"
    );
    same("array-results", &source, true).unwrap();
}
