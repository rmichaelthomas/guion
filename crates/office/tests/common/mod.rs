//! Packages in memory, and the made-up documents the tests write.
#![allow(dead_code)]

use std::collections::BTreeMap;

use guion_office::text::*;
use guion_office::{Error, Parts};

#[derive(Clone, Default)]
pub struct Package(pub BTreeMap<String, Vec<u8>>);

impl Package {
    pub fn of(parts: Vec<(String, Vec<u8>)>) -> Package {
        let count = parts.len();
        let package = Package(parts.into_iter().collect());
        assert_eq!(count, package.0.len(), "a part is written twice");
        package
    }

    /// The parts of a zip file.
    pub fn open(data: &[u8]) -> Package {
        let two = |at: usize| usize::from(data[at]) | usize::from(data[at + 1]) << 8;
        let four = |at: usize| two(at) | two(at + 2) << 16;
        let end = data
            .windows(4)
            .rposition(|w| w == b"PK\x05\x06")
            .expect("an end record");
        let mut at = four(end + 16);
        let mut out = BTreeMap::new();
        for _ in 0..two(end + 10) {
            let (method, packed, length) = (two(at + 10), four(at + 20), four(at + 24));
            let name = String::from_utf8(data[at + 46..at + 46 + two(at + 28)].to_vec()).unwrap();
            let local = four(at + 42);
            let from = local + 30 + two(local + 26) + two(local + 28);
            let raw = &data[from..from + packed];
            let content = if method == 0 {
                raw.to_vec()
            } else {
                guion_deflate::inflate_raw(raw, length as u64).expect("deflate")
            };
            if !name.ends_with('/') {
                out.insert(name, content);
            }
            at += 46 + two(at + 28) + two(at + 30) + two(at + 32);
        }
        Package(out)
    }
}

impl Parts for Package {
    fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    fn read(&mut self, name: &str, limit: usize) -> Result<Option<Vec<u8>>, Error> {
        match self.0.get(name) {
            Some(data) if data.len() > limit => Err(Error::limit("bytes")),
            found => Ok(found.cloned()),
        }
    }

    fn names(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }
}

pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: usize) -> usize {
        (self.next() >> 11) as usize % n
    }

    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    pub fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len())]
    }

    fn words(&mut self) -> String {
        let pieces = [
            "a", "Z", "0", " ", "  ", "&", "<", ">", "\"", "'", "\n", "\t", "é", "漢", "😀",
            "_x0041_", "rent", " and ", "]]>", "\u{a0}", "שלום", "%1", "\u{ad}", "\u{2011}",
        ];
        let count = 1 + self.below(7);
        (0..count).map(|_| self.pick(&pieces)).collect()
    }

    fn name(&mut self) -> String {
        self.pick(&["Ana", "B. Òkè & Co", "李", "\"Q\" <q>"]).into()
    }

    fn date(&mut self) -> String {
        self.pick(&["", "2026-01-02T03:04:05Z", "2025-11-30T23:59:59Z"])
            .into()
    }
}

const MATH: [&str; 6] = [
    "<mfrac><mn>1</mn><mi>x</mi></mfrac>",
    "<mrow><mi>a</mi><mo>+</mo><msup><mi>b</mi><mn>2</mn></msup></mrow>",
    "<msqrt><mi>x</mi><mo>−</mo><mn>1</mn></msqrt>",
    "<munderover><mo>∑</mo><mrow><mi>i</mi><mo>=</mo><mn>1</mn></mrow><mi>n</mi></munderover><mi>i</mi>",
    "<mrow><mo fence=\"true\">(</mo><mtable><mtr><mtd><mn>1</mn></mtd><mtd><mn>0</mn></mtd></mtr></mtable><mo fence=\"true\">)</mo></mrow>",
    "<mroot><mi>x</mi><mn>3</mn></mroot><mtext> when true</mtext>",
];

/// A document with a little of everything, the same for the same seed.
pub struct Maker {
    pub random: Random,
    pub text: OfficeText,
    bookmarks: usize,
    /// Leaves out what `.odt` has no form for.
    plain: bool,
    in_note: bool,
}

impl Maker {
    pub fn document(seed: u64, plain: bool) -> OfficeText {
        let mut maker = Maker {
            random: Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            text: OfficeText::default(),
            bookmarks: 0,
            plain,
            in_note: false,
        };
        maker.fill();
        maker.text.tidy();
        maker.text
    }

