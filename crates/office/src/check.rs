//! Whether a document made by a program says only what the formats have words for, so that a
//! slip is told where it is made and never written into a file or dropped.

use std::collections::HashSet;

use crate::looks::color;
use crate::text::{Block, Format, OfficeText, Run, Section};
use crate::Error;

const TABLES: usize = 20;

fn wrong(what: impl std::fmt::Display) -> Error {
    Error {
        code: "E_DOCUMENT_VALUE",
        message: format!("the document {what}"),
    }
}

/// Text from the document in a message: short, on one line.
fn quoted(text: &str) -> String {
    let short: String = text.chars().take(60).collect();
    format!("{short:?}")
}

fn one_of(what: &str, value: &str, allowed: &[&str]) -> Result<(), Error> {
    if allowed.contains(&value) {
        return Ok(());
    }
    Err(wrong(format_args!(
        "has {what} {}, which is not one of {}",
        quoted(value),
        allowed.join(", ")
    )))
}

fn number(value: &str) -> bool {
    value
        .parse::<f64>()
        .is_ok_and(|v| v.is_finite() && v.abs() <= 100_000.0)
}

/// Whether a value is one this key has; `None` for a key there is not.
fn fits(key: &str, value: &str) -> Option<bool> {
    let flag = || value == "true" || value == "false";
    Some(match key {
        "bold" | "italic" | "underline" | "strike" | "small_caps" | "all_caps" | "hidden"
        | "rtl" | "code" | "keep_next" | "keep_together" | "page_break_before"
        | "contextual_spacing" | "header" => flag(),
        "position" => matches!(value, "super" | "sub" | "normal"),
        "color" | "background" => color(value),
        "highlight" => value == "none" || color(value),
        "size" => number(value) && !value.starts_with(['-', '+']),
        "indent_left" | "indent_right" | "indent_first" | "space_before" | "space_after"
        | "letter_spacing" => number(value),
        "line_height" => {
            let value = value.trim_start_matches(['>', '=']);
            number(value) && !value.starts_with(['-', '+'])
        }
        "align" => matches!(value, "start" | "end" | "center" | "justify"),
        "direction" => matches!(value, "ltr" | "rtl"),
        "borders" => matches!(value, "all" | "none"),
        "border_top" | "border_left" | "border_bottom" | "border_right" | "border_between"
        | "border_inside_h" | "border_inside_v" => crate::looks::line(value).is_ok(),
        "tabs" => crate::looks::tabs(value).is_some_and(|t| t.iter().all(|t| t.kind != "clear")),
        "padding_top" | "padding_left" | "padding_bottom" | "padding_right" | "tab_distance" => {
            number(value) && !value.starts_with(['-', '+'])
        }
        "height" => {
            let least = value.strip_prefix('=').or_else(|| value.strip_prefix(">="));
            least.is_some_and(|v| number(v) && !v.starts_with(['-', '+']))
        }
        "width" => crate::looks::share(value).is_some_and(|v| v <= 100.0),
        "wrap" => matches!(value, "left" | "right"),
        "outline" => matches!(value.as_bytes(), [b'1'..=b'9']),
        "language" => crate::text::language(value),
        "levels" => matches!(value.as_bytes(), [a @ b'1'..=b'9', b'-', b @ b'1'..=b'9'] if a <= b),
        "font" | "style" | "pattern" | "inserted" | "deleted" => true,
        _ => return None,
    })
}

const LETTERS: &[&str] = &[
    "bold",
    "italic",
    "underline",
    "strike",
    "small_caps",
    "all_caps",
    "hidden",
    "rtl",
    "position",
    "color",
    "highlight",
    "size",
    "letter_spacing",
    "font",
    "language",
    "code",
    "style",
];
const PARAGRAPH: &[&str] = &[
    "align",
    "direction",
    "indent_left",
    "indent_right",
    "indent_first",
    "space_before",
    "space_after",
    "line_height",
    "keep_next",
    "keep_together",
    "page_break_before",
    "contextual_spacing",
    "background",
    "border_top",
    "border_left",
    "border_bottom",
    "border_right",
    "border_between",
    "tabs",
];
const TABLE: &[&str] = &[
    "borders",
    "border_top",
    "border_left",
    "border_bottom",
    "border_right",
    "border_inside_h",
    "border_inside_v",
    "padding_top",
    "padding_left",
    "padding_bottom",
    "padding_right",
];
const CELL: &[&str] = &[
    "background",
    "borders",
    "border_top",
    "border_left",
    "border_bottom",
    "border_right",
    "padding_top",
    "padding_left",
    "padding_bottom",
    "padding_right",
];

