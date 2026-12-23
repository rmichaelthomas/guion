//! Functions of thousands of statements. They compile in time in proportion to their length, and
//! give what the interpreter gives, whichever of their statements is the one that fails.

use guion_compiler::compile;
use guion_runtime::{HostPolicy, Runtime};
use std::fmt::Write;
use std::time::Instant;

/// What a program printed, or its error's code, message and places.
type Outcome = Result<String, String>;

fn run(source: &str, native: bool, name: &str) -> Outcome {
    let artifact = compile("long.gu", source).unwrap_or_else(|error| panic!("{error:?}"));
    let runtime = if native {
        Runtime::new()
    } else {
        Runtime::vm_only()
    };
    let mut instance = runtime
        .load(
            artifact,
            HostPolicy {
                call_depth_limit: 1_000,
                ..HostPolicy::default()
            },
        )
        .expect("loads");
    let result = instance.invoke("main", vec![]);
    if native {
        assert!(
            instance
                .native_function_names()
                .contains(&"work".to_owned()),
            "{name}: work is not machine code: {}",
            instance.native_compile_profile()
        );
    }
    match result {
        Ok(_) => Ok(instance.take_output()),
        Err(error) => Err(format!("{error:?}")),
    }
}

fn agree(name: &str, source: &str) -> Outcome {
    let native = run(source, true, name);
    assert_eq!(native, run(source, false, name), "{name}");
    native
}

/// `count` statements over a few variables, of the kinds that check something: an operation that
/// may overflow, a division, an index, a call, a number that may be infinite.
fn body(kind: &str, count: usize) -> String {
    // Machine code has bounds on locals times instructions and on what is live where jumps meet,
    // which these kinds meet first.
    let count = match kind {
        "locals" | "loops" => count / 15,
        _ => count,
    };
    let mut out = String::new();
    for at in 0..count {
        let k = at % 7 + 1;
        let line = match (kind, at % 5) {
            ("straight", _) => format!("set x = x + {k}"),
            ("branches", 0) => format!(
                "if x % {} == 0:\n        set y = y + {k}\n    else:\n        set x = x + 1",
                k + 1
            ),
            ("branches", _) => format!("set x = x + {k}"),
            ("locals", _) => format!("let v{at} = x + {k}\n    set x = v{at} - y % 3"),
            ("loops", 0) => format!("for i{at} in range(3):\n        set x = x + i{at} * {k}"),
            ("loops", _) => format!("set y = (y + x + {k}) % 1000"),
            ("calls", 0) => format!("set x = step(x, {k})"),
            ("calls", _) => format!("set y = y + {k}"),
            ("floats", 0) => format!("set f = f * 1.0001 + {k}.5"),
            ("floats", _) => format!("set f = f + {k}.25"),
            ("lists", 0) => format!("set xs[{k}] = xs[{}] + 1", k - 1),
            ("lists", 1) => "set x = x + xs[y % 8]".to_owned(),
            ("lists", _) => format!("set y = y + {k}"),
            _ => unreachable!(),
        };
        writeln!(out, "    {line}").unwrap();
    }
    out
}

fn program(kind: &str, count: usize, last: &str, argument: &str) -> String {
    format!(
        "fn step(x: Int, k: Int) -> Int:
    return x * 3 % 1009 + k

fn work(start: Int) -> Int:
    var x = start
    var y = 1
    var f = 1.0
    var xs = [1, 2, 3, 4, 5, 6, 7, 8]
{}{last}    print(f)
    return x + y + xs[3]

fn main() -> Int:
    print(work({argument}))
    return 0
",
        body(kind, count)
    )
}

const KINDS: [&str; 7] = [
    "straight", "branches", "locals", "loops", "calls", "floats", "lists",
];

#[test]
fn long_functions_give_what_the_interpreter_gives() {
    for kind in KINDS {
        for count in [60, 3_000] {
            let name = format!("{kind} of {count}");
            assert!(
                agree(&name, &program(kind, count, "", "5")).is_ok(),
                "{name}"
            );
        }
    }
}

#[test]
fn an_error_in_a_long_function_is_the_interpreters() {
    let largest = "9223372036854775800";
    for (kind, last, argument, code) in [
        // Big integers take over where machine code stops, with the values it had.
        ("straight", "", largest, None),
        ("locals", "", largest, None),
        (
            "branches",
            "    set y = x // (y - y)\n",
            "5",
            Some("R_DIV_ZERO"),
        ),
        ("lists", "    set x = xs[x]\n", "50", Some("R_INDEX_BOUNDS")),
        ("floats", "    set f = f / (f - f)\n", "5", Some("R_")),
        ("calls", "    set x = x % (y - y)\n", "5", Some("R_")),
    ] {
        for count in [60, 3_000] {
            let name = format!("{kind} of {count} with {last:?}");
            let outcome = agree(&name, &program(kind, count, last, argument));
            match code {
                Some(code) => assert!(
                    outcome.as_ref().is_err_and(|error| error.contains(code)),
                    "{name}: {outcome:?}"
                ),
                None => assert!(outcome.is_ok(), "{name}: {outcome:?}"),
            }
        }
    }
}

#[test]
fn a_long_function_that_calls_itself_stops_where_the_interpreter_does() {
    let deep = |count: usize, depth: usize| {
        format!(
            "fn work(n: Int) -> Int:
    var x = n
    var y = 1
    var f = 1.0
    var xs = [1, 2, 3, 4, 5, 6, 7, 8]
{}    if n == 0:
        return x + y
    return work(n - 1) + x % 5

fn main() -> Int:
    print(work({depth}))
    return 0
",
            body("straight", count)
        )
    };
    for (count, depth) in [(40, 200), (2_000, 200), (2_000, 5_000)] {
        let name = format!("{count} statements, {depth} deep");
        let outcome = agree(&name, &deep(count, depth));
        assert_eq!(outcome.is_ok(), depth == 200, "{name}: {outcome:?}");
    }
}

/// Four times the statements take about four times as long to compile. The times are the best of
/// three, and the bound leaves room for a busy machine: what this guards against took sixteen.
#[test]
fn compile_time_grows_in_proportion_to_the_length() {
    let nanoseconds = |name: &str, source: &str| {
        let artifact = compile("long.gu", source).expect("compiles");
        (0..3)
            .map(|_| {
                let mut instance = Runtime::new()
                    .load(artifact.clone(), HostPolicy::default())
                    .expect("loads");
                let started = Instant::now();
                instance.invoke("main", vec![]).expect("runs");
                let taken = started.elapsed().as_nanos();
                assert!(
                    instance
                        .native_function_names()
                        .contains(&"work".to_owned()),
                    "{name} is not machine code: {}",
                    instance.native_compile_profile()
                );
                taken
            })
            .min()
            .unwrap()
    };
    let grows = |name: &str, counts: [usize; 2], source: &dyn Fn(usize) -> String| {
        let [short, long] = counts.map(|count| nanoseconds(name, &source(count)));
        assert!(
            long < short * 9,
            "{name}: {} statements {short} ns, {} statements {long} ns",
            counts[0],
            counts[1]
        );
    };
    for kind in ["straight", "branches", "calls", "floats", "lists"] {
        grows(kind, [1_500, 6_000], &|count| program(kind, count, "", "5"));
    }
    grows("one variable", [5_000, 20_000], &|count| {
        format!(
            "fn work(start: Int) -> Int:
    var x = start
{}    return x

fn main() -> Int:
    return work(1) - work(1)
",
            "    set x = x + 1\n".repeat(count)
        )
    });
}
