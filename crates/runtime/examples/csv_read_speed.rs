// Time of `read_csv_columns` alone (no Guion program, no frames package) on a CSV file, per read,
// over several reads in one process: `cargo run --release -p guion-runtime --example csv_read_speed
// -- path/to/rows.csv [reads]`. Prints the median and the spread in milliseconds.
use guion_runtime::stdlib_data::csv_columns::{read_csv_columns, Meter};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = PathBuf::from(args.next().expect("a CSV path"));
    let reads: usize = args
        .next()
        .map_or(21, |count| count.parse().expect("a count"));
    let mut times = Vec::new();
    for _ in 0..reads {
        let mut charge = |_: usize| true;
        let mut release = |_: usize| {};
        let cancelled = || false;
        let mut meter = Meter {
            charge: &mut charge,
            release: &mut release,
            cancelled: &cancelled,
        };
        let started = Instant::now();
        let columns = read_csv_columns(&path, &BTreeMap::new(), 1 << 20, &mut meter).unwrap();
        times.push(started.elapsed().as_secs_f64() * 1e3);
        assert!(!columns.is_empty());
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    println!(
        "READ_MS median {:.2} min {:.2} max {:.2} ({} reads)",
        times[times.len() / 2],
        times[0],
        times[times.len() - 1],
        times.len()
    );
}
