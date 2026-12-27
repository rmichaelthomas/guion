//! The rules of an `.ods` sheet, which LibreOffice keeps beside the OpenDocument tables.

use super::extras::{rule_base, Point, Rule, POINTS};
use super::formula::{from_open_formula, shift_formula, to_open_formula};
use super::markup::Markup;
use super::xlsx_write::xml;
use super::{cell_name, parse_cell, parse_range, Budget, Error, Range, Sheet};
use guion_office::xml::Node;

/// `calcext:value` for the conditions that are a word alone.
const WORDS: [(&str, &str); 8] = [
    ("duplicate", "duplicate"),
    ("unique", "unique"),
    ("above-average", "above-average"),
    ("below-average", "below-average"),
    ("at-or-above-average", "above-equal-average"),
    ("at-or-below-average", "below-equal-average"),
    ("error", "is-error"),
    ("not-error", "is-no-error"),
];

/// Those that are a word and what it is about.
const CALLS: [(&str, &str); 11] = [
    ("contains", "contains-text"),
    ("not-contains", "not-contains-text"),
    ("begins", "begins-with"),
    ("ends", "ends-with"),
    ("top", "top-elements"),
    ("bottom", "bottom-elements"),
    ("top-percent", "top-percent"),
    ("bottom-percent", "bottom-percent"),
    ("between", "between"),
    ("not-between", "not-between"),
    ("formula", "formula-is"),
];

/// The signs, the longer before those they start with.
const SIGNS: [(&str, &str); 6] = [
    ("at-most", "<="),
    ("at-least", ">="),
    ("not-equal", "!="),
    ("less", "<"),
    ("greater", ">"),
    ("equal", "="),
];

/// The text up to the first `mark` outside quotes and brackets, and the rest after it.
fn split_at_mark(text: &str, mark: char) -> Option<(&str, &str)> {
    let mut quote = None;
    let mut depth = 0i64;
    for (at, c) in text.char_indices() {
        match quote {
            Some(open) => {
                if c == open {
                    quote = None;
                }
            }
            None if c == '"' || c == '\'' => quote = Some(c),
            None if depth <= 0 && c == mark => {
                return Some((&text[..at], &text[at + c.len_utf8()..]))
            }
            None if matches!(c, '(' | '{' | '[') => depth += 1,
            None if matches!(c, ')' | '}' | ']') => depth -= 1,
            None => {}
        }
    }
    None
}

/// The ranges of `Sheet1.A1:Sheet1.B4 Sheet1.D1`.
pub(super) fn ranges_of(said: &str) -> Vec<Range> {
    let mut out = Vec::new();
    let mut rest = said.trim();
    while !rest.is_empty() {
        let (one, after) = split_at_mark(rest, ' ').unwrap_or((rest, ""));
        rest = after.trim_start();
        let end = |text: &str| text.rsplit('.').next().unwrap_or("").to_owned();
        let (first, last) = split_at_mark(one, ':').unwrap_or((one, one));
        if let Some(range) = parse_range(&format!("{}:{}", end(first), end(last))) {
            out.push(range);
        }
    }
    out
}

fn plain(text: &str) -> Option<String> {
    let inside = text.trim().strip_prefix('"')?.strip_suffix('"')?;
    let bare = inside.replace("\"\"", "");
    (!bare.contains('"')).then(|| inside.replace("\"\"", "\""))
}

