//! Writing `.odt` (OpenDocument 1.4) from [`crate::text::OfficeText`]. The same document gives
//! the same bytes.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use guion_xml::{escape_attribute, escape_text};

use crate::docx_text::OWN;
use crate::docx_write::{columns, extension, Ranges};
use crate::mathml;
use crate::odf_text::{is_paragraph_key, CHECKED};
use crate::raw;
use crate::text::{
    heading_role, number, pattern_pieces, said, unwritable, Block, Cell, Format, Level, OfficeText,
    Run, Section, Style,
};
use crate::Error;

const HEAD: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n";
const NAMES: &str = " xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\" xmlns:style=\"urn:oasis:names:tc:opendocument:xmlns:style:1.0\" xmlns:text=\"urn:oasis:names:tc:opendocument:xmlns:text:1.0\" xmlns:table=\"urn:oasis:names:tc:opendocument:xmlns:table:1.0\" xmlns:draw=\"urn:oasis:names:tc:opendocument:xmlns:drawing:1.0\" xmlns:fo=\"urn:oasis:names:tc:opendocument:xmlns:xsl-fo-compatible:1.0\" xmlns:svg=\"urn:oasis:names:tc:opendocument:xmlns:svg-compatible:1.0\" xmlns:number=\"urn:oasis:names:tc:opendocument:xmlns:datastyle:1.0\" xmlns:meta=\"urn:oasis:names:tc:opendocument:xmlns:meta:1.0\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:loext=\"urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0\" office:version=\"1.4\"";
/// Where the format wants a date and there is none.
pub(crate) const NO_DATE: &str = "1970-01-01T00:00:00";

fn clean(text: &str) -> String {
    text.chars().filter(|c| !unwritable(*c)).collect()
}

fn attribute(text: &str) -> String {
    escape_attribute(&clean(text))
}

/// A name XML allows: what is not a letter, a digit, `-` or `.` is written `_20_`.
fn encoded(name: &str) -> String {
    let mut out = String::new();
    let chars: Vec<char> = name.chars().collect();
    for (at, c) in chars.iter().enumerate() {
        let plain = c.is_alphabetic() || at > 0 && (c.is_ascii_digit() || matches!(c, '-' | '.'));
        // An underscore that could be read as the start of a code is written as one.
        let safe = *c == '_' && !chars[at + 1..].contains(&'_');
        if plain && guion_xml::is_ncname(&format!("a{c}")) || safe {
            out.push(*c);
        } else {
            let _ = write!(out, "_{:x}_", u32::from(*c));
        }
    }
    out
}

fn pt(value: f64) -> String {
    format!("{}pt", said(value))
}

/// The prefix, how many levels show, and the suffix of a number, when it is of that shape.
pub(crate) fn pieces(level: &Level) -> Option<(String, usize, String)> {
    let text = &level.text;
    let Some(first) = text.find('%') else {
        return Some((text.clone(), 0, String::new()));
    };
    let mut numbers = Vec::new();
    let mut rest = &text[first..];
    loop {
        let digit = rest.strip_prefix('%')?.chars().next()?.to_digit(10)?;
        numbers.push(digit as usize);
        rest = &rest[2..];
        match rest.strip_prefix('.') {
            Some(more) if more.starts_with('%') => rest = more,
            _ => break,
        }
    }
    let steps = numbers.windows(2).all(|w| w[1] == w[0] + 1);
    (steps && !rest.contains('%'))
        .then(|| (text[..first].to_owned(), numbers.len(), rest.to_owned()))
}

fn text_properties(format: &Format) -> String {
    let mut out = String::new();
    let get = |key: &str| format.get(key).map(String::as_str);
    let mut add = |name: &str, value: &str| {
        let _ = write!(out, " {name}=\"{}\"", attribute(value));
    };
    let yes = |key: &str| get(key).map(|v| v == "true");
    for (key, name, on, off) in [
        ("small_caps", "fo:font-variant", "small-caps", "normal"),
        ("all_caps", "fo:text-transform", "uppercase", "none"),
    ] {
        if let Some(value) = yes(key) {
            add(name, if value { on } else { off });
        }
    }
    if let Some(color) = get("color") {
        add("fo:color", color);
    }
    if let Some(font) = get("font") {
        add("fo:font-family", &format!("'{}'", font.replace('\'', "")));
    }
    if let Some(size) = number(format, "size").filter(|s| *s > 0.0) {
        add("fo:font-size", &pt(size));
    }
    if let Some(value) = number(format, "letter_spacing") {
        add("fo:letter-spacing", &pt(value));
    }
    if let Some(value) = yes("italic") {
        add("fo:font-style", if value { "italic" } else { "normal" });
    }
    if let Some(value) = yes("bold") {
        add("fo:font-weight", if value { "bold" } else { "normal" });
    }
    if let Some(value) = yes("underline") {
        add(
            "style:text-underline-style",
            if value { "solid" } else { "none" },
        );
        if value {
            add("style:text-underline-width", "auto");
            add("style:text-underline-color", "font-color");
        }
    }
    if let Some(value) = yes("strike") {
        add(
            "style:text-line-through-style",
            if value { "solid" } else { "none" },
        );
    }
    match get("position") {
        Some("super") => add("style:text-position", "super 58%"),
        Some("sub") => add("style:text-position", "sub 58%"),
        Some(_) => add("style:text-position", "0% 100%"),
        None => {}
    }
    match get("highlight") {
        Some("none") => add("fo:background-color", "transparent"),
        Some(color) => add("fo:background-color", color),
        None => {}
    }
    if let Some(value) = yes("hidden") {
        add("text:display", if value { "none" } else { "true" });
    }
    if let Some(language) = get("language") {
        let mut parts = language.split('-');
        add("fo:language", parts.next().unwrap_or("none"));
        let rest: Vec<&str> = parts.collect();
        let script = rest.iter().find(|p| p.len() == 4);
        let country = rest
            .iter()
            .find(|p| p.len() == 2 || p.len() == 3 && p.bytes().all(|b| b.is_ascii_digit()));
        if let Some(script) = script {
            add("fo:script", script);
        }
        add("fo:country", country.unwrap_or(&"none"));
        if rest.len() > usize::from(script.is_some()) + usize::from(country.is_some()) {
            add("style:rfc-language-tag", language);
        }
    }
    out
}

fn paragraph_properties(format: &Format) -> String {
    let mut out = String::new();
    let get = |key: &str| format.get(key).map(String::as_str);
    let mut add = |name: &str, value: &str| {
        let _ = write!(out, " {name}=\"{}\"", attribute(value));
    };
    for (key, name) in [
        ("indent_left", "fo:margin-left"),
        ("indent_right", "fo:margin-right"),
        ("space_before", "fo:margin-top"),
        ("space_after", "fo:margin-bottom"),
        ("indent_first", "fo:text-indent"),
    ] {
        if let Some(value) = number(format, key) {
            add(name, &pt(value));
        }
    }
    if let Some(line) = get("line_height") {
        let points = |v: &str| v.parse::<f64>().ok().map(pt);
        if let Some(value) = line.strip_prefix(">=").and_then(points) {
            add("style:line-height-at-least", &value);
        } else if let Some(value) = line.strip_prefix('=').and_then(points) {
            add("fo:line-height", &value);
        } else if let Ok(times) = line.parse::<f64>() {
            add("fo:line-height", &format!("{}%", said(times * 100.0)));
        }
    }
    if let Some(align) = get("align") {
        add("fo:text-align", align);
    }
    for (key, name, on) in [
        ("keep_together", "fo:keep-together", "always"),
        ("keep_next", "fo:keep-with-next", "always"),
        ("page_break_before", "fo:break-before", "page"),
    ] {
        if let Some(value) = get(key) {
            add(name, if value == "true" { on } else { "auto" });
        }
    }
    if let Some(value) = get("contextual_spacing") {
        add("style:contextual-spacing", value);
    }
    if let Some(color) = get("background") {
        add("fo:background-color", color);
    }
    if let Some(direction) = get("direction") {
        let mode = if direction == "rtl" { "rl-tb" } else { "lr-tb" };
        add("style:writing-mode", mode);
    }
    if let Some(value) = number(format, "tab_distance") {
        add("style:tab-stop-distance", &pt(value));
    }
    if let Some(between) = get("border_between") {
        let joined = if between == "none" { "true" } else { "false" };
        add("style:join-border", joined);
    }
    for side in SIDES {
        if let Some(value) = get(&format!("border_{side}")) {
            line_attributes(&mut out, side, value);
            if let Ok(Some(line)) = crate::looks::line(value) {
                let _ = write!(out, " fo:padding-{side}=\"{}\"", pt(line.space));
            }
        }
    }
    out
}

