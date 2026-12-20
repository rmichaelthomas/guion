//! Compiled functions call each other with a 32-bit distance on x86-64, so the machine code of one
//! program must stay within 2 GiB whatever else the process maps while it compiles. Another
//! thread here maps 3 GiB of address space over and over, as the stacks of deep recursion and
//! large arrays do in a program that runs in parallel.

#![cfg(all(feature = "jit", unix, target_pointer_width = "64"))]

mod sort_support;

use std::fmt::Write;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::build_artifact;

const FUNCTIONS: usize = 300;
const SPACER: usize = 3 << 30;
const MOST_SPACERS: usize = 4000;
const MOST_FILLERS: usize = 20_000;

/// `f0` to `f299`, each calling the one before it and, from the middle on, the first.
fn chain() -> String {
    let mut source = String::from("fn f0(n: Int) -> Int:\n    return n + 1\n\n");
    for index in 1..FUNCTIONS {
        let before = index - 1;
        writeln!(
            source,
            "fn f{index}(n: Int) -> Int:\n    if n < 0:\n        return f0(n)\n    return f{before}(n) + 1\n"
        )
        .unwrap();
    }
    writeln!(
        source,
        "fn main() -> Unit:\n    print(f{}(0))\n    print(f{}(-5))",
        FUNCTIONS - 1,
        FUNCTIONS - 1
    )
    .unwrap();
    source
}

/// Address space nobody reads or writes; its address.
fn map(length: usize) -> Option<usize> {
    // SAFETY: a fresh mapping at an address the system chooses, never read or written.
    let at = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            length,
            libc::PROT_NONE,
            libc::MAP_PRIVATE | libc::MAP_ANON,
            -1,
            0,
        )
    };
    (at != libc::MAP_FAILED).then_some(at as usize)
}

#[test]
fn machine_code_stays_in_reach_while_the_process_maps_address_space() {
    let artifact = build_artifact(&chain());
    let done = AtomicBool::new(false);
    let mapped = AtomicUsize::new(0);
    let gaps_filled = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let mut mappings = Vec::new();
            let mut spacers = 0;
            while !done.load(Ordering::Relaxed) && spacers < MOST_SPACERS {
                let Some(spacer) = map(SPACER) else { break };
                mappings.push((spacer, SPACER));
                spacers += 1;
                // The gaps other mappings left above the spacer would hold a small program's
                // code side by side: fill them, the large ones first.
                for size in [64 << 20, 1 << 20, 64 << 10, 4 << 10] {
                    while !gaps_filled.load(Ordering::Relaxed) {
                        let Some(filler) = map(size) else { break };
                        mappings.push((filler, size));
                        if filler < spacer || mappings.len() > MOST_FILLERS {
                            break;
                        }
                    }
                }
                gaps_filled.store(true, Ordering::Relaxed);
                mapped.store(spacers, Ordering::Relaxed);
                std::thread::sleep(Duration::from_micros(100));
            }
            while !done.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_millis(1));
            }
            for (at, length) in mappings {
                // SAFETY: each is a mapping made above, of this length, and unused.
                unsafe { libc::munmap(at as *mut libc::c_void, length) };
            }
        });
        while mapped.load(Ordering::Relaxed) == 0 {
            std::thread::yield_now();
        }
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let policy = HostPolicy {
                call_depth_limit: 1000,
                ..HostPolicy::default()
            };
            let mut instance = Runtime::new().load(artifact, policy).expect("loads");
            instance.invoke("main", vec![]).expect("runs");
            (
                instance.native_function_names().len(),
                instance.take_output(),
            )
        }));
        done.store(true, Ordering::Relaxed);
        let (native, output) = outcome.expect("compiling the program does not panic");
        assert!(native >= FUNCTIONS, "{native} functions have machine code");
        assert_eq!(output, "300\n-4\n");
    });
    assert!(mapped.load(Ordering::Relaxed) > 1);
}
