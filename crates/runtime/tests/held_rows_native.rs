//! Lists of rows read out of something that goes on holding them (a map, a record, an `Option`, a
//! list, a parameter) and then updated under a name of their own: what they were read out of
//! stays as it was, with the output and charges of the interpreter, whatever runs the program.

#![cfg(feature = "jit")]

mod sort_support;

use sort_support::same_tiers;

/// What `m` is, how the rows are read out of it, what `main` passes and what `work` does first.
/// `T` stands for the type of an item, `LIT` for two rows.
const SOURCES: [[&str; 4]; 14] = [
    ["Map[Text, List[List[T]]]", "m[\"a\"]", "{\"a\": LIT}", ""],
    [
        "Int",
        "mm[\"a\"]",
        "0",
        "    var mm: Map[Text, List[List[T]]] = {}\n    set mm[\"a\"] = LIT\n",
    ],
    ["Box", "m.rows", "Box(LIT)", ""],
    ["Int", "bx.rows", "0", "    let bx = Box(LIT)\n"],
    ["Option[List[List[T]]]", "unwrap(m)", "Some(LIT)", ""],
    ["Int", "unwrap(oo)", "0", "    let oo = Some(LIT)\n"],
    ["List[List[List[T]]]", "m[0]", "[LIT]", ""],
    ["Int", "pp[0]", "0", "    var pp = [LIT]\n"],
    ["List[List[T]]", "same(m)", "LIT", ""],
    ["List[List[T]]", "m", "LIT", ""],
    ["Box", "rows_of(m)", "Box(LIT)", ""],
    ["Map[Text, List[List[T]]]", "rows_in(m)", "{\"a\": LIT}", ""],
    [
        "Map[Text, List[List[List[T]]]]",
        "m[\"a\"][0]",
        "{\"a\": [LIT]}",
        "",
    ],
    [
        "Int",
        "mm[\"a\"][0]",
        "0",
        "    var mm: Map[Text, List[List[List[T]]]] = {}\n    set mm[\"a\"] = [LIT]\n",
    ],
];

/// `E` stands for the rows read out, `V` for a new item and `N` for one that is always the same.
const UPDATES: [&str; 12] = [
    "    for k in range(n):\n        set h = E\n        set h[1] = [N]\n",
    "    set h = E\n    for k in range(n):\n        set h[1] = [V]\n",
    "    for k in range(n):\n        set h = E\n        set h[0][0] = V\n",
    "    for k in range(n):\n        set h = E\n        set h = list_push(h, [N])\n",
    "    for k in range(n):\n        set h = E\n        set h = list_insert(h, 0, [N])\n",
    "    for k in range(n):\n        set h = E\n        set h = list_remove(h, 0)\n",
    "    for k in range(n):\n        set h[0] = E[1]\n        set h[0][0] = V\n",
    "    for k in range(n):\n        set h = E\n        var r = h[0]\n        set h = LIT\n        set r[0] = V\n        set h[1] = r\n",
    "    var r = [N]\n    for k in range(n):\n        set r = E[1]\n        set r[0] = V\n        set h[1] = r\n",
    "    for k in range(n):\n        let e = E\n        set h = [e[0], e[1]]\n        set h[0][0] = V\n",
    "    var c = [h, h]\n    for k in range(n):\n        set c[0] = E\n        set c[0][1][0] = V\n        set c[0][0] = [N]\n    set h = c[0]\n",
    "    for k in range(n):\n        set h = E\n        let g = h\n        set h[0] = [N]\n        set h[1][0] = g[0][0]\n",
];

fn source(item: &str, from: &[&str; 4], update: &str) -> String {
    let (rows, new, same) = if item == "Int" {
        ("[[1], [9]]", "k", "9")
    } else {
        ("[[\"p\"], [\"q\"]]", "int_to_text(k)", "\"q\"")
    };
    let [held, read, given, first] = from;
    let update = update
        .replace("LIT", "ROWS")
        .replace("= V", &format!("= {new}"))
        .replace("[V]", &format!("[{new}]"))
        .replace("[N]", &format!("[{same}]"))
        .replace("= E", &format!("= {read}"));
    format!(
        "record Box:
    rows: List[List[T]]

fn same(x: List[List[T]]) -> List[List[T]]:
    return x

fn rows_of(x: Box) -> List[List[T]]:
    return x.rows

fn rows_in(x: Map[Text, List[List[T]]]) -> List[List[T]]:
    return x[\"a\"]

fn work(n: Int, m: {held}) -> Int:
{first}    var h: List[List[T]] = ROWS
{update}    print(h[0][0])
    let z = {read}
    print(z[0][0])
    print(z[1][0])
    print(len(z))
    return len(h)

fn main() -> Int:
    print(work(9, {given}))
    return 0
"
    )
    .replace("LIT", "ROWS")
    .replace("ROWS", rows)
    .replace("[T]", &format!("[{item}]"))
}

#[test]
fn what_rows_were_read_out_of_stays_as_it_was() {
    for item in ["Int", "Text"] {
        for from in &SOURCES {
            for update in &UPDATES {
                let source = source(item, from, update);
                let printed = same_tiers(&source, &source, false).expect(&source);
                let first = if item == "Int" {
                    "1\n9\n2\n"
                } else {
                    "p\nq\n2\n"
                };
                assert!(printed.contains(first), "{printed}\n{source}");
            }
        }
    }
}
