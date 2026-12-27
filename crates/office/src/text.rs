//! A text document in the detail a word processor keeps: what `.docx` and `.odt` files are read
//! into, and what they are written from.
//!
//! Every reader ends with [`OfficeText::tidy`], which gives the one normal form: runs that look
//! alike are joined, a paragraph that is only a picture is a figure, and notes, comments,
//! changes, pictures, lists and kept pieces are numbered in the order they are met. Reading what
//! was written from a tidy document gives that document again.

use std::collections::{BTreeMap, HashMap};

/// Formatting: only what is said, by name. The names are in `std:document`.
pub type Format = BTreeMap<String, String>;

#[derive(Clone, Debug, PartialEq)]
pub struct Run {
    /// `text`, `field`, `reference`, `footnote`, `endnote`, `image`, `equation`, `kept`, or
    /// `page-break` or `column-break` inside a paragraph.
    pub kind: String,
    /// The words; for a field, a reference, an equation or a kept piece, the words it shows.
    pub text: String,
    pub format: Format,
    pub link: String,
    /// A field's name, a reference's bookmark, a note's id or an equation's MathML.
    pub target: String,
    pub bookmarks: Vec<String>,
    pub comments: Vec<String>,
    pub inserted: String,
    pub deleted: String,
    /// The index of the picture or kept piece, or -1.
    pub item: i64,
    pub width: f64,
    pub height: f64,
    pub alt: String,
}

impl Default for Run {
    fn default() -> Run {
        Run {
            kind: "text".into(),
            text: String::new(),
            format: Format::new(),
            link: String::new(),
            target: String::new(),
            bookmarks: Vec::new(),
            comments: Vec::new(),
            inserted: String::new(),
            deleted: String::new(),
            item: -1,
            width: 0.0,
            height: 0.0,
            alt: String::new(),
        }
    }
}

impl Run {
    pub fn text(text: impl Into<String>) -> Run {
        Run {
            text: text.into(),
            ..Run::default()
        }
    }

    fn joins(&self, other: &Run) -> bool {
        self.kind == "text"
            && other.kind == "text"
            && self.format == other.format
            && self.link == other.link
            && self.bookmarks == other.bookmarks
            && self.comments == other.comments
            && self.inserted == other.inserted
            && self.deleted == other.deleted
    }

