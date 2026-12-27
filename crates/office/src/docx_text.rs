//! `.docx` read in detail, into [`crate::text::OfficeText`].

use std::collections::{BTreeMap, HashMap};

use crate::docx::field_link;
use crate::flow::Flow;
use crate::looks::{tabs_said, Chains, Line, Shown, StylePart, Tab};
use crate::raw::{parse, Elem, Scope, Tree};
use crate::text::{
    points, said, Block, Cell, Comment, Format, Image, Kept, Level, Link, List, Note, OfficeText,
    Part, Row, Run, Section, Style, KEPT_LIST,
};
use crate::theme::ThemeFonts;
use crate::{image_type, mathml, resolve, Budget, Error, Parts, Seen};

const NESTING: usize = 48;
/// The styles the writer makes up when a document has none for a job; the reader hides them.
pub(crate) const OWN: &str = "Office-";
/// The paragraph that keeps two tables apart.
pub(crate) const BETWEEN: &str = "Office-between";

const HIGHLIGHTS: [(&str, &str); 16] = [
    ("yellow", "#ffff00"),
    ("green", "#00ff00"),
    ("cyan", "#00ffff"),
    ("magenta", "#ff00ff"),
    ("blue", "#0000ff"),
    ("red", "#ff0000"),
    ("darkBlue", "#000080"),
    ("darkCyan", "#008080"),
    ("darkGreen", "#008000"),
    ("darkMagenta", "#800080"),
    ("darkRed", "#800000"),
    ("darkYellow", "#808000"),
    ("darkGray", "#808080"),
    ("lightGray", "#c0c0c0"),
    ("black", "#000000"),
    ("white", "#ffffff"),
];

pub(crate) fn highlight_name(color: &str) -> Option<&'static str> {
    HIGHLIGHTS
        .iter()
        .find(|(_, hex)| *hex == color)
        .map(|(name, _)| *name)
}

#[derive(Clone, Debug)]
struct Rel {
    kind: String,
    /// The type in full.
    long: String,
    target: String,
    external: bool,
}

type Rels = HashMap<String, Rel>;

fn relationships(parts: &mut dyn Parts, budget: &mut Budget, part: &str) -> Result<Rels, Error> {
    let (folder, file) = match part.rsplit_once('/') {
        Some((folder, file)) => (format!("{folder}/"), file),
        None => (String::new(), part),
    };
    let mut out = Rels::new();
    let Some(data) = budget.part(parts, &format!("{folder}_rels/{file}.rels"))? else {
        return Ok(out);
    };
    for rel in &parse(&data)?.root.children {
        let (Some(id), Some(target)) = (rel.attr("Id"), rel.attr("Target")) else {
            continue;
        };
        let long = rel.attr("Type").unwrap_or("").to_owned();
        let external = rel.attr("TargetMode") == Some("External");
        out.insert(
            id.to_owned(),
            Rel {
                kind: long.rsplit('/').next().unwrap_or("").to_owned(),
                long,
                target: if external {
                    target.to_owned()
                } else {
                    resolve(part, target)
                },
                external,
            },
        );
    }
    Ok(out)
}

fn is_on(node: &Elem) -> bool {
    !matches!(node.attr("w:val"), Some("0" | "false" | "off" | "none"))
}

fn put(format: &mut Format, key: &str, value: impl Into<String>) {
    format.insert(key.to_owned(), value.into());
}

fn color(value: Option<&str>) -> Option<String> {
    value
        .filter(|v| v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|v| format!("#{}", v.to_ascii_lowercase()))
}

fn twips(value: Option<&str>) -> Option<f64> {
    let value = value?;
    // Strict files may give a unit.
    let split = value
        .find(|c: char| c.is_ascii_alphabetic())
        .unwrap_or(value.len());
    let number: f64 = value[..split].parse().ok()?;
    let in_points = match &value[split..] {
        "" => number / 20.0,
        "pt" => number,
        "in" => number * 72.0,
        "cm" => number * 72.0 / 2.54,
        "mm" => number * 72.0 / 25.4,
        "pc" | "pi" => number * 12.0,
        _ => return None,
    };
    Some(points(in_points)).filter(|v| v.abs() <= 30_000.0)
}

fn run_format(rpr: Option<&Elem>, theme: &ThemeFonts) -> Format {
    let mut format = Format::new();
    let Some(rpr) = rpr else {
        return format;
    };
    for node in &rpr.children {
        let value = node.attr("w:val");
        let mut flag =
            |key: &str| put(&mut format, key, if is_on(node) { "true" } else { "false" });
        match node.short() {
            "w:b" => flag("bold"),
            "w:i" => flag("italic"),
            "w:u" => flag("underline"),
            "w:strike" | "w:dstrike" => flag("strike"),
            "w:smallCaps" => flag("small_caps"),
            "w:caps" => flag("all_caps"),
            "w:vanish" => flag("hidden"),
            "w:rtl" => flag("rtl"),
            "w:vertAlign" => match value {
                Some("superscript") => put(&mut format, "position", "super"),
                Some("subscript") => put(&mut format, "position", "sub"),
                _ => put(&mut format, "position", "normal"),
            },
            "w:sz" => {
                let size = value
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|v| *v > 0.0 && *v <= 4000.0);
                if let Some(size) = size {
                    put(&mut format, "size", said(size / 2.0));
                }
            }
            "w:spacing" => {
                if let Some(value) = twips(value) {
                    put(&mut format, "letter_spacing", said(value));
                }
            }
            "w:rFonts" => {
                let face = |named: &str, themed: &str| {
                    node.attr(themed)
                        .and_then(|t| theme.word(t))
                        .or_else(|| node.attr(named))
                };
                let font = face("w:ascii", "w:asciiTheme")
                    .or_else(|| face("w:hAnsi", "w:hAnsiTheme"))
                    .or_else(|| face("w:cs", "w:cstheme"));
                if let Some(font) = font.filter(|f| !f.is_empty()) {
                    put(&mut format, "font", font);
                }
            }
            "w:color" => {
                if let Some(color) = color(value) {
                    put(&mut format, "color", color);
                }
            }
            "w:highlight" => {
                let hex = HIGHLIGHTS.iter().find(|(name, _)| Some(*name) == value);
                match hex {
                    Some((_, hex)) => put(&mut format, "highlight", *hex),
                    None => put(&mut format, "highlight", "none"),
                }
            }
            "w:shd" => {
                if let Some(color) = color(node.attr("w:fill")) {
                    format.entry("highlight".into()).or_insert(color);
                }
            }
            "w:lang" => {
                if let Some(language) = value.filter(|v| crate::text::language(v)) {
                    put(&mut format, "language", language);
                }
            }
            _ => {}
        }
    }
    format
}

fn paragraph_format(ppr: Option<&Elem>, style: bool) -> Format {
    let mut format = Format::new();
    let Some(ppr) = ppr else {
        return format;
    };
    for node in &ppr.children {
        let value = node.attr("w:val");
        match node.short() {
            "w:jc" => {
                let align = match value {
                    Some("center") => "center",
                    Some("right" | "end") => "end",
                    Some("both" | "distribute") => "justify",
                    _ => "start",
                };
                put(&mut format, "align", align);
            }
            "w:bidi" => put(
                &mut format,
                "direction",
                if is_on(node) { "rtl" } else { "ltr" },
            ),
            "w:ind" => {
                for (key, names) in [
                    ("indent_left", ["w:left", "w:start"]),
                    ("indent_right", ["w:right", "w:end"]),
                ] {
                    let value = names.iter().find_map(|n| twips(node.attr(n)));
                    if let Some(value) = value {
                        put(&mut format, key, said(value));
                    }
                }
                if let Some(value) = twips(node.attr("w:hanging")) {
                    put(&mut format, "indent_first", said(-value));
                } else if let Some(value) = twips(node.attr("w:firstLine")) {
                    put(&mut format, "indent_first", said(value));
                }
            }
            "w:spacing" => {
                for (key, name) in [("space_before", "w:before"), ("space_after", "w:after")] {
                    if let Some(value) = twips(node.attr(name)) {
                        put(&mut format, key, said(value));
                    }
                }
                let line = node.attr("w:line").and_then(|v| v.parse::<f64>().ok());
                if let Some(line) = line.filter(|v| *v > 0.0 && *v < 40_000.0) {
                    let value = match node.attr("w:lineRule") {
                        Some("exact") => format!("={}", said(line / 20.0)),
                        Some("atLeast") => format!(">={}", said(line / 20.0)),
                        _ => ((line / 240.0 * 10_000.0).round() / 10_000.0).to_string(),
                    };
                    put(&mut format, "line_height", value);
                }
            }
            "w:keepNext" | "w:keepLines" | "w:pageBreakBefore" | "w:contextualSpacing" => {
                let key = match node.short() {
                    "w:keepNext" => "keep_next",
                    "w:keepLines" => "keep_together",
                    "w:contextualSpacing" => "contextual_spacing",
                    _ => "page_break_before",
                };
                put(&mut format, key, if is_on(node) { "true" } else { "false" });
            }
            "w:shd" => {
                if let Some(color) = color(node.attr("w:fill")) {
                    put(&mut format, "background", color);
                }
            }
            "w:pBdr" => {
                for side in &node.children {
                    let key = match side.short() {
                        "w:top" => "border_top",
                        "w:left" | "w:start" => "border_left",
                        "w:bottom" => "border_bottom",
                        "w:right" | "w:end" => "border_right",
                        "w:between" => "border_between",
                        _ => continue,
                    };
                    if let Some(line) = line(side, true) {
                        put(&mut format, key, line);
                    }
                }
            }
            "w:tabs" => {
                let stops: Vec<Tab> = node.all("w:tab").filter_map(tab).collect();
                if !stops.is_empty() {
                    put(&mut format, "tabs", tabs_said(&stops));
                }
            }
            "w:outlineLvl" if style => {
                let level = value.and_then(|v| v.parse::<usize>().ok());
                if let Some(level) = level.filter(|v| *v < 9) {
                    put(&mut format, "outline", (level + 1).to_string());
                }
            }
            _ => {}
        }
    }
    format
}