    fn put(&mut self, format: &mut Format, key: &str, odds: usize, values: &[&str]) {
        if self.random.one_in(odds) {
            let value = self.random.pick(values);
            format.insert(key.into(), value.into());
        }
    }

    fn run_format(&mut self, odds: usize) -> Format {
        let mut f = Format::new();
        let both = ["true", "true", "false"];
        for key in [
            "bold",
            "italic",
            "underline",
            "strike",
            "small_caps",
            "all_caps",
            "hidden",
        ] {
            self.put(&mut f, key, odds, &both);
        }
        if !self.plain {
            self.put(&mut f, "rtl", odds, &["true"]);
        }
        self.put(&mut f, "position", odds, &["super", "sub", "normal"]);
        self.put(&mut f, "color", odds, &["#123456", "#ff0000"]);
        self.put(&mut f, "highlight", odds, &["#ffff00", "#eeddcc", "none"]);
        self.put(&mut f, "size", odds, &["10.5", "24", "7"]);
        self.put(&mut f, "letter_spacing", odds * 2, &["0.5", "-1", "2.05"]);
        self.put(&mut f, "font", odds, &["Georgia", "IBM Plex Sans"]);
        self.put(&mut f, "language", odds, &["en-GB", "fr", "zh-Hant-TW"]);
        f
    }

    fn paragraph_format(&mut self, odds: usize) -> Format {
        let mut f = Format::new();
        self.put(
            &mut f,
            "align",
            odds,
            &["start", "end", "center", "justify"],
        );
        self.put(&mut f, "direction", odds, &["rtl", "ltr"]);
        for key in ["indent_left", "indent_right", "space_before", "space_after"] {
            self.put(&mut f, key, odds, &["0", "18", "7.05", "36.5"]);
        }
        self.put(&mut f, "indent_first", odds, &["18", "-9", "0"]);
        self.put(
            &mut f,
            "line_height",
            odds,
            &["1", "1.15", "1.5", "=14", ">=12.5"],
        );
        for key in [
            "keep_next",
            "keep_together",
            "page_break_before",
            "contextual_spacing",
        ] {
            self.put(&mut f, key, odds * 2, &["true", "false"]);
        }
        self.put(&mut f, "background", odds, &["#fafafa"]);
        for side in ["top", "left", "bottom", "right"] {
            self.line(&mut f, side, odds * 2, true);
        }
        if self.random.one_in(odds * 2) {
            let line = f.get("border_top").filter(|t| *t != "none").cloned();
            let line = line.unwrap_or_else(|| "none".into());
            f.insert("border_between".into(), line);
        } else if !self.plain {
            self.line(&mut f, "between", odds * 3, true);
        }
        self.put(
            &mut f,
            "tabs",
            odds,
            &[
                "72 left",
                "36 left; 234 center; 468 right dots",
                "-9 left; 100.05 decimal dashes",
                "468 right line",
                "none",
            ],
        );
        f
    }

    fn line(&mut self, f: &mut Format, side: &str, odds: usize, far: bool) {
        let mut lines = vec![
            "single 0.5 #000000",
            "single 1.5 #1f4e79",
            "double 0.75 #cc0000",
            "dashed 0.38 #808080",
            "dotted 3 #000000",
            "none",
        ];
        if far {
            lines.extend(["single 0.5 #000000 4", "double 0.25 #00ff00 31"]);
        }
        self.put(f, &format!("border_{side}"), odds, &lines);
    }

    fn padding(&mut self, f: &mut Format, odds: usize) {
        for side in ["top", "left", "bottom", "right"] {
            let key = format!("padding_{side}");
            self.put(f, &key, odds, &["0", "3", "5.4", "12"]);
        }
    }

    fn change(&mut self, kind: &str) -> String {
        let id = format!("ch{}", self.text.changes.len());
        let (author, date) = (self.random.name(), self.random.date());
        self.text.changes.push(Change {
            id: id.clone(),
            kind: kind.into(),
            author,
            date,
        });
        id
    }