    fn nothing(&self) -> bool {
        self.kind == "text"
            && self.text.is_empty()
            && self.bookmarks.is_empty()
            && self.comments.is_empty()
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Cell {
    pub blocks: Vec<Block>,
    pub column_span: usize,
    pub row_span: usize,
    pub format: Format,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub cells: Vec<Cell>,
    pub format: Format,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Block {
    /// `paragraph`, `heading`, `list-item`, `table`, `page-break`, `section-break`, `contents`,
    /// `equation`, `figure` or `kept`.
    pub kind: String,
    /// A heading's level, or a contents entry's, from 1; else 0.
    pub level: usize,
    pub style: String,
    /// The list this item, numbered heading or paragraph inside an item belongs to, or "".
    pub list: String,
    /// Its depth, from 1; 0 without a list.
    pub list_level: usize,
    /// The number the list starts again from here, or -1.
    pub restart: i64,
    pub checked: bool,
    pub format: Format,
    pub runs: Vec<Run>,
    /// The change that made or removed the end of this paragraph, or "".
    pub inserted: String,
    pub deleted: String,
    pub rows: Vec<Row>,
    pub columns: Vec<f64>,
    /// A contents list's entries, or a figure's caption.
    pub blocks: Vec<Block>,
}

impl Block {
    pub fn new(kind: &str) -> Block {
        Block {
            kind: kind.into(),
            restart: -1,
            ..Block::default()
        }
    }

    pub fn paragraph(runs: Vec<Run>) -> Block {
        Block {
            runs,
            ..Block::new("paragraph")
        }
    }

    /// An empty paragraph that says nothing at all.
    fn blank(&self) -> bool {
        *self == Block::new("paragraph")
    }

    pub(crate) fn only_a_break(&self) -> bool {
        self.only("page-break")
            && self.inserted.is_empty()
            && self.deleted.is_empty()
            && self.runs[0]
                == Run {
                    kind: "page-break".into(),
                    ..Run::default()
                }
    }

    fn counts_tables(&self) -> bool {
        self.runs.first().is_some_and(|r| {
            r.text.to_ascii_lowercase().starts_with("table") || r.target.starts_with("=SEQ Table")
        })
    }

    fn only(&self, kind: &str) -> bool {
        self.runs.len() == 1 && self.runs[0].kind == kind
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Style {
    pub id: String,
    pub name: String,
    /// `title`, `subtitle`, `heading-1` to `heading-9`, `quote`, `caption`, `code`, `list`,
    /// `body`, `contents-title`, `contents-1` to `contents-9`, or "".
    pub role: String,
    /// `paragraph`, `character` or `table`.
    pub kind: String,
    pub based_on: String,
    pub next: String,
    pub format: Format,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Level {
    /// `bullet`, `number` or `check`.
    pub kind: String,
    /// `decimal`, `lower-letter`, `upper-letter`, `lower-roman`, `upper-roman`, `decimal-zero`
    /// or `none`; "" for a bullet.
    pub format: String,
    /// The bullet, or the number with `%1` for the first level's counter.
    pub text: String,
    pub start: i64,
    pub indent: f64,
    pub hanging: f64,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct List {
    pub id: String,
    pub levels: Vec<Level>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Section {
    /// `next-page`, `odd-page`, `even-page` or `continuous`.
    pub start: String,
    pub width: f64,
    pub height: f64,
    /// `portrait` or `landscape`.
    pub orientation: String,
    pub margin_top: f64,
    pub margin_right: f64,
    pub margin_bottom: f64,
    pub margin_left: f64,
    pub header_distance: f64,
    pub footer_distance: f64,
    pub columns: usize,
    pub column_gap: f64,
    /// The number of its first page, or -1 to go on from the section before.
    pub page_start: i64,
    pub first_page_different: bool,
    pub even_pages_different: bool,
    pub header: Vec<Block>,
    pub footer: Vec<Block>,
    pub first_header: Vec<Block>,
    pub first_footer: Vec<Block>,
    pub even_header: Vec<Block>,
    pub even_footer: Vec<Block>,
}

impl Section {
    pub fn new() -> Section {
        Section {
            start: "next-page".into(),
            width: 612.0,
            height: 792.0,
            orientation: "portrait".into(),
            margin_top: 72.0,
            margin_right: 72.0,
            margin_bottom: 72.0,
            margin_left: 72.0,
            header_distance: 36.0,
            footer_distance: 36.0,
            columns: 1,
            column_gap: 36.0,
            page_start: -1,
            ..Section::default()
        }
    }

    pub fn zones(&self) -> [(&'static str, &Vec<Block>); 6] {
        [
            ("header", &self.header),
            ("footer", &self.footer),
            ("first-header", &self.first_header),
            ("first-footer", &self.first_footer),
            ("even-header", &self.even_header),
            ("even-footer", &self.even_footer),
        ]
    }

    /// Leaves out what does not show: the zones of pages that are like the others, and how far a
    /// header that is not there stands from the edge.
    fn settle(&mut self) {
        if !self.first_page_different {
            self.first_header.clear();
            self.first_footer.clear();
        }
        if !self.even_pages_different {
            self.even_header.clear();
            self.even_footer.clear();
        }
        let has = |zones: [&Vec<Block>; 3]| zones.iter().any(|z| !z.is_empty());
        let header = has([&self.header, &self.first_header, &self.even_header]);
        let footer = has([&self.footer, &self.first_footer, &self.even_footer]);
        if !header && !footer {
            self.first_page_different = false;
            self.even_pages_different = false;
        }
        self.header_distance = if header {
            self.header_distance.min(self.margin_top)
        } else {
            36.0
        };
        self.footer_distance = if footer {
            self.footer_distance.min(self.margin_bottom)
        } else {
            36.0
        };
        self.columns = self.columns.max(1);
        if self.columns == 1 {
            self.column_gap = 36.0;
        }
    }

    fn zones_mut(&mut self) -> [&mut Vec<Block>; 6] {
        [
            &mut self.header,
            &mut self.footer,
            &mut self.first_header,
            &mut self.first_footer,
            &mut self.even_header,
            &mut self.even_footer,
        ]
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    pub id: String,
    /// `footnote` or `endnote`.
    pub kind: String,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Comment {
    pub id: String,
    pub author: String,
    pub date: String,
    /// The comment this answers, or "".
    pub parent: String,
    pub resolved: bool,
    pub blocks: Vec<Block>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    pub id: String,
    /// `insert` or `delete`.
    pub kind: String,
    pub author: String,
    pub date: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Image {
    pub content_type: String,
    pub data: Vec<u8>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Part {
    pub name: String,
    pub content_type: String,
    pub data: Vec<u8>,
}

/// A relationship: from a part of the piece, or from the piece itself when `from` is "".
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Link {
    pub from: String,
    pub id: String,
    pub kind: String,
    /// The name of a part of the piece, or an address outside the file.
    pub target: String,
    pub external: bool,
}

/// A piece the model has no word for, as it stood.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Kept {
    pub label: String,
    /// The words it shows.
    pub text: String,
    /// `docx` or `odt`: the only format it can go back into.
    pub format: String,
    pub xml: String,
    /// The definitions of the styles it names (`odt`).
    pub styles: String,
    pub parts: Vec<Part>,
    pub links: Vec<Link>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct OfficeText {
    pub properties: BTreeMap<String, String>,
    /// What every paragraph and run has when nothing says otherwise.
    pub defaults: Format,
    pub styles: Vec<Style>,
    pub lists: Vec<List>,
    pub blocks: Vec<Block>,
    /// One for each stretch of `blocks` between section breaks.
    pub sections: Vec<Section>,
    pub notes: Vec<Note>,
    pub comments: Vec<Comment>,
    pub changes: Vec<Change>,
    pub images: Vec<Image>,
    pub kept: Vec<Kept>,
}

/// The prefix of a list's number inside a kept piece's XML.
pub(crate) const KEPT_LIST: &str = "office-list-";

pub(crate) fn points(value: f64) -> f64 {
    let rounded = (value * 100.0).round() / 100.0;
    if rounded == 0.0 || !rounded.is_finite() {
        0.0
    } else {
        rounded
    }
}

/// A number as the formatting maps hold it.
pub(crate) fn said(value: f64) -> String {
    points(value).to_string()
}

pub(crate) fn number(format: &Format, key: &str) -> Option<f64> {
    format
        .get(key)?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && v.abs() <= 100_000.0)
}

/// The outline level a style gives: the one it says, or its heading's.
pub(crate) fn outline(style: &Style) -> Option<usize> {
    let own = number(&style.format, "outline").map(|l| (l as usize).clamp(1, 9));
    own.or_else(|| heading_role(&style.role))
        .filter(|_| style.kind == "paragraph")
}

pub(crate) fn heading_role(role: &str) -> Option<usize> {
    role.strip_prefix("heading-")?
        .parse()
        .ok()
        .filter(|n| (1..=9).contains(n))
}

/// The English name each built-in style has in both formats.
pub(crate) fn role_name(role: &str) -> Option<String> {
    if let Some(level) = heading_role(role) {
        return Some(format!("Heading {level}"));
    }
    if let Some(level) = role.strip_prefix("contents-") {
        if level != "title" {
            return Some(format!("Contents {level}"));
        }
    }
    Some(
        match role {
            "title" => "Title",
            "subtitle" => "Subtitle",
            "quote" => "Quote",
            "caption" => "Caption",
            "code" => "Code",
            "list" => "List Paragraph",
            "body" => "Body",
            "contents-title" => "Contents Heading",
            _ => return None,
        }
        .to_owned(),
    )
}

impl OfficeText {
    pub fn style(&self, id: &str) -> Option<&Style> {
        if id.is_empty() {
            return None;
        }
        self.styles.iter().find(|s| s.id == id)
    }

    pub fn list(&self, id: &str) -> Option<&List> {
        if id.is_empty() {
            return None;
        }
        self.lists.iter().find(|l| l.id == id)
    }

    /// Puts the document into its normal form.
    pub fn tidy(&mut self) {
        let mut ids = std::collections::HashSet::new();
        self.styles
            .retain(|s| !s.id.is_empty() && ids.insert((s.id.clone(), s.kind.clone())));
        self.properties.retain(|name, value| match name.as_str() {
            "created" | "modified" => moment(value),
            "language" => language(value),
            _ => !value.is_empty(),
        });
        let dates = self.comments.iter_mut().map(|c| &mut c.date);
        for date in dates.chain(self.changes.iter_mut().map(|c| &mut c.date)) {
            if !moment(date) {
                date.clear();
            }
        }
        visit(self, &mut plainly);
        self.measure();
        let checks: HashMap<(String, usize), bool> = self
            .lists
            .iter()
            .flat_map(|l| {
                let each = l.levels.iter().enumerate();
                each.map(|(at, level)| ((l.id.clone(), at + 1), level.kind == "check"))
            })
            .collect();
        let roles: HashMap<String, String> = self
            .styles
            .iter()
            .filter(|s| !s.role.is_empty())
            .map(|s| (s.id.clone(), s.role.clone()))
            .collect();
        for style in &mut self.styles {
            if let Some(name) = role_name(&style.role) {
                style.name = name;
            }
            let given = heading_role(&style.role).map(|l| l.to_string());
            if style.kind != "paragraph" || style.format.get("outline") == given.as_ref() {
                style.format.remove("outline");
            }
        }
        // A style that is not there says nothing.
        let known: std::collections::HashSet<(String, bool)> = self
            .styles
            .iter()
            .map(|s| (s.id.clone(), s.kind == "character"))
            .collect();
        self.each_block_mut(&mut |b| {
            if !b.style.is_empty() && !known.contains(&(b.style.clone(), false)) {
                b.style.clear();
            }
        });
        visit(self, &mut |run| {
            let missing = |id: &String| !known.contains(&(id.clone(), true));
            if run.format.get("style").is_some_and(missing) {
                run.format.remove("style");
            }
        });
        for style in &mut self.styles {
            let character = style.kind == "character";
            for named in [&mut style.based_on, &mut style.next] {
                if !named.is_empty() && !known.contains(&(named.clone(), character)) {
                    named.clear();
                }
            }
        }
        crate::looks::needed_tabs(self);
        // Two comments of one id are still two: the first keeps it, for the runs and answers.
        let mut taken: std::collections::HashSet<String> =
            self.comments.iter().map(|c| c.id.clone()).collect();
        let mut met = std::collections::HashSet::new();
        for (at, comment) in self.comments.iter_mut().enumerate() {
            if met.insert(comment.id.clone()) {
                continue;
            }
            let mut own = format!("{} again {at}", comment.id);
            while !taken.insert(own.clone()) {
                own.push('+');
            }
            met.insert(own.clone());
            comment.id = own;
        }
        // A run names the comments that are there and answer no other.
        let all: std::collections::HashSet<&str> =
            self.comments.iter().map(|c| c.id.as_str()).collect();
        let named: std::collections::HashSet<String> = self
            .comments
            .iter()
            .filter(|c| !all.contains(c.parent.as_str()) || c.parent == c.id)
            .map(|c| c.id.clone())
            .collect();
        visit(self, &mut |run| run.comments.retain(|c| named.contains(c)));
        // Notes are marked in the body alone: neither program puts one in a note or a header.
        let body = std::mem::take(&mut self.blocks);
        visit(self, &mut |run| {
            if matches!(run.kind.as_str(), "footnote" | "endnote") {
                run.kind = "text".into();
            }
        });
        self.blocks = body;
        shape(&mut self.blocks, &roles, false);
        for note in &mut self.notes {
            shape(&mut note.blocks, &roles, true);
        }
        for comment in &mut self.comments {
            shape(&mut comment.blocks, &roles, true);
        }
        let counts: std::collections::HashSet<(String, usize)> = self
            .lists
            .iter()
            .flat_map(|l| {
                let each = l.levels.iter().enumerate();
                each.filter(|(_, level)| level.kind == "number")
                    .map(|(at, _)| (l.id.clone(), at + 1))
            })
            .collect();
        self.each_block_mut(&mut |b| {
            if !counts.contains(&(b.list.clone(), b.list_level)) {
                b.restart = -1;
            }
            // An item is ticked, not each paragraph in it.
            b.checked &= b.kind != "paragraph"
                && checks
                    .get(&(b.list.clone(), b.list_level))
                    .copied()
                    .unwrap_or(false);
        });
        let breaks = self
            .blocks
            .iter()
            .filter(|b| b.kind == "section-break")
            .count();
        while self.sections.len() <= breaks {
            let next = self.sections.last().cloned().unwrap_or_else(Section::new);
            self.sections.push(next);
        }
        self.sections.truncate(breaks + 1);
        for section in &mut self.sections {
            for zone in section.zones_mut() {
                // A header with one empty paragraph is no header.
                shape(zone, &roles, true);
            }
            section.settle();
        }
        let mut order = Order {
            known: self
                .changes
                .iter()
                .map(|c| (c.id.clone(), (c.author.clone(), c.date.clone())))
                .collect(),
            ..Order::default()
        };
        order.story(&mut self.blocks);
        let mut notes = Vec::new();
        for (old, new) in std::mem::take(&mut order.notes) {
            // A mark without its note has an empty one.
            let mut note = match self.notes.iter().position(|n| n.id == old) {
                Some(at) => self.notes.remove(at),
                None => Note {
                    kind: new.split('-').next().unwrap_or("footnote").to_owned(),
                    ..Note::default()
                },
            };
            note.id = new;
            order.story(&mut note.blocks);
            notes.push(note);
        }
        self.notes = notes;
        // A comment's answers follow it.
        let mut comments = Vec::new();
        let mut waiting = order.comments.clone();
        waiting.reverse();
        while let Some(old) = waiting.pop() {
            let Some(at) = self.comments.iter().position(|c| c.id == old) else {
                continue;
            };
            let comment = self.comments.remove(at);
            for answer in self.comments.iter().rev().filter(|c| c.parent == old) {
                waiting.push(answer.id.clone());
            }
            comments.push(comment);
        }
        let ids: HashMap<String, String> = comments
            .iter()
            .enumerate()
            .map(|(at, c)| (c.id.clone(), (at + 1).to_string()))
            .collect();
        for comment in &mut comments {
            comment.id = ids[&comment.id].clone();
            comment.parent = ids.get(&comment.parent).cloned().unwrap_or_default();
            order.story(&mut comment.blocks);
        }
        self.comments = comments;
        for section in &mut self.sections {
            for zone in section.zones_mut() {
                order.story(zone);
            }
        }
        visit(self, &mut |run| {
            let mut mine: Vec<usize> = run
                .comments
                .iter()
                .filter_map(|c| ids.get(c)?.parse().ok())
                .collect();
            mine.sort_unstable();
            mine.dedup();
            run.comments = mine.iter().map(usize::to_string).collect();
        });
        self.changes = std::mem::take(&mut order.changes);
        self.images = order
            .images
            .iter()
            .map(|at| self.images.get(*at).cloned().unwrap_or_default())
            .collect();
        self.kept = order
            .kept
            .iter()
            .map(|at| self.kept.get(*at).cloned().unwrap_or_default())
            .collect();
        fn rejoin(blocks: &mut [Block]) {
            for block in blocks {
                block.runs = joined(std::mem::take(&mut block.runs));
                for cell in block.rows.iter_mut().flat_map(|r| &mut r.cells) {
                    rejoin(&mut cell.blocks);
                }
                rejoin(&mut block.blocks);
            }
        }
        rejoin(&mut self.blocks);
        for note in &mut self.notes {
            rejoin(&mut note.blocks);
        }
        for comment in &mut self.comments {
            rejoin(&mut comment.blocks);
        }
        for section in &mut self.sections {
            for zone in section.zones_mut() {
                rejoin(zone);
            }
        }
        for kept in &mut self.kept {
            if kept.xml.contains(KEPT_LIST) {
                let mut pieces = kept.xml.split(KEPT_LIST);
                let mut out = pieces.next().unwrap_or("").to_owned();
                for piece in pieces {
                    let end = piece
                        .find(|c: char| !c.is_ascii_digit())
                        .unwrap_or(piece.len());
                    out.push_str(KEPT_LIST);
                    out.push_str(&order.list(&piece[..end]));
                    out.push_str(&piece[end..]);
                }
                kept.xml = out;
            }
        }
        self.lists = order
            .lists
            .iter()
            .enumerate()
            .map(|(at, old)| {
                let mut list = self.list(old).cloned().unwrap_or_default();
                list.id = (at + 1).to_string();
                list
            })
            .collect();
    }

    /// Rounds each length to what both formats hold: a twentieth of a point, and half a point
    /// for the size of letters.
    fn measure(&mut self) {
        // No length is longer than 22 inches, the longest side of a page either format has.
        const LONGEST: f64 = 1584.0;
        let kept = |value: f64, least: f64| {
            let value = if value.is_finite() { value } else { 0.0 };
            points((value.clamp(least, LONGEST) * 20.0).round() / 20.0)
        };
        let count = |value: &mut i64| *value = (*value).clamp(-1, 1_000_000);
        let format = |format: &mut Format| {
            crate::looks::measure(format);
            for (key, value) in format.iter_mut() {
                let step = match key.as_str() {
                    "size" => 2.0,
                    "indent_left" | "indent_right" | "indent_first" | "space_before"
                    | "space_after" | "letter_spacing" => 20.0,
                    "line_height" => {
                        let sign = value.len() - value.trim_start_matches(['>', '=']).len();
                        let step = if sign == 0 { 240.0 } else { 20.0 };
                        let Ok(number) = value[sign..].parse::<f64>() else {
                            continue;
                        };
                        let least = if sign == 0 { 0.05 } else { 1.0 };
                        let most = if sign == 0 { 100.0 } else { LONGEST };
                        let rounded = (number.clamp(least, most) * step).round() / step;
                        *value = format!(
                            "{}{}",
                            &value[..sign],
                            (rounded * 10_000.0).round() / 10_000.0
                        );
                        continue;
                    }
                    _ => continue,
                };
                if let Ok(number) = value.parse::<f64>() {
                    *value = match key.as_str() {
                        "size" => said((number.clamp(1.0, LONGEST) * step).round() / step),
                        "space_before" | "space_after" => said(kept(number, 0.0)),
                        _ => said(kept(number, -LONGEST)),
                    };
                }
            }
        };
        format(&mut self.defaults);
        for style in &mut self.styles {
            format(&mut style.format);
            if style.kind == "table" {
                crate::looks::one_word(&mut style.format, true);
            }
        }
        visit(self, &mut |run| {
            format(&mut run.format);
            // A picture that does not say how large it is is an inch.
            let size = |value: f64| match points(value.clamp(0.0, LONGEST)) {
                size if run.kind != "image" => size,
                size if size > 0.0 => size,
                _ => 72.0,
            };
            (run.width, run.height) = (size(run.width), size(run.height));
        });
        self.each_block_mut(&mut |block| {
            format(&mut block.format);
            for row in &mut block.rows {
                crate::looks::measure(&mut row.format);
                for cell in &mut row.cells {
                    crate::looks::measure(&mut cell.format);
                }
            }
            for width in &mut block.columns {
                *width = kept(*width, 0.0);
            }
            count(&mut block.restart);
        });
        for level in self.lists.iter_mut().flat_map(|l| &mut l.levels) {
            level.indent = kept(level.indent, -LONGEST);
            level.hanging = kept(level.hanging, -LONGEST);
            if level.kind == "number" {
                level.start = level.start.clamp(0, 1_000_000);
            } else {
                level.start = 1;
                level.format.clear();
            }
        }
        for section in &mut self.sections {
            // A page without a size is US Letter.
            if section.width < 7.0 || section.height < 7.0 {
                (section.width, section.height) = (612.0, 792.0);
            }
            count(&mut section.page_start);
            section.columns = section.columns.clamp(1, 45);
            for value in [
                &mut section.width,
                &mut section.height,
                &mut section.margin_top,
                &mut section.margin_right,
                &mut section.margin_bottom,
                &mut section.margin_left,
                &mut section.header_distance,
                &mut section.footer_distance,
                &mut section.column_gap,
            ] {
                *value = kept(*value, 0.0);
            }
        }
    }

    pub(crate) fn each_block_mut(&mut self, change: &mut dyn FnMut(&mut Block)) {
        fn walk(blocks: &mut [Block], change: &mut dyn FnMut(&mut Block)) {
            for block in blocks {
                change(block);
                for cell in block.rows.iter_mut().flat_map(|r| &mut r.cells) {
                    walk(&mut cell.blocks, change);
                }
                walk(&mut block.blocks, change);
            }
        }
        walk(&mut self.blocks, change);
        for note in &mut self.notes {
            walk(&mut note.blocks, change);
        }
        for comment in &mut self.comments {
            walk(&mut comment.blocks, change);
        }
        for section in &mut self.sections {
            for zone in section.zones_mut() {
                walk(zone, change);
            }
        }
    }

    pub(crate) fn each_block<'a>(&'a self, see: &mut dyn FnMut(&'a Block)) {
        fn walk<'a>(blocks: &'a [Block], see: &mut dyn FnMut(&'a Block)) {
            for block in blocks {
                see(block);
                for cell in block.rows.iter().flat_map(|r| &r.cells) {
                    walk(&cell.blocks, see);
                }
                walk(&block.blocks, see);
            }
        }
        for blocks in self.stories() {
            walk(blocks, see);
        }
    }

    pub(crate) fn stories(&self) -> Vec<&Vec<Block>> {
        let mut out = vec![&self.blocks];
        out.extend(self.notes.iter().map(|n| &n.blocks));
        out.extend(self.comments.iter().map(|c| &c.blocks));
        for section in &self.sections {
            out.extend(section.zones().map(|(_, blocks)| blocks));
        }
        out
    }
}

/// Whether text is a date, or a date and time, as both formats write one.
fn moment(text: &str) -> bool {
    let digits =
        |part: &str, count: usize| part.len() == count && part.bytes().all(|b| b.is_ascii_digit());
    let within = |part: &str, most: u32| part.parse::<u32>().is_ok_and(|n| n <= most);
    let (day, time) = text
        .split_once('T')
        .map_or((text, None), |(d, t)| (d, Some(t)));
    let day: Vec<&str> = day.split('-').collect();
    let dated = day.len() == 3
        && digits(day[0], 4)
        && digits(day[1], 2)
        && digits(day[2], 2)
        && (1..=12).contains(&day[1].parse::<u32>().unwrap_or(0))
        && (1..=31).contains(&day[2].parse::<u32>().unwrap_or(0));
    let Some(time) = time else {
        return dated;
    };
    let clock = match time.strip_suffix('Z') {
        Some(clock) => clock,
        None => match time.rfind(['+', '-']) {
            Some(at) => {
                let zone = time[at + 1..].split_once(':');
                if !zone.is_some_and(|(h, m)| {
                    digits(h, 2) && digits(m, 2) && within(h, 14) && within(m, 59)
                }) {
                    return false;
                }
                &time[..at]
            }
            None => time,
        },
    };
    let (clock, part) = clock
        .split_once('.')
        .map_or((clock, None), |(c, p)| (c, Some(p)));
    let clock: Vec<&str> = clock.split(':').collect();
    dated
        && part.is_none_or(|p| !p.is_empty() && digits(p, p.len()))
        && clock.len() == 3
        && clock.iter().all(|c| digits(c, 2))
        && within(clock[0], 23)
        && within(clock[1], 59)
        && within(clock[2], 59)
}

/// Whether text is the tag of a language: "en", "pt-BR", "zh-Hant-TW".
pub(crate) fn language(text: &str) -> bool {
    text.split('-').enumerate().all(|(at, part)| {
        (1..=8).contains(&part.len())
            && part
                .bytes()
                .all(|b| b.is_ascii_alphabetic() || at > 0 && b.is_ascii_digit())
    })
}

/// A character XML 1.0 has no way to hold.
pub(crate) fn unwritable(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{b}'..='\u{1f}' | '\u{fffe}' | '\u{ffff}')
}

/// A date pattern in its pieces: `true` for words that stand as they are.
pub(crate) fn pattern_pieces(pattern: &str) -> Vec<(bool, String)> {
    let mut out: Vec<(bool, String)> = Vec::new();
    let plain = |text: char, out: &mut Vec<(bool, String)>| match out.last_mut() {
        Some((true, last)) => last.push(text),
        _ => out.push((true, text.into())),
    };
    let mut rest = pattern.chars().peekable();
    while let Some(c) = rest.next() {
        if c == '\'' {
            if rest.next_if_eq(&'\'').is_some() {
                plain('\'', &mut out);
                continue;
            }
            while let Some(c) = rest.next() {
                if c == '\'' && rest.next_if_eq(&'\'').is_none() {
                    break;
                }
                plain(c, &mut out);
            }
            continue;
        }
        if matches!(c, 'a' | 'A') {
            let ahead: String = rest.clone().take(4).collect();
            if ahead.eq_ignore_ascii_case("m/pm") {
                out.push((false, "am/pm".into()));
                rest.nth(3);
                continue;
            }
        }
        if !matches!(c, 'd' | 'D' | 'M' | 'y' | 'Y' | 'H' | 'h' | 'm' | 's') {
            plain(c, &mut out);
            continue;
        }
        let c = match c {
            'D' => 'd',
            'Y' => 'y',
            c => c,
        };
        let mut piece = String::from(c);
        while rest
            .next_if(|m| *m == c || c == 'd' && *m == 'D' || c == 'y' && *m == 'Y')
            .is_some()
        {
            piece.push(c);
        }
        let most = match c {
            'd' | 'M' | 'y' => 4,
            _ => 2,
        };
        piece.truncate(most);
        if piece == "y" || piece == "yyy" {
            piece = if piece.len() == 1 { "yy" } else { "yyyy" }.into();
        }
        out.push((false, piece));
    }
    out
}

/// The pattern again, with quotes only around letters.
pub(crate) fn pattern_said(pieces: &[(bool, String)]) -> String {
    let mut out = String::new();
    for (plain, text) in pieces {
        if !plain {
            out.push_str(text);
            continue;
        }
        let mut open = false;
        for c in text.chars() {
            if c == '\'' {
                out.push_str("''");
                continue;
            }
            if c.is_alphabetic() != open {
                out.push('\'');
                open = !open;
            }
            out.push(c);
        }
        if open {
            out.push('\'');
        }
    }
    out
}

/// What one run may say: no control characters, and formatting only where it shows.
fn plainly(run: &mut Run) {
    if run.text.contains(unwritable) {
        run.text.retain(|c| !unwritable(c));
    }
    if run.link == "#" {
        run.link.clear();
    }
    match run.kind.as_str() {
        "field" => {
            if let Some(pattern) = run.format.get_mut("pattern") {
                *pattern = pattern_said(&pattern_pieces(pattern));
            }
        }
        "text" | "reference" => {}
        "image" => run.format.retain(|key, _| key == "wrap"),
        "equation" => {
            run.format.clear();
            if let Some(math) = crate::mathml::from_text(&run.target) {
                let display = run.target.contains("display=\"block\"");
                run.target = crate::mathml::write(&math, display);
                run.text = crate::mathml::words(&math);
            }
        }
        _ => run.format.clear(),
    }
}

fn visit(text: &mut OfficeText, change: &mut dyn FnMut(&mut Run)) {
    fn walk(blocks: &mut [Block], change: &mut dyn FnMut(&mut Run)) {
        for block in blocks {
            block.runs.iter_mut().for_each(&mut *change);
            for cell in block.rows.iter_mut().flat_map(|r| &mut r.cells) {
                walk(&mut cell.blocks, change);
            }
            walk(&mut block.blocks, change);
        }
    }
    walk(&mut text.blocks, change);
    for note in &mut text.notes {
        walk(&mut note.blocks, change);
    }
    for comment in &mut text.comments {
        walk(&mut comment.blocks, change);
    }
    for section in &mut text.sections {
        for zone in section.zones_mut() {
            walk(zone, change);
        }
    }
}

const DISPLAY: &str = "display=\"block\"";

/// Joins runs and gives figures, captions and cells their one shape.
fn shape(blocks: &mut Vec<Block>, roles: &HashMap<String, String>, cell: bool) {
    let role = |b: &Block| roles.get(&b.style).map_or("", String::as_str);
    let captions = roles.iter().filter(|(_, role)| *role == "caption");
    let own = captions.map(|(id, _)| id.clone()).min();
    let mut found = Vec::with_capacity(blocks.len());
    for mut block in std::mem::take(blocks) {
        // What stands in a figure is a caption, by its style or for want of another.
        let inside = if block.kind == "figure" {
            std::mem::take(&mut block.blocks)
        } else {
            Vec::new()
        };
        found.push(block);
        for mut caption in inside {
            if caption.style.is_empty() && caption.kind == "paragraph" {
                match &own {
                    Some(id) => caption.style.clone_from(id),
                    None => caption.kind = "caption".into(),
                }
            }
            found.push(caption);
        }
    }
    let mut rest = found.into_iter().peekable();
    while let Some(mut block) = rest.next() {
        for run in &mut block.runs {
            run.bookmarks.sort();
            run.bookmarks.dedup();
            run.comments.sort();
            run.comments.dedup();
        }
        block.runs = joined(std::mem::take(&mut block.runs));
        match block.kind.as_str() {
            "paragraph" if block.list.is_empty() && block.only("image") => {
                block.kind = "figure".into();
            }
            "paragraph"
                if block.list.is_empty()
                    && block.only("equation")
                    && block.runs[0].target.contains(DISPLAY) =>
            {
                block.kind = "equation".into();
            }
            "equation" | "figure" if !block.list.is_empty() => block.kind = "paragraph".into(),
            "equation" if block.only("equation") && !block.runs[0].target.contains(DISPLAY) => {
                let shown = format!("<math {DISPLAY} ");
                block.runs[0].target = block.runs[0].target.replacen("<math ", &shown, 1);
                plainly(&mut block.runs[0]);
            }
            // The look of a paragraph that is only a break is not seen.
            "paragraph" if block.list.is_empty() && block.only_a_break() => {
                block = Block::new("page-break");
            }
            "figure" if !block.only("image") => block.kind = "paragraph".into(),
            "equation" if !block.only("equation") => block.kind = "paragraph".into(),
            "kept" if !block.only("kept") => block.kind = "paragraph".into(),
            _ => {}
        }
        if block.kind == "equation"
            && block
                .format
                .get("align")
                .is_some_and(|a| a == "center" || a == "justify")
        {
            block.format.remove("align");
        }
        if block.kind == "list-item" && block.list.is_empty() {
            block.kind = "paragraph".into();
        }
        if block.list.is_empty() {
            block.list_level = 0;
            block.restart = -1;
            block.checked = false;
        } else {
            block.list_level = block.list_level.clamp(1, 9);
        }
        if block.kind == "heading" {
            block.level = block.level.clamp(1, 9);
        }
        if block.kind == "figure" && block.blocks.is_empty() && block.deleted.is_empty() {
            let caption = rest.peek().is_some_and(|b| {
                b.kind == "caption" || b.kind == "paragraph" && role(b) == "caption"
            });
            if caption {
                block.blocks.extend(rest.next());
                block.blocks[0].kind = "paragraph".into();
            }
        }
        // Between a picture and a table, a caption that counts tables is the table's.
        if block.kind == "figure"
            && block.blocks.len() == 1
            && !block.blocks[0].style.is_empty()
            && block.blocks[0].counts_tables()
            && rest.peek().is_some_and(|b| b.kind == "table")
        {
            let caption = block.blocks.remove(0);
            shape_into(blocks, block, roles);
            block = caption;
        }
        if block.kind == "caption" {
            block.kind = "paragraph".into();
        }
        shape_into(blocks, block, roles);
    }
    if cell {
        if blocks.len() == 1 && blocks[0].blank() {
            blocks.clear();
        }
        let ends = blocks.len();
        if ends >= 2 && blocks[ends - 1].blank() && blocks[ends - 2].kind == "table" {
            blocks.pop();
        }
    }
}

fn joined(found: Vec<Run>) -> Vec<Run> {
    // A place that only marks where something begins or ends is not needed beside a run that is
    // marked with the same.
    let covers = |run: Option<&Run>, by: &Run| {
        run.is_some_and(|r| {
            by.bookmarks.iter().all(|b| r.bookmarks.contains(b))
                && by.comments.iter().all(|c| r.comments.contains(c))
        })
    };
    let mut runs: Vec<Run> = Vec::with_capacity(found.len());
    let mut found = found.into_iter().filter(|r| !r.nothing()).peekable();
    while let Some(run) = found.next() {
        let empty = run.kind == "text" && run.text.is_empty();
        if empty && (covers(runs.last(), &run) || covers(found.peek(), &run)) {
            continue;
        }
        match runs.last_mut() {
            Some(last) if last.joins(&run) => last.text.push_str(&run.text),
            _ => runs.push(run),
        }
    }
    runs
}

fn shape_into(out: &mut Vec<Block>, mut block: Block, roles: &HashMap<String, String>) {
    if block.columns.iter().all(|w| *w == 0.0) {
        block.columns.clear();
    }
    let rows = block.rows.len();
    for (at, row) in block.rows.iter_mut().enumerate() {
        for cell in &mut row.cells {
            cell.row_span = cell.row_span.min(rows - at);
        }
    }
    crate::looks::settle_table(&mut block);
    if !block.columns.is_empty() {
        let count = crate::docx_write::columns(&block).min(1000);
        if block.columns.len() < count {
            block.columns.resize(count, 0.0);
        }
    }
    if block.kind == "contents" {
        for entry in &mut block.blocks {
            entry.kind = "paragraph".into();
            let role = roles.get(&entry.style).map_or("", String::as_str);
            let level = role.strip_prefix("contents-").and_then(|n| n.parse().ok());
            entry.level = level.unwrap_or(entry.level).clamp(1, 9);
        }
    }
    for row in &mut block.rows {
        for cell in &mut row.cells {
            cell.column_span = cell.column_span.max(1);
            cell.row_span = cell.row_span.max(1);
            shape(&mut cell.blocks, roles, true);
        }
    }
    shape(&mut block.blocks, roles, false);
    out.push(block);
}

/// The new numbers of what is met, in the order it is met.
#[derive(Default)]
struct Order {
    notes: Vec<(String, String)>,
    comments: Vec<String>,
    /// The changes that were, by id: who and when.
    known: HashMap<String, (String, String)>,
    changes: Vec<Change>,
    /// The insertion and the deletion the piece before was part of.
    last: [Option<usize>; 2],
    images: Vec<usize>,
    kept: Vec<usize>,
    lists: Vec<String>,
    footnotes: usize,
    endnotes: usize,
    seen_images: HashMap<usize, usize>,
    seen_lists: HashMap<String, usize>,
    seen_comments: std::collections::HashSet<String>,
    seen_notes: HashMap<String, String>,
}

impl Order {
    fn list(&mut self, old: &str) -> String {
        if let Some(at) = self.seen_lists.get(old) {
            return at.to_string();
        }
        self.lists.push(old.to_owned());
        self.seen_lists.insert(old.to_owned(), self.lists.len());
        self.lists.len().to_string()
    }

    /// One change is a stretch without a gap by one person at one time.
    fn change(&mut self, id: &mut String, kind: &'static str) {
        let slot = usize::from(kind == "delete");
        if id.is_empty() {
            self.last[slot] = None;
            return;
        }
        let (author, date) = self.known.get(id).cloned().unwrap_or_default();
        let at = match self.last[slot] {
            Some(at) if self.changes[at].author == author && self.changes[at].date == date => at,
            _ => {
                self.changes.push(Change {
                    id: (self.changes.len() + 1).to_string(),
                    kind: kind.to_owned(),
                    author,
                    date,
                });
                self.changes.len() - 1
            }
        };
        self.last[slot] = Some(at);
        id.clone_from(&self.changes[at].id);
    }

    fn story(&mut self, blocks: &mut [Block]) {
        self.last = [None; 2];
        self.blocks(blocks);
    }

    fn blocks(&mut self, blocks: &mut [Block]) {
        for block in blocks {
            if !block.list.is_empty() {
                block.list = self.list(&block.list);
            }
            for run in &mut block.runs {
                self.run(run);
            }
            self.change(&mut block.inserted, "insert");
            self.change(&mut block.deleted, "delete");
            for row in &mut block.rows {
                for (key, kind) in [("inserted", "insert"), ("deleted", "delete")] {
                    if let Some(id) = row.format.get_mut(key) {
                        self.change(id, kind);
                    }
                }
                for cell in &mut row.cells {
                    self.blocks(&mut cell.blocks);
                }
            }
            self.blocks(&mut block.blocks);
        }
    }

    fn run(&mut self, run: &mut Run) {
        self.change(&mut run.inserted, "insert");
        self.change(&mut run.deleted, "delete");
        for id in &run.comments {
            if self.seen_comments.insert(id.clone()) {
                self.comments.push(id.clone());
            }
        }
        match run.kind.as_str() {
            "footnote" | "endnote" => {
                if let Some(new) = self.seen_notes.get(&run.target) {
                    run.target.clone_from(new);
                    return;
                }
                let count = if run.kind == "footnote" {
                    &mut self.footnotes
                } else {
                    &mut self.endnotes
                };
                *count += 1;
                let new = format!("{}-{count}", run.kind);
                self.seen_notes.insert(run.target.clone(), new.clone());
                self.notes
                    .push((std::mem::replace(&mut run.target, new.clone()), new));
            }
            "image" => {
                let old = usize::try_from(run.item).unwrap_or(usize::MAX);
                let at = *self.seen_images.entry(old).or_insert_with(|| {
                    self.images.push(old);
                    self.images.len() - 1
                });
                run.item = at as i64;
            }
            "kept" => {
                self.kept
                    .push(usize::try_from(run.item).unwrap_or(usize::MAX));
                run.item = self.kept.len() as i64 - 1;
            }
            _ => {}
        }
    }
}
