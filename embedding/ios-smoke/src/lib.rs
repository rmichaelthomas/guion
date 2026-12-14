//! The iOS smoke test: Guion's full runtime, without machine code, inside an app.
//!
//! The app calls `guion_smoke_run(bundle_dir, work_dir)` once. It loads `smoke.gub` from the
//! bundle, runs the eight checks below through `Instance::invoke`, and returns a JSON object that
//! the caller frees with `guion_smoke_free`:
//!
//! ```json
//! {"native_functions": 0, "tzdb": "2026c", "rows": [{"id": 1, "name": "...", "pass": true, "detail": "...", "ms": 1.2}]}
//! ```
//!
//! 1. 1,000 calls of a function that does nothing.
//! 2. SQLite: a database in `work_dir`, 1,000 rows, a sum read back.
//! 3. Ed25519 (RFC 8032 test 1) and did:key.
//! 4. Seal and open 1 MiB.
//! 5. DAG-CBOR encode, decode, encode.
//! 6. `resolve_local` in America/Los_Angeles for 2026: exact, gap, fold; zone data 2026c.
//! 7. `calendar_parse` with the calendar's own VTIMEZONE and with a named zone.
//! 8. std:merge: p99 of 1,000 single-character inserts and 1,000 lookups on 100,000 positions.
//!    The p99 bound (2 ms) is checked on a device; in the simulator the row reports only.
//! 9. std:decimal: a fixed vector of 1,000 operations (`data/decimal_ops.txt`, every function, edge
//!    cases included); the `decimal_to_text` answers must be byte-identical to the Mac's
//!    (`data/decimal_expected.txt`, written by the Mac run). Reports a hash and the first difference.
//! 10. std:formula's decimal elementary functions (sqrt, ln, exp, sin, atan2, power, the statistics
//!     and finance functions that use them) over 1,000 fixed cases (`data/float_cases.txt`); computed
//!     in Decimal by Guion code, the answers must be byte-identical to the Mac's
//!     (`data/float_expected.txt`); every difference is listed with its inputs.
//! 11. `formula_compile` of 1,000 fixed formulas of 20 to 200 characters (`data/formulas.txt`, drawn
//!     from the formula-1 corpus), each
//!     compile timed by this crate's clock (one `invoke` per formula, so the figure includes the
//!     cost of an `invoke`, row 1); p99 under 1 ms on a device.
//! 12. 10,000 compiled formulas evaluated in ONE `invoke` (the formulas and their values are made
//!     by an earlier `invoke` and passed back in), total under 50 ms on a device.

use guion_model::{Artifact, BigInt, Value};
use guion_runtime::{HostPolicy, Instance, Runtime};
use std::ffi::{c_char, CStr, CString};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The p99 a call may take in row 8, on a device.
pub const MERGE_P99_LIMIT_MS: f64 = 2.0;