const SIDES: [&str; 4] = ["top", "left", "bottom", "right"];

fn line_attributes(out: &mut String, side: &str, value: &str) {
    match crate::looks::line(value) {
        Ok(Some(line)) => {
            let width = line.eighths() as f64 / 8.0;
            let style = if line.style == "single" {
                "solid"
            } else {
                &line.style
            };
            let whole = if style == "double" {
                width * 3.0
            } else {
                width
            };
            let _ = write!(
                out,
                " fo:border-{side}=\"{} {style} {}\"",
                pt(whole),
                line.color
            );
            if style == "double" {
                let each = pt(width);
                let _ = write!(
                    out,
                    " style:border-line-width-{side}=\"{each} {each} {each}\""
                );
            }
        }
        Ok(None) => {
            let _ = write!(out, " fo:border-{side}=\"none\"");
        }
        Err(()) => {}
    }
}

/// The places tabs go to, which stand inside a paragraph's properties.
fn tab_stops(format: &Format) -> String {
    let Some(stops) = format.get("tabs").and_then(|v| crate::looks::tabs(v)) else {
        return String::new();
    };
    let mut out = String::from("<style:tab-stops>");
    for stop in &stops {
        let kind = match stop.kind.as_str() {
            "center" => " style:type=\"center\"",
            "right" => " style:type=\"right\"",
            "decimal" => " style:type=\"char\" style:char=\".\"",
            _ => "",
        };
        let fill = match stop.fill.as_str() {
            "dots" => " style:leader-style=\"dotted\" style:leader-text=\".\"",
            "dashes" => " style:leader-style=\"dash\" style:leader-text=\"-\"",
            "line" => " style:leader-style=\"solid\" style:leader-text=\"_\"",
            _ => "",
        };
        let _ = write!(
            out,
            "<style:tab-stop style:position=\"{}\"{kind}{fill}/>",
            pt(stop.at)
        );
    }
    out.push_str("</style:tab-stops>");
    out
}

/// A paragraph's properties as an element, or nothing where nothing is said.
fn paragraph_element(attributes: &str, stops: &str) -> String {
    match (attributes.is_empty(), stops.is_empty()) {
        (true, true) => String::new(),
        (false, true) => format!("<style:paragraph-properties{attributes}/>"),
        _ => {
            format!("<style:paragraph-properties{attributes}>{stops}</style:paragraph-properties>")
        }
    }
}

/// A page a paragraph or table is to begin: its master, and the number it starts from.
#[derive(Clone)]
struct Page {
    master: String,
    number: i64,
}

impl Page {
    fn number(&self) -> String {
        if self.number >= 0 {
            format!(" style:page-number=\"{}\"", self.number)
        } else {
            String::new()
        }
    }
}

/// The automatic styles of one file, each written once.
#[derive(Default)]
struct Automatic {
    found: HashMap<String, String>,
    out: String,
    counts: BTreeMap<&'static str, usize>,
}

impl Automatic {
    /// The name of the style whose definition is `<open style:name="…"rest`.
    fn named(&mut self, letter: &'static str, open: &str, rest: &str) -> String {
        let key = format!("{open} {rest}");
        if let Some(name) = self.found.get(&key) {
            return name.clone();
        }
        let count = self.counts.entry(letter).or_default();
        *count += 1;
        let name = format!("{letter}{count}");
        let _ = write!(self.out, "<{open} style:name=\"{name}\"{rest}");
        self.found.insert(key, name.clone());
        name
    }

    fn style(&mut self, letter: &'static str, family: &str, rest: &str) -> String {
        self.named(
            letter,
            "style:style",
            &format!(" style:family=\"{family}\"{rest}"),
        )
    }
}

struct Writing<'a> {
    text: &'a OfficeText,
    out: String,
    automatic: Automatic,
    bookmarks: Ranges,
    comments: Ranges,
    at: usize,
    made: BTreeMap<String, String>,
    page: Option<Page>,
    /// The last list written of each kind of numbering, by its place, for those that go on.
    lists: HashMap<String, String>,
    list_count: usize,
    regions: String,
    region_count: usize,
    objects: Vec<(String, Vec<u8>)>,
    sequences: Vec<String>,
    tables: usize,
    kept_done: Vec<usize>,
}

fn list_name(id: &str, checked: bool) -> String {
    format!("L{id}{}", if checked { CHECKED } else { "" })
}

impl<'a> Writing<'a> {
    fn name(&mut self, role: &str) -> String {
        let id = format!("{OWN}{role}");
        if !self.made.contains_key(&id) {
            let taken = self.text.styles.iter().any(|s| s.role == role);
            let shown = display_name(role)
                .filter(|_| !taken)
                .unwrap_or_else(|| format!("Office {role}"));
            let (family, inner) = match role {
                "code" => (
                    "text",
                    "<style:text-properties fo:font-family=\"'Courier New'\"/>".to_owned(),
                ),
                "between" => (
                    "paragraph",
                    "<style:paragraph-properties fo:margin-top=\"0pt\" fo:margin-bottom=\"0pt\" fo:line-height=\"1pt\"/><style:text-properties fo:font-size=\"1pt\"/>".to_owned(),
                ),
                _ => {
                    let indent = role
                        .strip_prefix("contents-")
                        .and_then(|l| l.parse::<usize>().ok())
                        .map_or(String::new(), |l| format!(" fo:margin-left=\"{}pt\"", (l - 1) * 11));
                    let strong = heading_role(role).is_some() || role == "contents-title";
                    let next = if strong { " fo:keep-with-next=\"always\"" } else { "" };
                    let bold = if strong {
                        "<style:text-properties fo:font-weight=\"bold\"/>"
                    } else {
                        ""
                    };
                    ("paragraph", format!("<style:paragraph-properties{next}{indent}/>{bold}"))
                }
            };
            let level = heading_role(role).map_or(String::new(), |l| {
                format!(" style:default-outline-level=\"{l}\"")
            });
            self.made.insert(
                id.clone(),
                format!("<style:style style:name=\"{id}\" style:display-name=\"{shown}\" style:family=\"{family}\"{level}>{inner}</style:style>"),
            );
        }
        id
    }

    fn body_style(&self) -> String {
        self.text
            .styles
            .iter()
            .find(|s| s.kind == "paragraph" && s.role == "body")
            .map_or(String::new(), |s| encoded(&s.id))
    }

    /// The style a paragraph uses: the named one, or an automatic one that stands on it.
    fn paragraph_style(&mut self, named: &str, format: &Format, extra: &str) -> String {
        let named = if named.is_empty() {
            self.body_style()
        } else if named.starts_with(OWN) {
            named.to_owned()
        } else {
            encoded(named)
        };
        let page = self.page.take();
        let mut inner = paragraph_properties(format);
        inner.push_str(extra);
        let mut open = String::new();
        if let Some(page) = &page {
            inner.push_str(&page.number());
            let _ = write!(open, " style:master-page-name=\"{}\"", page.master);
        }
        let stops = tab_stops(format);
        if inner.is_empty() && stops.is_empty() && page.is_none() {
            return named;
        }
        let inner = paragraph_element(&inner, &stops);
        let parent = if named.is_empty() {
            String::new()
        } else {
            format!(" style:parent-style-name=\"{named}\"")
        };
        self.automatic.style(
            "AP",
            "paragraph",
            &format!("{parent}{open}>{inner}</style:style>"),
        )
    }

    fn run_style(&mut self, format: &Format) -> String {
        let mut named = String::new();
        if format.get("code").is_some_and(|c| c == "true") {
            let own = self
                .text
                .styles
                .iter()
                .find(|s| s.kind == "character" && s.role == "code");
            named = match own {
                Some(style) => encoded(&style.id),
                None => self.name("code"),
            };
        } else if let Some(style) = format.get("style") {
            named = encoded(style);
        }
        let inner = text_properties(format);
        if inner.is_empty() {
            return named;
        }
        let parent = if named.is_empty() {
            String::new()
        } else {
            format!(" style:parent-style-name=\"{named}\"")
        };
        self.automatic.style(
            "AT",
            "text",
            &format!("{parent}><style:text-properties{inner}/></style:style>"),
        )
    }

