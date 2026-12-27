//! Writing `.docx` (ECMA-376 Transitional) from [`crate::text::OfficeText`]. The same document
//! gives the same bytes: nothing comes from the clock, the machine or the order of a hash table.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use guion_xml::{escape_attribute, escape_text};

use crate::docx_text::{highlight_name, BETWEEN};
use crate::looks::{tabs, word_tabs, Chains};
use crate::mathml;
use crate::raw;
use crate::text::{
    heading_role, number, unwritable, Block, Format, Level, OfficeText, Run, Section, Style,
    KEPT_LIST,
};
use crate::Error;

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\" standalone=\"yes\"?>\n";
const OFFICE: &str = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
const NAMES: &str = " xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\" xmlns:r=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships\" xmlns:m=\"http://schemas.openxmlformats.org/officeDocument/2006/math\" xmlns:wp=\"http://schemas.openxmlformats.org/drawingml/2006/wordprocessingDrawing\" xmlns:mc=\"http://schemas.openxmlformats.org/markup-compatibility/2006\" xmlns:w14=\"http://schemas.microsoft.com/office/word/2010/wordml\" mc:Ignorable=\"w14\"";
const WORD: &str = "application/vnd.openxmlformats-officedocument.wordprocessingml.";

#[derive(Default)]
struct Rels(Vec<(String, String, String, bool)>);

impl Rels {
    fn add(&mut self, kind: &str, target: &str, external: bool) -> String {
        let kind = if kind.contains(':') {
            kind.to_owned()
        } else {
            format!("{OFFICE}/{kind}")
        };
        let found = self
            .0
            .iter()
            .find(|(_, k, t, e)| *k == kind && t == target && *e == external);
        if let Some((id, ..)) = found {
            return id.clone();
        }
        let id = format!("rId{}", self.0.len() + 1);
        self.0.push((id.clone(), kind, target.to_owned(), external));
        id
    }

    fn xml(&self) -> String {
        let mut out = format!(
            "{HEAD}<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">"
        );
        for (id, kind, target, external) in &self.0 {
            let _ = write!(
                out,
                "<Relationship Id=\"{}\" Type=\"{}\" Target=\"{}\"{}/>",
                escape_attribute(id),
                escape_attribute(kind),
                escape_attribute(target),
                if *external {
                    " TargetMode=\"External\""
                } else {
                    ""
                }
            );
        }
        out.push_str("</Relationships>");
        out
    }
}

fn twips(value: f64) -> i64 {
    (value.clamp(-1600.0, 100_000.0) * 20.0).round() as i64
}

fn emu(value: f64) -> i64 {
    (value.clamp(0.0, 100_000.0) * 12_700.0).round() as i64
}

fn clean(text: &str) -> String {
    text.chars().filter(|c| !unwritable(*c)).collect()
}

fn attribute(text: &str) -> String {
    escape_attribute(&clean(text))
}

fn on(out: &mut String, name: &str, value: &str) {
    if value == "true" {
        let _ = write!(out, "<w:{name}/>");
    } else {
        let _ = write!(out, "<w:{name} w:val=\"0\"/>");
    }
}

/// The first and last run each range covers, by the order runs are written in.
#[derive(Default)]
pub(crate) struct Ranges {
    pub starts: HashMap<usize, Vec<String>>,
    pub ends: HashMap<usize, Vec<String>>,
}

impl Ranges {
    pub fn of(blocks: &[Block], names: fn(&Run) -> &Vec<String>) -> Ranges {
        fn walk(
            blocks: &[Block],
            names: fn(&Run) -> &Vec<String>,
            at: &mut usize,
            found: &mut BTreeMap<String, (usize, usize)>,
        ) {
            for block in blocks {
                for run in &block.runs {
                    for name in names(run) {
                        found.entry(name.clone()).or_insert((*at, *at)).1 = *at;
                    }
                    *at += 1;
                }
                for cell in block.rows.iter().flat_map(|r| &r.cells) {
                    walk(&cell.blocks, names, at, found);
                }
                walk(&block.blocks, names, at, found);
            }
        }
        let mut found = BTreeMap::new();
        walk(blocks, names, &mut 0, &mut found);
        let mut ranges = Ranges::default();
        for (name, (first, last)) in found {
            ranges.starts.entry(first).or_default().push(name.clone());
            ranges.ends.entry(last).or_default().push(name);
        }
        ranges
    }
}

/// A `w:num`: its id, its abstract list, and the level and number it begins again with.
type Num = (usize, usize, Option<(usize, i64)>);

struct Writing<'a> {
    text: &'a OfficeText,
    out: String,
    rels: Rels,
    bookmarks: Ranges,
    comments: Ranges,
    /// Of the runs in this part.
    at: usize,
    bookmark_ids: HashMap<String, usize>,
    /// The number each list is on now.
    numbers: HashMap<String, usize>,
    nums: Vec<Num>,
    changes: usize,
    pictures: usize,
    notes: HashMap<&'a str, usize>,
    /// What each style says with those it is based on.
    chains: Chains,
    /// The styles made up for this document.
    made: BTreeMap<String, String>,
    code: String,
}

/// The abstract list of a model list, and its ticked twin just after it.
fn abstract_of(list: usize, checked: bool) -> usize {
    list * 2 + usize::from(checked)
}

