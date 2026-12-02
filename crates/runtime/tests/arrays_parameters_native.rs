//! Functions that take an `Array[...]` parameter have machine code: the array is read through its
//! view, and the results, errors, charges and limits are the interpreter's.

mod sort_support;

use sort_support::same_tiers as same;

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

#[test]
fn an_array_passed_to_machine_code_is_still_the_callers_afterwards() {
    // The caller keeps and changes its array around calls that read it.
    let source = "fn first(a: Array[i64]) -> Int:\n    return array_get(a, 0) + array_size(a)\n\nfn main() -> Unit:\n    let sink = [1, 2]\n    var a = array_i64_range(0, 6, 1)\n    var i = 0\n    while i < 4:\n        print(first(a))\n        set a = array_set(a, 0, i * 10)\n        print(a)\n        list_push(sink, i)\n        set i = i + 1\n";
    same("array-kept", source, true).unwrap();
}