    fn words(&mut self, text: &str) {
        let count = text.chars().count();
        let mut spaces = 0usize;
        let flush = |spaces: &mut usize, out: &mut String| {
            match *spaces {
                0 => {}
                1 => out.push_str("<text:s/>"),
                n => {
                    let _ = write!(out, "<text:s text:c=\"{n}\"/>");
                }
            }
            *spaces = 0;
        };
        let mut before = ' ';
        let mut plain = String::new();
        for (at, c) in text.chars().enumerate() {
            // A space alone between two words is written as it is.
            if c == ' ' && (before == ' ' || at == 0 || at + 1 == count) {
                if !plain.is_empty() {
                    self.out.push_str(&escape_text(&plain));
                    plain.clear();
                }
                spaces += 1;
                before = ' ';
                continue;
            }
            flush(&mut spaces, &mut self.out);
            match c {
                '\t' | '\n' => {
                    self.out.push_str(&escape_text(&plain));
                    plain.clear();
                    self.out.push_str(if c == '\t' {
                        "<text:tab/>"
                    } else {
                        "<text:line-break/>"
                    });
                    before = ' ';
                }
                c if unwritable(c) => {}
                c => {
                    plain.push(c);
                    before = c;
                }
            }
        }
        self.out.push_str(&escape_text(&plain));
        flush(&mut spaces, &mut self.out);
    }

    fn region(&mut self, id: &str, removed: Option<&str>) -> String {
        self.region_count += 1;
        let name = format!("ct{}", self.region_count);
        let change = self.text.changes.iter().find(|c| c.id == id);
        let (author, date) = change.map_or(("", ""), |c| (c.author.as_str(), c.date.as_str()));
        let date = if date.is_empty() { NO_DATE } else { date };
        let (tag, content) = match removed {
            Some(content) => ("deletion", content),
            None => ("insertion", ""),
        };
        let _ = write!(
            self.regions,
            "<text:changed-region xml:id=\"{name}\" text:id=\"{name}\"><text:{tag}><office:change-info><dc:creator>{}</dc:creator><dc:date>{}</dc:date></office:change-info>{content}</text:{tag}></text:changed-region>",
            escape_text(&clean(author)),
            escape_text(&clean(date))
        );
        name
    }

    fn runs(&mut self, runs: &[Run]) -> Result<(), Error> {
        let mut link: Option<&str> = None;
        let mut inserted = String::new();
        let mut region = String::new();
        for run in runs {
            let at = self.at;
            self.at += 1;
            if run.inserted != inserted && !inserted.is_empty() {
                let _ = write!(self.out, "<text:change-end text:change-id=\"{region}\"/>");
            }
            let wanted = Some(run.link.as_str()).filter(|l| !l.is_empty());
            if wanted != link {
                if link.is_some() {
                    self.out.push_str("</text:a>");
                }
                if let Some(target) = wanted {
                    let _ = write!(
                        self.out,
                        "<text:a xlink:type=\"simple\" xlink:href=\"{}\">",
                        attribute(target)
                    );
                }
                link = wanted;
            }
            if run.inserted != inserted {
                if !run.inserted.is_empty() {
                    region = self.region(&run.inserted, None);
                    let _ = write!(self.out, "<text:change-start text:change-id=\"{region}\"/>");
                }
                inserted.clone_from(&run.inserted);
            }
            for name in self.bookmarks.starts.get(&at).cloned().unwrap_or_default() {
                let _ = write!(
                    self.out,
                    "<text:bookmark-start text:name=\"{}\"/>",
                    attribute(&name)
                );
            }
            for id in self.comments.starts.get(&at).cloned().unwrap_or_default() {
                self.comment(&id, "")?;
            }
            if run.deleted.is_empty() {
                self.run(run)?;
            } else {
                let held = std::mem::take(&mut self.out);
                self.run(run)?;
                let removed = std::mem::replace(&mut self.out, held);
                let id = self.region(&run.deleted, Some(&format!("<text:p>{removed}</text:p>")));
                let _ = write!(self.out, "<text:change text:change-id=\"{id}\"/>");
            }
            for id in self.comments.ends.get(&at).cloned().unwrap_or_default() {
                let _ = write!(
                    self.out,
                    "<office:annotation-end office:name=\"{}\"/>",
                    comment_name(&id)
                );
            }
            for name in self.bookmarks.ends.get(&at).cloned().unwrap_or_default() {
                let _ = write!(
                    self.out,
                    "<text:bookmark-end text:name=\"{}\"/>",
                    attribute(&name)
                );
            }
        }
        if !inserted.is_empty() {
            let _ = write!(self.out, "<text:change-end text:change-id=\"{region}\"/>");
        }
        if link.is_some() {
            self.out.push_str("</text:a>");
        }
        Ok(())
    }

    fn comment(&mut self, id: &str, parent: &str) -> Result<(), Error> {
        let Some(comment) = self.text.comments.iter().find(|c| c.id == id) else {
            return Ok(());
        };
        let _ = write!(
            self.out,
            "<office:annotation office:name=\"{}\"",
            comment_name(id)
        );
        if comment.resolved {
            self.out.push_str(" loext:resolved=\"true\"");
        }
        if !parent.is_empty() {
            let _ = write!(self.out, " loext:parent-name=\"{}\"", comment_name(parent));
        }
        self.out.push('>');
        if !comment.author.is_empty() {
            let _ = write!(
                self.out,
                "<dc:creator>{}</dc:creator>",
                escape_text(&clean(&comment.author))
            );
        }
        if !comment.date.is_empty() {
            let _ = write!(
                self.out,
                "<dc:date>{}</dc:date>",
                escape_text(&clean(&comment.date))
            );
        }
        self.story(&comment.blocks)?;
        self.out.push_str("</office:annotation>");
        let answers: Vec<String> = self
            .text
            .comments
            .iter()
            .filter(|c| c.parent == id && c.id != id)
            .map(|c| c.id.clone())
            .collect();
        for answer in answers {
            self.comment(&answer, id)?;
            // An answer covers what it answers; it ends where it stands.
        }
        Ok(())
    }

    /// Blocks inside something else, with the ranges and places of their own.
    fn story(&mut self, blocks: &[Block]) -> Result<(), Error> {
        let bookmarks =
            std::mem::replace(&mut self.bookmarks, Ranges::of(blocks, |r| &r.bookmarks));
        let comments = std::mem::replace(&mut self.comments, Ranges::of(blocks, |r| &r.comments));
        let at = std::mem::take(&mut self.at);
        let page = self.page.take();
        let done = self.blocks(blocks, &[]);
        self.bookmarks = bookmarks;
        self.comments = comments;
        self.at = at;
        self.page = page;
        done
    }