fn run_properties(format: &Format, code: &str) -> String {
    let mut out = String::new();
    let get = |key: &str| format.get(key).map(String::as_str);
    if get("code") == Some("true") {
        let _ = write!(out, "<w:rStyle w:val=\"{}\"/>", attribute(code));
    } else if let Some(style) = get("style") {
        let _ = write!(out, "<w:rStyle w:val=\"{}\"/>", attribute(style));
    }
    if let Some(font) = get("font") {
        let font = attribute(font);
        let _ = write!(
            out,
            "<w:rFonts w:ascii=\"{font}\" w:hAnsi=\"{font}\" w:eastAsia=\"{font}\" w:cs=\"{font}\"/>"
        );
    }
    for (key, names) in [("bold", ["b", "bCs"]), ("italic", ["i", "iCs"])] {
        if let Some(value) = get(key) {
            for name in names {
                on(&mut out, name, value);
            }
        }
    }
    for (key, name) in [
        ("all_caps", "caps"),
        ("small_caps", "smallCaps"),
        ("strike", "strike"),
        ("hidden", "vanish"),
    ] {
        if let Some(value) = get(key) {
            on(&mut out, name, value);
        }
    }
    let hex = |key: &str| {
        get(key)
            .and_then(|v| v.strip_prefix('#'))
            .filter(|v| v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            .map(str::to_ascii_uppercase)
    };
    if let Some(color) = hex("color") {
        let _ = write!(out, "<w:color w:val=\"{color}\"/>");
    }
    if let Some(value) = number(format, "letter_spacing") {
        let _ = write!(out, "<w:spacing w:val=\"{}\"/>", twips(value));
    }
    if let Some(size) = number(format, "size").filter(|s| *s > 0.0) {
        let half = (size * 2.0).round() as i64;
        let _ = write!(out, "<w:sz w:val=\"{half}\"/><w:szCs w:val=\"{half}\"/>");
    }
    let highlight = get("highlight");
    let named = highlight.and_then(|h| {
        if h == "none" {
            Some("none")
        } else {
            highlight_name(h)
        }
    });
    if let Some(name) = named {
        let _ = write!(out, "<w:highlight w:val=\"{name}\"/>");
    }
    if let Some(value) = get("underline") {
        out.push_str(if value == "true" {
            "<w:u w:val=\"single\"/>"
        } else {
            "<w:u w:val=\"none\"/>"
        });
    }
    if let (None, Some(color)) = (named, hex("highlight")) {
        let _ = write!(
            out,
            "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{color}\"/>"
        );
    }
    match get("position") {
        Some("super") => out.push_str("<w:vertAlign w:val=\"superscript\"/>"),
        Some("sub") => out.push_str("<w:vertAlign w:val=\"subscript\"/>"),
        Some(_) => out.push_str("<w:vertAlign w:val=\"baseline\"/>"),
        None => {}
    }
    if let Some(value) = get("rtl") {
        on(&mut out, "rtl", value);
    }
    if let Some(language) = get("language") {
        let _ = write!(out, "<w:lang w:val=\"{}\"/>", attribute(language));
    }
    out
}

/// A paragraph's own settings, in the order the schema gives them, with `numbering`, `outline`
/// and `mark` put where they belong.
fn paragraph_properties(
    format: &Format,
    style: &str,
    numbering: &str,
    outline: Option<usize>,
    mark: &str,
) -> String {
    let mut out = String::new();
    let get = |key: &str| format.get(key).map(String::as_str);
    if !style.is_empty() {
        let _ = write!(out, "<w:pStyle w:val=\"{}\"/>", attribute(style));
    }
    for (key, name) in [
        ("keep_next", "keepNext"),
        ("keep_together", "keepLines"),
        ("page_break_before", "pageBreakBefore"),
    ] {
        if let Some(value) = get(key) {
            on(&mut out, name, value);
        }
    }
    out.push_str(numbering);
    let mut edges = String::new();
    for (name, key) in [
        ("top", "border_top"),
        ("left", "border_left"),
        ("bottom", "border_bottom"),
        ("right", "border_right"),
        ("between", "border_between"),
    ] {
        if let Some(value) = get(key) {
            side(&mut edges, name, value, true);
        }
    }
    if !edges.is_empty() {
        let _ = write!(out, "<w:pBdr>{edges}</w:pBdr>");
    }
    out.push_str(&shade(format));
    let stops = get("tabs").and_then(tabs).unwrap_or_default();
    if !stops.is_empty() {
        out.push_str("<w:tabs>");
        for stop in &stops {
            let leader = match stop.fill.as_str() {
                "dots" => " w:leader=\"dot\"",
                "dashes" => " w:leader=\"hyphen\"",
                "line" => " w:leader=\"underscore\"",
                _ => "",
            };
            let _ = write!(
                out,
                "<w:tab w:val=\"{}\"{leader} w:pos=\"{}\"/>",
                stop.kind,
                twips(stop.at)
            );
        }
        out.push_str("</w:tabs>");
    }
    if let Some(direction) = get("direction") {
        on(
            &mut out,
            "bidi",
            if direction == "rtl" { "true" } else { "false" },
        );
    }
    let mut spacing = String::new();
    for (key, name) in [("space_before", "before"), ("space_after", "after")] {
        if let Some(value) = number(format, key) {
            let _ = write!(spacing, " w:{name}=\"{}\"", twips(value.max(0.0)));
        }
    }
    if let Some(line) = get("line_height") {
        let points = |v: &str| v.parse::<f64>().ok().map(twips);
        if let Some(value) = line.strip_prefix(">=").and_then(points) {
            let _ = write!(spacing, " w:line=\"{value}\" w:lineRule=\"atLeast\"");
        } else if let Some(value) = line.strip_prefix('=').and_then(points) {
            let _ = write!(spacing, " w:line=\"{value}\" w:lineRule=\"exact\"");
        } else if let Ok(times) = line.parse::<f64>() {
            let value = (times.clamp(0.01, 100.0) * 240.0).round() as i64;
            let _ = write!(spacing, " w:line=\"{value}\" w:lineRule=\"auto\"");
        }
    }
    if !spacing.is_empty() {
        let _ = write!(out, "<w:spacing{spacing}/>");
    }
    let mut indent = String::new();
    for (key, name) in [("indent_left", "left"), ("indent_right", "right")] {
        if let Some(value) = number(format, key) {
            let _ = write!(indent, " w:{name}=\"{}\"", twips(value));
        }
    }
    if let Some(first) = number(format, "indent_first") {
        let name = if first < 0.0 { "hanging" } else { "firstLine" };
        let _ = write!(indent, " w:{name}=\"{}\"", twips(first).abs());
    }
    if !indent.is_empty() {
        let _ = write!(out, "<w:ind{indent}/>");
    }
    if let Some(value) = get("contextual_spacing") {
        on(&mut out, "contextualSpacing", value);
    }
    if let Some(align) = get("align") {
        let align = match align {
            "center" => "center",
            "end" => "right",
            "justify" => "both",
            _ => "left",
        };
        let _ = write!(out, "<w:jc w:val=\"{align}\"/>");
    }
    if let Some(level) = outline {
        let _ = write!(out, "<w:outlineLvl w:val=\"{level}\"/>");
    }
    out.push_str(mark);
    out
}

/// One side of a paragraph, a table or a cell.
fn side(out: &mut String, name: &str, value: &str, paragraph: bool) {
    let Ok(line) = crate::looks::line(value) else {
        return;
    };
    let Some(line) = line else {
        let _ = write!(out, "<w:{name} w:val=\"nil\"/>");
        return;
    };
    let space = if paragraph { line.space.round() } else { 0.0 };
    let color = if line.color == "#000000" {
        "auto".to_owned()
    } else {
        line.color[1..].to_ascii_uppercase()
    };
    let _ = write!(
        out,
        "<w:{name} w:val=\"{}\" w:sz=\"{}\" w:space=\"{space}\" w:color=\"{color}\"/>",
        line.style,
        line.eighths()
    );
}

/// The lines of a table, a table style or a cell, in an element of the name given.
fn borders(format: &Format, table: bool, name: &str) -> String {
    let word = format.get("borders").map(|b| match b.as_str() {
        "none" => "none",
        _ => crate::looks::PLAIN,
    });
    let mut out = String::new();
    for (edge, key) in [
        ("top", "border_top"),
        ("left", "border_left"),
        ("bottom", "border_bottom"),
        ("right", "border_right"),
        ("insideH", "border_inside_h"),
        ("insideV", "border_inside_v"),
    ] {
        if edge.starts_with("inside") && !table {
            continue;
        }
        if let Some(value) = format.get(key).map(String::as_str).or(word) {
            side(&mut out, edge, value, false);
        }
    }
    if out.is_empty() {
        return out;
    }
    format!("<w:{name}>{out}</w:{name}>")
}

/// How far the words of a cell stand from its sides.
fn paddings(format: &Format, name: &str) -> String {
    let mut out = String::new();
    for (edge, key) in [
        ("top", "padding_top"),
        ("left", "padding_left"),
        ("bottom", "padding_bottom"),
        ("right", "padding_right"),
    ] {
        if let Some(value) = number(format, key) {
            let _ = write!(
                out,
                "<w:{edge} w:w=\"{}\" w:type=\"dxa\"/>",
                twips(value.max(0.0))
            );
        }
    }
    if out.is_empty() {
        return out;
    }
    format!("<w:{name}>{out}</w:{name}>")
}

fn shade(format: &Format) -> String {
    format
        .get("background")
        .and_then(|c| c.strip_prefix('#'))
        .map_or(String::new(), |color| {
            format!(
                "<w:shd w:val=\"clear\" w:color=\"auto\" w:fill=\"{}\"/>",
                attribute(&color.to_ascii_uppercase())
            )
        })
}

impl<'a> Writing<'a> {
    fn name(&mut self, role: &str) -> String {
        let id = format!("{}{role}", crate::docx_text::OWN);
        if !self.made.contains_key(&id) {
            let base = self
                .text
                .styles
                .iter()
                .find(|s| s.kind == "paragraph" && s.role == "body")
                .map_or(String::new(), |s| {
                    format!("<w:basedOn w:val=\"{}\"/>", attribute(&s.id))
                });
            let (kind, inner) = match role {
                "code" => (
                    "character",
                    "<w:rPr><w:rFonts w:ascii=\"Courier New\" w:hAnsi=\"Courier New\" w:cs=\"Courier New\"/></w:rPr>".to_owned(),
                ),
                "link" => (
                    "character",
                    "<w:rPr><w:color w:val=\"0563C1\"/><w:u w:val=\"single\"/></w:rPr>".to_owned(),
                ),
                "between" => (
                    "paragraph",
                    "<w:pPr><w:spacing w:before=\"0\" w:after=\"0\" w:line=\"20\" w:lineRule=\"exact\"/></w:pPr><w:rPr><w:sz w:val=\"2\"/></w:rPr>".to_owned(),
                ),
                _ => {
                    let level = heading_role(role);
                    let outline = level.map_or(String::new(), |l| {
                        format!("<w:outlineLvl w:val=\"{}\"/>", l - 1)
                    });
                    let indent = role
                        .strip_prefix("contents-")
                        .and_then(|l| l.parse::<usize>().ok())
                        .map_or(String::new(), |l| {
                            format!("<w:ind w:left=\"{}\"/>", (l - 1) * 220)
                        });
                    let bold = if level.is_some() || role == "contents-title" {
                        "<w:rPr><w:b/></w:rPr>"
                    } else {
                        ""
                    };
                    let next = if level.is_some() { "<w:keepNext/>" } else { "" };
                    ("paragraph", format!("<w:pPr>{next}{indent}{outline}</w:pPr>{bold}"))
                }
            };
            let taken = self.text.styles.iter().any(|s| s.role == role);
            let shown = if taken || role == "between" {
                format!("Office {role}")
            } else {
                word_name(role).unwrap_or_else(|| format!("Office {role}"))
            };
            let base = if kind == "paragraph" {
                base
            } else {
                String::new()
            };
            self.made.insert(
                id.clone(),
                format!(
                    "<w:style w:type=\"{kind}\" w:customStyle=\"1\" w:styleId=\"{id}\"><w:name w:val=\"{shown}\"/>{base}{inner}</w:style>"
                ),
            );
        }
        id
    }

    fn change(&mut self, name: &str, id: &str) -> String {
        let found = self.text.changes.iter().find(|c| c.id == id);
        self.changes += 1;
        let (author, date) = found.map_or(("", ""), |c| (c.author.as_str(), c.date.as_str()));
        let date = if date.is_empty() {
            String::new()
        } else {
            format!(" w:date=\"{}\"", attribute(date))
        };
        format!(
            "<w:{name} w:id=\"{}\" w:author=\"{}\"{date}",
            self.changes + 100_000,
            attribute(author)
        )
    }

    fn piece(&mut self, properties: &str, text: &str, deleted: bool) {
        self.out.push_str("<w:r>");
        self.out.push_str(properties);
        let name = if deleted { "delText" } else { "t" };
        let mut held = String::new();
        let flush = |held: &mut String, out: &mut String| {
            if !held.is_empty() {
                let _ = write!(
                    out,
                    "<w:{name} xml:space=\"preserve\">{}</w:{name}>",
                    escape_text(held)
                );
                held.clear();
            }
        };
        for c in text.chars() {
            match c {
                '\t' => {
                    flush(&mut held, &mut self.out);
                    self.out.push_str("<w:tab/>");
                }
                '\n' => {
                    flush(&mut held, &mut self.out);
                    self.out.push_str("<w:br/>");
                }
                c if unwritable(c) => {}
                c => held.push(c),
            }
        }
        flush(&mut held, &mut self.out);
        self.out.push_str("</w:r>");
    }

    fn field(&mut self, run: &Run, properties: &str, deleted: bool) {
        let mut lock = "";
        let instruction = if run.kind == "reference" {
            match run.target.strip_prefix("page:") {
                Some(bookmark) => format!(" PAGEREF {bookmark} \\h "),
                None => format!(" REF {} \\h ", run.target),
            }
        } else {
            let pattern = run.format.get("pattern").map_or(String::new(), |p| {
                format!("\\@ \"{}\" ", p.replace('"', "'"))
            });
            match run.target.as_str() {
                "page" => " PAGE ".into(),
                "pages" => " NUMPAGES ".into(),
                "title" => " TITLE ".into(),
                "author" => " AUTHOR ".into(),
                "date" => format!(" DATE {pattern}"),
                "date-fixed" => {
                    lock = " w:fldLock=\"1\"";
                    format!(" DATE {pattern}")
                }
                other => format!(" {} ", other.trim_start_matches('=')),
            }
        };
        let name = if deleted { "delInstrText" } else { "instrText" };
        let _ = write!(
            self.out,
            "<w:r>{properties}<w:fldChar w:fldCharType=\"begin\"{lock}/></w:r><w:r>{properties}<w:{name} xml:space=\"preserve\">{}</w:{name}></w:r><w:r>{properties}<w:fldChar w:fldCharType=\"separate\"/></w:r>",
            escape_text(&clean(&instruction))
        );
        if run.text.is_empty() {
            let _ = write!(self.out, "<w:r>{properties}<w:t/></w:r>");
        } else {
            self.piece(properties, &run.text, deleted);
        }
        let _ = write!(
            self.out,
            "<w:r>{properties}<w:fldChar w:fldCharType=\"end\"/></w:r>"
        );
    }

    fn image(&mut self, run: &Run) {
        let Some(image) = usize::try_from(run.item)
            .ok()
            .and_then(|at| self.text.images.get(at))
        else {
            return;
        };
        let target = format!(
            "media/image{}.{}",
            run.item + 1,
            extension(&image.content_type)
        );
        let id = self.rels.add("image", &target, false);
        self.pictures += 1;
        let number = self.pictures + 200_000;
        let shown = |v: f64| if v > 0.0 { emu(v) } else { emu(72.0) };
        let (cx, cy) = (shown(run.width), shown(run.height));
        let alt = if run.alt.is_empty() {
            String::new()
        } else {
            format!(" descr=\"{}\"", attribute(&run.alt))
        };
        let size = format!("<wp:extent cx=\"{cx}\" cy=\"{cy}\"/>");
        let about = format!(
            "<wp:docPr id=\"{number}\" name=\"Picture {}\"{alt}/><wp:cNvGraphicFramePr/>",
            self.pictures
        );
        let (open, close) = match run.format.get("wrap").map(String::as_str) {
            Some(side @ ("left" | "right")) => (
                format!("<wp:anchor distT=\"0\" distB=\"0\" distL=\"114300\" distR=\"114300\" simplePos=\"0\" relativeHeight=\"{number}\" behindDoc=\"0\" locked=\"0\" layoutInCell=\"1\" allowOverlap=\"1\"><wp:simplePos x=\"0\" y=\"0\"/><wp:positionH relativeFrom=\"column\"><wp:align>{side}</wp:align></wp:positionH><wp:positionV relativeFrom=\"paragraph\"><wp:posOffset>0</wp:posOffset></wp:positionV>{size}<wp:wrapSquare wrapText=\"bothSides\"/>{about}"),
                "</wp:anchor>",
            ),
            _ => (
                format!("<wp:inline distT=\"0\" distB=\"0\" distL=\"0\" distR=\"0\">{size}{about}"),
                "</wp:inline>",
            ),
        };
        let _ = write!(
            self.out,
            "<w:r><w:drawing>{open}<a:graphic xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:graphicData uri=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:pic xmlns:pic=\"http://schemas.openxmlformats.org/drawingml/2006/picture\"><pic:nvPicPr><pic:cNvPr id=\"{number}\" name=\"Picture {}\"/><pic:cNvPicPr/></pic:nvPicPr><pic:blipFill><a:blip r:embed=\"{id}\"/><a:stretch><a:fillRect/></a:stretch></pic:blipFill><pic:spPr><a:xfrm><a:off x=\"0\" y=\"0\"/><a:ext cx=\"{cx}\" cy=\"{cy}\"/></a:xfrm><a:prstGeom prst=\"rect\"><a:avLst/></a:prstGeom></pic:spPr></pic:pic></a:graphicData></a:graphic>{close}</w:drawing></w:r>",
            self.pictures
        );
    }

    /// A kept piece's XML with its numbers changed to this file's, or `None` when it is not one
    /// this format can hold.
    fn kept(&mut self, item: i64) -> Option<(String, String)> {
        let at = usize::try_from(item).ok()?;
        let kept = self.text.kept.get(at).filter(|k| k.format == "docx")?;
        let mut tree = raw::parse(kept.xml.as_bytes()).ok()?;
        let mut ids: HashMap<String, String> = HashMap::new();
        for link in kept.links.iter().filter(|l| l.from.is_empty()) {
            let target = if link.external {
                link.target.clone()
            } else {
                format!("kept{}/{}", at + 1, link.target)
            };
            let id = self.rels.add(&link.kind, &target, link.external);
            ids.insert(link.id.clone(), id);
        }
        let numbers = &self.numbers;
        tree.root.rewrite(&mut |element, name, value| {
            if name.short.starts_with("r:") {
                return ids.get(value).cloned();
            }
            if element.short == "w:numId" && name.short == "w:val" {
                let list = value.strip_prefix(KEPT_LIST)?;
                return Some(numbers.get(list).map_or("0".to_owned(), usize::to_string));
            }
            None
        });
        Some((tree.root.name.short.clone(), tree.root.render(&tree.scope)))
    }

    fn runs(&mut self, runs: &[Run]) {
        let mut link: Option<&str> = None;
        for run in runs {
            let at = self.at;
            self.at += 1;
            let wanted = Some(run.link.as_str()).filter(|l| !l.is_empty());
            if wanted != link {
                if link.is_some() {
                    self.out.push_str("</w:hyperlink>");
                }
                if let Some(target) = wanted {
                    match target.strip_prefix('#') {
                        Some(anchor) => {
                            let _ = write!(
                                self.out,
                                "<w:hyperlink w:anchor=\"{}\">",
                                attribute(anchor)
                            );
                        }
                        None => {
                            let id = self.rels.add("hyperlink", &clean(target), true);
                            let _ = write!(self.out, "<w:hyperlink r:id=\"{id}\">");
                        }
                    }
                }
                link = wanted;
            }
            for name in self.bookmarks.starts.get(&at).cloned().unwrap_or_default() {
                let id = self.bookmark_ids.len() + 1;
                let _ = write!(
                    self.out,
                    "<w:bookmarkStart w:id=\"{id}\" w:name=\"{}\"/>",
                    attribute(&name)
                );
                self.bookmark_ids.insert(name, id);
            }
            for id in self.comments.starts.get(&at).cloned().unwrap_or_default() {
                for id in self.with_answers(&id) {
                    let _ = write!(self.out, "<w:commentRangeStart w:id=\"{id}\"/>");
                }
            }
            self.run(run);
            for id in self.comments.ends.get(&at).cloned().unwrap_or_default() {
                for id in self.with_answers(&id) {
                    let _ = write!(
                        self.out,
                        "<w:commentRangeEnd w:id=\"{id}\"/><w:r><w:commentReference w:id=\"{id}\"/></w:r>"
                    );
                }
            }
            for name in self.bookmarks.ends.get(&at).cloned().unwrap_or_default() {
                let id = self.bookmark_ids.get(&name).copied().unwrap_or(0);
                let _ = write!(self.out, "<w:bookmarkEnd w:id=\"{id}\"/>");
            }
        }
        if link.is_some() {
            self.out.push_str("</w:hyperlink>");
        }
    }

    fn with_answers(&self, id: &str) -> Vec<String> {
        let mut out = vec![id.to_owned()];
        let mut at = 0;
        while at < out.len() {
            let parent = out[at].clone();
            for comment in self.text.comments.iter().filter(|c| c.parent == parent) {
                if !out.contains(&comment.id) {
                    out.push(comment.id.clone());
                }
            }
            at += 1;
        }
        out
    }

    fn run(&mut self, run: &Run) {
        if run.kind == "text" && run.text.is_empty() {
            return;
        }
        let deleted = !run.deleted.is_empty();
        if !run.inserted.is_empty() {
            let open = self.change("ins", &run.inserted);
            let _ = write!(self.out, "{open}>");
        }
        if deleted {
            let open = self.change("del", &run.deleted);
            let _ = write!(self.out, "{open}>");
        }
        if run.format.get("code").is_some_and(|c| c == "true") && self.code.is_empty() {
            self.code = self.name("code");
        }
        let mut inner = run_properties(&run.format, &self.code);
        // A link looks like one, unless it says how it looks.
        let looks = ["style", "code", "color", "underline"];
        if !run.link.is_empty()
            && !run.link.starts_with('#')
            && !looks.iter().any(|key| run.format.contains_key(*key))
        {
            let name = self.name("link");
            inner.insert_str(0, &format!("<w:rStyle w:val=\"{name}\"/>"));
        }
        let properties = if inner.is_empty() {
            inner
        } else {
            format!("<w:rPr>{inner}</w:rPr>")
        };
        match run.kind.as_str() {
            "field" | "reference" => self.field(run, &properties, deleted),
            "page-break" => self.out.push_str("<w:r><w:br w:type=\"page\"/></w:r>"),
            "column-break" => self.out.push_str("<w:r><w:br w:type=\"column\"/></w:r>"),
            "footnote" | "endnote" => {
                let id = self.notes.get(run.target.as_str()).copied().unwrap_or(1);
                let _ = write!(
                    self.out,
                    "<w:r><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr><w:{}Reference w:id=\"{id}\"/></w:r>",
                    run.kind
                );
            }
            "image" => self.image(run),
            "equation" => match mathml::from_text(&run.target) {
                Some(math) => {
                    let mut inner = String::from("<m:oMath>");
                    mathml::write_office(&math, &mut inner);
                    inner.push_str("</m:oMath>");
                    if run.target.contains("display=\"block\"") {
                        inner = format!("<m:oMathPara>{inner}</m:oMathPara>");
                    }
                    self.out.push_str(&inner);
                }
                None => self.piece(&properties, &run.text, deleted),
            },
            "kept" => match self.kept(run.item) {
                Some((name, xml))
                    if matches!(name.as_str(), "w:sdt" | "m:oMath" | "m:oMathPara") =>
                {
                    self.out.push_str(&xml);
                }
                Some((_, xml)) => {
                    let _ = write!(self.out, "<w:r>{xml}</w:r>");
                }
                None => self.piece("", &run.text, deleted),
            },
            _ => self.piece(&properties, &run.text, deleted),
        }
        if deleted {
            self.out.push_str("</w:del>");
        }
        if !run.inserted.is_empty() {
            self.out.push_str("</w:ins>");
        }
    }

    /// The heading level a style gives by itself.
    fn implied(&self, id: &str) -> Option<usize> {
        let mut next = id;
        for _ in 0..32 {
            let style = self.text.style(next)?;
            if let Some(level) = crate::text::outline(style) {
                return Some(level);
            }
            next = &style.based_on;
        }
        None
    }

    fn numbering(&mut self, block: &Block) -> String {
        let Some(at) = self.text.lists.iter().position(|l| l.id == block.list) else {
            return String::new();
        };
        let level = block.list_level.saturating_sub(1).min(8);
        let id = if block.checked {
            let twin = abstract_of(at, true);
            match self.nums.iter().find(|(_, list, _)| *list == twin) {
                Some((id, ..)) => *id,
                None => {
                    let id = self.nums.len() + 1;
                    self.nums.push((id, twin, None));
                    id
                }
            }
        } else if block.restart >= 0 {
            let id = self.nums.len() + 1;
            self.nums
                .push((id, abstract_of(at, false), Some((level, block.restart))));
            self.numbers.insert(block.list.clone(), id);
            id
        } else {
            self.numbers.get(&block.list).copied().unwrap_or(1)
        };
        format!("<w:numPr><w:ilvl w:val=\"{level}\"/><w:numId w:val=\"{id}\"/></w:numPr>")
    }

    fn open(&mut self, block: &Block, section: &str) {
        let mut style = block.style.clone();
        let outline = if block.kind == "heading" {
            if style.is_empty() {
                style = self.name(&format!("heading-{}", block.level.clamp(1, 9)));
                None
            } else {
                (self.implied(&style) != Some(block.level)).then(|| block.level.clamp(1, 9) - 1)
            }
        } else {
            self.implied(&style).map(|_| 9)
        };
        let numbering = if block.list.is_empty() || block.kind == "paragraph" {
            String::new()
        } else {
            self.numbering(block)
        };
        let mut mark = String::new();
        if !block.inserted.is_empty() || !block.deleted.is_empty() {
            mark.push_str("<w:rPr>");
            for (name, id) in [("ins", &block.inserted), ("del", &block.deleted)] {
                if !id.is_empty() {
                    mark.push_str(&self.change(name, id));
                    mark.push_str("/>");
                }
            }
            mark.push_str("</w:rPr>");
        }
        mark.push_str(section);
        let mut format = std::borrow::Cow::Borrowed(&block.format);
        if block.kind == "paragraph" && !block.list.is_empty() {
            // Inside an item: as far in as its text.
            let indent = self
                .text
                .list(&block.list)
                .and_then(|l| l.levels.get(block.list_level.saturating_sub(1)))
                .map_or(0.0, |l| l.indent);
            format
                .to_mut()
                .entry("indent_left".into())
                .or_insert(indent.to_string());
        }
        if let Some(own) = block.format.get("tabs") {
            let below = self
                .chains
                .get("paragraph", &block.style)
                .and_then(|f| f.get("tabs"))
                .or(self.text.defaults.get("tabs"));
            let stops = word_tabs(own, below);
            format.to_mut().insert("tabs".into(), stops);
        }
        let properties = paragraph_properties(&format, &style, &numbering, outline, &mark);
        self.out.push_str("<w:p>");
        if !properties.is_empty() {
            let _ = write!(self.out, "<w:pPr>{properties}</w:pPr>");
        }
    }

    fn block(&mut self, block: &Block, section: &str) -> Result<(), Error> {
        match block.kind.as_str() {
            "table" => self.table(block)?,
            "page-break" => self
                .out
                .push_str("<w:p><w:r><w:br w:type=\"page\"/></w:r></w:p>"),
            "contents" => self.contents(block),
            "kept" => {
                let item = block.runs.first().map_or(-1, |r| r.item);
                let whole = usize::try_from(item)
                    .ok()
                    .and_then(|at| self.text.kept.get(at))
                    .is_some_and(|k| {
                        k.xml.starts_with("<w:sdt") || k.xml.starts_with("<w:altChunk")
                    });
                if let (true, Some((_, xml))) = (whole, self.kept(item)) {
                    self.at += block.runs.len();
                    self.out.push_str(&xml);
                } else {
                    self.open(block, "");
                    self.runs(&block.runs);
                    self.out.push_str("</w:p>");
                }
            }
            _ => {
                self.open(block, section);
                let from = self.out.len();
                self.runs(&block.runs);
                let side = match block.format.get("align").map(String::as_str) {
                    Some("start") => "left",
                    Some("end") => "right",
                    _ => "",
                };
                if block.kind == "equation" && !side.is_empty() {
                    let math = self.out.split_off(from);
                    let said = format!(
                        "<m:oMathPara><m:oMathParaPr><m:jc m:val=\"{side}\"/></m:oMathParaPr>"
                    );
                    self.out.push_str(&math.replacen("<m:oMathPara>", &said, 1));
                }
                self.out.push_str("</w:p>");
                for caption in &block.blocks {
                    let mut caption = caption.clone();
                    if caption.style.is_empty() {
                        caption.style = self.name("caption");
                    }
                    self.block(&caption, "")?;
                }
            }
        }
        Ok(())
    }

    fn contents(&mut self, block: &Block) {
        self.out.push_str("<w:sdt><w:sdtPr><w:docPartObj><w:docPartGallery w:val=\"Table of Contents\"/><w:docPartUnique/></w:docPartObj></w:sdtPr><w:sdtContent>");
        if !block.runs.is_empty() {
            let mut title = Block::paragraph(Vec::new());
            title.style = if block.style.is_empty() {
                self.name("contents-title")
            } else {
                block.style.clone()
            };
            self.open(&title, "");
            self.runs(&block.runs);
            self.out.push_str("</w:p>");
        }
        let levels = block
            .format
            .get("levels")
            .map_or("1-3", String::as_str)
            .replace('"', "");
        let begin = format!(
            "<w:r><w:fldChar w:fldCharType=\"begin\"/></w:r><w:r><w:instrText xml:space=\"preserve\"> TOC \\o \"{}\" \\h \\z \\u </w:instrText></w:r><w:r><w:fldChar w:fldCharType=\"separate\"/></w:r>",
            escape_text(&levels)
        );
        let end = "<w:r><w:fldChar w:fldCharType=\"end\"/></w:r>";
        if block.blocks.is_empty() {
            let _ = write!(self.out, "<w:p>{begin}{end}</w:p>");
        }
        for (at, entry) in block.blocks.iter().enumerate() {
            let mut entry = entry.clone();
            if entry.style.is_empty() {
                entry.style = self.name(&format!("contents-{}", entry.level.clamp(1, 9)));
            }
            self.open(&entry, "");
            if at == 0 {
                self.out.push_str(&begin);
            }
            self.runs(&entry.runs);
            if at + 1 == block.blocks.len() {
                self.out.push_str(end);
            }
            self.out.push_str("</w:p>");
        }
        self.out.push_str("</w:sdtContent></w:sdt>");
    }

    fn table(&mut self, block: &Block) -> Result<(), Error> {
        self.out.push_str("<w:tbl><w:tblPr>");
        if !block.style.is_empty() {
            let _ = write!(
                self.out,
                "<w:tblStyle w:val=\"{}\"/>",
                attribute(&block.style)
            );
        }
        match block
            .format
            .get("width")
            .and_then(|w| crate::looks::share(w))
        {
            Some(share) => {
                let _ = write!(
                    self.out,
                    "<w:tblW w:w=\"{}\" w:type=\"pct\"/>",
                    (share * 50.0).round() as i64
                );
            }
            None => self.out.push_str("<w:tblW w:w=\"0\" w:type=\"auto\"/>"),
        }
        match block.format.get("align").map(String::as_str) {
            Some("center") => self.out.push_str("<w:jc w:val=\"center\"/>"),
            Some("end") => self.out.push_str("<w:jc w:val=\"right\"/>"),
            _ => {}
        }
        if let Some(indent) = number(&block.format, "indent_left") {
            let _ = write!(
                self.out,
                "<w:tblInd w:w=\"{}\" w:type=\"dxa\"/>",
                twips(indent)
            );
        }
        self.out
            .push_str(&borders(&block.format, true, "tblBorders"));
        self.out.push_str(&paddings(&block.format, "tblCellMar"));
        self.out.push_str("</w:tblPr><w:tblGrid>");
        let count = columns(block).max(block.columns.len());
        if count > 1000 {
            return Err(Error::limit("table columns"));
        }
        for at in 0..count {
            match block.columns.get(at).filter(|w| **w > 0.0) {
                Some(width) => {
                    let _ = write!(self.out, "<w:gridCol w:w=\"{}\"/>", twips(*width));
                }
                None => self.out.push_str("<w:gridCol/>"),
            }
        }
        self.out.push_str("</w:tblGrid>");
        // For each column, the rows a cell from above still covers, and how wide that cell is
        // where it begins.
        let mut above: Vec<(usize, usize, String)> = vec![(0, 0, String::new()); count + 1];
        for row in &block.rows {
            self.out.push_str("<w:tr>");
            let mut properties = String::new();
            if row.format.get("header").is_some_and(|h| h == "true") {
                properties.push_str("<w:tblHeader/>");
            }
            if row.format.get("keep_together").is_some_and(|k| k == "true") {
                properties.insert_str(0, "<w:cantSplit/>");
            }
            if let Some(height) = row.format.get("height") {
                let rule = if height.starts_with('>') {
                    "atLeast"
                } else {
                    "exact"
                };
                if let Ok(points) = height.trim_start_matches(['>', '=']).parse::<f64>() {
                    let _ = write!(
                        properties,
                        "<w:trHeight w:val=\"{}\" w:hRule=\"{rule}\"/>",
                        twips(points)
                    );
                }
            }
            for (key, name) in [("inserted", "ins"), ("deleted", "del")] {
                if let Some(id) = row.format.get(key) {
                    properties.push_str(&self.change(name, id));
                    properties.push_str("/>");
                }
            }
            if !properties.is_empty() {
                let _ = write!(self.out, "<w:trPr>{properties}</w:trPr>");
            }
            let mut column = 0;
            let mut cells = row.cells.iter();
            loop {
                while column < count && above[column].0 > 0 {
                    let (left, wide, look) = above[column].clone();
                    let wide = wide.max(1);
                    let _ = write!(
                        self.out,
                        "<w:tc><w:tcPr>{}{}<w:vMerge/>{look}</w:tcPr><w:p/></w:tc>",
                        self.width(block, column, wide),
                        span(wide)
                    );
                    for under in above[..count].iter_mut().skip(column).take(wide) {
                        under.0 = left - 1;
                    }
                    column += wide;
                }
                let Some(cell) = cells.next() else {
                    // What is left of the row may be covered further on.
                    match (column..count).find(|at| above[*at].0 > 0) {
                        Some(at) => {
                            column = at;
                            continue;
                        }
                        None => break,
                    }
                };
                let wide = cell.column_span.max(1);
                let mut inner = self.width(block, column, wide);
                inner.push_str(&span(wide));
                if cell.row_span > 1 {
                    inner.push_str("<w:vMerge w:val=\"restart\"/>");
                }
                let mut look = borders(&cell.format, false, "tcBorders");
                look.push_str(&shade(&cell.format));
                inner.push_str(&look);
                inner.push_str(&paddings(&cell.format, "tcMar"));
                match cell.format.get("align").map(String::as_str) {
                    Some("middle") => inner.push_str("<w:vAlign w:val=\"center\"/>"),
                    Some("bottom") => inner.push_str("<w:vAlign w:val=\"bottom\"/>"),
                    _ => {}
                }
                let _ = write!(self.out, "<w:tc><w:tcPr>{inner}</w:tcPr>");
                self.story(&cell.blocks)?;
                self.out.push_str("</w:tc>");
                if cell.row_span > 1 {
                    for under in above[..count].iter_mut().skip(column).take(wide) {
                        *under = (cell.row_span - 1, wide, look.clone());
                    }
                }
                column += wide;
            }
            self.out.push_str("</w:tr>");
        }
        self.out.push_str("</w:tbl>");
        Ok(())
    }

    fn width(&self, block: &Block, column: usize, wide: usize) -> String {
        let total: f64 = block.columns.iter().skip(column).take(wide).sum();
        if total > 0.0 {
            format!("<w:tcW w:w=\"{}\" w:type=\"dxa\"/>", twips(total))
        } else {
            "<w:tcW w:w=\"0\" w:type=\"auto\"/>".to_owned()
        }
    }

    /// Blocks where a paragraph has to come last: a cell, a note, a header.
    fn story(&mut self, blocks: &[Block]) -> Result<(), Error> {
        self.blocks(blocks, &[])?;
        if blocks.last().is_none_or(|b| b.kind == "table") {
            self.out.push_str("<w:p/>");
        }
        Ok(())
    }

    fn blocks(&mut self, blocks: &[Block], sections: &[String]) -> Result<(), Error> {
        let mut breaks = sections.iter();
        let mut at = 0;
        while at < blocks.len() {
            let block = &blocks[at];
            at += 1;
            if block.kind == "section-break" {
                if let Some(section) = breaks.next() {
                    let _ = write!(self.out, "<w:p><w:pPr>{section}</w:pPr></w:p>");
                }
                continue;
            }
            let ends = blocks.get(at).is_some_and(|b| b.kind == "section-break")
                && !block.runs.is_empty()
                && !block.runs.iter().all(|r| r.kind == "page-break")
                && matches!(block.kind.as_str(), "paragraph" | "heading" | "list-item");
            if let (true, Some(section)) = (ends, breaks.as_slice().first().cloned()) {
                breaks.next();
                at += 1;
                self.block(block, &section)?;
            } else {
                self.block(block, "")?;
            }
            if block.kind == "table" && blocks.get(at).is_some_and(|b| b.kind == "table") {
                self.name("between");
                let _ = write!(
                    self.out,
                    "<w:p><w:pPr><w:pStyle w:val=\"{BETWEEN}\"/></w:pPr></w:p>"
                );
            }
        }
        Ok(())
    }

    /// Another part: its blocks between `open` and `close`, with its own relationships.
    fn begin(&mut self, blocks: &[Block]) {
        self.bookmarks = Ranges::of(blocks, |r| &r.bookmarks);
        self.comments = Ranges::of(blocks, |r| &r.comments);
        self.at = 0;
    }
}

fn span(wide: usize) -> String {
    if wide > 1 {
        format!("<w:gridSpan w:val=\"{wide}\"/>")
    } else {
        String::new()
    }
}

/// How many columns a table's rows need.
pub(crate) fn columns(block: &Block) -> usize {
    let mut above: Vec<usize> = Vec::new();
    let mut most = 0;
    for row in &block.rows {
        let mut column = 0;
        for left in &mut above {
            *left = left.saturating_sub(1);
        }
        for cell in &row.cells {
            while above.get(column).is_some_and(|left| *left > 0) {
                column += 1;
            }
            let wide = cell.column_span.clamp(1, 1001);
            if above.len() < column + wide {
                above.resize(column + wide, 0);
            }
            for left in &mut above[column..column + wide] {
                *left = cell.row_span.max(1);
            }
            column += wide;
        }
        most = most.max(column);
        if most > 1000 {
            break;
        }
    }
    most
}

pub(crate) fn extension(content_type: &str) -> &'static str {
    match content_type {
        "image/png" => "png",
        "image/jpeg" => "jpeg",
        "image/gif" => "gif",
        "image/bmp" => "bmp",
        "image/tiff" => "tiff",
        "image/svg+xml" => "svg",
        "image/emf" | "image/x-emf" => "emf",
        "image/wmf" | "image/x-wmf" => "wmf",
        "image/webp" => "webp",
        _ => "bin",
    }
}

