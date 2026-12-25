//! WordprocessingML (`.docx`).

use guion_sort::ColdSort as _;
use std::collections::{HashMap, HashSet};

use crate::theme::ThemeFonts;
use crate::xml::{parse, Node};
use crate::{
    image_type, push_run, resolve, Block, Budget, Cell, Change, Comment, Document, Error, Image,
    Note, Parts, Run, Seen,
};

/// Tables inside tables, and text boxes inside paragraphs, deeper than this are refused.
pub(crate) const NESTING: usize = 48;

#[derive(Clone, Copy, Default)]
pub(crate) struct Format {
    bold: Option<bool>,
    italic: Option<bool>,
    underline: Option<bool>,
    strike: Option<bool>,
    size: Option<f64>,
}

#[derive(Clone, Default)]
struct RunFormat {
    flags: Format,
    font: Option<String>,
    color: Option<String>,
}

impl RunFormat {
    /// `other` is nearer to the run, so it wins.
    fn overlay(&mut self, other: &RunFormat) {
        let (a, b) = (&mut self.flags, &other.flags);
        a.bold = b.bold.or(a.bold);
        a.italic = b.italic.or(a.italic);
        a.underline = b.underline.or(a.underline);
        a.strike = b.strike.or(a.strike);
        a.size = b.size.or(a.size);
        if other.font.is_some() {
            self.font.clone_from(&other.font);
        }
        if other.color.is_some() {
            self.color.clone_from(&other.color);
        }
    }

    fn apply(&self, run: &mut Run) {
        run.bold = self.flags.bold.unwrap_or(false);
        run.italic = self.flags.italic.unwrap_or(false);
        run.underline = self.flags.underline.unwrap_or(false);
        run.strike = self.flags.strike.unwrap_or(false);
        run.size = self.flags.size.unwrap_or(0.0);
        run.font = self.font.clone().unwrap_or_default();
        run.color = self.color.clone().unwrap_or_default();
    }
}

fn on(node: &Node) -> bool {
    !matches!(node.attr("w:val"), Some("0" | "false" | "off" | "none"))
}

fn run_format(rpr: Option<&Node>, theme: &ThemeFonts) -> RunFormat {
    let mut format = RunFormat::default();
    let Some(rpr) = rpr else {
        return format;
    };
    for node in &rpr.children {
        match node.name.as_str() {
            "w:b" => format.flags.bold = Some(on(node)),
            "w:i" => format.flags.italic = Some(on(node)),
            "w:u" => format.flags.underline = Some(on(node)),
            "w:strike" | "w:dstrike" => format.flags.strike = Some(on(node)),
            "w:sz" => {
                format.flags.size = node
                    .attr("w:val")
                    .and_then(|v| v.parse::<f64>().ok())
                    .filter(|v| (0.0..=4000.0).contains(v))
                    .map(|v| v / 2.0);
            }
            "w:rFonts" => {
                // A theme's font takes the place of the face named beside it.
                let face = |named: &str, themed: &str| {
                    node.attr(themed)
                        .and_then(|t| theme.word(t))
                        .or_else(|| node.attr(named))
                };
                format.font = face("w:ascii", "w:asciiTheme")
                    .or_else(|| face("w:hAnsi", "w:hAnsiTheme"))
                    .or_else(|| face("w:cs", "w:cstheme"))
                    .map(str::to_owned);
            }
            "w:color" => {
                format.color = node
                    .attr("w:val")
                    .filter(|v| v.len() == 6 && v.bytes().all(|b| b.is_ascii_hexdigit()))
                    .map(|v| format!("#{}", v.to_ascii_lowercase()));
            }
            _ => {}
        }
    }
    format
}

#[derive(Clone, Default)]
struct Style {
    name: String,
    based_on: String,
    format: RunFormat,
    outline: Option<usize>,
    numbering: Option<(String, usize)>,
    /// The level a numbering definition gives this style.
    level: Option<usize>,
}

fn numbering_of(ppr: Option<&Node>) -> (Option<String>, Option<usize>) {
    let numbering = ppr.and_then(|p| p.child("w:numPr"));
    let value = |name: &str| {
        numbering
            .and_then(|n| n.child(name))
            .and_then(|n| n.attr("w:val"))
    };
    (
        value("w:numId").map(str::to_owned),
        value("w:ilvl")
            .and_then(|v| v.parse::<usize>().ok())
            .map(|v| v.min(8)),
    )
}