    fn run(&mut self, run: &Run) -> Result<(), Error> {
        if run.kind == "text" && run.text.is_empty() {
            return Ok(());
        }
        let style = if matches!(run.kind.as_str(), "text" | "field" | "reference") {
            self.run_style(&run.format)
        } else {
            String::new()
        };
        if !style.is_empty() {
            let _ = write!(self.out, "<text:span text:style-name=\"{style}\">");
        }
        match run.kind.as_str() {
            "field" | "reference" => self.field(run),
            "page-break" | "column-break" => self.out.push_str("<text:line-break/>"),
            "footnote" | "endnote" => {
                let count = run.target.rsplit('-').next().unwrap_or("1");
                let _ = write!(
                    self.out,
                    "<text:note text:id=\"{}\" text:note-class=\"{}\"><text:note-citation>{}</text:note-citation><text:note-body>",
                    attribute(&run.target),
                    run.kind,
                    escape_text(count)
                );
                if let Some(note) = self.text.notes.iter().find(|n| n.id == run.target) {
                    if note.blocks.is_empty() {
                        self.out.push_str("<text:p/>");
                    }
                    self.story(&note.blocks)?;
                }
                self.out.push_str("</text:note-body></text:note>");
            }
            "image" => self.image(run),
            "equation" => match mathml::from_text(&run.target) {
                Some(math) => {
                    let name = format!("Formula {}", self.objects.len() + 1);
                    let style = self.automatic.style(
                        "AG",
                        "graphic",
                        "><style:graphic-properties style:vertical-pos=\"middle\" style:vertical-rel=\"text\"/></style:style>",
                    );
                    let (wide, high) = mathml::room(&math);
                    let (wide, high) = (pt(wide), pt(high));
                    let _ = write!(
                        self.out,
                        "<draw:frame draw:style-name=\"{style}\" text:anchor-type=\"as-char\" svg:width=\"{wide}\" svg:height=\"{high}\"><draw:object xlink:href=\"./{name}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/></draw:frame>"
                    );
                    self.objects.push((
                        name,
                        format!("{HEAD}{}", in_a_row(&run.target)).into_bytes(),
                    ));
                }
                None => self.words(&run.text),
            },
            "kept" => match self.kept(run.item) {
                Some(xml) => self.out.push_str(&xml),
                None => self.words(&run.text),
            },
            _ => self.words(&run.text),
        }
        if !style.is_empty() {
            self.out.push_str("</text:span>");
        }
        Ok(())
    }

    fn field(&mut self, run: &Run) {
        let words = escape_text(&clean(&run.text));
        let pattern = run.format.get("pattern").map(|p| self.pattern(p));
        let pattern = pattern.map_or(String::new(), |p| format!(" style:data-style-name=\"{p}\""));
        let _ = match (run.kind.as_str(), run.target.as_str()) {
            ("reference", target) => {
                let (format, name) = match target.strip_prefix("page:") {
                    Some(name) => ("page", name),
                    None => ("text", target),
                };
                write!(self.out, "<text:bookmark-ref text:reference-format=\"{format}\" text:ref-name=\"{}\">{words}</text:bookmark-ref>", attribute(name))
            }
            (_, "page") => write!(
                self.out,
                "<text:page-number text:select-page=\"current\">{words}</text:page-number>"
            ),
            (_, "pages") => write!(self.out, "<text:page-count>{words}</text:page-count>"),
            (_, "title") => write!(self.out, "<text:title>{words}</text:title>"),
            (_, "author") => write!(
                self.out,
                "<text:initial-creator>{words}</text:initial-creator>"
            ),
            (_, "date") => write!(self.out, "<text:date{pattern}>{words}</text:date>"),
            (_, "date-fixed") => match crate::dates::of_run(run) {
                Some(value) => write!(
                    self.out,
                    "<text:date{pattern} text:date-value=\"{value}\" text:fixed=\"true\">{words}</text:date>"
                ),
                // Without its value a program puts today's date in the place of the fixed one.
                None => {
                    self.words(&run.text);
                    Ok(())
                }
            },
            (_, other) => match sequence(other) {
                Some(name) => {
                    if !self.sequences.iter().any(|s| s == name) {
                        self.sequences.push(name.to_owned());
                    }
                    write!(
                        self.out,
                        "<text:sequence text:name=\"{0}\" text:formula=\"ooow:{0}+1\" style:num-format=\"1\">{words}</text:sequence>",
                        attribute(name)
                    )
                }
                None => {
                    self.words(&run.text);
                    Ok(())
                }
            },
        };
    }

    fn pattern(&mut self, pattern: &str) -> String {
        let mut inner = String::new();
        for (plain, piece) in pattern_pieces(pattern) {
            if plain {
                let _ = write!(
                    inner,
                    "<number:text>{}</number:text>",
                    escape_text(&clean(&piece))
                );
                continue;
            }
            let count = piece.len();
            let (name, long) = match piece.as_bytes()[0] {
                b'd' if count <= 2 => ("day", count == 2),
                b'd' => ("day-of-week", count == 4),
                b'M' => ("month", count % 2 == 0),
                b'y' => ("year", count == 4),
                b'H' | b'h' => ("hours", count == 2),
                b'm' => ("minutes", count == 2),
                b's' => ("seconds", count == 2),
                _ => ("am-pm", false),
            };
            let _ = write!(
                inner,
                "<number:{name}{}{}/>",
                if long { " number:style=\"long\"" } else { "" },
                if name == "month" && count > 2 {
                    " number:textual=\"true\""
                } else {
                    ""
                }
            );
        }
        self.automatic.named(
            "AN",
            "number:date-style",
            &format!(">{inner}</number:date-style>"),
        )
    }

    fn image(&mut self, run: &Run) {
        let Some(image) = usize::try_from(run.item)
            .ok()
            .and_then(|at| self.text.images.get(at))
        else {
            return;
        };
        let name = picture_name(run.item as usize, &image.content_type);
        let (anchor, properties) = match run.format.get("wrap").map(String::as_str) {
            Some(side) => (
                "paragraph",
                format!(" style:wrap=\"parallel\" style:number-wrapped-paragraphs=\"no-limit\" style:horizontal-pos=\"{side}\" style:horizontal-rel=\"paragraph\" style:vertical-pos=\"top\" style:vertical-rel=\"paragraph\" fo:margin-left=\"9pt\" fo:margin-right=\"9pt\""),
            ),
            None => ("as-char", " style:vertical-pos=\"top\" style:vertical-rel=\"baseline\"".to_owned()),
        };
        let style = self.automatic.style(
            "AG",
            "graphic",
            &format!("><style:graphic-properties{properties}/></style:style>"),
        );
        let shown = |v: f64| if v > 0.0 { pt(v) } else { "72pt".to_owned() };
        let alt = if run.alt.is_empty() {
            String::new()
        } else {
            format!("<svg:desc>{}</svg:desc>", escape_text(&clean(&run.alt)))
        };
        let _ = write!(
            self.out,
            "<draw:frame draw:style-name=\"{style}\" text:anchor-type=\"{anchor}\" svg:width=\"{}\" svg:height=\"{}\"><draw:image xlink:href=\"{name}\" xlink:type=\"simple\" xlink:show=\"embed\" xlink:actuate=\"onLoad\"/>{alt}</draw:frame>",
            shown(run.width),
            shown(run.height)
        );
    }

    fn kept(&mut self, item: i64) -> Option<String> {
        let at = usize::try_from(item).ok()?;
        let kept = self.text.kept.get(at).filter(|k| k.format == "odt")?;
        let mut tree = raw::parse(kept.xml.as_bytes()).ok()?;
        let wrapped = format!("<k>{}</k>", kept.styles);
        let mut styles = raw::parse(wrapped.as_bytes()).ok()?;
        let names: Vec<String> = styles
            .root
            .children
            .iter()
            .filter_map(|s| s.attr("style:name").map(str::to_owned))
            .collect();
        let renamed = |value: &str| {
            names
                .iter()
                .any(|n| n == value)
                .then(|| format!("K{}{value}", at + 1))
        };
        tree.root.rewrite(&mut |_, name, value| {
            if name.local.ends_with("-name") && name.short != "text:name" {
                return renamed(value);
            }
            if name.short == "xlink:href" && !value.starts_with('#') && !value.contains(':') {
                return Some(format!("./{}", kept_name(at, value)));
            }
            None
        });
        if !self.kept_done.contains(&at) {
            self.kept_done.push(at);
            styles.root.rewrite(&mut |_, name, value| {
                if name.local.ends_with("-name") || name.short == "style:name" {
                    return renamed(value);
                }
                None
            });
            for style in styles.root.children.iter().filter(|s| !s.is_text()) {
                self.automatic.out.push_str(&style.render(&styles.scope));
            }
        }
        Some(tree.root.render(&tree.scope))
    }

    /// An empty paragraph that only begins the page that is waiting.
    fn settle(&mut self) {
        if self.page.is_some() {
            let own = self.name("between");
            let style = self.paragraph_style(&own, &Format::new(), "");
            let _ = write!(self.out, "<text:p text:style-name=\"{style}\"/>");
        }
    }