fn word_name(role: &str) -> Option<String> {
    if let Some(level) = heading_role(role) {
        return Some(format!("heading {level}"));
    }
    if role != "contents-title" {
        if let Some(level) = role.strip_prefix("contents-") {
            return Some(format!("toc {level}"));
        }
    }
    Some(
        match role {
            "title" => "Title",
            "subtitle" => "Subtitle",
            "quote" => "Quote",
            "caption" => "caption",
            "code" => "HTML Preformatted",
            "list" => "List Paragraph",
            "body" => "Normal",
            "contents-title" => "TOC Heading",
            _ => return None,
        }
        .to_owned(),
    )
}

fn style_xml(style: &Style, chains: &Chains, defaults: &Format) -> String {
    let default = style.role == "body";
    let name = if style.kind == "character" && style.role == "code" {
        "HTML Code".to_owned()
    } else {
        word_name(&style.role).unwrap_or_else(|| style.name.clone())
    };
    let mut out = format!(
        "<w:style w:type=\"{}\"{}{} w:styleId=\"{}\"><w:name w:val=\"{}\"/>",
        style.kind,
        if default { " w:default=\"1\"" } else { "" },
        if style.role.is_empty() {
            " w:customStyle=\"1\""
        } else {
            ""
        },
        attribute(&style.id),
        attribute(&name)
    );
    if !style.based_on.is_empty() {
        let _ = write!(out, "<w:basedOn w:val=\"{}\"/>", attribute(&style.based_on));
    }
    if !style.next.is_empty() {
        let _ = write!(out, "<w:next w:val=\"{}\"/>", attribute(&style.next));
    }
    if !style.role.is_empty() {
        out.push_str("<w:qFormat/>");
    }
    let outline = crate::text::outline(style).map(|l| l - 1);
    if style.kind != "character" {
        let mut format = style.format.clone();
        if style.kind == "table" {
            format.retain(|key, _| !crate::looks::of_the_table(key) && key != "align");
        } else if let Some(own) = style.format.get("tabs") {
            let below = Some(&style.based_on)
                .filter(|b| !b.is_empty())
                .and_then(|b| chains.get("paragraph", b))
                .and_then(|f| f.get("tabs"))
                .or(defaults.get("tabs"));
            format.insert("tabs".into(), word_tabs(own, below));
        }
        let inner = paragraph_properties(&format, "", "", outline, "");
        if !inner.is_empty() {
            let _ = write!(out, "<w:pPr>{inner}</w:pPr>");
        }
    }
    let inner = run_properties(&style.format, "");
    if !inner.is_empty() {
        let _ = write!(out, "<w:rPr>{inner}</w:rPr>");
    }
    if style.kind == "table" {
        let align = match style.format.get("align").map(String::as_str) {
            Some("center") => "<w:jc w:val=\"center\"/>",
            Some("end") => "<w:jc w:val=\"right\"/>",
            _ => "",
        };
        let edges = borders(&style.format, true, "tblBorders");
        let inner = paddings(&style.format, "tblCellMar");
        if !align.is_empty() || !edges.is_empty() || !inner.is_empty() {
            let _ = write!(out, "<w:tblPr>{align}{edges}{inner}</w:tblPr>");
        }
        let fill = shade(&style.format);
        if !fill.is_empty() {
            let _ = write!(out, "<w:tcPr>{fill}</w:tcPr>");
        }
    }
    out.push_str("</w:style>");
    out
}