fn format(what: &str, format: &Format, keys: &[&[&str]]) -> Result<(), Error> {
    for (key, value) in format {
        let known = keys.iter().any(|k| k.contains(&key.as_str()));
        match fits(key, value).filter(|_| known) {
            Some(true) => {}
            Some(false) => {
                return Err(wrong(format_args!(
                    "gives {what} the {key} {}, which is not one",
                    quoted(value)
                )));
            }
            None => {
                return Err(wrong(format_args!(
                    "gives {what} the format {}, which there is not",
                    quoted(key)
                )));
            }
        }
    }
    Ok(())
}

struct Check<'a> {
    text: &'a OfficeText,
    notes: HashSet<&'a str>,
    comments: HashSet<&'a str>,
    changes: HashSet<(&'a str, &'a str)>,
    lists: HashSet<&'a str>,
}

impl Check<'_> {
    fn change(&self, id: &str, kind: &str) -> Result<(), Error> {
        if id.is_empty() || self.changes.contains(&(id, kind)) {
            return Ok(());
        }
        Err(wrong(format_args!(
            "names the change {} of kind {kind}, which it does not have",
            quoted(id)
        )))
    }

    fn run(&self, run: &Run, body: bool) -> Result<(), Error> {
        one_of(
            "a run of the kind",
            &run.kind,
            &[
                "text",
                "field",
                "reference",
                "footnote",
                "endnote",
                "image",
                "equation",
                "kept",
                "page-break",
                "column-break",
            ],
        )?;
        format("a run", &run.format, &[LETTERS, &["pattern", "wrap"]])?;
        self.change(&run.inserted, "insert")?;
        self.change(&run.deleted, "delete")?;
        if let Some(id) = run
            .comments
            .iter()
            .find(|c| !self.comments.contains(c.as_str()))
        {
            return Err(wrong(format_args!(
                "names the comment {}, which it does not have",
                quoted(id)
            )));
        }
        let held = match run.kind.as_str() {
            "image" => self.text.images.len(),
            "kept" => self.text.kept.len(),
            "footnote" | "endnote" if !body => {
                return Err(wrong(
                    "has a note's mark outside its body: in a note, a comment or a header",
                ));
            }
            "footnote" | "endnote" if !self.notes.contains(run.target.as_str()) => {
                return Err(wrong(format_args!(
                    "names the note {}, which it does not have",
                    quoted(&run.target)
                )));
            }
            _ => return Ok(()),
        };
        if usize::try_from(run.item).is_ok_and(|at| at < held) {
            return Ok(());
        }
        Err(wrong(format_args!(
            "names the {} {}, which it does not have",
            if run.kind == "image" {
                "picture"
            } else {
                "kept piece"
            },
            run.item
        )))
    }

    fn blocks(&self, blocks: &[Block], depth: usize, body: bool) -> Result<(), Error> {
        if depth > TABLES {
            return Err(Error::limit("levels of nesting"));
        }
        for block in blocks {
            one_of(
                "a block of the kind",
                &block.kind,
                &[
                    "paragraph",
                    "heading",
                    "list-item",
                    "table",
                    "page-break",
                    "section-break",
                    "contents",
                    "equation",
                    "figure",
                    "kept",
                ],
            )?;
            match block.kind.as_str() {
                "table" => {
                    let own = &["align", "indent_left", "width"];
                    format("a table", &block.format, &[own, TABLE])?;
                }
                "contents" => format("a contents list", &block.format, &[&["levels"]])?,
                _ => format("a paragraph", &block.format, &[PARAGRAPH])?,
            }
            if !block.list.is_empty() && !self.lists.contains(block.list.as_str()) {
                return Err(wrong(format_args!(
                    "names the list {}, which it does not have",
                    quoted(&block.list)
                )));
            }
            self.change(&block.inserted, "insert")?;
            self.change(&block.deleted, "delete")?;
            block.runs.iter().try_for_each(|run| self.run(run, body))?;
            for row in &block.rows {
                format(
                    "a row",
                    &row.format,
                    &[&["header", "inserted", "deleted", "height", "keep_together"]],
                )?;
                for (key, kind) in [("inserted", "insert"), ("deleted", "delete")] {
                    self.change(row.format.get(key).map_or("", String::as_str), kind)?;
                }
                for cell in &row.cells {
                    let mut said = cell.format.clone();
                    if let Some(align) = said.remove("align") {
                        one_of(
                            "a cell with the align",
                            &align,
                            &["top", "middle", "bottom"],
                        )?;
                    }
                    format("a cell", &said, &[CELL])?;
                    if cell.column_span > 1000 || cell.row_span > 1_000_000 {
                        return Err(Error::limit("cells joined"));
                    }
                    self.blocks(&cell.blocks, depth + 1, body)?;
                }
            }
            self.blocks(&block.blocks, depth + 1, body)?;
        }
        Ok(())
    }

    fn section(&self, section: &Section) -> Result<(), Error> {
        one_of(
            "a section with the start",
            &section.start,
            &["next-page", "odd-page", "even-page", "continuous"],
        )?;
        one_of(
            "a section with the orientation",
            &section.orientation,
            &["portrait", "landscape"],
        )?;
        let sizes = [
            section.margin_top,
            section.margin_right,
            section.margin_bottom,
            section.margin_left,
            section.header_distance,
            section.footer_distance,
            section.column_gap,
        ];
        let page = section.width > 0.0 && section.height > 0.0;
        if !page || sizes.iter().any(|s| *s < 0.0) || section.width.max(section.height) > 1584.0 {
            return Err(wrong(
                "has a page whose size or margins no program would print",
            ));
        }
        if section.columns > 45 {
            return Err(Error::limit("columns on a page"));
        }
        for (_, zone) in section.zones() {
            self.blocks(zone, 1, false)?;
        }
        Ok(())
    }
}