    fn paragraph(&mut self, block: &Block) -> Result<(), Error> {
        let heading = block.kind == "heading";
        let named = if heading && block.style.is_empty() {
            self.name(&format!("heading-{}", block.level.clamp(1, 9)))
        } else {
            block.style.clone()
        };
        let mut format = block.format.clone();
        if block.kind == "equation" {
            format
                .entry("align".into())
                .or_insert_with(|| "center".into());
        }
        let style = self.paragraph_style(&named, &format, "");
        let style = if style.is_empty() {
            style
        } else {
            format!(" text:style-name=\"{style}\"")
        };
        let tag = if heading { "h" } else { "p" };
        let level = if heading {
            format!(" text:outline-level=\"{}\"", block.level.clamp(1, 9))
        } else {
            String::new()
        };
        let _ = write!(self.out, "<text:{tag}{style}{level}>");
        self.runs(&block.runs)?;
        if !block.inserted.is_empty() && block.list.is_empty() {
            let id = self.region(&block.inserted, None);
            let _ = write!(
                self.out,
                "<text:change-start text:change-id=\"{id}\"/></text:{tag}><text:change-end text:change-id=\"{id}\"/>"
            );
        } else {
            let _ = write!(self.out, "</text:{tag}>");
        }
        Ok(())
    }

    fn block(&mut self, block: &Block) -> Result<(), Error> {
        match block.kind.as_str() {
            "table" => self.table(block)?,
            "page-break" => {
                let style = self.paragraph_style("", &Format::new(), " fo:break-after=\"page\"");
                let _ = write!(self.out, "<text:p text:style-name=\"{style}\"/>");
            }
            "contents" => {
                self.settle();
                self.contents(block)?;
            }
            "kept" => {
                self.settle();
                let whole = block
                    .runs
                    .first()
                    .and_then(|r| self.text.kept.get(usize::try_from(r.item).ok()?))
                    .is_some_and(|k| k.format == "odt" && block_level(&k.xml));
                match block.runs.first().filter(|_| whole) {
                    Some(run) => {
                        self.at += block.runs.len();
                        if let Some(xml) = self.kept(run.item) {
                            self.out.push_str(&xml);
                        }
                    }
                    None => self.paragraph(block)?,
                }
            }
            _ => {
                self.paragraph(block)?;
                for caption in &block.blocks {
                    let mut caption = caption.clone();
                    if caption.style.is_empty() {
                        caption.style = self.name("caption");
                    }
                    self.block(&caption)?;
                }
            }
        }
        Ok(())
    }

    fn contents(&mut self, block: &Block) -> Result<(), Error> {
        let level = block
            .format
            .get("levels")
            .and_then(|l| l.rsplit('-').next()?.parse::<usize>().ok())
            .unwrap_or(3)
            .clamp(1, 9);
        let title: String = block.runs.iter().map(|r| r.text.as_str()).collect();
        self.tables += 1;
        let name = format!("Contents{}", self.tables);
        let _ = write!(
            self.out,
            "<text:table-of-content text:name=\"{name}\" text:protected=\"true\"><text:table-of-content-source text:outline-level=\"{level}\"><text:index-title-template>{}</text:index-title-template>",
            escape_text(&clean(&title))
        );
        for at in 1..=level {
            let style = self
                .text
                .styles
                .iter()
                .find(|s| s.role == format!("contents-{at}"))
                .map(|s| encoded(&s.id));
            let style = style.unwrap_or_else(|| self.name(&format!("contents-{at}")));
            let _ = write!(
                self.out,
                "<text:table-of-content-entry-template text:outline-level=\"{at}\" text:style-name=\"{style}\"><text:index-entry-text/><text:index-entry-tab-stop style:type=\"right\" style:leader-char=\".\"/><text:index-entry-page-number/></text:table-of-content-entry-template>"
            );
        }
        self.out
            .push_str("</text:table-of-content-source><text:index-body>");
        if !block.runs.is_empty() {
            let _ = write!(self.out, "<text:index-title text:name=\"{name}_Head\">");
            let mut title = Block::paragraph(block.runs.clone());
            title.style = if block.style.is_empty() {
                self.name("contents-title")
            } else {
                block.style.clone()
            };
            self.paragraph(&title)?;
            self.out.push_str("</text:index-title>");
        }
        for entry in &block.blocks {
            let mut entry = entry.clone();
            if entry.style.is_empty() {
                entry.style = self.name(&format!("contents-{}", entry.level.clamp(1, 9)));
            }
            self.paragraph(&entry)?;
        }
        self.out
            .push_str("</text:index-body></text:table-of-content>");
        Ok(())
    }

    fn table(&mut self, block: &Block) -> Result<(), Error> {
        self.tables += 1;
        let named = if block.style.is_empty() {
            String::new()
        } else {
            format!(" style:parent-style-name=\"{}\"", encoded(&block.style))
        };
        let page = self.page.take();
        let mut properties = String::new();
        let total: f64 = block.columns.iter().sum();
        if total > 0.0 {
            let _ = write!(properties, " style:width=\"{}\"", pt(total));
        }
        match block.format.get("align").map(String::as_str) {
            Some("center") => properties.push_str(" table:align=\"center\""),
            Some("end") => properties.push_str(" table:align=\"right\""),
            _ if total > 0.0 => properties.push_str(" table:align=\"left\""),
            _ => {}
        }
        if let Some(indent) = number(&block.format, "indent_left") {
            let _ = write!(properties, " fo:margin-left=\"{}\"", pt(indent));
            if total <= 0.0 && !block.format.contains_key("align") {
                properties.push_str(" table:align=\"left\"");
            }
        }
        if let Some(share) = block.format.get("width") {
            let _ = write!(properties, " style:rel-width=\"{}\"", attribute(share));
        }
        let mut open = String::new();
        if let Some(page) = &page {
            properties.push_str(&page.number());
            let _ = write!(open, " style:master-page-name=\"{}\"", page.master);
        }
        let style = self.automatic.style(
            "AA",
            "table",
            &format!("{named}{open}><style:table-properties{properties}/></style:style>"),
        );
        let _ = write!(
            self.out,
            "<table:table table:name=\"Table{}\" table:style-name=\"{style}\">",
            self.tables
        );
        let count = columns(block).max(block.columns.len()).max(1);
        if count > 1000 {
            return Err(Error::limit("table columns"));
        }
        for at in 0..count {
            match block.columns.get(at).filter(|w| **w > 0.0) {
                Some(width) => {
                    let style = self.automatic.style(
                        "AC",
                        "table-column",
                        &format!("><style:table-column-properties style:column-width=\"{}\"/></style:style>", pt(*width)),
                    );
                    let _ = write!(
                        self.out,
                        "<table:table-column table:style-name=\"{style}\"/>"
                    );
                }
                None => self.out.push_str("<table:table-column/>"),
            }
        }
        let mut above: Vec<usize> = vec![0; count];
        let is_header = |at: usize| {
            block
                .rows
                .get(at)
                .is_some_and(|r| r.format.get("header").is_some_and(|h| h == "true"))
        };
        for (at, row) in block.rows.iter().enumerate() {
            if is_header(at) && (at == 0 || !is_header(at - 1)) {
                self.out.push_str("<table:table-header-rows>");
            }
            let mut properties = String::new();
            if let Some(height) = row.format.get("height") {
                let name = if height.starts_with('>') {
                    "min-row-height"
                } else {
                    "row-height"
                };
                if let Ok(points) = height.trim_start_matches(['>', '=']).parse::<f64>() {
                    let _ = write!(properties, " style:{name}=\"{}\"", pt(points));
                }
            }
            if row.format.get("keep_together").is_some_and(|k| k == "true") {
                properties.push_str(" fo:keep-together=\"always\"");
            }
            if properties.is_empty() {
                self.out.push_str("<table:table-row>");
            } else {
                let style = self.automatic.style(
                    "AR",
                    "table-row",
                    &format!("><style:table-row-properties{properties}/></style:style>"),
                );
                let _ = write!(self.out, "<table:table-row table:style-name=\"{style}\">");
            }
            let mut column = 0;
            let mut cells = row.cells.iter();
            loop {
                while column < count && above[column] > 0 {
                    self.out.push_str("<table:covered-table-cell/>");
                    above[column] -= 1;
                    column += 1;
                }
                let Some(cell) = cells.next() else {
                    match (column..count).find(|at| above[*at] > 0) {
                        Some(next) => {
                            column = next;
                            continue;
                        }
                        None => break,
                    }
                };
                self.cell(cell, &block.format)?;
                let wide = cell.column_span.max(1);
                for _ in 1..wide {
                    self.out.push_str("<table:covered-table-cell/>");
                }
                for left in above.iter_mut().skip(column).take(wide) {
                    *left = cell.row_span.max(1) - 1;
                }
                column += wide;
            }
            if row.cells.is_empty() && !self.out.ends_with("cell/>") {
                self.out.push_str("<table:covered-table-cell/>");
            }
            self.out.push_str("</table:table-row>");
            if is_header(at) && !is_header(at + 1) {
                self.out.push_str("</table:table-header-rows>");
            }
        }
        if block.rows.is_empty() {
            self.out
                .push_str("<table:table-row><table:covered-table-cell/></table:table-row>");
        }
        self.out.push_str("</table:table>");
        Ok(())
    }