/// The rules of a `calcext:conditional-format`. `style` gives the place of a style by its name.
pub(super) fn rules_of(
    holder: &Node,
    style: &mut dyn FnMut(&str) -> u32,
    budget: &mut Budget,
    out: &mut Vec<Rule>,
) -> Result<(), Error> {
    let ranges = ranges_of(holder.attr("target-range-address").unwrap_or(""));
    let Some(first) = ranges.first().copied() else {
        return Ok(());
    };
    let count = holder
        .children
        .iter()
        .filter(|c| !c.name.is_empty())
        .count();
    for (at, node) in holder
        .children
        .iter()
        .filter(|c| !c.name.is_empty())
        .enumerate()
    {
        budget.cells(1 + ranges.len())?;
        let mut rule = Rule {
            ranges: ranges.clone(),
            // The first condition that holds is the only one that colours a cell.
            stop: node.name == "condition" && at + 1 < count,
            ..Rule::default()
        };
        match node.name.as_str() {
            "condition" => {
                let said = node.attr("value").unwrap_or("");
                budget.text(said.len())?;
                let base = node
                    .attr("base-cell-address")
                    .and_then(|a| parse_cell(a.rsplit('.').next().unwrap_or("")))
                    .unwrap_or((first.first_row, first.first_column));
                // A formula is written for one cell, and is read here for the first of the ranges.
                let formula = |text: &str| {
                    shift_formula(
                        &from_open_formula(text.trim()),
                        i64::from(first.first_row) - i64::from(base.0),
                        i64::from(first.first_column) - i64::from(base.1),
                    )
                };
                if let Some((kind, _)) = WORDS.iter().find(|(_, word)| *word == said) {
                    rule.kind = (*kind).to_owned();
                } else if let Some((kind, inside)) = CALLS.iter().find_map(|(kind, word)| {
                    let inside = said.strip_prefix(word)?.strip_prefix('(')?;
                    Some((*kind, inside.strip_suffix(')')?))
                }) {
                    rule.kind = kind.to_owned();
                    match kind {
                        "contains" | "not-contains" | "begins" | "ends" => match plain(inside) {
                            Some(words) => rule.first = words,
                            None => continue,
                        },
                        "formula" => rule.first = formula(inside),
                        _ if kind.ends_with("between") => {
                            let Some((a, b)) =
                                split_at_mark(inside, ',').or_else(|| split_at_mark(inside, ';'))
                            else {
                                continue;
                            };
                            rule.first = formula(a);
                            rule.second = formula(b);
                        }
                        _ => {
                            let rank = inside.trim().parse::<f64>().unwrap_or(10.0);
                            rule.rank = rank.clamp(1.0, 1_048_576.0) as u32;
                            if kind.ends_with("percent") {
                                rule.rank = rule.rank.min(100);
                            }
                        }
                    }
                } else if let Some((kind, inside)) = SIGNS
                    .iter()
                    .find_map(|(kind, sign)| Some((*kind, said.strip_prefix(sign)?)))
                {
                    rule.kind = kind.to_owned();
                    rule.first = formula(inside);
                } else {
                    continue;
                }
                let cell = cell_name(first.first_row, first.first_column);
                if rule.kind == "formula" {
                    if rule.first == format!("LEN(TRIM({cell}))=0") {
                        (rule.kind, rule.first) = ("blank".to_owned(), String::new());
                    } else if rule.first == format!("LEN(TRIM({cell}))>0") {
                        (rule.kind, rule.first) = ("not-blank".to_owned(), String::new());
                    }
                }
                rule.style = style(node.attr("apply-style-name").unwrap_or(""));
            }
            "date-is" => {
                let cell = cell_name(first.first_row, first.first_column);
                let week = "TODAY()-WEEKDAY(TODAY())";
                rule.first = match node.attr("date").unwrap_or("") {
                    "today" => format!("INT({cell})=TODAY()"),
                    "yesterday" => format!("INT({cell})=TODAY()-1"),
                    "tomorrow" => format!("INT({cell})=TODAY()+1"),
                    "last-7-days" => {
                        format!("AND(TODAY()-INT({cell})<=6,INT({cell})<=TODAY())")
                    }
                    "last-week" => format!("AND({cell}>{week}-6,INT({cell})<={week})"),
                    "this-week" => format!("AND(INT({cell})>{week},INT({cell})<={week}+7)"),
                    "next-week" => format!("AND(INT({cell})>{week}+7,INT({cell})<={week}+14)"),
                    month @ ("last-month" | "this-month" | "next-month") => {
                        let by = match month {
                            "last-month" => "-1",
                            "next-month" => "1",
                            _ => "0",
                        };
                        format!("AND(MONTH({cell})=MONTH(EDATE(TODAY(),{by})),YEAR({cell})=YEAR(EDATE(TODAY(),{by})))")
                    }
                    "last-year" => format!("YEAR({cell})=YEAR(TODAY())-1"),
                    "this-year" => format!("YEAR({cell})=YEAR(TODAY())"),
                    "next-year" => format!("YEAR({cell})=YEAR(TODAY())+1"),
                    _ => continue,
                };
                rule.kind = "formula".to_owned();
                rule.style = style(node.attr("style").unwrap_or(""));
            }
            "color-scale" | "data-bar" | "icon-set" => {
                rule.kind = match node.name.as_str() {
                    "color-scale" => "scale",
                    "data-bar" => "bars",
                    _ => "icons",
                }
                .to_owned();
                rule.hides_value = node.attr("show-value") == Some("false");
                rule.first = node.attr("icon-set-type").unwrap_or("").to_owned();
                for entry in node.children.iter().filter(|c| !c.name.is_empty()).take(6) {
                    let said = entry.attr("type").unwrap_or("number");
                    let said = said.strip_prefix("auto-").unwrap_or(said);
                    let kind = POINTS
                        .iter()
                        .find(|(_, _, name)| *name == said)
                        .map_or("number", |p| p.0);
                    let value = entry.attr("value").unwrap_or("");
                    budget.text(value.len())?;
                    rule.points.push(Point {
                        kind: kind.to_owned(),
                        value: match kind {
                            "min" | "max" => String::new(),
                            "formula" => from_open_formula(value),
                            _ => value.to_owned(),
                        },
                        color: super::ods::color(entry.attr("color")),
                    });
                }
                if rule.kind == "bars" {
                    if let Some(point) = rule.points.first_mut() {
                        point.color = super::ods::color(node.attr("positive-color"));
                    }
                }
            }
            _ => continue,
        }
        if super::extras::check_rule(&rule).is_ok() {
            out.push(rule);
        }
    }
    Ok(())
}

