//! Lines, tab stops and what a table's style gives its cells: the looks both formats write in
//! ways of their own.

use std::collections::HashMap;

use crate::text::{number, said, Block, Cell, Format, OfficeText, Run};

/// A line beside a paragraph or a cell, as `"single 0.5 #112233"`, with how far a paragraph's is
/// from its words after it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Line {
    pub style: String,
    /// Of each line, where there are two.
    pub width: f64,
    pub color: String,
    pub space: f64,
}

pub(crate) const PLAIN: &str = "single 0.5 #000000";
const SIDES: [&str; 4] = ["border_top", "border_left", "border_bottom", "border_right"];
const INSIDE: [&str; 2] = ["border_inside_h", "border_inside_v"];
pub(crate) const PADDINGS: [&str; 4] = [
    "padding_top",
    "padding_left",
    "padding_bottom",
    "padding_right",
];

pub(crate) fn color(value: &str) -> bool {
    value.len() == 7
        && value.starts_with('#')
        && value
            .bytes()
            .skip(1)
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The line a value says, or `None` for one that says none; an error is no line at all.
pub(crate) fn line(value: &str) -> Result<Option<Line>, ()> {
    if value == "none" {
        return Ok(None);
    }
    let parts: Vec<&str> = value.split(' ').collect();
    let least = |text: &str| {
        text.parse::<f64>()
            .ok()
            .filter(|v| (0.0..=1584.0).contains(v))
    };
    let (Some(style), Some(width), Some(shade)) = (
        parts
            .first()
            .filter(|s| matches!(**s, "single" | "double" | "dashed" | "dotted")),
        parts.get(1).and_then(|w| least(w)),
        parts.get(2).filter(|c| color(c)),
    ) else {
        return Err(());
    };
    let space = match parts.get(3) {
        None => 0.0,
        Some(text) => least(text).ok_or(())?,
    };
    if parts.len() > 4 {
        return Err(());
    }
    Ok(Some(Line {
        style: (*style).to_owned(),
        width,
        color: (*shade).to_owned(),
        space,
    }))
}

impl Line {
    /// The width in eighths of a point, which is what Word counts in.
    pub fn eighths(&self) -> i64 {
        ((self.width * 8.0).round() as i64).clamp(2, 96)
    }

    /// The line as the formatting maps hold it, as thick as both formats have.
    pub fn said(&self) -> String {
        let width = said(self.eighths() as f64 / 8.0);
        let space = self.space.round().clamp(0.0, 31.0);
        let mut out = format!("{} {width} {}", self.style, self.color);
        if space > 0.0 {
            out.push(' ');
            out.push_str(&said(space));
        }
        out
    }
}

/// A place the words after a tab go to: `"72 left"`, `"468 right dots"`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Tab {
    pub at: f64,
    /// `left`, `center`, `right` or `decimal`; and `clear`, while Word's are read.
    pub kind: String,
    /// `dots`, `dashes`, `line`, or nothing.
    pub fill: String,
}

pub(crate) fn tabs(value: &str) -> Option<Vec<Tab>> {
    if value == "none" {
        return Some(Vec::new());
    }
    let mut out = Vec::new();
    for stop in value.split(';') {
        let parts: Vec<&str> = stop.split_whitespace().collect();
        let at = parts
            .first()?
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && v.abs() <= 100_000.0)?;
        let kind = parts.get(1).copied().unwrap_or("left");
        let fill = parts.get(2).copied().unwrap_or("");
        let known = matches!(kind, "left" | "center" | "right" | "decimal" | "clear")
            && matches!(fill, "" | "dots" | "dashes" | "line");
        if !known || parts.len() > 3 {
            return None;
        }
        out.push(Tab {
            at,
            kind: kind.into(),
            fill: fill.into(),
        });
    }
    Some(out)
}

/// The stops in order, one to a place, no more than Word holds.
pub(crate) fn tabs_said(stops: &[Tab]) -> String {
    let mut stops: Vec<Tab> = stops.to_vec();
    for stop in &mut stops {
        stop.at = (stop.at.clamp(-1584.0, 1584.0) * 20.0).round() / 20.0;
    }
    stops.sort_by(|a, b| a.at.total_cmp(&b.at));
    stops.dedup_by(|a, b| a.at == b.at);
    stops.truncate(64);
    if stops.is_empty() {
        return "none".into();
    }
    let each = stops.iter().map(|stop| {
        let fill = if stop.fill.is_empty() { "" } else { " " };
        format!("{} {}{fill}{}", said(stop.at), stop.kind, stop.fill)
    });
    each.collect::<Vec<_>>().join("; ")
}

