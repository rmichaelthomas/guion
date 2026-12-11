// Entering Guion once per keystroke: an embedder loads one compiled program, keeps it loaded, and
// calls a function in it 100,000 times, once per simulated keystroke, timing each call. Three
// shapes: (a) a function that returns its argument; (b) one that inserts a character into a
// 100,000-character Text and returns the new length; (c) (b) plus one host call back into the
// embedder. Each runs with machine code on (`Runtime::new`) and with the interpreter alone
// (`Runtime::vm_only`). Run with `cargo run --release --example enter_per_keystroke -p
// guion-runtime`; `GUION_KEYSTROKES` changes the number of calls.
use guion_compiler::compile;
use guion_model::{BigInt, Value};
use guion_runtime::{HostPolicy, Runtime};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const PROGRAM: &str = r#"extern host "editor:note_length" fn note_length(length: Int) -> Unit

fn echo(key: Int) -> Int:
    return key

fn insert(document: Text, at: Int) -> Int:
    let edited = text_slice(document, 0, at) + "k" + text_slice(document, at, len(document))
    return len(edited)

fn insert_and_tell(document: Text, at: Int) -> Int:
    let length = insert(document, at)
    note_length(length)
    return length

fn main() -> Int:
    return 0
"#;

const DOCUMENT_CHARS: usize = 100_000;

struct Summary {
    median: Duration,
    p99: Duration,
    worst: Duration,
    total: Duration,
}

fn summarize(mut times: Vec<Duration>) -> Summary {
    let total = times.iter().sum();
    times.sort();
    let at = |q: f64| times[((times.len() as f64 - 1.0) * q).round() as usize];
    Summary {
        median: at(0.5),
        p99: at(0.99),
        worst: *times.last().unwrap(),
        total,
    }
}

fn run_shape(runtime: Runtime, shape: &str, calls: usize) -> Result<Summary, String> {
    let artifact = compile("keystrokes.gu", PROGRAM).map_err(|error| format!("{error:?}"))?;
    let policy = HostPolicy::default().with_host_functions(["editor:note_length"]);
    let mut instance = runtime
        .load(artifact, policy)
        .map_err(|error| format!("{}: {}", error.code, error.message))?;
    let noted = Arc::new(AtomicI64::new(0));
    let slot = noted.clone();
    instance
        .register_host_function("editor:note_length", move |args| {
            if let Value::Int(length) = &args[0] {
                slot.store(length.to_i64().unwrap_or(-1), Ordering::Relaxed);
            }
            Ok(Value::Unit)
        })
        .map_err(|error| error.message().to_string())?;
    let document = Value::Text("d".repeat(DOCUMENT_CHARS).into());
    let mut times = Vec::with_capacity(calls);
    for key in 0..calls {
        let at = Value::Int(BigInt::from_i64((key % DOCUMENT_CHARS) as i64));
        let (export, args) = match shape {
            "a" => ("echo", vec![at]),
            "b" => ("insert", vec![document.clone(), at]),
            _ => ("insert_and_tell", vec![document.clone(), at]),
        };
        let started = Instant::now();
        let value = instance
            .invoke(export, args)
            .map_err(|error| format!("call {key}: {}: {}", error.code, error.message))?;
        times.push(started.elapsed());
        let expected = if shape == "a" {
            (key % DOCUMENT_CHARS) as i64
        } else {
            DOCUMENT_CHARS as i64 + 1
        };
        match value {
            Value::Int(got) if got.to_i64() == Some(expected) => {}
            other => return Err(format!("call {key} of {export} returned {other}")),
        }
    }
    if shape == "c" && noted.load(Ordering::Relaxed) != DOCUMENT_CHARS as i64 + 1 {
        return Err("the host function was not called".into());
    }
    Ok(summarize(times))
}

fn micros(duration: Duration) -> String {
    format!("{:.2}", duration.as_secs_f64() * 1e6)
}

fn main() {
    let calls = std::env::var("GUION_KEYSTROKES")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(100_000);
    println!("calls per shape: {calls}; one loaded instance per row; times in microseconds");
    println!("| shape | mode | median | p99 | worst | total (s) |");
    println!("|---|---|---|---|---|---|");
    for shape in ["a", "b", "c"] {
        for (mode, runtime) in [
            ("machine code on", Runtime::new()),
            ("interpreter only", Runtime::vm_only()),
        ] {
            match run_shape(runtime, shape, calls) {
                Ok(summary) => println!(
                    "| {shape} | {mode} | {} | {} | {} | {:.3} |",
                    micros(summary.median),
                    micros(summary.p99),
                    micros(summary.worst),
                    summary.total.as_secs_f64()
                ),
                Err(message) => {
                    println!("| {shape} | {mode} | failed: {message} | | | |");
                }
            }
        }
    }
}
