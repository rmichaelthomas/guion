//! The rules, notes and threaded comments of an `.xlsx` sheet, read and written.

use super::extras::{rule_base, Note, Point, Rule, POINTS};
use super::markup::Markup;
use super::table::Table;
use super::xlsx_write::{cell_text, xml, HEAD, MAIN, RELATIONS};
use super::{cell_name, parse_cell, parse_range, range_name, Budget, Error, Sheet};
use guion_office::xml::Node;

/// The comparisons, with their names in the file.
const OPERATORS: [(&str, &str); 8] = [
    ("equal", "equal"),
    ("not-equal", "notEqual"),
    ("greater", "greaterThan"),
    ("at-least", "greaterThanOrEqual"),
    ("less", "lessThan"),
    ("at-most", "lessThanOrEqual"),
    ("between", "between"),
    ("not-between", "notBetween"),
];

fn flag(node: &Node, name: &str) -> Option<bool> {
    node.attr(name).map(|v| matches!(v, "1" | "true" | "on"))
}

/// The rules of a `conditionalFormatting` element, each with its priority. `dxfs` holds the
/// style of each differential format, and `own` the one an extension's rule holds itself.
pub(super) fn rules_of(
    holder: &Node,
    dxfs: &[u32],
    color: &dyn Fn(Option<&Node>) -> String,
    own: &mut dyn FnMut(&Node) -> u32,
    extension: bool,
    budget: &mut Budget,
    out: &mut Vec<(i64, Rule)>,
) -> Result<(), Error> {
    let said = match holder.child("sqref") {
        Some(inside) => inside.text_content(),
        None => holder.attr("sqref").unwrap_or("").to_owned(),
    };
    let ranges: Vec<_> = said.split_whitespace().filter_map(parse_range).collect();
    if ranges.is_empty() {
        return Ok(());
    }
    for node in holder.all("cfRule") {
        let kind = node.attr("type").unwrap_or("");
        // The plain rule beside an extension's bar says the same.
        if extension && kind == "dataBar" {
            continue;
        }
        budget.cells(1 + ranges.len())?;
        let formulas: Vec<String> = node
            .children
            .iter()
            .filter(|c| c.name == "formula" || c.name == "f")
            .map(Node::text_content)
            .collect();
        budget.text(formulas.iter().map(String::len).sum())?;
        let formula = |at: usize| formulas.get(at).cloned().unwrap_or_default();
        let mut rule = Rule {
            ranges: ranges.clone(),
            stop: flag(node, "stopIfTrue") == Some(true),
            ..Rule::default()
        };
        let words = |kind: &str| {
            // The words are plain only if the formula the file gives beside them holds them so.
            let text = node.attr("text").unwrap_or("");
            let held = format!("\"{}\"", text.replace('"', "\"\""));
            if !text.is_empty() && (formulas.is_empty() || formula(0).contains(&held)) {
                (kind.to_owned(), text.to_owned())
            } else {
                ("formula".to_owned(), formula(0))
            }
        };
        match kind {
            "cellIs" => {
                let operator = node.attr("operator").unwrap_or("");
                let Some((kind, _)) = OPERATORS.iter().find(|(_, name)| *name == operator) else {
                    continue;
                };
                rule.kind = (*kind).to_owned();
                rule.first = formula(0);
                if kind.ends_with("between") {
                    rule.second = formula(1);
                }
            }
            "expression" | "timePeriod" => {
                rule.kind = "formula".to_owned();
                rule.first = formula(0);
            }
            "containsText" => (rule.kind, rule.first) = words("contains"),
            "notContainsText" => (rule.kind, rule.first) = words("not-contains"),
            "beginsWith" => (rule.kind, rule.first) = words("begins"),
            "endsWith" => (rule.kind, rule.first) = words("ends"),
            "containsBlanks" => rule.kind = "blank".to_owned(),
            "notContainsBlanks" => rule.kind = "not-blank".to_owned(),
            "containsErrors" => rule.kind = "error".to_owned(),
            "notContainsErrors" => rule.kind = "not-error".to_owned(),
            "duplicateValues" => rule.kind = "duplicate".to_owned(),
            "uniqueValues" => rule.kind = "unique".to_owned(),
            "aboveAverage" => {
                let above = flag(node, "aboveAverage") != Some(false);
                let equal = flag(node, "equalAverage") == Some(true);
                rule.kind = match (above, equal) {
                    (true, false) => "above-average",
                    (false, false) => "below-average",
                    (true, true) => "at-or-above-average",
                    (false, true) => "at-or-below-average",
                }
                .to_owned();
                rule.rank = number(node, "stdDev", 0).min(3);
            }
            "top10" => {
                let percent = flag(node, "percent") == Some(true);
                let bottom = flag(node, "bottom") == Some(true);
                rule.kind = match (bottom, percent) {
                    (false, false) => "top",
                    (false, true) => "top-percent",
                    (true, false) => "bottom",
                    (true, true) => "bottom-percent",
                }
                .to_owned();
                rule.rank =
                    number(node, "rank", 10).clamp(1, if percent { 100 } else { 1_048_576 });
            }
            "colorScale" | "dataBar" | "iconSet" => {
                let Some(inside) = node.child(kind) else {
                    continue;
                };
                rule.hides_value = flag(inside, "showValue") == Some(false);
                let mut colors = inside.all("color");
                for point in inside.all("cfvo") {
                    let name = point.attr("type").unwrap_or("");
                    let kind = POINTS.iter().find(|(_, said, _)| *said == name);
                    let value = match point.child("f") {
                        Some(inside) => inside.text_content(),
                        None => point.attr("val").unwrap_or("").to_owned(),
                    };
                    budget.text(value.len())?;
                    rule.points.push(Point {
                        kind: kind.map_or("number", |k| k.0).to_owned(),
                        value,
                        color: if kind.is_none() || colors.size_hint().1 == Some(0) {
                            String::new()
                        } else {
                            color(colors.next())
                        },
                    });
                    if rule.points.len() > 5 {
                        break;
                    }
                }
                rule.kind = match kind {
                    "colorScale" => "scale",
                    "dataBar" => "bars",
                    _ => "icons",
                }
                .to_owned();
                if kind == "iconSet" {
                    rule.first = inside
                        .attr("iconSet")
                        .unwrap_or("3TrafficLights1")
                        .to_owned();
                    if flag(inside, "reverse") == Some(true) {
                        rule.second = "reverse".to_owned();
                    }
                }
            }
            _ => continue,
        }
        rule.style = match node.child("dxf") {
            Some(inside) => own(inside),
            None => node
                .attr("dxfId")
                .and_then(|v| v.parse::<usize>().ok())
                .and_then(|at| dxfs.get(at))
                .copied()
                .unwrap_or(0),
        };
        // One that says too little to be written again is not a rule.
        if super::extras::check_rule(&rule).is_err() {
            continue;
        }
        let priority = node
            .attr("priority")
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(i64::MAX);
        out.push((priority, rule));
    }
    Ok(())
}

