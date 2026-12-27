//! `.odt` read in detail, into [`crate::text::OfficeText`].

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::docx_text::{bullet, one_of_each, OWN};
use crate::flow::Flow;
use crate::looks::{tabs_said, Line, Tab};
use crate::raw::{parse, Elem, Scope};
use crate::text::{
    pattern_said, points, said, Block, Cell, Comment, Format, Image, Kept, Level, List, Note,
    OfficeText, Part, Row, Run, Section, Style,
};
use crate::{image_type, mathml, resolve, Budget, Error, Parts, Seen};

const NESTING: usize = 48;
const MAX_REPEATED: usize = 1000;
/// The end of the name of a list's ticked twin.
pub(crate) const CHECKED: &str = "-checked";

fn length(value: Option<&str>) -> Option<f64> {
    let value = value?.trim();
    let split = value
        .find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+')))
        .unwrap_or(value.len());
    let number: f64 = value[..split].parse().ok()?;
    let scale = match &value[split..] {
        "pt" => 1.0,
        "in" | "inch" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "px" => 0.75,
        "pc" => 12.0,
        "" if number == 0.0 => 1.0,
        _ => return None,
    };
    Some(points(number * scale)).filter(|v| v.abs() <= 100_000.0)
}

fn percent(value: &str) -> Option<f64> {
    value.strip_suffix('%')?.trim().parse().ok()
}

fn put(format: &mut Format, key: &str, value: impl Into<String>) {
    format.insert(key.to_owned(), value.into());
}

fn color(value: &str) -> Option<String> {
    (value.len() == 7
        && value.starts_with('#')
        && value.bytes().skip(1).all(|b| b.is_ascii_hexdigit()))
    .then(|| value.to_ascii_lowercase())
}

/// A style's name as its owner wrote it: `_20_` is a space.
pub(crate) fn decoded(name: &str) -> String {
    let mut out = String::new();
    let mut rest = name;
    while let Some(at) = rest.find('_') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let code = rest[1..]
            .find('_')
            .filter(|end| (1..=6).contains(end))
            .and_then(|end| {
                let hex = &rest[1..=end];
                let c = char::from_u32(u32::from_str_radix(hex, 16).ok()?)?;
                Some((c, end + 2))
            });
        match code {
            Some((c, skip)) => {
                out.push(c);
                rest = &rest[skip..];
            }
            None => {
                out.push('_');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Default)]
struct OStyle {
    family: String,
    parent: String,
    format: Format,
    /// A font size that is a share of the parent's.
    relative_size: Option<f64>,
    master: String,
    page_number: Option<i64>,
    break_after: bool,
    width: f64,
    wrap: Option<&'static str>,
    columns: usize,
    column_gap: f64,
}

/// The styles one file's text refers to: its automatic ones first.
#[derive(Default)]
struct Automatic {
    styles: HashMap<(String, String), OStyle>,
    /// Everything named, for kept pieces.
    raw: HashMap<String, Vec<Elem>>,
    scope: Scope,
    patterns: HashMap<String, String>,
}

struct Region {
    inserted: bool,
    who: (String, String),
    removed: Option<Elem>,
}

struct Reading<'a, 'b> {
    parts: &'a mut dyn Parts,
    budget: &'b mut Budget,
    types: HashMap<String, String>,
    fonts: HashMap<String, String>,
    common: HashMap<(String, String), OStyle>,
    roles: HashMap<String, String>,
    code: Vec<String>,
    automatic: Automatic,
    lists: HashMap<String, Vec<Level>>,
    list_order: Vec<String>,
    used_lists: HashSet<String>,
    outline: Vec<Level>,
    masters: HashMap<String, Section>,
    text: OfficeText,
    images: HashMap<String, i64>,
    flow: Flow,
    regions: HashMap<String, Region>,
    ended: HashSet<String>,
    /// Whether white space here would add to white space before it.
    spaced: bool,
    section: Section,
    in_section: bool,
    waiting_break: bool,
    begun: bool,
    in_note: bool,
}

#[derive(Clone, Default)]
struct Look {
    format: Format,
    link: String,
}

fn text_format(node: &Elem, fonts: &HashMap<String, String>, style: &mut OStyle) {
    let format = &mut style.format;
    let mut language = String::new();
    let mut country = String::new();
    let mut script = String::new();
    let mut tag = String::new();
    for (name, value) in &node.attributes {
        let value = value.as_str();
        let yes = |b: bool| if b { "true" } else { "false" };
        match name.short.as_str() {
            "fo:font-weight" => {
                let bold = value == "bold" || value.parse::<u32>().is_ok_and(|w| w >= 600);
                put(format, "bold", yes(bold));
            }
            "fo:font-style" => put(format, "italic", yes(value != "normal")),
            "style:text-underline-style" => put(format, "underline", yes(value != "none")),
            "style:text-line-through-style" => put(format, "strike", yes(value != "none")),
            "fo:font-variant" => put(format, "small_caps", yes(value == "small-caps")),
            "fo:text-transform" => put(format, "all_caps", yes(value == "uppercase")),
            "text:display" => put(format, "hidden", yes(value == "none")),
            "style:text-position" => {
                let first = value.split_whitespace().next().unwrap_or("");
                let raised = percent(first).unwrap_or(0.0);
                let position = if first == "super" || raised > 0.0 {
                    "super"
                } else if first == "sub" || raised < 0.0 {
                    "sub"
                } else {
                    "normal"
                };
                put(format, "position", position);
            }
            "fo:font-size" => match percent(value) {
                Some(share) => style.relative_size = Some(share / 100.0),
                None => {
                    if let Some(size) = length(Some(value)).filter(|s| *s > 0.0) {
                        put(format, "size", said(size));
                    }
                }
            },
            "style:font-name" => {
                let family = fonts
                    .get(value)
                    .cloned()
                    .unwrap_or_else(|| value.to_owned());
                put(format, "font", family);
            }
            "fo:font-family" => {
                let family = value.split(',').next().unwrap_or("").trim();
                put(format, "font", family.trim_matches(['\'', '"']));
            }
            "fo:letter-spacing" => {
                if value == "normal" {
                    put(format, "letter_spacing", "0");
                } else if let Some(value) = length(Some(value)) {
                    put(format, "letter_spacing", said(value));
                }
            }
            "fo:color" => {
                if let Some(color) = color(value) {
                    put(format, "color", color);
                }
            }
            "fo:background-color" => match color(value) {
                Some(color) => put(format, "highlight", color),
                None => put(format, "highlight", "none"),
            },
            "fo:language" => value.clone_into(&mut language),
            "fo:country" => value.clone_into(&mut country),
            "fo:script" => value.clone_into(&mut script),
            "style:rfc-language-tag" => value.clone_into(&mut tag),
            _ => {}
        }
    }
    if !language.is_empty() && language != "none" && language != "zxx" {
        for part in [script, country] {
            if !part.is_empty() && part != "none" {
                language.push('-');
                language.push_str(&part);
            }
        }
        if crate::text::language(&tag) {
            language = tag;
        }
        if crate::text::language(&language) {
            put(format, "language", language);
        }
    }
}

fn paragraph_format(node: &Elem, style: &mut OStyle) {
    let format = &mut style.format;
    for (name, value) in &node.attributes {
        let value = value.as_str();
        match name.short.as_str() {
            "fo:text-align" => {
                let align = match value {
                    "center" => "center",
                    "end" | "right" => "end",
                    "justify" => "justify",
                    _ => "start",
                };
                put(format, "align", align);
            }
            "fo:margin-left" | "fo:margin-right" | "fo:margin-top" | "fo:margin-bottom"
            | "fo:text-indent" => {
                let key = match name.local.as_str() {
                    "margin-left" => "indent_left",
                    "margin-right" => "indent_right",
                    "margin-top" => "space_before",
                    "margin-bottom" => "space_after",
                    _ => "indent_first",
                };
                if let Some(value) = length(Some(value)) {
                    put(format, key, said(value));
                }
            }
            "fo:line-height" => {
                if let Some(share) = percent(value) {
                    let times = (share * 100.0).round() / 10_000.0;
                    if times > 0.0 {
                        put(format, "line_height", times.to_string());
                    }
                } else if let Some(exact) = length(Some(value)) {
                    put(format, "line_height", format!("={}", said(exact)));
                }
            }
            "style:line-height-at-least" => {
                if let Some(least) = length(Some(value)) {
                    put(format, "line_height", format!(">={}", said(least)));
                }
            }
            "fo:keep-with-next" => put(
                format,
                "keep_next",
                if value == "always" { "true" } else { "false" },
            ),
            "fo:keep-together" => put(
                format,
                "keep_together",
                if value == "always" { "true" } else { "false" },
            ),
            "fo:break-before" => put(
                format,
                "page_break_before",
                if value == "page" { "true" } else { "false" },
            ),
            "style:contextual-spacing" => put(
                format,
                "contextual_spacing",
                if value == "true" { "true" } else { "false" },
            ),
            "fo:break-after" => style.break_after = value == "page",
            "fo:background-color" => {
                if let Some(color) = color(value) {
                    put(format, "background", color);
                }
            }
            "style:writing-mode" => match value {
                "rl-tb" | "rl" => put(format, "direction", "rtl"),
                "lr-tb" | "lr" => put(format, "direction", "ltr"),
                _ => {}
            },
            "style:page-number" => style.page_number = value.parse().ok(),
            "style:tab-stop-distance" => {
                if let Some(distance) = length(Some(value)).filter(|v| *v > 0.0) {
                    put(format, "tab_distance", said(distance));
                }
            }
            _ => {}
        }
    }
    lines(node, true, format);
    match node.attr("style:join-border") {
        Some("false") => {
            if let Some(top) = format.get("border_top").cloned() {
                put(format, "border_between", top);
            }
        }
        Some("true") => put(format, "border_between", "none"),
        _ => {}
    }
    if let Some(stops) = node.child("style:tab-stops") {
        let stops: Vec<Tab> = stops.all("style:tab-stop").filter_map(tab).collect();
        put(format, "tabs", tabs_said(&stops));
    }
}

fn tab(node: &Elem) -> Option<Tab> {
    let kind = match node.attr("style:type") {
        Some("center") => "center",
        Some("right") => "right",
        Some("char") => "decimal",
        _ => "left",
    };
    let fill = match node.attr("style:leader-style") {
        None | Some("none") => match node.attr("style:leader-text").map(str::trim) {
            Some(".") => "dots",
            Some("-") => "dashes",
            Some("_") => "line",
            _ => "",
        },
        Some("dotted") => "dots",
        Some("dash" | "long-dash" | "dot-dash" | "dot-dot-dash") => "dashes",
        Some(_) => "line",
    };
    Some(Tab {
        at: length(node.attr("style:position"))?,
        kind: kind.into(),
        fill: fill.into(),
    })
}

const SIDES: [&str; 4] = ["top", "left", "bottom", "right"];

/// The lines around a paragraph or a cell, and how far its words are from them.
fn lines(node: &Elem, paragraph: bool, format: &mut Format) {
    let of = |name: &str, side: &str| {
        node.attr(&format!("{name}-{side}"))
            .or_else(|| node.attr(name))
    };
    for side in SIDES {
        let padding = length(of("fo:padding", side)).map(|v| v.max(0.0));
        if let Some(value) = of("fo:border", side) {
            let widths = of("style:border-line-width", side);
            let line = line(value, widths, padding.filter(|_| paragraph));
            put(format, &format!("border_{side}"), line);
        }
        // Three points all around is what the writer gives cells that say nothing.
        let unsaid = node.attr("fo:padding") == Some("3pt");
        if let Some(padding) = padding.filter(|_| !paragraph && !unsaid) {
            put(format, &format!("padding_{side}"), said(padding));
        }
    }
}

fn line(value: &str, widths: Option<&str>, space: Option<f64>) -> String {
    let mut width = 0.75;
    let mut style = "none";
    let mut shade = "#000000".to_owned();
    for part in value.split_whitespace() {
        if let Some(points) = length(Some(part)) {
            width = points;
        } else if let Some(color) = color(part) {
            shade = color;
        } else {
            style = match part {
                "thin" => continue,
                "medium" => {
                    width = 1.5;
                    continue;
                }
                "thick" => {
                    width = 3.0;
                    continue;
                }
                "none" | "hidden" => "none",
                "double" => "double",
                "dotted" => "dotted",
                "dashed" | "fine-dashed" | "dash-dot" | "dash-dot-dot" => "dashed",
                part if part.contains("double") || part.starts_with("th") => "double",
                _ => "single",
            };
        }
    }
    if style == "none" || width <= 0.0 {
        return "none".into();
    }
    if style == "double" {
        let first = widths.and_then(|w| length(w.split_whitespace().next()));
        width = first.unwrap_or(width / 3.0);
    }
    Line {
        style: style.into(),
        width,
        color: shade,
        space: space.unwrap_or(0.0),
    }
    .said()
}

fn style_of(node: &Elem, fonts: &HashMap<String, String>) -> OStyle {
    let mut style = OStyle {
        family: node.attr("style:family").unwrap_or("").to_owned(),
        parent: node
            .attr("style:parent-style-name")
            .unwrap_or("")
            .to_owned(),
        master: node.attr("style:master-page-name").unwrap_or("").to_owned(),
        columns: 1,
        ..OStyle::default()
    };
    if let Some(level) = node
        .attr("style:default-outline-level")
        .and_then(|v| v.parse::<usize>().ok())
        .filter(|l| (1..=9).contains(l))
    {
        put(&mut style.format, "outline", level.to_string());
    }
    for properties in &node.children {
        match properties.short() {
            "style:text-properties" => text_format(properties, fonts, &mut style),
            "style:paragraph-properties" => paragraph_format(properties, &mut style),
            "style:table-properties" => {
                match properties.attr("table:align") {
                    Some("center") => put(&mut style.format, "align", "center"),
                    Some("right") => put(&mut style.format, "align", "end"),
                    _ => {}
                }
                style.page_number = properties
                    .attr("style:page-number")
                    .and_then(|v| v.parse().ok());
                if let Some(color) = properties.attr("fo:background-color").and_then(color) {
                    put(&mut style.format, "background", color);
                }
                if let Some(share) = properties.attr("style:rel-width").and_then(percent) {
                    let share = share.clamp(1.0, 100.0);
                    put(&mut style.format, "width", format!("{}%", said(share)));
                }
                let indent = length(properties.attr("fo:margin-left")).filter(|v| *v != 0.0);
                if let Some(indent) = indent {
                    put(&mut style.format, "indent_left", said(indent));
                }
            }
            "style:table-row-properties" => {
                if let Some(color) = properties.attr("fo:background-color").and_then(color) {
                    put(&mut style.format, "background", color);
                }
                for (name, sign) in [("style:min-row-height", ">="), ("style:row-height", "=")] {
                    if let Some(height) = length(properties.attr(name)).filter(|v| *v > 0.0) {
                        put(
                            &mut style.format,
                            "height",
                            format!("{sign}{}", said(height)),
                        );
                    }
                }
                if properties.attr("fo:keep-together") == Some("always") {
                    put(&mut style.format, "keep_together", "true");
                }
            }
            "style:table-column-properties" => {
                style.width = length(properties.attr("style:column-width")).unwrap_or(0.0);
            }
            "style:table-cell-properties" => {
                if let Some(color) = properties.attr("fo:background-color").and_then(color) {
                    put(&mut style.format, "background", color);
                }
                match properties.attr("style:vertical-align") {
                    Some("middle") => put(&mut style.format, "align", "middle"),
                    Some("bottom") => put(&mut style.format, "align", "bottom"),
                    _ => {}
                }
                lines(properties, false, &mut style.format);
            }
            "style:graphic-properties" => {
                let wraps = !matches!(
                    properties.attr("style:wrap"),
                    None | Some("none" | "run-through")
                );
                style.wrap = match properties.attr("style:horizontal-pos") {
                    Some("left" | "from-left") if wraps => Some("left"),
                    Some("right") if wraps => Some("right"),
                    _ => None,
                };
            }
            "style:section-properties" => {
                if let Some((count, gap)) = columns(properties) {
                    style.columns = count;
                    style.column_gap = gap;
                }
            }
            _ => {}
        }
    }
    style
}

fn columns(properties: &Elem) -> Option<(usize, f64)> {
    let columns = properties.child("style:columns")?;
    let count = columns
        .attr("fo:column-count")
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 45);
    let gap = length(columns.attr("fo:column-gap")).or_else(|| {
        // Older files give each column its own margins.
        let first = columns.child("style:column")?;
        length(first.attr("fo:end-indent")).map(|half| half * 2.0)
    });
    Some((count, gap.unwrap_or(0.0)))
}