/// A side's line, or "none"; `None` when it says nothing.
fn line(node: &Elem, paragraph: bool) -> Option<String> {
    let style = match node.attr("w:val")? {
        "nil" | "none" => return Some("none".into()),
        "dotted" => "dotted",
        "dashed" | "dashSmallGap" | "dotDash" | "dotDotDash" | "dashDotStroked" => "dashed",
        kind if kind == "double"
            || kind == "triple"
            || kind == "doubleWave"
            || kind.starts_with("thinThick")
            || kind.starts_with("thickThin") =>
        {
            "double"
        }
        _ => "single",
    };
    let number = |name: &str| node.attr(name).and_then(|v| v.parse::<f64>().ok());
    let line = Line {
        style: style.into(),
        width: number("w:sz").unwrap_or(4.0) / 8.0,
        color: color(node.attr("w:color")).unwrap_or_else(|| "#000000".into()),
        space: number("w:space").filter(|_| paragraph).unwrap_or(0.0),
    };
    Some(line.said())
}

fn tab(node: &Elem) -> Option<Tab> {
    let kind = match node.attr("w:val") {
        Some("clear") => "clear",
        Some("center") => "center",
        Some("right" | "end") => "right",
        Some("decimal") => "decimal",
        // A bar is a line down the page and no place to stop at.
        Some("bar") => return None,
        _ => "left",
    };
    let fill = match node.attr("w:leader") {
        Some("dot" | "middleDot") => "dots",
        Some("hyphen") => "dashes",
        Some("underscore" | "heavy") => "line",
        _ => "",
    };
    Some(Tab {
        at: twips(node.attr("w:pos"))?,
        kind: kind.into(),
        fill: fill.into(),
    })
}

/// The lines of a table or a cell, side by side.
fn lines(node: Option<&Elem>, format: &mut Format) {
    for side in node.into_iter().flat_map(|n| &n.children) {
        let key = match side.short() {
            "w:top" => "border_top",
            "w:left" | "w:start" => "border_left",
            "w:bottom" => "border_bottom",
            "w:right" | "w:end" => "border_right",
            "w:insideH" => "border_inside_h",
            "w:insideV" => "border_inside_v",
            _ => continue,
        };
        if let Some(line) = line(side, false) {
            put(format, key, line);
        }
    }
}

/// How far the words of a cell stand from its sides.
fn paddings(node: Option<&Elem>, format: &mut Format) {
    for side in node.into_iter().flat_map(|n| &n.children) {
        let key = match side.short() {
            "w:top" => "padding_top",
            "w:left" | "w:start" => "padding_left",
            "w:bottom" => "padding_bottom",
            "w:right" | "w:end" => "padding_right",
            _ => continue,
        };
        if side.attr("w:type").is_none_or(|t| t == "dxa") {
            if let Some(value) = twips(side.attr("w:w")) {
                put(format, key, said(value.max(0.0)));
            }
        }
    }
}

fn cell_format(properties: Option<&Elem>) -> Format {
    let mut format = Format::new();
    let Some(properties) = properties else {
        return format;
    };
    let fill = properties.child("w:shd").and_then(|s| s.attr("w:fill"));
    if let Some(color) = color(fill) {
        put(&mut format, "background", color);
    }
    match properties.val("w:vAlign") {
        Some("center") => put(&mut format, "align", "middle"),
        Some("bottom") => put(&mut format, "align", "bottom"),
        _ => {}
    }
    lines(properties.child("w:tcBorders"), &mut format);
    paddings(properties.child("w:tcMar"), &mut format);
    format
}

fn table_format(properties: Option<&Elem>, style: bool) -> Format {
    let mut format = Format::new();
    let Some(properties) = properties else {
        return format;
    };
    lines(properties.child("w:tblBorders"), &mut format);
    paddings(properties.child("w:tblCellMar"), &mut format);
    match properties.val("w:jc") {
        Some("center") => put(&mut format, "align", "center"),
        Some("right" | "end") => put(&mut format, "align", "end"),
        _ => {}
    }
    if style {
        return format;
    }
    let sized = |name: &str, kind: &str| {
        properties
            .child(name)
            .filter(|n| n.attr("w:type").unwrap_or("dxa") == kind)
            .and_then(|n| n.attr("w:w"))
    };
    if let Some(value) = twips(sized("w:tblInd", "dxa")).filter(|v| *v != 0.0) {
        put(&mut format, "indent_left", said(value));
    }
    let share = sized("w:tblW", "pct").and_then(|value| match value.strip_suffix('%') {
        Some(share) => share.parse::<f64>().ok(),
        None => value.parse::<f64>().ok().map(|v| v / 50.0),
    });
    if let Some(share) = share.filter(|v| *v > 0.0) {
        put(&mut format, "width", format!("{}%", said(share.min(100.0))));
    }
    format
}

/// Which parts of its style a table shows.
fn parts_shown(properties: Option<&Elem>, bands: (usize, usize)) -> Shown {
    let look = properties.and_then(|p| p.child("w:tblLook"));
    let bits = look
        .and_then(|l| l.attr("w:val"))
        .and_then(|v| u32::from_str_radix(v, 16).ok())
        .unwrap_or(0);
    let flag = |name: &str, bit: u32| match look.and_then(|l| l.attr(name)) {
        Some(value) => matches!(value, "1" | "true" | "on"),
        None => bits & bit != 0,
    };
    Shown {
        first_row: flag("w:firstRow", 0x20),
        last_row: flag("w:lastRow", 0x40),
        first_column: flag("w:firstColumn", 0x80),
        last_column: flag("w:lastColumn", 0x100),
        row_bands: !flag("w:noHBand", 0x200),
        column_bands: !flag("w:noVBand", 0x400),
        row_band: bands.0,
        column_band: bands.1,
    }
}

/// What Word calls a built-in style, whatever language it shows it in.
/// The part a style of this name plays, by the names both formats' programs give their own.
pub(crate) fn role(name: &str, kind: &str, default: bool) -> String {
    let lower = name.to_ascii_lowercase();
    if kind == "table" {
        return String::new();
    }
    if kind == "character" {
        return match lower.as_str() {
            "html code" | "html typewriter" | "verbatim char" | "source text" | "code" => "code",
            _ => "",
        }
        .into();
    }
    if default {
        return "body".into();
    }
    for (prefix, role) in [
        ("heading ", "heading-"),
        ("toc ", "contents-"),
        ("contents ", "contents-"),
    ] {
        let level = lower
            .strip_prefix(prefix)
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| (1..=9).contains(n));
        if let Some(level) = level {
            return format!("{role}{level}");
        }
    }
    match lower.as_str() {
        "title" => "title",
        "subtitle" => "subtitle",
        "quote" | "quotations" => "quote",
        "caption" => "caption",
        "html preformatted" | "source code" | "preformatted text" | "macro" | "code" => "code",
        "list paragraph" => "list",
        "toc heading" | "contents heading" => "contents-title",
        _ => "",
    }
    .into()
}

/// The first style that has a role keeps it.
pub(crate) fn one_of_each(styles: &mut [Style]) {
    let mut seen = Seen::new();
    for style in styles {
        if !style.role.is_empty() && !seen.insert(format!("{} {}", style.kind, style.role)) {
            style.role.clear();
        }
    }
}

struct ReadStyle {
    based_on: String,
    outline: Option<usize>,
    list: Option<String>,
    level: Option<usize>,
    /// What the parts of a table style give, and how many rows and columns a band has.
    parts: Vec<StylePart>,
    bands: (Option<usize>, Option<usize>),
}

#[derive(Clone)]
struct Numbered {
    /// The model's list, and the starts its number gives.
    list: String,
    starts: HashMap<usize, i64>,
    checked: bool,
}

fn numbering_of(ppr: Option<&Elem>) -> (Option<String>, Option<usize>) {
    let numbering = ppr.and_then(|p| p.child("w:numPr"));
    (
        numbering.and_then(|n| n.val("w:numId")).map(str::to_owned),
        numbering
            .and_then(|n| n.val("w:ilvl"))
            .and_then(|v| v.parse::<usize>().ok())
            .map(|v| v.min(8)),
    )
}

fn level_of(node: &Elem) -> Level {
    let mut level = Level {
        start: node
            .val("w:start")
            .and_then(|v| v.parse().ok())
            .unwrap_or(1),
        text: node.val("w:lvlText").unwrap_or("").to_owned(),
        ..Level::default()
    };
    let indents = paragraph_format(node.child("w:pPr"), false);
    level.indent = crate::text::number(&indents, "indent_left").unwrap_or(0.0);
    level.hanging = -crate::text::number(&indents, "indent_first").unwrap_or(0.0);
    let format = node.val("w:numFmt").unwrap_or("decimal");
    if format == "bullet" {
        let font = node
            .path(&["w:rPr", "w:rFonts"])
            .and_then(|f| f.attr("w:ascii"))
            .unwrap_or("");
        level.text = bullet(&level.text, font);
        level.kind = if level.text == "☐" {
            "check"
        } else {
            "bullet"
        }
        .into();
        level.start = 1;
    } else {
        level.kind = "number".into();
        level.format = match format {
            "lowerLetter" => "lower-letter",
            "upperLetter" => "upper-letter",
            "lowerRoman" => "lower-roman",
            "upperRoman" => "upper-roman",
            "decimalZero" => "decimal-zero",
            "none" => "none",
            _ => "decimal",
        }
        .into();
        level.text = level.text.chars().take(64).collect();
    }
    level
}

pub(crate) fn bullet(text: &str, font: &str) -> String {
    let Some(c) = text.chars().next() else {
        return "•".into();
    };
    let code = u32::from(c);
    let low = if (0xF000..0xF100).contains(&code) {
        code - 0xF000
    } else {
        code
    };
    let found = match (font, low) {
        ("Wingdings", 0xA7) => '▪',
        ("Wingdings", 0xD8) => '➢',
        ("Wingdings", 0xFC) => '✓',
        ("Wingdings", 0x6F | 0xA8 | 0x71) => '☐',
        ("Wingdings", 0xFD | 0xFE | 0x78) => '☒',
        ("Wingdings", 0x76) => '❖',
        ("Courier New", 0x6F) => '◦',
        _ if (0xE000..=0xF8FF).contains(&code) => '•',
        _ => c,
    };
    found.to_string()
}