/// Puts the values of one map into the form there is for each.
pub(crate) fn measure(format: &mut Format) {
    for (key, value) in format.iter_mut() {
        if key.starts_with("border_") {
            if let Ok(Some(line)) = line(value) {
                *value = line.said();
            }
        } else if key.starts_with("padding_") || key == "tab_distance" {
            if let Ok(number) = value.parse::<f64>() {
                *value = said((number.clamp(0.0, 1584.0) * 20.0).round() / 20.0);
            }
        } else if key == "tabs" {
            if let Some(stops) = tabs(value) {
                *value = tabs_said(&stops);
            }
        } else if key == "height" {
            let sign = value.len() - value.trim_start_matches(['>', '=']).len();
            if let Ok(number) = value[sign..].parse::<f64>() {
                let number = (number.clamp(0.0, 1584.0) * 20.0).round() / 20.0;
                *value = format!("{}{}", &value[..sign], said(number));
            }
        } else if key == "width" {
            if let Some(share) = share(value) {
                *value = format!("{}%", said(share.clamp(1.0, 100.0)));
            }
        }
    }
}

/// A share of the width there is: `"50%"`.
pub(crate) fn share(value: &str) -> Option<f64> {
    value
        .strip_suffix('%')?
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > 0.0)
}

/// What each style says with all it is based on, but not the document's defaults.
#[derive(Default)]
pub(crate) struct Chains {
    all: HashMap<(String, String), Format>,
    /// The id of the style of a paragraph that names none.
    body: String,
}

impl Chains {
    pub fn of(text: &OfficeText) -> Chains {
        let mut own: HashMap<(&str, &str), (&str, &Format)> = HashMap::new();
        for style in &text.styles {
            own.entry((&style.kind, &style.id))
                .or_insert((&style.based_on, &style.format));
        }
        let mut chains = Chains::default();
        for style in &text.styles {
            let mut out = Format::new();
            let mut next = style.id.as_str();
            for _ in 0..32 {
                let Some((based_on, format)) = own.get(&(style.kind.as_str(), next)) else {
                    break;
                };
                for (key, value) in *format {
                    out.entry(key.clone()).or_insert_with(|| value.clone());
                }
                if *based_on == next {
                    break;
                }
                next = based_on;
            }
            if style.kind == "paragraph" && style.role == "body" && chains.body.is_empty() {
                chains.body.clone_from(&style.id);
            }
            chains
                .all
                .entry((style.kind.clone(), style.id.clone()))
                .or_insert(out);
        }
        chains
    }

    pub fn get(&self, kind: &str, id: &str) -> Option<&Format> {
        let id = if id.is_empty() && kind == "paragraph" {
            &self.body
        } else {
            id
        };
        self.all.get(&(kind.to_owned(), id.to_owned()))
    }
}

// ---- Tab stops ---------------------------------------------------------------------------------

/// Word's stops add to those of the style below, and some take one away: here each says all of
/// its own.
pub(crate) fn whole_tabs(text: &mut OfficeText) {
    fn over(below: &[Tab], own: &str) -> Vec<Tab> {
        let mut out = below.to_vec();
        for stop in tabs(own).unwrap_or_default() {
            out.retain(|t| (t.at - stop.at).abs() > 0.03);
            if stop.kind != "clear" {
                out.push(stop);
            }
        }
        out
    }
    fn find(
        id: &str,
        own: &HashMap<String, (String, Option<String>)>,
        found: &mut HashMap<String, Vec<Tab>>,
        root: &[Tab],
        depth: usize,
    ) -> Vec<Tab> {
        if let Some(done) = found.get(id) {
            return done.clone();
        }
        let Some((based_on, said)) = own.get(id).filter(|_| depth < 32) else {
            return root.to_vec();
        };
        let below = find(based_on, own, found, root, depth + 1);
        let out = said.as_ref().map_or(below.clone(), |s| over(&below, s));
        found.insert(id.to_owned(), out.clone());
        out
    }
    let root = match text.defaults.get_mut("tabs") {
        Some(own) => {
            let root = over(&[], own);
            *own = tabs_said(&root);
            root
        }
        None => Vec::new(),
    };
    let paragraphs = text.styles.iter().filter(|s| s.kind == "paragraph");
    let own: HashMap<String, (String, Option<String>)> = paragraphs
        .map(|s| {
            let said = s.format.get("tabs").cloned();
            (s.id.clone(), (s.based_on.clone(), said))
        })
        .collect();
    let mut found = HashMap::new();
    let mut body = root.clone();
    for style in &mut text.styles {
        let Some(own_tabs) = style.format.get("tabs").cloned() else {
            if style.role == "body" && style.kind == "paragraph" {
                body = find(&style.id, &own, &mut found, &root, 0);
            }
            continue;
        };
        let all = if style.kind == "paragraph" {
            find(&style.id, &own, &mut found, &root, 0)
        } else {
            over(&[], &own_tabs)
        };
        style.format.insert("tabs".into(), tabs_said(&all));
        if style.role == "body" && style.kind == "paragraph" {
            body = all;
        }
    }
    text.each_block_mut(&mut |block| {
        if let Some(said) = block.format.get("tabs") {
            let below = if block.style.is_empty() {
                body.clone()
            } else {
                find(&block.style, &own, &mut found, &root, 0)
            };
            let all = tabs_said(&over(&below, said));
            block.format.insert("tabs".into(), all);
        }
    });
}

