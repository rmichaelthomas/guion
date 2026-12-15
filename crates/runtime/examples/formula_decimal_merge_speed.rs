// Speed of std:formula's evaluation, std:decimal's arithmetic and std:merge's application of remote
// inserts, through an embedder that keeps one compiled program loaded and calls into it. Interpreter
// only (`Runtime::vm_only`): the rows measure what a device without machine code runs.
//
// - B1: the iOS smoke test's row 12: 10,000 evaluations of a fixed mix (four in ten arithmetic over 4
//   refs, three a sum over a block of 10, two an if with a comparison, one money times a number) in
//   one invoke. The answers' digest must equal the one recorded in embedding/ios-smoke.
// - B2: `sum` and `average` over one block of 1,000 cells, of short decimals (2 places) and of
//   34-digit decimals; the time per cell.
// - B3: `decimal_add`, `decimal_mul` and `decimal_div` on short operands (2 places) and on 34-digit
//   operands, 10,000 operations a call; the time per operation.
// - B4: two writers each make 10,000 concurrent single-character inserts, each at its own random
//   place, on copies of one sequence; the time to apply one writer's 10,000 inserts to the other's
//   copy, of 20,000 elements (a base of 10,000) and of 100,000 elements (a base of 90,000).
//
// Each row is timed `RUNS` times; the table gives the median and the p99 (with five runs, the worst).
// Run with `cargo run --release --example formula_decimal_merge_speed -p guion-runtime`. It prints a
// Markdown table and, last, one line `ROW <id> <median ms> <p99 ms> <unit>` per row for scripts.
use guion_compiler::compile_project_with_roots;
use guion_model::{BigInt, Value};
use guion_runtime::{HostPolicy, Instance, Runtime};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const RUNS: usize = 5;
/// More runs of each row (for profiling a row with a sampler): GUION_BENCH_RUNS.
fn runs() -> usize {
    std::env::var("GUION_BENCH_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(RUNS)
}

const PROGRAM: &str = r#"import "std:formula"
import "std:decimal"
import "std:merge"
import "std:crypto"
import "std:encoding"
import "std:text"
import "std:types"

# B1: row 12 of the iOS smoke test (embedding/ios-smoke/guest/main.gu), the same jobs.
record Job:
    formula: Formula
    values: Map[Text, FValue]
    blocks: List[List[List[FValue]]]

fn num12(s: Text) -> FValue:
    match decimal_parse(s):
        Ok(d):
            return fv_number(d)
        Err(e):
            return fv_empty()

fn must12(src: Text) -> Formula:
    match formula_compile(src, 1):
        Ok(f):
            return f
        Err(e):
            return unwrap(formula_compile("1", 1))

fn make_jobs(count: Int) -> List[Job]:
    var arithmetic: List[Job] = []
    var sums: List[Job] = []
    var ifs: List[Job] = []
    var moneys: List[Job] = []
    var v = 0
    while v < 25:
        let values: Map[Text, FValue] = {"a": num12(f"{10 + v}.5"), "b": num12(f"{3 + v}"), "c": num12(f"{100 + v}.25"), "d": num12(f"{7 + v}"), "x": num12(f"{50 + v}"), "y": num12(f"{40 + v}.125"), "p": fv_money(unwrap(decimal_parse(f"{19 + v}.99")), "USD")}
        var rows: List[List[FValue]] = []
        var i = 0
        while i < 10:
            set rows = list_push(rows, [num12(f"{i * 3 + v}.5")])
            set i = i + 1
        let blocks = [rows]
        set arithmetic = list_push(arithmetic, Job(must12(f"ref(\"a\") * ref(\"b\") + ref(\"c\") - ref(\"d\") + {v}"), values, blocks))
        set sums = list_push(sums, Job(must12(f"sum(range(ref(\"a1\"), ref(\"a10\"))) + {v}"), values, blocks))
        set ifs = list_push(ifs, Job(must12(f"if(ref(\"x\") > ref(\"y\") + {v}, ref(\"c\"), ref(\"d\"))"), values, blocks))
        set moneys = list_push(moneys, Job(must12(f"ref(\"p\") * {v + 2}"), values, blocks))
        set v = v + 1
    var jobs: List[Job] = []
    var n = 0
    while n < count:
        let k = n % 10
        let variant = (n // 10) % 25
        if k < 4:
            set jobs = list_push(jobs, arithmetic[variant])
        else if k < 7:
            set jobs = list_push(jobs, sums[variant])
        else if k < 9:
            set jobs = list_push(jobs, ifs[variant])
        else:
            set jobs = list_push(jobs, moneys[variant])
        set n = n + 1
    return jobs

fn run_jobs(jobs: List[Job]) -> Int:
    var good = 0
    for job in jobs:
        let r = formula_eval(job.formula, job.values, job.blocks, 0, "UTC")
        if r.kind == "number" or r.kind == "money":
            set good = good + 1
    return good

fn jobs_digest(jobs: List[Job]) -> Text:
    var parts: List[Text] = []
    for job in jobs:
        let r = formula_eval(job.formula, job.values, job.blocks, 0, "UTC")
        set parts = list_push(parts, r.kind + " " + decimal_to_text(r.number) + " " + r.text)
    return hex_encode(crypto_sha256(bytes_from_text(text_join_native(parts, "|"))))

# B2: one block of `count` cells in one column. Short: whole numbers with 2 places (12.34); long:
# 34-digit coefficients with 30 places (1234.567...). A fixed linear congruential sequence.
fn cells(count: Int, long: Bool) -> List[List[List[FValue]]]:
    var rows: List[List[FValue]] = []
    var state = 4242
    var i = 0
    while i < count:
        set state = (state * 1103515245 + 12345) % 2147483648
        if long:
            let c = 1000000000000000000000000000000000 + (state * 1000000007 + i) % 8999999999999999999999999999999999
            set rows = list_push(rows, [fv_number(Decimal(c, -30))])
        else:
            set rows = list_push(rows, [fv_number(Decimal(state % 100000, -2))])
        set i = i + 1
    return [rows]

fn aggregate(name: Text) -> Formula:
    return must12(name + "(range(ref(\"a1\"), ref(\"a1000\")))")

# Evaluates `f` over `blocks` `times` times; gives the last answer as text.
fn run_aggregate(f: Formula, blocks: List[List[List[FValue]]], times: Int) -> Text:
    let none: Map[Text, FValue] = {}
    var r = fv_empty()
    var i = 0
    while i < times:
        set r = formula_eval(f, none, blocks, 0, "UTC")
        set i = i + 1
    return r.kind + " " + decimal_to_text(r.number)

# B3: `count` operand pairs, short (2 places) or 34-digit.
record Pairs:
    a: List[Decimal]
    b: List[Decimal]

fn operands(count: Int, long: Bool) -> Pairs:
    var a: List[Decimal] = []
    var b: List[Decimal] = []
    var state = 777
    var i = 0
    while i < count:
        set state = (state * 1103515245 + 12345) % 2147483648
        let s2 = (state * 69069 + 1) % 2147483648
        if long:
            set a = list_push(a, Decimal(1000000000000000000000000000000000 + (state * 1000000007) % 8999999999999999999999999999999999, -30))
            set b = list_push(b, Decimal(1000000000000000000000000000000000 + (s2 * 998244353) % 8999999999999999999999999999999999, -31))
        else:
            set a = list_push(a, Decimal(state % 100000 + 1, -2))
            set b = list_push(b, Decimal(s2 % 10000 + 1, -2))
        set i = i + 1
    return Pairs(a, b)

# op 1 add, 2 mul, 3 div; gives a checksum of the results' exponents so nothing is optimized away.
fn run_ops(p: Pairs, op: Int) -> Int:
    var check = 0
    var i = 0
    let n = len(p.a)
    while i < n:
        var r = Decimal(0, 0)
        if op == 1:
            set r = unwrap(decimal_add(p.a[i], p.b[i]))
        else if op == 2:
            set r = unwrap(decimal_mul(p.a[i], p.b[i]))
        else:
            set r = unwrap(decimal_div(p.a[i], p.b[i]))
        set check = check + r.exponent
        set i = i + 1
    return check

# B4: the base sequence (one run), each writer's concurrent inserts, and applying them.
fn word(length: Int) -> Text:
    var out = ""
    while len(out) < length:
        set out = out + "abcdefghij"
    return text_slice(out, 0, length)

fn base(size: Int) -> Fugue:
    return unwrap(fugue_insert_at(fugue_new(), 0, ElementId("base", 0), size, word(size))).seq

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

fn length(seq: Fugue) -> Int:
    return fugue_length(seq)

fn snapshot_hash(seq: Fugue) -> Text:
    return hex_encode(crypto_sha256(unwrap(fugue_encode(seq))))

fn main() -> Int:
    return 0
"#;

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

/// Runs `body` RUNS times; gives (median, p99) in milliseconds of what it returns.
fn measure(mut body: impl FnMut() -> Duration) -> (f64, f64) {
    let mut times: Vec<f64> = (0..runs()).map(|_| body().as_secs_f64() * 1e3).collect();
    times.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |q: f64| times[(((times.len() as f64) * q).ceil() as usize).clamp(1, times.len()) - 1];
    (at(0.5), at(0.99))
}

fn main() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("guion-fdm-speed-{}", std::process::id()));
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
    let only: Option<String> = std::env::args().nth(1);
    // A filter names a row or a group of rows: "B3" runs every B3 row, "B3 decimal_add 34" one.
    let wanted = |id: &str| {
        only.as_deref()
            .is_none_or(|o| id.starts_with(o) || o.starts_with(id))
    };

    let policy = HostPolicy {
        instruction_limit: 50_000_000_000,
        allocation_limit_bytes: 64 << 30,
        ..HostPolicy::default()
    };
    let mut instance = Runtime::vm_only()
        .load(artifact, policy)
        .unwrap_or_else(|error| panic!("{}: {}", error.code, error.message));
    let mut lines = Vec::new();
    println!("| row | what | median | p99 | unit |");
    println!("|---|---|---|---|---|");
    let mut report = |id: &str, what: &str, median: f64, p99: f64, unit: &str, digits: usize| {
        println!("| {id} | {what} | {median:.digits$} | {p99:.digits$} | {unit} |");
        lines.push(format!("ROW {id} {median:.6} {p99:.6} {unit}"));
    };

    if wanted("B1") {
        let jobs = call(&mut instance, "make_jobs", vec![int(10_000)]);
        let digest = call(&mut instance, "jobs_digest", vec![jobs.clone()]);
        let expected = include_str!("../../../embedding/ios-smoke/data/row12_digest.txt").trim();
        let digest = match digest {
            Value::Text(t) => t.to_string(),
            other => panic!("digest {other}"),
        };
        assert_eq!(digest, expected, "row 12's answers changed");
        let (median, p99) = measure(|| {
            let started = Instant::now();
            let good = call(&mut instance, "run_jobs", vec![jobs.clone()]);
            let took = started.elapsed();
            assert_eq!(as_int(&good), 10_000);
            took
        });
        report(
            "B1",
            "row 12: 10,000 evaluations in one invoke (digest equal)",
            median,
            p99,
            "ms",
            2,
        );
    }

    if wanted("B2") {
        for (long, kind) in [(false, "short"), (true, "34-digit")] {
            if !wanted(&format!("B2 sum {kind}")) && !wanted(&format!("B2 average {kind}")) {
                continue;
            }
            let blocks = call(&mut instance, "cells", vec![int(1000), Value::Bool(long)]);
            for name in ["sum", "average"] {
                if !wanted(&format!("B2 {name} {kind}")) {
                    continue;
                }
                let f = call(&mut instance, "aggregate", vec![Value::Text(name.into())]);
                let times = 20;
                let (median, p99) = measure(|| {
                    let started = Instant::now();
                    call(
                        &mut instance,
                        "run_aggregate",
                        vec![f.clone(), blocks.clone(), int(times)],
                    );
                    started.elapsed()
                });
                let per_cell = 1e3 / (times as f64 * 1000.0);
                report(
                    &format!("B2 {name} {kind}"),
                    &format!("{name} over 1,000 {kind} cells, per cell"),
                    median * per_cell * 1e3,
                    p99 * per_cell * 1e3,
                    "ns",
                    0,
                );
            }
        }
    }

    if wanted("B3") {
        for (long, kind) in [(false, "short"), (true, "34-digit")] {
            if !["decimal_add", "decimal_mul", "decimal_div"]
                .iter()
                .any(|name| wanted(&format!("B3 {name} {kind}")))
            {
                continue;
            }
            let pairs = call(
                &mut instance,
                "operands",
                vec![int(10_000), Value::Bool(long)],
            );
            for (op, name) in [(1, "decimal_add"), (2, "decimal_mul"), (3, "decimal_div")] {
                if !wanted(&format!("B3 {name} {kind}")) {
                    continue;
                }
                let (median, p99) = measure(|| {
                    let started = Instant::now();
                    call(&mut instance, "run_ops", vec![pairs.clone(), int(op)]);
                    started.elapsed()
                });
                // ms per 10,000 operations to ns per operation.
                report(
                    &format!("B3 {name} {kind}"),
                    &format!("{name}, {kind} operands, per operation"),
                    median * 100.0,
                    p99 * 100.0,
                    "ns",
                    0,
                );
            }
        }
    }

    if wanted("B4") {
        for size in [10_000i64, 90_000] {
            if !wanted(&format!("B4 {}", size + 10_000)) {
                continue;
            }
            let base = call(&mut instance, "base", vec![int(size)]);
            let ops_a = call(
                &mut instance,
                "concurrent",
                vec![base.clone(), Value::Text("alpha".into()), int(1)],
            );
            let ops_b = call(
                &mut instance,
                "concurrent",
                vec![base.clone(), Value::Text("beta".into()), int(2)],
            );
            let copy_a = call(&mut instance, "apply_all", vec![base, ops_a]);
            let mut merged = None;
            let (median, p99) = measure(|| {
                let started = Instant::now();
                let out = call(
                    &mut instance,
                    "apply_all",
                    vec![copy_a.clone(), ops_b.clone()],
                );
                let took = started.elapsed();
                merged = Some(out);
                took
            });
            let merged = merged.unwrap();
            assert_eq!(
                as_int(&call(&mut instance, "length", vec![merged.clone()])),
                size + 20_000
            );
            let hash = call(&mut instance, "snapshot_hash", vec![merged]);
            println!("<!-- B4 {size}: fugue_encode sha256 {hash} -->");
            report(
                &format!("B4 {}", size + 10_000),
                &format!(
                    "apply 10,000 scattered concurrent inserts to a {}-element copy",
                    size + 10_000
                ),
                median,
                p99,
                "ms",
                1,
            );
        }
    }
    for line in lines {
        println!("{line}");
    }
}