fn outline_of(ppr: Option<&Node>) -> Option<usize> {
    ppr?.child("w:outlineLvl")?
        .attr("w:val")?
        .parse::<usize>()
        .ok()
        .filter(|level| *level < 9)
}

#[derive(Clone)]
struct Level {
    start: i64,
    format: String,
    text: String,
}

#[derive(Default)]
struct Numbering {
    /// numId to the abstract list and the starts it overrides.
    numbers: HashMap<String, (String, HashMap<usize, i64>)>,
    levels: HashMap<String, Vec<Level>>,
    counters: HashMap<String, [Option<i64>; 9]>,
    restarted: HashSet<(String, usize)>,
}

fn roman(mut n: i64) -> String {
    let mut out = String::new();
    for (value, text) in [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ] {
        while n >= value {
            out.push_str(text);
            n -= value;
        }
    }
    out
}

fn letters(n: i64) -> String {
    // a..z, then aa, bb, ... as Word writes them.
    let letter = char::from(b'a' + ((n - 1) % 26) as u8);
    std::iter::repeat_n(letter, ((n - 1) / 26 + 1).min(8) as usize).collect()
}

/// A counter written the way a numbering format says.
pub(crate) fn numbered(n: i64, format: &str) -> String {
    let positive = (1..=30_000).contains(&n);
    match format {
        "lowerLetter" if positive => letters(n),
        "upperLetter" if positive => letters(n).to_uppercase(),
        "lowerRoman" if positive => roman(n),
        "upperRoman" if positive => roman(n).to_uppercase(),
        "decimalZero" if (0..10).contains(&n) => format!("0{n}"),
        "none" => String::new(),
        _ => n.to_string(),
    }
}

impl Numbering {
    fn read(root: &Node) -> Numbering {
        let mut numbering = Numbering::default();
        for list in root.all("w:abstractNum") {
            let Some(id) = list.attr("w:abstractNumId") else {
                continue;
            };
            let mut levels = vec![
                Level {
                    start: 1,
                    format: "decimal".into(),
                    text: String::new(),
                };
                9
            ];
            for level in list.all("w:lvl") {
                let at = level
                    .attr("w:ilvl")
                    .and_then(|v| v.parse::<usize>().ok())
                    .filter(|v| *v < 9);
                let Some(at) = at else {
                    continue;
                };
                let value = |name: &str| level.child(name).and_then(|n| n.attr("w:val"));
                levels[at] = Level {
                    start: value("w:start").and_then(|v| v.parse().ok()).unwrap_or(0),
                    format: value("w:numFmt").unwrap_or("decimal").to_owned(),
                    text: value("w:lvlText").unwrap_or("").to_owned(),
                };
            }
            numbering.levels.insert(id.to_owned(), levels);
        }
        for number in root.all("w:num") {
            let (Some(id), Some(list)) = (
                number.attr("w:numId"),
                number
                    .child("w:abstractNumId")
                    .and_then(|n| n.attr("w:val")),
            ) else {
                continue;
            };
            let mut starts = HashMap::new();
            for over in number.all("w:lvlOverride") {
                let at = over.attr("w:ilvl").and_then(|v| v.parse::<usize>().ok());
                let start = over
                    .child("w:startOverride")
                    .and_then(|n| n.attr("w:val"))
                    .and_then(|v| v.parse::<i64>().ok());
                if let (Some(at), Some(start)) = (at, start) {
                    starts.insert(at, start);
                }
            }
            numbering
                .numbers
                .insert(id.to_owned(), (list.to_owned(), starts));
        }
        numbering
    }

    /// The marker of the next item of list `id` at `level`, or `None` when there is no such list.
    fn next(&mut self, id: &str, level: usize) -> Option<String> {
        let (list, starts) = self.numbers.get(id)?;
        let levels = self.levels.get(list)?;
        let counters = self.counters.entry(list.clone()).or_default();
        if let Some(start) = starts.get(&level) {
            if self.restarted.insert((id.to_owned(), level)) {
                counters[level] = Some(start - 1);
            }
        }
        let value = match counters[level] {
            Some(value) => value.saturating_add(1),
            None => levels[level].start,
        };
        counters[level] = Some(value);
        for deeper in counters.iter_mut().skip(level + 1) {
            *deeper = None;
        }
        let here = &levels[level];
        if here.format == "bullet" {
            // Symbol fonts put their bullets in the private use area.
            let bullet = here.text.chars().next().unwrap_or('•');
            return Some(if ('\u{e000}'..='\u{f8ff}').contains(&bullet) {
                "•".to_owned()
            } else {
                bullet.to_string()
            });
        }
        let mut marker = String::new();
        let mut chars = here.text.chars().take(64).peekable();
        while let Some(c) = chars.next() {
            if c == '%' {
                if let Some(at) = chars.peek().and_then(|d| d.to_digit(10)) {
                    if (1..=9).contains(&at) {
                        chars.next();
                        let at = at as usize - 1;
                        let n = counters[at].unwrap_or(levels[at].start);
                        marker.push_str(&numbered(n, &levels[at].format));
                        continue;
                    }
                }
            }
            marker.push(c);
        }
        Some(marker)
    }
}

