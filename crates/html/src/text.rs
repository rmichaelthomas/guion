//! A page as plain text: the HTML Standard's `innerText` rules (required line breaks, `<br>`, tabs between
//! cells, preserved white space in `<pre>`), with what a browser's "copy" adds (a blank line around headings,
//! lists, tables and quotations) and list markers.

use crate::dom::{Document, Kind, Namespace, Node};

#[derive(Clone, Debug)]
pub struct Options {
    /// Writes a link as `text (url)`.
    pub links: bool,
    /// Writes an image's `alt` text.
    pub images: bool,
    /// The marker of an unordered list item; `""` for none.
    pub bullet: String,
    /// The mark put before each line of a `blockquote`, once per level; `""` for none.
    pub quote: String,
}

impl Default for Options {
    fn default() -> Self {
        Options {
            links: false,
            images: true,
            bullet: "• ".to_owned(),
            quote: String::new(),
        }
    }
}

#[derive(Default)]
struct Writer {
    out: String,
    /// The line breaks required before the next text.
    breaks: usize,
    space: bool,
    tabs: usize,
    marker: Option<String>,
    quote: usize,
    mark: String,
}

impl Writer {
    fn require(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        // The first block of a list item stays on the marker's line.
        let count = if self.marker.is_some() {
            count.min(1)
        } else {
            count
        };
        self.breaks = self.breaks.max(count);
        self.space = false;
    }

    fn at_line_start(&self) -> bool {
        self.out.is_empty() || self.out.ends_with('\n')
    }

    fn trim_line(&mut self) {
        while self.out.ends_with([' ', '\t']) {
            self.out.pop();
        }
    }

    /// Writes what is owed before a piece of text.
    fn open(&mut self) {
        if self.breaks > 0 {
            if !self.out.is_empty() {
                self.trim_line();
                let have = self.out.len() - self.out.trim_end_matches('\n').len();
                for _ in have..self.breaks {
                    self.out.push('\n');
                }
            }
            self.breaks = 0;
            self.tabs = 0;
            self.space = false;
        }
        if self.at_line_start() {
            self.tabs = 0;
            self.space = false;
            for _ in 0..self.quote {
                let mark = self.mark.clone();
                self.out.push_str(&mark);
            }
        }
        if self.tabs > 0 {
            for _ in 0..self.tabs {
                self.out.push('\t');
            }
            self.tabs = 0;
            self.space = false;
        }
        if let Some(marker) = self.marker.take() {
            self.out.push_str(&marker);
            self.space = false;
        } else if self.space {
            if !self.out.ends_with([' ', '\t', '\n']) {
                self.out.push(' ');
            }
            self.space = false;
        }
    }

    fn collapsed(&mut self, text: &str) {
        let mut pieces = text.split([' ', '\t', '\n', '\r', '\u{c}']);
        if let Some(first) = pieces.next() {
            self.word(first);
        }
        for piece in pieces {
            self.space = true;
            self.word(piece);
        }
    }

    fn word(&mut self, word: &str) {
        if !word.is_empty() {
            self.open();
            self.out.push_str(word);
        }
    }

    fn preserved(&mut self, text: &str) {
        for (index, line) in text.split('\n').enumerate() {
            if index > 0 {
                self.line_break();
            }
            if !line.is_empty() {
                self.open();
                self.out.push_str(line);
            }
        }
    }

    fn line_break(&mut self) {
        if self.breaks > 0 || self.marker.is_some() {
            self.open();
        }
        self.out.push('\n');
        self.space = false;
        self.tabs = 0;
    }
}

struct List {
    /// The next number of an ordered list.
    next: Option<i64>,
    step: i64,
}

fn style_declares(style: &str, property: &str, values: &[&str]) -> bool {
    style.split(';').any(|declaration| {
        declaration.split_once(':').is_some_and(|(name, value)| {
            let value = value.trim().trim_end_matches("!important").trim();
            name.trim().eq_ignore_ascii_case(property)
                && values.iter().any(|v| value.eq_ignore_ascii_case(v))
        })
    })
}

fn hidden(node: &Node) -> bool {
    if node.namespace == Namespace::Svg
        && matches!(
            node.name.as_str(),
            "style" | "script" | "title" | "desc" | "defs" | "metadata"
        )
    {
        return true;
    }
    if node.namespace == Namespace::Html {
        match node.name.as_str() {
            "head" | "script" | "style" | "title" | "template" | "noscript" | "iframe"
            | "noembed" | "noframes" | "datalist" | "canvas" | "video" | "audio" => return true,
            "dialog" if node.attr("open").is_none() => return true,
            "input" => return true,
            _ => {}
        }
    }
    node.attr("hidden").is_some()
        || node.attr("style").is_some_and(|style| {
            style_declares(style, "display", &["none"])
                || style_declares(style, "visibility", &["hidden", "collapse"])
        })
}

fn breaks(name: &str, nested_list: bool) -> usize {
    match name {
        "p" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "blockquote" | "pre" | "listing"
        | "figure" | "dl" | "hr" | "table" | "plaintext" | "xmp" => 2,
        "ul" | "ol" | "menu" | "dir" => {
            if nested_list {
                1
            } else {
                2
            }
        }
        "address" | "article" | "aside" | "body" | "caption" | "center" | "dd" | "details"
        | "dialog" | "div" | "dt" | "fieldset" | "figcaption" | "footer" | "form" | "header"
        | "hgroup" | "legend" | "li" | "main" | "nav" | "optgroup" | "option" | "search"
        | "section" | "summary" | "tr" => 1,
        _ => 0,
    }
}

