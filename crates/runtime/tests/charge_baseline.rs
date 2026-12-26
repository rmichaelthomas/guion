//! What fixed programs are charged, pinned. Each program's least `allocation_limit_bytes` is the
//! most it holds charged at once, so a change that keeps these numbers has kept the charges of
//! parsing and editing JSON, of reading fields, of calls to small functions and of the locals a
//! call lets go. The numbers were taken on the commit before JSON objects got their small form,
//! object keys became shared texts and the register form began to run small calls in place.
//!
//! `CHARGE_BASELINE_PRINT=1` prints the table instead of checking it.

mod sort_support;

use guion_runtime::{HostPolicy, Runtime};
use sort_support::{policy, run_with, with_allocation, RunResult};

const PRELUDE: &str = "import \"std:json\"
import \"std:encoding\"
import \"std:xml\"

record Row:
    number: Int
    value: Option[Json]
    note: Result[Text, Text]

fn bump(counts: Map[Text, Int], key: Text) -> Map[Text, Int]:
    if map_has(counts, key):
        return map_set(counts, key, counts[key] + 1)
    return map_set(counts, key, 1)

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

fn row(n: Int, line: Text) -> Row:
    if n % 3 == 0:
        return Row(n, None, Err(\"no \" + int_to_text(n)))
    return Row(n, read(line), Ok(line))

fn pushed(xs: List[Text], x: Text) -> List[Text]:
    return list_push(xs, x)

fn feed() -> Bytes:
    var out = \"<sheet>\"
    var i = 0
    while i < 60:
        set out = out + \"<row r=\\\"\" + int_to_text(i) + \"\\\"><c t=\\\"n\\\">\" + int_to_text(i * 3) + \"</c></row>\"
        set i = i + 1
    return encoding_utf8_encode(out + \"</sheet>\")

fn kind_of(reader: XmlReader) -> Text:
    let step = xml_next(reader)
    if is_ok(step):
        return unwrap(step).kind
    return \"failed\"

fn maybe_int(n: Int) -> Option[Int]:
    if n % 4 == 0:
        return None
    return Some(n * 1000003)

fn maybe_flag(n: Int) -> Option[Bool]:
    if n % 5 == 0:
        return None
    return Some(n % 2 == 0)

fn maybe_float(n: Int) -> Option[Float64]:
    if n % 7 == 0:
        return None
    return Some(int_to_float(n) * 0.5)

fn checked(n: Int) -> Result[Int, Int]:
    if n % 3 == 0:
        return Err(0 - n)
    return Ok(n + 1)

fn checked_unit(n: Int) -> Result[Bool, Bool]:
    if n % 6 == 0:
        return Err(n % 4 == 0)
    return Ok(n % 2 == 1)

fn maybe_text(n: Int) -> Option[Text]:
    if n % 4 == 1:
        return None
    return Some(\"t\" + int_to_text(n))

fn maybe_row(n: Int, line: Text) -> Result[Row, Text]:
    if n % 5 == 2:
        return Err(\"bad \" + int_to_text(n))
    return Ok(row(n, line))

fn twice(n: Int) -> Option[Option[Int]]:
    if n % 3 == 0:
        return None
    if n % 3 == 1:
        return Some(None)
    return Some(Some(n))

fn wide(n: Int) -> Text:
    var text = \"{\"
    var i = 0
    while i < n:
        if i > 0:
            set text = text + \",\"
        set text = text + \"\\\"key\" + int_to_text((i * 7) % n) + \"\\\":\" + int_to_text(i)
        set i = i + 1
    return text + \"}\"
";

/// The programs, by name.
const PROGRAMS: &[(&str, &str)] = &[
    (
        "lines",
        "fn main() -> Int:
    var by_class: Map[Text, Int] = {}
    var by_path: Map[Text, Int] = {}
    var total = 0
    var i = 0
    while i < 300:
        let line = \"{\\\"ts\\\": \\\"t\" + int_to_text(i) + \"\\\", \\\"status\\\": \" + int_to_text(200 + (i % 4) * 100) + \", \\\"path\\\": \\\"/p\" + int_to_text(i % 11) + \"\\\", \\\"ms\\\": \" + int_to_text(i) + \"}\"
        let doc = read(line)
        if is_some(doc):
            let status = field_int(unwrap(doc), \"status\")
            set total = total + status
            set by_class = bump(by_class, int_to_text(status / / 100) + \"xx\")
            set by_path = bump(by_path, field_text(unwrap(doc), \"path\"))
        set i = i + 1
    print(total)
    print(len(by_class))
    print(len(by_path))
    return 0
",
    ),
    (
        "wide objects",
        "fn main() -> Int:
    var seen = 0
    var kept: List[Json] = []
    for n in [0, 1, 2, 5, 15, 16, 17, 18, 40, 200]:
        let parsed = json_parse(wide(n))
        if is_ok(parsed):
            let doc = unwrap(parsed)
            set kept = list_push(kept, doc)
            let keys = json_keys(doc)
            if is_ok(keys):
                set seen = seen + len(unwrap(keys))
            let ordered = json_keys_ordered(doc)
            if is_ok(ordered):
                set seen = seen + len(unwrap(ordered))
            print(len(json_stringify(doc)))
    print(seen)
    print(len(kept))
    return 0
",
    ),
    (
        "nested",
        "fn main() -> Int:
    var total = 0
    var i = 0
    while i < 40:
        let text = \"{\\\"a\\\": [1, 2, {\\\"b\\\": \\\"x\" + int_to_text(i) + \"\\\", \\\"c\\\": [true, null, 1.5]}], \\\"d\\\": {\\\"e\\\": {\\\"f\\\": \" + int_to_text(i) + \"}}, \\\"a long key that is not remembered because it is long\\\": 1}\"
        let parsed = json_parse(text)
        if is_ok(parsed):
            let doc = unwrap(parsed)
            let inner = json_get_safe(doc, \"d\")
            if is_ok(inner):
                let deeper = json_get_safe(unwrap(inner), \"e\")
                if is_ok(deeper):
                    set total = total + field_int(unwrap(deeper), \"f\")
            set total = total + len(json_stringify(doc))
        set i = i + 1
    print(total)
    return 0
",
    ),
    (
        "rows",
        "fn main() -> Int:
    var total = 0
    var text = \"\"
    var names: List[Text] = []
    var i = 0
    while i < 200:
        let r = row(i, \"{\\\"s\\\": \\\"v\" + int_to_text(i % 5) + \"\\\", \\\"n\\\": \" + int_to_text(i) + \"}\")
        if is_some(r.value):
            set text = field_text(unwrap(r.value), \"s\")
            set total = total + field_int(unwrap(r.value), \"n\")
        if is_ok(r.note):
            set names = pushed(names, unwrap(r.note))
        if not is_ok(r.note):
            set text = error(r.note)
        set i = i + 1
    print(total)
    print(text)
    print(len(names))
    return 0
",
    ),
    (
        "resource handles",
        "fn main() -> Int:
    let opened = xml_reader(feed(), xml_limits_default())
    if not is_ok(opened):
        return 1
    let reader = unwrap(opened)
    var held: List[XmlReader] = []
    var starts = 0
    var going = true
    while going:
        let kind = kind_of(reader)
        if kind == \"eof\" or kind == \"failed\":
            set going = false
        if kind == \"start\":
            set starts = starts + 1
            set held = list_push(held, reader)
    print(starts)
    print(len(held))
    return 0
",
    ),
    (
        "wrapped scalars",
        "fn main() -> Int:
    var total = 0
    var flags = 0
    var sum = 0.0
    var kept: List[Option[Int]] = []
    var results: List[Result[Int, Int]] = []
    var i = 0
    while i < 400:
        let a = maybe_int(i)
        if is_some(a):
            set total = total + unwrap(a)
        let b = maybe_flag(i)
        if is_some(b):
            if unwrap(b):
                set flags = flags + 1
        let c = maybe_float(i)
        if is_some(c):
            set sum = sum + unwrap(c)
        let d = checked(i)
        if is_ok(d):
            set total = total + unwrap(d)
        if not is_ok(d):
            set total = total + error(d)
        let e = checked_unit(i)
        if not is_ok(e):
            if error(e):
                set flags = flags + 10
        if i % 9 == 0:
            set kept = list_push(kept, a)
            set results = list_push(results, d)
        set i = i + 1
    print(total)
    print(flags)
    print(sum)
    print(len(kept))
    print(len(results))
    return 0
",
    ),
    (
        "wrapped values",
        "fn main() -> Int:
    var total = 0
    var text = \"\"
    var kept: List[Option[Text]] = []
    var rows: List[Result[Row, Text]] = []
    var i = 0
    while i < 300:
        let a = maybe_text(i)
        if is_some(a):
            set text = unwrap(a)
        let r = maybe_row(i, \"{\\\"n\\\": \" + int_to_text(i) + \"}\")
        if is_ok(r):
            set total = total + unwrap(r).number
        if not is_ok(r):
            set text = error(r)
        let t = twice(i)
        if is_some(t):
            if is_some(unwrap(t)):
                set total = total + unwrap(unwrap(t))
        if i % 7 == 0:
            set kept = list_push(kept, a)
            set rows = list_push(rows, r)
        set i = i + 1
    print(total)
    print(text)
    print(len(kept))
    print(len(rows))
    return 0
",
    ),
    (
        "duplicate key",
        "fn main() -> Int:
    let parsed = json_parse(\"{\\\"a\\\": 1, \\\"b\\\": 2, \\\"a\\\": 3}\")
    if is_ok(parsed):
        return 1
    print(json_error_message(error(parsed)))
    return 0
",
    ),
];

/// The least allocation limit each program runs to its end under: the stack interpreter, the
/// register form, machine code.
const LEAST: &[(&str, [u64; 3])] = &[
    ("lines", [353368, 353368, 353368]),
    ("wide objects", [107699, 107699, 107699]),
    ("nested", [40905, 40905, 40905]),
    ("rows", [172244, 172244, 172244]),
    ("resource handles", [251003, 251003, 251003]),
    ("wrapped scalars", [136614, 136614, 136614]),
    ("wrapped values", [204412, 204412, 204412]),
    ("duplicate key", [331, 331, 331]),
];

fn least(runtime: &dyn Fn() -> Runtime, source: &str, wanted: &RunResult) -> u64 {
    let limited = |limit: u64| -> HostPolicy { with_allocation(limit) };
    let (mut low, mut high) = (0, 1u64 << 26);
    while low < high {
        let middle = (low + high) / 2;
        if run_with(runtime(), source, limited(middle)).0 == *wanted {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

#[test]
fn fixed_programs_are_charged_what_they_were() {
    let print = std::env::var_os("CHARGE_BASELINE_PRINT").is_some();
    for (name, body) in PROGRAMS {
        let source = format!("{PRELUDE}\n{body}").replace("/ /", "//");
        let wanted = run_with(Runtime::vm_only(), &source, policy()).0;
        assert!(wanted.is_ok(), "{name}: {wanted:?}");
        let stack = || Runtime::vm_only().with_sampled_runtime_profile();
        let found = [
            least(&stack, &source, &wanted),
            least(&Runtime::vm_only, &source, &wanted),
            least(&Runtime::new, &source, &wanted),
        ];
        if print {
            println!("    (\"{name}\", {found:?}),");
            continue;
        }
        let pinned = LEAST
            .iter()
            .find(|(known, _)| known == name)
            .unwrap_or_else(|| panic!("{name} has no pinned charge"));
        assert_eq!(found, pinned.1, "{name}");
    }
}
