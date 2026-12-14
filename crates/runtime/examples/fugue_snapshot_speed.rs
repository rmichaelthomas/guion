// Speed of std:merge's Fugue snapshots (`fugue_encode`, `fugue_decode`) through an embedder that keeps
// one compiled program loaded and calls into it, with machine code on (`Runtime::new`) and with the
// interpreter alone (`Runtime::vm_only`). Two sequences of 100,000 visible elements:
//
// - "single": built by 100,000 single-character inserts at places drawn from a fixed linear
//   congruential sequence, so 100,000 runs and a bushy tree;
// - "runs": built from 10,000 runs of 10 characters, inserted the same way.
//
// Each is encoded and decoded 21 times; median and p99 (here the slowest but one) per call. Run with
// `cargo run --release --example fugue_snapshot_speed -p guion-runtime`.
use guion_compiler::compile_project_with_roots;
use guion_model::{BigInt, Value};
use guion_runtime::{HostPolicy, Instance, Runtime};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PROGRAM: &str = r#"import "std:merge"

fn empty() -> Fugue:
    return fugue_new()

# Runs `first` to `first + count - 1`, each `length` characters, at places from a fixed linear
# congruential sequence (seeded by the run number, so the places do not depend on how the build is
# split into calls).
fn grow(seq: Fugue, first: Int, count: Int, length: Int) -> Fugue:
    var next = seq
    var run = first
    while run < first + count:
        let state = (run * 1103515245 + 12345) % 2147483648
        let at = state % (fugue_length(next) + 1)
        set next = unwrap(fugue_insert_at(next, at, ElementId("w", run * length), length, text_slice("abcdefghij", 0, length))).seq
        set run = run + 1
    return next

fn encode(seq: Fugue) -> Bytes:
    return unwrap(fugue_encode(seq))

fn decode(data: Bytes) -> Fugue:
    return unwrap(fugue_decode(data))

fn length(seq: Fugue) -> Int:
    return fugue_length(seq)

fn same(seq: Fugue, data: Bytes) -> Bool:
    return unwrap(fugue_encode(seq)) == data

fn main() -> Int:
    return 0
"#;

struct Summary {
    median: Duration,
    p99: Duration,
    worst: Duration,
}

fn summarize(mut times: Vec<Duration>) -> Summary {
    times.sort();
    let at = |q: f64| times[((times.len() as f64 - 1.0) * q).round() as usize];
    Summary {
        median: at(0.5),
        p99: at(0.99),
        worst: *times.last().unwrap(),
    }
}

fn ms(duration: Duration) -> String {
    format!("{:.3}", duration.as_secs_f64() * 1e3)
}

fn int(value: i64) -> Value {
    Value::Int(BigInt::from_i64(value))
}

fn as_int(value: &Value) -> i64 {
    match value {
        Value::Int(number) => number.to_i64().unwrap(),
        other => panic!("expected Int, got {other}"),
    }
}

fn call(instance: &mut Instance, name: &str, args: Vec<Value>) -> Value {
    instance
        .invoke(name, args)
        .unwrap_or_else(|error| panic!("{name}: {}: {}", error.code, error.message))
}

fn timed(instance: &mut Instance, name: &str, args: Vec<Value>) -> (Value, Duration) {
    let started = Instant::now();
    let value = call(instance, name, args);
    (value, started.elapsed())
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("guion-snapshot-speed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), PROGRAM).unwrap();
    let artifact = compile_project_with_roots(
        &dir.join("main.gu"),
        &dir,
        Some(&root.join("language/stdlib")),
        &HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{error:?}"));
    let _ = std::fs::remove_dir_all(&dir);

    println!("| row | mode | median ms | p99 ms | worst ms |");
    println!("|---|---|---|---|---|");
    for (mode, runtime) in [
        ("machine code on", Runtime::new()),
        ("interpreter only", Runtime::vm_only()),
    ] {
        let policy = HostPolicy {
            instruction_limit: 50_000_000_000,
            allocation_limit_bytes: 64 << 30,
            ..HostPolicy::default()
        };
        let mut instance = runtime
            .load(artifact.clone(), policy)
            .unwrap_or_else(|error| panic!("{}: {}", error.code, error.message));
        for (name, runs, length) in [
            ("100,000 single-character inserts", 100_000, 1),
            ("10,000 runs of 10", 10_000, 10),
        ] {
            let started = Instant::now();
            let mut seq = call(&mut instance, "empty", vec![]);
            let mut first = 0;
            while first < runs {
                seq = call(
                    &mut instance,
                    "grow",
                    vec![seq, int(first), int(1000), int(length)],
                );
                first += 1000;
            }
            let built = started.elapsed();
            assert_eq!(
                as_int(&call(&mut instance, "length", vec![seq.clone()])),
                100_000
            );
            println!("| build: {name} | {mode} | {} total | | |", ms(built));
            let mut encode_times = Vec::new();
            let mut decode_times = Vec::new();
            let mut size = 0;
            for _ in 0..21 {
                let (data, took) = timed(&mut instance, "encode", vec![seq.clone()]);
                encode_times.push(took);
                if let Value::Bytes(bytes) = &data {
                    size = bytes.len();
                }
                let (back, took) = timed(&mut instance, "decode", vec![data.clone()]);
                decode_times.push(took);
                assert!(matches!(
                    call(&mut instance, "same", vec![back, data]),
                    Value::Bool(true)
                ));
            }
            let encode = summarize(encode_times);
            let decode = summarize(decode_times);
            println!(
                "| fugue_encode, {name} ({size} bytes) | {mode} | {} | {} | {} |",
                ms(encode.median),
                ms(encode.p99),
                ms(encode.worst)
            );
            println!(
                "| fugue_decode, {name} | {mode} | {} | {} | {} |",
                ms(decode.median),
                ms(decode.p99),
                ms(decode.worst)
            );
        }
    }
}