    fn cell(&mut self, cell: &Cell, table: &Format) -> Result<(), Error> {
        let mut properties = String::new();
        if let Some(color) = cell.format.get("background") {
            let _ = write!(properties, " fo:background-color=\"{}\"", attribute(color));
        }
        match cell.format.get("align").map(String::as_str) {
            Some("middle") => properties.push_str(" style:vertical-align=\"middle\""),
            Some("bottom") => properties.push_str(" style:vertical-align=\"bottom\""),
            _ => {}
        }
        let get = |key: &str| cell.format.get(key).or_else(|| table.get(key));
        let mut lined = false;
        match get("borders").map(String::as_str) {
            Some("none") => properties.push_str(" fo:border=\"none\""),
            Some(_) => {
                lined = true;
                properties.push_str(" fo:border=\"0.5pt solid #000000\"");
            }
            None => {
                for side in SIDES {
                    if let Some(value) = cell.format.get(&format!("border_{side}")) {
                        lined |= value != "none";
                        line_attributes(&mut properties, side, value);
                    }
                }
            }
        }
        let mut stands = false;
        for side in SIDES {
            let padding = get(&format!("padding_{side}")).and_then(|v| v.parse::<f64>().ok());
            if let Some(padding) = padding {
                stands = true;
                let _ = write!(properties, " fo:padding-{side}=\"{}\"", pt(padding));
            }
        }
        if (lined || cell.format.contains_key("background")) && !stands {
            properties.push_str(" fo:padding=\"3pt\"");
        }
        self.out.push_str("<table:table-cell");
        if !properties.is_empty() {
            let style = self.automatic.style(
                "AE",
                "table-cell",
                &format!("><style:table-cell-properties{properties}/></style:style>"),
            );
            let _ = write!(self.out, " table:style-name=\"{style}\"");
        }
        if cell.column_span > 1 || cell.row_span > 1 {
            let _ = write!(
                self.out,
                " table:number-columns-spanned=\"{}\" table:number-rows-spanned=\"{}\"",
                cell.column_span.max(1),
                cell.row_span.max(1)
            );
        }
        self.out.push_str(" office:value-type=\"string\">");
        self.blocks(&cell.blocks, &[])?;
        if cell.blocks.is_empty() {
            self.out.push_str("<text:p/>");
        }
        self.out.push_str("</table:table-cell>");
        Ok(())
    }

    /// The items of one list that stand together, in nested `text:list`s.
    fn list(&mut self, items: &[Block]) -> Result<(), Error> {
        let first = &items[0];
        let checked = first.checked;
        let name = list_name(&first.list, checked);
        self.list_count += 1;
        let id = format!("list{}", self.list_count);
        let goes_on = self
            .lists
            .insert(name.clone(), id.clone())
            .map_or(String::new(), |before| {
                format!(" text:continue-list=\"{before}\"")
            });
        let _ = write!(
            self.out,
            "<text:list xml:id=\"{id}\"{goes_on} text:style-name=\"{name}\">"
        );
        // How many lists are open, and whether each has an item open.
        let mut open: Vec<bool> = vec![false];
        for item in items {
            let level = item.list_level.clamp(1, 9);
            let new = item.kind != "paragraph";
            while open.len() > level {
                if open.pop() == Some(true) {
                    self.out.push_str("</text:list-item>");
                }
                self.out.push_str("</text:list>");
            }
            while open.len() < level {
                if open.last() == Some(&false) {
                    self.out.push_str("<text:list-item>");
                    if let Some(last) = open.last_mut() {
                        *last = true;
                    }
                }
                self.out.push_str("<text:list>");
                open.push(false);
            }
            let start = if item.restart >= 0 {
                format!(" text:start-value=\"{}\"", item.restart)
            } else {
                String::new()
            };
            match (new, open.last().copied()) {
                (true, Some(was)) => {
                    if was {
                        self.out.push_str("</text:list-item>");
                    }
                    let _ = write!(self.out, "<text:list-item{start}>");
                    if let Some(last) = open.last_mut() {
                        *last = true;
                    }
                }
                (false, Some(false)) => {
                    self.out.push_str("<text:list-header>");
                    self.paragraph(item)?;
                    self.out.push_str("</text:list-header>");
                    continue;
                }
                _ => {}
            }
            self.paragraph(item)?;
        }
        while let Some(was) = open.pop() {
            if was {
                self.out.push_str("</text:list-item>");
            }
            self.out.push_str("</text:list>");
        }
        Ok(())
    }

    fn blocks(&mut self, blocks: &[Block], sections: &[Page]) -> Result<(), Error> {
        let mut at = 0;
        let mut section = 0;
        let mut open = false;
        while at < blocks.len() {
            let block = &blocks[at];
            if block.kind == "section-break" {
                // A page nothing has begun yet still has to be there.
                if at == 0 && self.page.is_none() {
                    self.page = sections.first().cloned();
                }
                if self.page.is_some() {
                    self.settle();
                }
                if open {
                    self.out.push_str("</text:section>");
                    open = false;
                }
                section += 1;
                if let Some(page) = sections.get(section) {
                    if page.master.is_empty() {
                        let style = self.columns(&self.text.sections[section].clone());
                        let _ = write!(self.out, "<text:section text:style-name=\"{style}\" text:name=\"Section{section}\">");
                        open = true;
                    } else {
                        self.page = Some(page.clone());
                    }
                }
                at += 1;
                continue;
            }
            if !block.list.is_empty()
                && matches!(block.kind.as_str(), "list-item" | "heading" | "paragraph")
            {
                let from = at;
                while at < blocks.len()
                    && blocks[at].list == block.list
                    && (blocks[at].checked == block.checked || blocks[at].kind == "paragraph")
                    && matches!(
                        blocks[at].kind.as_str(),
                        "list-item" | "heading" | "paragraph"
                    )
                {
                    at += 1;
                }
                self.list(&blocks[from..at])?;
                continue;
            }
            at += 1;
            self.block(block)?;
        }
        if self.page.is_some() {
            self.settle();
        }
        if open {
            self.out.push_str("</text:section>");
        }
        Ok(())
    }

    fn columns(&mut self, section: &Section) -> String {
        self.automatic.style(
            "AS",
            "section",
            &format!(
                "><style:section-properties text:dont-balance-text-columns=\"false\">{}</style:section-properties></style:style>",
                columns_xml(section)
            ),
        )
    }
}

/// The equation with its parts in one row, as LibreOffice needs them.
fn in_a_row(math: &str) -> String {
    let inside = math.find('>').zip(math.rfind("</"));
    match inside {
        Some((from, to)) if from < to => format!(
            "{}<mrow>{}</mrow>{}",
            &math[..=from],
            &math[from + 1..to],
            &math[to..]
        ),
        _ => math.to_owned(),
    }
}

/// Whether a kept piece's XML may stand between paragraphs.
fn block_level(xml: &str) -> bool {
    let name = xml
        .trim_start_matches('<')
        .split([' ', '>', '/'])
        .next()
        .unwrap_or("");
    name.starts_with("text:") && (name.ends_with("-index") || name == "text:bibliography")
}

fn columns_xml(section: &Section) -> String {
    format!(
        "<style:columns fo:column-count=\"{}\" fo:column-gap=\"{}\"/>",
        section.columns.max(1),
        pt(if section.columns > 1 {
            section.column_gap
        } else {
            0.0
        })
    )
}

fn comment_name(id: &str) -> String {
    format!("c{}", attribute(id))
}

