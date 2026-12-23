//! A large Brotli window must not make the encoder take memory for the window when the input is
//! small: what it allocates follows the data. This has a test binary of its own, as it watches
//! every allocation of the process.

use guion_vm_core::brotli;
use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};

static LARGEST: AtomicUsize = AtomicUsize::new(0);

struct Watch;

// SAFETY: every call is passed to the system allocator as it is.
unsafe impl GlobalAlloc for Watch {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        LARGEST.fetch_max(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc_zeroed(layout) }
    }
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        LARGEST.fetch_max(size, Ordering::Relaxed);
        unsafe { System.realloc(block, layout, size) }
    }
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        unsafe { System.dealloc(block, layout) }
    }
}

#[global_allocator]
static ALLOCATOR: Watch = Watch;

#[test]
fn a_large_window_takes_memory_for_the_data_not_for_the_window() {
    // Longer than one input block, so that the encoder takes more than one.
    let data: Vec<u8> = (0..600_000u32)
        .flat_map(|i| format!("{},", i % 977).into_bytes())
        .take(600_000)
        .collect();
    for quality in [1u32, 2, 4, 5, 9, 10, 11] {
        for window in [22u32, 24, 30] {
            LARGEST.store(0, Ordering::Relaxed);
            let packed = brotli::compress(&data, quality, window);
            let mut streamed = Vec::new();
            brotli::compress_stream(&data[..], data.len() as u64, quality, window, &mut streamed)
                .unwrap();
            let largest = LARGEST.load(Ordering::Relaxed);
            // The zopfli qualities hold a few dozen bytes for each byte of input.
            assert!(
                largest < 64 << 20,
                "q{quality} w{window}: one allocation of {largest} bytes"
            );
            for packed in [packed, streamed] {
                assert!(brotli::decompress_window(&packed, u64::MAX, 30).unwrap() == data);
            }
        }
    }
}