/// The stops as Word is told them: with those of the style below that are not among them taken
/// away.
pub(crate) fn word_tabs(own: &str, below: Option<&String>) -> String {
    let mut stops = tabs(own).unwrap_or_default();
    for under in below.and_then(|b| tabs(b)).unwrap_or_default() {
        if stops.iter().all(|t| (t.at - under.at).abs() > 0.03) {
            stops.push(Tab {
                kind: "clear".into(),
                fill: String::new(),
                ..under
            });
        }
    }
    tabs_said(&stops)
}

/// Stops that say what is said below already say nothing.
pub(crate) fn needed_tabs(text: &mut OfficeText) {
    let chains = Chains::of(text);
    let root = text
        .defaults
        .get("tabs")
        .cloned()
        .unwrap_or_else(|| "none".into());
    if root == "none" {
        text.defaults.remove("tabs");
    }
    let below = |id: &str| {
        chains
            .get("paragraph", id)
            .and_then(|f| f.get("tabs"))
            .unwrap_or(&root)
            .clone()
    };
    for style in text.styles.iter_mut().filter(|s| s.kind == "paragraph") {
        if let Some(own) = style.format.get("tabs") {
            let under = if style.based_on.is_empty() {
                root.clone()
            } else {
                below(&style.based_on)
            };
            if *own == under {
                style.format.remove("tabs");
            }
        }
    }
    text.each_block_mut(&mut |block| {
        if let Some(own) = block.format.get("tabs") {
            if *own == below(&block.style) {
                block.format.remove("tabs");
            }
        }
    });
}

/// OpenDocument counts from where the paragraph's words begin, Word and this model from the edge
/// of the page's text: `sign` is 1 to read and -1 to write.
pub(crate) fn shift_tabs(text: &mut OfficeText, sign: f64) {
    let chains = Chains::of(text);
    let root = text.defaults.get("tabs").cloned();
    let base = number(&text.defaults, "indent_left").unwrap_or(0.0);
    let moved = |value: &str, by: f64| {
        let mut stops = tabs(value).unwrap_or_default();
        for stop in &mut stops {
            stop.at += by * sign;
        }
        tabs_said(&stops)
    };
    if let Some(own) = &root {
        text.defaults.insert("tabs".into(), moved(own, base));
    }
    let of = |kind: &str, id: &str| {
        let chain = chains.get(kind, id);
        (
            chain.and_then(|f| f.get("tabs")).or(root.as_ref()).cloned(),
            chain.and_then(|f| number(f, "indent_left")).unwrap_or(base),
        )
    };
    for style in text.styles.iter_mut().filter(|s| s.kind == "paragraph") {
        if let (Some(stops), indent) = of("paragraph", &style.id) {
            style.format.insert("tabs".into(), moved(&stops, indent));
        }
    }
    let levels: HashMap<String, Vec<f64>> = text
        .lists
        .iter()
        .map(|l| (l.id.clone(), l.levels.iter().map(|v| v.indent).collect()))
        .collect();
    text.each_block_mut(&mut |block| {
        if matches!(block.kind.as_str(), "table" | "contents") {
            return;
        }
        let (stops, indent) = of("paragraph", &block.style);
        let stops = block.format.get("tabs").cloned().or(stops);
        let Some(stops) = stops else {
            return;
        };
        let listed = levels
            .get(&block.list)
            .and_then(|l| l.get(block.list_level.saturating_sub(1)));
        let indent = number(&block.format, "indent_left")
            .or(listed.copied())
            .unwrap_or(indent);
        block.format.insert("tabs".into(), moved(&stops, indent));
    });
    needed_tabs(text);
}