    fn runs(&mut self, body: bool) -> Vec<Run> {
        let mut out = Vec::new();
        for _ in 0..self.random.below(5) {
            let mut run = Run::text(self.random.words());
            run.format = self.run_format(14);
            if self.random.one_in(12) {
                run.format.insert("style".into(), "Strong Word".into());
            } else if self.random.one_in(12) {
                run.format.insert("code".into(), "true".into());
            }
            match self.random.below(22) {
                0 => {
                    run.kind = "field".into();
                    let mut targets =
                        vec!["page", "pages", "date", "date-fixed", "title", "author"];
                    targets.push("=SEQ Figure \\* ARABIC");
                    if !self.plain {
                        targets.push("=STYLEREF \"Heading 1\"");
                    }
                    run.target = self.random.pick(&targets).into();
                    run.text = "12".into();
                    if run.target.starts_with("date") {
                        let (pattern, said) = [
                            ("", "26 December 2026"),
                            ("d MMMM yyyy", "1 March 2024"),
                            ("yyyy-MM-dd", "2026-02-28"),
                            ("dddd 'the' dd/MM/yy HH:mm", "Friday the 06/03/26 09:05"),
                        ][self.random.below(4)];
                        run.text = said.into();
                        if !pattern.is_empty() {
                            run.format.insert("pattern".into(), pattern.into());
                        }
                    }
                }
                1 if self.bookmarks > 0 => {
                    run.kind = "reference".into();
                    let at = self.random.below(self.bookmarks);
                    let page = if self.random.one_in(2) { "page:" } else { "" };
                    run.target = format!("{page}mark_{at}");
                    run.text = "see".into();
                }
                2 if body && !self.in_note => {
                    let kind = self.random.pick(&["footnote", "endnote"]);
                    let id = format!("n{}", self.text.notes.len());
                    self.in_note = true;
                    self.text.notes.push(Note {
                        id: id.clone(),
                        kind: kind.into(),
                        blocks: Vec::new(),
                    });
                    let at = self.text.notes.len() - 1;
                    self.text.notes[at].blocks = self.simple(2);
                    self.in_note = false;
                    run = Run {
                        kind: kind.into(),
                        target: id,
                        ..Run::default()
                    };
                }
                3 => {
                    let item = self.random.below(3);
                    while self.text.images.len() <= item {
                        let at = self.text.images.len() as u8;
                        self.text.images.push(Image {
                            content_type: ["image/png", "image/jpeg", "image/svg+xml"]
                                [usize::from(at)]
                            .into(),
                            data: vec![at; 9],
                        });
                    }
                    run = Run {
                        kind: "image".into(),
                        item: item as i64,
                        width: 120.0,
                        height: 80.5,
                        alt: if self.random.one_in(2) {
                            "A \"lease\" & key".into()
                        } else {
                            String::new()
                        },
                        ..Run::default()
                    };
                    self.put(&mut run.format, "wrap", 3, &["left", "right"]);
                }
                4 => {
                    let at = self.random.below(MATH.len());
                    let shown = if self.random.one_in(2) {
                        " display=\"block\""
                    } else {
                        ""
                    };
                    run = Run {
                        kind: "equation".into(),
                        target: format!(
                            "<math xmlns=\"http://www.w3.org/1998/Math/MathML\"{shown}>{}</math>",
                            MATH[at]
                        ),
                        ..Run::default()
                    };
                }
                5 if !self.plain => {
                    run = Run {
                        kind: self.random.pick(&["page-break", "column-break"]).into(),
                        ..Run::default()
                    }
                }
                _ => {}
            }
            if self.random.one_in(9) {
                run.link = self
                    .random
                    .pick(&[
                        "https://example.org/?a=1&b=2",
                        "#mark_0",
                        "mailto:a@example.org",
                    ])
                    .into();
            }
            if body && self.random.one_in(9) {
                run.inserted = self.change("insert");
            }
            if body && self.random.one_in(9) && run.kind == "text" {
                run.deleted = self.change("delete");
            }
            out.push(run);
        }
        if self.random.one_in(4) && !out.is_empty() {
            let from = self.random.below(out.len());
            let name = format!("mark_{}", self.bookmarks);
            self.bookmarks += 1;
            for run in &mut out[from..] {
                run.bookmarks.push(name.clone());
            }
        }
        if body && !self.in_note && self.random.one_in(5) && !out.is_empty() {
            let from = self.random.below(out.len());
            let id = format!("m{}", self.text.comments.len());
            for run in &mut out[from..] {
                run.comments.push(id.clone());
            }
            self.comment(id, String::new());
        }
        out
    }

    fn comment(&mut self, id: String, parent: String) {
        let (author, date) = (self.random.name(), self.random.date());
        let resolved = self.random.one_in(3);
        let held = std::mem::replace(&mut self.in_note, true);
        let blocks = self.simple(2);
        self.in_note = held;
        let answered = parent.is_empty() && self.random.one_in(2);
        self.text.comments.push(Comment {
            id: id.clone(),
            author,
            date,
            parent,
            resolved,
            blocks,
        });
        if answered {
            for at in 0..1 + self.random.below(2) {
                self.comment(format!("{id}a{at}"), id.clone());
            }
        }
    }