fn level_xml(at: usize, level: &Level, checked: bool) -> String {
    let (format, text) = match level.kind.as_str() {
        "number" => (
            match level.format.as_str() {
                "lower-letter" => "lowerLetter",
                "upper-letter" => "upperLetter",
                "lower-roman" => "lowerRoman",
                "upper-roman" => "upperRoman",
                "decimal-zero" => "decimalZero",
                "none" => "none",
                _ => "decimal",
            },
            level.text.as_str(),
        ),
        "check" if checked => ("bullet", "☑"),
        "check" => ("bullet", "☐"),
        _ => ("bullet", level.text.as_str()),
    };
    let start = if level.kind == "number" {
        level.start
    } else {
        1
    };
    let mut indent = Format::new();
    if level.indent != 0.0 {
        indent.insert("indent_left".into(), level.indent.to_string());
    }
    if level.hanging != 0.0 {
        indent.insert("indent_first".into(), (-level.hanging).to_string());
    }
    let indent = paragraph_properties(&indent, "", "", None, "");
    let indent = if indent.is_empty() {
        indent
    } else {
        format!("<w:pPr>{indent}</w:pPr>")
    };
    format!(
        "<w:lvl w:ilvl=\"{at}\"><w:start w:val=\"{start}\"/><w:numFmt w:val=\"{format}\"/><w:lvlText w:val=\"{}\"/><w:lvlJc w:val=\"left\"/>{indent}</w:lvl>",
        attribute(text)
    )
}