// ---- Tables ------------------------------------------------------------------------------------

/// The column each cell begins in, row by row.
pub(crate) fn places(block: &Block) -> Vec<Vec<usize>> {
    let mut above: Vec<usize> = Vec::new();
    let mut out = Vec::with_capacity(block.rows.len());
    for row in &block.rows {
        for left in &mut above {
            *left = left.saturating_sub(1);
        }
        let mut column = 0;
        let mut places = Vec::with_capacity(row.cells.len());
        for cell in &row.cells {
            while above.get(column).is_some_and(|left| *left > 0) {
                column += 1;
            }
            places.push(column);
            let wide = cell.column_span.clamp(1, 1001);
            if above.len() < column + wide {
                above.resize(column + wide, 0);
            }
            for left in &mut above[column..column + wide] {
                *left = cell.row_span.max(1);
            }
            column += wide;
        }
        out.push(places);
    }
    out
}

/// `borders` as the sides it stands for, under those that are said one by one.
fn sides(format: &mut Format, inside: bool) {
    let Some(all) = format.remove("borders") else {
        return;
    };
    let value = if all == "none" { "none" } else { PLAIN };
    let inside = if inside { &INSIDE[..] } else { &[] };
    for side in SIDES.iter().chain(inside) {
        format
            .entry((*side).to_owned())
            .or_insert_with(|| value.into());
    }
}

/// Sides that are all plain, or all none, as the one word for it.
pub(crate) fn one_word(format: &mut Format, inside: bool) {
    let inside = if inside { &INSIDE[..] } else { &[] };
    let keys: Vec<&str> = SIDES.iter().chain(inside).copied().collect();
    if format.contains_key("borders") && keys.iter().any(|k| format.contains_key(*k)) {
        sides(format, !inside.is_empty());
    }
    let same = |value: &str| {
        keys.iter()
            .all(|k| format.get(*k).is_some_and(|v| v == value))
    };
    let word = if same(PLAIN) {
        "all"
    } else if same("none") {
        "none"
    } else {
        return;
    };
    for key in keys {
        format.remove(key);
    }
    format.insert("borders".into(), word.into());
}

/// The lines a region gives the cell that covers `rows` and `columns` of it.
fn lines_at(
    look: &Format,
    (row, column): (usize, usize),
    (down, wide): (usize, usize),
    (rows, columns): (std::ops::Range<usize>, std::ops::Range<usize>),
    out: &mut Format,
) {
    let edge = |outer: bool, side: &str, inside: &str| {
        look.get(if outer { side } else { inside }).cloned()
    };
    for (side, value) in [
        (SIDES[0], edge(row <= rows.start, SIDES[0], INSIDE[0])),
        (SIDES[1], edge(column <= columns.start, SIDES[1], INSIDE[1])),
        (SIDES[2], edge(row + down >= rows.end, SIDES[2], INSIDE[0])),
        (
            SIDES[3],
            edge(column + wide >= columns.end, SIDES[3], INSIDE[1]),
        ),
    ] {
        if let Some(value) = value {
            out.insert(side.into(), value);
        }
    }
}