    fn paragraph(&mut self, body: bool) -> Block {
        let mut block = Block::paragraph(self.runs(body));
        if self.random.one_in(4) {
            block.style = self
                .random
                .pick(&["Quote", "My Style_2", "Caption", "Title"])
                .into();
        }
        block.format = self.paragraph_format(9);
        block
    }

    fn simple(&mut self, most: usize) -> Vec<Block> {
        let count = self.random.below(most + 1);
        (0..count).map(|_| self.paragraph(false)).collect()
    }

    fn list(&mut self, out: &mut Vec<Block>, body: bool) {
        let list = self.random.pick(&["one", "two", "three"]).to_owned();
        let mut level = 1;
        for at in 0..1 + self.random.below(5) {
            let mut block = Block::new("list-item");
            block.runs = self.runs(body);
            block.format = self.paragraph_format(20);
            block.list.clone_from(&list);
            block.list_level = level;
            block.checked = self.random.one_in(3);
            if self.random.one_in(6) || at == 0 && self.random.one_in(2) {
                block.restart = 1 + self.random.below(4) as i64;
            }
            if self.random.one_in(9) {
                block.kind = "heading".into();
                block.level = level;
            } else if self.plain && at > 0 && self.random.one_in(7) {
                block.kind = "paragraph".into();
                block.restart = -1;
                block.checked = out.last().is_some_and(|b| b.checked);
            }
            out.push(block);
            level = (level + self.random.below(3)).saturating_sub(1).clamp(1, 9);
        }
    }

    fn table(&mut self, depth: usize) -> Block {
        let mut block = Block::new("table");
        let wide = 1 + self.random.below(4);
        let tall = 1 + self.random.below(4);
        if self.random.one_in(2) {
            block.columns = (0..wide).map(|at| 50.0 + at as f64 * 12.5).collect();
        }
        self.put(&mut block.format, "borders", 2, &["all", "none"]);
        self.put(&mut block.format, "align", 4, &["center", "end"]);
        self.put(&mut block.format, "width", 6, &["50%", "100%", "33.34%"]);
        self.put(&mut block.format, "indent_left", 6, &["18", "-5.4"]);
        self.padding(&mut block.format, 12);
        for side in ["top", "left", "bottom", "right", "inside_h", "inside_v"] {
            self.line(&mut block.format, side, 20, false);
        }
        if self.random.one_in(3) {
            block.style = "Grid".into();
        }
        let mut under = vec![0usize; wide];
        for at in 0..tall {
            let mut row = Row::default();
            self.put(&mut row.format, "height", 6, &["=20", ">=36.5"]);
            self.put(&mut row.format, "keep_together", 6, &["true"]);
            if at == 0 {
                self.put(&mut row.format, "header", 2, &["true"]);
            }
            if !self.plain && self.random.one_in(12) {
                let id = self.change("insert");
                row.format.insert("inserted".into(), id);
            }
            let mut column = 0;
            while column < wide {
                if under[column] > 0 {
                    under[column] -= 1;
                    column += 1;
                    continue;
                }
                let free = under[column..].iter().take_while(|u| **u == 0).count();
                let span = 1 + self.random.below(free.min(2));
                let down = 1 + self.random.below((tall - at).min(2));
                let mut cell = Cell {
                    blocks: if depth > 0 && self.random.one_in(9) {
                        let inner = self.table(depth - 1);
                        let after = self.paragraph(false);
                        vec![inner, after]
                    } else {
                        self.simple(2)
                    },
                    column_span: span,
                    row_span: down,
                    format: Format::new(),
                };
                self.put(&mut cell.format, "background", 5, &["#e0ffe0"]);
                self.put(&mut cell.format, "align", 5, &["middle", "bottom"]);
                self.put(&mut cell.format, "borders", 7, &["all", "none"]);
                for side in ["top", "left", "bottom", "right"] {
                    self.line(&mut cell.format, side, 9, false);
                }
                self.padding(&mut cell.format, 12);
                row.cells.push(cell);
                for left in &mut under[column..column + span] {
                    *left = down - 1;
                }
                column += span;
            }
            // A row with nothing of its own is a row under others.
            block.rows.push(row);
        }
        block
    }

    fn zone(&mut self) -> Vec<Block> {
        if self.random.one_in(3) {
            Vec::new()
        } else {
            self.simple(2)
        }
    }