fn section_xml(section: &Section, references: &str) -> String {
    let mut out = format!("<w:sectPr>{references}");
    let start = match section.start.as_str() {
        "continuous" => "continuous",
        "odd-page" => "oddPage",
        "even-page" => "evenPage",
        _ => "nextPage",
    };
    let _ = write!(
        out,
        "<w:type w:val=\"{start}\"/><w:pgSz w:w=\"{}\" w:h=\"{}\"{}/><w:pgMar w:top=\"{}\" w:right=\"{}\" w:bottom=\"{}\" w:left=\"{}\" w:header=\"{}\" w:footer=\"{}\" w:gutter=\"0\"/>",
        twips(section.width),
        twips(section.height),
        if section.orientation == "landscape" {
            " w:orient=\"landscape\""
        } else {
            ""
        },
        twips(section.margin_top),
        twips(section.margin_right),
        twips(section.margin_bottom),
        twips(section.margin_left),
        twips(section.header_distance),
        twips(section.footer_distance)
    );
    if section.page_start >= 0 {
        let _ = write!(out, "<w:pgNumType w:start=\"{}\"/>", section.page_start);
    }
    let _ = write!(
        out,
        "<w:cols{} w:space=\"{}\"/>",
        if section.columns > 1 {
            format!(" w:num=\"{}\"", section.columns)
        } else {
            String::new()
        },
        twips(section.column_gap)
    );
    if section.first_page_different {
        out.push_str("<w:titlePg/>");
    }
    out.push_str("</w:sectPr>");
    out
}