fn number(node: &Node, name: &str, usual: u32) -> u32 {
    node.attr(name)
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(usual)
}

// ---- Notes --------------------------------------------------------------------------------------

fn joined_text(node: &Node, out: &mut String) {
    if node.name == "t" {
        out.push_str(&node.text_content());
    } else if node.name != "rPh" {
        for child in &node.children {
            joined_text(child, out);
        }
    }
}

/// The notes of a comments part.
pub(super) fn notes_of(tree: &Node, budget: &mut Budget) -> Result<Vec<Note>, Error> {
    let authors: Vec<String> = tree
        .child("authors")
        .map(|a| a.all("author").map(Node::text_content).collect())
        .unwrap_or_default();
    let mut out = Vec::new();
    for node in tree
        .child("commentList")
        .into_iter()
        .flat_map(|l| l.all("comment"))
    {
        let Some((row, column)) = node.attr("ref").and_then(parse_cell) else {
            continue;
        };
        let author = authors
            .get(number(node, "authorId", u32::MAX) as usize)
            .cloned()
            .unwrap_or_default();
        let mut text = String::new();
        if let Some(inside) = node.child("text") {
            joined_text(inside, &mut text);
        }
        let mut text = super::xlsx::unescape(text);
        // Spreadsheet programs start a note with its author's name, which is held beside it.
        if !author.is_empty() {
            if let Some(rest) = text
                .strip_prefix(author.as_str())
                .and_then(|r| r.strip_prefix(':'))
            {
                text = rest.trim_start_matches([' ', '\n', '\r']).to_owned();
            }
        }
        budget.cells(1)?;
        budget.text(text.len() + author.len())?;
        out.push(Note {
            row,
            column,
            // A thread's place in the old part names nobody.
            author: if author.starts_with("tc={") {
                String::new()
            } else {
                author.chars().take(255).collect()
            },
            text: text.chars().take(super::MAX_CELL_CHARS).collect(),
        });
    }
    Ok(out)
}