fn plain_level() -> Level {
    Level {
        kind: "number".into(),
        format: "decimal".into(),
        start: 1,
        ..Level::default()
    }
}

/// A field between its beginning and its end.
struct Field {
    instruction: String,
    in_result: bool,
    /// Its result goes into the text as it is.
    through: bool,
    text: String,
    format: Option<Format>,
}

fn goes_through(instruction: &str) -> bool {
    let word = instruction.split_whitespace().next().unwrap_or("");
    matches!(
        word.to_ascii_uppercase().as_str(),
        "HYPERLINK" | "TOC" | "INCLUDEPICTURE" | "LINK" | "EMBED" | "SHAPE"
    )
}

struct Reading<'a, 'b> {
    theme: ThemeFonts,
    parts: &'a mut dyn Parts,
    budget: &'b mut Budget,
    types: HashMap<String, String>,
    styles: HashMap<String, ReadStyle>,
    /// Character styles that mean code.
    code: Vec<String>,
    default_paragraph: String,
    numbers: HashMap<String, Numbered>,
    used_starts: Seen,
    rels: Rels,
    scope: Scope,
    text: OfficeText,
    images: HashMap<String, i64>,
    flow: Flow,
    fields: Vec<Field>,
    links: Vec<String>,
    /// Page setups met inside paragraphs, in order.
    sections: Vec<Section>,
    even_pages: bool,
    headers: HashMap<String, Vec<Block>>,
    in_note: bool,
    /// The bookmarks open in this story, by the number that ends them.
    bookmark_ids: HashMap<String, String>,
    seen_comments: Seen,
    /// What the styles say with those they are based on, once a table asks.
    chains: Option<Chains>,
}

/// Which story is being read decides where section breaks may stand.
#[derive(Clone, Copy, PartialEq)]
enum Place {
    Body,
    Inside,
}

impl Reading<'_, '_> {
    fn chain(&self, id: &str) -> Vec<&ReadStyle> {
        let mut seen = Seen::new();
        let mut out = Vec::new();
        let mut next = id;
        while let Some(style) = self.styles.get(next) {
            if !seen.insert(next.to_owned()) || out.len() > 32 {
                break;
            }
            out.push(style);
            next = &style.based_on;
        }
        out
    }

    fn emit(&mut self, runs: &mut Vec<Run>, mut run: Run) -> Result<(), Error> {
        // Between a field's code and its result there is nothing to show.
        if self.fields.iter().any(|f| !f.in_result) {
            return Ok(());
        }
        if let Some(field) = self.fields.iter_mut().find(|f| !f.through) {
            field.text.push_str(&run.text);
            if field.format.is_none() {
                field.format = Some(run.format);
            }
            return self.budget.item(run.text.len());
        }
        run.link = self
            .links
            .last()
            .cloned()
            .or_else(|| {
                self.fields
                    .iter()
                    .rev()
                    .map(|f| field_link(&f.instruction))
                    .find(|l| !l.is_empty())
            })
            .unwrap_or_default();
        self.budget
            .item(run.text.len() + run.link.len() + run.target.len() + run.alt.len())?;
        self.flow.push(runs, run);
        Ok(())
    }

    fn end_field(&mut self, runs: &mut Vec<Run>) -> Result<(), Error> {
        let Some(field) = self.fields.pop() else {
            return Ok(());
        };
        if field.through {
            return Ok(());
        }
        let mut run = field_run(&field.instruction);
        run.text = field.text;
        run.format = field.format.unwrap_or_default();
        if let Some(pattern) =
            pattern_of(&field.instruction).filter(|_| run.target.starts_with("date"))
        {
            put(&mut run.format, "pattern", pattern);
        }
        self.emit(runs, run)
    }

    fn run(&mut self, node: &Elem, runs: &mut Vec<Run>, depth: usize) -> Result<(), Error> {
        let rpr = node.child("w:rPr");
        let mut format = run_format(rpr, &self.theme);
        if let Some(style) = rpr.and_then(|r| r.val("w:rStyle")) {
            if style == "Office-code" || self.code.iter().any(|c| c == style) {
                put(&mut format, "code", "true");
            } else if self.styles.contains_key(style) && !style.starts_with(OWN) {
                put(&mut format, "style", style);
            }
        }
        for child in &node.children {
            self.run_child(child, &format, runs, depth)?;
        }
        Ok(())
    }

    fn run_child(
        &mut self,
        child: &Elem,
        format: &Format,
        runs: &mut Vec<Run>,
        depth: usize,
    ) -> Result<(), Error> {
        let mut run = Run {
            format: format.clone(),
            ..Run::default()
        };
        match child.short() {
            "w:fldChar" => {
                match child.attr("w:fldCharType") {
                    Some("begin") if self.fields.len() < NESTING => {
                        let locked = matches!(child.attr("w:fldLock"), Some("1" | "true" | "on"));
                        self.fields.push(Field {
                            instruction: if locked { "!".into() } else { String::new() },
                            in_result: false,
                            through: false,
                            text: String::new(),
                            format: None,
                        });
                    }
                    Some("separate") => {
                        if let Some(field) = self.fields.last_mut() {
                            field.in_result = true;
                            field.through = goes_through(&field.instruction);
                        }
                    }
                    Some("end") => {
                        if let Some(field) = self.fields.last_mut() {
                            if !field.in_result {
                                field.in_result = true;
                                field.through = goes_through(&field.instruction);
                            }
                        }
                        self.end_field(runs)?;
                    }
                    _ => {}
                }
                return Ok(());
            }
            "w:instrText" | "w:delInstrText" => {
                if let Some(field) = self.fields.last_mut() {
                    if field.instruction.len() < 8192 {
                        field.instruction.push_str(&child.text_content());
                    }
                }
                return Ok(());
            }
            "w:t" | "w:delText" => run.text = child.text_content(),
            "w:tab" | "w:ptab" => run.text = "\t".into(),
            "w:br" => match child.attr("w:type") {
                Some("page") => run.kind = "page-break".into(),
                Some("column") => run.kind = "column-break".into(),
                _ => run.text = "\n".into(),
            },
            "w:cr" => run.text = "\n".into(),
            "w:noBreakHyphen" => run.text = "\u{2011}".into(),
            "w:softHyphen" => run.text = "\u{ad}".into(),
            "w:sym" => {
                let code = child
                    .attr("w:char")
                    .and_then(|v| u32::from_str_radix(v, 16).ok())
                    .and_then(char::from_u32);
                if let Some(c) = code {
                    let font = child.attr("w:font").unwrap_or("");
                    run.text = match font {
                        "Symbol" => crate::symbol(c).to_string(),
                        "Wingdings" => bullet(&c.to_string(), font),
                        _ => c.to_string(),
                    };
                }
            }
            "w:footnoteReference" | "w:endnoteReference" if !self.in_note => {
                let kind = if child.is("w:footnoteReference") {
                    "footnote"
                } else {
                    "endnote"
                };
                run.kind = kind.into();
                run.target = format!("{kind}-{}", child.attr("w:id").unwrap_or(""));
                run.format.clear();
            }
            "w:pgNum" => {
                run.kind = "field".into();
                run.target = "page".into();
            }
            "w:ruby" => {
                // The base text; the small text above it says how to pronounce it.
                if let Some(base) = child.child("w:rubyBase") {
                    return self.inline(base, runs, depth + 1);
                }
                return Ok(());
            }
            "w:drawing" | "w:pict" | "w:object" | "mc:AlternateContent" | "w:control" => {
                return self.drawing(child, run, runs);
            }
            _ => return Ok(()),
        }
        self.emit(runs, run)
    }

    fn drawing(&mut self, node: &Elem, mut run: Run, runs: &mut Vec<Run>) -> Result<(), Error> {
        let mut pictures = Vec::new();
        let mut other = false;
        let mut words = false;
        node.walk(&mut |n| match n.short() {
            "a:blip" => pictures.push(n),
            "w:txbxContent" | "a:txBody" => words = true,
            "wps:wsp" | "w:control" => other = true,
            _ => {
                let local = n.name.local.as_str();
                let ns = n.name.namespace.as_str();
                if local == "OLEObject"
                    || (local == "chart" || local == "relIds")
                        && (ns.contains("chart") || ns.contains("diagram"))
                    || ns == "urn:schemas-microsoft-com:vml"
                        && matches!(local, "rect" | "line" | "oval" | "roundrect" | "group")
                {
                    other = true;
                }
            }
        });
        if pictures.is_empty() {
            node.walk(&mut |n| {
                if n.is("v:imagedata") {
                    pictures.push(n);
                }
            });
        }
        if pictures.len() == 1 && !other && !words {
            let blip = pictures[0];
            let id = blip.attr("r:embed").or_else(|| blip.attr("r:id"));
            let found = id.and_then(|id| self.rels.get(id)).cloned();
            run.alt = node
                .find("wp:docPr")
                .and_then(|p| p.attr("descr").or_else(|| p.attr("title")))
                .unwrap_or("")
                .to_owned();
            if let Some(rel) = found.filter(|r| !r.external) {
                let at = self.picture(&rel.target)?;
                if at >= 0 {
                    run.kind = "image".into();
                    run.item = at;
                    run.format.clear();
                    let emu = |name: &str| {
                        node.find("wp:extent")
                            .and_then(|e| e.attr(name))
                            .and_then(|v| v.parse::<f64>().ok())
                            .filter(|v| (0.0..=1e9).contains(v))
                            .map_or(0.0, |v| points(v / 12_700.0))
                    };
                    run.width = emu("cx");
                    run.height = emu("cy");
                    if run.width == 0.0 {
                        let style = node.find("v:shape").and_then(|s| s.attr("style"));
                        let (width, height) = vml_size(style.unwrap_or(""));
                        run.width = width;
                        run.height = height;
                    }
                    if let Some(anchor) = node.find("wp:anchor") {
                        let side = anchor
                            .path(&["wp:positionH", "wp:align"])
                            .map(Elem::text_content);
                        match side.as_deref() {
                            Some("left") => put(&mut run.format, "wrap", "left"),
                            Some("right") => put(&mut run.format, "wrap", "right"),
                            _ => {}
                        }
                    }
                    return self.emit(runs, run);
                }
            }
            // A picture that is only a link is named, never fetched.
            run.kind = "kept".into();
            run.format.clear();
            run.item = self.keep(node, "Linked picture", &run.alt.clone())?;
            run.text = run.alt.clone();
            run.alt.clear();
            return self.emit(runs, run);
        }
        if node.is("mc:AlternateContent") && pictures.is_empty() && !other && !words {
            // Something newer, with something older that stands for it.
            let inner = node
                .child("mc:Fallback")
                .filter(|f| f.children.iter().any(|c| c.is("w:t") || c.is("w:sym")))
                .or_else(|| node.child("mc:Choice"));
            for child in inner.map_or(&[][..], |i| &i.children) {
                if !child.is("mc:AlternateContent") && !child.is_text() {
                    let known = !matches!(child.short(), "w:drawing" | "w:pict" | "w:object");
                    if known {
                        let format = run.format.clone();
                        return self.run_child(child, &format, runs, 0);
                    }
                }
            }
        }
        let label = label_of(node);
        let shown = shown(node);
        run.kind = "kept".into();
        run.format.clear();
        run.item = self.keep(node, label, &shown)?;
        run.text = shown;
        self.emit(runs, run)
    }

