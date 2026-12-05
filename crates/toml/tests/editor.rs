//! The editor keeps every byte it does not touch and writes new keys the way `toml_edit` did.

use guion_toml::{Document, Paths, Value};

fn doc(text: &str) -> Document {
    Document::parse(text).expect("the document reads")
}

fn set(text: &str, path: &[&str], value: Value) -> String {
    let mut document = doc(text);
    document.set(path, &value).expect("the edit works");
    document.as_str().to_owned()
}

fn remove(text: &str, path: &[&str]) -> String {
    let mut document = doc(text);
    assert!(document.remove(path).expect("the edit works"));
    document.as_str().to_owned()
}

#[test]
fn replacing_a_value_keeps_the_comment_and_the_spacing() {
    let before = "# top\nname   =   \"x\"   # keep\nport = 0x1F\n[t]\n# why\nc = 3 # three\n";
    assert_eq!(
        set(before, &["name"], Value::from("y")),
        "# top\nname   =   \"y\"   # keep\nport = 0x1F\n[t]\n# why\nc = 3 # three\n"
    );
    assert_eq!(
        set(before, &["t", "c"], Value::from(4)),
        "# top\nname   =   \"x\"   # keep\nport = 0x1F\n[t]\n# why\nc = 4 # three\n"
    );
}

#[test]
fn a_new_key_goes_after_the_last_key_of_its_table() {
    let before = "a = 1\n\n# the table\n[t]\nc = 3\n\n[u]\nd = 4\n";
    assert_eq!(
        set(before, &["t", "z"], Value::from("new")),
        "a = 1\n\n# the table\n[t]\nc = 3\nz = \"new\"\n\n[u]\nd = 4\n"
    );
    assert_eq!(
        set(before, &["z"], Value::from(true)),
        "a = 1\nz = true\n\n# the table\n[t]\nc = 3\n\n[u]\nd = 4\n"
    );
}

#[test]
fn a_new_root_key_in_a_document_of_only_tables_goes_before_the_first_table() {
    let before = "# about t\n[t]\nc = 3\n";
    assert_eq!(
        set(before, &["z"], Value::from(1)),
        "z = 1\n\n# about t\n[t]\nc = 3\n"
    );
}

#[test]
fn missing_tables_get_headers_at_the_end() {
    assert_eq!(
        set("[t]\nc = 3\n", &["x", "y", "k"], Value::from("v")),
        "[t]\nc = 3\n\n[x]\n\n[x.y]\nk = \"v\"\n"
    );
    assert_eq!(set("", &["x", "k"], Value::from(1)), "[x]\nk = 1\n");
}

#[test]
fn arrays_grow_in_the_style_they_are_written_in() {
    assert_eq!(
        set("h = [\"a\"] # c\n", &["h", "1"], Value::from("b")),
        "h = [\"a\", \"b\"] # c\n"
    );
    assert_eq!(
        set("h = []\n", &["h", "0"], Value::from("b")),
        "h = [\"b\"]\n"
    );
    assert_eq!(
        set(
            "h = [\n  \"a\",\n  \"b\",\n]\n",
            &["h", "2"],
            Value::from("c")
        ),
        "h = [\n  \"a\",\n  \"b\",\n  \"c\",\n]\n"
    );
    assert_eq!(
        set(
            "h = [\n  \"a\",\n  \"b\"\n]\n",
            &["h", "2"],
            Value::from("c")
        ),
        "h = [\n  \"a\",\n  \"b\",\n  \"c\"\n]\n"
    );
}

#[test]
fn inline_tables_and_dotted_keys_are_edited_in_place() {
    assert_eq!(
        set("a = { b = 1 }\n", &["a", "c"], Value::from(2)),
        "a = { b = 1, c = 2 }\n"
    );
    assert_eq!(
        set("a = {}\n", &["a", "c"], Value::from(2)),
        "a = { c = 2 }\n"
    );
    assert_eq!(
        set("a.b = 1\na.c = 2\nz = 0\n", &["a", "d"], Value::from(3)),
        "a.b = 1\na.c = 2\na.d = 3\nz = 0\n"
    );
}

#[test]
fn tables_and_arrays_of_tables_are_written_as_sections() {
    let mut table = guion_toml::Table::new();
    table.insert("k".into(), Value::from(1));
    table.insert("s".into(), Value::from("x"));
    assert_eq!(
        set("a = 1\n", &["t"], Value::Table(table.clone())),
        "a = 1\n\n[t]\nk = 1\ns = \"x\"\n"
    );
    let rows = Value::Array(vec![Value::Table(table.clone()), Value::Table(table)]);
    assert_eq!(
        set("a = 1\n", &["rows"], rows),
        "a = 1\n\n[[rows]]\nk = 1\ns = \"x\"\n\n[[rows]]\nk = 1\ns = \"x\"\n"
    );
}

#[test]
fn removing_takes_the_lines_and_nothing_else() {
    let before = "a = 1\n# about b\nb = 2 # two\nc = 3\n\n[t]\nx = 1\n\n[u]\ny = 2\n";
    assert_eq!(
        remove(before, &["b"]),
        "a = 1\nc = 3\n\n[t]\nx = 1\n\n[u]\ny = 2\n"
    );
    assert_eq!(
        remove(before, &["t"]),
        "a = 1\n# about b\nb = 2 # two\nc = 3\n\n[u]\ny = 2\n"
    );
    assert_eq!(
        remove(before, &["u"]),
        "a = 1\n# about b\nb = 2 # two\nc = 3\n\n[t]\nx = 1\n"
    );
    assert_eq!(
        remove("h = [\"a\", \"b\", \"c\"]\n", &["h", "1"]),
        "h = [\"a\", \"c\"]\n"
    );
    assert_eq!(
        remove("a = { b = 1, c = 2 }\n", &["a", "c"]),
        "a = { b = 1 }\n"
    );
    assert_eq!(
        remove("[t]\nx = 1\n[t.sub]\ny = 1\n[u]\nz = 1\n", &["t"]),
        "[u]\nz = 1\n"
    );
}

#[test]
fn removing_one_element_of_an_array_of_tables() {
    let before = "[[p]]\nn = 1\n[[p]]\nn = 2\n[[p]]\nn = 3\n";
    assert_eq!(remove(before, &["p", "1"]), "[[p]]\nn = 1\n[[p]]\nn = 3\n");
}

#[test]
fn indexed_paths_reach_into_arrays() {
    let document = doc("[[p]]\nn = 1\n[[p]]\nn = 2\nl = [1, 2, 3]\n");
    assert_eq!(
        document
            .at(&["p", "1", "n"], Paths::Indexed)
            .unwrap()
            .as_integer(),
        Some(2)
    );
    assert_eq!(
        document
            .at(&["p", "1", "l", "2"], Paths::Indexed)
            .unwrap()
            .as_integer(),
        Some(3)
    );
    assert!(document.at(&["p", "1", "n"], Paths::Tables).is_none());
}