/// Puts the threads of a threaded comments part in the place of the notes that stand for them:
/// the first comment's words, then each answer on a line of its own after its author's name.
pub(super) fn threads_into(
    notes: &mut Vec<Note>,
    tree: &Node,
    people: &Table<String>,
    budget: &mut Budget,
) -> Result<(), Error> {
    let mut found: Table<Note> = Table::default();
    for node in tree.all("threadedComment") {
        let Some((row, column)) = node.attr("ref").and_then(parse_cell) else {
            continue;
        };
        let author = node
            .attr("personId")
            .and_then(|id| people.get(id))
            .cloned()
            .unwrap_or_default();
        let text = node
            .child("text")
            .map(Node::text_content)
            .unwrap_or_default();
        budget.cells(1)?;
        budget.text(text.len() + author.len())?;
        let at = found.place(&cell_name(row, column), |_| Note::default());
        let held = found.at_mut(at);
        if held.text.is_empty() {
            *held = Note {
                row,
                column,
                author: author.chars().take(255).collect(),
                text,
            };
        } else if held.text.len() < super::MAX_CELL_CHARS {
            held.text.push('\n');
            if !author.is_empty() {
                held.text.push_str(&author);
                held.text.push_str(": ");
            }
            held.text.push_str(&text);
        }
    }
    let mut threads = Vec::with_capacity(found.len());
    for note in found.values() {
        let mut note = note.clone();
        note.text = note.text.chars().take(super::MAX_CELL_CHARS).collect();
        threads.push(note);
    }
    notes.retain(|n| found.get(&cell_name(n.row, n.column)).is_none());
    notes.append(&mut threads);
    Ok(())
}

// ---- Writing ------------------------------------------------------------------------------------

fn quoted(text: &str) -> String {
    format!("\"{}\"", text.replace('"', "\"\""))
}

