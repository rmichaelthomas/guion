// Speed of std:merge's Fugue, sealing and DAG-CBOR decoding through an embedder that keeps one
// compiled program loaded and calls into it, as `enter_per_keystroke` does. Each row runs with machine
// code on (`Runtime::new`) and with the interpreter alone (`Runtime::vm_only`).
//
// - first call: `main`, the first call into the loaded program, which compiles machine code when
//   it is on.
// - keystroke rows: a sequence of 100,000 visible positions (1,000 runs of 90 characters, then
//   10,000 single characters at scattered places); then 1,000 calls of one local single-character
//   `fugue_insert_at` at a random index, each building on the last, and 1,000 calls of
//   `fugue_index_of` for a random element. Median, p99 and worst per call.
// - merge: two writers each make 10,000 concurrent single-character inserts on copies of one
//   10,000-element sequence; the time to apply one writer's 10,000 ops to the other's copy.
// - seal/open: `crypto_seal` and `crypto_open` of 1 MiB.
// - decode: `dagcbor_decode` of a 1 MiB DAG-CBOR value of 1,000 operations (maps and lists).
//
// `MERGE_SPEED_ONLY=apply` (or `build`) runs only that row, one `APPLY_MS` (`BUILD_MS`) `<mode> <ms>` line per
// mode; `MERGE_SPEED_MODE=machine` (or `interpreter`) runs only that mode.
// Run with `cargo run --release --example merge_seal_speed -p guion-runtime`. It prints a Markdown
// table and, last, a line `P99_MS <mode> <insert p99> <index_of p99>` per mode for scripts to read.
use guion_compiler::compile_project_with_roots;
use guion_model::{BigInt, Value};
use guion_runtime::{HostPolicy, Instance, Runtime};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const PROGRAM: &str = r#"import "std:merge"
import "std:crypto"
import "std:encoding"
import "std:json"
import "std:types"

fn word(length: Int) -> Text:
    var out = ""
    while len(out) < length:
        set out = out + "abcdefghij"
    return text_slice(out, 0, length)

# 1,000 runs of 90 characters at the end, then 10,000 single characters at scattered places
# (positions from a fixed linear congruential sequence).
fn build() -> Fugue:
    var seq = fugue_new()
    var run = 0
    while run < 1000:
        set seq = unwrap(fugue_insert_at(seq, fugue_length(seq), ElementId("base", run * 90), 90, word(90))).seq
        set run = run + 1
    var state = 12345
    var single = 0
    while single < 10000:
        set state = (state * 1103515245 + 12345) % 2147483648
        let at = state % (fugue_length(seq) + 1)
        set seq = unwrap(fugue_insert_at(seq, at, ElementId("scatter", single), 1, "s")).seq
        set single = single + 1
    return seq

fn insert_one(seq: Fugue, at: Int, counter: Int) -> Fugue:
    return unwrap(fugue_insert_at(seq, at, ElementId("typist", counter), 1, "k")).seq

fn id_at(seq: Fugue, index: Int) -> ElementId:
    return unwrap(fugue_id_at(seq, index))

fn index_of(seq: Fugue, id: ElementId) -> Int:
    return unwrap(fugue_index_of(seq, id))

fn length(seq: Fugue) -> Int:
    return fugue_length(seq)

fn small() -> Fugue:
    return unwrap(fugue_insert_at(fugue_new(), 0, ElementId("base", 0), 10000, word(10000))).seq

fn concurrent(seq: Fugue, origin: Text, seed: Int) -> List[FugueInsert]:
    var next = seq
    var ops: List[FugueInsert] = []
    var state = seed
    var count = 0
    while count < 10000:
        set state = (state * 1103515245 + 12345) % 2147483648
        let result = unwrap(fugue_insert_at(next, state % (fugue_length(next) + 1), ElementId(origin, count), 1, "c"))
        set next = result.seq
        set ops = list_push(ops, result.inserts[0])
        set count = count + 1
    return ops

fn apply_all(seq: Fugue, ops: List[FugueInsert]) -> Fugue:
    var next = seq
    for op in ops:
        set next = unwrap(fugue_apply_insert(next, op))
    return next