/// The relationships of a part: id to (type, target, whether it is outside the package).
pub(crate) fn relationships(
    parts: &mut dyn Parts,
    budget: &mut Budget,
    part: &str,
) -> Result<HashMap<String, (String, String, bool)>, Error> {
    let (folder, file) = match part.rsplit_once('/') {
        Some((folder, file)) => (format!("{folder}/"), file),
        None => (String::new(), part),
    };
    let mut out = HashMap::new();
    let Some(data) = budget.part(parts, &format!("{folder}_rels/{file}.rels"))? else {
        return Ok(out);
    };
    for rel in &parse(&data)?.children {
        let (Some(id), Some(target)) = (rel.attr("Id"), rel.attr("Target")) else {
            continue;
        };
        let kind = rel.attr("Type").unwrap_or("");
        let kind = kind.rsplit('/').next().unwrap_or(kind).to_owned();
        let external = rel.attr("TargetMode") == Some("External");
        let target = if external {
            target.to_owned()
        } else {
            resolve(part, target)
        };
        out.insert(id.to_owned(), (kind, target, external));
    }
    Ok(out)
}

/// `docProps/core.xml` and `app.xml`.
pub(crate) fn properties(
    parts: &mut dyn Parts,
    budget: &mut Budget,
    document: &mut Document,
) -> Result<(), Error> {
    for part in ["docProps/core.xml", "docProps/app.xml"] {
        let Some(data) = budget.part(parts, part)? else {
            continue;
        };
        for node in &parse(&data)?.children {
            let name = node.name.rsplit(':').next().unwrap_or("");
            let name = match name {
                "title" | "subject" | "creator" | "keywords" | "description" | "created"
                | "modified" | "language" | "category" => name,
                "lastModifiedBy" => "last_modified_by",
                "Application" => "application",
                "Pages" => "pages",
                "Words" => "words",
                "Company" => "company",
                _ => continue,
            };
            document.property(name, node.text_content());
        }
    }
    Ok(())
}

/// Puts a picture part into the document once and answers its index.
pub(crate) fn picture(
    parts: &mut dyn Parts,
    budget: &mut Budget,
    images: &mut Vec<Image>,
    name: &str,
    alt: &str,
) -> Result<i64, Error> {
    if let Some(at) = images.iter().position(|image| image.name == name) {
        return Ok(at as i64);
    }
    let Some(data) = budget.part(parts, name)? else {
        return Ok(-1);
    };
    budget.image(data.len())?;
    images.push(Image {
        name: name.to_owned(),
        content_type: image_type(name).to_owned(),
        data,
        alt: alt.to_owned(),
    });
    Ok(images.len() as i64 - 1)
}

/// A complex field being read: `begin`, its instruction, `separate`, its result, `end`.
struct Field {
    instruction: String,
    in_result: bool,
}

#[derive(Default)]
struct Paragraph {
    runs: Vec<Run>,
    /// Text boxes anchored in the paragraph.
    boxes: Vec<Block>,
}

struct Reading<'a, 'b> {
    theme: ThemeFonts,
    parts: &'a mut dyn Parts,
    budget: &'b mut Budget,
    styles: HashMap<String, Style>,
    default_paragraph: String,
    defaults: RunFormat,
    numbering: Numbering,
    rels: HashMap<String, (String, String, bool)>,
    document: Document,
    fields: Vec<Field>,
    list_changes: bool,
}

