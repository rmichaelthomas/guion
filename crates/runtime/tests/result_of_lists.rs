//! A `Result` or `Option` that holds a list of lists (of Int, Bool, Float64, Text or records), a
//! list of text or a list of records, built in machine code and returned to the interpreter or
//! unwrapped. The output matches the interpreter's in every shape.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::same_tiers;

fn check(label: &str, source: &str, expected: &str) {
    let output = same_tiers(label, source, false).unwrap_or_else(|e| panic!("{label}: {e}"));
    assert_eq!(output, expected, "{label}");
}

#[cfg(feature = "jit")]
#[test]
fn result_and_option_of_lists_of_lists_match_the_interpreter() {
    let cases = [
        (
            "result of rows of Int",
            "Result[List[List[Int]], Text]",
            "Ok([[1, 2], [3]])",
            "Ok([[1, 2], [3]])\n",
        ),
        (
            "option of rows of Int",
            "Option[List[List[Int]]]",
            "Some([[1, 2], [3]])",
            "Some([[1, 2], [3]])\n",
        ),
        (
            "result of rows of Bool",
            "Result[List[List[Bool]], Text]",
            "Ok([[true], [false, true]])",
            "Ok([[true], [false, true]])\n",
        ),
        (
            "option of rows of Bool",
            "Option[List[List[Bool]]]",
            "Some([[true], [false]])",
            "Some([[true], [false]])\n",
        ),
        (
            "result of rows of Float64",
            "Result[List[List[Float64]], Text]",
            "Ok([[1.5], [2.5, 3.5]])",
            "Ok([[1.5], [2.5, 3.5]])\n",
        ),
        (
            "result of rows of Text",
            "Result[List[List[Text]], Text]",
            "Ok([[\"a\"], [\"b\", \"c\"]])",
            "Ok([[a], [b, c]])\n",
        ),
        (
            "option of rows of Text",
            "Option[List[List[Text]]]",
            "Some([[\"a\"], [\"b\", \"c\"]])",
            "Some([[a], [b, c]])\n",
        ),
        (
            "result of text list",
            "Result[List[Text], Text]",
            "Ok([\"x\", \"y\"])",
            "Ok([x, y])\n",
        ),
        (
            "result of record list",
            "Result[List[P], Text]",
            "Ok([P(\"a\", 1), P(\"b\", 2)])",
            "Ok([P(a, 1), P(b, 2)])\n",
        ),
        (
            "option of record list",
            "Option[List[P]]",
            "Some([P(\"a\", 1)])",
            "Some([P(a, 1)])\n",
        ),
        (
            "result error of rows",
            "Result[List[List[Int]], Text]",
            "Err(\"bad\")",
            "Err(bad)\n",
        ),
    ];
    for (label, ty, value, expected) in cases {
        let source = format!(
            "record P:\n    name: Text\n    n: Int\n\nfn main() -> Unit:\n    let found: {ty} = {value}\n    print(found)\n"
        );
        check(label, &source, expected);
    }
}

#[cfg(feature = "jit")]
#[test]
fn unwrapping_a_result_of_rows_matches_the_interpreter() {
    check(
        "unwrap rows",
        "fn main() -> Unit:\n    let found: Result[List[List[Int]], Text] = Ok([[1, 2], [3]])\n    print(len(unwrap(found)))\n    let flags: Result[List[List[Bool]], Text] = Ok([[true], [false, true]])\n    print(unwrap(flags))\n",
        "2\n[[true], [false, true]]\n",
    );
}
