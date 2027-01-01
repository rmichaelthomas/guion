//! `xs == []`: a literal that cannot say its own type takes it from the other side of `==` and
//! `!=`, on machine code and on the interpreter.
#![cfg(feature = "jit")]

mod sort_support;

use guion_compiler::compile;
use sort_support::{both_with, policy};

#[test]
fn a_literal_takes_its_type_from_the_other_side_in_both_tiers() {
    let source = r#"
fn words(n: Int) -> List[Text]:
    if n % 2 == 0:
        return []
    return ["a"]

fn counts(n: Int) -> Map[Text, Int]:
    return {}

fn by_number(n: Int) -> Map[Int, Int]:
    if n % 2 == 0:
        return {}
    return {n: n}

fn found(n: Int) -> Option[Text]:
    if n % 2 == 0:
        return None
    return Some("a")

fn done(n: Int) -> Result[Int, Text]:
    if n % 2 == 0:
        return Ok(n)
    return Err("odd")

fn in_an_option_function(n: Int) -> Option[Int]:
    if found(n) == None or Some("b") == found(n):
        return Some(n)
    return None

fn hits(limit: Int) -> Int:
    var total = 0
    for n in range(limit):
        if words(n) == []:
            set total += 1
        if [] != words(n):
            set total += 10
        if {} == counts(n) and counts(n) == {}:
            set total += 100
        if by_number(n) == {} or {} != by_number(n):
            set total += 1000
        if [[], ["a"]] == [words(0), words(1)]:
            set total += 10000
        if (words(n), n) == ([], n):
            set total += 100000
        if found(n) == None and None == found(n):
            set total += 1000000
        if done(n) == Ok(n) or Err("odd") == done(n):
            set total += 10000000
        if {"a": words(n)} == {"a": []}:
            set total += 100000000
        if in_an_option_function(n) != None:
            set total += 1000000000
    return total

fn main() -> Unit:
    print(hits(1000))
    let empty: Set[Int] = set_new()
    print(empty == set_new())
    print(set_of([]) != empty)
    assert(words(0) == [])
    assert([] == words(0))
    assert({} == counts(1), "message")
    assert(Some([]) == Some(words(0)))
"#;
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    // Every line adds on each of the 1000 rounds, or on the 500 even or odd ones.
    let expected: i64 = 500
        + 500 * 10
        + 1000 * 100
        + 1000 * 1000
        + 1000 * 10_000
        + 500 * 100_000
        + 500 * 1_000_000
        + 1000 * 10_000_000
        + 500 * 100_000_000
        + 500 * 1_000_000_000;
    assert_eq!(result.native.unwrap(), format!("{expected}\ntrue\nfalse\n"));
    assert!(result.native_calls > 0, "machine code ran");
}

/// Each side runs once and the left one first, also when its type comes from the right.
#[test]
fn the_sides_still_run_once_and_in_order() {
    let source = r#"
fn say(text: Text) -> Text:
    print(text)
    return text

fn words() -> List[List[Text]]:
    print("right")
    return []

fn main() -> Unit:
    print([[say("left")], []] == words())
    assert([[say("first")], []] != words())
"#;
    let result = both_with(source, policy());
    assert_eq!(result.native, result.vm);
    assert_eq!(result.native.unwrap(), "left\nright\nfalse\nfirst\nright\n");
}

#[test]
fn a_mismatch_keeps_its_error() {
    for (condition, code) in [
        ("1 == []", "E_TYPE_LIST_EMPTY"),
        ("[] == 1", "E_TYPE_LIST_EMPTY"),
        ("[] == []", "E_TYPE_LIST_EMPTY"),
        ("words() == {}", "E_TYPE_MAP_EMPTY"),
        ("{} != words()", "E_TYPE_MAP_EMPTY"),
        ("words() == [[]]", "E_TYPE_LIST_EMPTY"),
        ("words() == [1]", "E_TYPE_OPERATOR"),
        ("[1] != words()", "E_TYPE_OPERATOR"),
        ("words() == None", "E_OPTION_CONSTRUCTOR_CONTEXT"),
        ("Ok(1) == 1", "E_RESULT_CONSTRUCTOR_CONTEXT"),
        ("words() == [\"a\", 1]", "E_TYPE_LIST_ITEM"),
        ("words() < []", "E_TYPE_LIST_EMPTY"),
        ("[] == missing", "E_NAME_UNKNOWN"),
    ] {
        let source = format!(
            "fn words() -> List[Text]:\n    return []\n\nfn main() -> Unit:\n    print({condition})\n"
        );
        let error = compile("main.gu", &source).expect_err(condition);
        assert_eq!(error.code, code, "{condition}: {}", error.message);
    }
}