/// The sheet's rules as `conditionalFormatting` elements. `dxf` gives the place of a style among
/// the differential formats.
pub(super) fn write_rules(
    sheet: &Sheet,
    dxf: &mut dyn FnMut(u32) -> usize,
    out: &mut String,
) -> Result<(), Error> {
    for (at, rule) in sheet.rules.iter().enumerate() {
        out.push_str("<conditionalFormatting sqref=\"");
        for (at, range) in rule.ranges.iter().enumerate() {
            if at > 0 {
                out.push(' ');
            }
            out.push_str(&range_name(range));
        }
        out.push_str("\"><cfRule");
        let (row, column) = rule_base(rule);
        let cell = cell_name(row, column);
        let words = quoted(&rule.first);
        let mut formulas: Vec<String> = Vec::new();
        let mut attributes = String::new();
        let kind = rule.kind.as_str();
        let name = match kind {
            "contains" => {
                attributes.attr("operator", "containsText");
                formulas.push(format!("NOT(ISERROR(SEARCH({words},{cell})))"));
                "containsText"
            }
            "not-contains" => {
                attributes.attr("operator", "notContains");
                formulas.push(format!("ISERROR(SEARCH({words},{cell}))"));
                "notContainsText"
            }
            "begins" => {
                attributes.attr("operator", "beginsWith");
                formulas.push(format!("LEFT({cell},LEN({words}))={words}"));
                "beginsWith"
            }
            "ends" => {
                attributes.attr("operator", "endsWith");
                formulas.push(format!("RIGHT({cell},LEN({words}))={words}"));
                "endsWith"
            }
            "blank" => {
                formulas.push(format!("LEN(TRIM({cell}))=0"));
                "containsBlanks"
            }
            "not-blank" => {
                formulas.push(format!("LEN(TRIM({cell}))>0"));
                "notContainsBlanks"
            }
            "error" => {
                formulas.push(format!("ISERROR({cell})"));
                "containsErrors"
            }
            "not-error" => {
                formulas.push(format!("NOT(ISERROR({cell}))"));
                "notContainsErrors"
            }
            "duplicate" => "duplicateValues",
            "unique" => "uniqueValues",
            "formula" => {
                formulas.push(rule.first.clone());
                "expression"
            }
            "scale" => "colorScale",
            "bars" => "dataBar",
            "icons" => "iconSet",
            _ if kind.ends_with("average") => {
                if kind.contains("below") {
                    attributes.attr("aboveAverage", 0u8);
                }
                if kind.starts_with("at-or") {
                    attributes.attr("equalAverage", 1u8);
                }
                if rule.rank > 0 {
                    attributes.attr("stdDev", rule.rank);
                }
                "aboveAverage"
            }
            _ if kind.starts_with("top") || kind.starts_with("bottom") => {
                if kind.ends_with("percent") {
                    attributes.attr("percent", 1u8);
                }
                if kind.starts_with("bottom") {
                    attributes.attr("bottom", 1u8);
                }
                attributes.attr("rank", rule.rank);
                "top10"
            }
            _ => {
                let said = OPERATORS.iter().find(|(k, _)| *k == kind);
                attributes.attr("operator", said.map_or("equal", |o| o.1));
                formulas.push(rule.first.clone());
                if kind.ends_with("between") {
                    formulas.push(rule.second.clone());
                }
                "cellIs"
            }
        };
        out.attr("type", name);
        if rule.points.is_empty() {
            out.attr("dxfId", dxf(rule.style));
        }
        out.attr("priority", at + 1);
        if rule.stop && rule.points.is_empty() {
            out.attr("stopIfTrue", 1u8);
        }
        out.push_str(&attributes);
        if matches!(kind, "contains" | "not-contains" | "begins" | "ends") {
            out.attr("text", &xml(&rule.first)?);
        }
        if formulas.is_empty() && rule.points.is_empty() {
            out.push_str("/></conditionalFormatting>");
            continue;
        }
        out.push('>');
        for formula in &formulas {
            out.s("<formula>").v(&xml(formula)?).s("</formula>");
        }
        if !rule.points.is_empty() {
            out.s("<").v(name);
            if kind == "icons" {
                out.attr("iconSet", &rule.first);
                if rule.second == "reverse" {
                    out.attr("reverse", 1u8);
                }
            }
            if rule.hides_value && kind != "scale" {
                out.attr("showValue", 0u8);
            }
            out.push('>');
            for point in &rule.points {
                let said = POINTS.iter().find(|(k, _, _)| *k == point.kind);
                out.s("<cfvo").attr("type", said.map_or("num", |p| p.1));
                if !point.value.is_empty() {
                    out.attr("val", &xml(&point.value)?);
                }
                out.push_str("/>");
            }
            let colors = match kind {
                "scale" => rule.points.len(),
                "bars" => 1,
                _ => 0,
            };
            for point in &rule.points[..colors] {
                let color = if point.color.is_empty() {
                    "#638ec6"
                } else {
                    &point.color
                };
                out.s("<color")
                    .attr("rgb", super::xlsx_write::argb(color))
                    .s("/>");
            }
            out.s("</").v(name).s(">");
        }
        out.push_str("</cfRule></conditionalFormatting>");
    }
    Ok(())
}