/// The sheet's rules as `calcext:conditional-formats`. `style` gives the name of the style
/// a rule puts on its cells.
pub(super) fn write_rules(
    sheet: &Sheet,
    style: &mut dyn FnMut(u32) -> String,
    out: &mut String,
) -> Result<(), Error> {
    if sheet.rules.is_empty() {
        return Ok(());
    }
    let named = xml(&format!("'{}'", sheet.name.replace('\'', "''")))?;
    out.push_str("<calcext:conditional-formats>");
    let mut open: Option<&Vec<Range>> = None;
    for rule in &sheet.rules {
        // Rules over the same cells stand together, which is what puts them in an order.
        if open != Some(&rule.ranges) {
            if open.is_some() {
                out.push_str("</calcext:conditional-format>");
            }
            out.push_str("<calcext:conditional-format calcext:target-range-address=\"");
            for (at, range) in rule.ranges.iter().enumerate() {
                if at > 0 {
                    out.push(' ');
                }
                out.s(&named)
                    .s(".")
                    .v(cell_name(range.first_row, range.first_column))
                    .s(":")
                    .s(&named)
                    .s(".")
                    .v(cell_name(range.last_row, range.last_column));
            }
            out.push_str("\">");
            open = Some(&rule.ranges);
        }
        let (row, column) = rule_base(rule);
        let cell = cell_name(row, column);
        let kind = rule.kind.as_str();
        let formula = |text: &str| {
            let open = to_open_formula(text);
            open.strip_prefix("of:=").unwrap_or(&open).to_owned()
        };
        if rule.points.is_empty() {
            let word = WORDS.iter().find(|(k, _)| *k == kind);
            let call = CALLS.iter().find(|(k, _)| *k == kind);
            let sign = SIGNS.iter().find(|(k, _)| *k == kind);
            let value = match (word, call, sign) {
                (Some((_, word)), _, _) => (*word).to_owned(),
                (_, Some((_, call)), _) => match kind {
                    "contains" | "not-contains" | "begins" | "ends" => {
                        format!("{call}(\"{}\")", rule.first.replace('"', "\"\""))
                    }
                    "formula" => format!("{call}({})", formula(&rule.first)),
                    "between" | "not-between" => {
                        format!("{call}({},{})", formula(&rule.first), formula(&rule.second))
                    }
                    _ => format!("{call}({})", rule.rank),
                },
                (_, _, Some((_, sign))) => format!("{sign}{}", formula(&rule.first)),
                _ => {
                    let sign = if kind == "blank" { "=" } else { ">" };
                    format!("formula-is(LEN(TRIM([.{cell}])){sign}0)")
                }
            };
            out.s("<calcext:condition")
                .attr("calcext:apply-style-name", style(rule.style))
                .attr("calcext:value", &xml(&value)?)
                .s(" calcext:base-cell-address=\"")
                .s(&named)
                .s(".")
                .v(&cell)
                .s("\"/>");
            continue;
        }
        let (element, entry) = match kind {
            "scale" => ("calcext:color-scale", "calcext:color-scale-entry"),
            "bars" => ("calcext:data-bar", "calcext:formatting-entry"),
            _ => ("calcext:icon-set", "calcext:formatting-entry"),
        };
        let shade = |point: &Point| {
            if point.color.is_empty() {
                "#638ec6".to_owned()
            } else {
                point.color.clone()
            }
        };
        out.s("<").s(element);
        if kind == "bars" {
            out.s(" calcext:max-length=\"100\" calcext:negative-color=\"#ff0000\" calcext:axis-color=\"#000000\"")
                .attr("calcext:positive-color", shade(&rule.points[0]));
        }
        if kind == "icons" {
            out.attr("calcext:icon-set-type", &rule.first);
        }
        if rule.hides_value && kind != "scale" {
            out.push_str(" calcext:show-value=\"false\"");
        }
        out.push('>');
        for point in &rule.points {
            let said = POINTS.iter().find(|(k, _, _)| *k == point.kind);
            let value = match point.kind.as_str() {
                "min" | "max" => "0".to_owned(),
                "formula" => formula(&point.value),
                _ => point.value.clone(),
            };
            out.s("<")
                .s(entry)
                .attr("calcext:value", &xml(&value)?)
                .attr("calcext:type", said.map_or("number", |p| p.2));
            if kind == "scale" {
                out.attr("calcext:color", shade(point));
            }
            out.push_str("/>");
        }
        out.s("</").s(element).s(">");
    }
    out.push_str("</calcext:conditional-format></calcext:conditional-formats>");
    Ok(())
}