    fn section(&mut self, first: bool) -> Section {
        let mut s = Section::new();
        if self.random.one_in(3) {
            (s.width, s.height) = (841.9, 595.3);
            s.orientation = "landscape".into();
        }
        if self.random.one_in(2) {
            (s.margin_top, s.margin_left) = (90.0, 54.05);
        }
        if self.random.one_in(3) {
            s.columns = 2 + self.random.below(2);
            s.column_gap = 24.0;
        }
        if self.random.one_in(4) {
            s.page_start = 1 + self.random.below(5) as i64;
        }
        if !first && !self.plain {
            s.start = self
                .random
                .pick(&["next-page", "odd-page", "even-page", "continuous"])
                .into();
        }
        s.first_page_different = self.random.one_in(3);
        s.even_pages_different = self.plain && self.random.one_in(3);
        s.header = self.zone();
        s.footer = self.zone();
        s.first_header = self.zone();
        s.first_footer = self.zone();
        s.even_header = self.zone();
        s.even_footer = self.zone();
        s
    }

    fn styles(&mut self) {
        let mut add = |id: &str, role: &str, kind: &str, based: &str, format: Format| {
            self.text.styles.push(Style {
                id: id.into(),
                name: id.into(),
                role: role.into(),
                kind: kind.into(),
                based_on: based.into(),
                next: String::new(),
                format,
            });
        };
        let f = |items: &[(&str, &str)]| -> Format {
            items
                .iter()
                .map(|(k, v)| ((*k).into(), (*v).into()))
                .collect()
        };
        add(
            "Normal",
            "body",
            "paragraph",
            "",
            f(&[("space_after", "8")]),
        );
        add(
            "Heading1",
            "heading-1",
            "paragraph",
            "Normal",
            f(&[("size", "20"), ("bold", "true"), ("keep_next", "true")]),
        );
        add(
            "Quote",
            "quote",
            "paragraph",
            "Normal",
            f(&[
                ("italic", "true"),
                ("indent_left", "18"),
                ("tabs", "36 left"),
            ]),
        );
        add(
            "Caption",
            "caption",
            "paragraph",
            "Normal",
            f(&[
                ("tabs", "72 left; 144 right"),
                ("border_bottom", "single 1 #336699 2"),
            ]),
        );
        add(
            "Title",
            "title",
            "paragraph",
            "Normal",
            f(&[("size", "28")]),
        );
        add(
            "My Style_2",
            "",
            "paragraph",
            "Quote",
            f(&[("color", "#223344"), ("outline", "2")]),
        );
        add(
            "Strong Word",
            "",
            "character",
            "",
            f(&[("bold", "true"), ("color", "#880000")]),
        );
        let grid: &[(&str, &str)] = if self.plain {
            &[("align", "center")]
        } else {
            &[
                ("borders", "all"),
                ("background", "#eeeeee"),
                ("padding_left", "5.4"),
                ("space_after", "0"),
                ("bold", "true"),
            ]
        };
        add("Grid", "", "table", "", f(grid));
        if self.random.one_in(2) {
            self.text.styles.last_mut().unwrap().name = "A grid & more".into();
        }
        if self.random.one_in(2) {
            self.text.styles[0].next = "Quote".into();
        }
    }

    fn lists(&mut self) {
        for id in ["one", "two", "three"] {
            let mut levels = Vec::new();
            for at in 0..9usize {
                let kind = match id {
                    "one" => "bullet",
                    "two" => "number",
                    _ => "check",
                };
                let n = at + 1;
                let text = match (kind, self.random.below(4)) {
                    ("bullet", _) => ["•", "◦", "▪"][at % 3].to_owned(),
                    ("check", _) => "☐".to_owned(),
                    (_, 0) => format!("({n}) %{n}."),
                    (_, 1) if at > 0 => format!("%{at}.%{n}"),
                    (_, 2) if at > 1 => format!("%1-%{n})"),
                    _ => format!("%{n}."),
                };
                let mut formats = vec![
                    "decimal",
                    "lower-letter",
                    "upper-letter",
                    "lower-roman",
                    "upper-roman",
                ];
                if !self.plain {
                    formats.push("decimal-zero");
                }
                levels.push(Level {
                    kind: kind.into(),
                    format: if kind == "number" {
                        self.random.pick(&formats).into()
                    } else {
                        String::new()
                    },
                    text,
                    start: if kind == "number" {
                        1 + self.random.below(3) as i64
                    } else {
                        1
                    },
                    indent: 18.0 * n as f64,
                    hanging: 18.0,
                });
            }
            self.text.lists.push(List {
                id: id.into(),
                levels,
            });
        }
    }