pub(crate) fn sequence(target: &str) -> Option<&str> {
    let mut words = target.strip_prefix("=SEQ ")?.split_whitespace();
    let name = words.next()?;
    (words.collect::<Vec<_>>() == ["\\*", "ARABIC"]).then_some(name)
}

fn picture_name(at: usize, content_type: &str) -> String {
    format!("Pictures/image{}.{}", at + 1, extension(content_type))
}

fn kept_name(at: usize, name: &str) -> String {
    format!("Kept{}{name}", at + 1)
}

fn display_name(role: &str) -> Option<String> {
    if let Some(level) = heading_role(role) {
        return Some(format!("Heading {level}"));
    }
    if role != "contents-title" {
        if let Some(level) = role.strip_prefix("contents-") {
            return Some(format!("Contents {level}"));
        }
    }
    Some(
        match role {
            "title" => "Title",
            "subtitle" => "Subtitle",
            "quote" => "Quotations",
            "caption" => "Caption",
            "code" => "Preformatted Text",
            "list" => "List Paragraph",
            "body" => "Standard",
            "contents-title" => "Contents Heading",
            _ => return None,
        }
        .to_owned(),
    )
}

fn style_xml(style: &Style) -> String {
    let family = match style.kind.as_str() {
        "character" => "text",
        "table" => "table",
        _ => "paragraph",
    };
    let shown = if family == "text" && style.role == "code" {
        "Source Text".to_owned()
    } else {
        display_name(&style.role).unwrap_or_else(|| style.name.clone())
    };
    let mut out = format!(
        "<style:style style:name=\"{}\" style:display-name=\"{}\" style:family=\"{family}\"",
        encoded(&style.id),
        attribute(&shown)
    );
    if !style.based_on.is_empty() {
        let _ = write!(
            out,
            " style:parent-style-name=\"{}\"",
            encoded(&style.based_on)
        );
    }
    if !style.next.is_empty() && family == "paragraph" {
        let _ = write!(out, " style:next-style-name=\"{}\"", encoded(&style.next));
    }
    let outline = crate::text::outline(style);
    if let Some(level) = outline {
        let _ = write!(
            out,
            " style:default-outline-level=\"{}\"",
            level.clamp(1, 9)
        );
    }
    out.push('>');
    if family == "table" {
        match style.format.get("align").map(String::as_str) {
            Some("center") => out.push_str("<style:table-properties table:align=\"center\"/>"),
            Some("end") => out.push_str("<style:table-properties table:align=\"right\"/>"),
            _ => {}
        }
    } else {
        out.push_str(&both_properties(&style.format, family == "paragraph"));
    }
    out.push_str("</style:style>");
    out
}

fn both_properties(format: &Format, paragraph: bool) -> String {
    let mut out = String::new();
    if paragraph {
        let kept: Format = format
            .iter()
            .filter(|(k, _)| is_paragraph_key(k))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let inner = paragraph_properties(&kept);
        out.push_str(&paragraph_element(&inner, &tab_stops(&kept)));
    }
    let inner = text_properties(format);
    if !inner.is_empty() {
        let _ = write!(out, "<style:text-properties{inner}/>");
    }
    out
}

fn list_xml(id: &str, levels: &[Level], checked: bool) -> String {
    let mut out = format!(
        "<text:list-style style:name=\"{}\">",
        list_name(id, checked)
    );
    for (at, level) in levels.iter().enumerate().take(9) {
        let place = format!(
            "<style:list-level-properties text:list-level-position-and-space-mode=\"label-alignment\"><style:list-level-label-alignment text:label-followed-by=\"listtab\" fo:text-indent=\"{}\" fo:margin-left=\"{}\"/></style:list-level-properties>",
            pt(-level.hanging),
            pt(level.indent)
        );
        if level.kind == "number" {
            let format = match level.format.as_str() {
                "lower-letter" => "a",
                "upper-letter" => "A",
                "lower-roman" => "i",
                "upper-roman" => "I",
                "none" => "",
                _ => "1",
            };
            let shape = pieces(level);
            let mut own = String::new();
            // Where the plain attributes cannot say it, the way LibreOffice says it.
            let last =
                level.text.matches('%').count() > 0 && level.text.contains(&format!("%{}", at + 1));
            let plain = shape.as_ref().is_some_and(|(_, shown, _)| {
                if format.is_empty() {
                    *shown == 0
                } else {
                    *shown > 0 && last
                }
            });
            if !plain {
                let mut said = String::new();
                let mut chars = level.text.chars().peekable();
                while let Some(c) = chars.next() {
                    said.push(c);
                    if c == '%' {
                        if let Some(digit) = chars.next_if(char::is_ascii_digit) {
                            said.push(digit);
                            said.push('%');
                        }
                    }
                }
                own = format!(" loext:num-list-format=\"{}\"", attribute(&said));
            }
            let (prefix, shown, suffix) = shape.unwrap_or_default();
            let _ = write!(
                out,
                "<text:list-level-style-number text:level=\"{}\"{own} style:num-prefix=\"{}\" style:num-suffix=\"{}\" style:num-format=\"{format}\"{} text:start-value=\"{}\">{place}</text:list-level-style-number>",
                at + 1,
                attribute(&prefix),
                attribute(&suffix),
                if shown > 1 {
                    format!(" text:display-levels=\"{}\"", shown.min(at + 1))
                } else {
                    String::new()
                },
                level.start.max(0)
            );
        } else {
            let sign = match (level.kind.as_str(), checked) {
                ("check", true) => "☑",
                ("check", false) => "☐",
                _ => &level.text,
            };
            let _ = write!(
                out,
                "<text:list-level-style-bullet text:level=\"{}\" text:bullet-char=\"{}\">{place}</text:list-level-style-bullet>",
                at + 1,
                attribute(sign)
            );
        }
    }
    out.push_str("</text:list-style>");
    out
}

/// Whether a section goes on on the same page as the one before, as far as pages can say.
pub(crate) fn goes_on(before: &Section, section: &Section) -> bool {
    let mut other = section.clone();
    other.start.clone_from(&before.start);
    other.columns = before.columns;
    other.column_gap = before.column_gap;
    other.page_start = before.page_start;
    section.start == "continuous" && section.page_start < 0 && other == *before
}

/// The header and footer zones a master page has to have.
pub(crate) fn zones(section: &Section) -> [bool; 6] {
    let mut has = [false; 6];
    for (at, (_, blocks)) in section.zones().into_iter().enumerate() {
        has[at] = !blocks.is_empty();
    }
    for side in 0..2 {
        let any = has[side] || has[side + 2] || has[side + 4];
        has[side] |= any;
        has[side + 2] |= any && section.first_page_different;
        has[side + 4] |= any && section.even_pages_different;
    }
    has
}

fn layout_xml(name: &str, section: &Section) -> String {
    let has = zones(section);
    let top = if has[0] {
        section.header_distance.min(section.margin_top)
    } else {
        section.margin_top
    };
    let bottom = if has[1] {
        section.footer_distance.min(section.margin_bottom)
    } else {
        section.margin_bottom
    };
    let mut out = format!(
        "<style:page-layout style:name=\"{name}\"><style:page-layout-properties fo:page-width=\"{}\" fo:page-height=\"{}\" style:print-orientation=\"{}\" fo:margin-top=\"{}\" fo:margin-bottom=\"{}\" fo:margin-left=\"{}\" fo:margin-right=\"{}\">",
        pt(section.width),
        pt(section.height),
        if section.orientation == "landscape" { "landscape" } else { "portrait" },
        pt(top),
        pt(bottom),
        pt(section.margin_left),
        pt(section.margin_right)
    );
    if section.columns > 1 {
        out.push_str(&columns_xml(section));
    }
    out.push_str("</style:page-layout-properties>");
    for (on, tag, room, gap) in [
        (has[0], "header", section.margin_top - top, "bottom"),
        (has[1], "footer", section.margin_bottom - bottom, "top"),
    ] {
        if on {
            let _ = write!(
                out,
                "<style:{tag}-style><style:header-footer-properties fo:min-height=\"{}\" fo:margin-{gap}=\"0pt\"/></style:{tag}-style>",
                pt(room)
            );
        }
    }
    out.push_str("</style:page-layout>");
    out
}