/// The comments part of a sheet and the drawing its notes are shown in. `block` is the first of
/// the thousands of shape numbers the drawing takes, and is moved past them.
pub(super) fn write_notes(sheet: &Sheet, block: &mut usize) -> Result<(String, String), Error> {
    let mut authors: Table<()> = Table::default();
    let mut names = String::new();
    let mut list = String::new();
    let mut shapes = String::new();
    let mut notes: Vec<&Note> = sheet.notes.iter().collect();
    guion_sort::ColdSort::cold_sort_by_key(notes.as_mut_slice(), |n: &&Note| {
        super::place(n.row, n.column)
    });
    let first = *block;
    for (at, note) in notes.iter().enumerate() {
        let known = authors.len();
        let author = authors.place(&note.author, |_| ());
        if author == known {
            names
                .s("<author>")
                .v(cell_text(&note.author))
                .s("</author>");
        }
        list.s("<comment")
            .attr("ref", cell_name(note.row, note.column))
            .attr("authorId", author)
            .s("><text><r><t xml:space=\"preserve\">")
            .v(cell_text(&note.text))
            .s("</t></r></text></comment>");
        *block = first + at / 1000;
        let id = *block * 1024 + 1 + at % 1000;
        shapes
            .s("<v:shape id=\"_x0000_s")
            .v(id)
            .s("\" type=\"#_x0000_t202\" style=\"position:absolute;margin-left:80pt;margin-top:2pt;width:144pt;height:72pt;z-index:")
            .v(at + 1)
            .s(";visibility:hidden\" fillcolor=\"#ffffe1\" o:insetmode=\"auto\"><v:fill color2=\"#ffffe1\"/><v:shadow color=\"black\" obscured=\"t\"/><v:path o:connecttype=\"none\"/><v:textbox style=\"mso-direction-alt:auto\"><div style=\"text-align:left\"></div></v:textbox><x:ClientData ObjectType=\"Note\"><x:MoveWithCells/><x:SizeWithCells/><x:Anchor>")
            .v(note.column + 1)
            .s(", 15, ")
            .v(note.row.saturating_sub(1))
            .s(", 10, ")
            .v(note.column + 3)
            .s(", 31, ")
            .v(note.row + 4)
            .s(", 9</x:Anchor><x:AutoFill>False</x:AutoFill><x:Row>")
            .v(note.row)
            .s("</x:Row><x:Column>")
            .v(note.column)
            .s("</x:Column></x:ClientData></v:shape>");
    }
    let comments = String::new()
        .v(HEAD)
        .s("<comments")
        .attr("xmlns", MAIN)
        .s("><authors>")
        .v(&names)
        .s("</authors><commentList>")
        .v(&list)
        .s("</commentList></comments>")
        .take();
    let mut blocks = String::new();
    for n in first..=*block {
        if n > first {
            blocks.push(',');
        }
        blocks.v(n);
    }
    *block += 1;
    let drawing = String::new()
        .s("<xml xmlns:v=\"urn:schemas-microsoft-com:vml\" xmlns:o=\"urn:schemas-microsoft-com:office:office\" xmlns:x=\"urn:schemas-microsoft-com:office:excel\"><o:shapelayout v:ext=\"edit\"><o:idmap v:ext=\"edit\"")
        .attr("data", &blocks)
        .s("/></o:shapelayout><v:shapetype id=\"_x0000_t202\" coordsize=\"21600,21600\" o:spt=\"202\" path=\"m,l,21600r21600,l21600,xe\"><v:stroke joinstyle=\"miter\"/><v:path gradientshapeok=\"t\" o:connecttype=\"rect\"/></v:shapetype>")
        .v(&shapes)
        .s("</xml>")
        .take();
    Ok((comments, drawing))
}

/// The relationships of a sheet that has notes, `n` counted from 1.
pub(super) fn note_relations(n: usize) -> String {
    String::new()
        .v(HEAD)
        .s("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"")
        .v(RELATIONS)
        .s("/vmlDrawing\" Target=\"../drawings/vmlDrawing")
        .v(n)
        .s(".vml\"/><Relationship Id=\"rId2\" Type=\"")
        .v(RELATIONS)
        .s("/comments\" Target=\"../comments")
        .v(n)
        .s(".xml\"/></Relationships>")
        .take()
}