impl Reading<'_, '_> {
    /// A style and those it is based on, nearest first; a loop ends the chain.
    fn chain(&self, id: &str) -> Vec<&Style> {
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

    fn change(&mut self, kind: &'static str, node: &Node) -> Result<(), Error> {
        if !self.list_changes {
            return Ok(());
        }
        let mut text = String::new();
        changed_text(node, &mut text);
        self.budget.item(text.len())?;
        self.document.changes.push(Change {
            kind,
            author: node.attr("w:author").unwrap_or("").to_owned(),
            date: node.attr("w:date").unwrap_or("").to_owned(),
            text,
        });
        Ok(())
    }

    fn emit(&mut self, out: &mut Paragraph, mut run: Run, link: &str) -> Result<(), Error> {
        run.link = link.to_owned();
        if run.link.is_empty() {
            // A HYPERLINK field.
            if let Some(field) = self.fields.iter().rev().find(|f| f.in_result) {
                run.link = field_link(&field.instruction);
            }
        }
        self.budget.item(run.text.len() + run.link.len())?;
        push_run(&mut out.runs, run);
        Ok(())
    }

    fn run(
        &mut self,
        node: &Node,
        base: &RunFormat,
        link: &str,
        out: &mut Paragraph,
        depth: usize,
    ) -> Result<(), Error> {
        let rpr = node.child("w:rPr");
        let mut format = base.clone();
        if let Some(style) = rpr
            .and_then(|r| r.child("w:rStyle"))
            .and_then(|s| s.attr("w:val"))
        {
            let chain: Vec<RunFormat> =
                self.chain(style).iter().map(|s| s.format.clone()).collect();
            for layer in chain.iter().rev() {
                format.overlay(layer);
            }
        }
        format.overlay(&run_format(rpr, &self.theme));
        for child in &node.children {
            self.run_child(child, &format, link, out, depth)?;
        }
        Ok(())
    }

    fn run_child(
        &mut self,
        child: &Node,
        format: &RunFormat,
        link: &str,
        out: &mut Paragraph,
        depth: usize,
    ) -> Result<(), Error> {
        let mut run = Run::plain("");
        format.apply(&mut run);
        match child.name.as_str() {
            "w:fldChar" => {
                match child.attr("w:fldCharType") {
                    Some("begin") if self.fields.len() < NESTING => self.fields.push(Field {
                        instruction: String::new(),
                        in_result: false,
                    }),
                    Some("separate") => {
                        if let Some(field) = self.fields.last_mut() {
                            field.in_result = true;
                        }
                    }
                    Some("end") => {
                        self.fields.pop();
                    }
                    _ => {}
                }
                return Ok(());
            }
            "w:instrText" => {
                if let Some(field) = self.fields.last_mut() {
                    if field.instruction.len() < 8192 {
                        field.instruction.push_str(&child.text_content());
                    }
                }
                return Ok(());
            }
            _ => {}
        }
        // Between `begin` and `separate` there is only the field's code.
        if self.fields.iter().any(|f| !f.in_result) {
            return Ok(());
        }
        match child.name.as_str() {
            "w:t" => run.text = child.text_content(),
            "w:tab" | "w:ptab" => run.text = "\t".into(),
            "w:br" | "w:cr" => run.text = "\n".into(),
            "w:noBreakHyphen" => run.text = "\u{2011}".into(),
            "w:softHyphen" => run.text = "\u{ad}".into(),
            "w:sym" => {
                let code = child
                    .attr("w:char")
                    .and_then(|v| u32::from_str_radix(v, 16).ok())
                    .and_then(char::from_u32);
                if let Some(c) = code {
                    run.text = c.to_string();
                }
                match child.attr("w:font") {
                    Some("Symbol") => {
                        if let Some(c) = code {
                            run.text = crate::symbol(c).to_string();
                        }
                    }
                    Some(font) => run.font = font.to_owned(),
                    None => {}
                }
            }
            "w:footnoteReference" | "w:endnoteReference" => {
                if let Some(id) = child.attr("w:id") {
                    let kind = if child.name == "w:footnoteReference" {
                        "footnote"
                    } else {
                        "endnote"
                    };
                    run.note = format!("{kind}-{id}");
                }
            }
            "w:ruby" => {
                // The base text; the small text above it says how to pronounce it.
                if let Some(base) = child.child("w:rubyBase") {
                    return self.inline(base, format, link, out, depth + 1);
                }
                return Ok(());
            }
            "w:drawing" | "w:pict" | "w:object" => {
                return self.drawing(child, run, link, out, depth);
            }
            "mc:AlternateContent" => {
                let choice = child
                    .child("mc:Choice")
                    .or_else(|| child.child("mc:Fallback"));
                if let Some(choice) = choice {
                    for inner in &choice.children {
                        self.run_child(inner, format, link, out, depth)?;
                    }
                }
                return Ok(());
            }
            _ => return Ok(()),
        }
        self.emit(out, run, link)
    }

    fn drawing(
        &mut self,
        node: &Node,
        mut run: Run,
        link: &str,
        out: &mut Paragraph,
        depth: usize,
    ) -> Result<(), Error> {
        let alt = node
            .find("wp:docPr")
            .and_then(|p| p.attr("descr").or_else(|| p.attr("title")))
            .unwrap_or("")
            .to_owned();
        let mut blips = Vec::new();
        node.find_all("a:blip", &mut blips);
        node.find_all("v:imagedata", &mut blips);
        for blip in blips {
            let Some(id) = blip.attr("r:embed").or_else(|| blip.attr("r:id")) else {
                continue;
            };
            let Some((_, target, false)) = self.rels.get(id).cloned() else {
                continue;
            };
            let at = picture(
                self.parts,
                self.budget,
                &mut self.document.images,
                &target,
                &alt,
            )?;
            if at >= 0 {
                run.image = at;
                self.emit(out, run.clone(), link)?;
            }
        }
        let mut boxes = Vec::new();
        node.find_all("w:txbxContent", &mut boxes);
        for text_box in boxes {
            let fields = std::mem::take(&mut self.fields);
            let blocks = self.blocks(text_box, depth + 1);
            self.fields = fields;
            out.boxes.extend(blocks?);
        }
        Ok(())
    }

    fn inline(
        &mut self,
        node: &Node,
        base: &RunFormat,
        link: &str,
        out: &mut Paragraph,
        depth: usize,
    ) -> Result<(), Error> {
        if depth > NESTING * 2 {
            return Err(Error::limit("levels of nesting"));
        }
        for child in &node.children {
            match child.name.as_str() {
                "w:r" => self.run(child, base, link, out, depth)?,
                "w:hyperlink" => {
                    let target = child
                        .attr("r:id")
                        .and_then(|id| self.rels.get(id))
                        .map(|(_, target, _)| target.clone());
                    let anchor = child.attr("w:anchor").unwrap_or("");
                    let target = match target {
                        Some(target) if anchor.is_empty() => target,
                        Some(target) => format!("{target}#{anchor}"),
                        None if anchor.is_empty() => String::new(),
                        None => format!("#{anchor}"),
                    };
                    self.inline(child, base, &target, out, depth + 1)?;
                }
                "w:fldSimple" => {
                    let target = field_link(child.attr("w:instr").unwrap_or(""));
                    let link = if target.is_empty() { link } else { &target };
                    self.inline(child, base, link, out, depth + 1)?;
                }
                "w:ins" | "w:moveTo" => {
                    self.change("insert", child)?;
                    self.inline(child, base, link, out, depth + 1)?;
                }
                "w:del" | "w:moveFrom" => self.change("delete", child)?,
                "w:sdt" => {
                    if let Some(content) = child.child("w:sdtContent") {
                        self.inline(content, base, link, out, depth + 1)?;
                    }
                }
                "w:smartTag" | "w:customXml" | "w:dir" | "w:bdo" | "m:oMathPara" | "m:oMath" => {
                    self.inline(child, base, link, out, depth + 1)?;
                }
                "mc:AlternateContent" => {
                    let choice = child
                        .child("mc:Choice")
                        .or_else(|| child.child("mc:Fallback"));
                    if let Some(choice) = choice {
                        self.inline(choice, base, link, out, depth + 1)?;
                    }
                }
                // Mathematics: its characters in order.
                name if name.starts_with("m:") => {
                    if name == "m:t" {
                        let run = Run::plain(child.text_content());
                        self.emit(out, run, link)?;
                    } else {
                        self.inline(child, base, link, out, depth + 1)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// A paragraph's block, its text boxes, and whether its end was deleted (so it joins the next).
    fn paragraph(&mut self, node: &Node, depth: usize) -> Result<(Block, Vec<Block>, bool), Error> {
        let ppr = node.child("w:pPr");
        let style_id = ppr
            .and_then(|p| p.child("w:pStyle"))
            .and_then(|s| s.attr("w:val"))
            .unwrap_or(&self.default_paragraph)
            .to_owned();
        let mut base = self.defaults.clone();
        let mut outline = None;
        let mut list: (Option<String>, Option<usize>) = (None, None);
        let mut name = String::new();
        {
            let chain = self.chain(&style_id);
            if let Some(style) = chain.first() {
                name.clone_from(&style.name);
            }
            for style in chain.iter().rev() {
                base.overlay(&style.format);
                outline = style.outline.or(outline);
                if let Some((id, level)) = &style.numbering {
                    list = (Some(id.clone()), Some(*level));
                }
                if let Some(level) = style.level {
                    list.1 = Some(level);
                }
            }
        }
        let own = numbering_of(ppr);
        list = (own.0.or(list.0), own.1.or(list.1));
        outline = outline_of(ppr).or(outline);

        let mut content = Paragraph::default();
        self.inline(node, &base, "", &mut content, depth)?;

        let mut block = Block::paragraph(content.runs);
        block.style = name;
        let lower = block.style.to_ascii_lowercase();
        if let Some(level) = lower
            .strip_prefix("heading ")
            .and_then(|n| n.parse::<usize>().ok())
            .filter(|n| (1..=9).contains(n))
            .or(outline.map(|level| level + 1))
        {
            block.kind = "heading";
            block.level = level;
        }
        if let (Some(id), level) = list {
            let level = level.unwrap_or(0);
            if id != "0" {
                if let Some(marker) = self.numbering.next(&id, level) {
                    block.marker = marker;
                    if block.kind == "paragraph" {
                        block.kind = "list-item";
                        block.level = level + 1;
                    }
                }
            }
        }
        let joins = ppr
            .and_then(|p| p.child("w:rPr"))
            .is_some_and(|r| r.child("w:del").is_some() || r.child("w:moveFrom").is_some());
        Ok((block, content.boxes, joins))
    }

    fn table(&mut self, node: &Node, depth: usize) -> Result<Block, Error> {
        let mut rows: Vec<Vec<Cell>> = Vec::new();
        // For each grid column, the row and cell that began the vertical merge there.
        let mut merges: HashMap<usize, (usize, usize)> = HashMap::new();
        let mut table_rows = Vec::new();
        gather(node, "w:tr", &mut table_rows, 0);
        for tr in table_rows {
            if let Some(properties) = tr.child("w:trPr") {
                if let Some(deleted) = properties.child("w:del") {
                    self.budget.item(0)?;
                    if self.list_changes {
                        let mut text = String::new();
                        changed_text(tr, &mut text);
                        self.document.changes.push(Change {
                            kind: "delete",
                            author: deleted.attr("w:author").unwrap_or("").to_owned(),
                            date: deleted.attr("w:date").unwrap_or("").to_owned(),
                            text,
                        });
                    }
                    continue;
                }
            }
            let mut column = tr
                .path(&["w:trPr", "w:gridBefore"])
                .and_then(|n| n.attr("w:val"))
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(0)
                .min(1000);
            let mut row: Vec<Cell> = Vec::new();
            let mut cells = Vec::new();
            gather(tr, "w:tc", &mut cells, 0);
            for tc in cells {
                self.budget.item(0)?;
                let properties = tc.child("w:tcPr");
                let span = properties
                    .and_then(|p| p.child("w:gridSpan"))
                    .and_then(|n| n.attr("w:val"))
                    .and_then(|v| v.parse::<usize>().ok())
                    .unwrap_or(1)
                    .clamp(1, 1000);
                let vertical = properties.and_then(|p| p.child("w:vMerge"));
                let continues =
                    vertical.is_some_and(|v| v.attr("w:val").unwrap_or("continue") == "continue");
                let horizontal = properties.and_then(|p| p.child("w:hMerge"));
                if horizontal.is_some_and(|h| h.attr("w:val").unwrap_or("continue") == "continue") {
                    if let Some(last) = row.last_mut() {
                        last.column_span += span;
                        column += span;
                        continue;
                    }
                }
                if continues {
                    if let Some(&(r, c)) = merges.get(&column) {
                        if let Some(cell) = rows.get_mut(r).and_then(|row| row.get_mut(c)) {
                            cell.row_span += 1;
                            column += span;
                            continue;
                        }
                    }
                }
                let blocks = self.blocks(tc, depth + 1)?;
                if vertical.is_some() && !continues {
                    merges.insert(column, (rows.len(), row.len()));
                } else {
                    merges.remove(&column);
                }
                row.push(Cell {
                    blocks,
                    column_span: span,
                    row_span: 1,
                });
                column += span;
            }
            rows.push(row);
        }
        Ok(Block::table(rows))
    }

    fn blocks(&mut self, node: &Node, depth: usize) -> Result<Vec<Block>, Error> {
        let mut out = Vec::new();
        let mut held: Option<Block> = None;
        self.block_children(node, depth, &mut out, &mut held)?;
        out.extend(held);
        Ok(out)
    }

    fn block_children(
        &mut self,
        node: &Node,
        depth: usize,
        out: &mut Vec<Block>,
        held: &mut Option<Block>,
    ) -> Result<(), Error> {
        if depth > NESTING {
            return Err(Error::limit("levels of nesting"));
        }
        for child in &node.children {
            match child.name.as_str() {
                "w:p" => {
                    self.budget.item(0)?;
                    let (mut block, boxes, joins) = self.paragraph(child, depth)?;
                    if let Some(mut before) = held.take() {
                        for run in std::mem::take(&mut block.runs) {
                            push_run(&mut before.runs, run);
                        }
                        block.runs = before.runs;
                    }
                    if joins {
                        *held = Some(block);
                    } else {
                        out.push(block);
                    }
                    out.extend(boxes);
                }
                "w:tbl" => {
                    out.extend(held.take());
                    self.budget.item(0)?;
                    let table = self.table(child, depth)?;
                    out.push(table);
                }
                "w:sdt" => {
                    if let Some(content) = child.child("w:sdtContent") {
                        self.block_children(content, depth + 1, out, held)?;
                    }
                }
                "w:customXml" => self.block_children(child, depth + 1, out, held)?,
                "w:ins" | "w:moveTo" => {
                    self.change("insert", child)?;
                    self.block_children(child, depth + 1, out, held)?;
                }
                "w:del" | "w:moveFrom" => self.change("delete", child)?,
                "mc:AlternateContent" => {
                    let choice = child
                        .child("mc:Choice")
                        .or_else(|| child.child("mc:Fallback"));
                    if let Some(choice) = choice {
                        self.block_children(choice, depth + 1, out, held)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    /// Reads another part with its own relationships.
    fn part_root(&mut self, name: &str) -> Result<Option<Node>, Error> {
        let Some(data) = self.budget.part(self.parts, name)? else {
            return Ok(None);
        };
        self.rels = relationships(self.parts, self.budget, name)?;
        self.fields.clear();
        Ok(Some(parse(&data)?))
    }
}

/// Elements named `name` in order, looking through content controls and revision marks.
fn gather<'a>(node: &'a Node, name: &str, out: &mut Vec<&'a Node>, depth: usize) {
    for child in &node.children {
        if child.name == name {
            out.push(child);
        } else if depth < NESTING
            && matches!(
                child.name.as_str(),
                "w:sdt" | "w:sdtContent" | "w:customXml" | "w:ins" | "w:moveTo"
            )
        {
            gather(child, name, out, depth + 1);
        }
    }
}

fn changed_text(node: &Node, out: &mut String) {
    for child in &node.children {
        match child.name.as_str() {
            "w:t" | "w:delText" => out.push_str(&child.text_content()),
            "w:tab" => out.push('\t'),
            "w:br" => out.push('\n'),
            "w:instrText" | "w:delInstrText" => {}
            "w:p" => {
                if !out.is_empty() {
                    out.push('\n');
                }
                changed_text(child, out);
            }
            _ => changed_text(child, out),
        }
    }
}

/// The address of a `HYPERLINK` field instruction, or "".
pub(crate) fn field_link(instruction: &str) -> String {
    let Some(rest) = instruction.trim_start().strip_prefix("HYPERLINK") else {
        return String::new();
    };
    let rest = rest.trim_start();
    let (anchor, rest) = match rest.strip_prefix("\\l") {
        Some(rest) => ("#", rest.trim_start()),
        None => ("", rest),
    };
    let target = match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().unwrap_or(""),
        None => rest.split_whitespace().next().unwrap_or(""),
    };
    if target.is_empty() {
        String::new()
    } else {
        format!("{anchor}{target}")
    }
}

pub fn read(
    parts: &mut dyn Parts,
    budget: &mut Budget,
    list_changes: bool,
) -> Result<Document, Error> {
    // The main part is where the package's relationships say, which is nearly always this.
    let mut main = "word/document.xml".to_owned();
    for (kind, target, external) in relationships(parts, budget, "")?.into_values() {
        if kind == "officeDocument" && !external {
            main = target;
        }
    }
    let data = budget
        .part(parts, &main)?
        .ok_or_else(|| Error::format("the file has no document part"))?;
    let root = parse(&data)?;
    drop(data);
    let rels = relationships(parts, budget, &main)?;
    let related = |kind: &str| -> Vec<String> {
        let mut found: Vec<&(String, String, bool)> = rels
            .values()
            .filter(|(k, _, external)| k == kind && !external)
            .collect();
        found.cold_sort_by(|a, b| a.1.cmp(&b.1));
        found.into_iter().map(|r| r.1.clone()).collect()
    };

    let mut theme = ThemeFonts::default();
    for name in related("theme") {
        if let Some(data) = budget.part(parts, &name)? {
            theme = ThemeFonts::read(&parse(&data)?);
        }
    }
    let mut styles = HashMap::new();
    let mut defaults = RunFormat::default();
    let mut default_paragraph = String::new();
    for name in related("styles") {
        let Some(data) = budget.part(parts, &name)? else {
            continue;
        };
        let root = parse(&data)?;
        if let Some(rpr) = root.path(&["w:docDefaults", "w:rPrDefault", "w:rPr"]) {
            defaults = run_format(Some(rpr), &theme);
        }
        for node in root.all("w:style") {
            let Some(id) = node.attr("w:styleId") else {
                continue;
            };
            if node.attr("w:type") == Some("paragraph")
                && matches!(node.attr("w:default"), Some("1" | "true"))
            {
                default_paragraph = id.to_owned();
            }
            let value = |name: &str| {
                node.child(name)
                    .and_then(|n| n.attr("w:val"))
                    .unwrap_or("")
                    .to_owned()
            };
            let ppr = node.child("w:pPr");
            let (number, level) = numbering_of(ppr);
            styles.insert(
                id.to_owned(),
                Style {
                    name: value("w:name"),
                    based_on: value("w:basedOn"),
                    format: run_format(node.child("w:rPr"), &theme),
                    outline: outline_of(ppr),
                    numbering: number.map(|id| (id, level.unwrap_or(0))),
                    level,
                },
            );
        }
    }
    let mut numbering = Numbering::default();
    for name in related("numbering") {
        if let Some(data) = budget.part(parts, &name)? {
            numbering = Numbering::read(&parse(&data)?);
        }
    }
    let (headers, footers, footnotes, endnotes, comments) = (
        related("header"),
        related("footer"),
        related("footnotes"),
        related("endnotes"),
        related("comments"),
    );

    let mut reading = Reading {
        theme,
        parts,
        budget,
        styles,
        default_paragraph,
        defaults,
        numbering,
        rels,
        document: Document::default(),
        fields: Vec::new(),
        list_changes,
    };
    let body = root
        .child("w:body")
        .ok_or_else(|| Error::format("the document part has no body"))?;
    let blocks = reading.blocks(body, 0)?;
    reading.document.blocks = blocks;
    drop(root);

    for (names, kind) in [(footnotes, "footnote"), (endnotes, "endnote")] {
        for name in names {
            let Some(root) = reading.part_root(&name)? else {
                continue;
            };
            for note in &root.children {
                // Separator lines are stored as notes of their own types.
                if note.attr("w:type").is_some_and(|t| t != "normal") {
                    continue;
                }
                let Some(id) = note.attr("w:id") else {
                    continue;
                };
                let blocks = reading.blocks(note, 0)?;
                reading.document.notes.push(Note {
                    id: format!("{kind}-{id}"),
                    kind,
                    blocks,
                });
            }
        }
    }
    for name in comments {
        let Some(root) = reading.part_root(&name)? else {
            continue;
        };
        for comment in root.all("w:comment") {
            let blocks = reading.blocks(comment, 0)?;
            reading.document.comments.push(Comment {
                id: comment.attr("w:id").unwrap_or("").to_owned(),
                author: comment.attr("w:author").unwrap_or("").to_owned(),
                date: comment.attr("w:date").unwrap_or("").to_owned(),
                blocks,
            });
        }
    }
    for (names, header) in [(headers, true), (footers, false)] {
        for name in names {
            let Some(root) = reading.part_root(&name)? else {
                continue;
            };
            let blocks = reading.blocks(&root, 0)?;
            let blank = blocks
                .iter()
                .all(|b| b.kind != "table" && b.runs.is_empty());
            if blank {
                continue;
            }
            if header {
                reading.document.headers.extend(blocks);
            } else {
                reading.document.footers.extend(blocks);
            }
        }
    }
    properties(reading.parts, reading.budget, &mut reading.document)?;
    Ok(reading.document)
}
