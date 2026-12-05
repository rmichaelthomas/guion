//! Times JSON parsing and serializing on the nativejson-benchmark files and a generated JSON Lines
//! file (build 5, lane E). Prints one `name best_milliseconds` line per measurement, best of five.
//!
//!     cargo run --release -p guion-vm-core --example json_speed

use guion_json as j;
use guion_vm_core::json_decode::parse_unique_shared_json;
use std::path::{Path, PathBuf};
use std::time::Instant;

fn json_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evaluation/development/json")
}

fn best_of_five<T>(mut work: impl FnMut() -> T) -> f64 {
    let mut best = f64::MAX;
    for _ in 0..5 {
        let started = Instant::now();
        std::hint::black_box(work());
        best = best.min(started.elapsed().as_secs_f64() * 1000.0);
    }
    best
}

/// A deterministic 100 MB JSON Lines file, generated once and never committed.
fn jsonl_path() -> PathBuf {
    let dir = json_dir().join("generated");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("records-100mb.jsonl");
    if path.exists() {
        return path;
    }
    let mut state = 0x6a73_6f6e_0005_u64;
    let mut next = move || {
        state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    };
    let mut out = String::with_capacity(101 * 1024 * 1024);
    let mut id = 0u64;
    while out.len() < 100 * 1024 * 1024 {
        let a = next();
        let b = next();
        out.push_str(&format!(
            "{{\"id\":{id},\"name\":\"user-{:08x}\",\"email\":\"u{}@example.com\",\"active\":{},\"score\":{:.3},\"balance\":{},\"tags\":[\"alpha\",\"beta\\n\",\"g\\u00e9\"],\"address\":{{\"city\":\"Zürich\",\"zip\":\"{:05}\",\"geo\":[{:.6},{:.6}]}},\"note\":null}}\n",
            a as u32,
            b % 100_000,
            a % 2 == 0,
            (a % 100_000) as f64 / 1000.0,
            (b % 10_000_000) as i64 - 5_000_000,
            b % 100_000,
            (a % 180_000) as f64 / 1000.0 - 90.0,
            (b % 360_000) as f64 / 1000.0 - 180.0,
        ));
        id += 1;
    }
    std::fs::write(&path, out).unwrap();
    path
}

fn main() {
    let data = json_dir().join("corpus/nativejson-benchmark/data");
    for name in ["twitter", "citm_catalog", "canada"] {
        let path = data.join(format!("{name}.json"));
        let Ok(bytes) = std::fs::read(&path) else {
            eprintln!(
                "missing {}; run evaluation/development/json/fetch-corpus.sh",
                path.display()
            );
            continue;
        };
        let text = String::from_utf8(bytes.clone()).unwrap();
        let value: j::Value = j::from_slice(&bytes).unwrap();
        println!(
            "{name}.parse {:.3}",
            best_of_five(|| j::from_slice::<j::Value>(&bytes).unwrap())
        );
        println!(
            "{name}.parse_shared {:.3}",
            best_of_five(|| parse_unique_shared_json(&text).unwrap())
        );
        println!(
            "{name}.compact {:.3}",
            best_of_five(|| j::to_string(&value).unwrap())
        );
        println!(
            "{name}.pretty {:.3}",
            best_of_five(|| j::to_string_pretty(&value).unwrap())
        );
        let options = || j::Format {
            indent: Some("  ".to_string()),
            ensure_ascii: true,
            item_separator: Some(",".to_string()),
            key_separator: Some(": ".to_string()),
        };
        println!(
            "{name}.pretty_ascii {:.3}",
            best_of_five(|| j::to_string_with(&value, options()).unwrap())
        );
        println!(
            "{name}.reformat_in_order {:.3}",
            best_of_five(|| j::to_string_in_source_order(&text, options()).unwrap())
        );
    }
    let jsonl = std::fs::read(jsonl_path()).unwrap();
    println!(
        "jsonl100mb.parse {:.3}",
        best_of_five(|| {
            let mut count = 0usize;
            for line in jsonl.split(|byte| *byte == b'\n') {
                if !line.is_empty() {
                    std::hint::black_box(j::from_slice::<j::Value>(line).unwrap());
                    count += 1;
                }
            }
            count
        })
    );
    let text = String::from_utf8(jsonl).unwrap();
    println!(
        "jsonl100mb.parse_shared {:.3}",
        best_of_five(|| {
            let mut count = 0usize;
            for line in text.lines() {
                std::hint::black_box(parse_unique_shared_json(line).unwrap());
                count += 1;
            }
            count
        })
    );
    println!(
        "jsonl100mb.roundtrip {:.3}",
        best_of_five(|| {
            let mut total = 0usize;
            for line in text.lines() {
                let value = j::from_str::<j::Value>(line).unwrap();
                total += j::to_string(&value).unwrap().len();
            }
            total
        })
    );
}
