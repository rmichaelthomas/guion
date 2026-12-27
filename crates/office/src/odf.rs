//! OpenDocument (`.odt`, `.odp`, `.ods`).

use std::collections::HashMap;

use crate::docx::{numbered, picture, NESTING};
use crate::xml::{parse, Node};
use crate::{
    push_run, resolve, Block, Budget, Cell, Change, Comment, Document, Error, Image, Note, Parts,
    Run, Seen, Slide,
};

/// A spreadsheet's repeated cells and rows are written out up to these.
const MAX_REPEATED_COLUMNS: usize = 16_384;
const MAX_REPEATED_ROWS: usize = 65_536;

#[derive(Clone, Default)]
struct Style {
    display: String,
    parent: String,
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    size: Option<f64>,
    font: Option<String>,
    color: Option<String>,
}

#[derive(Clone)]
struct Level {
    bullet: Option<String>,
    format: String,
    prefix: String,
    suffix: String,
    start: i64,
    /// How many levels the marker shows.
    shown: usize,
}

#[derive(Clone, Default)]
struct Format {
    bold: bool,
    italic: bool,
    underline: bool,
    strike: bool,
    size: f64,
    font: String,
    color: String,
}

struct Reading<'a, 'b> {
    parts: &'a mut dyn Parts,
    budget: &'b mut Budget,
    styles: HashMap<String, Style>,
    lists: HashMap<String, Vec<Option<Level>>>,
    /// The counters each list style last had, for a list that continues.
    continued: HashMap<String, [i64; 10]>,
    document: Document,
    list_changes: bool,
    /// Changed region to (is an insertion, author, date).
    regions: HashMap<String, (bool, String, String)>,
    /// Insertions that have started and not ended, with their text so far.
    open: Vec<(String, String)>,
}

struct List {
    style: String,
    level: usize,
    counters: [i64; 10],
}

fn points(value: &str) -> Option<f64> {
    let split = value
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(value.len());
    let number: f64 = value[..split].parse().ok()?;
    let scale = match &value[split..] {
        "pt" => 1.0,
        "in" => 72.0,
        "cm" => 72.0 / 2.54,
        "mm" => 72.0 / 25.4,
        "px" => 0.75,
        "pc" => 12.0,
        _ => return None,
    };
    Some((number * scale * 100.0).round() / 100.0).filter(|v| *v <= 4000.0)
}

fn style_of(node: &Node) -> Style {
    let mut style = Style {
        display: node
            .attr("style:display-name")
            .or_else(|| node.attr("style:name"))
            .unwrap_or("")
            .to_owned(),
        parent: node
            .attr("style:parent-style-name")
            .unwrap_or("")
            .to_owned(),
        ..Style::default()
    };
    if let Some(text) = node.child("style:text-properties") {
        style.bold = text
            .attr("fo:font-weight")
            .map(|v| v == "bold" || v.parse::<u32>().is_ok_and(|w| w >= 600));
        style.italic = text.attr("fo:font-style").map(|v| v != "normal");
        style.underline = text.attr("style:text-underline-style").map(|v| v != "none");
        style.strike = text
            .attr("style:text-line-through-style")
            .map(|v| v != "none");
        style.size = text.attr("fo:font-size").and_then(points);
        style.font = text
            .attr("style:font-name")
            .or_else(|| text.attr("fo:font-family"))
            .map(|v| v.trim_matches('\'').to_owned());
        style.color = text
            .attr("fo:color")
            .filter(|v| v.len() == 7 && v.starts_with('#'))
            .map(str::to_ascii_lowercase);
    }
    style
}

fn name_of(style: &str) -> String {
    // A display name is absent when it equals the name, whose spaces are written `_20_`.
    style.replace("_20_", " ")
}

