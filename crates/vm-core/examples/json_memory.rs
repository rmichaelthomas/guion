//! Holds 40 parsed copies of one nativejson-benchmark file so `/usr/bin/time -l` shows what an
//! object costs in memory (build 5, insertion-order memory).
//!
//!     cargo run --release -p guion-vm-core --example json_memory -- citm_catalog

use guion_vm_core::json_decode::parse_unique_shared_json;
use std::path::Path;

fn main() {
    let name = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "citm_catalog".into());
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/development/json/corpus/nativejson-benchmark/data")
        .join(format!("{name}.json"));
    let text = std::fs::read_to_string(path).expect("corpus file");
    let held: Vec<_> = (0..40)
        .map(|_| parse_unique_shared_json(&text).unwrap())
        .collect();
    println!("{name} held {}", held.len());
    std::hint::black_box(&held);
}