pub(crate) fn check(text: &OfficeText) -> Result<(), Error> {
    let check = Check {
        text,
        notes: text.notes.iter().map(|n| n.id.as_str()).collect(),
        comments: text.comments.iter().map(|c| c.id.as_str()).collect(),
        changes: text
            .changes
            .iter()
            .map(|c| (c.id.as_str(), c.kind.as_str()))
            .collect(),
        lists: text.lists.iter().map(|l| l.id.as_str()).collect(),
    };
    format(
        "its defaults",
        &text.defaults,
        &[LETTERS, PARAGRAPH, &["tab_distance"]],
    )?;
    let mut ids = HashSet::new();
    for style in &text.styles {
        one_of(
            "a style of the kind",
            &style.kind,
            &["paragraph", "character", "table"],
        )?;
        if style.id.is_empty() || !ids.insert((&style.id, &style.kind)) {
            return Err(wrong(format_args!(
                "has two styles, or one without an id, of the id {}",
                quoted(&style.id)
            )));
        }
        let keys: &[&[&str]] = if style.kind == "table" {
            &[LETTERS, PARAGRAPH, TABLE]
        } else {
            &[LETTERS, PARAGRAPH, &["outline"]]
        };
        format("a style", &style.format, keys)?;
    }
    for list in &text.lists {
        if list.levels.is_empty() || list.levels.len() > 9 {
            return Err(wrong(format_args!(
                "has the list {} of {} levels; a list has 1 to 9",
                quoted(&list.id),
                list.levels.len()
            )));
        }
        for level in &list.levels {
            one_of(
                "a list of the kind",
                &level.kind,
                &["bullet", "number", "check"],
            )?;
            if level.kind == "number" {
                one_of(
                    "a list with the format",
                    &level.format,
                    &[
                        "decimal",
                        "lower-letter",
                        "upper-letter",
                        "lower-roman",
                        "upper-roman",
                        "decimal-zero",
                        "none",
                    ],
                )?;
            }
        }
    }
    check.blocks(&text.blocks, 0, true)?;
    let runs = text.notes.iter().map(|n| (&n.kind, &n.blocks));
    for (kind, blocks) in runs {
        one_of("a note of the kind", kind, &["footnote", "endnote"])?;
        check.blocks(blocks, 1, false)?;
    }
    for comment in &text.comments {
        check.blocks(&comment.blocks, 1, false)?;
    }
    for change in &text.changes {
        one_of("a change of the kind", &change.kind, &["insert", "delete"])?;
    }
    text.sections.iter().try_for_each(|s| check.section(s))
}
