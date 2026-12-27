//! Old Word files read as documents.

use guion_office::{read_flat, Block, Limits};

fn words(block: &Block) -> String {
    block.runs.iter().map(|run| run.text.as_str()).collect()
}

/// `data/table.doc` was saved by LibreOffice from a text made up for this test. Its table has empty
/// cells, a cell of two paragraphs and a last row with nothing in it.
#[test]
fn a_table_keeps_its_empty_cells_and_its_longer_ones() {
    let data = include_bytes!("data/table.doc");
    let document = read_flat(data, "doc", Limits::default()).expect("read");
    let kinds: Vec<_> = document.blocks.iter().map(|b| b.kind).collect();
    assert_eq!(kinds, ["paragraph", "table", "paragraph"]);
    let rows: Vec<Vec<Vec<String>>> = document.blocks[1]
        .rows
        .iter()
        .map(|row| {
            row.iter()
                .map(|cell| cell.blocks.iter().map(words).collect())
                .collect()
        })
        .collect();
    assert_eq!(
        rows,
        [
            [vec!["Month"], vec!["Rent"], vec!["Note"]],
            [vec!["May"], vec![""], vec!["First", "Second"]],
            [vec![""], vec![""], vec![""]],
        ]
    );
}
