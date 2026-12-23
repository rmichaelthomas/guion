//! Columns are counted in characters, and a long line is read in time in proportion to its length.

use guion_compiler::compile;
use std::time::{Duration, Instant};

#[test]
fn a_column_counts_characters_before_the_token() {
    let source = "fn main() -> Int:\n    let t = [\"é\", \"日本\", missing]\n    return 0\n";
    let error = compile("main.gu", source).unwrap_err();
    assert_eq!((error.span.line, error.span.column), (2, 25), "{error:?}");
}

#[test]
fn a_very_long_line_is_read_quickly() {
    let items = vec!["12345"; 400_000].join(", ");
    let source = format!("fn main() -> Int:\n    return [{items}, $]\n");
    let start = Instant::now();
    let error = compile("main.gu", &source).unwrap_err();
    assert_eq!(error.code, "E_SYNTAX");
    // Counting every column from the start of the line takes minutes here.
    assert!(
        start.elapsed() < Duration::from_secs(10),
        "{:?}",
        start.elapsed()
    );
}