    fn picture(&mut self, name: &str) -> Result<i64, Error> {
        if let Some(at) = self.images.get(name) {
            return Ok(*at);
        }
        let Some(data) = self.budget.part(self.parts, name)? else {
            return Ok(-1);
        };
        self.budget.image(data.len())?;
        self.text.images.push(Image {
            content_type: self.type_of(name),
            data,
        });
        let at = self.text.images.len() as i64 - 1;
        self.images.insert(name.to_owned(), at);
        Ok(at)
    }

    fn type_of(&self, name: &str) -> String {
        if let Some(found) = self.types.get(&format!("/{name}").to_ascii_lowercase()) {
            return found.clone();
        }
        let extension = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        self.types
            .get(&extension)
            .cloned()
            .unwrap_or_else(|| image_type(name).to_owned())
    }

    /// Carries a piece as it stands: its XML and every part it reaches. Nothing in it is run,
    /// followed or fetched, and macros are left behind.
    fn keep(&mut self, node: &Elem, label: &str, text: &str) -> Result<i64, Error> {
        let mut node = node.clone();
        let mut ids: Vec<(String, String)> = Vec::new();
        let numbers = &self.numbers;
        node.rewrite(&mut |element, name, value| {
            if name.short.starts_with("r:") && !value.is_empty() {
                let at = ids.iter().position(|(old, _)| old == value);
                let at = at.unwrap_or_else(|| {
                    ids.push((value.to_owned(), format!("k{}", ids.len() + 1)));
                    ids.len() - 1
                });
                return Some(ids[at].1.clone());
            }
            if element.short == "w:numId" && name.short == "w:val" {
                return numbers.get(value).map(|n| format!("{KEPT_LIST}{}", n.list));
            }
            None
        });
        let mut kept = Kept {
            label: label.to_owned(),
            text: text.to_owned(),
            format: "docx".into(),
            xml: node.render(&self.scope),
            ..Kept::default()
        };
        self.budget.item(kept.xml.len())?;
        let mut names: HashMap<String, String> = HashMap::new();
        let mut waiting: Vec<(String, String, Rel)> = ids
            .into_iter()
            .filter_map(|(old, new)| Some((String::new(), new, self.rels.get(&old)?.clone())))
            .collect();
        waiting.reverse();
        while let Some((from, id, rel)) = waiting.pop() {
            if rel.kind.to_ascii_lowercase().contains("vba") || rel.kind == "wordVbaData" {
                continue;
            }
            let mut link = Link {
                from,
                id,
                kind: rel.long.clone(),
                target: rel.target.clone(),
                external: rel.external,
            };
            if !rel.external {
                if let Some(name) = names.get(&rel.target) {
                    link.target.clone_from(name);
                } else {
                    let Some(data) = self.budget.part(self.parts, &rel.target)? else {
                        continue;
                    };
                    self.budget.item(0)?;
                    let base = rel.target.rsplit('/').next().unwrap_or("part").to_owned();
                    let mut name = base.clone();
                    let mut n = 2;
                    while kept.parts.iter().any(|p| p.name == name) {
                        name = format!("{n}-{base}");
                        n += 1;
                    }
                    names.insert(rel.target.clone(), name.clone());
                    link.target.clone_from(&name);
                    kept.parts.push(Part {
                        name: name.clone(),
                        content_type: self.type_of(&rel.target),
                        data,
                    });
                    let theirs = relationships(self.parts, self.budget, &rel.target)?;
                    let mut theirs: Vec<(String, Rel)> = theirs.into_iter().collect();
                    theirs.sort_by(|a, b| b.0.cmp(&a.0));
                    for (id, rel) in theirs {
                        waiting.push((name.clone(), id, rel));
                    }
                }
            }
            kept.links.push(link);
        }
        self.text.kept.push(kept);
        Ok(self.text.kept.len() as i64 - 1)
    }

    fn equation(&mut self, node: &Elem) -> Result<Run, Error> {
        let display = node.is("m:oMathPara");
        let mut all = Some(Vec::new());
        if display {
            for math in node.all("m:oMath") {
                match (mathml::read_office(math), &mut all) {
                    (Some(found), Some(all)) => all.extend(found),
                    _ => all = None,
                }
            }
        } else {
            all = mathml::read_office(node);
        }
        let mut run = Run::default();
        match all {
            Some(math) => {
                run.kind = "equation".into();
                run.text = mathml::words(&math);
                run.target = mathml::write(&math, display);
            }
            None => {
                run.kind = "kept".into();
                run.text = shown(node);
                run.item = self.keep(node, "Equation", &run.text.clone())?;
            }
        }
        Ok(run)
    }

    fn who(node: &Elem) -> (String, String) {
        (
            node.attr("w:author").unwrap_or("").to_owned(),
            node.attr("w:date").unwrap_or("").to_owned(),
        )
    }

    fn mark(&mut self, child: &Elem, runs: Option<&mut Vec<Run>>) -> bool {
        let id = child.attr("w:id").unwrap_or("");
        match child.short() {
            "w:bookmarkStart" => {
                let name = child.attr("w:name").unwrap_or("");
                // Where the caret last was is nobody's bookmark.
                if !name.is_empty() && name != "_GoBack" {
                    self.bookmark_ids.insert(id.to_owned(), name.to_owned());
                    self.flow.open_bookmark(name);
                }
            }
            "w:bookmarkEnd" => {
                if let Some(name) = self.bookmark_ids.remove(id) {
                    self.flow.close_bookmark(&name, runs);
                }
            }
            "w:commentRangeStart" => self.flow.open_comment(id),
            "w:commentRangeEnd" => {
                self.seen_comments.insert(id.to_owned());
                self.flow.close_comment(id, runs);
            }
            _ => return false,
        }
        true
    }