impl Reading<'_, '_> {
    fn styles_from(&mut self, root: &Node) {
        for group in ["office:styles", "office:automatic-styles"] {
            let Some(group) = root.child(group) else {
                continue;
            };
            for node in &group.children {
                let Some(name) = node.attr("style:name") else {
                    continue;
                };
                match node.name.as_str() {
                    "style:style" => {
                        self.styles.insert(name.to_owned(), style_of(node));
                    }
                    "text:list-style" => {
                        let mut levels: Vec<Option<Level>> = vec![None; 10];
                        for level in &node.children {
                            let at = level
                                .attr("text:level")
                                .and_then(|v| v.parse::<usize>().ok())
                                .filter(|v| (1..=10).contains(v));
                            let Some(at) = at else {
                                continue;
                            };
                            levels[at - 1] = Some(Level {
                                bullet: (level.name == "text:list-level-style-bullet")
                                    .then(|| level.attr("text:bullet-char").unwrap_or("•"))
                                    .map(|b| b.chars().take(1).collect()),
                                format: level.attr("style:num-format").unwrap_or("").to_owned(),
                                prefix: level.attr("style:num-prefix").unwrap_or("").to_owned(),
                                suffix: level.attr("style:num-suffix").unwrap_or("").to_owned(),
                                start: level
                                    .attr("text:start-value")
                                    .and_then(|v| v.parse().ok())
                                    .unwrap_or(1),
                                shown: level
                                    .attr("text:display-levels")
                                    .and_then(|v| v.parse().ok())
                                    .unwrap_or(1),
                            });
                        }
                        self.lists.insert(name.to_owned(), levels);
                    }
                    _ => {}
                }
            }
        }
    }

    /// A style and its parents, nearest first; a loop ends the chain.
    fn chain(&self, name: &str) -> Vec<&Style> {
        let mut seen = Seen::new();
        let mut out = Vec::new();
        let mut next = name;
        while let Some(style) = self.styles.get(next) {
            if !seen.insert(next.to_owned()) || out.len() > 32 {
                break;
            }
            out.push(style);
            next = &style.parent;
        }
        out
    }

    fn formatted(&self, base: &Format, name: Option<&str>) -> Format {
        let mut format = base.clone();
        let Some(name) = name else {
            return format;
        };
        for style in self.chain(name).iter().rev() {
            format.bold = style.bold.unwrap_or(format.bold);
            format.italic = style.italic.unwrap_or(format.italic);
            format.underline = style.underline.unwrap_or(format.underline);
            format.strike = style.strike.unwrap_or(format.strike);
            format.size = style.size.unwrap_or(format.size);
            if let Some(font) = &style.font {
                format.font.clone_from(font);
            }
            if let Some(color) = &style.color {
                format.color.clone_from(color);
            }
        }
        format
    }

    fn emit(
        &mut self,
        runs: &mut Vec<Run>,
        text: &str,
        format: &Format,
        link: &str,
    ) -> Result<(), Error> {
        for (_, inserted) in &mut self.open {
            if self.list_changes && inserted.len() < self.budget.limits.max_text_bytes {
                inserted.push_str(text);
            }
        }
        self.budget.item(text.len() + link.len())?;
        let mut run = Run::plain(text);
        run.bold = format.bold;
        run.italic = format.italic;
        run.underline = format.underline;
        run.strike = format.strike;
        run.size = format.size;
        run.font.clone_from(&format.font);
        run.color.clone_from(&format.color);
        run.link = link.to_owned();
        push_run(runs, run);
        Ok(())
    }

    /// A picture in a frame: a file of the package, or bytes written in place.
    fn image(&mut self, frame: &Node) -> Result<i64, Error> {
        let alt = frame
            .child("svg:desc")
            .or_else(|| frame.child("svg:title"))
            .map(Node::text_content)
            .unwrap_or_default();
        let Some(image) = frame.child("draw:image") else {
            return Ok(-1);
        };
        if let Some(href) = image.attr("xlink:href") {
            // A link outside the package is not followed.
            if href.contains("://") {
                return Ok(-1);
            }
            let name = resolve("content.xml", href);
            return picture(
                self.parts,
                self.budget,
                &mut self.document.images,
                &name,
                &alt,
            );
        }
        if let Some(data) = image.child("office:binary-data") {
            let Some(data) = base64(&data.text_content()) else {
                return Ok(-1);
            };
            self.budget.image(data.len())?;
            let content_type = if data.starts_with(b"\x89PNG") {
                "image/png"
            } else if data.starts_with(b"\xFF\xD8") {
                "image/jpeg"
            } else if data.starts_with(b"GIF8") {
                "image/gif"
            } else {
                "application/octet-stream"
            };
            self.document.images.push(Image {
                name: String::new(),
                content_type: content_type.to_owned(),
                data,
                alt,
            });
            return Ok(self.document.images.len() as i64 - 1);
        }
        Ok(-1)
    }