pub(crate) fn write(text: &OfficeText) -> Result<Vec<(String, Vec<u8>)>, Error> {
    let mut own = text.clone();
    crate::looks::flatten_tables(&mut own);
    crate::looks::shift_tabs(&mut own, -1.0);
    let text = &own;
    let mut writing = Writing {
        text,
        out: String::new(),
        automatic: Automatic::default(),
        bookmarks: Ranges::default(),
        comments: Ranges::default(),
        at: 0,
        made: BTreeMap::new(),
        page: None,
        lists: HashMap::new(),
        list_count: 0,
        regions: String::new(),
        region_count: 0,
        objects: Vec::new(),
        sequences: Vec::new(),
        tables: 0,
        kept_done: Vec::new(),
    };
    let mut pages: Vec<Page> = Vec::new();
    let mut layouts = String::new();
    let mut masters = String::new();
    // The page whose section goes on.
    let mut base = 0;
    for (at, section) in text.sections.iter().enumerate() {
        if at > 0 && goes_on(&text.sections[base], section) {
            pages.push(Page {
                master: String::new(),
                number: -1,
            });
            continue;
        }
        base = at;
        let master = if at == 0 {
            "Standard".to_owned()
        } else {
            format!("Page{}", at + 1)
        };
        let layout = format!("Layout{}", at + 1);
        layouts.push_str(&layout_xml(&layout, section));
        let _ = write!(
            masters,
            "<style:master-page style:name=\"{master}\" style:page-layout-name=\"{layout}\">"
        );
        let has = zones(section);
        let zone = section.zones();
        for (slot, tag) in [
            (0, "header"),
            (4, "header-left"),
            (2, "header-first"),
            (1, "footer"),
            (5, "footer-left"),
            (3, "footer-first"),
        ] {
            if !has[slot] {
                continue;
            }
            writing.story(zone[slot].1)?;
            let mut inner = std::mem::take(&mut writing.out);
            if inner.is_empty() {
                inner = "<text:p/>".into();
            }
            let _ = write!(masters, "<style:{tag}>{inner}</style:{tag}>");
        }
        masters.push_str("</style:master-page>");
        pages.push(Page {
            master,
            number: section.page_start,
        });
    }
    let lists: String = text
        .lists
        .iter()
        .flat_map(|l| {
            let check = l.levels.iter().any(|v| v.kind == "check");
            let mut both = vec![list_xml(&l.id, &l.levels, false)];
            if check {
                both.push(list_xml(&l.id, &l.levels, true));
            }
            both
        })
        .collect();
    // The headers' automatic styles are in the styles' own file.
    let header_styles = std::mem::take(&mut writing.automatic);
    writing.regions.clear();
    writing.lists.clear();

    writing.bookmarks = Ranges::of(&text.blocks, |r| &r.bookmarks);
    writing.comments = Ranges::of(&text.blocks, |r| &r.comments);
    writing.at = 0;
    if text.sections.first().is_some_and(|s| s.page_start >= 0) {
        writing.page = pages.first().cloned();
    }
    writing.blocks(&text.blocks, &pages)?;
    let body = std::mem::take(&mut writing.out);

    let mut content = format!("{HEAD}<office:document-content{NAMES}><office:automatic-styles>");
    content.push_str(&writing.automatic.out);
    content.push_str("</office:automatic-styles><office:body><office:text>");
    if !writing.regions.is_empty() {
        let _ = write!(
            content,
            "<text:tracked-changes>{}</text:tracked-changes>",
            writing.regions
        );
    }
    if !writing.sequences.is_empty() {
        content.push_str("<text:sequence-decls>");
        for name in &writing.sequences {
            let _ = write!(
                content,
                "<text:sequence-decl text:display-outline-level=\"0\" text:name=\"{}\"/>",
                attribute(name)
            );
        }
        content.push_str("</text:sequence-decls>");
    }
    content.push_str(&body);
    content.push_str("</office:text></office:body></office:document-content>");

    let mut styles = format!("{HEAD}<office:document-styles{NAMES}><office:styles>");
    let _ = write!(
        styles,
        "<style:default-style style:family=\"paragraph\">{}</style:default-style>",
        both_properties(&text.defaults, true)
    );
    for style in &text.styles {
        styles.push_str(&style_xml(style));
    }
    for made in writing.made.values() {
        styles.push_str(made);
    }
    styles.push_str(&lists);
    for (class, format, more) in [
        (
            "footnote",
            "1",
            " text:footnotes-position=\"page\" text:start-numbering-at=\"document\"",
        ),
        ("endnote", "i", ""),
    ] {
        if text.notes.iter().any(|n| n.kind == class) {
            let _ = write!(
                styles,
                "<text:notes-configuration text:note-class=\"{class}\" style:num-suffix=\" \" style:num-format=\"{format}\" text:start-value=\"0\"{more}/>"
            );
        }
    }
    let _ = write!(
        styles,
        "</office:styles><office:automatic-styles>{layouts}{}</office:automatic-styles><office:master-styles>{masters}</office:master-styles></office:document-styles>",
        header_styles.out
    );

    let mut manifest: Vec<(String, String)> = Vec::new();
    let mut parts: Vec<(String, Vec<u8>)> = vec![(
        "mimetype".into(),
        b"application/vnd.oasis.opendocument.text".to_vec(),
    )];
    let mut add = |name: String, kind: &str, data: Vec<u8>| {
        manifest.push((name.clone(), kind.to_owned()));
        if !name.ends_with('/') {
            parts.push((name, data));
        }
    };
    add("content.xml".into(), "text/xml", content.into_bytes());
    add("styles.xml".into(), "text/xml", styles.into_bytes());
    add("meta.xml".into(), "text/xml", meta(text).into_bytes());
    for (at, image) in text.images.iter().enumerate() {
        add(
            picture_name(at, &image.content_type),
            &image.content_type,
            image.data.clone(),
        );
    }
    for (name, data) in std::mem::take(&mut writing.objects) {
        add(
            format!("{name}/"),
            "application/vnd.oasis.opendocument.formula",
            Vec::new(),
        );
        add(format!("{name}/content.xml"), "text/xml", data);
    }
    for (at, kept) in text.kept.iter().enumerate() {
        if kept.format == "odt" {
            for part in &kept.parts {
                add(
                    kept_name(at, &part.name),
                    &part.content_type,
                    part.data.clone(),
                );
            }
        }
    }
    let mut out = format!("{HEAD}<manifest:manifest xmlns:manifest=\"urn:oasis:names:tc:opendocument:xmlns:manifest:1.0\" manifest:version=\"1.4\"><manifest:file-entry manifest:full-path=\"/\" manifest:version=\"1.4\" manifest:media-type=\"application/vnd.oasis.opendocument.text\"/>");
    for (name, kind) in &manifest {
        let _ = write!(
            out,
            "<manifest:file-entry manifest:full-path=\"{}\" manifest:media-type=\"{}\"/>",
            attribute(name),
            attribute(kind)
        );
    }
    out.push_str("</manifest:manifest>");
    parts.push(("META-INF/manifest.xml".into(), out.into_bytes()));
    Ok(parts)
}

fn meta(text: &OfficeText) -> String {
    let mut out = format!("{HEAD}<office:document-meta{NAMES}><office:meta>");
    for (name, value) in &text.properties {
        let value = clean(value);
        if name == "keywords" {
            for word in value.split(", ").filter(|w| !w.is_empty()) {
                let _ = write!(out, "<meta:keyword>{}</meta:keyword>", escape_text(word));
            }
            continue;
        }
        let tag = match name.as_str() {
            "title" => "dc:title",
            "subject" => "dc:subject",
            "description" => "dc:description",
            "creator" => "meta:initial-creator",
            "last_modified_by" => "dc:creator",
            "created" => "meta:creation-date",
            "modified" => "dc:date",
            "language" => "dc:language",
            "application" => "meta:generator",
            "category" | "company" => {
                let _ = write!(
                    out,
                    "<meta:user-defined meta:name=\"{name}\">{}</meta:user-defined>",
                    escape_text(&value)
                );
                continue;
            }
            _ => continue,
        };
        let _ = write!(out, "<{tag}>{}</{tag}>", escape_text(&value));
    }
    out.push_str("</office:meta></office:document-meta>");
    out
}
