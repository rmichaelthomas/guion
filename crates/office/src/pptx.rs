//! PresentationML (`.pptx`).

use guion_sort::ColdSort as _;
use std::collections::HashMap;

use crate::docx::{numbered, picture, properties, relationships, NESTING};
use crate::theme::ThemeFonts;
use crate::xml::{parse, Node};
use crate::{push_run, Block, Budget, Cell, Comment, Document, Error, Parts, Run, Slide};

type Rels = HashMap<String, (String, String, bool)>;

struct Shape {
    title: bool,
    /// The shape's own position, when it has one.
    at: Option<(i64, i64)>,
    blocks: Vec<Block>,
}

struct Reading<'a, 'b> {
    theme: ThemeFonts,
    parts: &'a mut dyn Parts,
    budget: &'b mut Budget,
    rels: Rels,
    document: Document,
    /// Reading speaker notes, whose placeholder has no bullets.
    notes: bool,
}

fn flag(node: Option<&Node>, name: &str) -> bool {
    node.and_then(|n| n.attr(name))
        .is_some_and(|v| v == "1" || v == "true")
}

impl Reading<'_, '_> {
    fn run(&mut self, node: &Node) -> Result<Run, Error> {
        let mut run = Run::plain(
            node.child("a:t")
                .map(Node::text_content)
                .unwrap_or_default(),
        );
        let rpr = node.child("a:rPr");
        run.bold = flag(rpr, "b");
        run.italic = flag(rpr, "i");
        run.underline = rpr.and_then(|r| r.attr("u")).is_some_and(|v| v != "none");
        run.strike = rpr
            .and_then(|r| r.attr("strike"))
            .is_some_and(|v| v != "noStrike");
        run.size = rpr
            .and_then(|r| r.attr("sz"))
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| (0.0..=400_000.0).contains(v))
            .map_or(0.0, |v| v / 100.0);
        if let Some(rpr) = rpr {
            if let Some(font) = rpr.child("a:latin").and_then(|f| f.attr("typeface")) {
                run.font = if font.starts_with('+') {
                    self.theme.drawing(font).unwrap_or("").to_owned()
                } else {
                    font.to_owned()
                };
            }
            if let Some(color) = rpr
                .path(&["a:solidFill", "a:srgbClr"])
                .and_then(|c| c.attr("val"))
                .filter(|v| v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                run.color = format!("#{}", color.to_ascii_lowercase());
            }
            if let Some((_, target, true)) = rpr
                .child("a:hlinkClick")
                .and_then(|h| h.attr("r:id"))
                .and_then(|id| self.rels.get(id))
            {
                run.link = target.clone();
            }
        }
        self.budget.item(run.text.len() + run.link.len())?;
        Ok(run)
    }

    /// The paragraphs of a text body. `bulleted` says an undecorated paragraph has the
    /// placeholder's bullet.
    fn text(&mut self, body: &Node, bulleted: bool, out: &mut Vec<Block>) -> Result<(), Error> {
        let mut counters = [0i64; 9];
        for paragraph in body.all("a:p") {
            self.budget.item(0)?;
            let mut runs = Vec::new();
            for child in &paragraph.children {
                match child.name.as_str() {
                    "a:r" | "a:fld" => {
                        let run = self.run(child)?;
                        push_run(&mut runs, run);
                    }
                    "a:br" => push_run(&mut runs, Run::plain("\n")),
                    "mc:AlternateContent" => {
                        if let Some(choice) = child.child("mc:Choice") {
                            let text = choice.text_content();
                            self.budget.item(text.len())?;
                            push_run(&mut runs, Run::plain(text));
                        }
                    }
                    _ => {}
                }
            }
            let ppr = paragraph.child("a:pPr");
            let level = ppr
                .and_then(|p| p.attr("lvl"))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0)
                .min(8);
            let mut block = Block::paragraph(runs);
            let mut marker = None;
            if let Some(ppr) = ppr {
                if let Some(bullet) = ppr.child("a:buChar").and_then(|b| b.attr("char")) {
                    marker = Some(bullet.chars().take(1).collect::<String>());
                } else if let Some(auto) = ppr.child("a:buAutoNum") {
                    let start = auto
                        .attr("startAt")
                        .and_then(|v| v.parse::<i64>().ok())
                        .unwrap_or(1);
                    if !block.runs.is_empty() {
                        counters[level] = if counters[level] == 0 {
                            start
                        } else {
                            counters[level].saturating_add(1)
                        };
                        for deeper in counters.iter_mut().skip(level + 1) {
                            *deeper = 0;
                        }
                    }
                    let kind = auto.attr("type").unwrap_or("arabicPeriod");
                    let format = if kind.starts_with("alphaLc") {
                        "lowerLetter"
                    } else if kind.starts_with("alphaUc") {
                        "upperLetter"
                    } else if kind.starts_with("romanLc") {
                        "lowerRoman"
                    } else if kind.starts_with("romanUc") {
                        "upperRoman"
                    } else {
                        "decimal"
                    };
                    let number = numbered(counters[level].max(1), format);
                    marker = Some(if kind.ends_with("ParenBoth") {
                        format!("({number})")
                    } else if kind.ends_with("ParenR") {
                        format!("{number})")
                    } else {
                        format!("{number}.")
                    });
                }
            }
            let none = ppr.is_some_and(|p| p.child("a:buNone").is_some());
            if marker.is_none() && bulleted && !none {
                marker = Some("•".to_owned());
            }
            if block.runs.is_empty() {
                continue;
            }
            if let (Some(marker), false) = (marker, none) {
                block.kind = "list-item";
                block.level = level + 1;
                block.marker = marker;
            }
            out.push(block);
        }
        Ok(())
    }

    fn table(&mut self, table: &Node) -> Result<Block, Error> {
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        for tr in table.all("a:tr") {
            self.budget.item(0)?;
            let mut row = Vec::new();
            for tc in tr.all("a:tc") {
                self.budget.item(0)?;
                // Cells a span covers are present and marked.
                if flag(Some(tc), "hMerge") || flag(Some(tc), "vMerge") {
                    continue;
                }
                let span = |name: &str| {
                    tc.attr(name)
                        .and_then(|v| v.parse::<usize>().ok())
                        .unwrap_or(1)
                        .clamp(1, 1000)
                };
                let mut blocks = Vec::new();
                if let Some(body) = tc.child("a:txBody") {
                    self.text(body, false, &mut blocks)?;
                }
                row.push(Cell {
                    blocks,
                    column_span: span("gridSpan"),
                    row_span: span("rowSpan"),
                });
            }
            rows.push(row);
        }
        Ok(Block::table(rows))
    }

    fn shapes(&mut self, tree: &Node, out: &mut Vec<Shape>, depth: usize) -> Result<(), Error> {
        if depth > NESTING {
            return Err(Error::limit("levels of nesting"));
        }
        for child in &tree.children {
            let offset = |transform: Option<&Node>| {
                let off = transform?.child("a:off")?;
                let read = |name: &str| off.attr(name).and_then(|v| v.parse::<i64>().ok());
                Some((read("y")?, read("x")?))
            };
            match child.name.as_str() {
                "p:sp" => {
                    self.budget.item(0)?;
                    let placeholder = child.path(&["p:nvSpPr", "p:nvPr", "p:ph"]);
                    let kind = placeholder.map(|p| p.attr("type").unwrap_or("obj"));
                    // Slide numbers, dates and footers are not the slide's text.
                    if matches!(kind, Some("sldNum" | "dt" | "ftr" | "hdr" | "sldImg")) {
                        continue;
                    }
                    let mut blocks = Vec::new();
                    if let Some(body) = child.child("p:txBody") {
                        self.text(
                            body,
                            !self.notes && matches!(kind, Some("body" | "obj")),
                            &mut blocks,
                        )?;
                    }
                    if !blocks.is_empty() {
                        out.push(Shape {
                            title: matches!(kind, Some("title" | "ctrTitle")),
                            at: offset(child.path(&["p:spPr", "a:xfrm"])),
                            blocks,
                        });
                    }
                }
                "p:graphicFrame" => {
                    self.budget.item(0)?;
                    if let Some(table) = child.find("a:tbl") {
                        let block = self.table(table)?;
                        out.push(Shape {
                            title: false,
                            at: offset(child.child("p:xfrm")),
                            blocks: vec![block],
                        });
                    }
                }
                "p:pic" => {
                    self.budget.item(0)?;
                    let alt = child
                        .path(&["p:nvPicPr", "p:cNvPr"])
                        .and_then(|p| p.attr("descr"))
                        .unwrap_or("")
                        .to_owned();
                    let target = child
                        .find("a:blip")
                        .and_then(|b| b.attr("r:embed"))
                        .and_then(|id| self.rels.get(id))
                        .filter(|r| !r.2)
                        .map(|r| r.1.clone());
                    if let Some(target) = target {
                        let at = picture(
                            self.parts,
                            self.budget,
                            &mut self.document.images,
                            &target,
                            &alt,
                        )?;
                        if at >= 0 {
                            let mut run = Run::plain("");
                            run.image = at;
                            out.push(Shape {
                                title: false,
                                at: offset(child.path(&["p:spPr", "a:xfrm"])),
                                blocks: vec![Block::paragraph(vec![run])],
                            });
                        }
                    }
                }
                "p:grpSp" => self.shapes(child, out, depth + 1)?,
                "mc:AlternateContent" => {
                    let choice = child
                        .child("mc:Choice")
                        .or_else(|| child.child("mc:Fallback"));
                    if let Some(choice) = choice {
                        self.shapes(choice, out, depth + 1)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    fn part_shapes(&mut self, root: &Node) -> Result<Vec<Shape>, Error> {
        let mut shapes = Vec::new();
        if let Some(tree) = root.path(&["p:cSld", "p:spTree"]) {
            self.shapes(tree, &mut shapes, 0)?;
        }
        // Reading order: top to bottom when every shape says where it is, else the file's order.
        if shapes.iter().all(|s| s.title || s.at.is_some()) {
            shapes.cold_sort_by_key(|s| (!s.title, s.at));
        } else {
            shapes.cold_sort_by_key(|s| !s.title);
        }
        Ok(shapes)
    }

    fn slide(&mut self, name: &str) -> Result<Slide, Error> {
        let data = self
            .budget
            .part(self.parts, name)?
            .ok_or_else(|| Error::format("a slide the presentation names is not there"))?;
        let root = parse(&data)?;
        drop(data);
        self.rels = relationships(self.parts, self.budget, name)?;
        let mut related: Vec<(String, String)> = self
            .rels
            .values()
            .filter(|r| !r.2)
            .map(|r| (r.0.clone(), r.1.clone()))
            .collect();
        related.cold_sort();
        let mut slide = Slide::default();
        for shape in self.part_shapes(&root)? {
            if shape.title && slide.title.is_empty() {
                slide.title = shape
                    .blocks
                    .iter()
                    .map(|b| b.runs.iter().map(|r| r.text.as_str()).collect::<String>())
                    .collect::<Vec<_>>()
                    .join(" ");
            }
            slide.blocks.extend(shape.blocks);
        }
        for (kind, target) in related {
            if kind == "notesSlide" {
                let Some(data) = self.budget.part(self.parts, &target)? else {
                    continue;
                };
                let root = parse(&data)?;
                self.rels = relationships(self.parts, self.budget, &target)?;
                self.notes = true;
                let shapes = self.part_shapes(&root);
                self.notes = false;
                for shape in shapes? {
                    slide.notes.extend(shape.blocks);
                }
            } else if kind == "comments" {
                let Some(data) = self.budget.part(self.parts, &target)? else {
                    continue;
                };
                for comment in &parse(&data)?.children {
                    if !comment.name.ends_with("cm") {
                        continue;
                    }
                    let mut texts = Vec::new();
                    comment.find_all("p:text", &mut texts);
                    comment.find_all("a:t", &mut texts);
                    let text: String = texts.iter().map(|t| t.text_content()).collect();
                    self.budget.item(text.len())?;
                    let number = self.document.comments.len() + 1;
                    self.document.comments.push(Comment {
                        id: number.to_string(),
                        author: String::new(),
                        date: comment
                            .attr("dt")
                            .or_else(|| comment.attr("created"))
                            .unwrap_or("")
                            .to_owned(),
                        blocks: vec![Block::paragraph(vec![Run::plain(text)])],
                    });
                }
            }
        }
        Ok(slide)
    }
}

pub fn read(parts: &mut dyn Parts, budget: &mut Budget) -> Result<Document, Error> {
    let main = "ppt/presentation.xml";
    let data = budget
        .part(parts, main)?
        .ok_or_else(|| Error::format("the file has no presentation part"))?;
    let root = parse(&data)?;
    let rels = relationships(parts, budget, main)?;
    let mut slides = Vec::new();
    if let Some(list) = root.child("p:sldIdLst") {
        for entry in list.all("p:sldId") {
            if let Some((_, target, false)) = entry.attr("r:id").and_then(|id| rels.get(id)) {
                slides.push(target.clone());
            }
        }
    }
    let mut theme = ThemeFonts::default();
    let mut themes: Vec<&String> = rels
        .values()
        .filter(|(kind, _, external)| kind == "theme" && !external)
        .map(|(_, target, _)| target)
        .collect();
    themes.cold_sort();
    if let Some(name) = themes.first() {
        if let Some(data) = budget.part(parts, name)? {
            theme = ThemeFonts::read(&parse(&data)?);
        }
    }
    let mut reading = Reading {
        theme,
        parts,
        budget,
        rels: HashMap::new(),
        document: Document::default(),
        notes: false,
    };
    // A presentation that names one slide many times reads it once.
    let mut seen = crate::Seen::new();
    for name in slides {
        if !seen.insert(name.clone()) {
            continue;
        }
        let slide = reading.slide(&name)?;
        reading.document.slides.push(slide);
    }
    properties(reading.parts, reading.budget, &mut reading.document)?;
    Ok(reading.document)
}
