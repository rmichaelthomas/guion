//! Rich text files read as documents.

use guion_office::{read_flat, Document, Limits};

fn read(rtf: &str) -> Document {
    read_flat(rtf.as_bytes(), "rtf", Limits::default()).expect("read")
}

/// As LibreOffice writes a comment over a whole paragraph: its words stay in the text, and only
/// the author's name is the author's.
#[test]
fn words_before_a_comment_stay_in_the_text() {
    let document = read(
        r"{\rtf1\ansi {{\*\atrfstart 0}Ask about the valve.}{{\*\atrfend 0}{{\*\atnid BO}{\*\atnauthor Bea Okafor}\chatn{\*\annotation{\*\atnref 0}{Is this still so?}}}}\par}",
    );
    let words: String = document.blocks[0]
        .runs
        .iter()
        .map(|run| run.text.as_str())
        .collect();
    assert_eq!(words, "Ask about the valve.");
    assert_eq!(document.comments[0].author, "Bea Okafor");
}