/// The number as text with `%1` for each counter it shows.
fn level_text(node: &Elem, at: usize, format: &str) -> String {
    let own = node
        .attributes
        .iter()
        .find(|(n, _)| n.local == "num-list-format")
        .map(|(_, v)| v.as_str());
    if let Some(own) = own.filter(|o| !o.is_empty()) {
        let mut out = String::new();
        let mut rest = own;
        while let Some(at) = rest.find('%') {
            out.push_str(&rest[..=at]);
            rest = &rest[at + 1..];
            if let Some(end) = rest.find('%').filter(|e| *e <= 2) {
                out.push_str(&rest[..end]);
                rest = &rest[end + 1..];
            }
        }
        out.push_str(rest);
        return out;
    }
    let mut out = node.attr("style:num-prefix").unwrap_or("").to_owned();
    if format != "none" {
        let shown = node
            .attr("text:display-levels")
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(1)
            .clamp(1, at + 1);
        let numbers: Vec<String> = (at + 1 - shown..=at)
            .map(|l| format!("%{}", l + 1))
            .collect();
        out.push_str(&numbers.join("."));
    }
    out.push_str(node.attr("style:num-suffix").unwrap_or(""));
    out
}

fn levels_of(node: &Elem) -> Vec<Level> {
    let mut levels: Vec<Level> = Vec::new();
    for level in &node.children {
        let at = level
            .attr("text:level")
            .and_then(|v| v.parse::<usize>().ok())
            .filter(|v| (1..=9).contains(v));
        let Some(at) = at else {
            continue;
        };
        while levels.len() < at {
            levels.push(Level {
                kind: "number".into(),
                format: "none".into(),
                start: 1,
                ..Level::default()
            });
        }
        let made = &mut levels[at - 1];
        if level.is("text:list-level-style-number") || level.is("text:outline-level-style") {
            made.kind = "number".into();
            made.format = match level.attr("style:num-format").unwrap_or("") {
                "" => "none",
                "a" => "lower-letter",
                "A" => "upper-letter",
                "i" => "lower-roman",
                "I" => "upper-roman",
                _ => "decimal",
            }
            .into();
            made.text = level_text(level, at - 1, &made.format);
            made.start = level
                .attr("text:start-value")
                .and_then(|v| v.parse().ok())
                .unwrap_or(1);
        } else {
            let font = level
                .child("style:text-properties")
                .and_then(|p| {
                    p.attr("style:font-name")
                        .or_else(|| p.attr("fo:font-family"))
                })
                .unwrap_or("");
            made.text = bullet(level.attr("text:bullet-char").unwrap_or("•"), font);
            made.kind = if matches!(made.text.as_str(), "☐" | "☑" | "☒") {
                "check"
            } else {
                "bullet"
            }
            .into();
            made.format.clear();
        }
        if let Some(properties) = level.child("style:list-level-properties") {
            let aligned = properties.child("style:list-level-label-alignment");
            if let Some(aligned) = aligned {
                made.indent = length(aligned.attr("fo:margin-left")).unwrap_or(0.0);
                made.hanging = points(-length(aligned.attr("fo:text-indent")).unwrap_or(0.0));
            } else {
                let before = length(properties.attr("text:space-before")).unwrap_or(0.0);
                let label = length(properties.attr("text:min-label-width")).unwrap_or(0.0);
                made.indent = points(before + label);
                made.hanging = label;
            }
        }
    }
    levels
}