    fn fill(&mut self) {
        self.styles();
        self.lists();
        let names = [
            "title",
            "subject",
            "creator",
            "description",
            "keywords",
            "language",
            "category",
            "company",
            "application",
            "last_modified_by",
        ];
        for name in names {
            if self.random.one_in(3) {
                self.text
                    .properties
                    .insert(name.into(), "Lease & more".into());
            }
        }
        if self.random.one_in(3) {
            self.text
                .properties
                .insert("created".into(), "2026-01-02T03:04:05Z".into());
        }
        if self.random.one_in(2) {
            self.text.defaults = self.run_format(6);
            self.text.defaults.remove("hidden");
            self.text.defaults.remove("rtl");
            self.text.defaults.remove("highlight");
        }
        let first = self.section(true);
        self.text.sections.push(first);
        let mut out = Vec::new();
        for _ in 0..1 + self.random.below(8) {
            match self.random.below(13) {
                12 => {
                    self.text.images.push(Image {
                        content_type: "image/gif".into(),
                        data: vec![7; 5],
                    });
                    let mut block = Block::new("figure");
                    block.runs.push(Run {
                        kind: "image".into(),
                        item: self.text.images.len() as i64 - 1,
                        width: 50.0,
                        height: 40.0,
                        ..Run::default()
                    });
                    if self.random.one_in(2) {
                        let mut caption = self.paragraph(true);
                        let words = self.random.pick(&["Table 1", "Figure 1"]);
                        caption.runs.insert(0, Run::text(words));
                        caption.style = self.random.pick(&["Caption", "", "Quote"]).into();
                        block.blocks.push(caption);
                    }
                    out.push(block);
                    if self.random.one_in(2) {
                        let table = self.table(0);
                        out.push(table);
                    }
                }
                0 | 1 => {
                    let mut block = self.paragraph(true);
                    block.kind = "heading".into();
                    block.level = 1 + self.random.below(3);
                    block.style = if block.level == 1 {
                        "Heading1".into()
                    } else {
                        String::new()
                    };
                    out.push(block);
                }
                2 | 3 => self.list(&mut out, true),
                4 => {
                    let table = self.table(1);
                    out.push(table);
                    let after = self.paragraph(true);
                    out.push(after);
                }
                5 => out.push(Block::new("page-break")),
                6 => {
                    let section = self.section(false);
                    self.text.sections.push(section);
                    out.push(Block::new("section-break"));
                }
                7 => {
                    let mut block = Block::new("contents");
                    block.format.insert(
                        "levels".into(),
                        self.random.pick(&["1-3", "1-2", "1-9"]).into(),
                    );
                    if self.random.one_in(2) {
                        block.runs = vec![Run::text("Contents")];
                    }
                    for at in 0..self.random.below(4) {
                        let mut entry = Block::paragraph(vec![Run {
                            link: "#mark_0".into(),
                            ..Run::text(format!("Part {at}\t{at}"))
                        }]);
                        entry.level = 1 + self.random.below(3);
                        block.blocks.push(entry);
                    }
                    out.push(block);
                }
                _ => {
                    let mut block = self.paragraph(true);
                    if self.random.one_in(9) {
                        block.inserted = self.change("insert");
                    }
                    if !self.plain && self.random.one_in(9) {
                        block.deleted = self.change("delete");
                    }
                    out.push(block);
                }
            }
        }
        self.text.blocks = out;
    }
}

/// The first place two printed documents differ, with a little around it.
pub fn difference(a: &OfficeText, b: &OfficeText) -> String {
    let (a, b) = (format!("{a:#?}"), format!("{b:#?}"));
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let at = a
        .iter()
        .zip(&b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let near = |lines: &[&str]| {
        let quiet = [
            ": \"\",", ": [],", ": {},", ": 0,", ": 0.0,", ": -1,", ": false,",
        ];
        let from = at.saturating_sub(40);
        lines[from..(at + 25).min(lines.len())]
            .iter()
            .enumerate()
            .filter(|(i, l)| from + i == at || !quiet.iter().any(|q| l.ends_with(q)))
            .map(|(i, l)| format!("{} {l}", if from + i == at { ">" } else { " " }))
            .collect::<Vec<_>>()
            .join("\n")
    };
    format!("--- was\n{}\n--- is\n{}", near(&a), near(&b))
}
