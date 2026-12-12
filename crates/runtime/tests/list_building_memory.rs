//! Loops that make a new list each round keep memory bounded in machine code, as they do in the
//! interpreter. This file registers a live-memory probe (a counting allocator), so the allocation
//! limit bounds the memory in use rather than the total ever allocated, and it is its own test
//! binary so the probe does not change what other tests measure.

// Machine code only: these tests check what the `jit` feature compiles.
#![cfg(feature = "jit")]

use guion_compiler::compile;
use guion_runtime::{HostPolicy, Runtime};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            LIVE.fetch_add(layout.size(), Ordering::Relaxed);
        }
        pointer
    }
    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        unsafe { System.dealloc(pointer, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }
    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        let moved = unsafe { System.realloc(pointer, layout, new_size) };
        if !moved.is_null() {
            LIVE.fetch_add(new_size, Ordering::Relaxed);
            LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        moved
    }
}

#[global_allocator]
static COUNTING: Counting = Counting;

fn live_bytes() -> usize {
    LIVE.load(Ordering::Relaxed)
}

const LIMIT: usize = 48 * 1024 * 1024;

/// Runs `source` with machine code on and off under a memory limit well below what a thousand
/// retained rounds would take, and requires the same output from both and `main` in machine code.
fn bounded(source: &str) -> String {
    guion_vm_core::set_live_memory_probe(live_bytes);
    let artifact = compile("rounds.gu", source)
        .unwrap_or_else(|error| panic!("{} {}", error.code, error.message));
    let policy = HostPolicy {
        allocation_limit_bytes: LIMIT,
        instruction_limit: 5_000_000_000,
        ..HostPolicy::default()
    };
    let mut vm = Runtime::vm_only()
        .load(artifact.clone(), policy.clone())
        .expect("loads");
    vm.invoke("main", vec![]).expect("the interpreter fits");
    let expected = vm.take_output();
    let mut native = Runtime::new().load(artifact, policy).expect("loads");
    native
        .invoke("main", vec![])
        .unwrap_or_else(|error| panic!("{}: {}", error.code, error.message));
    assert_eq!(native.take_output(), expected);
    assert!(
        native
            .native_function_names()
            .iter()
            .any(|name| name == "main"),
        "main should have machine code: {}",
        native.native_compile_profile()
    );
    expected
}

#[test]
fn a_thousand_rounds_of_map_list_filter_list_and_fresh_lists_stay_within_the_limit() {
    // Each round's lists are dead by the next, so a thousand of them (tens of KB each in the
    // machine-code tier alone) must be given back along the way, as the interpreter frees them.
    bounded(
        "fn main() -> Unit:\n    var xs: List[Int] = []\n    var i = 0\n    while i < 8000:\n        set xs = list_push(xs, i % 1000)\n        set i = i + 1\n    let k = 3\n    var total = 0\n    var round = 0\n    while round < 1000:\n        let ys = map_list(xs, fn(x: Int) -> Int: x * 2 + k + round)\n        let zs = filter_list(ys, fn(y: Int) -> Bool: y % 7 < 3)\n        set total = total + len(ys) + len(zs) + zs[0]\n        set round = round + 1\n    print(total)\n",
    );
}

#[test]
fn lists_built_inside_the_loop_and_closures_made_each_round_are_given_back() {
    bounded(
        "fn main() -> Unit:\n    var total = 0\n    var round = 0\n    while round < 1000:\n        var ys: List[Int] = []\n        var j = 0\n        while j < 16000:\n            set ys = list_push(ys, j + round)\n            set j = j + 1\n        let part = list_slice(ys, 100, 200)\n        let f = fn(x: Int) -> Int: x + round\n        set total = total + len(ys) + list_sum(part) + f(1)\n        set round = round + 1\n    print(total)\n",
    );
}

#[test]
fn a_for_loop_over_a_list_used_afterwards_with_a_list_making_body_stays_bounded() {
    // The hidden local of the `for` and `xs` are two live roots with one handle.
    let out = bounded(
        "fn main() -> Unit:\n    var xs: List[Int] = []\n    var i = 0\n    while i < 40000:\n        set xs = list_push(xs, i)\n        set i = i + 1\n    var total = 0\n    for x in xs:\n        let t = [x, x + 1, x + 2]\n        set total = total + len(t)\n    print(total + len(xs) + xs[0])\n",
    );
    assert_eq!(
        out,
        "160000\n".replace("160000", &(120_000 + 40_000).to_string())
    );
}
