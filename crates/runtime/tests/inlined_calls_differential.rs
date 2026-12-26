//! Random programs whose loops call small functions, which the interpreter's register form
//! translates into their callers. The functions return maps, lists, texts, records, options and
//! results, fail part way, recurse, call each other, take function values and closures, and
//! read JSON. Each program runs in the register form and through the plain stack interpreter (a
//! profiled run, which takes every call through the frame loop) and must give the same output,
//! error and trace, and stop the same way at the allocation and instruction limits around the
//! ones it needs. Machine code must agree with both.
//!
//! `INLINED_CALLS_SEEDS` sets how many programs run.

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{policy, run_with, with_allocation, with_steps, RunResult};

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

record Row:
    number: Int
    value: Option[Json]
    note: Result[Text, Text]

fn row(n: Int, line: Text) -> Row:
    if n % 3 == 0:
        return Row(n, None, Err(\"no \" + int_to_text(n)))
    return Row(n, read(line), Ok(line))

fn bump(counts: Map[Text, Int], key: Text) -> Map[Text, Int]:
    if map_has(counts, key):
        return map_set(counts, key, counts[key] + 1)
    return map_set(counts, key, 1)

fn put(counts: Map[Text, Int], key: Text, n: Int) -> Map[Text, Int]:
    return map_set(counts, key, n)

fn put_twice(counts: Map[Text, Int], key: Text) -> Map[Text, Int]:
    let kept = counts
    let changed = map_set(counts, key, len(kept))
    return map_set(changed, key + \"2\", len(kept))

fn half(n: Int) -> Result[Int, Text]:
    if n % 2 == 0:
        return Ok(n / / 2)
    return Err(\"odd \" + int_to_text(n))

fn quarter(n: Int) -> Result[Int, Text]:
    let once = half(n)?
    let twice = half(once)?
    return Ok(twice)

fn divide(n: Int, by: Int) -> Int:
    return n / / by

fn checked(n: Int, stop: Int) -> Int:
    if n == stop:
        return divide(100, n - stop)
    return n + 1

fn strict(n: Int, stop: Int) -> Int:
    assert(n != stop)
    return n

fn field_text(value: Json, name: Text) -> Text:
    let found = json_get_text_safe(value, name)
    if is_ok(found):
        return unwrap(found)
    return \"-\"

fn field_int(value: Json, name: Text) -> Int:
    let found = json_get_int_safe(value, name)
    if is_ok(found):
        return unwrap(found)
    return 0 - 1

fn read(line: Text) -> Option[Json]:
    let parsed = json_parse(line)
    if is_ok(parsed):
        return Some(unwrap(parsed))
    return None

fn join(a: Text, b: Text) -> Text:
    return a + b

fn dotted(a: Text) -> Text:
    return a + \".\"

fn pushed(xs: List[Text], x: Text) -> List[Text]:
    return list_push(xs, x)

fn last(xs: List[Text]) -> Option[Text]:
    if len(xs) == 0:
        return None
    return Some(xs[len(xs) - 1])

fn made(name: Text, count: Int) -> Item:
    return Item(name, count)

fn renamed(item: Item, name: Text) -> Item:
    return Item(name, item.count + 1)

fn fact(n: Int) -> Int:
    if n < 2:
        return 1
    return n * fact(n - 1)

fn is_even(n: Int) -> Bool:
    if n == 0:
        return true
    return is_odd(n - 1)

fn is_odd(n: Int) -> Bool:
    if n == 0:
        return false
    return is_even(n - 1)

fn spun(n: Int) -> Text:
    var out = \"\"
    for i in range(0, n):
        set out = out + \"s\"
    return out

fn summed(n: Int) -> Int:
    var total = 0
    var i = 0
    while i < n:
        set total = total + i
        set i = i + 1
    return total

fn twice(f: fn(Int) -> Int, n: Int) -> Int:
    return f(f(n))

fn add_one(n: Int) -> Int:
    return n + 1

fn wrapped(n: Int) -> Int:
    return add_one(n)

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
    "set m = put(m, key, i)",
    "set other = put(m, text, total)",
    "set m = put_twice(m, key)",
    "set held = list_push(held, m)",
    "set m = bump(held[len(held) - 1], \"h\")",
    "set text = join(key, int_to_text(i))",
    "set text = join(text, key)",
    "set text = dotted(text)",
    "set names = pushed(names, key)",
    "let copy = names\n        set names = pushed(names, text)\n        set total = total + len(copy)",
    "set names = []",
    "let end = last(names)\n        if is_some(end):\n            set text = unwrap(end)",
    "set item = made(key, i)",
    "set item = renamed(item, text)",
    "set total = total + item.count",
    "let doc = read(line)\n        if is_some(doc):\n            set text = field_text(unwrap(doc), \"s\")",
    "let doc = read(line)\n        if is_some(doc):\n            set total = total + field_int(unwrap(doc), \"a\")",
    "let q = quarter(i)\n        if is_ok(q):\n            set total = total + unwrap(q)",
    "let h = half(i)\n        if not is_ok(h):\n            set text = error(h)",
    "set total = total + fact(i % 7)",
    "if is_even(i % 9):\n            set total = total + 1",
    "set text = spun(i % 5)",
    "set total = total + summed(i % 11)",
    "set total = total + twice(add_one, i)",
    "let k = i\n        set total = total + twice(fn(x: Int) -> Int: x + k, 1)",
    "let f = wrapped\n        set total = total + f(i)",
    "set total = wrapped(wrapped(total))",
    "set total = checked(total, 0 - 1)",
    "let r = row(i, line)\n        if is_some(r.value):\n            set text = field_text(unwrap(r.value), \"s\")",
    "let r = row(i, line)\n        if not is_some(r.value):\n            set total = total + r.number",
    "let r = row(i, line)\n        if is_ok(r.note):\n            set text = unwrap(r.note)",
    "let r = row(i, line)\n        if not is_ok(r.note):\n            set text = error(r.note)",
    "let r = row(i + 1, line)\n        let ok = is_ok(r.note)\n        let some = is_some(r.value)\n        if ok and some:\n            set total = total + 1",
    "set text = int_to_text(0 - total)",
    "set text = int_to_text(total * 1000000007 * 1000000007 * 1000000007)",
    "let doc = read(line)\n        if is_some(doc):\n            set total = total + field_int(unwrap(doc), \"zz\") + field_int(unwrap(doc), \"s\")",
    "let doc = read(line)\n        if is_some(doc):\n            set text = field_text(unwrap(doc), \"a\") + field_text(unwrap(doc), \"zz\")",
    "if i % 5 == 2:\n            continue",
    "if i == stop:\n            break",
];

/// Statements that end the program with an error raised inside a called function.
const FAILURES: &[&str] = &[
    "set total = total + checked(i, stop)",
    "set total = total + strict(i, stop)",
    "if i == stop:\n            set total = total + unwrap(half(1))",
    "if i == stop:\n            set total = total + m[\"missing\"]",
    "if i == stop:\n            set text = unwrap(last(pushed([], key))) + unwrap(last([]))",
    "if i == stop:\n            set text = field_text(unwrap(row(3, line).value), \"s\")",
    "if i == stop:\n            set text = unwrap(row(3, line).note)",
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

/// The register form, with small callees translated into their callers.
fn registers(source: &str, policy: HostPolicy) -> RunResult {
    run_with(Runtime::vm_only(), source, policy).0
}

/// The plain stack interpreter, every call a frame of its own.
fn stack(source: &str, policy: HostPolicy) -> RunResult {
    run_with(
        Runtime::vm_only().with_sampled_runtime_profile(),
        source,
        policy,
    )
    .0
}

/// The smallest limit under which the stack interpreter gets `wanted`.
fn edge(source: &str, wanted: &RunResult, make: &dyn Fn(u64) -> HostPolicy) -> u64 {
    let (mut low, mut high) = (0, 1u64 << 24);
    while low < high {
        let middle = (low + high) / 2;
        if stack(source, make(middle)) == *wanted {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

#[test]
fn random_programs_with_inlined_calls_agree_with_the_stack_interpreter() {
    let seeds: u64 = std::env::var("INLINED_CALLS_SEEDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(60);
    let (mut inlined, mut left, mut errors) = (0, 0, 0);
    for seed in 0..seeds {
        let source = program(seed);
        if let Ok(folder) = std::env::var("INLINED_CALLS_PRINT") {
            std::fs::write(format!("{folder}/seed{seed}.gu"), &source).unwrap();
        }
        let before = guion_vm_core::inlined_call_counts();
        let fast = registers(&source, policy());
        let after = guion_vm_core::inlined_call_counts();
        let plain = stack(&source, policy());
        assert_eq!(fast, plain, "seed {seed}\n{source}");
        let machine = run_with(Runtime::new(), &source, policy()).0;
        assert_eq!(machine, plain, "seed {seed}: machine code\n{source}");
        inlined += u64::from(after.0 > before.0);
        left += u64::from(after.1 > before.1);
        errors += u64::from(plain.is_err());
        for (name, make) in [
            ("allocation", &with_allocation as &dyn Fn(u64) -> HostPolicy),
            ("instruction", &with_steps as &dyn Fn(u64) -> HostPolicy),
        ] {
            let needed = edge(&source, &plain, make);
            // The register form needs exactly what the stack interpreter needs.
            assert_eq!(
                registers(&source, make(needed)),
                plain,
                "seed {seed}: {name} limit {needed} is enough\n{source}"
            );
            for limit in [
                needed.saturating_sub(1),
                needed + 1,
                needed * 7 / 8,
                needed * 3 / 4,
                needed / 2,
                needed / 3,
                needed / 4,
                needed / 16,
            ] {
                assert_eq!(
                    registers(&source, make(limit)),
                    stack(&source, make(limit)),
                    "seed {seed}: {name} limit {limit} of {needed}\n{source}"
                );
            }
        }
    }
    println!(
        "inlined calls: {seeds} programs, {inlined} ran calls inlined, {left} left an inlined \
         call for a frame, {errors} ending in an error"
    );
    // The counts are kept only with debug assertions.
    if cfg!(debug_assertions) {
        assert!(inlined * 10 >= seeds * 9, "{inlined} of {seeds} inlined");
        assert!(left * 4 >= seeds, "{left} of {seeds} left an inlined call");
    }
}
