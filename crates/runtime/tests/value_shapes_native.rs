//! The shapes of the `std:mime` parse loops run as machine code: a list of `Bytes` or of records
//! that is pushed to and joined, a record or `Result` returned around a list made here, a record
//! carried across a loop that lets go of what it leaves behind, `map_get`, `bytes_from_ints`,
//! `list_concat` of records and the regex operations that answer with text. Every program runs
//! with machine code on and off and must agree on output, error, trace, and the smallest
//! instruction and allocation limits.

#![cfg(feature = "jit")]

mod sort_support;

use sort_support::{build_artifact, policy, same_tiers};

/// Loops whose work is value bridges are left to the interpreter, which is faster at them. These
/// tests compare the machine code for them all the same.
fn compile_value_bound_loops() {
    guion_runtime::COMPILE_VALUE_BOUND_LOOPS.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// The output of `source` in both tiers; every function of `names` must have run as machine
/// code, and a loop safepoint must have retired handles where `reclaims`.
fn check(label: &str, source: &str, names: &[&str], reclaims: bool) -> String {
    compile_value_bound_loops();
    let mut instance = guion_runtime::Runtime::new()
        .load(build_artifact(source), policy())
        .expect("loads");
    let before = guion_runtime::native_safepoint_reclamations();
    let ran = instance.invoke("main", vec![]);
    let reclaimed = guion_runtime::native_safepoint_reclamations() - before;
    // A shape that has machine code and leaves it at run time is not running there. (The
    // instruction that raises an error is the interpreter's to run.)
    assert!(
        ran.is_err() || instance.native_deoptimizations() == 0,
        "{label}: machine code gave up: {:?}",
        instance.native_deoptimization_sites()
    );
    let compiled = instance.native_function_names();
    for name in names {
        assert!(
            compiled
                .iter()
                .any(|compiled| compiled == name || compiled.ends_with(&format!("::{name}"))),
            "{label}: {name} has no machine code; compiled: {compiled:?}"
        );
    }
    if reclaims {
        assert!(reclaimed > 0, "{label}: no safepoint retired a handle");
    }
    same_tiers(label, source, true).unwrap_or_else(|error| error)
}

#[test]
fn a_list_of_bytes_is_pushed_to_and_joined() {
    let source = "fn looped(n: Int) -> Int:
    var pieces: List[Bytes] = []
    var i = 0
    while i < n:
        set pieces = list_push(pieces, bytes_from_text(\"--\" + int_to_text(i)))
        set i = i + 1
    return len(bytes_join(pieces))

fn once(n: Int) -> Int:
    var pieces: List[Bytes] = []
    set pieces = list_push(pieces, bytes_from_text(\"--\" + int_to_text(n)))
    return len(pieces) + len(bytes_join(pieces))

fn literal(n: Int) -> Int:
    let pieces = [bytes_from_text(\"--\" + int_to_text(n)), bytes_from_text(\"!\")]
    return len(bytes_join(pieces))

fn tail_return(words: List[Text]) -> Int:
    var out: List[Bytes] = []
    var at = 0
    while at < len(words):
        if at + 1 < len(words):
            set out = list_push(out, bytes_from_text(words[at] + \"-\"))
            set at = at + 1
            continue
        set out = list_push(out, bytes_from_text(words[at]))
        return len(bytes_join(out))
    return 0 - 1

fn main() -> Int:
    print(looped(40))
    print(looped(0))
    print(once(3))
    print(literal(12))
    print(tail_return([\"a\", \"bb\", \"ccc\"]))
    print(tail_return([]))
    return 0
";
    assert_eq!(
        check(
            "bytes",
            source,
            &["looped", "once", "literal", "tail_return"],
            false
        ),
        "150\n0\n4\n5\n8\n-1\n"
    );
}

#[test]
fn a_long_loop_over_a_list_of_bytes_lets_go_of_what_it_leaves() {
    let source = "fn looped(n: Int) -> Int:
    var pieces: List[Bytes] = []
    var total = 0
    var i = 0
    while i < n:
        set pieces = list_push(pieces, bytes_from_text(\"--\" + int_to_text(i)))
        if len(pieces) == 50:
            set total = total + len(bytes_join(pieces))
            set pieces = []
        set i = i + 1
    return total + len(pieces)

fn main() -> Int:
    print(looped(30000))
    return 0
";
    assert_eq!(check("bytes-long", source, &["looped"], true), "198890\n");
}

#[test]
fn a_record_or_result_is_returned_around_a_list_made_here() {
    let source = "record Tok:
    kind: Text
    text: Text
    space: Bool

record Toks:
    tokens: List[Tok]
    ok: Bool

record Ints:
    items: List[Int]
    ok: Bool

record Texts:
    items: List[Text]
    ok: Bool

fn once(value: Text) -> Toks:
    var tokens: List[Tok] = []
    set tokens = list_push(tokens, Tok(\"atom\", value, true))
    return Toks(tokens, true)

fn tokens(n: Int) -> Toks:
    var tokens: List[Tok] = []
    var i = 0
    while i < n:
        set tokens = list_push(tokens, Tok(\"atom\", int_to_text(i), i % 2 == 0))
        set i = i + 1
    return Toks(tokens, n > 2)

fn ints(n: Int) -> Ints:
    var xs: List[Int] = []
    var i = 0
    while i < n:
        set xs = list_push(xs, i)
        set i = i + 1
    return Ints(xs, true)

fn texts(n: Int) -> Result[Texts, Text]:
    var xs: List[Text] = []
    var i = 0
    while i < n:
        if i == 7:
            return Err(\"too many: \" + int_to_text(len(xs)))
        set xs = list_push(xs, int_to_text(i))
        set i = i + 1
    return Ok(Texts(xs, true))

fn some(n: Int) -> Option[Ints]:
    var xs: List[Int] = []
    for i in range(n):
        set xs = list_push(xs, i * i)
    return Some(Ints(xs, false))

fn okay(n: Int) -> Result[Ints, Text]:
    var xs: List[Int] = []
    for i in range(n):
        set xs = list_push(xs, i * i)
    if n > 100:
        return Err(\"big\")
    return Ok(Ints(xs, false))

fn some_texts(n: Int) -> Option[Texts]:
    var xs: List[Text] = []
    for i in range(n):
        set xs = list_push(xs, int_to_text(i))
    return Some(Texts(xs, false))

fn show(found: Result[Texts, Text]) -> Text:
    match found:
        Ok(texts):
            var out = \"\"
            for item in texts.items:
                set out = out + item
            return out
        Err(problem):
            return problem

fn main() -> Int:
    print(len(once(\"a\").tokens))
    let made = tokens(5)
    print(made.tokens[4].text + made.tokens[3].kind)
    print(made.ok)
    print(len(ints(9).items))
    print(show(texts(5)))
    print(show(texts(9)))
    print(len(unwrap(some(4)).items))
    print(len(unwrap(okay(5)).items))
    print(len(unwrap(some_texts(6)).items))
    return 0
";
    assert_eq!(
        check(
            "returned",
            source,
            &[
                "once",
                "tokens",
                "ints",
                "texts",
                "some",
                "okay",
                "some_texts"
            ],
            false
        ),
        "1\n4atom\ntrue\n9\n01234\ntoo many: 7\n4\n5\n6\n"
    );
}

#[test]
fn a_record_is_carried_across_a_loop_that_lets_go_of_what_it_leaves() {
    let source = "record Limits:
    max: Int
    step: Int

record Bounds:
    found: Bool
    starts: List[Int]
    ends: List[Int]

fn scalars(limits: Limits, n: Int) -> Result[Int, Text]:
    var total = 0
    var i = 0
    while i < n:
        let piece = int_to_text(i) + \"-\" + int_to_text(limits.step)
        set total = total + len(piece)
        if total > limits.max:
            return Err(\"max \" + int_to_text(limits.max) + \" at \" + int_to_text(i))
        set i = i + limits.step
    return Ok(total)

fn made_here(n: Int) -> Int:
    let limits = Limits(n * 20, 1)
    var total = 0
    var i = 0
    while i < n:
        set total = total + len(int_to_text(i) + \"-\") % limits.max
        set i = i + limits.step
    return total

fn pick(n: Int) -> Limits:
    return Limits(n * 20, 1 + n % 2)

fn from_call(n: Int) -> Int:
    let limits = pick(n)
    var total = 0
    var i = 0
    while i < n:
        set total = total + len(int_to_text(i) + \"-\") % limits.max
        set i = i + limits.step
    return total

fn from_list(n: Int) -> Int:
    var table: List[Limits] = []
    set table = list_push(table, Limits(n * 20, 1))
    set table = list_push(table, Limits(n * 30, 2))
    let limits = table[1]
    var total = 0
    var i = 0
    while i < n:
        set total = total + len(int_to_text(i) + \"-\") % limits.max
        set i = i + limits.step
    return total + len(table)

fn made_bounds(n: Int) -> Int:
    var starts: List[Int] = []
    var ends: List[Int] = []
    for k in range(4):
        set starts = list_push(starts, k)
        set ends = list_push(ends, k * k * 50)
    return with_lists(Bounds(n > 0, starts, ends), n)

fn held_bounds(n: Int) -> Int:
    let bounds = Bounds(n > 0, list_range(0, 4), list_range(10, 14))
    var total = 0
    var i = 0
    while i < n:
        let at = i % len(bounds.starts)
        set total = total + len(int_to_text(bounds.ends[at] * i - bounds.starts[at]) + \"!\")
        set i = i + 1
    return total

fn with_lists(bounds: Bounds, n: Int) -> Int:
    var total = 0
    var i = 0
    while i < n:
        let at = i % len(bounds.starts)
        set total = total + len(int_to_text(bounds.ends[at] - bounds.starts[at]) + \"!\")
        set i = i + 1
    if bounds.found:
        return total
    return 0 - total

fn show(found: Result[Int, Text]) -> Text:
    match found:
        Ok(total):
            return int_to_text(total)
        Err(problem):
            return problem

fn main() -> Int:
    print(show(scalars(Limits(10000000, 1), 9000)))
    print(show(scalars(Limits(5000, 3), 9000)))
    print(made_here(9000))
    print(with_lists(Bounds(true, [1, 20, 300], [5, 2000, 90000]), 9000))
    print(from_call(9000))
    print(from_list(9000))
    print(made_bounds(9000))
    print(held_bounds(9000))
    return 0
";
    assert_eq!(
        check(
            "carried",
            source,
            &[
                "scalars",
                "made_here",
                "with_lists",
                "from_call",
                "from_list",
                "held_bounds"
            ],
            true
        ),
        "52890\nmax 5000 at 2685\n43890\n39000\n43890\n21947\n29250\n53517\n"
    );
}

#[test]
fn map_get_answers_an_option_in_a_loop() {
    let source = "fn texts(m: Map[Text, Text], keys: List[Text]) -> Int:
    var found = 0
    for key in keys:
        let got = map_get(m, key)
        if is_some(got):
            set found = found + len(unwrap(got))
    return found

fn ints(m: Map[Text, Int], keys: List[Text]) -> Int:
    var total = 0
    for key in keys:
        match map_get(m, key):
            Some(n):
                set total = total + n
            None:
                set total = total - 1
    return total

fn main() -> Int:
    var m: Map[Text, Text] = {}
    set m[\"a\"] = \"alpha\"
    set m[\"b\"] = \"be\"
    var n: Map[Text, Int] = {}
    set n[\"a\"] = 5
    set n[\"z\"] = 70
    let keys = [\"a\", \"q\", \"b\", \"z\", \"a\"]
    print(texts(m, keys))
    print(ints(n, keys))
    return 0
";
    assert_eq!(
        check("map_get", source, &["texts", "ints"], false),
        "12\n78\n"
    );
}

#[test]
fn a_push_that_copies_a_list_of_records_hands_back_the_copy() {
    let source = "record Header:
    name: Text
    value: Text

record Head:
    headers: List[Header]
    count: Int

fn add_header(headers: List[Header], name: Text, max: Int) -> Result[Head, Text]:
    if len(headers) >= max:
        return Err(\"max_headers \" + int_to_text(max))
    return Ok(Head(list_push(headers, Header(name, name + \"!\")), len(headers) + 1))

fn head(names: List[Text], max: Int) -> Result[Head, Text]:
    var headers: List[Header] = []
    for name in names:
        match add_header(headers, name, max):
            Ok(step):
                set headers = step.headers
            Err(problem):
                return Err(problem)
    return Ok(Head(headers, len(headers)))

fn kept(names: List[Text]) -> Int:
    var first: List[Header] = [Header(\"x\", \"y\")]
    let second = list_push(first, Header(\"z\", \"w\"))
    var blobs: List[Bytes] = [bytes_from_text(\"one\")]
    let more = list_push(blobs, bytes_from_text(\"three\"))
    return len(first) * 1000 + len(second) * 100 + len(blobs) * 10 + len(bytes_join(more))

fn show(names: List[Text], max: Int) -> Text:
    match head(names, max):
        Ok(found):
            var out = int_to_text(found.count)
            for header in found.headers:
                set out = out + \" \" + header.name + \"=\" + header.value
            return out
        Err(problem):
            return problem

fn main() -> Int:
    print(show([\"a\", \"b\", \"c\"], 9))
    print(show([\"a\", \"b\", \"c\"], 2))
    print(show([], 2))
    print(kept([]))
    return 0
";
    assert_eq!(
        check(
            "copied-push",
            source,
            &["add_header", "head", "kept"],
            false
        ),
        "3 a=a! b=b! c=c!\nmax_headers 2\n0\n1218\n"
    );
}

#[test]
fn two_lists_of_records_are_joined() {
    let source = "record Task:
    start: Int
    name: Text

fn walked(n: Int) -> Int:
    var tasks: List[Task] = [Task(0, \"root\")]
    var seen = 0
    while len(tasks) > 0:
        let task = tasks[len(tasks) - 1]
        set tasks = list_slice(tasks, 0, len(tasks) - 1)
        set seen = seen + task.start + len(task.name)
        var children: List[Task] = []
        if task.start < n:
            var at = 2
            while at > 0:
                set children = list_push(children, Task(task.start + at, task.name + \".\"))
                set at = at - 1
        set tasks = list_concat(tasks, children)
    return seen

fn empties(n: Int) -> Int:
    var left: List[Task] = []
    var right: List[Task] = []
    let none = list_concat(left, right)
    set right = list_push(right, Task(n, \"r\"))
    let one = list_concat(left, right)
    let two = list_concat(one, right)
    return len(none) * 100 + len(one) * 10 + len(two) + two[1].start

fn main() -> Int:
    print(walked(6))
    print(empties(7))
    return 0
";
    assert_eq!(
        check("concat", source, &["walked", "empties"], false),
        "524\n19\n"
    );
}

#[test]
fn bytes_from_ints_and_a_regex_replace_run_in_a_loop() {
    let source = "import \"std:regex\"
import \"std:text\"

fn sanitize(raw: Text) -> Text:
    let codes = bytes_to_ints(bytes_from_text(raw))
    var kept: List[Int] = []
    for code in codes:
        if code == 92:
            set kept = list_push(kept, 47)
        else if code >= 32 and code != 127:
            set kept = list_push(kept, code)
    return int_to_text(len(bytes_from_ints(kept))) + \"/\" + int_to_text(len(codes))

fn out_of_range(n: Int) -> Int:
    var codes: List[Int] = []
    for i in range(n):
        set codes = list_push(codes, i * 100)
    return len(bytes_from_ints(codes))

fn cleaned(pieces: List[Text]) -> Int:
    var kept: List[Text] = []
    for piece in pieces:
        set kept = list_push(kept, unwrap(regex_replace(\"[^a-z]\", piece, \"\")))
    return len(text_join(kept, \"\"))

fn main() -> Int:
    print(sanitize(\"a\\\\b\\tc\"))
    print(sanitize(\"\"))
    print(cleaned([\"a-b\", \"c d!\", \"??\"]))
    print(out_of_range(2))
    PAST
    return 0
";
    // The run that ends well stays in machine code (`check` asserts it); the one that ends in
    // the error fails as the interpreter does at every limit.
    assert_eq!(
        check(
            "ints-regex",
            &source.replace("    PAST\n", ""),
            &["sanitize", "cleaned", "out_of_range"],
            false
        ),
        "4/5\n0/0\n4\n2\n"
    );
    assert_eq!(
        check(
            "ints-regex, out of range",
            &source.replace("PAST", "print(out_of_range(4))"),
            &["sanitize", "cleaned"],
            false
        ),
        "R_BYTE_RANGE: bytes_from_ints items must be between 0 and 255"
    );
}

#[test]
fn a_text_list_read_from_a_field_in_a_loop_is_one_list() {
    let source = "record Coded:
    name: Text
    dictionary: List[Text]
    count: Int

fn compacted(column: Coded, skip: Int) -> Coded:
    var kept: List[Text] = []
    var at = 0
    while at < len(column.dictionary):
        if at % skip != 0:
            set kept = list_push(kept, column.dictionary[at])
        set at = at + 1
    if len(kept) == 0:
        set kept = [\"\"]
    return Coded(column.name, kept, len(kept))

fn updated(column: Coded) -> Int:
    var first = column.dictionary
    let second = column.dictionary
    set first = list_push(first, \"more\")
    set first[0] = \"changed\"
    return len(first) * 100 + len(second) * 10 + len(column.dictionary[0]) + len(first[0])

fn made(n: Int) -> Coded:
    var words: List[Text] = []
    for i in range(n):
        set words = list_push(words, \"w\" + int_to_text(i))
    return Coded(\"c\", words, n)

fn main() -> Int:
    let column = made(400)
    let small = compacted(column, 3)
    print(small.count)
    print(small.dictionary[5])
    print(len(compacted(made(1), 1).dictionary))
    print(updated(made(3)))
    return 0
";
    assert_eq!(
        check("field-list", source, &["compacted", "made"], false),
        "266\nw8\n1\n439\n"
    );
}
