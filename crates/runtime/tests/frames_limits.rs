//! The frames kernels stop at the allocation limit before they make what they were asked for,
//! with machine code on and off.

#![cfg_attr(not(feature = "jit"), allow(dead_code, unused_imports))]

mod sort_support;

use sort_support::same_tiers;

/// `native_render_rows` with no columns and `to` the largest integer: the text it would make is
/// nothing per row by the old estimate, so the loop ran for ever (review M6).
#[test]
fn render_rows_of_no_columns_over_a_huge_range_hits_the_allocation_limit() {
    let source = r#"fn main() -> Unit:
    let no_floats: List[Array[f64]] = []
    let no_flags: List[Array[bool]] = []
    let no_entries: List[List[Text]] = []
    let rows = native_render_rows([array_i64([0, 9223372036854775807, 0, 0])], no_floats, no_flags, no_entries, ["", "", "", "", ""])
    print(len(rows))
"#;
    match same_tiers("render-huge", source, false) {
        Err(error) => assert!(
            error.contains("R_ALLOCATION_LIMIT") || error.contains("allocation"),
            "{error}"
        ),
        Ok(output) => panic!("ran: {output}"),
    }
}

/// The text of the entries counts too: the rendered text of a column of ready text is charged
/// before it is made, so one program gives one answer at every allocation limit in both tiers.
#[test]
fn render_rows_of_ready_text_charges_the_entry_text() {
    let source = r#"fn main() -> Unit:
    let no_floats: List[Array[f64]] = []
    let no_flags: List[Array[bool]] = []
    var big = "x"
    var turn = 0
    while turn < 8:
        set big = big + big
        set turn = turn + 1
    var entries: List[Text] = []
    var row = 0
    while row < 300:
        set entries = list_push(entries, big)
        set row = row + 1
    let rows = native_render_rows([array_i64([0, 300, 0, 1, 0, -1, -1, -1, -1, -1])], no_floats, no_flags, [entries], ["", "", "", "\n", "", ""])
    print(len(rows))
"#;
    match same_tiers("render-entries", source, false) {
        Ok(output) => assert_eq!(output, "77100\n"),
        Err(error) => panic!("{error}"),
    }
}