/// The checks' rows, and how many functions ran as machine code (always 0 without `jit`).
pub struct Report {
    pub rows: Vec<Row>,
    pub native_functions: usize,
    /// Texts a row produced, by file name, so the Mac run can write the expected files.
    pub outputs: Vec<(&'static str, String)>,
}

/// The fixed inputs and the Mac's answers (see `data/gen.py`).
const DECIMAL_OPS: &str = include_str!("../data/decimal_ops.txt");
const DECIMAL_EXPECTED: &str = include_str!("../data/decimal_expected.txt");
const FLOAT_CASES: &str = include_str!("../data/float_cases.txt");
const FLOAT_EXPECTED: &str = include_str!("../data/float_expected.txt");
const FORMULAS: &str = include_str!("../data/formulas.txt");
/// The p99 a compile may take in row 11, and the total of row 12, on a device.
pub const COMPILE_P99_LIMIT_MS: f64 = 1.0;
pub const EVAL_TOTAL_LIMIT_MS: f64 = 50.0;
/// The digest of the 10,000 answers of row 12 (made untimed); the same on every platform.
const ROW12_DIGEST: &str = include_str!("../data/row12_digest.txt");

/// FNV-1a, 64 bits: a short hash to compare outputs with.
fn fnv1a(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

fn text_list(lines: &str) -> Value {
    Value::List(
        lines
            .lines()
            .map(|line| Value::Text(line.into()))
            .collect::<Vec<_>>()
            .into(),
    )
}

pub struct Row {
    pub id: u32,
    pub name: &'static str,
    pub pass: bool,
    pub detail: String,
    pub ms: f64,
}

fn int(value: i64) -> Value {
    Value::Int(BigInt::from_i64(value))
}

fn as_int(value: &Value) -> Option<i64> {
    match value {
        Value::Int(number) => number.to_i64(),
        _ => None,
    }
}

fn as_text(value: &Value) -> Option<String> {
    match value {
        Value::Text(text) => Some(text.to_string()),
        _ => None,
    }
}

fn call(instance: &mut Instance, name: &str, args: Vec<Value>) -> Result<Value, String> {
    instance
        .invoke(name, args)
        .map_err(|error| format!("{name}: {}: {}", error.code, error.message))
}

fn millis(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

fn percentile(times: &mut [Duration], q: f64) -> Duration {
    times.sort();
    times[((times.len() as f64 - 1.0) * q).round() as usize]
}

/// Runs `check`, timing it, and turns its outcome into a row.
fn row(
    rows: &mut Vec<Row>,
    id: u32,
    name: &'static str,
    check: impl FnOnce() -> Result<(bool, String), String>,
) {
    let started = Instant::now();
    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(check));
    let ms = millis(started.elapsed());
    let (pass, detail) = match outcome {
        Ok(Ok(result)) => result,
        Ok(Err(error)) => (false, error),
        Err(_) => (false, "panicked".to_owned()),
    };
    rows.push(Row {
        id,
        name,
        pass,
        detail,
        ms,
    });
}

/// Loads the guest program and runs the eight checks.
pub fn run(bundle_dir: &Path, work_dir: &Path) -> Report {
    let mut rows = Vec::new();
    let artifact = match std::fs::read(bundle_dir.join("smoke.gub"))
        .map_err(|error| format!("read smoke.gub: {error}"))
        .and_then(|bytes| Artifact::from_bytes(&bytes).map_err(|error| format!("{error:?}")))
    {
        Ok(artifact) => artifact,
        Err(error) => {
            rows.push(Row {
                id: 0,
                name: "load the guest program",
                pass: false,
                detail: error,
                ms: 0.0,
            });
            return Report {
                rows,
                native_functions: 0,
                outputs: Vec::new(),
            };
        }
    };
    let policy = HostPolicy {
        instruction_limit: 50_000_000_000,
        // As in `crates/runtime/examples/merge_seal_speed.rs`: building 100,000 positions is one long
        // call, and the allocation budget is a cumulative estimate, not memory held.
        allocation_limit_bytes: 64 << 30,
        file_root: Some(work_dir.to_path_buf()),
        allow_file_read: true,
        allow_file_write: true,
        ..HostPolicy::default()
    };
    let mut instance = match Runtime::new().load(artifact, policy) {
        Ok(instance) => instance,
        Err(error) => {
            rows.push(Row {
                id: 0,
                name: "load the guest program",
                pass: false,
                detail: format!("{}: {}", error.code, error.message),
                ms: 0.0,
            });
            return Report {
                rows,
                native_functions: 0,
                outputs: Vec::new(),
            };
        }
    };
    let instance_ref = &mut instance;
    let instance = &mut *instance_ref;

    row(&mut rows, 1, "invoke 1,000 times", || {
        let mut times = Vec::with_capacity(1000);
        for n in 0..1000 {
            let started = Instant::now();
            let value = call(instance, "ping", vec![int(n)])?;
            times.push(started.elapsed());
            if as_int(&value) != Some(n + 1) {
                return Ok((false, format!("ping({n}) gave {value}")));
            }
        }
        let median = percentile(&mut times, 0.5);
        let p99 = percentile(&mut times, 0.99);
        Ok((
            true,
            format!(
                "median {:.4} ms, p99 {:.4} ms per call",
                millis(median),
                millis(p99)
            ),
        ))
    });

    row(&mut rows, 2, "SQLite", || {
        let value = call(
            instance,
            "sqlite_check",
            vec![Value::Text("smoke.db".into())],
        )?;
        let sum = as_int(&value);
        Ok((
            sum == Some(500_500),
            format!("sum of 1..1000 read back: {value}"),
        ))
    });

    row(&mut rows, 3, "Ed25519 and did:key", || {
        let value = as_text(&call(instance, "identity_check", vec![])?).unwrap_or_default();
        // The did:key of RFC 8032's test 1 public key.
        let expected = "did:key:z6MktwupdmLXVVqTzCw4i46r4uGyosGXRnR3XjN4Zq7oMMsw";
        Ok((value == expected, value))
    });

    row(&mut rows, 4, "seal and open 1 MiB", || {
        let value = call(instance, "seal_check", vec![])?;
        Ok((
            as_int(&value) == Some(1 << 20),
            format!("opened {value} bytes"),
        ))
    });

    row(&mut rows, 5, "DAG-CBOR", || {
        let value = as_text(&call(instance, "dagcbor_check", vec![])?).unwrap_or_default();
        // dag-cbor's canonical form: map keys by length, then bytewise.
        let expected = "a5616e8401020323626f6bf5646e616d6565736d6f6b65646e6f6e65f6666e6573746564a26161fb3ff800000000000061626178";
        Ok((value == expected, value))
    });

    row(&mut rows, 6, "resolve_local, Los Angeles 2026", || {
        let value = as_text(&call(instance, "zone_check", vec![])?).unwrap_or_default();
        let expected = "exact 1783191600; gap; fold 1793521800 1793525400; 2026c";
        Ok((value == expected, value))
    });

    row(&mut rows, 7, "calendar_parse, own and named zones", || {
        let value = as_text(&call(instance, "calendar_check", vec![])?).unwrap_or_default();
        let expected = "exact Office 1783180800; exact Europe/Berlin 1768474800";
        Ok((value == expected, value))
    });

    row(&mut rows, 8, "std:merge speed", || {
        let built = Instant::now();
        let mut seq = call(instance, "build", vec![])?;
        let built = millis(built.elapsed());
        if as_int(&call(instance, "length", vec![seq.clone()])?) != Some(100_000) {
            return Ok((false, "the sequence is not 100,000 long".to_owned()));
        }
        let mut state: u64 = 0x2545_f491_4f6c_dd1d;
        let mut next = |limit: u64| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state % limit
        };
        let mut inserts = Vec::with_capacity(1000);
        for counter in 0..1000 {
            let at = next(100_000 + counter as u64 + 1) as i64;
            let started = Instant::now();
            seq = call(instance, "insert_one", vec![seq, int(at), int(counter)])?;
            inserts.push(started.elapsed());
        }
        let mut lookups = Vec::with_capacity(1000);
        for _ in 0..1000 {
            let index = next(101_000) as i64;
            let id = call(instance, "id_at", vec![seq.clone(), int(index)])?;
            let started = Instant::now();
            let found = call(instance, "index_of", vec![seq.clone(), id])?;
            lookups.push(started.elapsed());
            if as_int(&found) != Some(index) {
                return Ok((false, format!("index_of gave {found}, expected {index}")));
            }
        }
        let insert = millis(percentile(&mut inserts, 0.99));
        let lookup = millis(percentile(&mut lookups, 0.99));
        Ok((
            true,
            format!(
                "p99 insert {insert:.3} ms, p99 fugue_index_of {lookup:.3} ms (build {built:.0} ms); \
                 P99_MS {insert:.3} {lookup:.3}"
            ),
        ))
    });
    let mut outputs: Vec<(&'static str, String)> = Vec::new();
    let instance = &mut *instance_ref;

    row(&mut rows, 9, "std:decimal, 1,000 fixed operations", || {
        let answers = call(instance, "decimal_vector", vec![text_list(DECIMAL_OPS)])?;
        let Value::List(items) = &answers else {
            return Ok((false, "decimal_vector did not give a list".to_owned()));
        };
        let got: Vec<String> = items.iter().filter_map(as_text).collect();
        let text = got.join("\n") + "\n";
        let hash = fnv1a(&text);
        outputs.push(("decimal_expected.txt", text.clone()));
        let expected: Vec<&str> = DECIMAL_EXPECTED.lines().collect();
        let ops: Vec<&str> = DECIMAL_OPS.lines().collect();
        if got.len() != ops.len() {
            return Ok((
                false,
                format!("{} answers for {} operations", got.len(), ops.len()),
            ));
        }
        if expected.is_empty() {
            return Ok((false, format!("no expected file yet; hash {hash:016x}")));
        }
        for (index, answer) in got.iter().enumerate() {
            if expected.get(index) != Some(&answer.as_str()) {
                return Ok((
                    false,
                    format!(
                        "first difference at operation {index}: `{}` gave `{answer}`, the Mac gave `{}`; hash {hash:016x}",
                        ops[index],
                        expected.get(index).unwrap_or(&"(none)")
                    ),
                ));
            }
        }
        Ok((
            true,
            format!(
                "{} operations byte-identical to the Mac; hash {hash:016x}",
                got.len()
            ),
        ))
    });

    row(
        &mut rows,
        10,
        "decimal elementary functions, same answers everywhere",
        || {
            let answers = call(instance, "float_vector", vec![text_list(FLOAT_CASES)])?;
            let Value::List(items) = &answers else {
                return Ok((false, "float_vector did not give a list".to_owned()));
            };
            let got: Vec<String> = items.iter().filter_map(as_text).collect();
            let text = got.join("\n") + "\n";
            let hash = fnv1a(&text);
            outputs.push(("float_expected.txt", text));
            let expected: Vec<&str> = FLOAT_EXPECTED.lines().collect();
            let cases: Vec<&str> = FLOAT_CASES.lines().collect();
            if got.len() != cases.len() {
                return Ok((
                    false,
                    format!("{} answers for {} cases", got.len(), cases.len()),
                ));
            }
            if expected.is_empty() {
                return Ok((false, format!("no expected file yet; hash {hash:016x}")));
            }
            let differences: Vec<String> = got
                .iter()
                .enumerate()
                .filter(|(index, answer)| expected.get(*index) != Some(&answer.as_str()))
                .map(|(index, answer)| {
                    format!(
                        "case {index} [{}] gave `{answer}`, the Mac gave `{}`",
                        cases[index].replace('\t', " | "),
                        expected.get(index).unwrap_or(&"(none)")
                    )
                })
                .collect();
            if differences.is_empty() {
                return Ok((
                    true,
                    format!(
                        "{} cases byte-identical to the Mac; hash {hash:016x}",
                        got.len()
                    ),
                ));
            }
            Ok((
                false,
                format!(
                    "{} of {} cases differ from the Mac (hash {hash:016x}); first 20: {}",
                    differences.len(),
                    got.len(),
                    differences
                        .iter()
                        .take(20)
                        .cloned()
                        .collect::<Vec<_>>()
                        .join("; ")
                ),
            ))
        },
    );

    row(&mut rows, 11, "formula_compile speed", || {
        let sources: Vec<&str> = FORMULAS.lines().collect();
        // One pass to warm, one to time.
        for source in &sources {
            call(instance, "compile_one", vec![Value::Text((*source).into())])?;
        }
        let mut times = Vec::with_capacity(sources.len());
        let mut failed = 0;
        let mut chars = 0;
        for source in &sources {
            chars += source.chars().count();
            let started = Instant::now();
            let value = call(instance, "compile_one", vec![Value::Text((*source).into())])?;
            times.push(started.elapsed());
            if as_int(&value).is_none_or(|n| n < 0) {
                failed += 1;
            }
        }
        let median = millis(percentile(&mut times, 0.5));
        let p99 = millis(percentile(&mut times, 0.99));
        let worst = millis(*times.last().unwrap_or(&Duration::ZERO));
        Ok((
            failed == 0,
            format!(
                "{} formulas, {} characters on average, {failed} did not compile; median {median:.3} ms, \
                 p99 {p99:.3} ms, worst {worst:.3} ms per formula (one invoke each); P99_MS {p99:.3}",
                sources.len(),
                chars / sources.len().max(1)
            ),
        ))
    });

    row(
        &mut rows,
        12,
        "formula_eval speed, 10,000 in one invoke",
        || {
            let made = Instant::now();
            let jobs = call(instance, "make_jobs", vec![int(10_000)])?;
            let made = millis(made.elapsed());
            let digest =
                as_text(&call(instance, "jobs_digest", vec![jobs.clone()])?).unwrap_or_default();
            let mut runs = Vec::new();
            for _ in 0..5 {
                let started = Instant::now();
                let good = call(instance, "run_jobs", vec![jobs.clone()])?;
                runs.push(millis(started.elapsed()));
                if as_int(&good) != Some(10_000) {
                    return Ok((
                        false,
                        format!("{good} of 10,000 answers were a number or money"),
                    ));
                }
            }
            let first = runs[0];
            runs.sort_by(f64::total_cmp);
            let median = runs[runs.len() / 2];
            let same = digest == ROW12_DIGEST.trim();
            outputs.push(("row12_digest.txt", format!("{digest}\n")));
            Ok((
            same,
            format!(
                "10,000 evaluations in one invoke: first {first:.1} ms, median of 5 {median:.1} ms, best {:.1} ms \
                 (jobs made in {made:.0} ms, a separate invoke); answers digest {}; TOTAL_MS {median:.3}",
                runs[0],
                if same { "equals the Mac's".to_owned() } else { format!("{digest} differs from the Mac's {}", ROW12_DIGEST.trim()) }
            ),
        ))
        },
    );

    let native_functions = instance_ref.native_function_count();
    Report {
        rows,
        native_functions,
        outputs,
    }
}

fn json_string(text: &str) -> String {
    let mut out = String::from("\"");
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

pub fn report(report: &Report) -> String {
    let rows: Vec<String> = report
        .rows
        .iter()
        .map(|row| {
            format!(
                "{{\"id\":{},\"name\":{},\"pass\":{},\"detail\":{},\"ms\":{:.3}}}",
                row.id,
                json_string(row.name),
                row.pass,
                json_string(&row.detail),
                row.ms
            )
        })
        .collect();
    format!(
        "{{\"native_functions\":{},\"tzdb\":{},\"rows\":[{}]}}",
        report.native_functions,
        json_string(guion_runtime::stdlib_services::IANA_TZDB_VERSION),
        rows.join(",")
    )
}

fn path_from(pointer: *const c_char) -> Option<PathBuf> {
    if pointer.is_null() {
        return None;
    }
    // SAFETY: the caller passes a NUL-terminated string that outlives this call.
    let text = unsafe { CStr::from_ptr(pointer) };
    Some(PathBuf::from(text.to_str().ok()?))
}

/// Runs the smoke test. `bundle_dir` holds `smoke.gub`; `work_dir` is writable. Returns a JSON
/// report owned by the caller, to be released with `guion_smoke_free`.
///
/// # Safety
///
/// Both arguments are NUL-terminated UTF-8 paths, valid for the duration of the call.
#[no_mangle]
pub unsafe extern "C" fn guion_smoke_run(
    bundle_dir: *const c_char,
    work_dir: *const c_char,
) -> *mut c_char {
    let json = match (path_from(bundle_dir), path_from(work_dir)) {
        (Some(bundle), Some(work)) => report(&run(&bundle, &work)),
        _ => "{\"error\":\"bundle_dir and work_dir must be UTF-8 paths\"}".to_owned(),
    };
    CString::new(json).map_or(std::ptr::null_mut(), CString::into_raw)
}

/// Releases a report returned by `guion_smoke_run`.
///
/// # Safety
///
/// `report` is null or a pointer `guion_smoke_run` returned, not yet freed.
#[no_mangle]
pub unsafe extern "C" fn guion_smoke_free(report: *mut c_char) {
    if !report.is_null() {
        // SAFETY: it came from `CString::into_raw` in `guion_smoke_run`.
        drop(unsafe { CString::from_raw(report) });
    }
}