fn role(name: &str, family: &str) -> String {
    match family {
        "text" => crate::docx_text::role(name, "character", false),
        "paragraph" => crate::docx_text::role(name, family, name.eq_ignore_ascii_case("standard")),
        _ => String::new(),
    }
}

fn pattern_of(node: &Elem) -> String {
    let mut out: Vec<(bool, String)> = Vec::new();
    // Hours of a day in two halves, when the time says which half.
    let half = node.find("number:am-pm").is_some();
    for piece in &node.children {
        let long = piece.attr("number:style") == Some("long");
        let written = piece.attr("number:textual") == Some("true");
        let said = match (piece.short(), long, written) {
            ("number:day", false, _) => "d",
            ("number:day", true, _) => "dd",
            ("number:day-of-week", false, _) => "ddd",
            ("number:day-of-week", true, _) => "dddd",
            ("number:month", false, false) => "M",
            ("number:month", true, false) => "MM",
            ("number:month", false, true) => "MMM",
            ("number:month", true, true) => "MMMM",
            ("number:year", false, _) => "yy",
            ("number:year", true, _) => "yyyy",
            ("number:hours", false, _) if half => "h",
            ("number:hours", true, _) if half => "hh",
            ("number:hours", false, _) => "H",
            ("number:hours", true, _) => "HH",
            ("number:minutes", false, _) => "m",
            ("number:minutes", true, _) => "mm",
            ("number:seconds", false, _) => "s",
            ("number:seconds", true, _) => "ss",
            ("number:am-pm", ..) => "am/pm",
            ("number:text", ..) => {
                out.push((true, piece.text_content()));
                continue;
            }
            _ => continue,
        };
        out.push((false, said.to_owned()));
    }
    pattern_said(&out)
}

fn word(node: &Elem, name: &str) -> String {
    node.child(name).map(Elem::text_content).unwrap_or_default()
}

/// The words a piece shows, a paragraph to a line.
fn shown(node: &Elem) -> String {
    fn walk(node: &Elem, out: &mut String) {
        for child in &node.children {
            if child.is_text() {
                if !child.text.trim().is_empty() || !out.is_empty() {
                    out.push_str(&child.text);
                }
                continue;
            }
            match child.short() {
                "svg:desc"
                | "svg:title"
                | "office:annotation"
                | "draw:enhanced-geometry"
                | "office:binary-data" => {}
                "text:s" => out.push(' '),
                "text:tab" => out.push('\t'),
                "text:line-break" => out.push('\n'),
                "text:p" | "text:h" => {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    walk(child, out);
                }
                _ => walk(child, out),
            }
        }
    }
    let mut out = String::new();
    walk(node, &mut out);
    out.trim_end().to_owned()
}

/// Which stretch of the document's own text this is, or a place inside something.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Body,
    Inside,
}

struct InList {
    list: String,
    checked: bool,
    level: usize,
    /// The number the next first item starts from, for a list that begins again.
    restart: Option<i64>,
}

impl Reading<'_, '_> {
    fn style(&self, family: &str, name: &str) -> Option<(&OStyle, bool)> {
        let key = (family.to_owned(), name.to_owned());
        match self.automatic.styles.get(&key) {
            Some(style) => Some((style, true)),
            None => self.common.get(&key).map(|s| (s, false)),
        }
    }

    /// What a use of a style says itself, and the named style it stands on.
    fn direct(&self, family: &str, name: &str) -> (OStyle, String) {
        let mut seen = Seen::new();
        let mut chain: Vec<&OStyle> = Vec::new();
        let mut next = name;
        loop {
            match self.style(family, next) {
                Some((style, true)) if seen.insert(next.to_owned()) && chain.len() < 32 => {
                    chain.push(style);
                    next = &style.parent;
                }
                _ => break,
            }
        }
        let mut out = OStyle::default();
        for style in chain.iter().rev() {
            out.format.extend(style.format.clone());
            if let Some(share) = style.relative_size {
                let size = self
                    .size_of(family, &style.parent)
                    .map(|size| said(size * share));
                if let Some(size) = size {
                    put(&mut out.format, "size", size);
                }
            }
            if !style.master.is_empty() {
                out.master.clone_from(&style.master);
            }
            out.page_number = style.page_number.or(out.page_number);
            out.break_after |= style.break_after;
            out.wrap = style.wrap.or(out.wrap);
            if style.width > 0.0 {
                out.width = style.width;
            }
            out.columns = style.columns;
            out.column_gap = style.column_gap;
        }
        (out, next.to_owned())
    }

    fn size_of(&self, family: &str, name: &str) -> Option<f64> {
        let mut seen = Seen::new();
        let mut share = 1.0;
        let mut next = name.to_owned();
        while seen.insert(next.clone()) && seen.len() < 32 {
            let Some((style, _)) = self.style(family, &next) else {
                break;
            };
            if let Some(size) = crate::text::number(&style.format, "size") {
                return Some(size * share);
            }
            share *= style.relative_size.unwrap_or(1.0);
            next.clone_from(&style.parent);
        }
        crate::text::number(&self.text.defaults, "size").map(|s| s * share)
    }

    fn emit(&mut self, runs: &mut Vec<Run>, mut run: Run, look: &Look) -> Result<(), Error> {
        run.link.clone_from(&look.link);
        if matches!(run.kind.as_str(), "text" | "field" | "reference") {
            let own = std::mem::replace(&mut run.format, look.format.clone());
            run.format.extend(own);
        }
        self.budget
            .item(run.text.len() + run.link.len() + run.target.len() + run.alt.len())?;
        self.flow.push(runs, run);
        Ok(())
    }

    /// White space counts once, and not at a paragraph's start.
    fn collapsed(&mut self, text: &str) -> String {
        let mut out = String::with_capacity(text.len());
        for c in text.chars() {
            if matches!(c, ' ' | '\t' | '\n' | '\r') {
                if !self.spaced {
                    out.push(' ');
                }
                self.spaced = true;
            } else {
                out.push(c);
                self.spaced = false;
            }
        }
        out
    }

    fn span(&self, look: &Look, name: &str) -> Look {
        let (direct, named) = self.direct("text", name);
        let mut out = look.clone();
        if self
            .common
            .contains_key(&("text".to_owned(), named.clone()))
        {
            let id = decoded(&named);
            if named == "Office-code" || self.code.contains(&id) {
                put(&mut out.format, "code", "true");
            } else if !named.starts_with(OWN) {
                put(&mut out.format, "style", id);
            }
        }
        out.format.extend(direct.format);
        out
    }

