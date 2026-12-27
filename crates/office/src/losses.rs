//! What a format has no form for, so that writing never drops a thing in silence.

use crate::mathml;
use crate::text::{unwritable, OfficeText};

/// OpenDocument draws every line of paragraphs that are not joined, or only those around them all.
fn lines_between(format: &crate::text::Format) -> bool {
    format
        .get("border_between")
        .is_some_and(|line| line != "none" && format.get("border_top") != Some(line))
}

/// One code for each thing `format` cannot hold as it is, in the document's order:
///
/// `kept` a piece from the other format, of which only its words go; `equation` one that goes as
/// its characters; `field` a field that goes as its words; `list-paragraph` a paragraph inside a
/// list item that leaves it; `list-format` a number written another way; `paragraph-change` a
/// tracked change of a paragraph's end; `row-change` of a table's row; `even-pages` sections that
/// do not agree about even pages; `section-start` a section that starts another way than on the
/// next page; `contents-levels` a contents list that leaves out the first level; `table-style`
/// table styles that say more than where a table stands, which goes to each cell; `lines-between`
/// a line between paragraphs that is not the one above them; `page-break` one inside a paragraph; `run-direction`;
/// `character` a control character.
pub fn losses(text: &OfficeText, format: &str) -> Vec<String> {
    let odt = format == "odt";
    let mut out: Vec<&str> = Vec::new();
    text.each_block(&mut |block| {
        let lost = block.runs.iter().filter(|r| r.text.contains(unwritable));
        out.extend(lost.map(|_| "character"));
    });
    let mut tidy = text.clone();
    tidy.tidy();
    let text = &tidy;
    text.each_block(&mut |block| {
        if !odt && block.kind == "paragraph" && !block.list.is_empty() {
            out.push("list-paragraph");
        }
        if odt && lines_between(&block.format) {
            out.push("lines-between");
        }
        if odt && block.kind == "contents" {
            let from = block.format.get("levels").map_or("1", String::as_str);
            if !from.starts_with('1') {
                out.push("contents-levels");
            }
        }
        if odt && !block.deleted.is_empty() {
            out.push("paragraph-change");
        }
        if odt && !block.inserted.is_empty() && !block.list.is_empty() {
            out.push("paragraph-change");
        }
        for row in &block.rows {
            if odt && (row.format.contains_key("inserted") || row.format.contains_key("deleted")) {
                out.push("row-change");
            }
        }
        for run in &block.runs {
            match run.kind.as_str() {
                "kept" => {
                    let kept = usize::try_from(run.item)
                        .ok()
                        .and_then(|at| text.kept.get(at));
                    if kept.is_none_or(|k| k.format != format) {
                        out.push("kept");
                    }
                }
                "equation" if mathml::from_text(&run.target).is_none() => out.push("equation"),
                "field"
                    if odt
                        && run.target.starts_with('=')
                        && crate::odf_write::sequence(&run.target).is_none() =>
                {
                    out.push("field");
                }
                "field"
                    if odt && run.target == "date-fixed" && crate::dates::of_run(run).is_none() =>
                {
                    out.push("field");
                }
                "page-break" | "column-break" if odt => out.push("page-break"),
                _ => {}
            }
            if odt && run.format.contains_key("rtl") {
                out.push("run-direction");
            }
        }
    });
    if odt {
        for list in &text.lists {
            if list.levels.iter().any(|l| l.format == "decimal-zero") {
                out.push("list-format");
            }
        }
        let given =
            |s: &crate::text::Style| s.kind == "table" && s.format.keys().any(|k| k != "align");
        if text.styles.iter().any(given) {
            out.push("table-style");
        }
        let styles = text.styles.iter().filter(|s| s.kind == "paragraph");
        out.extend(
            styles
                .map(|s| &s.format)
                .chain([&text.defaults])
                .filter(|f| lines_between(f))
                .map(|_| "lines-between"),
        );
        for (at, section) in text.sections.iter().enumerate() {
            let continues = at > 0
                && (0..at)
                    .rev()
                    .any(|b| crate::odf_write::goes_on(&text.sections[b], section));
            if section.start != "next-page" && !continues {
                out.push("section-start");
            }
        }
    } else if text
        .sections
        .iter()
        .any(|s| s.even_pages_different != text.sections[0].even_pages_different)
    {
        out.push("even-pages");
    }
    out.into_iter().map(str::to_owned).collect()
}
