//! A bridged array or list kernel that fails after it charged (an index outside the array, a
//! shape that does not fit) leaves machine code and the interpreter runs the same instruction and
//! raises the error, so what the kernel charged must go back first. Each program ends in an error
//! (or holds one on a later call); `same_tiers` sweeps the allocation and instruction limits of
//! such a program and compares the tiers at every one.

mod sort_support;

use sort_support::same_tiers;

#[test]
fn array_kernels_that_fail_after_charging_match_the_interpreter() {
    let cases = [
        ("take", "fn f(k: Int) -> Int:\n    let xs = array_i64_range(0, 5, 1)\n    let idx = array_i64_range(k, 2, 1)\n    return array_size(array_take(xs, idx))\n\nfn main() -> Unit:\n    print(f(0))\n    print(f(-2))\n", "R_ARRAY_INDEX"),
        ("filter", "fn f(k: Int) -> Int:\n    let xs = array_i64_range(0, 5, 1)\n    let m = array_bool_full([k], true)\n    return array_size(array_filter(xs, m))\n\nfn main() -> Unit:\n    print(f(5))\n    print(f(3))\n", ""),
        ("full", "fn f(k: Int) -> Int:\n    let a = array_bool_full([3, k], true)\n    return array_size(a)\n\nfn main() -> Unit:\n    print(f(2))\n    print(f(-1))\n", ""),
        ("take in a loop", "fn f(k: Int) -> Int:\n    var t = 0\n    var i = 0\n    while i < 3:\n        let xs = array_i64_range(0, 5, 1)\n        let idx = array_i64_range(k, 2, 1)\n        set t = t + array_size(array_take(xs, idx))\n        set i = i + 1\n    return t\n\nfn main() -> Unit:\n    print(f(0))\n    print(f(-2))\n", "R_ARRAY_INDEX"),
    ];
    for (label, source, code) in cases {
        let error = same_tiers(label, source, false).expect_err(label);
        assert!(error.contains(code), "{label}: {error}");
    }
}

#[test]
fn list_kernels_that_fail_after_charging_match_the_interpreter() {
    let cases = [
        ("list take", "fn f(k: Int) -> Int:\n    let xs = [1, 2, 3, 4, 5]\n    let idx = [0, k]\n    return len(list_take(xs, idx))\n\nfn main() -> Unit:\n    print(f(1))\n    print(f(9))\n"),
        ("list slice", "fn f(k: Int) -> Int:\n    let xs = [1, 2, 3, 4, 5]\n    return len(list_slice(xs, 1, k))\n\nfn main() -> Unit:\n    print(f(3))\n    print(f(9))\n"),
    ];
    for (label, source) in cases {
        same_tiers(label, source, false).expect_err(label);
    }
}