#[derive(Default)]
struct Package {
    parts: Vec<(String, Vec<u8>)>,
    defaults: BTreeMap<String, String>,
    overrides: Vec<(String, String)>,
}

impl Package {
    fn add(&mut self, name: &str, content_type: &str, data: Vec<u8>) {
        let extension = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        let plain = name.contains('.')
            && extension != "xml"
            && extension.bytes().all(|b| b.is_ascii_alphanumeric());
        if plain {
            let known = self
                .defaults
                .entry(extension)
                .or_insert_with(|| content_type.to_owned());
            if known != content_type {
                self.overrides
                    .push((name.to_owned(), content_type.to_owned()));
            }
        } else {
            self.overrides
                .push((name.to_owned(), content_type.to_owned()));
        }
        self.parts.push((name.to_owned(), data));
    }

    fn rels(&mut self, part: &str, rels: &Rels) {
        if rels.0.is_empty() {
            return;
        }
        let (folder, file) = part.rsplit_once('/').unwrap_or(("", part));
        let name = if folder.is_empty() {
            format!("_rels/{file}.rels")
        } else {
            format!("{folder}/_rels/{file}.rels")
        };
        self.parts.push((name, rels.xml().into_bytes()));
    }
}

pub(crate) fn write(text: &OfficeText) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut package = Package::default();
    package.defaults.insert(
        "rels".into(),
        "application/vnd.openxmlformats-package.relationships+xml".into(),
    );
    package
        .defaults
        .insert("xml".into(), "application/xml".into());
    let mut notes = HashMap::new();
    let mut counts = [0usize; 2];
    for note in &text.notes {
        let count = &mut counts[usize::from(note.kind == "endnote")];
        *count += 1;
        notes.insert(note.id.as_str(), *count);
    }
    let mut writing = Writing {
        text,
        chains: Chains::of(text),
        out: String::new(),
        rels: Rels::default(),
        bookmarks: Ranges::default(),
        comments: Ranges::default(),
        at: 0,
        bookmark_ids: HashMap::new(),
        numbers: HashMap::new(),
        nums: Vec::new(),
        changes: 0,
        pictures: 0,
        notes,
        made: BTreeMap::new(),
        code: text
            .styles
            .iter()
            .find(|s| s.kind == "character" && s.role == "code")
            .map(|s| s.id.clone())
            .unwrap_or_default(),
    };
    for (at, list) in text.lists.iter().enumerate() {
        writing.numbers.insert(list.id.clone(), at + 1);
        writing.nums.push((at + 1, abstract_of(at, false), None));
    }
    let mut document = Rels::default();
    for name in ["styles", "settings"] {
        document.add(name, &format!("{name}.xml"), false);
    }

    // Headers and footers first: sections name them. One that a section does not name is taken
    // from the section before, so an empty one after a full one is written.
    let mut sections = Vec::new();
    let mut before = [false; 6];
    let mut headers = 0;
    let mut pending: Vec<(String, &'static str, Vec<u8>, Rels)> = Vec::new();
    for section in &text.sections {
        let mut references = String::new();
        for (at, (zone, blocks)) in section.zones().into_iter().enumerate() {
            if blocks.is_empty() && !before[at] {
                continue;
            }
            before[at] = !blocks.is_empty();
            headers += 1;
            let header = zone.ends_with("header");
            let kind = if header { "header" } else { "footer" };
            let name = format!("{kind}{headers}.xml");
            let tag = if header { "hdr" } else { "ftr" };
            writing.begin(blocks);
            writing.out = format!("{HEAD}<w:{tag}{NAMES}>");
            writing.story(blocks)?;
            let _ = write!(writing.out, "</w:{tag}>");
            let data = std::mem::take(&mut writing.out).into_bytes();
            pending.push((name.clone(), kind, data, std::mem::take(&mut writing.rels)));
            let id = document.add(kind, &name, false);
            let which = zone.split('-').next().unwrap_or("");
            let which = if matches!(which, "first" | "even") {
                which
            } else {
                "default"
            };
            let _ = write!(
                references,
                "<w:{kind}Reference w:type=\"{which}\" r:id=\"{id}\"/>"
            );
        }
        sections.push(section_xml(section, &references));
    }

    writing.rels = document;
    writing.begin(&text.blocks);
    writing.out = format!("{HEAD}<w:document{NAMES}><w:body>");
    writing.blocks(&text.blocks, &sections)?;
    let breaks = text
        .blocks
        .iter()
        .filter(|b| b.kind == "section-break")
        .count();
    if let Some(last) = sections.get(breaks) {
        writing.out.push_str(last);
    }
    writing.out.push_str("</w:body></w:document>");
    let main = std::mem::take(&mut writing.out).into_bytes();
    let mut document = std::mem::take(&mut writing.rels);
    let mut others: Vec<(String, String, Vec<u8>, Rels)> = Vec::new();

    for (at, kind) in ["footnote", "endnote"].into_iter().enumerate() {
        if counts[at] == 0 {
            continue;
        }
        writing.out = format!("{HEAD}<w:{kind}s{NAMES}>");
        for (id, name) in [(-1, "separator"), (0, "continuationSeparator")] {
            let _ = write!(
                writing.out,
                "<w:{kind} w:type=\"{name}\" w:id=\"{id}\"><w:p><w:r><w:{name}/></w:r></w:p></w:{kind}>"
            );
        }
        for note in text.notes.iter().filter(|n| n.kind == kind) {
            let id = writing.notes[note.id.as_str()];
            let _ = write!(writing.out, "<w:{kind} w:id=\"{id}\">");
            writing.begin(&note.blocks);
            let mark = format!("<w:r><w:rPr><w:vertAlign w:val=\"superscript\"/></w:rPr><w:{kind}Ref/></w:r><w:r><w:t xml:space=\"preserve\"> </w:t></w:r>");
            match note.blocks.split_first() {
                Some((first, rest))
                    if matches!(
                        first.kind.as_str(),
                        "paragraph" | "heading" | "list-item" | "figure" | "equation"
                    ) =>
                {
                    writing.open(first, "");
                    writing.out.push_str(&mark);
                    writing.runs(&first.runs);
                    writing.out.push_str("</w:p>");
                    let rest = [&first.blocks, rest].concat();
                    if !rest.is_empty() {
                        writing.story(&rest)?;
                    }
                }
                _ => {
                    let _ = write!(writing.out, "<w:p>{mark}</w:p>");
                    if !note.blocks.is_empty() {
                        writing.story(&note.blocks)?;
                    }
                }
            }
            let _ = write!(writing.out, "</w:{kind}>");
        }
        let _ = write!(writing.out, "</w:{kind}s>");
        let name = format!("{kind}s");
        document.add(&name, &format!("{name}.xml"), false);
        others.push((
            format!("{name}.xml"),
            format!("{WORD}{name}+xml"),
            std::mem::take(&mut writing.out).into_bytes(),
            std::mem::take(&mut writing.rels),
        ));
    }
    if !text.comments.is_empty() {
        writing.out = format!("{HEAD}<w:comments{NAMES}>");
        let mut about = format!("{HEAD}<w15:commentsEx xmlns:w15=\"http://schemas.microsoft.com/office/word/2012/wordml\">");
        let mark = |id: &str| {
            let at = text.comments.iter().position(|c| c.id == id);
            format!("{:08X}", 0x1000_0000 + at.unwrap_or(0))
        };
        for comment in &text.comments {
            let date = if comment.date.is_empty() {
                String::new()
            } else {
                format!(" w:date=\"{}\"", attribute(&comment.date))
            };
            let initials: String = comment
                .author
                .split_whitespace()
                .filter_map(|w| w.chars().next())
                .collect();
            let _ = write!(
                writing.out,
                "<w:comment w:id=\"{}\" w:author=\"{}\"{date} w:initials=\"{}\">",
                attribute(&comment.id),
                attribute(&comment.author),
                attribute(&initials)
            );
            writing.begin(&comment.blocks);
            let from = writing.out.len();
            writing.story(&comment.blocks)?;
            // Its last paragraph stands for it in the list of answers.
            let last = last_paragraph(&writing.out[from..]).map(|at| at + from);
            if let Some(at) = last {
                writing
                    .out
                    .insert_str(at + 4, &format!(" w14:paraId=\"{}\"", mark(&comment.id)));
            }
            writing.out.push_str("</w:comment>");
            let parent = if comment.parent.is_empty() {
                String::new()
            } else {
                format!(" w15:paraIdParent=\"{}\"", mark(&comment.parent))
            };
            let _ = write!(
                about,
                "<w15:commentEx w15:paraId=\"{}\"{parent} w15:done=\"{}\"/>",
                mark(&comment.id),
                usize::from(comment.resolved)
            );
        }
        writing.out.push_str("</w:comments>");
        about.push_str("</w15:commentsEx>");
        document.add("comments", "comments.xml", false);
        document.add(
            "http://schemas.microsoft.com/office/2011/relationships/commentsExtended",
            "commentsExtended.xml",
            false,
        );
        others.push((
            "comments.xml".into(),
            format!("{WORD}comments+xml"),
            std::mem::take(&mut writing.out).into_bytes(),
            std::mem::take(&mut writing.rels),
        ));
        others.push((
            "commentsExtended.xml".into(),
            format!("{WORD}commentsExtended+xml"),
            about.into_bytes(),
            Rels::default(),
        ));
    }
    if !text.lists.is_empty() {
        let mut out = format!("{HEAD}<w:numbering{NAMES}>");
        for (at, list) in text.lists.iter().enumerate() {
            let check = list.levels.iter().any(|l| l.kind == "check");
            for checked in [false, true] {
                if checked && !check {
                    continue;
                }
                let _ = write!(
                    out,
                    "<w:abstractNum w:abstractNumId=\"{}\"><w:multiLevelType w:val=\"multilevel\"/>",
                    abstract_of(at, checked)
                );
                for (at, level) in list.levels.iter().enumerate().take(9) {
                    out.push_str(&level_xml(at, level, checked));
                }
                out.push_str("</w:abstractNum>");
            }
        }
        for (id, list, start) in &writing.nums {
            let over = start.map_or(String::new(), |(level, start)| {
                format!("<w:lvlOverride w:ilvl=\"{level}\"><w:startOverride w:val=\"{start}\"/></w:lvlOverride>")
            });
            let _ = write!(
                out,
                "<w:num w:numId=\"{id}\"><w:abstractNumId w:val=\"{list}\"/>{over}</w:num>"
            );
        }
        out.push_str("</w:numbering>");
        document.add("numbering", "numbering.xml", false);
        others.push((
            "numbering.xml".into(),
            format!("{WORD}numbering+xml"),
            out.into_bytes(),
            Rels::default(),
        ));
    }

    let mut styles = format!("{HEAD}<w:styles{NAMES}>");
    let run = run_properties(&text.defaults, "");
    let paragraph = paragraph_properties(&text.defaults, "", "", None, "");
    let _ = write!(
        styles,
        "<w:docDefaults><w:rPrDefault><w:rPr>{run}</w:rPr></w:rPrDefault><w:pPrDefault><w:pPr>{paragraph}</w:pPr></w:pPrDefault></w:docDefaults>"
    );
    for style in &text.styles {
        styles.push_str(&style_xml(style, &writing.chains, &text.defaults));
    }
    for made in writing.made.values() {
        styles.push_str(made);
    }
    styles.push_str("</w:styles>");

    let mut settings = format!("{HEAD}<w:settings{NAMES}>");
    if let Some(distance) = number(&text.defaults, "tab_distance") {
        let _ = write!(
            settings,
            "<w:defaultTabStop w:val=\"{}\"/>",
            twips(distance)
        );
    }
    if text.sections.iter().any(|s| s.even_pages_different) {
        settings.push_str("<w:evenAndOddHeaders/>");
    }
    for (at, kind) in ["footnote", "endnote"].into_iter().enumerate() {
        if counts[at] > 0 {
            let _ = write!(
                settings,
                "<w:{kind}Pr><w:{kind} w:id=\"-1\"/><w:{kind} w:id=\"0\"/></w:{kind}Pr>"
            );
        }
    }
    settings.push_str("<w:compat><w:compatSetting w:name=\"compatibilityMode\" w:uri=\"http://schemas.microsoft.com/office/word\" w:val=\"15\"/></w:compat></w:settings>");

    let mut root = Rels::default();
    root.add("officeDocument", "word/document.xml", false);
    package.add(
        "word/document.xml",
        &format!("{WORD}document.main+xml"),
        main,
    );
    package.rels("word/document.xml", &document);
    package.add(
        "word/styles.xml",
        &format!("{WORD}styles+xml"),
        styles.into_bytes(),
    );
    package.add(
        "word/settings.xml",
        &format!("{WORD}settings+xml"),
        settings.into_bytes(),
    );
    for (name, kind, data, rels) in pending {
        let name = format!("word/{name}");
        package.add(&name, &format!("{WORD}{kind}+xml"), data);
        package.rels(&name, &rels);
    }
    for (name, content_type, data, rels) in others {
        let name = format!("word/{name}");
        package.add(&name, &content_type, data);
        package.rels(&name, &rels);
    }
    for (at, image) in text.images.iter().enumerate() {
        let name = format!(
            "word/media/image{}.{}",
            at + 1,
            extension(&image.content_type)
        );
        package.add(&name, &image.content_type, image.data.clone());
    }
    for (at, kept) in text.kept.iter().enumerate() {
        if kept.format != "docx" {
            continue;
        }
        for part in &kept.parts {
            let name = format!("word/kept{}/{}", at + 1, part.name);
            package.add(&name, &part.content_type, part.data.clone());
            let mut rels = Rels::default();
            for link in kept.links.iter().filter(|l| l.from == part.name) {
                rels.0.push((
                    link.id.clone(),
                    link.kind.clone(),
                    link.target.clone(),
                    link.external,
                ));
            }
            package.rels(&name, &rels);
        }
    }
    properties(text, &mut package, &mut root);
    package.rels("", &root);

    let mut types = format!(
        "{HEAD}<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\">"
    );
    for (extension, content_type) in &package.defaults {
        let _ = write!(
            types,
            "<Default Extension=\"{extension}\" ContentType=\"{}\"/>",
            attribute(content_type)
        );
    }
    for (name, content_type) in &package.overrides {
        let _ = write!(
            types,
            "<Override PartName=\"/{}\" ContentType=\"{}\"/>",
            attribute(name),
            attribute(content_type)
        );
    }
    types.push_str("</Types>");
    let mut parts = vec![("[Content_Types].xml".to_owned(), types.into_bytes())];
    parts.append(&mut package.parts);
    Ok(parts)
}

