//! Random loops that make and drop texts, JSON values, records, options, results, lists and
//! maps, with `continue`, `break`, errors part way and limits reached part way. Each program runs
//! with machine code on and off and must give the same output, error and trace, and stop the same
//! way at the allocation and instruction limits around the ones it needs.
//!
//! `VALUE_LOOPS_SEEDS` sets how many programs run.

#![cfg(feature = "jit")]

mod sort_support;

use sort_support::{build_artifact, policy, run_tier, with_allocation, with_steps, RunResult};

struct Random(u64);

impl Random {
    fn below(&mut self, bound: u64) -> u64 {
        // SplitMix64.
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        (z ^ (z >> 31)) % bound
    }
}

const PRELUDE: &str = "import \"std:json\"

record Item:
    name: Text
    count: Int

fn bump(counts: Map[Text, Int], key: Text) -> Map[Text, Int]:
    if map_has(counts, key):
        return map_set(counts, key, counts[key] + 1)
    return map_set(counts, key, 1)

fn half(n: Int) -> Result[Int, Text]:
    if n % 2 == 0:
        return Ok(n / / 2)
    return Err(\"odd \" + int_to_text(n))

fn quarter(n: Int) -> Result[Int, Text]:
    let once = half(n)?
    let twice = half(once)?
    return Ok(twice)

fn field_text(value: Json, name: Text) -> Text:
    let found = json_get_text_safe(value, name)
    if is_ok(found):
        return unwrap(found)
    return \"-\"

fn join(a: Text, b: Text) -> Text:
    return a + b

fn spun(n: Int) -> Text:
    var out = \"\"
    for i in range(0, n):
        set out = out + \"s\"
    return out

fn shape(i: Int) -> Text:
    let shapes = [\"{}\", \"[]\", \"[1,[2,[3]]]\", \"{\\\"b\\\":1,\\\"a\\\":{\\\"c\\\":[true,null]}}\", \"{\\\"a\\\":1,\\\"a\\\":2}\", \"123456789012345678901234567890\", \"-0\", \"[1.10,2e5,0.000000000000000000000001]\", \"\\\"e é \\\\n\\\"\", \"[1,\", \"{\\\"s\\\":\\\"a longer text that goes past the inline size of a number\\\"}\"]
    return shapes[i % len(shapes)]

fn size(counts: Map[Text, Int]) -> Text:
    var out = \"\"
    for name in counts:
        set out = out + name + \"=\" + int_to_text(counts[name]) + \";\"
    return out

";

const STATEMENTS: &[&str] = &[
    "set m = bump(m, key)",
    "set other = bump(m, key + \"o\")",
    "set other = m",
    "set held = list_push(held, m)",
    "set m = bump(held[len(held) - 1], \"h\")",
    "set text = key + \"-\" + int_to_text(i)",
    "set text = text + \".\"",
    "set names = list_push(names, key)",
    "set names = []",
    "let copy = names\n        set names = list_push(names, text)\n        set total = total + len(copy)",
    "set item = Item(key, i)",
    "set total = total + item.count",
    "set text = item.name",
    "let parsed = json_parse(line)\n        if is_ok(parsed):\n            set total = total + 1\n            set text = field_text(unwrap(parsed), \"s\")",
    "let parsed = json_parse(line)\n        if is_ok(parsed):\n            let n = json_get_int_safe(unwrap(parsed), \"a\")\n            if is_ok(n):\n                set total = total + unwrap(n)",
    "let parsed = json_parse(line)\n        if is_ok(parsed):\n            set doc = unwrap(parsed)",
    "set text = field_text(doc, \"s\")",
    "set maybe = Some(key)",
    "if is_some(maybe):\n            set text = unwrap(maybe)",
    "let number = text_parse_int(int_to_text(i) + \"\")\n        if is_ok(number):\n            set total = total + unwrap(number)",
    "let number = text_parse_int(key)\n        if not is_ok(number):\n            set total = total + 1",
    "let q = quarter(i)\n        if is_ok(q):\n            set total = total + unwrap(q)",
    "set total = total + len(text) + len(bytes_from_text(key))",
    "let read = json_parse(shape(i))\n        if is_ok(read):\n            set text = json_stringify(unwrap(read))",
    "let read = json_parse(shape(i + total))\n        if is_ok(read):\n            set doc = unwrap(read)",
    "set text = json_stringify(doc)",
    "let read = json_parse(shape(i))\n        if not is_ok(read):\n            set total = total + len(to_text(error(read)))",
    "let f = join\n        set text = f(spun(i), key)",
    "let f = join\n        set text = f(text, key)",
    "let f = join\n        set total = total + len(f(f(key, \"a\"), text))",
    "set m = bump(m, text)",
    "if map_has(m, key):\n            set total = total + m[key]",
    "if i % 5 == 2:\n            continue",
    "if i == stop:\n            break",
];

/// Statements that end the program with an error part way through the loop.
const FAILURES: &[&str] = &[
    "if i == stop:\n            set total = total + m[\"missing\"]",
    "if i == stop:\n            set total = total + unwrap(half(1))",
    "if i == stop:\n            set text = names[len(names)]",
    "if i == stop:\n            set total = total / / (i - stop)",
];

fn program(seed: u64) -> String {
    let mut random = Random(seed);
    let turns = 4 + random.below(30);
    let stop = random.below(turns + 4);
    let keys = 1 + random.below(6);
    let mut body = Vec::new();
    for _ in 0..2 + random.below(8) {
        body.push(STATEMENTS[random.below(STATEMENTS.len() as u64) as usize]);
    }
    if random.below(4) == 0 {
        let at = random.below(body.len() as u64 + 1) as usize;
        body.insert(at, FAILURES[random.below(FAILURES.len() as u64) as usize]);
    }
    let mut source = format!(
        "{PRELUDE}fn main() -> Int:
    var m: Map[Text, Int] = {{}}
    var other: Map[Text, Int] = {{}}
    var held: List[Map[Text, Int]] = [m]
    var names: List[Text] = []
    var text = \"\"
    var total = 0
    var item = Item(\"none\", 0)
    var maybe: Option[Text] = None
    var doc = json_null()
    let stop = {stop}
    var i = 0
    while i < {turns}:
        set i = i + 1
        let key = \"k\" + int_to_text(i % {keys})
        var line = \"{{\\\"a\\\": \" + int_to_text(i) + \", \\\"s\\\": \\\"\" + key + \"\\\"}}\"
        if i % 7 == 3:
            set line = \"[broken\"
"
    );
    // A statement that declares names goes in a block of its own, so it can repeat.
    for statement in body {
        source.push_str("        if i > 0:\n            ");
        source.push_str(&statement.replace('\n', "\n    "));
        source.push('\n');
    }
    source.push_str(
        "    print(total)
    print(text)
    print(size(m))
    print(size(other))
    print(len(held))
    print(len(names))
    print(item.name)
    return 0
",
    );
    source.replace("/ /", "//")
}

/// The smallest limit under which the interpreter gets `wanted`.
fn edge(source: &str, wanted: &RunResult, make: &dyn Fn(u64) -> guion_runtime::HostPolicy) -> u64 {
    let (mut low, mut high) = (0, 1u64 << 24);
    while low < high {
        let middle = (low + high) / 2;
        if run_tier(false, source, make(middle)).0 == *wanted {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

#[test]
fn random_value_loops_agree_with_the_interpreter() {
    let seeds: u64 = std::env::var("VALUE_LOOPS_SEEDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(40);
    guion_runtime::COMPILE_VALUE_BOUND_LOOPS.store(true, std::sync::atomic::Ordering::Relaxed);
    let (mut compiled, mut errors) = (0, 0);
    for seed in 0..seeds {
        let source = program(seed);
        if let Ok(folder) = std::env::var("VALUE_LOOPS_PRINT") {
            std::fs::write(format!("{folder}/seed{seed}.gu"), &source).unwrap();
        }
        let (machine, _) = run_tier(true, &source, policy());
        let (vm, _) = run_tier(false, &source, policy());
        assert_eq!(machine, vm, "seed {seed}\n{source}");
        errors += u64::from(vm.is_err());
        for (name, make) in [
            (
                "allocation",
                &with_allocation as &dyn Fn(u64) -> guion_runtime::HostPolicy,
            ),
            (
                "instruction",
                &with_steps as &dyn Fn(u64) -> guion_runtime::HostPolicy,
            ),
        ] {
            let needed = edge(&source, &vm, make);
            for limit in [
                needed,
                needed.saturating_sub(1),
                needed + 1,
                needed * 3 / 4,
                needed / 2,
                needed / 4,
            ] {
                assert_eq!(
                    run_tier(true, &source, make(limit)).0,
                    run_tier(false, &source, make(limit)).0,
                    "seed {seed}: {name} limit {limit} of {needed}\n{source}"
                );
            }
        }
        let mut instance = guion_runtime::Runtime::new()
            .load(build_artifact(&source), policy())
            .expect("loads");
        let _ = instance.invoke("main", vec![]);
        compiled += u64::from(
            instance
                .native_function_names()
                .iter()
                .any(|name| name == "main" || name.ends_with("::main")),
        );
    }
    println!(
        "value loops: {seeds} programs, {compiled} with main compiled, {errors} ending in an error"
    );
    assert!(compiled * 2 >= seeds, "{compiled} of {seeds} compiled");
}