fn seal_key() -> Bytes:
    return crypto_sha256(bytes_from_text("key"))

fn megabyte() -> Bytes:
    var block = bytes_from_text(word(1024))
    var parts: List[Bytes] = []
    var count = 0
    while count < 1024:
        set parts = list_push(parts, block)
        set count = count + 1
    return bytes_join(parts)

fn seal(data: Bytes) -> Bytes:
    return unwrap(crypto_seal(seal_key(), data, bytes_from_text("aad")))

fn open(sealed: Bytes) -> Int:
    return len(unwrap(crypto_open(seal_key(), sealed, bytes_from_text("aad"))))

fn operations() -> Bytes:
    var items = json_array()
    var count = 0
    while count < 1000:
        let text = f"{{\"op\":\"insert\",\"n\":{count},\"at\":{count * 7},\"weight\":1.5,\"tags\":[\"a\",\"b\",{count}],\"body\":\"{word(1000)}\",\"meta\":{{\"ok\":true,\"none\":null}}}}"
        set items = json_push(items, unwrap(json_parse(text)))
        set count = count + 1
    return unwrap(dagcbor_encode(items))

fn decode(data: Bytes) -> Int:
    return json_len(unwrap(dagcbor_decode(data)))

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
    let dir = std::env::temp_dir().join(format!("guion-merge-speed-{}", std::process::id()));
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
    let mut gates = Vec::new();
    let profiled = std::env::var("MERGE_SPEED_PROFILE").is_ok();
    for (mode, runtime) in [
        ("machine code on", Runtime::new()),
        ("interpreter only", Runtime::vm_only()),
    ] {
        let runtime = if profiled {
            runtime.with_runtime_profile()
        } else {
            runtime
        };
        // Building the 100,000-position sequence is one long call; the budgets are raised for it.
        let policy = HostPolicy {
            instruction_limit: 50_000_000_000,
            allocation_limit_bytes: 64 << 30,
            ..HostPolicy::default()
        };
        let mut instance = runtime
            .load(artifact.clone(), policy)
            .unwrap_or_else(|error| panic!("{}: {}", error.code, error.message));
        // The first call of a loaded program compiles its machine code (about 0.1 s for the
        // whole standard library it imports), so it is timed on its own row and the rows below
        // time the program that is loaded and compiled, as an embedder that keeps one does.
        let (_, first) = timed(&mut instance, "main", vec![]);
        let only = std::env::var("MERGE_SPEED_ONLY").unwrap_or_default();
        let only_apply = only == "apply";
        if let Ok(wanted) = std::env::var("MERGE_SPEED_MODE") {
            if !mode.starts_with(&wanted) {
                continue;
            }
        }
        if only == "build" {
            let (_, built) = timed(&mut instance, "build", vec![]);
            println!("BUILD_MS {mode} {}", ms(built));
            continue;
        }
        if only_apply {
            let small = call(&mut instance, "small", vec![]);
            let ops_a = call(
                &mut instance,
                "concurrent",
                vec![small.clone(), Value::Text("alpha".into()), int(1)],
            );
            let ops_b = call(
                &mut instance,
                "concurrent",
                vec![small.clone(), Value::Text("beta".into()), int(2)],
            );
            let copy_a = call(&mut instance, "apply_all", vec![small, ops_a]);
            let (_, took) = timed(&mut instance, "apply_all", vec![copy_a, ops_b]);
            println!("APPLY_MS {mode} {}", ms(took));
            if profiled {
                println!("PROFILE {mode} {}", instance.runtime_profile().unwrap());
            }
            if std::env::var("MERGE_SPEED_SITES").is_ok() {
                println!(
                    "DEOPTS {mode} {} {}",
                    instance.native_deoptimizations(),
                    instance.native_deoptimization_sites()
                );
            }
            continue;
        }
        println!(
            "| first call (compiles machine code when it is on) | {mode} | {} total | | |",
            ms(first)
        );
        let (mut seq, built) = timed(&mut instance, "build", vec![]);
        assert_eq!(
            as_int(&call(&mut instance, "length", vec![seq.clone()])),
            100_000
        );
        println!(
            "| build 100,000 positions (1,000 runs + 10,000 inserts) | {mode} | {} total | | |",
            ms(built)
        );

        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = |limit: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % limit
        };
        let mut insert_times = Vec::with_capacity(1000);
        for counter in 0..1000 {
            let length = 100_000 + counter as u64;
            let at = next(length + 1) as i64;
            let (value, took) = timed(
                &mut instance,
                "insert_one",
                vec![seq, int(at), int(counter)],
            );
            seq = value;
            insert_times.push(took);
        }
        assert_eq!(
            as_int(&call(&mut instance, "length", vec![seq.clone()])),
            101_000
        );
        let mut index_times = Vec::with_capacity(1000);
        for _ in 0..1000 {
            let index = next(101_000) as i64;
            let id = call(&mut instance, "id_at", vec![seq.clone(), int(index)]);
            let (found, took) = timed(&mut instance, "index_of", vec![seq.clone(), id]);
            assert_eq!(as_int(&found), index);
            index_times.push(took);
        }
        // The same state passed to a function that only reads its length: the cost of the call
        // itself, which checks the argument it is given against the function's parameter type.
        let mut length_times = Vec::with_capacity(1000);
        for _ in 0..1000 {
            let (_, took) = timed(&mut instance, "length", vec![seq.clone()]);
            length_times.push(took);
        }
        let boundary = summarize(length_times);
        println!(
            "| fugue_length (the call alone), 1,000 calls | {mode} | {} | {} | {} |",
            ms(boundary.median),
            ms(boundary.p99),
            ms(boundary.worst)
        );
        let insert = summarize(insert_times);
        let index = summarize(index_times);
        println!(
            "| local single-character insert, 1,000 calls | {mode} | {} | {} | {} |",
            ms(insert.median),
            ms(insert.p99),
            ms(insert.worst)
        );
        println!(
            "| fugue_index_of, 1,000 calls | {mode} | {} | {} | {} |",
            ms(index.median),
            ms(index.p99),
            ms(index.worst)
        );
        gates.push(format!(
            "P99_MS {} {} {}",
            mode.replace(' ', "_"),
            ms(insert.p99),
            ms(index.p99)
        ));

        let small = call(&mut instance, "small", vec![]);
        let ops_a = call(
            &mut instance,
            "concurrent",
            vec![small.clone(), Value::Text("alpha".into()), int(1)],
        );
        let ops_b = call(
            &mut instance,
            "concurrent",
            vec![small.clone(), Value::Text("beta".into()), int(2)],
        );
        let copy_a = call(&mut instance, "apply_all", vec![small, ops_a]);
        let (merged, took) = timed(&mut instance, "apply_all", vec![copy_a, ops_b]);
        assert_eq!(as_int(&call(&mut instance, "length", vec![merged])), 30_000);
        println!("| apply one writer's 10,000 concurrent inserts to the other's 20,000-element copy | {mode} | {} total | | |", ms(took));

        let data = call(&mut instance, "megabyte", vec![]);
        let (sealed, seal_took) = timed(&mut instance, "seal", vec![data]);
        let (opened, open_took) = timed(&mut instance, "open", vec![sealed]);
        assert_eq!(as_int(&opened), 1 << 20);
        println!("| crypto_seal 1 MiB | {mode} | {} | | |", ms(seal_took));
        println!("| crypto_open 1 MiB | {mode} | {} | | |", ms(open_took));

        let encoded = call(&mut instance, "operations", vec![]);
        let size = match &encoded {
            Value::Bytes(bytes) => bytes.len(),
            _ => 0,
        };
        let (count, decode_took) = timed(&mut instance, "decode", vec![encoded]);
        assert_eq!(as_int(&count), 1000);
        println!(
            "| dagcbor_decode {size} bytes, 1,000 operations | {mode} | {} | | |",
            ms(decode_took)
        );
    }
    for gate in gates {
        println!("{gate}");
    }
}