/// Gives a table's lines and paddings to its cells, and back to the table what every cell has.
pub(crate) fn settle_table(block: &mut Block) {
    if block.kind != "table" {
        return;
    }
    if block.format.get("indent_left").is_some_and(|v| v == "0") {
        block.format.remove("indent_left");
    }
    let bare = |line: &mut String| {
        if let Ok(Some(mut own)) = self::line(line) {
            own.space = 0.0;
            *line = own.said();
        }
    };
    for (key, value) in &mut block.format {
        if key.starts_with("border_") {
            bare(value);
        }
    }
    if block.rows.iter().all(|r| r.cells.is_empty()) {
        one_word(&mut block.format, true);
        return;
    }
    let mut table = Format::new();
    for key in SIDES.iter().chain(&INSIDE).chain(&["borders"]) {
        if let Some(value) = block.format.remove(*key) {
            table.insert((*key).to_owned(), value);
        }
    }
    sides(&mut table, true);
    let places = places(block);
    let rows = block.rows.len();
    let columns = crate::docx_write::columns(block);
    for (at, row) in block.rows.iter_mut().enumerate() {
        for (cell, column) in row.cells.iter_mut().zip(&places[at]) {
            for (key, value) in &mut cell.format {
                if key.starts_with("border_") {
                    bare(value);
                }
            }
            sides(&mut cell.format, false);
            let mut given = Format::new();
            let size = (cell.row_span.max(1), cell.column_span.max(1));
            lines_at(
                &table,
                (at, *column),
                size,
                (0..rows, 0..columns),
                &mut given,
            );
            for key in PADDINGS {
                if let Some(value) = block.format.get(key) {
                    given.insert(key.into(), value.clone());
                }
            }
            for (key, value) in given {
                cell.format.entry(key).or_insert(value);
            }
            one_word(&mut cell.format, false);
        }
    }
    for key in PADDINGS.iter().chain(&["borders"]) {
        block.format.remove(*key);
        let mut cells = block.rows.iter().flat_map(|r| &r.cells);
        let first = cells.next().and_then(|c| c.format.get(*key)).cloned();
        let Some(first) = first else {
            continue;
        };
        if cells.all(|c| c.format.get(*key) == Some(&first)) {
            for cell in block.rows.iter_mut().flat_map(|r| &mut r.cells) {
                cell.format.remove(*key);
            }
            block.format.insert((*key).to_owned(), first);
        }
    }
}

/// What a part of a table style gives the cells of that part.
#[derive(Clone, Debug, Default)]
pub(crate) struct StylePart {
    /// Word's name of it: `wholeTable`, `firstRow`, `band1Horz`.
    pub name: String,
    /// Lines, `background`, `align` and paddings.
    pub cell: Format,
    pub paragraph: Format,
    pub run: Format,
}

/// Which parts of its style a table shows.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Shown {
    pub first_row: bool,
    pub last_row: bool,
    pub first_column: bool,
    pub last_column: bool,
    pub row_bands: bool,
    pub column_bands: bool,
    pub row_band: usize,
    pub column_band: usize,
}

const ORDER: [&[&str]; 6] = [
    &["wholeTable"],
    &["band1Vert", "band2Vert"],
    &["band1Horz", "band2Horz"],
    &["firstRow", "lastRow"],
    &["firstCol", "lastCol"],
    &["nwCell", "neCell", "swCell", "seCell"],
];

/// Gives the cells what the parts of the table's style say of them, where neither they nor the
/// words in them say it themselves. `parts` are the style's, those it is based on first.
pub(crate) fn dress(block: &mut Block, parts: &[StylePart], shown: Shown, chains: &Chains) {
    if parts.is_empty() {
        return;
    }
    let places = places(block);
    let rows = block.rows.len();
    let columns = crate::docx_write::columns(block);
    // Where a part is that the cell stands in.
    let region = |name: &str, row: usize, column: usize, down: usize, wide: usize| {
        let (first, last) = (
            usize::from(shown.first_row),
            rows - usize::from(shown.last_row).min(rows),
        );
        let (left, right) = (
            usize::from(shown.first_column),
            columns - usize::from(shown.last_column).min(columns),
        );
        let top = shown.first_row && row == 0;
        let bottom = shown.last_row && row + down >= rows;
        let start = shown.first_column && column == 0;
        let end = shown.last_column && column + wide >= columns;
        let band = |at: usize, from: usize, to: usize, size: usize, second: bool| {
            (at >= from && at < to && ((at - from) / size % 2 == 1) == second).then(|| {
                let begin = from + (at - from) / size * size;
                begin..(begin + size).min(to)
            })
        };
        let row_only = row..row + down;
        let column_only = column..column + wide;
        match name {
            "wholeTable" => Some((0..rows, 0..columns)),
            "band1Horz" | "band2Horz" if shown.row_bands => {
                band(row, first, last, shown.row_band, name == "band2Horz").map(|r| (r, 0..columns))
            }
            "band1Vert" | "band2Vert" if shown.column_bands => {
                band(column, left, right, shown.column_band, name == "band2Vert")
                    .map(|c| (0..rows, c))
            }
            "firstRow" if top => Some((row_only, 0..columns)),
            "lastRow" if bottom => Some((row_only, 0..columns)),
            "firstCol" if start => Some((0..rows, column_only)),
            "lastCol" if end => Some((0..rows, column_only)),
            "nwCell" if top && start => Some((row_only, column_only)),
            "neCell" if top && end => Some((row_only, column_only)),
            "swCell" if bottom && start => Some((row_only, column_only)),
            "seCell" if bottom && end => Some((row_only, column_only)),
            _ => None,
        }
    };
    for (at, row) in block.rows.iter_mut().enumerate() {
        for (cell, column) in row.cells.iter_mut().zip(&places[at]) {
            let (down, wide) = (cell.row_span.max(1), cell.column_span.max(1));
            let mut given = StylePart::default();
            for part in ORDER
                .iter()
                .flat_map(|names| parts.iter().filter(|p| names.contains(&p.name.as_str())))
            {
                let Some(region) = region(&part.name, at, *column, down, wide) else {
                    continue;
                };
                let own = part.cell.iter().filter(|(k, _)| !k.starts_with("border"));
                given.cell.extend(own.map(|(k, v)| (k.clone(), v.clone())));
                lines_at(
                    &part.cell,
                    (at, *column),
                    (down, wide),
                    region,
                    &mut given.cell,
                );
                given.paragraph.extend(part.paragraph.clone());
                given.run.extend(part.run.clone());
            }
            give(cell, &given, chains);
        }
    }
}

