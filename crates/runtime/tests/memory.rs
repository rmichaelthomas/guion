//! Compiling, verifying and running a long function takes memory in proportion to its length.
//!
//! Its own test program, because it counts every byte the process holds. An allocation that
//! would pass the limit fails, which ends the test before it can take the machine's memory.

use guion_compiler::compile;
use guion_model::{BigInt, Value};
use guion_runtime::{HostPolicy, Runtime};
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

const LIMIT: usize = 512 << 20;
static HELD: AtomicUsize = AtomicUsize::new(0);

struct Capped;

fn take(bytes: usize) -> bool {
    let fits = HELD.fetch_add(bytes, Ordering::Relaxed) + bytes <= LIMIT;
    if !fits {
        HELD.fetch_sub(bytes, Ordering::Relaxed);
    }
    fits
}

// SAFETY: every request is passed on to the system allocator unchanged, or refused with null.
unsafe impl GlobalAlloc for Capped {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if !take(layout.size()) {
            return std::ptr::null_mut();
        }
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        HELD.fetch_sub(layout.size(), Ordering::Relaxed);
        unsafe { System.dealloc(pointer, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Capped = Capped;

fn joined(count: usize, item: impl Fn(usize) -> String, between: &str) -> String {
    (0..count).map(item).collect::<Vec<_>>().join(between)
}

#[test]
fn long_functions_stay_under_the_memory_limit() {
    const N: usize = 20_000;
    let ints = joined(N, |i| i.to_string(), ", ");
    let programs = [
        (
            "list",
            format!("fn main() -> Int:\n    let t = [{ints}]\n    return len(t)\n"),
            20_000_i64,
        ),
        (
            "map",
            format!(
                "fn main() -> Int:\n    let t = {{{}}}\n    return len(t)\n",
                joined(N, |i| format!("\"k{i}\": {i}"), ", ")
            ),
            20_000_i64,
        ),
        (
            "record",
            format!(
                "record R:\n{}\n\nfn main() -> Int:\n    let r = R({ints})\n    return r.f0 + 1\n",
                joined(N, |i| format!("    f{i}: Int"), "\n")
            ),
            1_i64,
        ),
        (
            "call",
            format!(
                "fn f({}) -> Int:\n    return p1\n\nfn main() -> Int:\n    return f({ints})\n",
                joined(N, |i| format!("p{i}: Int"), ", ")
            ),
            1_i64,
        ),
        (
            "branches",
            format!(
                "fn main() -> Int:\n{}\n    return a1\n",
                joined(
                    N,
                    |i| {
                        format!(
                        "    var a{i} = {i}\n    if a{i} > 2:\n        let b = a{i}\n        set a{i} = b"
                    )
                    },
                    "\n"
                )
            ),
            1_i64,
        ),
        (
            "joins",
            format!(
                "fn main() -> Int:\n    let t = [{}]\n    return len(t)\n",
                joined(N, |_| "true and false".into(), ", ")
            ),
            20_000_i64,
        ),
    ];
    for (name, source, expected) in programs {
        eprintln!("{name}");
        let artifact = compile(name, &source).unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let mut loaded = Runtime::new()
            .with_whole_program_entry()
            .load(artifact, HostPolicy::default())
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
        let answer = loaded
            .invoke("main", vec![])
            .unwrap_or_else(|error| panic!("{name}: {error:?}"));
        assert_eq!(answer, Value::Int(BigInt::from_i64(expected)), "{name}");
    }
}