    /// The runs of a paragraph's content; blocks found inside (text boxes) go to `after`.
    #[allow(clippy::too_many_arguments)]
    fn inline(
        &mut self,
        node: &Node,
        format: &Format,
        link: &str,
        runs: &mut Vec<Run>,
        after: &mut Vec<Block>,
        depth: usize,
    ) -> Result<(), Error> {
        if depth > NESTING * 2 {
            return Err(Error::limit("levels of nesting"));
        }
        for child in &node.children {
            match child.name.as_str() {
                "" => self.emit(runs, &child.text, format, link)?,
                "text:span" => {
                    let format = self.formatted(format, child.attr("text:style-name"));
                    self.inline(child, &format, link, runs, after, depth + 1)?;
                }
                "text:a" => {
                    let target = child.attr("xlink:href").unwrap_or("").to_owned();
                    let format = self.formatted(format, child.attr("text:style-name"));
                    self.inline(child, &format, &target, runs, after, depth + 1)?;
                }
                "text:s" => {
                    let count = child
                        .attr("text:c")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1)
                        .min(10_000);
                    self.emit(runs, &" ".repeat(count), format, link)?;
                }
                "text:tab" => self.emit(runs, "\t", format, link)?,
                "text:line-break" => self.emit(runs, "\n", format, link)?,
                "text:note" => {
                    let id = child
                        .attr("text:id")
                        .map(str::to_owned)
                        .unwrap_or_else(|| (self.document.notes.len() + 1).to_string());
                    let kind = if child.attr("text:note-class") == Some("endnote") {
                        "endnote"
                    } else {
                        "footnote"
                    };
                    let id = format!("{kind}-{id}");
                    let blocks = match child.child("text:note-body") {
                        Some(body) => self.blocks(body, depth + 1)?,
                        None => Vec::new(),
                    };
                    self.budget.item(id.len())?;
                    let mut run = Run::plain("");
                    run.note.clone_from(&id);
                    push_run(runs, run);
                    self.document.notes.push(Note { id, kind, blocks });
                }
                "office:annotation" => {
                    let value = |name: &str| {
                        child
                            .child(name)
                            .map(Node::text_content)
                            .unwrap_or_default()
                    };
                    // The comment's own paragraphs are not part of an insertion around it.
                    let open = std::mem::take(&mut self.open);
                    let blocks = self.blocks(child, depth + 1);
                    self.open = open;
                    let number = self.document.comments.len() + 1;
                    self.document.comments.push(Comment {
                        id: number.to_string(),
                        author: value("dc:creator"),
                        date: value("dc:date"),
                        blocks: blocks?,
                    });
                }
                "draw:frame" => {
                    if let Some(text_box) = child.child("draw:text-box") {
                        after.extend(self.blocks(text_box, depth + 1)?);
                    } else {
                        let at = self.image(child)?;
                        if at >= 0 {
                            let mut run = Run::plain("");
                            run.image = at;
                            self.budget.item(0)?;
                            runs.push(run);
                        }
                    }
                }
                "text:change-start" => {
                    if let Some(id) = child.attr("text:change-id") {
                        if self.regions.get(id).is_some_and(|r| r.0) && self.open.len() < 64 {
                            self.open.push((id.to_owned(), String::new()));
                        }
                    }
                }
                "text:change-end" => {
                    let id = child.attr("text:change-id").unwrap_or("");
                    if let Some(at) = self.open.iter().position(|o| o.0 == id) {
                        let (id, text) = self.open.remove(at);
                        if let Some((_, author, date)) = self.regions.get(&id) {
                            if self.list_changes {
                                let change = Change {
                                    kind: "insert",
                                    author: author.clone(),
                                    date: date.clone(),
                                    text,
                                };
                                self.document.changes.push(change);
                            }
                        }
                    }
                }
                "text:sequence"
                | "text:date"
                | "text:time"
                | "text:page-number"
                | "text:page-count"
                | "text:title"
                | "text:author-name"
                | "text:bookmark-ref"
                | "text:sequence-ref"
                | "text:ruby"
                | "text:ruby-base"
                | "text:meta"
                | "text:meta-field"
                | "text:chapter"
                | "text:file-name"
                | "text:placeholder"
                | "text:text-input"
                | "text:user-field-get"
                | "text:variable-get"
                | "text:variable-set"
                | "text:database-display"
                | "text:subject"
                | "text:initial-creator"
                | "text:creation-date"
                | "text:modification-date"
                | "text:reference-ref"
                | "text:note-ref"
                | "text:expression"
                | "text:conditional-text" => {
                    self.inline(child, format, link, runs, after, depth + 1)?;
                }
                "draw:a" => {
                    let target = child.attr("xlink:href").unwrap_or(link).to_owned();
                    let from = runs.len();
                    self.inline(child, format, &target, runs, after, depth + 1)?;
                    for run in &mut runs[from..] {
                        run.link.clone_from(&target);
                    }
                }
                "draw:g" => self.inline(child, format, link, runs, after, depth + 1)?,
                "draw:custom-shape" | "draw:rect" | "draw:ellipse" => {
                    let mut blocks = self.blocks(child, depth + 1)?;
                    blocks.retain(|b| b.kind == "table" || !b.runs.is_empty());
                    after.extend(blocks);
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn paragraph(&mut self, node: &Node, depth: usize) -> Result<(Block, Vec<Block>), Error> {
        self.budget.item(0)?;
        let style = node.attr("text:style-name").unwrap_or("").to_owned();
        let format = self.formatted(&Format::default(), Some(&style));
        let mut runs = Vec::new();
        let mut after = Vec::new();
        self.inline(node, &format, "", &mut runs, &mut after, depth)?;
        let mut block = Block::paragraph(runs);
        // An automatic style stands for the named style it is based on.
        let mut named = style.clone();
        if let Some(found) = self.styles.get(&style) {
            let automatic = style.len() <= 6
                && style.starts_with(['P', 'T'])
                && style[1..].bytes().all(|b| b.is_ascii_digit());
            named = if automatic && !found.parent.is_empty() {
                self.styles
                    .get(&found.parent)
                    .map_or_else(|| found.parent.clone(), |p| p.display.clone())
            } else {
                found.display.clone()
            };
        }
        block.style = name_of(&named);
        if node.name == "text:h" {
            block.kind = "heading";
            block.level = node
                .attr("text:outline-level")
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(1)
                .clamp(1, 10);
        }
        Ok((block, after))
    }

    fn list(
        &mut self,
        node: &Node,
        state: &mut List,
        out: &mut Vec<Block>,
        depth: usize,
    ) -> Result<(), Error> {
        if depth > NESTING || state.level >= 10 {
            return Err(Error::limit("levels of nesting"));
        }
        let level = state.level;
        let definition = self
            .lists
            .get(&state.style)
            .and_then(|levels| levels.get(level))
            .and_then(Option::clone);
        for item in &node.children {
            let header = item.name == "text:list-header";
            if item.name != "text:list-item" && !header {
                continue;
            }
            let start = item
                .attr("text:start-value")
                .and_then(|v| v.parse::<i64>().ok());
            let mut first = true;
            for child in &item.children {
                match child.name.as_str() {
                    "text:p" | "text:h" => {
                        let (mut block, after) = self.paragraph(child, depth)?;
                        if first && !header {
                            first = false;
                            let value = start.unwrap_or_else(|| {
                                if state.counters[level] == 0 {
                                    definition.as_ref().map_or(1, |d| d.start)
                                } else {
                                    state.counters[level].saturating_add(1)
                                }
                            });
                            state.counters[level] = value;
                            state.counters[level + 1..].fill(0);
                            block.marker = self.marker(state);
                        }
                        if block.kind == "paragraph" {
                            block.kind = "list-item";
                            block.level = level + 1;
                        }
                        out.push(block);
                        out.extend(after);
                    }
                    "text:list" => {
                        state.level += 1;
                        let result = self.list(child, state, out, depth + 1);
                        state.level -= 1;
                        result?;
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }

    fn marker(&self, state: &List) -> String {
        let Some(levels) = self.lists.get(&state.style) else {
            return "•".to_owned();
        };
        let Some(definition) = &levels[state.level] else {
            return "•".to_owned();
        };
        if let Some(bullet) = &definition.bullet {
            return bullet.clone();
        }
        let shown = definition.shown.clamp(1, state.level + 1);
        let mut number = Vec::new();
        for (at, level) in levels
            .iter()
            .enumerate()
            .take(state.level + 1)
            .skip(state.level + 1 - shown)
        {
            let format = level.as_ref().map_or("1", |l| l.format.as_str());
            let format = match format {
                "a" => "lowerLetter",
                "A" => "upperLetter",
                "i" => "lowerRoman",
                "I" => "upperRoman",
                "" => "none",
                _ => "decimal",
            };
            number.push(numbered(state.counters[at].max(1), format));
        }
        let number = number.join(".");
        if number.is_empty() && definition.prefix.is_empty() && definition.suffix.is_empty() {
            return String::new();
        }
        format!("{}{number}{}", definition.prefix, definition.suffix)
    }

    fn table(&mut self, node: &Node, depth: usize) -> Result<Block, Error> {
        let mut rows = Vec::new();
        self.rows(node, &mut rows, depth)?;
        // Spreadsheets end with long runs of empty cells and rows.
        for row in &mut rows {
            while row.last().is_some_and(empty_cell) {
                row.pop();
            }
        }
        while rows.last().is_some_and(Vec::is_empty) {
            rows.pop();
        }
        Ok(Block::table(rows))
    }

    fn rows(&mut self, node: &Node, rows: &mut Vec<Vec<Cell>>, depth: usize) -> Result<(), Error> {
        if depth > NESTING {
            return Err(Error::limit("levels of nesting"));
        }
        // Empty rows are only written out when something follows them.
        let mut blank = 0usize;
        for child in &node.children {
            match child.name.as_str() {
                "table:table-row" => {
                    let repeat = child
                        .attr("table:number-rows-repeated")
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1)
                        .max(1);
                    let row = self.row(child, depth)?;
                    if row.iter().all(empty_cell) {
                        blank = blank.saturating_add(repeat);
                        continue;
                    }
                    for _ in 0..blank.min(MAX_REPEATED_ROWS) {
                        self.budget.item(0)?;
                        rows.push(Vec::new());
                    }
                    blank = 0;
                    for _ in 1..repeat.min(MAX_REPEATED_ROWS) {
                        for cell in &row {
                            self.budget.item(cell_text_length(cell))?;
                        }
                        rows.push(row.clone());
                    }
                    rows.push(row);
                }
                "table:table-header-rows" | "table:table-rows" | "table:table-row-group" => {
                    self.rows(child, rows, depth + 1)?;
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn row(&mut self, node: &Node, depth: usize) -> Result<Vec<Cell>, Error> {
        self.budget.item(0)?;
        let mut row: Vec<Cell> = Vec::new();
        let mut blank = 0usize;
        for child in &node.children {
            let covered = child.name == "table:covered-table-cell";
            if child.name != "table:table-cell" && !covered {
                continue;
            }
            if covered {
                continue;
            }
            let number = |name: &str| {
                child
                    .attr(name)
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .max(1)
            };
            let repeat = number("table:number-columns-repeated");
            let cell = Cell {
                blocks: self.blocks(child, depth + 1)?,
                column_span: number("table:number-columns-spanned").min(MAX_REPEATED_COLUMNS),
                row_span: number("table:number-rows-spanned").min(MAX_REPEATED_ROWS),
            };
            if empty_cell(&cell) {
                blank = blank.saturating_add(repeat);
                continue;
            }
            for _ in 0..blank.min(MAX_REPEATED_COLUMNS) {
                self.budget.item(0)?;
                row.push(Cell {
                    blocks: Vec::new(),
                    column_span: 1,
                    row_span: 1,
                });
            }
            blank = 0;
            for _ in 1..repeat.min(MAX_REPEATED_COLUMNS) {
                self.budget.item(cell_text_length(&cell))?;
                row.push(cell.clone());
            }
            self.budget.item(0)?;
            row.push(cell);
        }
        Ok(row)
    }

    fn blocks(&mut self, node: &Node, depth: usize) -> Result<Vec<Block>, Error> {
        let mut out = Vec::new();
        self.block_children(node, depth, &mut out)?;
        Ok(out)
    }

    fn block_children(
        &mut self,
        node: &Node,
        depth: usize,
        out: &mut Vec<Block>,
    ) -> Result<(), Error> {
        if depth > NESTING {
            return Err(Error::limit("levels of nesting"));
        }
        for child in &node.children {
            match child.name.as_str() {
                "text:p" | "text:h" => {
                    let (block, after) = self.paragraph(child, depth)?;
                    out.push(block);
                    out.extend(after);
                }
                "text:list" => {
                    let style = child.attr("text:style-name").unwrap_or("").to_owned();
                    let continues = child.attr("text:continue-numbering") == Some("true")
                        || child.attr("text:continue-list").is_some();
                    let counters = if continues {
                        self.continued.get(&style).copied().unwrap_or_default()
                    } else {
                        Default::default()
                    };
                    let mut state = List {
                        style,
                        level: 0,
                        counters,
                    };
                    self.list(child, &mut state, out, depth + 1)?;
                    self.continued.insert(state.style, state.counters);
                }
                "table:table" => {
                    self.budget.item(0)?;
                    let table = self.table(child, depth + 1)?;
                    out.push(table);
                }
                "draw:frame" => {
                    if let Some(text_box) = child.child("draw:text-box") {
                        self.block_children(text_box, depth + 1, out)?;
                    } else {
                        let at = self.image(child)?;
                        if at >= 0 {
                            let mut run = Run::plain("");
                            run.image = at;
                            self.budget.item(0)?;
                            out.push(Block::paragraph(vec![run]));
                        }
                    }
                }
                "draw:custom-shape"
                | "draw:rect"
                | "draw:ellipse"
                | "draw:g"
                | "text:section"
                | "text:table-of-content"
                | "text:alphabetical-index"
                | "text:user-index"
                | "text:illustration-index"
                | "text:table-index"
                | "text:object-index"
                | "text:bibliography"
                | "text:index-body"
                | "text:index-title"
                | "text:numbered-paragraph" => {
                    self.block_children(child, depth + 1, out)?;
                }
                "text:change-start" => {
                    if let Some(id) = child.attr("text:change-id") {
                        if self.regions.get(id).is_some_and(|r| r.0) && self.open.len() < 64 {
                            self.open.push((id.to_owned(), String::new()));
                        }
                    }
                }
                "text:change-end" => {
                    let id = child.attr("text:change-id").unwrap_or("");
                    if let Some(at) = self.open.iter().position(|o| o.0 == id) {
                        let (id, text) = self.open.remove(at);
                        if let (true, Some((_, author, date))) =
                            (self.list_changes, self.regions.get(&id))
                        {
                            let change = Change {
                                kind: "insert",
                                author: author.clone(),
                                date: date.clone(),
                                text,
                            };
                            self.document.changes.push(change);
                        }
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// The tracked changes a text document lists before its body. Deleted content is kept there
    /// and nowhere else.
    fn changes(&mut self, node: &Node) -> Result<(), Error> {
        for region in node.all("text:changed-region") {
            let Some(id) = region.attr("text:id").or_else(|| region.attr("xml:id")) else {
                continue;
            };
            for change in &region.children {
                let insert = change.name == "text:insertion";
                if !insert && change.name != "text:deletion" {
                    continue;
                }
                let info = change.child("office:change-info");
                let value = |name: &str| {
                    info.and_then(|i| i.child(name))
                        .map(Node::text_content)
                        .unwrap_or_default()
                };
                let (author, date) = (value("dc:creator"), value("dc:date"));
                self.budget.item(author.len() + date.len())?;
                if !insert && self.list_changes {
                    let mut text = Vec::new();
                    let mut paragraphs = Vec::new();
                    change.find_all("text:p", &mut paragraphs);
                    for p in paragraphs {
                        text.push(p.text_content());
                    }
                    let text = text.join("\n");
                    self.budget.item(text.len())?;
                    self.document.changes.push(Change {
                        kind: "delete",
                        author: author.clone(),
                        date: date.clone(),
                        text,
                    });
                }
                self.regions.insert(id.to_owned(), (insert, author, date));
            }
        }
        Ok(())
    }

    fn slide(&mut self, page: &Node) -> Result<Slide, Error> {
        self.budget.item(0)?;
        let mut slide = Slide::default();
        for child in &page.children {
            match child.name.as_str() {
                "presentation:notes" => {
                    for frame in child.all("draw:frame") {
                        if frame.attr("presentation:class") == Some("notes") {
                            if let Some(text_box) = frame.child("draw:text-box") {
                                let blocks = self.blocks(text_box, 1)?;
                                slide.notes.extend(blocks);
                            }
                        }
                    }
                }
                "office:annotation" => {
                    let value = |name: &str| {
                        child
                            .child(name)
                            .map(Node::text_content)
                            .unwrap_or_default()
                    };
                    let blocks = self.blocks(child, 1)?;
                    let number = self.document.comments.len() + 1;
                    self.document.comments.push(Comment {
                        id: number.to_string(),
                        author: value("dc:creator"),
                        date: value("dc:date"),
                        blocks,
                    });
                }
                "draw:frame" | "draw:custom-shape" | "draw:rect" | "draw:ellipse" | "draw:g" => {
                    let class = child.attr("presentation:class").unwrap_or("");
                    if matches!(class, "page-number" | "date-time" | "footer" | "header") {
                        continue;
                    }
                    let mut blocks = Vec::new();
                    if child.name == "draw:frame" {
                        if let Some(text_box) = child.child("draw:text-box") {
                            self.block_children(text_box, 1, &mut blocks)?;
                        } else if let Some(table) = child.child("table:table") {
                            self.budget.item(0)?;
                            blocks.push(self.table(table, 1)?);
                        } else {
                            let at = self.image(child)?;
                            if at >= 0 {
                                let mut run = Run::plain("");
                                run.image = at;
                                blocks.push(Block::paragraph(vec![run]));
                            }
                        }
                    } else if child.name == "draw:g" {
                        let mut inner = self.slide(child)?;
                        blocks.append(&mut inner.blocks);
                    } else {
                        self.block_children(child, 1, &mut blocks)?;
                    }
                    blocks.retain(|b| b.kind == "table" || !b.runs.is_empty());
                    if class == "title" && slide.title.is_empty() {
                        slide.title = blocks
                            .iter()
                            .map(|b| b.runs.iter().map(|r| r.text.as_str()).collect::<String>())
                            .collect::<Vec<_>>()
                            .join(" ");
                    }
                    slide.blocks.extend(blocks);
                }
                _ => {}
            }
        }
        Ok(slide)
    }
}

fn empty_cell(cell: &Cell) -> bool {
    cell.column_span == 1
        && cell.row_span == 1
        && cell
            .blocks
            .iter()
            .all(|b| b.kind != "table" && b.runs.is_empty())
}

fn cell_text_length(cell: &Cell) -> usize {
    cell.blocks
        .iter()
        .flat_map(|b| &b.runs)
        .map(|r| r.text.len() + 32)
        .sum()
}

pub(crate) fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut held, mut bits) = (0u32, 0u32);
    for c in text.bytes() {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b' ' | b'\n' | b'\r' | b'\t' => continue,
            _ => return None,
        };
        held = (held << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((held >> bits) as u8);
        }
    }
    Some(out)
}

pub fn read(
    parts: &mut dyn Parts,
    budget: &mut Budget,
    list_changes: bool,
) -> Result<Document, Error> {
    if let Some(manifest) = budget.part(parts, "META-INF/manifest.xml")? {
        if manifest
            .windows(b"encryption-data".len())
            .any(|w| w == b"encryption-data")
        {
            return Err(Error::encrypted());
        }
    }
    let styles = budget.part(parts, "styles.xml")?;
    let styles = styles.map(|data| parse(&data)).transpose()?;
    let content = budget
        .part(parts, "content.xml")?
        .ok_or_else(|| Error::format("the file has no content part"))?;
    let content = parse(&content)?;
    let mut reading = Reading {
        parts,
        budget,
        styles: HashMap::new(),
        lists: HashMap::new(),
        continued: HashMap::new(),
        document: Document::default(),
        list_changes,
        regions: HashMap::new(),
        open: Vec::new(),
    };
    if let Some(styles) = &styles {
        reading.styles_from(styles);
    }
    reading.styles_from(&content);
    let body = content
        .child("office:body")
        .ok_or_else(|| Error::format("the content has no body"))?;
    if let Some(text) = body.child("office:text") {
        if let Some(changes) = text.child("text:tracked-changes") {
            reading.changes(changes)?;
        }
        reading.document.blocks = reading.blocks(text, 0)?;
    } else if let Some(presentation) = body.child("office:presentation") {
        for page in presentation.all("draw:page") {
            let slide = reading.slide(page)?;
            reading.document.slides.push(slide);
        }
    } else if let Some(sheets) = body.child("office:spreadsheet") {
        // Each sheet is its name as a heading and its cells as a table.
        for sheet in sheets.all("table:table") {
            let name = sheet.attr("table:name").unwrap_or("").to_owned();
            reading.budget.item(name.len())?;
            let mut heading = Block::paragraph(vec![Run::plain(name)]);
            heading.kind = "heading";
            heading.level = 1;
            let table = reading.table(sheet, 1)?;
            reading.document.blocks.push(heading);
            reading.document.blocks.push(table);
        }
    } else {
        return Err(Error::unsupported(
            "the document is not a text, presentation or spreadsheet",
        ));
    }
    // Page headers and footers are in the master pages.
    if let Some(masters) = styles
        .as_ref()
        .and_then(|s| s.child("office:master-styles"))
    {
        if body.child("office:text").is_some() {
            for master in masters.all("style:master-page") {
                for part in &master.children {
                    let header = part.name.starts_with("style:header");
                    if !header && !part.name.starts_with("style:footer") {
                        continue;
                    }
                    let mut blocks = reading.blocks(part, 0)?;
                    blocks.retain(|b| b.kind == "table" || !b.runs.is_empty());
                    if header {
                        reading.document.headers.extend(blocks);
                    } else {
                        reading.document.footers.extend(blocks);
                    }
                }
            }
        }
    }
    if let Some(meta) = reading.budget.part(reading.parts, "meta.xml")? {
        let meta = parse(&meta)?;
        if let Some(meta) = meta.child("office:meta") {
            let mut keywords = Vec::new();
            for node in &meta.children {
                let name = match node.name.as_str() {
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
                        keywords.push(node.text_content());
                        continue;
                    }
                    _ => continue,
                };
                reading.document.property(name, node.text_content());
            }
            reading.document.property("keywords", keywords.join(", "));
        }
    }
    Ok(reading.document)
}