/// Where the last paragraph that stands directly in a comment begins.
fn last_paragraph(xml: &str) -> Option<usize> {
    let ends = xml.strip_suffix("<w:p/>").map(str::len);
    ends.or_else(|| xml.rfind("<w:p>"))
}

fn properties(text: &OfficeText, package: &mut Package, root: &mut Rels) {
    let mut core = String::new();
    for (name, value) in &text.properties {
        let value = escape_text(&clean(value));
        let _ = match name.as_str() {
            "title" | "subject" | "creator" | "description" | "language" => {
                write!(core, "<dc:{name}>{value}</dc:{name}>")
            }
            "keywords" | "category" => write!(core, "<cp:{name}>{value}</cp:{name}>"),
            "last_modified_by" => write!(core, "<cp:lastModifiedBy>{value}</cp:lastModifiedBy>"),
            "created" | "modified" => write!(
                core,
                "<dcterms:{name} xsi:type=\"dcterms:W3CDTF\">{value}</dcterms:{name}>"
            ),
            _ => Ok(()),
        };
    }
    if !core.is_empty() {
        let xml = format!("{HEAD}<cp:coreProperties xmlns:cp=\"http://schemas.openxmlformats.org/package/2006/metadata/core-properties\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:dcterms=\"http://purl.org/dc/terms/\" xmlns:xsi=\"http://www.w3.org/2001/XMLSchema-instance\">{core}</cp:coreProperties>");
        root.add(
            "http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties",
            "docProps/core.xml",
            false,
        );
        package.add(
            "docProps/core.xml",
            "application/vnd.openxmlformats-package.core-properties+xml",
            xml.into_bytes(),
        );
    }
    let mut app = String::new();
    for (key, name) in [("application", "Application"), ("company", "Company")] {
        if let Some(value) = text.properties.get(key) {
            let _ = write!(app, "<{name}>{}</{name}>", escape_text(&clean(value)));
        }
    }
    if !app.is_empty() {
        let xml = format!("{HEAD}<Properties xmlns=\"http://schemas.openxmlformats.org/officeDocument/2006/extended-properties\">{app}</Properties>");
        root.add("extended-properties", "docProps/app.xml", false);
        package.add(
            "docProps/app.xml",
            "application/vnd.openxmlformats-officedocument.extended-properties+xml",
            xml.into_bytes(),
        );
    }
}