    fn inline(&mut self, node: &Elem, runs: &mut Vec<Run>, depth: usize) -> Result<(), Error> {
        if depth > NESTING * 2 {
            return Err(Error::limit("levels of nesting"));
        }
        for child in &node.children {
            if child.is_text() || self.mark(child, Some(runs)) {
                continue;
            }
            match child.short() {
                "w:r" => {
                    if let Some(comment) = child.child("w:commentReference") {
                        // A comment on a place, not on words.
                        let id = comment.attr("w:id").unwrap_or("").to_owned();
                        if self.seen_comments.insert(id.clone()) {
                            self.flow.open_comment(&id);
                            self.flow.close_comment(&id, Some(runs));
                        }
                    }
                    self.run(child, runs, depth)?;
                }
                "w:hyperlink" => {
                    let target = child
                        .attr("r:id")
                        .and_then(|id| self.rels.get(id))
                        .map(|rel| rel.target.clone());
                    let anchor = child.attr("w:anchor").unwrap_or("");
                    let target = match target {
                        Some(target) if anchor.is_empty() => target,
                        Some(target) => format!("{target}#{anchor}"),
                        None if anchor.is_empty() => String::new(),
                        None => format!("#{anchor}"),
                    };
                    self.links.push(target);
                    let done = self.inline(child, runs, depth + 1);
                    self.links.pop();
                    done?;
                }
                "w:fldSimple" => {
                    let instruction = child.attr("w:instr").unwrap_or("").to_owned();
                    let locked = matches!(child.attr("w:fldLock"), Some("1" | "true" | "on"));
                    self.fields.push(Field {
                        through: goes_through(&instruction),
                        instruction: if locked {
                            format!("!{instruction}")
                        } else {
                            instruction
                        },
                        in_result: true,
                        text: String::new(),
                        format: None,
                    });
                    self.inline(child, runs, depth + 1)?;
                    self.end_field(runs)?;
                }
                "w:ins" | "w:moveTo" => {
                    self.flow.inserted.push(Self::who(child));
                    let done = self.inline(child, runs, depth + 1);
                    self.flow.inserted.pop();
                    done?;
                }
                "w:del" | "w:moveFrom" => {
                    self.flow.deleted.push(Self::who(child));
                    let done = self.inline(child, runs, depth + 1);
                    self.flow.deleted.pop();
                    done?;
                }
                "w:sdt" => {
                    if transparent(child) {
                        if let Some(content) = child.child("w:sdtContent") {
                            self.inline(content, runs, depth + 1)?;
                        }
                    } else {
                        let text = shown(child);
                        let mut run = Run {
                            kind: "kept".into(),
                            ..Run::default()
                        };
                        run.item = self.keep(child, "Content control", &text)?;
                        run.text = text;
                        self.emit(runs, run)?;
                    }
                }
                "w:smartTag" | "w:customXml" | "w:dir" | "w:bdo" => {
                    self.inline(child, runs, depth + 1)?;
                }
                "mc:AlternateContent" => {
                    if let Some(choice) = child
                        .child("mc:Choice")
                        .or_else(|| child.child("mc:Fallback"))
                    {
                        self.inline(choice, runs, depth + 1)?;
                    }
                }
                "m:oMathPara" | "m:oMath" => {
                    let run = self.equation(child)?;
                    self.emit(runs, run)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Reads a paragraph, and the page setup it ends when it ends a section.
    fn paragraph(
        &mut self,
        node: &Elem,
        depth: usize,
        out: &mut Vec<Block>,
        place: Place,
    ) -> Result<(), Error> {
        self.budget.item(0)?;
        let ppr = node.child("w:pPr");
        let style = ppr.and_then(|p| p.val("w:pStyle")).unwrap_or("");
        if style == BETWEEN {
            return Ok(());
        }
        let effective = if style.is_empty() {
            self.default_paragraph.clone()
        } else {
            style.to_owned()
        };
        let mut block = Block::paragraph(Vec::new());
        block.format = paragraph_format(ppr, false);
        if self.styles.contains_key(style)
            && style != self.default_paragraph
            && !style.starts_with(OWN)
        {
            block.style = style.to_owned();
        }
        if style == "Office-caption" {
            block.kind = "caption".into();
        }
        let mut outline = None;
        let mut list: (Option<String>, Option<usize>) = (None, None);
        for style in self.chain(&effective).iter().rev() {
            outline = style.outline.or(outline);
            if style.list.is_some() {
                list.0.clone_from(&style.list);
                list.1 = Some(0);
            }
            list.1 = style.level.or(list.1);
        }
        if let Some(level) = style
            .strip_prefix("Office-heading-")
            .and_then(|n| n.parse::<usize>().ok())
        {
            outline = Some(level.saturating_sub(1));
        }
        if let Some(own) = ppr
            .and_then(|p| p.val("w:outlineLvl"))
            .and_then(|v| v.parse::<usize>().ok())
        {
            outline = Some(own);
        }
        let own = numbering_of(ppr);
        let list = (own.0.or(list.0), own.1.or(list.1).unwrap_or(0));

        self.flow.start(&mut block.runs);
        let mut runs = std::mem::take(&mut block.runs);
        self.inline(node, &mut runs, depth)?;
        // A field whose result goes on past the paragraph is only its words.
        for at in 0..self.fields.len() {
            let field = &mut self.fields[at];
            if field.in_result && !field.through {
                field.through = true;
                let run = Run {
                    text: std::mem::take(&mut field.text),
                    format: field.format.take().unwrap_or_default(),
                    ..Run::default()
                };
                self.flow.push(&mut runs, run);
            }
        }
        block.runs = runs;
        if let Some(level) = outline.filter(|l| *l < 9) {
            block.kind = "heading".into();
            block.level = level + 1;
        }
        if let Some(number) = list
            .0
            .and_then(|id| Some((self.numbers.get(&id)?.clone(), id)))
        {
            let (number, id) = number;
            let level = list.1;
            let shows = self
                .text
                .list(&number.list)
                .and_then(|l| l.levels.get(level))
                .is_some_and(|l| l.format != "none" || !l.text.is_empty());
            if shows {
                block.list = number.list;
                block.list_level = level + 1;
                block.checked = number.checked;
                if let Some(start) = number.starts.get(&level) {
                    if self.used_starts.insert(format!("{id} {level}")) {
                        block.restart = *start;
                    }
                }
                if block.kind == "paragraph" {
                    block.kind = "list-item".into();
                }
            }
        }
        if let Some(mark) = ppr.and_then(|p| p.child("w:rPr")) {
            for (name, inserted) in [
                ("w:ins", true),
                ("w:moveTo", true),
                ("w:del", false),
                ("w:moveFrom", false),
            ] {
                if let Some(change) = mark.child(name) {
                    let (author, date) = Self::who(change);
                    let id = self.flow.change_by(inserted, &author, &date);
                    if inserted {
                        block.inserted = id;
                    } else {
                        block.deleted = id;
                    }
                }
            }
        }
        let section = ppr
            .and_then(|p| p.child("w:sectPr"))
            .filter(|_| place == Place::Body);
        let bare = block.kind == "paragraph" && block.runs.is_empty();
        if section.is_none() || !bare {
            // Word places an equation on a line of its own by the equation, not by its paragraph.
            let alone = block.kind == "paragraph" && block.list.is_empty() && block.runs.len() == 1;
            if let Some(math) = node.child("m:oMathPara").filter(|_| alone) {
                let side = math
                    .child("m:oMathParaPr")
                    .and_then(|p| p.child("m:jc"))
                    .and_then(|j| j.attr("m:val"));
                block.format.remove("align");
                match side {
                    Some("left") => put(&mut block.format, "align", "start"),
                    Some("right") => put(&mut block.format, "align", "end"),
                    _ => {}
                }
            }
            out.push(block);
        }
        if let Some(section) = section {
            let section = self.section(section)?;
            self.sections.push(section);
            out.push(Block::new("section-break"));
        }
        Ok(())
    }

    fn section(&mut self, node: &Elem) -> Result<Section, Error> {
        let mut section = Section::new();
        // Headers a section does not name are those of the section before.
        if let Some(before) = self.sections.last() {
            section.header.clone_from(&before.header);
            section.footer.clone_from(&before.footer);
            section.first_header.clone_from(&before.first_header);
            section.first_footer.clone_from(&before.first_footer);
            section.even_header.clone_from(&before.even_header);
            section.even_footer.clone_from(&before.even_footer);
        }
        section.start = match node.val("w:type") {
            Some("continuous") => "continuous",
            Some("oddPage") => "odd-page",
            Some("evenPage") => "even-page",
            _ => "next-page",
        }
        .into();
        if let Some(size) = node.child("w:pgSz") {
            section.width = twips(size.attr("w:w")).unwrap_or(612.0);
            section.height = twips(size.attr("w:h")).unwrap_or(792.0);
            if size.attr("w:orient") == Some("landscape") {
                section.orientation = "landscape".into();
            }
        }
        if let Some(margins) = node.child("w:pgMar") {
            let side = |name: &str, plain: f64| twips(margins.attr(name)).unwrap_or(plain);
            // A negative margin is a distance the header may not push.
            section.margin_top = side("w:top", 72.0).abs();
            section.margin_bottom = side("w:bottom", 72.0).abs();
            section.margin_left = side("w:left", 72.0);
            section.margin_right = side("w:right", 72.0);
            section.header_distance = side("w:header", 36.0);
            section.footer_distance = side("w:footer", 36.0);
        }
        if let Some(columns) = node.child("w:cols") {
            section.columns = columns
                .attr("w:num")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 45);
            section.column_gap = twips(columns.attr("w:space")).unwrap_or(36.0);
        }
        if let Some(numbers) = node.child("w:pgNumType") {
            section.page_start = numbers
                .attr("w:start")
                .and_then(|v| v.parse::<i64>().ok())
                .unwrap_or(-1);
        }
        section.first_page_different = node.child("w:titlePg").is_some_and(is_on);
        section.even_pages_different = self.even_pages;
        for reference in &node.children {
            let header = reference.is("w:headerReference");
            if !header && !reference.is("w:footerReference") {
                continue;
            }
            let Some(target) = reference
                .attr("r:id")
                .and_then(|id| self.rels.get(id))
                .map(|r| r.target.clone())
            else {
                continue;
            };
            let blocks = self.header(&target)?;
            let zone = match (reference.attr("w:type"), header) {
                (Some("first"), true) => &mut section.first_header,
                (Some("first"), false) => &mut section.first_footer,
                (Some("even"), true) => &mut section.even_header,
                (Some("even"), false) => &mut section.even_footer,
                (_, true) => &mut section.header,
                (_, false) => &mut section.footer,
            };
            *zone = blocks;
        }
        Ok(section)
    }

    fn header(&mut self, part: &str) -> Result<Vec<Block>, Error> {
        if let Some(found) = self.headers.get(part) {
            return Ok(found.clone());
        }
        let blocks = self.story(part, None)?.unwrap_or_default();
        self.headers.insert(part.to_owned(), blocks.clone());
        Ok(blocks)
    }

    /// Reads another part's blocks with its own relationships, leaving this one's in place.
    fn story(&mut self, part: &str, root: Option<&Elem>) -> Result<Option<Vec<Block>>, Error> {
        let held_flow = std::mem::take(&mut self.flow);
        let held_fields = std::mem::take(&mut self.fields);
        let held_links = std::mem::take(&mut self.links);
        let held_ids = std::mem::take(&mut self.bookmark_ids);
        let result = (|| {
            if let Some(root) = root {
                return self.blocks(root, 0, Place::Inside).map(Some);
            }
            let Some(data) = self.budget.part(self.parts, part)? else {
                return Ok(None);
            };
            let rels = relationships(self.parts, self.budget, part)?;
            let tree = parse(&data)?;
            let held_rels = std::mem::replace(&mut self.rels, rels);
            let held_scope = std::mem::replace(&mut self.scope, tree.scope);
            let blocks = self.blocks(&tree.root, 0, Place::Inside);
            self.rels = held_rels;
            self.scope = held_scope;
            blocks.map(Some)
        })();
        let mut inner = std::mem::replace(&mut self.flow, held_flow);
        self.fields = held_fields;
        self.links = held_links;
        self.bookmark_ids = held_ids;
        let mut result = result;
        if let Ok(Some(blocks)) = &mut result {
            inner.end_story(blocks.last_mut().map(|b| &mut b.runs));
        }
        // Changes are known by who and when, so the ones met inside are told again here.
        for change in &inner.changes {
            let id = self
                .flow
                .change_by(change.kind == "insert", &change.author, &change.date);
            if id != change.id {
                if let Ok(Some(blocks)) = &mut result {
                    rename(blocks, &change.id, &id);
                }
            }
        }
        result
    }

    fn table(&mut self, node: &Elem, depth: usize) -> Result<Block, Error> {
        let mut block = Block::new("table");
        let properties = node.child("w:tblPr");
        block.format = table_format(properties, false);
        let style = properties.and_then(|p| p.val("w:tblStyle")).unwrap_or("");
        if self.styles.contains_key(style) && !style.starts_with(OWN) {
            block.style = style.to_owned();
        }
        if let Some(grid) = node.child("w:tblGrid") {
            for column in grid.all("w:gridCol").take(1000) {
                block
                    .columns
                    .push(twips(column.attr("w:w")).unwrap_or(0.0).max(0.0));
            }
        }
        let mut merges: HashMap<usize, (usize, usize)> = HashMap::new();
        let mut table_rows = Vec::new();
        gather(node, "w:tr", &mut table_rows, 0);
        for tr in table_rows {
            self.budget.item(0)?;
            let properties = tr.child("w:trPr");
            let mut row = Row::default();
            if let Some(properties) = properties {
                if properties.child("w:tblHeader").is_some_and(is_on) {
                    put(&mut row.format, "header", "true");
                }
                if properties.child("w:cantSplit").is_some_and(is_on) {
                    put(&mut row.format, "keep_together", "true");
                }
                if let Some(height) = properties.child("w:trHeight") {
                    let exact = height.attr("w:hRule") == Some("exact");
                    let sign = if exact { "=" } else { ">=" };
                    if let Some(value) = twips(height.attr("w:val")).filter(|v| *v > 0.0) {
                        put(&mut row.format, "height", format!("{sign}{}", said(value)));
                    }
                }
                for (name, key) in [("w:ins", "inserted"), ("w:del", "deleted")] {
                    if let Some(change) = properties.child(name) {
                        let (author, date) = Self::who(change);
                        let id = self.flow.change_by(key == "inserted", &author, &date);
                        put(&mut row.format, key, id);
                    }
                }
            }
            let mut column = properties
                .and_then(|p| p.val("w:gridBefore"))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0)
                .min(1000);
            for _ in 0..column.min(63) {
                row.cells.push(Cell {
                    column_span: 1,
                    row_span: 1,
                    ..Cell::default()
                });
            }
            let mut cells = Vec::new();
            gather(tr, "w:tc", &mut cells, 0);
            for tc in cells {
                self.budget.item(0)?;
                let properties = tc.child("w:tcPr");
                let span = properties
                    .and_then(|p| p.val("w:gridSpan"))
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 1000);
                let continues = |name: &str| {
                    properties
                        .and_then(|p| p.child(name))
                        .map(|v| v.attr("w:val").unwrap_or("continue") == "continue")
                };
                if continues("w:hMerge") == Some(true) {
                    if let Some(last) = row.cells.last_mut() {
                        last.column_span += span;
                        column += span;
                        continue;
                    }
                }
                let vertical = continues("w:vMerge");
                if vertical == Some(true) {
                    if let Some(&(r, c)) = merges.get(&column) {
                        let above = block.rows.get_mut(r).and_then(|r| r.cells.get_mut(c));
                        if let Some(cell) = above {
                            cell.row_span += 1;
                            // The line under a joined cell is that of its last row.
                            let last = cell_format(properties).remove("border_bottom");
                            if let Some(line) = last {
                                put(&mut cell.format, "border_bottom", line);
                            }
                            column += span;
                            continue;
                        }
                    }
                }
                let mut cell = Cell {
                    column_span: span,
                    row_span: 1,
                    ..Cell::default()
                };
                cell.format = cell_format(properties);
                cell.blocks = self.blocks(tc, depth + 1, Place::Inside)?;
                if vertical == Some(false) {
                    merges.insert(column, (block.rows.len(), row.cells.len()));
                } else {
                    merges.remove(&column);
                }
                row.cells.push(cell);
                column += span;
            }
            block.rows.push(row);
        }
        self.dress(&mut block, style, properties);
        Ok(block)
    }

    /// Gives the cells what the parts of the table's style say of them: a header's fill, bands.
    fn dress(&mut self, block: &mut Block, style: &str, properties: Option<&Elem>) {
        let chain = self.chain(style);
        let parts: Vec<StylePart> = chain
            .iter()
            .rev()
            .flat_map(|s| s.parts.iter().cloned())
            .collect();
        if parts.is_empty() {
            return;
        }
        let bands = (
            chain.iter().find_map(|s| s.bands.0).unwrap_or(1).max(1),
            chain.iter().find_map(|s| s.bands.1).unwrap_or(1).max(1),
        );
        if self.chains.is_none() {
            self.chains = Some(Chains::of(&self.text));
        }
        if let Some(chains) = &self.chains {
            crate::looks::dress(block, &parts, parts_shown(properties, bands), chains);
        }
    }

    fn blocks(&mut self, node: &Elem, depth: usize, place: Place) -> Result<Vec<Block>, Error> {
        let mut out = Vec::new();
        self.block_children(&node.children, depth, &mut out, place)?;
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
        let mut at = 0;
        while at < children.len() {
            let child = &children[at];
            at += 1;
            if child.is_text() || self.mark(child, None) {
                continue;
            }
            match child.short() {
                "w:p" => {
                    if begins_contents(child) && self.fields.is_empty() {
                        // The contents list is every paragraph to the end of its field.
                        let from = at - 1;
                        let mut open = field_balance(child);
                        while open > 0 && at < children.len() {
                            open += field_balance(&children[at]);
                            at += 1;
                        }
                        let block = self.contents(&children[from..at], depth)?;
                        out.push(block);
                    } else {
                        self.paragraph(child, depth, out, place)?;
                    }
                }
                "w:tbl" => {
                    self.budget.item(0)?;
                    let table = self.table(child, depth + 1)?;
                    out.push(table);
                }
                "w:sdt" => {
                    let gallery = child
                        .path(&["w:sdtPr", "w:docPartObj"])
                        .and_then(|d| d.val("w:docPartGallery"));
                    let content = child.child("w:sdtContent");
                    let empty = Vec::new();
                    let inner = content.map_or(&empty, |c| &c.children);
                    if gallery == Some("Table of Contents") {
                        let block = self.contents(inner, depth)?;
                        out.push(block);
                    } else if transparent(child) {
                        self.block_children(inner, depth + 1, out, place)?;
                    } else {
                        let text = shown(child);
                        let item = self.keep(child, "Content control", &text)?;
                        out.push(kept_block(item, text));
                    }
                }
                "w:customXml" => self.block_children(&child.children, depth + 1, out, place)?,
                "w:ins" | "w:moveTo" => {
                    self.flow.inserted.push(Self::who(child));
                    let done = self.block_children(&child.children, depth + 1, out, place);
                    self.flow.inserted.pop();
                    done?;
                }
                "w:del" | "w:moveFrom" => {
                    self.flow.deleted.push(Self::who(child));
                    let done = self.block_children(&child.children, depth + 1, out, place);
                    self.flow.deleted.pop();
                    done?;
                }
                "mc:AlternateContent" => {
                    if let Some(choice) = child
                        .child("mc:Choice")
                        .or_else(|| child.child("mc:Fallback"))
                    {
                        self.block_children(&choice.children, depth + 1, out, place)?;
                    }
                }
                "w:altChunk" => {
                    let item = self.keep(child, "Included document", "")?;
                    out.push(kept_block(item, String::new()));
                }
                "m:oMathPara" | "m:oMath" => {
                    let run = self.equation(child)?;
                    let mut block = Block::new("equation");
                    self.flow.push(&mut block.runs, run);
                    out.push(block);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn contents(&mut self, children: &[Elem], depth: usize) -> Result<Block, Error> {
        let mut block = Block::new("contents");
        put(&mut block.format, "levels", "1-3");
        let mut entries = Vec::new();
        let mut started = false;
        for child in children {
            if begins_contents(child) {
                started = true;
                if let Some(levels) = levels_of(child) {
                    put(&mut block.format, "levels", levels);
                }
            }
            let mut found = Vec::new();
            self.block_children_of_contents(child, depth, &mut found)?;
            for mut entry in found {
                if !started {
                    if entry.runs.is_empty() {
                        continue;
                    }
                    if block.runs.is_empty() {
                        block.style = std::mem::take(&mut entry.style);
                        block.runs = entry.runs;
                        continue;
                    }
                }
                let role = child
                    .path(&["w:pPr"])
                    .and_then(|p| p.val("w:pStyle"))
                    .map(|id| {
                        let role = self.text.style(id).map_or("", |s| s.role.as_str());
                        let role = if role.is_empty() {
                            id.strip_prefix(OWN).unwrap_or("")
                        } else {
                            role
                        };
                        role.strip_prefix("contents-")
                            .and_then(|n| n.parse::<usize>().ok())
                            .unwrap_or(1)
                    });
                entry.level = role.unwrap_or(1);
                entry.kind = "paragraph".into();
                if !entry.runs.is_empty() {
                    entries.push(entry);
                }
            }
        }
        block.blocks = entries;
        Ok(block)
    }

    fn block_children_of_contents(
        &mut self,
        child: &Elem,
        depth: usize,
        out: &mut Vec<Block>,
    ) -> Result<(), Error> {
        if child.is_text() || self.mark(child, None) {
            return Ok(());
        }
        if child.is("w:p") {
            return self.paragraph(child, depth + 1, out, Place::Inside);
        }
        if let Some(content) = child.child("w:sdtContent") {
            for inner in &content.children {
                self.block_children_of_contents(inner, depth, out)?;
            }
        }
        Ok(())
    }
}

fn kept_block(item: i64, text: String) -> Block {
    let mut block = Block::new("kept");
    block.runs.push(Run {
        kind: "kept".into(),
        text,
        item,
        ..Run::default()
    });
    block
}

pub(crate) fn rename(blocks: &mut [Block], old: &str, new: &str) {
    let swap = |id: &mut String| {
        if id == old {
            new.clone_into(id);
        }
    };
    for block in blocks {
        swap(&mut block.inserted);
        swap(&mut block.deleted);
        for run in &mut block.runs {
            swap(&mut run.inserted);
            swap(&mut run.deleted);
        }
        for row in &mut block.rows {
            for key in ["inserted", "deleted"] {
                if let Some(id) = row.format.get_mut(key) {
                    swap(id);
                }
            }
            for cell in &mut row.cells {
                rename(&mut cell.blocks, old, new);
            }
        }
        rename(&mut block.blocks, old, new);
    }
}

/// The wrappers other programs put around plain text to keep their own notes on it.
fn transparent(node: &Elem) -> bool {
    node.child("w:sdtPr").is_none_or(|p| {
        p.val("w:tag").is_some_and(|t| t.starts_with("goog_rdk"))
            || p.children.iter().all(Elem::is_text)
    })
}

fn vml_size(style: &str) -> (f64, f64) {
    let side = |name: &str| {
        style
            .split(';')
            .filter_map(|p| p.split_once(':'))
            .find(|(n, _)| n.trim() == name)
            .and_then(|(_, v)| {
                let v = v.trim();
                let split = v.find(|c: char| c.is_ascii_alphabetic())?;
                let n: f64 = v[..split].parse().ok()?;
                match &v[split..] {
                    "pt" => Some(points(n)),
                    "in" => Some(points(n * 72.0)),
                    "px" => Some(points(n * 0.75)),
                    _ => None,
                }
            })
            .filter(|v| (0.0..=100_000.0).contains(v))
            .unwrap_or(0.0)
    };
    (side("width"), side("height"))
}

fn label_of(node: &Elem) -> &'static str {
    let mut label = "Drawing";
    let mut rank = 0;
    node.walk(&mut |n| {
        let local = n.name.local.as_str();
        let (name, weight) = match local {
            "OLEObject" => ("Embedded object", 4),
            "chart" if n.name.namespace.contains("chart") => ("Chart", 3),
            "control" => ("Form control", 2),
            "txbxContent" | "txBody" => ("Text box", 1),
            _ => return,
        };
        if weight > rank {
            label = name;
            rank = weight;
        }
    });
    label
}

/// The words a piece shows, a paragraph to a line. Of two versions of one thing, the first.
fn shown(node: &Elem) -> String {
    fn walk(node: &Elem, out: &mut String) {
        for child in &node.children {
            match child.short() {
                "w:t" | "a:t" | "m:t" => out.push_str(&child.text_content()),
                "w:tab" => out.push('\t'),
                "w:br" => out.push('\n'),
                "mc:Fallback" if node.child("mc:Choice").is_some() => {}
                "w:sdtPr" | "w:pPr" | "w:rPr" | "w:instrText" | "w:delText" => {}
                "w:p" | "a:p" => {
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
    out
}

fn instruction_in(node: &Elem) -> String {
    let mut out = String::new();
    node.walk(&mut |n| {
        if n.is("w:instrText") {
            out.push_str(&n.text_content());
        } else if n.is("w:fldSimple") {
            out.push_str(n.attr("w:instr").unwrap_or(""));
        }
    });
    out
}

fn begins_contents(node: &Elem) -> bool {
    if !node.is("w:p") {
        return false;
    }
    let instruction = instruction_in(node);
    let instruction = instruction.trim_start().trim_start_matches('!');
    // A list of figures is a TOC field too, but says \c.
    instruction.split_whitespace().next() == Some("TOC")
        && !instruction
            .split("HYPERLINK")
            .next()
            .is_some_and(|i| i.contains("\\c"))
}

fn levels_of(node: &Elem) -> Option<String> {
    let instruction = instruction_in(node);
    let rest = instruction.split("\\o").nth(1)?;
    let levels: String = rest
        .split('"')
        .nth(1)?
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    let (from, to) = levels.split_once('-')?;
    let fine = |n: &str| n.parse::<usize>().is_ok_and(|n| (1..=9).contains(&n));
    (fine(from) && fine(to)).then_some(levels)
}

fn field_balance(node: &Elem) -> i64 {
    let mut open = 0;
    node.walk(&mut |n| {
        if n.is("w:fldChar") {
            match n.attr("w:fldCharType") {
                Some("begin") => open += 1,
                Some("end") => open -= 1,
                _ => {}
            }
        }
    });
    open
}

fn quoted(rest: &str) -> String {
    let rest = rest.trim_start();
    match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or("").to_owned(),
        None => rest.split_whitespace().next().unwrap_or("").to_owned(),
    }
}

fn pattern_of(instruction: &str) -> Option<String> {
    let rest = instruction.split("\\@").nth(1)?;
    let pattern = quoted(rest);
    (!pattern.is_empty() && pattern.len() < 100).then_some(pattern)
}

/// What a field is: one the model names, a reference, or its instruction after `=`.
fn field_run(instruction: &str) -> Run {
    let locked = instruction.starts_with('!');
    let instruction = instruction.trim_start_matches('!').trim();
    let mut words = instruction.split_whitespace();
    let mut run = Run {
        kind: "field".into(),
        ..Run::default()
    };
    let name = words.next().unwrap_or("").to_ascii_uppercase();
    run.target = match name.as_str() {
        "PAGE" => "page".into(),
        "NUMPAGES" => "pages".into(),
        "DATE" | "TIME" if locked => "date-fixed".into(),
        "CREATEDATE" | "SAVEDATE" | "PRINTDATE" => "date-fixed".into(),
        "DATE" | "TIME" => "date".into(),
        "TITLE" => "title".into(),
        "AUTHOR" => "author".into(),
        "REF" | "PAGEREF" => {
            run.kind = "reference".into();
            let bookmark = words.next().unwrap_or("").to_owned();
            if name == "PAGEREF" {
                format!("page:{bookmark}")
            } else {
                bookmark
            }
        }
        _ => format!(
            "={}",
            instruction.split_whitespace().collect::<Vec<_>>().join(" ")
        ),
    };
    run
}

/// Elements named `name` in order, looking through content controls and revision marks.
fn gather<'a>(node: &'a Elem, name: &str, out: &mut Vec<&'a Elem>, depth: usize) {
    for child in &node.children {
        if child.is(name) {
            out.push(child);
        } else if depth < NESTING
            && matches!(
                child.short(),
                "w:sdt" | "w:sdtContent" | "w:customXml" | "w:ins" | "w:moveTo"
            )
        {
            gather(child, name, out, depth + 1);
        }
    }
}

fn content_types(
    parts: &mut dyn Parts,
    budget: &mut Budget,
) -> Result<HashMap<String, String>, Error> {
    let mut out = HashMap::new();
    if let Some(data) = budget.part(parts, "[Content_Types].xml")? {
        for node in &parse(&data)?.root.children {
            let kind = node.attr("ContentType").unwrap_or("").to_owned();
            if let Some(name) = node.attr("PartName").or_else(|| node.attr("Extension")) {
                out.insert(name.to_ascii_lowercase(), kind);
            }
        }
    }
    Ok(out)
}

fn read_numbering(reading: &mut Reading, root: &Elem) {
    let mut abstracts: Vec<(String, Vec<Level>)> = Vec::new();
    for node in root.all("w:abstractNum") {
        let mut levels = Vec::new();
        for level in node.all("w:lvl") {
            let at = level
                .attr("w:ilvl")
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|v| *v < 9);
            if let Some(at) = at {
                while levels.len() <= at {
                    levels.push(plain_level());
                }
                levels[at] = level_of(level);
            }
        }
        let id = node.attr("w:abstractNumId").unwrap_or("").to_owned();
        // A definition that only names a list style is that style's.
        if levels.is_empty() {
            levels.push(plain_level());
        }
        abstracts.push((id, levels));
    }
    let ticked = |levels: &[Level]| levels.iter().any(|l| matches!(l.text.as_str(), "☑" | "☒"));
    let open = |levels: &[Level]| {
        let mut levels = levels.to_vec();
        for level in &mut levels {
            if matches!(level.text.as_str(), "☑" | "☒") {
                level.text = "☐".into();
                level.kind = "check".into();
            }
        }
        levels
    };
    let mut lists: HashMap<String, (String, bool)> = HashMap::new();
    for at in 0..abstracts.len() {
        let (id, levels) = &abstracts[at];
        let checked = ticked(levels);
        let levels = open(levels);
        // The ticked twin of the list before it.
        let twin = at
            .checked_sub(1)
            .map(|b| &abstracts[b])
            .filter(|(_, before)| checked && *before == levels)
            .map(|(id, _)| id.clone());
        let list = twin.unwrap_or_else(|| id.clone());
        if list == *id {
            reading.text.lists.push(List {
                id: id.clone(),
                levels,
            });
        }
        lists.insert(id.clone(), (list, checked));
    }
    for node in root.all("w:num") {
        let (Some(id), Some((list, checked))) = (
            node.attr("w:numId"),
            node.val("w:abstractNumId").and_then(|a| lists.get(a)),
        ) else {
            continue;
        };
        let mut number = Numbered {
            list: list.clone(),
            starts: HashMap::new(),
            checked: *checked,
        };
        let mut own: Option<Vec<Level>> = None;
        for over in node.all("w:lvlOverride") {
            let at = over
                .attr("w:ilvl")
                .and_then(|v| v.parse::<usize>().ok())
                .filter(|v| *v < 9);
            let Some(at) = at else {
                continue;
            };
            if let Some(start) = over.val("w:startOverride").and_then(|v| v.parse().ok()) {
                number.starts.insert(at, start);
            }
            if let Some(level) = over.child("w:lvl") {
                let levels = own.get_or_insert_with(|| {
                    reading
                        .text
                        .list(list)
                        .map(|l| l.levels.clone())
                        .unwrap_or_default()
                });
                while levels.len() <= at {
                    levels.push(plain_level());
                }
                levels[at] = level_of(level);
            }
        }
        if let Some(levels) = own {
            number.list = format!("num-{id}");
            number.checked = ticked(&levels);
            reading.text.lists.push(List {
                id: number.list.clone(),
                levels: open(&levels),
            });
        }
        reading.numbers.insert(id.to_owned(), number);
    }
}

pub(crate) fn read(parts: &mut dyn Parts, budget: &mut Budget) -> Result<OfficeText, Error> {
    let mut main = "word/document.xml".to_owned();
    for rel in relationships(parts, budget, "")?.into_values() {
        if rel.kind == "officeDocument" && !rel.external {
            main = rel.target;
        }
    }
    let data = budget
        .part(parts, &main)?
        .ok_or_else(|| Error::format("the file has no document part"))?;
    let Tree { root, scope } = parse(&data)?;
    drop(data);
    let rels = relationships(parts, budget, &main)?;
    let mut related: BTreeMap<String, String> = BTreeMap::new();
    for rel in rels.values().filter(|r| !r.external) {
        let entry = related
            .entry(rel.kind.clone())
            .or_insert_with(|| rel.target.clone());
        if rel.target < *entry {
            entry.clone_from(&rel.target);
        }
    }
    let mut theme = ThemeFonts::default();
    if let Some(name) = related.get("theme") {
        if let Some(data) = budget.part(parts, name)? {
            theme = ThemeFonts::read(&crate::xml::parse(&data)?);
        }
    }
    let types = content_types(parts, budget)?;
    let mut reading = Reading {
        theme,
        parts,
        budget,
        types,
        styles: HashMap::new(),
        code: Vec::new(),
        default_paragraph: String::new(),
        numbers: HashMap::new(),
        used_starts: Seen::new(),
        rels,
        scope,
        text: OfficeText::default(),
        images: HashMap::new(),
        flow: Flow::default(),
        fields: Vec::new(),
        links: Vec::new(),
        sections: Vec::new(),
        even_pages: false,
        headers: HashMap::new(),
        in_note: false,
        bookmark_ids: HashMap::new(),
        seen_comments: Seen::new(),
        chains: None,
    };
    let mut tab_distance = None;
    if let Some(name) = related.get("settings") {
        if let Some(data) = reading.budget.part(reading.parts, name)? {
            let settings = parse(&data)?.root;
            reading.even_pages = settings.child("w:evenAndOddHeaders").is_some_and(is_on);
            tab_distance = twips(settings.val("w:defaultTabStop")).filter(|v| *v > 0.0);
        }
    }
    if let Some(name) = related.get("numbering") {
        if let Some(data) = reading.budget.part(reading.parts, name)? {
            read_numbering(&mut reading, &parse(&data)?.root);
        }
    }
    if let Some(name) = related.get("styles") {
        if let Some(data) = reading.budget.part(reading.parts, name)? {
            read_styles(&mut reading, &parse(&data)?.root)?;
        }
    }
    let body = root
        .child("w:body")
        .ok_or_else(|| Error::format("the document part has no body"))?;
    let mut blocks = reading.blocks(body, 0, Place::Body)?;
    let last = match body.child("w:sectPr") {
        Some(section) => reading.section(section)?,
        None => reading
            .sections
            .last()
            .cloned()
            .unwrap_or_else(Section::new),
    };
    reading.sections.push(last);
    reading
        .flow
        .end_story(blocks.last_mut().map(|b| &mut b.runs));
    reading.text.blocks = blocks;
    drop(root);

    reading.in_note = true;
    for kind in ["footnote", "endnote"] {
        let Some(name) = related.get(&format!("{kind}s")).cloned() else {
            continue;
        };
        let Some(data) = reading.budget.part(reading.parts, &name)? else {
            continue;
        };
        reading.rels = relationships(reading.parts, reading.budget, &name)?;
        let tree = parse(&data)?;
        reading.scope = tree.scope;
        for note in &tree.root.children {
            // Separator lines are stored as notes of their own types.
            if note.is_text() || note.attr("w:type").is_some_and(|t| t != "normal") {
                continue;
            }
            let Some(id) = note.attr("w:id") else {
                continue;
            };
            let mut blocks = reading.story("", Some(note))?.unwrap_or_default();
            unmark(note, &mut blocks);
            reading.text.notes.push(Note {
                id: format!("{kind}-{id}"),
                kind: kind.into(),
                blocks,
            });
        }
    }
    if let Some(name) = related.get("comments").cloned() {
        read_comments(&mut reading, &name, related.get("commentsExtended"))?;
    }
    read_properties(&mut reading)?;
    let mut text = reading.text;
    text.sections = reading.sections;
    text.changes = reading.flow.changes;
    if let Some(distance) = tab_distance {
        put(&mut text.defaults, "tab_distance", said(distance));
    }
    crate::looks::whole_tabs(&mut text);
    text.tidy();
    Ok(text)
}

/// Takes off the space or tab that follows a note's own number, and the paragraph that holds only the number
/// before a table.
fn unmark(note: &Elem, blocks: &mut Vec<Block>) {
    let first = note
        .child("w:p")
        .is_some_and(|p| p.find("w:footnoteRef").is_some() || p.find("w:endnoteRef").is_some());
    if let (true, Some(run)) = (first, blocks.first_mut().and_then(|b| b.runs.first_mut())) {
        if run.kind == "text" && run.text.starts_with([' ', '\t']) {
            run.text.remove(0);
            if run.text.is_empty() {
                blocks[0].runs.remove(0);
            }
        }
    }
    let alone = first && blocks.len() > 1 && blocks[0] == Block::new("paragraph");
    if alone
        && (blocks[1].only_a_break()
            || matches!(blocks[1].kind.as_str(), "table" | "contents" | "kept"))
    {
        blocks.remove(0);
    }
}

fn read_styles(reading: &mut Reading, root: &Elem) -> Result<(), Error> {
    if let Some(defaults) = root.child("w:docDefaults") {
        let mut format = run_format(defaults.path(&["w:rPrDefault", "w:rPr"]), &reading.theme);
        format.extend(paragraph_format(
            defaults.path(&["w:pPrDefault", "w:pPr"]),
            false,
        ));
        reading.text.defaults = format;
    }
    let mut styles = Vec::new();
    for node in root.all("w:style") {
        let Some(id) = node.attr("w:styleId") else {
            continue;
        };
        let kind = node.attr("w:type").unwrap_or("paragraph");
        reading.budget.item(id.len())?;
        let default = matches!(node.attr("w:default"), Some("1" | "true" | "on"));
        let ppr = node.child("w:pPr");
        let (list, level) = numbering_of(ppr);
        let name = node.val("w:name").unwrap_or(id);
        let mut format = run_format(node.child("w:rPr"), &reading.theme);
        format.extend(paragraph_format(ppr, true));
        let mut parts = Vec::new();
        let mut bands = (None, None);
        if kind == "table" {
            format.retain(|key, _| !crate::looks::of_the_table(key) && key != "align");
            let own = node.child("w:tblPr");
            format.extend(table_format(own, true));
            let mut cell = cell_format(node.child("w:tcPr"));
            if let Some(color) = cell.remove("background") {
                put(&mut format, "background", color);
            }
            if !cell.is_empty() {
                parts.push(StylePart {
                    name: "wholeTable".into(),
                    cell,
                    ..StylePart::default()
                });
            }
            let band = |name: &str| own.and_then(|p| p.val(name)).and_then(|v| v.parse().ok());
            bands = (band("w:tblStyleRowBandSize"), band("w:tblStyleColBandSize"));
            for part in node.all("w:tblStylePr").take(32) {
                let mut cell = cell_format(part.child("w:tcPr"));
                let more = part.path(&["w:tblPr", "w:tblBorders"]);
                let mut under = Format::new();
                lines(more, &mut under);
                for (key, value) in under {
                    cell.entry(key).or_insert(value);
                }
                let mut paragraph = paragraph_format(part.child("w:pPr"), false);
                paragraph.retain(|key, _| !crate::looks::of_the_table(key) && key != "tabs");
                parts.push(StylePart {
                    name: part.attr("w:type").unwrap_or("").to_owned(),
                    cell,
                    paragraph,
                    run: run_format(part.child("w:rPr"), &reading.theme),
                });
            }
        }
        let role = role(name, kind, default);
        let outline = format
            .get("outline")
            .and_then(|l| l.parse().ok())
            .or_else(|| crate::text::heading_role(&role))
            .map(|l| l - 1);
        reading.styles.insert(
            id.to_owned(),
            ReadStyle {
                based_on: node.val("w:basedOn").unwrap_or("").to_owned(),
                outline,
                list,
                level,
                parts,
                bands,
            },
        );
        if default && kind == "paragraph" {
            id.clone_into(&mut reading.default_paragraph);
        }
        if id.starts_with(OWN) || kind == "numbering" {
            continue;
        }
        styles.push(Style {
            id: id.to_owned(),
            name: name.to_owned(),
            role,
            kind: match kind {
                "character" => "character",
                "table" => "table",
                _ => "paragraph",
            }
            .into(),
            based_on: node.val("w:basedOn").unwrap_or("").to_owned(),
            next: node
                .val("w:next")
                .filter(|n| *n != id)
                .unwrap_or("")
                .to_owned(),
            format,
        });
    }
    one_of_each(&mut styles);
    reading.code = styles
        .iter()
        .filter(|s| s.kind == "character" && s.role == "code")
        .map(|s| s.id.clone())
        .collect();
    reading.text.styles = styles;
    Ok(())
}

fn read_comments(
    reading: &mut Reading,
    name: &str,
    extended: Option<&String>,
) -> Result<(), Error> {
    let Some(data) = reading.budget.part(reading.parts, name)? else {
        return Ok(());
    };
    reading.rels = relationships(reading.parts, reading.budget, name)?;
    // The last paragraph of a comment stands for it: which comment it answers, and whether it
    // is done.
    let mut about: HashMap<String, (String, bool)> = HashMap::new();
    if let Some(extended) = extended {
        if let Some(data) = reading.budget.part(reading.parts, extended)? {
            parse(&data)?.root.walk(&mut |n| {
                if n.name.local == "commentEx" {
                    let value = |local: &str| {
                        n.attributes
                            .iter()
                            .find(|(name, _)| name.local == local)
                            .map_or(String::new(), |(_, v)| v.clone())
                    };
                    about.insert(
                        value("paraId"),
                        (value("paraIdParent"), value("done") == "1"),
                    );
                }
            });
        }
    }
    let tree = parse(&data)?;
    reading.scope = tree.scope;
    let mut paragraphs: HashMap<String, String> = HashMap::new();
    let mut parents = Vec::new();
    for node in tree.root.all("w:comment") {
        let id = node.attr("w:id").unwrap_or("").to_owned();
        let blocks = reading.story("", Some(node))?.unwrap_or_default();
        let last = node
            .all("w:p")
            .last()
            .and_then(|p| p.attr("w14:paraId"))
            .unwrap_or("")
            .to_owned();
        let (parent, resolved) = about.get(&last).cloned().unwrap_or_default();
        paragraphs.insert(last, id.clone());
        parents.push(parent);
        let (author, date) = Reading::who(node);
        reading.text.comments.push(Comment {
            id,
            author,
            date,
            parent: String::new(),
            resolved,
            blocks,
        });
    }
    for (comment, parent) in reading.text.comments.iter_mut().zip(parents) {
        if !parent.is_empty() {
            comment.parent = paragraphs.get(&parent).cloned().unwrap_or_default();
        }
    }
    Ok(())
}

fn read_properties(reading: &mut Reading) -> Result<(), Error> {
    let mut held = crate::Document::default();
    crate::docx::properties(reading.parts, reading.budget, &mut held)?;
    for (name, value) in held.properties {
        if !matches!(name.as_str(), "pages" | "words") {
            reading.text.properties.insert(name, value);
        }
    }
    Ok(())
}