/// The link to show after a link's text, or `None`.
fn shown_link<'a>(href: &'a str, text: &str) -> Option<&'a str> {
    let href = href.trim();
    let lower = href.to_ascii_lowercase();
    if href.is_empty()
        || href.starts_with('#')
        || lower.starts_with("javascript:")
        || lower.starts_with("data:")
        || lower.starts_with("cid:")
    {
        return None;
    }
    let bare = |s: &str| {
        let s = s.trim().trim_end_matches('/').to_ascii_lowercase();
        ["https://", "http://", "mailto:", "tel:"]
            .iter()
            .find_map(|p| s.strip_prefix(p).map(str::to_owned))
            .unwrap_or(s)
    };
    let text = text.trim();
    if text.is_empty() || bare(text) == bare(href) {
        return None;
    }
    Some(href)
}

enum Step {
    Enter(usize, bool),
    Leave(usize, usize),
}

/// The text of `root` and what is under it.
pub fn to_text(document: &Document, root: usize, options: &Options) -> String {
    let mut writer = Writer {
        mark: options.quote.clone(),
        ..Writer::default()
    };
    let mut lists: Vec<List> = Vec::new();
    let mut rows: Vec<usize> = Vec::new();
    let mut work = vec![Step::Enter(root, false)];
    while let Some(step) = work.pop() {
        match step {
            Step::Enter(id, preserve) => {
                let node = &document.nodes[id];
                match node.kind {
                    Kind::Text => {
                        if preserve {
                            writer.preserved(&node.data);
                        } else {
                            writer.collapsed(&node.data);
                        }
                        continue;
                    }
                    Kind::Document | Kind::Fragment => {
                        work.extend(
                            node.children
                                .iter()
                                .rev()
                                .map(|&c| Step::Enter(c, preserve)),
                        );
                        continue;
                    }
                    Kind::Element => {}
                    Kind::Comment | Kind::Doctype => continue,
                }
                if id != root && hidden(node) {
                    continue;
                }
                let html = node.namespace == Namespace::Html;
                let name = if html { node.name.as_str() } else { "" };
                let mut preserve = preserve
                    || matches!(name, "pre" | "textarea" | "listing" | "plaintext" | "xmp");
                if let Some(style) = node.attr("style") {
                    if style_declares(style, "white-space", &["pre", "pre-wrap", "break-spaces"]) {
                        preserve = true;
                    } else if style_declares(style, "white-space", &["normal", "nowrap"]) {
                        preserve = false;
                    }
                }
                writer.require(breaks(name, !lists.is_empty()));
                match name {
                    "br" => writer.line_break(),
                    "img" if options.images => {
                        if let Some(alt) = node.attr("alt") {
                            writer.collapsed(alt);
                        }
                    }
                    "ul" | "menu" | "dir" => lists.push(List {
                        next: None,
                        step: 1,
                    }),
                    "ol" => {
                        let reversed = node.attr("reversed").is_some();
                        let items = node
                            .children
                            .iter()
                            .filter(|&&c| document.nodes[c].is_html("li"))
                            .count() as i64;
                        let first = node
                            .attr("start")
                            .and_then(|s| s.trim().parse::<i32>().ok())
                            .map_or(if reversed { items } else { 1 }, i64::from);
                        lists.push(List {
                            next: Some(first),
                            step: if reversed { -1 } else { 1 },
                        });
                    }
                    "li" => {
                        let depth = lists.len().saturating_sub(1).min(32);
                        let marker = match lists.last_mut() {
                            Some(List {
                                next: Some(next),
                                step,
                            }) => {
                                if let Some(value) = node
                                    .attr("value")
                                    .and_then(|s| s.trim().parse::<i32>().ok())
                                {
                                    *next = i64::from(value);
                                }
                                let marker = format!("{next}. ");
                                *next = next.saturating_add(*step);
                                marker
                            }
                            _ => options.bullet.clone(),
                        };
                        writer.marker = Some(format!("{}{marker}", "  ".repeat(depth)));
                    }
                    "blockquote" => writer.quote = (writer.quote + 1).min(32),
                    "tr" => rows.push(0),
                    "td" | "th" => {
                        if let Some(cells) = rows.last_mut() {
                            if *cells > 0 && !writer.at_line_start() && writer.breaks == 0 {
                                writer.tabs += 1;
                                writer.space = false;
                            }
                            *cells += 1;
                        }
                    }
                    _ => {}
                }
                work.push(Step::Leave(id, writer.out.len()));
                work.extend(
                    node.children
                        .iter()
                        .rev()
                        .map(|&c| Step::Enter(c, preserve)),
                );
            }
            Step::Leave(id, start) => {
                let node = &document.nodes[id];
                let name = if node.namespace == Namespace::Html {
                    node.name.as_str()
                } else {
                    ""
                };
                match name {
                    "a" if options.links => {
                        if let Some(href) = node.attr("href") {
                            if let Some(link) = shown_link(href, &writer.out[start..]) {
                                let shown = format!("({link})");
                                writer.space = true;
                                writer.word(&shown);
                            }
                        }
                    }
                    "ul" | "ol" | "menu" | "dir" => {
                        lists.pop();
                    }
                    "li" => writer.marker = None,
                    "blockquote" => writer.quote = writer.quote.saturating_sub(1),
                    "tr" => {
                        rows.pop();
                        writer.tabs = 0;
                    }
                    _ => {}
                }
                writer.require(breaks(name, !lists.is_empty()));
            }
        }
    }
    writer.trim_line();
    let text = writer.out.trim_end_matches('\n');
    text.trim_start_matches('\n').to_owned()
}