    fn mark(&mut self, child: &Elem, runs: Option<&mut Vec<Run>>) -> Result<bool, Error> {
        let name = child.attr("text:name").unwrap_or("");
        match child.short() {
            "text:bookmark-start" => self.flow.open_bookmark(name),
            "text:bookmark-end" => self.flow.close_bookmark(name, runs),
            "text:bookmark" => {
                self.flow.open_bookmark(name);
                self.flow.close_bookmark(name, runs);
            }
            "office:annotation-end" => {
                let name = child.attr("office:name").unwrap_or("").to_owned();
                self.flow.close_comment(&name, runs);
            }
            "office:annotation" => {
                let name = child.attr("office:name").unwrap_or("").to_owned();
                let id = if name.is_empty() {
                    format!("unnamed {}", self.text.comments.len())
                } else {
                    name.clone()
                };
                let local = |wanted: &str| {
                    child
                        .attributes
                        .iter()
                        .find(|(n, _)| n.local == wanted)
                        .map_or("", |(_, v)| v.as_str())
                };
                let parent = local("parent-name").to_owned();
                let resolved = local("resolved") == "true";
                let blocks = self.story(&child.children)?;
                self.text.comments.push(Comment {
                    id: id.clone(),
                    author: word(child, "dc:creator"),
                    date: word(child, "dc:date"),
                    parent: parent.clone(),
                    resolved,
                    blocks,
                });
                if parent.is_empty() {
                    self.flow.open_comment(&id);
                    if !self.ended.contains(&name) {
                        self.flow.close_comment(&id, runs);
                    }
                }
            }
            "text:change-start" => {
                let id = child.attr("text:change-id").unwrap_or("");
                if let Some(region) = self.regions.get(id).filter(|r| r.inserted) {
                    self.flow.inserted.push(region.who.clone());
                }
            }
            "text:change-end" => {
                let id = child.attr("text:change-id").unwrap_or("");
                if let Some(region) = self.regions.get(id).filter(|r| r.inserted) {
                    let at = self.flow.inserted.iter().rposition(|w| *w == region.who);
                    if let Some(at) = at {
                        self.flow.inserted.remove(at);
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn inline(
        &mut self,
        node: &Elem,
        look: &Look,
        runs: &mut Vec<Run>,
        depth: usize,
    ) -> Result<(), Error> {
        if depth > NESTING * 2 {
            return Err(Error::limit("levels of nesting"));
        }
        for child in &node.children {
            if child.is_text() {
                let text = self.collapsed(&child.text);
                self.emit(runs, Run::text(text), look)?;
                continue;
            }
            if self.mark(child, Some(runs))? {
                continue;
            }
            match child.short() {
                "text:span" => {
                    let look = self.span(look, child.attr("text:style-name").unwrap_or(""));
                    self.inline(child, &look, runs, depth + 1)?;
                }
                "text:a" | "draw:a" => {
                    let mut look = look.clone();
                    child
                        .attr("xlink:href")
                        .unwrap_or("")
                        .clone_into(&mut look.link);
                    self.inline(child, &look, runs, depth + 1)?;
                }
                "text:s" => {
                    let count = child
                        .attr("text:c")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1)
                        .min(10_000);
                    self.spaced = false;
                    self.emit(runs, Run::text(" ".repeat(count)), look)?;
                }
                "text:tab" => {
                    self.spaced = false;
                    self.emit(runs, Run::text("\t"), look)?;
                }
                "text:line-break" => {
                    self.spaced = false;
                    self.emit(runs, Run::text("\n"), look)?;
                }
                "text:change" => {
                    let id = child.attr("text:change-id").unwrap_or("");
                    let Some(region) = self.regions.get(id) else {
                        continue;
                    };
                    let (Some(removed), who) = (region.removed.clone(), region.who.clone()) else {
                        continue;
                    };
                    self.flow.deleted.push(who);
                    let mut paragraphs = Vec::new();
                    removed.walk(&mut |n| {
                        if n.is("text:p") || n.is("text:h") {
                            paragraphs.push(n);
                        }
                    });
                    let held = self.spaced;
                    for (at, p) in paragraphs.into_iter().enumerate() {
                        if at > 0 {
                            self.emit(runs, Run::text("\n"), look)?;
                        }
                        self.spaced = true;
                        // Only the words of what is inside it, not what stands under them.
                        self.inline(p, look, runs, depth + 1)?;
                    }
                    self.spaced = held;
                    self.flow.deleted.pop();
                }
                "text:note" if !self.in_note => {
                    let kind = if child.attr("text:note-class") == Some("endnote") {
                        "endnote"
                    } else {
                        "footnote"
                    };
                    let id = format!("{kind}-{}", self.text.notes.len());
                    self.in_note = true;
                    let blocks = match child.child("text:note-body") {
                        Some(body) => self.story(&body.children),
                        None => Ok(Vec::new()),
                    };
                    self.in_note = false;
                    self.text.notes.push(Note {
                        id: id.clone(),
                        kind: kind.into(),
                        blocks: blocks?,
                    });
                    let run = Run {
                        kind: kind.into(),
                        target: id,
                        ..Run::default()
                    };
                    self.spaced = false;
                    self.emit(runs, run, look)?;
                }
                "draw:frame" => {
                    let run = self.frame(child)?;
                    self.spaced = false;
                    self.emit(runs, run, look)?;
                }
                "text:ruby" => {
                    if let Some(base) = child.child("text:ruby-base") {
                        self.inline(base, look, runs, depth + 1)?;
                    }
                }
                "text:meta" => self.inline(child, look, runs, depth + 1)?,
                "text:soft-page-break"
                | "text:reference-mark"
                | "text:reference-mark-start"
                | "text:reference-mark-end"
                | "text:toc-mark"
                | "text:toc-mark-start"
                | "text:toc-mark-end"
                | "text:alphabetical-index-mark"
                | "text:alphabetical-index-mark-start"
                | "text:alphabetical-index-mark-end" => {}
                name if name.starts_with("draw:") => {
                    let run = self.keep_run(child, "Drawing")?;
                    self.spaced = false;
                    self.emit(runs, run, look)?;
                }
                name if name.starts_with("text:") || name.starts_with("presentation:") => {
                    if let Some(run) = self.field(child) {
                        self.emit(runs, run, look)?;
                    } else {
                        let run = self.keep_run(child, "Field")?;
                        self.emit(runs, run, look)?;
                    }
                    self.spaced = false;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn field(&self, node: &Elem) -> Option<Run> {
        let mut run = Run {
            kind: "field".into(),
            text: node.text_content(),
            ..Run::default()
        };
        run.target = match node.short() {
            "text:page-number" => "page".into(),
            "text:page-count" => "pages".into(),
            "text:title" => "title".into(),
            "text:initial-creator" | "text:author-name" => "author".into(),
            "text:date" => {
                let pattern = node
                    .attr("style:data-style-name")
                    .and_then(|n| self.automatic.patterns.get(n));
                if let Some(pattern) = pattern.filter(|p| !p.is_empty()) {
                    put(&mut run.format, "pattern", pattern.clone());
                }
                if node.attr("text:fixed") == Some("true") {
                    "date-fixed".into()
                } else {
                    "date".into()
                }
            }
            "text:sequence" => {
                let name = node.attr("text:name").unwrap_or("Text");
                format!("=SEQ {name} \\* ARABIC")
            }
            "text:bookmark-ref" => {
                run.kind = "reference".into();
                let name = node.attr("text:ref-name").unwrap_or("");
                if node.attr("text:reference-format") == Some("page") {
                    format!("page:{name}")
                } else {
                    name.to_owned()
                }
            }
            _ => return None,
        };
        Some(run)
    }

    fn frame(&mut self, frame: &Elem) -> Result<Run, Error> {
        let mut alt = word(frame, "svg:desc");
        if alt.is_empty() {
            alt = word(frame, "svg:title");
        }
        let object = frame.child("draw:object");
        if let Some(href) = object.and_then(|o| o.attr("xlink:href")) {
            let folder = resolve("content.xml", href);
            if let Some(data) = self
                .budget
                .part(self.parts, &format!("{folder}/content.xml"))?
            {
                let tree = parse(&data)?;
                if tree.root.name.local == "math" {
                    if let Some(math) = mathml::read(&tree.root) {
                        let display = tree
                            .root
                            .attributes
                            .iter()
                            .any(|(n, v)| n.local == "display" && v == "block");
                        return Ok(Run {
                            kind: "equation".into(),
                            text: mathml::words(&math),
                            target: mathml::write(&math, display),
                            ..Run::default()
                        });
                    }
                    return self.keep_run(frame, "Equation");
                }
                if tree.root.find("office:chart").is_some() {
                    return self.keep_run(frame, "Chart");
                }
            }
            return self.keep_run(frame, "Embedded object");
        }
        if object.is_some() || frame.child("draw:object-ole").is_some() {
            return self.keep_run(frame, "Embedded object");
        }
        if frame.child("draw:text-box").is_some() {
            return self.keep_run(frame, "Text box");
        }
        let Some(image) = frame.child("draw:image") else {
            return self.keep_run(frame, "Drawing");
        };
        let mut item = -1;
        if let Some(href) = image.attr("xlink:href") {
            if href.contains("://") {
                let mut run = self.keep_run(frame, "Linked picture")?;
                run.text = alt;
                return Ok(run);
            }
            item = self.picture(&resolve("content.xml", href))?;
        } else if let Some(data) = image.child("office:binary-data") {
            if let Some(data) = crate::odf::base64(&data.text_content()) {
                self.budget.image(data.len())?;
                self.text.images.push(Image {
                    content_type: sniffed(&data).to_owned(),
                    data,
                });
                item = self.text.images.len() as i64 - 1;
            }
        }
        if item < 0 {
            return self.keep_run(frame, "Drawing");
        }
        let mut run = Run {
            kind: "image".into(),
            item,
            alt,
            width: length(frame.attr("svg:width")).unwrap_or(0.0).max(0.0),
            height: length(frame.attr("svg:height")).unwrap_or(0.0).max(0.0),
            ..Run::default()
        };
        if frame.attr("text:anchor-type") != Some("as-char") {
            let (style, _) = self.direct("graphic", frame.attr("draw:style-name").unwrap_or(""));
            if let Some(side) = style.wrap {
                put(&mut run.format, "wrap", side);
            }
        }
        Ok(run)
    }

    fn picture(&mut self, name: &str) -> Result<i64, Error> {
        if let Some(at) = self.images.get(name) {
            return Ok(*at);
        }
        let Some(data) = self.budget.part(self.parts, name)? else {
            return Ok(-1);
        };
        self.budget.image(data.len())?;
        let known = self.types.get(name).filter(|t| !t.is_empty()).cloned();
        self.text.images.push(Image {
            content_type: known.unwrap_or_else(|| image_type(name).to_owned()),
            data,
        });
        let at = self.text.images.len() as i64 - 1;
        self.images.insert(name.to_owned(), at);
        Ok(at)
    }

    fn keep_run(&mut self, node: &Elem, label: &str) -> Result<Run, Error> {
        let text = shown(node);
        Ok(Run {
            kind: "kept".into(),
            item: self.keep(node, label, &text)?,
            text,
            ..Run::default()
        })
    }

    /// Carries a piece as it stands, with the styles it names and the files it reaches.
    fn keep(&mut self, node: &Elem, label: &str, text: &str) -> Result<i64, Error> {
        let mut node = node.clone();
        // The styles the piece names, and those these name.
        let mut order: Vec<String> = Vec::new();
        let mut waiting: Vec<Elem> = Vec::new();
        {
            let automatic = &self.automatic;
            let mut see = |element: &Elem, waiting: &mut Vec<Elem>| {
                element.walk(&mut |n| {
                    for (name, value) in &n.attributes {
                        let names = name.local.ends_with("-name")
                            && name.short != "style:name"
                            && name.short != "text:name";
                        if names && !order.contains(value) {
                            if let Some(found) = automatic.raw.get(value) {
                                order.push(value.clone());
                                waiting.extend(found.iter().cloned());
                            }
                        }
                    }
                });
            };
            see(&node, &mut waiting);
            let mut at = 0;
            while at < waiting.len() && at < 10_000 {
                let element = waiting[at].clone();
                see(&element, &mut waiting);
                at += 1;
            }
        }
        let renamed = |value: &str| {
            let at = order.iter().position(|o| o == value)?;
            Some(format!("k{}", at + 1))
        };
        let mut hrefs: Vec<(String, String)> = Vec::new();
        let names = self.parts.names();
        node.rewrite(&mut |_, name, value| {
            if name.local.ends_with("-name") && name.short != "text:name" {
                return renamed(value);
            }
            if name.short == "xlink:href" && !value.starts_with('#') && !value.contains(':') {
                let target = resolve("content.xml", value);
                let known = hrefs.iter().find(|(t, _)| *t == target);
                if let Some((_, new)) = known {
                    return Some(new.clone());
                }
                let folder = format!("{target}/");
                let is_folder = names.iter().any(|n| n.starts_with(&folder));
                let extension = target
                    .rsplit_once('.')
                    .map(|(_, e)| e)
                    .filter(|e| !is_folder && e.len() <= 5 && !e.contains('/'))
                    .map_or(String::new(), |e| format!(".{e}"));
                let new = format!("f{}{extension}", hrefs.len() + 1);
                hrefs.push((target, new.clone()));
                return Some(new);
            }
            None
        });
        let mut styles = String::new();
        for mut style in waiting {
            style.rewrite(&mut |_, name, value| {
                if name.local.ends_with("-name") || name.short == "style:name" {
                    return renamed(value);
                }
                None
            });
            styles.push_str(&style.render(&self.automatic.scope));
        }
        let mut kept = Kept {
            label: label.to_owned(),
            text: text.to_owned(),
            format: "odt".into(),
            xml: node.render(&self.automatic.scope),
            styles,
            ..Kept::default()
        };
        self.budget.item(kept.xml.len() + kept.styles.len())?;
        for (target, new) in hrefs {
            let folder = format!("{target}/");
            let mut inside: Vec<&String> =
                names.iter().filter(|n| n.starts_with(&folder)).collect();
            inside.sort();
            if inside.is_empty() {
                if let Some(data) = self.budget.part(self.parts, &target)? {
                    kept.parts.push(Part {
                        name: new,
                        content_type: self.types.get(&target).cloned().unwrap_or_default(),
                        data,
                    });
                }
                continue;
            }
            kept.parts.push(Part {
                name: format!("{new}/"),
                content_type: self.types.get(&folder).cloned().unwrap_or_default(),
                data: Vec::new(),
            });
            for name in inside {
                let rest = &name[folder.len()..];
                // Macros are never kept.
                if rest.is_empty() || rest.ends_with('/') || macros(rest) {
                    continue;
                }
                self.budget.item(0)?;
                if let Some(data) = self.budget.part(self.parts, name)? {
                    kept.parts.push(Part {
                        name: format!("{new}/{rest}"),
                        content_type: self.types.get(name).cloned().unwrap_or_default(),
                        data,
                    });
                }
            }
        }
        self.text.kept.push(kept);
        Ok(self.text.kept.len() as i64 - 1)
    }

    /// A paragraph, after the page it may begin.
    fn paragraph(
        &mut self,
        node: &Elem,
        depth: usize,
        out: &mut Vec<Block>,
        place: Place,
        list: Option<(&InList, bool, Option<i64>)>,
    ) -> Result<(), Error> {
        self.budget.item(0)?;
        let name = node.attr("text:style-name").unwrap_or("");
        let (direct, named) = self.direct("paragraph", name);
        if place == Place::Body {
            self.page(&direct, &named, out);
        }
        let mut block = Block::paragraph(Vec::new());
        let id = decoded(&named);
        let role = self.roles.get(&id).cloned().unwrap_or_default();
        if self
            .common
            .contains_key(&("paragraph".to_owned(), named.clone()))
            && role != "body"
            && !named.starts_with(OWN)
        {
            block.style = id;
        }
        if named == "Office-caption" {
            block.kind = "caption".into();
        }
        let mut look = Look::default();
        for (key, value) in direct.format {
            if is_paragraph_key(&key) {
                block.format.insert(key, value);
            } else if key != "outline" {
                look.format.insert(key, value);
            }
        }
        let mut runs = Vec::new();
        self.flow.start(&mut runs);
        self.spaced = true;
        self.inline(node, &look, &mut runs, depth)?;
        block.runs = runs;
        block.inserted = self.flow.change(true);
        if named == "Office-between" {
            return Ok(());
        }
        if node.is("text:h") {
            block.kind = "heading".into();
            block.level = node
                .attr("text:outline-level")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 9);
            let numbered = self
                .outline
                .get(block.level - 1)
                .is_some_and(|l| l.format != "none" || !l.text.is_empty());
            if list.is_none()
                && numbered
                && node.attr("text:is-list-header") != Some("true")
                && place == Place::Body
            {
                block.list = "outline".into();
                block.list_level = block.level;
            }
        }
        if let Some((within, first, restart)) = list {
            let shows = self
                .lists
                .get(&within.list)
                .and_then(|l| l.get(within.level - 1))
                .is_some_and(|l| l.format != "none" || !l.text.is_empty());
            if shows {
                block.list.clone_from(&within.list);
                block.list_level = within.level;
                if first {
                    block.checked = within.checked;
                    block.restart = restart.unwrap_or(-1);
                    if block.kind == "paragraph" {
                        block.kind = "list-item".into();
                    }
                } else if block.kind == "heading" {
                    block.list.clear();
                }
            }
        }
        let empty = block.kind == "paragraph" && block.runs.is_empty();
        if !(direct.break_after && empty) {
            // An equation on a line of its own stands in the middle unless it says otherwise.
            let shown = |r: &Run| r.kind == "equation" && r.target.contains("display=\"block\"");
            if block.runs.len() == 1
                && shown(&block.runs[0])
                && block.list.is_empty()
                && block.kind == "paragraph"
            {
                let side = block.format.entry("align".into()).or_default();
                if side.is_empty() || side == "justify" {
                    *side = "start".into();
                }
            }
            out.push(block);
        }
        if direct.break_after {
            out.push(Block::new("page-break"));
        }
        Ok(())
    }

    /// Starts a new section where a paragraph or table names a page.
    fn page(&mut self, style: &OStyle, named: &str, out: &mut Vec<Block>) {
        let mut master = style.master.clone();
        if master.is_empty() && !named.is_empty() {
            let mut seen = Seen::new();
            let mut next = named.to_owned();
            while seen.insert(next.clone()) && seen.len() < 32 {
                let key = ("paragraph".to_owned(), next.clone());
                let Some(found) = self.common.get(&key) else {
                    break;
                };
                if !found.master.is_empty() {
                    master.clone_from(&found.master);
                    break;
                }
                next.clone_from(&found.parent);
            }
        }
        if self.in_section {
            self.begun = true;
            return;
        }
        let Some(page) = self.masters.get(&master) else {
            self.settle(out);
            return;
        };
        let mut page = page.clone();
        page.page_start = style.page_number.filter(|n| *n >= 0).unwrap_or(-1);
        if self.begun {
            self.text
                .sections
                .push(std::mem::replace(&mut self.section, page));
            out.push(Block::new("section-break"));
        } else {
            self.section = page;
        }
        self.begun = true;
        self.waiting_break = false;
    }

    /// Content after a stretch of columns goes on in a section of its own.
    fn settle(&mut self, out: &mut Vec<Block>) {
        if self.waiting_break && !self.in_section {
            self.waiting_break = false;
            let mut next = self.section.clone();
            next.start = "continuous".into();
            next.columns = 1;
            next.column_gap = 36.0;
            next.page_start = -1;
            self.text
                .sections
                .push(std::mem::replace(&mut self.section, next));
            out.push(Block::new("section-break"));
        }
        self.begun = true;
    }

    fn list(
        &mut self,
        node: &Elem,
        within: &mut InList,
        depth: usize,
        out: &mut Vec<Block>,
        place: Place,
    ) -> Result<(), Error> {
        if depth > NESTING || within.level > 9 {
            return Err(Error::limit("levels of nesting"));
        }
        for item in &node.children {
            let header = item.is("text:list-header");
            if !item.is("text:list-item") && !header {
                continue;
            }
            let start = item
                .attr("text:start-value")
                .and_then(|v| v.parse::<i64>().ok());
            let mut first = !header;
            for child in &item.children {
                match child.short() {
                    "text:p" | "text:h" => {
                        let restart = if first {
                            start.or(within.restart.take())
                        } else {
                            None
                        };
                        self.paragraph(child, depth, out, place, Some((within, first, restart)))?;
                        first = false;
                    }
                    "text:list" => {
                        let own = child.attr("text:style-name").unwrap_or("");
                        let (list, checked) = if own.is_empty() {
                            (within.list.clone(), within.checked)
                        } else {
                            self.list_named(own)
                        };
                        let mut inner = InList {
                            list,
                            checked,
                            level: within.level + 1,
                            restart: None,
                        };
                        self.list(child, &mut inner, depth + 1, out, place)?;
                        first = false;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    /// The list a style name means, and whether it is the ticked twin of one.
    fn list_named(&mut self, name: &str) -> (String, bool) {
        if let Some(base) = name.strip_suffix(CHECKED) {
            if self.lists.contains_key(base) {
                return (base.to_owned(), true);
            }
        }
        if !self.lists.contains_key(name) {
            let plain = Level {
                kind: "bullet".into(),
                text: "•".into(),
                start: 1,
                indent: 36.0,
                hanging: 18.0,
                ..Level::default()
            };
            let levels = (0..9)
                .map(|at| Level {
                    indent: 36.0 * (at + 1) as f64,
                    ..plain.clone()
                })
                .collect();
            self.lists.insert(name.to_owned(), levels);
            self.list_order.push(name.to_owned());
        }
        let ticked = self.lists[name]
            .iter()
            .any(|l| matches!(l.text.as_str(), "☑" | "☒"));
        (name.to_owned(), ticked)
    }

    fn table(&mut self, node: &Elem, depth: usize) -> Result<Block, Error> {
        let mut block = Block::new("table");
        let name = node.attr("table:style-name").unwrap_or("");
        let (direct, named) = self.direct("table", name);
        block.format = direct.format;
        if self
            .common
            .contains_key(&("table".to_owned(), named.clone()))
        {
            block.style = decoded(&named);
        }
        self.columns(node, &mut block.columns, 0)?;
        self.rows(node, &mut block.rows, false, depth)?;
        // Cells that lie under others are not there; one that says how far it reaches is.
        if let Some(color) = block.format.remove("background") {
            for cell in block.rows.iter_mut().flat_map(|r| &mut r.cells) {
                let own = cell.format.entry("background".into());
                own.or_insert_with(|| color.clone());
            }
        }
        Ok(block)
    }

    fn columns(&mut self, node: &Elem, out: &mut Vec<f64>, depth: usize) -> Result<(), Error> {
        for child in &node.children {
            match child.short() {
                "table:table-column" => {
                    let repeat = child
                        .attr("table:number-columns-repeated")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1)
                        .max(1);
                    let name = child.attr("table:style-name").unwrap_or("");
                    let width = self.direct("table-column", name).0.width;
                    for _ in 0..repeat.min(MAX_REPEATED.saturating_sub(out.len())) {
                        self.budget.item(0)?;
                        out.push(width);
                    }
                }
                "table:table-columns"
                | "table:table-header-columns"
                | "table:table-column-group"
                    if depth < NESTING =>
                {
                    self.columns(child, out, depth + 1)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn rows(
        &mut self,
        node: &Elem,
        out: &mut Vec<Row>,
        header: bool,
        depth: usize,
    ) -> Result<(), Error> {
        if depth > NESTING {
            return Err(Error::limit("levels of nesting"));
        }
        for child in &node.children {
            match child.short() {
                "table:table-row" => {
                    self.budget.item(0)?;
                    let repeat = child
                        .attr("table:number-rows-repeated")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, MAX_REPEATED);
                    let mut row = Row::default();
                    let name = child.attr("table:style-name").unwrap_or("");
                    row.format = self.direct("table-row", name).0.format;
                    let behind = row.format.remove("background");
                    if header {
                        put(&mut row.format, "header", "true");
                    }
                    for cell in child.all("table:table-cell") {
                        let number = |name: &str| {
                            cell.attr(name)
                                .and_then(|v| v.parse::<usize>().ok())
                                .unwrap_or(1)
                                .clamp(1, MAX_REPEATED)
                        };
                        let name = cell.attr("table:style-name").unwrap_or("");
                        let mut made = Cell {
                            blocks: self.blocks(&cell.children, depth + 1, Place::Inside)?,
                            column_span: number("table:number-columns-spanned"),
                            row_span: number("table:number-rows-spanned"),
                            format: self.direct("table-cell", name).0.format,
                        };
                        if let Some(color) = &behind {
                            let own = made.format.entry("background".into());
                            own.or_insert_with(|| color.clone());
                        }
                        let repeat = number("table:number-columns-repeated");
                        for _ in 0..repeat.min(MAX_REPEATED.saturating_sub(row.cells.len())) {
                            self.budget.item(weight(&made.blocks))?;
                            row.cells.push(made.clone());
                        }
                    }
                    for _ in 1..repeat {
                        self.budget
                            .item(row.cells.iter().map(|c| 32 + weight(&c.blocks)).sum())?;
                        out.push(row.clone());
                    }
                    out.push(row);
                }
                "table:table-header-rows" => self.rows(child, out, true, depth + 1)?,
                "table:table-rows" | "table:table-row-group" => {
                    self.rows(child, out, header, depth + 1)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn story(&mut self, children: &[Elem]) -> Result<Vec<Block>, Error> {
        let held = std::mem::take(&mut self.flow);
        let spaced = self.spaced;
        let result = self.blocks(children, 1, Place::Inside);
        let mut inner = std::mem::replace(&mut self.flow, held);
        self.spaced = spaced;
        let mut blocks = result?;
        inner.end_story(blocks.last_mut().map(|b| &mut b.runs));
        for change in &inner.changes {
            let id = self
                .flow
                .change_by(change.kind == "insert", &change.author, &change.date);
            if id != change.id {
                crate::docx_text::rename(&mut blocks, &change.id, &id);
            }
        }
        Ok(blocks)
    }

    fn blocks(
        &mut self,
        children: &[Elem],
        depth: usize,
        place: Place,
    ) -> Result<Vec<Block>, Error> {
        let mut out = Vec::new();
        self.block_children(children, depth, &mut out, place)?;
        Ok(out)
    }

    fn block_children(
        &mut self,
        children: &[Elem],
        depth: usize,
        out: &mut Vec<Block>,
        place: Place,
    ) -> Result<(), Error> {
        if depth > NESTING {
            return Err(Error::limit("levels of nesting"));
        }
        for child in children {
            if child.is_text() {
                continue;
            }
            match child.short() {
                "text:p" | "text:h" => self.paragraph(child, depth, out, place, None)?,
                "text:list" => {
                    let name = child.attr("text:style-name").unwrap_or("").to_owned();
                    let (list, checked) = self.list_named(&name);
                    let continues = child.attr("text:continue-numbering") == Some("true")
                        || child.attr("text:continue-list").is_some();
                    let start = self.lists[&list].first().map_or(1, |l| l.start);
                    let again = !self.used_lists.insert(list.clone()) && !continues;
                    let mut within = InList {
                        list,
                        checked,
                        level: 1,
                        restart: again.then_some(start),
                    };
                    self.list(child, &mut within, depth + 1, out, place)?;
                }
                "table:table" => {
                    self.budget.item(0)?;
                    if place == Place::Body {
                        let name = child.attr("table:style-name").unwrap_or("");
                        let (direct, _) = self.direct("table", name);
                        self.page(&direct, "", out);
                    }
                    let table = self.table(child, depth + 1)?;
                    out.push(table);
                }
                "text:section" => {
                    if place == Place::Body && !self.in_section {
                        let name = child.attr("text:style-name").unwrap_or("");
                        let (style, _) = self.direct("section", name);
                        let mut next = self.section.clone();
                        next.start = "continuous".into();
                        next.columns = style.columns.max(1);
                        next.column_gap = if next.columns > 1 {
                            style.column_gap
                        } else {
                            36.0
                        };
                        next.page_start = -1;
                        self.text
                            .sections
                            .push(std::mem::replace(&mut self.section, next));
                        out.push(Block::new("section-break"));
                        self.waiting_break = false;
                        self.in_section = true;
                        let done = self.block_children(&child.children, depth + 1, out, place);
                        self.in_section = false;
                        self.waiting_break = true;
                        done?;
                    } else {
                        self.block_children(&child.children, depth + 1, out, place)?;
                    }
                }
                "text:table-of-content" => {
                    if place == Place::Body {
                        self.settle(out);
                    }
                    let block = self.contents(child, depth)?;
                    out.push(block);
                }
                "text:index-title" => {
                    self.block_children(&child.children, depth + 1, out, Place::Inside)?;
                }
                "text:numbered-paragraph" => {
                    self.block_children(&child.children, depth + 1, out, place)?;
                }
                "text:tracked-changes"
                | "text:sequence-decls"
                | "text:variable-decls"
                | "text:user-field-decls"
                | "office:forms"
                | "text:soft-page-break"
                | "table:shapes"
                | "office:event-listeners"
                | "text:alphabetical-index-auto-mark-file" => {}
                name if name.starts_with("draw:")
                    || name.starts_with("text:") && name.ends_with("-index")
                    || name == "text:bibliography" =>
                {
                    if place == Place::Body {
                        self.settle(out);
                    }
                    let run = if name == "draw:frame" {
                        self.frame(child)?
                    } else if name.starts_with("draw:") {
                        self.keep_run(child, "Drawing")?
                    } else {
                        self.keep_run(child, "Index")?
                    };
                    let mut block = Block::new(if run.kind == "kept" {
                        "kept"
                    } else {
                        "paragraph"
                    });
                    self.flow.push(&mut block.runs, run);
                    out.push(block);
                }
                _ => {
                    self.mark(child, None)?;
                }
            }
        }
        Ok(())
    }

    fn contents(&mut self, node: &Elem, depth: usize) -> Result<Block, Error> {
        let mut block = Block::new("contents");
        let level = node
            .child("text:table-of-content-source")
            .and_then(|s| s.attr("text:outline-level"))
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(9)
            .clamp(1, 9);
        put(&mut block.format, "levels", format!("1-{level}"));
        let Some(body) = node.child("text:index-body") else {
            return Ok(block);
        };
        for child in &body.children {
            let mut found = Vec::new();
            if child.is("text:index-title") {
                self.block_children(&child.children, depth + 1, &mut found, Place::Inside)?;
                if let Some(title) = found.into_iter().next() {
                    block.style = title.style;
                    block.runs = title.runs;
                }
                continue;
            }
            let own = child
                .attr("text:style-name")
                .map(|n| self.direct("paragraph", n).1)
                .and_then(|n| n.strip_prefix("Office-contents-")?.parse::<usize>().ok());
            self.block_children(
                std::slice::from_ref(child),
                depth + 1,
                &mut found,
                Place::Inside,
            )?;
            for mut entry in found {
                entry.level = own.unwrap_or(1);
                if !entry.runs.is_empty() {
                    block.blocks.push(entry);
                }
            }
        }
        Ok(block)
    }

    fn regions(&mut self, node: &Elem) {
        for region in node.all("text:changed-region") {
            let Some(id) = region
                .attr("text:id")
                .or_else(|| region.attr("xml:id"))
                .or_else(|| {
                    region
                        .attributes
                        .iter()
                        .find(|(n, _)| n.local == "id")
                        .map(|(_, v)| v.as_str())
                })
            else {
                continue;
            };
            for change in &region.children {
                let inserted = change.is("text:insertion");
                if !inserted && !change.is("text:deletion") {
                    continue;
                }
                let info = change.child("office:change-info");
                let author = info.map(|i| word(i, "dc:creator")).unwrap_or_default();
                let mut date = info.map(|i| word(i, "dc:date")).unwrap_or_default();
                if date == crate::odf_write::NO_DATE {
                    date.clear();
                }
                self.regions.insert(
                    id.to_owned(),
                    Region {
                        inserted,
                        who: (author, date),
                        removed: (!inserted).then(|| change.clone()),
                    },
                );
            }
        }
    }

    fn automatic(&mut self, root: &Elem, scope: &Scope) -> Automatic {
        let mut out = Automatic {
            scope: scope.clone(),
            ..Automatic::default()
        };
        let Some(group) = root.child("office:automatic-styles") else {
            return out;
        };
        for node in &group.children {
            let Some(name) = node.attr("style:name") else {
                continue;
            };
            out.raw
                .entry(name.to_owned())
                .or_default()
                .push(node.clone());
            match node.short() {
                "style:style" => {
                    let style = style_of(node, &self.fonts);
                    out.styles
                        .insert((style.family.clone(), name.to_owned()), style);
                }
                "text:list-style" => self.add_list(name, levels_of(node)),
                "number:date-style" => {
                    out.patterns.insert(name.to_owned(), pattern_of(node));
                }
                _ => {}
            }
        }
        out
    }

    fn add_list(&mut self, name: &str, levels: Vec<Level>) {
        if self.lists.insert(name.to_owned(), levels).is_none() {
            self.list_order.push(name.to_owned());
        }
    }
}

fn weight(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .map(|b| 32 + b.runs.iter().map(|r| 32 + r.text.len()).sum::<usize>())
        .sum()
}

fn macros(name: &str) -> bool {
    let folder = name.split('/').next().unwrap_or("");
    matches!(folder, "Basic" | "Scripts")
}

fn sniffed(data: &[u8]) -> &'static str {
    if data.starts_with(b"\x89PNG") {
        "image/png"
    } else if data.starts_with(b"\xFF\xD8") {
        "image/jpeg"
    } else if data.starts_with(b"GIF8") {
        "image/gif"
    } else {
        "application/octet-stream"
    }
}

pub(crate) fn is_paragraph_key(key: &str) -> bool {
    matches!(
        key,
        "align"
            | "direction"
            | "indent_left"
            | "indent_right"
            | "indent_first"
            | "space_before"
            | "space_after"
            | "line_height"
            | "keep_next"
            | "keep_together"
            | "page_break_before"
            | "contextual_spacing"
            | "background"
            | "border_top"
            | "border_left"
            | "border_bottom"
            | "border_right"
            | "border_between"
            | "tabs"
            | "tab_distance"
    )
}

fn fonts(root: &Elem, out: &mut HashMap<String, String>) {
    for face in root
        .child("office:font-face-decls")
        .into_iter()
        .flat_map(|d| d.all("style:font-face"))
    {
        if let (Some(name), Some(family)) = (face.attr("style:name"), face.attr("svg:font-family"))
        {
            let family = family.split(',').next().unwrap_or("").trim();
            out.insert(name.to_owned(), family.trim_matches(['\'', '"']).to_owned());
        }
    }
}

fn layout_of(node: &Elem) -> (Section, f64, f64) {
    let mut section = Section::new();
    let Some(properties) = node.child("style:page-layout-properties") else {
        return (section, 0.0, 0.0);
    };
    let side = |name: &str, plain: f64| length(properties.attr(name)).unwrap_or(plain);
    let all = side("fo:margin", 72.0);
    section.width = side("fo:page-width", section.width);
    section.height = side("fo:page-height", section.height);
    section.margin_top = side("fo:margin-top", all);
    section.margin_bottom = side("fo:margin-bottom", all);
    section.margin_left = side("fo:margin-left", all);
    section.margin_right = side("fo:margin-right", all);
    if properties.attr("style:print-orientation") == Some("landscape") {
        section.orientation = "landscape".into();
    }
    if let Some((count, gap)) = columns(properties) {
        section.columns = count;
        if count > 1 {
            section.column_gap = gap;
        }
    }
    // How much room the header and footer take, their gap to the text included.
    let room = |name: &str, gap: &str| {
        node.child(name)
            .and_then(|s| s.child("style:header-footer-properties"))
            .map_or(0.0, |p| {
                length(p.attr("fo:min-height"))
                    .or_else(|| length(p.attr("svg:height")))
                    .unwrap_or(0.0)
                    + length(p.attr(gap)).unwrap_or(0.0)
            })
    };
    let head = room("style:header-style", "fo:margin-bottom");
    let foot = room("style:footer-style", "fo:margin-top");
    (section, head, foot)
}

fn read_masters(reading: &mut Reading, styles: &Elem) -> Result<HashMap<String, Section>, Error> {
    let mut layouts = HashMap::new();
    for group in ["office:automatic-styles", "office:styles"] {
        for node in styles
            .child(group)
            .into_iter()
            .flat_map(|g| g.all("style:page-layout"))
        {
            if let Some(name) = node.attr("style:name") {
                layouts.insert(name.to_owned(), layout_of(node));
            }
        }
    }
    let mut found: BTreeMap<String, (Section, String)> = BTreeMap::new();
    for master in styles
        .child("office:master-styles")
        .into_iter()
        .flat_map(|m| m.all("style:master-page"))
    {
        let Some(name) = master.attr("style:name") else {
            continue;
        };
        let (mut section, head, foot) = master
            .attr("style:page-layout-name")
            .and_then(|l| layouts.get(l))
            .cloned()
            .unwrap_or_else(|| (Section::new(), 0.0, 0.0));
        let mut has = (false, false);
        for zone in &master.children {
            if zone.is_text() || zone.attr("style:display") == Some("false") {
                continue;
            }
            let slot = match zone.short() {
                "style:header" => 0,
                "style:footer" => 1,
                "style:header-first" => 2,
                "style:footer-first" => 3,
                "style:header-left" => 4,
                "style:footer-left" => 5,
                _ => continue,
            };
            let blocks = reading.story(&zone.children)?;
            if slot % 2 == 0 {
                has.0 = true;
            } else {
                has.1 = true;
            }
            match slot {
                0 => section.header = blocks,
                1 => section.footer = blocks,
                2 => section.first_header = blocks,
                3 => section.first_footer = blocks,
                4 => section.even_header = blocks,
                _ => section.even_footer = blocks,
            }
            section.first_page_different |= slot == 2 || slot == 3;
            section.even_pages_different |= slot > 3;
        }
        if has.0 {
            section.header_distance = section.margin_top;
            section.margin_top = points(section.margin_top + head);
        }
        if has.1 {
            section.footer_distance = section.margin_bottom;
            section.margin_bottom = points(section.margin_bottom + foot);
        }
        let next = master.attr("style:next-style-name").unwrap_or("");
        found.insert(name.to_owned(), (section, next.to_owned()));
    }
    // A page followed by another kind is a first page that differs.
    let mut masters = HashMap::new();
    for (name, (section, next)) in &found {
        let mut made = section.clone();
        if next != name {
            if let Some((after, _)) = found.get(next) {
                made = after.clone();
                made.first_page_different = true;
                made.first_header.clone_from(&section.header);
                made.first_footer.clone_from(&section.footer);
            }
        }
        masters.insert(name.clone(), made);
    }
    Ok(masters)
}

pub(crate) fn read(parts: &mut dyn Parts, budget: &mut Budget) -> Result<OfficeText, Error> {
    let mut types = HashMap::new();
    if let Some(manifest) = budget.part(parts, "META-INF/manifest.xml")? {
        let root = parse(&manifest)?.root;
        if root.find("encryption-data").is_some() {
            return Err(Error::encrypted());
        }
        for entry in &root.children {
            if let (Some(path), Some(kind)) = (entry.attr("full-path"), entry.attr("media-type")) {
                types.insert(path.to_owned(), kind.to_owned());
            }
        }
    }
    let styles = budget.part(parts, "styles.xml")?;
    let styles = styles.map(|data| parse(&data)).transpose()?;
    let content = budget
        .part(parts, "content.xml")?
        .ok_or_else(|| Error::format("the file has no content part"))?;
    let content = parse(&content)?;
    // Whether tab stops are counted from where a paragraph's words begin, as they are unless
    // the file says otherwise.
    let mut relative = true;
    if let Some(settings) = budget.part(parts, "settings.xml")? {
        parse(&settings)?.root.walk(&mut |n| {
            if n.attr("config:name") == Some("TabsRelativeToIndent") {
                relative = n.text_content().trim() != "false";
            }
        });
    }
    let body = content
        .root
        .path(&["office:body", "office:text"])
        .ok_or_else(|| Error::unsupported("the document is not a text"))?;
    let mut faces = HashMap::new();
    if let Some(styles) = &styles {
        fonts(&styles.root, &mut faces);
    }
    fonts(&content.root, &mut faces);
    let mut reading = Reading {
        parts,
        budget,
        types,
        fonts: faces,
        common: HashMap::new(),
        roles: HashMap::new(),
        code: Vec::new(),
        automatic: Automatic::default(),
        lists: HashMap::new(),
        list_order: Vec::new(),
        used_lists: HashSet::new(),
        outline: Vec::new(),
        masters: HashMap::new(),
        text: OfficeText::default(),
        images: HashMap::new(),
        flow: Flow::default(),
        regions: HashMap::new(),
        ended: HashSet::new(),
        spaced: true,
        section: Section::new(),
        in_section: false,
        waiting_break: false,
        begun: false,
        in_note: false,
    };
    content.root.walk(&mut |n| {
        if n.is("office:annotation-end") {
            if let Some(name) = n.attr("office:name") {
                reading.ended.insert(name.to_owned());
            }
        }
    });
    if let Some(styles) = &styles {
        read_styles(&mut reading, &styles.root)?;
        reading.automatic = reading.automatic(&styles.root, &styles.scope);
        reading.masters = read_masters(&mut reading, &styles.root)?;
    }
    reading.automatic = reading.automatic(&content.root, &content.scope);
    if let Some(page) = reading.masters.get("Standard") {
        reading.section = page.clone();
    }
    if let Some(changes) = body.child("text:tracked-changes") {
        reading.regions(changes);
    }
    let mut blocks = reading.blocks(&body.children, 0, Place::Body)?;
    reading
        .flow
        .end_story(blocks.last_mut().map(|b| &mut b.runs));
    reading.text.blocks = blocks;
    let last = reading.section.clone();
    reading.text.sections.push(last);
    read_meta(&mut reading)?;
    let mut text = reading.text;
    text.changes = reading.flow.changes;
    let ticked = |level: &mut Level| {
        if matches!(level.text.as_str(), "☑" | "☒") {
            level.text = "☐".into();
        }
    };
    if !reading.outline.is_empty() {
        text.lists.push(List {
            id: "outline".into(),
            levels: reading.outline,
        });
    }
    for name in reading.list_order {
        let mut levels = reading.lists.remove(&name).unwrap_or_default();
        levels.iter_mut().for_each(ticked);
        text.lists.push(List { id: name, levels });
    }
    text.tidy();
    if relative {
        crate::looks::shift_tabs(&mut text, 1.0);
    }
    Ok(text)
}

fn read_styles(reading: &mut Reading, root: &Elem) -> Result<(), Error> {
    let Some(group) = root.child("office:styles") else {
        return Ok(());
    };
    let mut styles = Vec::new();
    for node in &group.children {
        match node.short() {
            "style:default-style" if node.attr("style:family") == Some("paragraph") => {
                let mut style = style_of(node, &reading.fonts);
                style.format.remove("outline");
                reading.text.defaults = style.format;
            }
            "text:outline-style" => {
                let levels = levels_of(node);
                if let Some(name) = node.attr("style:name") {
                    reading.add_list(name, levels.clone());
                }
                reading.outline = levels;
            }
            "text:list-style" => {
                if let Some(name) = node.attr("style:name") {
                    reading.add_list(name, levels_of(node));
                }
            }
            "style:style" => {
                let Some(name) = node.attr("style:name") else {
                    continue;
                };
                reading.budget.item(name.len())?;
                let style = style_of(node, &reading.fonts);
                let id = decoded(name);
                let shown = node
                    .attr("style:display-name")
                    .map_or_else(|| id.clone(), str::to_owned);
                let mut role = role(&id, &style.family);
                if role.is_empty() {
                    role = self::role(&shown, &style.family);
                }
                let kind = match style.family.as_str() {
                    "paragraph" => "paragraph",
                    "text" => "character",
                    "table" => "table",
                    _ => "",
                };
                if !kind.is_empty() && !name.starts_with(OWN) {
                    styles.push((
                        name.to_owned(),
                        Style {
                            id,
                            name: shown,
                            role,
                            kind: kind.into(),
                            based_on: decoded(&style.parent),
                            next: node
                                .attr("style:next-style-name")
                                .filter(|n| *n != name)
                                .map(decoded)
                                .unwrap_or_default(),
                            format: style.format.clone(),
                        },
                    ));
                }
                reading
                    .common
                    .insert((style.family.clone(), name.to_owned()), style);
            }
            _ => {}
        }
    }
    // A size that is a share of the parent's becomes a size.
    for (name, style) in &mut styles {
        let family = match style.kind.as_str() {
            "paragraph" => "paragraph",
            "character" => "text",
            _ => continue,
        };
        let relative = reading
            .common
            .get(&(family.to_owned(), name.clone()))
            .is_some_and(|s| s.relative_size.is_some());
        if relative && !style.format.contains_key("size") {
            if let Some(size) = reading.size_of(family, name) {
                put(&mut style.format, "size", said(size));
            }
        }
    }
    let mut styles: Vec<Style> = styles.into_iter().map(|(_, s)| s).collect();
    one_of_each(&mut styles);
    for style in &styles {
        if style.kind == "paragraph" && !style.role.is_empty() {
            reading.roles.insert(style.id.clone(), style.role.clone());
        }
        if style.kind == "character" && style.role == "code" {
            reading.code.push(style.id.clone());
        }
    }
    reading.text.styles = styles;
    Ok(())
}

fn read_meta(reading: &mut Reading) -> Result<(), Error> {
    let Some(meta) = reading.budget.part(reading.parts, "meta.xml")? else {
        return Ok(());
    };
    let root = parse(&meta)?.root;
    let mut keywords = Vec::new();
    for node in root.child("office:meta").map_or(&[][..], |m| &m.children) {
        let value = node.text_content();
        let name = match node.short() {
            "dc:title" => "title",
            "dc:subject" => "subject",
            "dc:description" => "description",
            "meta:initial-creator" => "creator",
            "dc:creator" => "last_modified_by",
            "meta:creation-date" => "created",
            "dc:date" => "modified",
            "dc:language" => "language",
            "meta:generator" => "application",
            "meta:keyword" => {
                keywords.push(value);
                continue;
            }
            "meta:user-defined" => match node.attr("meta:name") {
                Some("category") => "category",
                Some("company") => "company",
                _ => continue,
            },
            _ => continue,
        };
        if !value.is_empty() {
            reading
                .text
                .properties
                .entry(name.to_owned())
                .or_insert(value);
        }
    }
    if !keywords.is_empty() {
        reading
            .text
            .properties
            .insert("keywords".into(), keywords.join(", "));
    }
    Ok(())
}