fn give(cell: &mut Cell, given: &StylePart, chains: &Chains) {
    sides(&mut cell.format, false);
    for (key, value) in &given.cell {
        cell.format
            .entry(key.clone())
            .or_insert_with(|| value.clone());
    }
    fn words(blocks: &mut [Block], given: &StylePart, chains: &Chains) {
        for block in blocks {
            if block.kind == "table" {
                continue;
            }
            let chain = chains.get("paragraph", &block.style);
            let says = |key: &String| chain.is_some_and(|c| c.contains_key(key));
            for (key, value) in given.paragraph.iter().filter(|(k, _)| !says(k)) {
                block
                    .format
                    .entry(key.clone())
                    .or_insert_with(|| value.clone());
            }
            let letters: Vec<_> = given.run.iter().filter(|(k, _)| !says(k)).collect();
            for run in &mut block.runs {
                dress_run(run, &letters, chains);
            }
            words(&mut block.blocks, given, chains);
        }
    }
    words(&mut cell.blocks, given, chains);
}

fn dress_run(run: &mut Run, letters: &[(&String, &String)], chains: &Chains) {
    if !matches!(run.kind.as_str(), "text" | "field" | "reference") {
        return;
    }
    let style = run.format.get("style").cloned().unwrap_or_default();
    let named = chains.get("character", &style);
    for (key, value) in letters {
        if !named.is_some_and(|f| f.contains_key(*key)) {
            run.format
                .entry((*key).clone())
                .or_insert_with(|| (*value).clone());
        }
    }
}

/// Whether a table style's key is of the table and its cells and not of the words in them.
pub(crate) fn of_the_table(key: &str) -> bool {
    key == "background" || key == "borders" || key.starts_with("border_") || of_padding(key)
}

pub(crate) fn of_padding(key: &str) -> bool {
    PADDINGS.contains(&key)
}

/// OpenDocument's table styles say nothing of cells, so each cell is given what its table's says.
pub(crate) fn flatten_tables(text: &mut OfficeText) {
    let any = |s: &crate::text::Style| s.kind == "table" && s.format.keys().any(|k| k != "align");
    if !text.styles.iter().any(any) {
        return;
    }
    let chains = Chains::of(text);
    text.each_block_mut(&mut |block| {
        let Some(format) = chains
            .get("table", &block.style)
            .filter(|_| block.kind == "table")
        else {
            return;
        };
        let mut part = StylePart {
            name: "wholeTable".into(),
            ..StylePart::default()
        };
        for (key, value) in format {
            let map = if of_the_table(key) {
                &mut part.cell
            } else if key == "align" {
                continue;
            } else if crate::odf_text::is_paragraph_key(key) {
                &mut part.paragraph
            } else {
                &mut part.run
            };
            map.insert(key.clone(), value.clone());
        }
        sides(&mut part.cell, true);
        // What the table says itself comes before its style.
        if block.format.contains_key("borders") {
            part.cell.retain(|k, _| !k.starts_with("border"));
        }
        part.cell.retain(|k, _| !block.format.contains_key(k));
        let shown = Shown {
            first_row: false,
            last_row: false,
            first_column: false,
            last_column: false,
            row_bands: false,
            column_bands: false,
            row_band: 1,
            column_band: 1,
        };
        dress(block, &[part], shown, &chains);
        for cell in block.rows.iter_mut().flat_map(|r| &mut r.cells) {
            one_word(&mut cell.format, false);
        }
    });
}
