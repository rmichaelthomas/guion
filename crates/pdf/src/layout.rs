//! Reading order: placed glyphs become pieces of lines, columns are found by the gutters between
//! them, and each column reads from top to bottom. Text set at a quarter turn is read in its own
//! direction after the upright text.

use guion_sort::ColdSort as _;
use std::collections::HashMap;

use crate::content::Placed;

/// A stretch of one line in one font and size.
#[derive(Clone, Debug)]
pub struct Run {
    pub text: String,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub size: f64,
    pub font: usize,
}

/// A glyph turned so that its text runs towards +x.
struct Item<'a> {
    glyph: &'a Placed,
    x: f64,
    y: f64,
    end: f64,
}

/// A piece of a line without a wide gap in it.
struct Piece {
    items: Vec<usize>,
    x: f64,
    end: f64,
    size: f64,
    /// The baseline of its largest glyph.
    y: f64,
    /// Which line, numbered down the page.
    line: usize,
}

fn quarter(glyph: &Placed) -> usize {
    let (dx, dy) = (glyph.end_x - glyph.x, glyph.end_y - glyph.y);
    if dx.abs() >= dy.abs() {
        if dx >= 0.0 {
            0
        } else {
            2
        }
    } else if dy > 0.0 {
        1
    } else {
        3
    }
}

fn turned(x: f64, y: f64, quarter: usize) -> (f64, f64) {
    match quarter {
        1 => (y, -x),
        2 => (-x, -y),
        3 => (-y, x),
        _ => (x, y),
    }
}

/// The text and runs of one page, in reading order. Glyphs are in display coordinates. `blocks`
/// is the order the document's structure tree gives this page's marked content, when it has one.
pub fn read(glyphs: &[Placed], blocks: Option<&HashMap<i64, u32>>) -> (String, Vec<Run>) {
    let glyphs = &accented(glyphs)[..];
    let mut text = String::new();
    let mut runs = Vec::new();
    match blocks.and_then(|blocks| structured(glyphs, blocks)) {
        Some(parts) => {
            for part in parts {
                lay_out(&part, &mut text, &mut runs);
            }
        }
        None => lay_out(glyphs, &mut text, &mut runs),
    }
    (rejoined(&text), runs)
}

/// The glyphs of a page in the groups its structure tree reads them in, or `None` when the tree
/// does not account for nearly all of the page. Content outside the tree (running heads, folios)
/// comes before it when it is above all of it, after it otherwise.
fn structured(glyphs: &[Placed], blocks: &HashMap<i64, u32>) -> Option<Vec<Vec<Placed>>> {
    let block = |glyph: &Placed| blocks.get(&glyph.mcid).copied();
    let visible = |glyph: &&Placed| !glyph.text.chars().all(char::is_whitespace);
    let all = glyphs.iter().filter(visible).count();
    let tagged = glyphs
        .iter()
        .filter(visible)
        .filter(|g| block(g).is_some())
        .count();
    if all == 0 || tagged * 10 < all * 9 {
        return None;
    }
    let top = glyphs
        .iter()
        .filter(|g| block(g).is_some())
        .map(|g| g.y)
        .fold(f64::NEG_INFINITY, f64::max);
    let mut ranked: Vec<(u64, &Placed)> = glyphs
        .iter()
        .map(|glyph| {
            let rank = match block(glyph) {
                Some(block) => u64::from(block),
                None if glyph.y > top => 0,
                None => u64::MAX,
            };
            (rank, glyph)
        })
        .collect();
    ranked.cold_sort_by_key(|entry| entry.0);
    let mut groups: Vec<Vec<Placed>> = Vec::new();
    for group in ranked.chunk_by(|a, b| a.0 == b.0) {
        let glyphs = group.iter().map(|entry| entry.1.clone());
        // An element that carries on along the line the one before it ended on (a formula, a
        // note mark) is laid out with it.
        let (first, last) = (group[0].1, groups.last().and_then(|g| g.last()));
        let carries_on = last.is_some_and(|last| {
            let size = last.size.max(first.size).max(1.0);
            (last.y - first.y).abs() <= 0.45 * size
                && first.x >= last.end_x - 0.5 * size
                && first.x - last.end_x <= 2.0 * size
        });
        match groups.last_mut() {
            Some(open) if carries_on => open.extend(glyphs),
            _ => groups.push(glyphs.collect()),
        }
    }
    Some(groups)
}

fn lay_out(glyphs: &[Placed], text: &mut String, runs: &mut Vec<Run>) {
    for direction in [0, 1, 3, 2] {
        let items: Vec<Item> = glyphs
            .iter()
            .filter(|g| quarter(g) == direction)
            .map(|glyph| {
                let (x, y) = turned(glyph.x, glyph.y, direction);
                let (end, _) = turned(glyph.end_x, glyph.end_y, direction);
                Item {
                    glyph,
                    x,
                    y,
                    end: end.max(x),
                }
            })
            .collect();
        if items.is_empty() {
            continue;
        }
        let pieces = pieces(&items);
        let mut order: Vec<Vec<usize>> = Vec::new();
        let all: Vec<usize> = (0..pieces.len()).collect();
        columns(&pieces, &items, all, 0, &mut order);
        for line in order {
            write_line(&pieces, &items, &line, text, runs);
        }
    }
}

/// The combining mark a glyph drawn over a letter stands for.
fn mark_of(text: &str) -> Option<char> {
    let mut chars = text.chars();
    let (c, None) = (chars.next()?, chars.next()) else {
        return None;
    };
    Some(match c {
        '\u{300}'..='\u{36F}' => c,
        '`' => '\u{300}',
        '´' => '\u{301}',
        'ˆ' => '\u{302}',
        '˜' => '\u{303}',
        '¯' => '\u{304}',
        '˘' => '\u{306}',
        '˙' => '\u{307}',
        '¨' => '\u{308}',
        '˚' => '\u{30A}',
        '˝' => '\u{30B}',
        'ˇ' => '\u{30C}',
        _ => return None,
    })
}

/// Accents and overstrikes set as glyphs of their own become part of the character they are
/// drawn over, as in the text of a TeX document.
fn accented(glyphs: &[Placed]) -> std::borrow::Cow<'_, [Placed]> {
    let marks: Vec<(usize, char)> = glyphs
        .iter()
        .enumerate()
        .filter_map(|(at, glyph)| Some((at, mark_of(&glyph.text)?)))
        .collect();
    if marks.is_empty() {
        return glyphs.into();
    }
    let mut out = glyphs.to_vec();
    let mut taken = vec![false; out.len()];
    for (at, mark) in marks {
        let drawn = &glyphs[at];
        let middle = (drawn.x + drawn.end_x) / 2.0;
        // A mark is drawn next to its letter in the content: only those near it are looked at.
        let near = at.saturating_sub(4)..(at + 5).min(glyphs.len());
        let base = near
            .filter(|&other| other != at && mark_of(&glyphs[other].text).is_none())
            .find(|&other| {
                let glyph = &glyphs[other];
                let size = glyph.size.max(1.0);
                quarter(glyph) == 0
                    && middle >= glyph.x - 0.05 * size
                    && middle <= glyph.end_x + 0.05 * size
                    && (glyph.y - drawn.y).abs() <= 0.6 * size
                    && !glyph.text.chars().all(char::is_whitespace)
            });
        if let Some(base) = base {
            let mut joined = std::mem::take(&mut out[base].text);
            joined.push(mark);
            out[base].text =
                guion_unicode::normalize::normalize(&joined, guion_unicode::normalize::Form::Nfc);
            taken[at] = true;
        }
    }
    let mut kept = taken.iter();
    out.retain(|_| !kept.next().copied().unwrap_or(false));
    out.into()
}

/// Words divided at the end of a line are put together again. The hyphen stays when the word
/// is written with it elsewhere on the page, or is already a compound.
fn rejoined(text: &str) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let mut out = String::with_capacity(text.len());
    let mut skip = 0;
    for (number, line) in lines.iter().enumerate() {
        let line = &line[std::mem::take(&mut skip)..];
        if number > 0 {
            out.push('\n');
        }
        let next = lines.get(number + 1).copied().unwrap_or("");
        let soft = line.strip_suffix('\u{AD}');
        let Some(stem) = soft.or_else(|| line.strip_suffix(['-', '\u{2010}'])) else {
            out.push_str(line);
            continue;
        };
        let head = stem.rsplit(' ').next().unwrap_or("");
        let tail = next.split(' ').next().unwrap_or("");
        let divided = head.chars().rev().take(2).filter(|c| c.is_lowercase()).count() == 2
            && tail.chars().next().is_some_and(char::is_lowercase)
            // The word after a hanging hyphen ("pre- and post-") is not the rest of it.
            && !matches!(tail, "and" | "or" | "to");
        if !divided {
            out.push_str(line);
            continue;
        }
        let rest = tail.trim_end_matches(|c: char| !c.is_alphanumeric());
        let compound = soft.is_none()
            && (head.contains(['-', '\u{2010}']) || text.contains(&format!("{head}-{rest}")));
        out.push_str(stem);
        if compound {
            out.push('-');
        }
        out.push_str(tail);
        skip = tail.len() + usize::from(next.len() > tail.len());
        // The rest of the next line may be empty: leave it out with its line break.
    }
    out
}

fn pieces(items: &[Item]) -> Vec<Piece> {
    // Lines: glyphs whose baselines lie within half a size of the line's largest glyph.
    let mut down: Vec<usize> = (0..items.len()).collect();
    down.cold_sort_by(|&a, &b| {
        items[b]
            .y
            .total_cmp(&items[a].y)
            .then(items[a].x.total_cmp(&items[b].x))
    });
    let mut lines: Vec<Vec<usize>> = Vec::new();
    let mut reference = (f64::INFINITY, 0.0f64);
    for &i in &down {
        let item = &items[i];
        let size = item.glyph.size.max(1.0);
        if !lines.is_empty() && (reference.0 - item.y).abs() <= 0.45 * size.max(reference.1) {
            if size > reference.1 {
                reference = (item.y, size);
            }
            if let Some(line) = lines.last_mut() {
                line.push(i);
            }
        } else {
            reference = (item.y, size);
            lines.push(vec![i]);
        }
    }
    let mut out: Vec<Piece> = Vec::new();
    for (number, mut line) in lines.into_iter().enumerate() {
        line.cold_sort_by(|&a, &b| items[a].x.total_cmp(&items[b].x).then(a.cmp(&b)));
        // Glyphs that share a line but not a baseline and lie over one another (a mark beside a
        // label, one row set half over the next) go into pieces of their own.
        let mut open: Vec<Piece> = Vec::new();
        let mut previous: Option<usize> = None;
        for i in line {
            let item = &items[i];
            let size = item.glyph.size.max(1.0);
            // The same glyph drawn twice in nearly the same place is one (false bold).
            if let Some(p) = previous {
                let before = &items[p];
                if before.glyph.text == item.glyph.text
                    && (before.x - item.x).abs() < 0.12 * size
                    && (before.y - item.y).abs() < 0.12 * size
                {
                    continue;
                }
            }
            previous = Some(i);
            let blank = item.glyph.text.chars().all(char::is_whitespace);
            let mut best: Option<(usize, f64)> = None;
            for (at, piece) in open.iter().enumerate() {
                let gap = item.x - piece.end;
                let off = (item.y - piece.y).abs();
                // Off the baseline, only something smaller beside the text belongs to it: a
                // superscript or a subscript.
                let level = off <= 0.12 * size.min(piece.size);
                let script = gap >= -0.2 * size && size <= 0.85 * piece.size;
                if gap <= 0.9 * size.max(piece.size)
                    && (level || script)
                    && best.is_none_or(|(_, o)| off < o)
                {
                    best = Some((at, off));
                }
            }
            match best {
                Some((at, _)) => {
                    let piece = &mut open[at];
                    piece.items.push(i);
                    if !blank {
                        piece.end = piece.end.max(item.end);
                        if size >= piece.size {
                            piece.size = size;
                            piece.y = item.y;
                        }
                    }
                }
                None if !blank => {
                    // Pieces far behind the pen are done.
                    let mut at = 0;
                    while at < open.len() {
                        if item.x - open[at].end > 4.0 * size || open.len() > 8 {
                            out.push(open.remove(at));
                        } else {
                            at += 1;
                        }
                    }
                    open.push(Piece {
                        items: vec![i],
                        x: item.x,
                        end: item.end,
                        y: item.y,
                        size,
                        line: number,
                    });
                }
                None => {}
            }
        }
        out.extend(open);
    }
    out.cold_sort_by(|a, b| a.line.cmp(&b.line).then(a.x.total_cmp(&b.x)));
    out
}

fn characters(piece: &Piece, items: &[Item]) -> usize {
    piece
        .items
        .iter()
        .map(|&i| items[i].glyph.text.chars().count())
        .sum()
}

/// A gutter that splits `group` into two columns of running text.
fn gutter(pieces: &[Piece], items: &[Item], group: &[usize]) -> Option<f64> {
    if group.len() < 6 {
        return None;
    }
    let left = group
        .iter()
        .map(|&i| pieces[i].x)
        .fold(f64::INFINITY, f64::min);
    let right = group
        .iter()
        .map(|&i| pieces[i].end)
        .fold(f64::NEG_INFINITY, f64::max);
    let width = right - left;
    if !(width > 0.0 && width < 1e6) {
        return None;
    }
    let mut sizes: Vec<f64> = group.iter().map(|&i| pieces[i].size).collect();
    sizes.cold_sort_by(f64::total_cmp);
    let size = sizes[sizes.len() / 2];
    let mut line_numbers: Vec<usize> = group.iter().map(|&i| pieces[i].line).collect();
    line_numbers.dedup();
    let allowed = (line_numbers.len() / 8).max(1) as i64;
    // How many pieces cover each half point.
    let bins = (width * 2.0).ceil() as usize + 2;
    let bins = bins.min(20_000);
    let scale = (bins - 2) as f64 / width;
    let mut cover = vec![0i64; bins];
    for &i in group {
        let from = ((pieces[i].x - left) * scale) as usize;
        let to = ((pieces[i].end - left) * scale) as usize;
        cover[from.min(bins - 1)] += 1;
        if to + 1 < bins {
            cover[to + 1] -= 1;
        }
    }
    let mut sum = 0;
    for c in &mut cover {
        sum += *c;
        *c = sum;
    }
    let mut candidates: Vec<(f64, f64)> = Vec::new();
    let mut start = None;
    for (at, &c) in cover.iter().enumerate() {
        if c <= allowed {
            start.get_or_insert(at);
        } else if let Some(from) = start.take() {
            let (a, b) = (left + from as f64 / scale, left + at as f64 / scale);
            if b - a >= 0.6 * size && from > 0 {
                candidates.push((b - a, (a + b) / 2.0));
            }
        }
    }
    candidates.cold_sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, at) in candidates {
        let side = |want_left: bool| {
            let mut lengths: Vec<usize> = group
                .iter()
                .filter(|&&i| {
                    if want_left {
                        pieces[i].end <= at
                    } else {
                        pieces[i].x >= at
                    }
                })
                .map(|&i| characters(&pieces[i], items))
                .collect();
            lengths.cold_sort_unstable();
            lengths
        };
        let (a, b) = (side(true), side(false));
        // Columns of prose have long lines on both sides; the cells of a table do not.
        let prose = |lengths: &[usize]| lengths.len() >= 3 && lengths[lengths.len() / 2] >= 18;
        if prose(&a) && prose(&b) {
            return Some(at);
        }
    }
    None
}

/// Puts the pieces of `group` in reading order, as lines of pieces.
fn columns(
    pieces: &[Piece],
    items: &[Item],
    group: Vec<usize>,
    depth: usize,
    out: &mut Vec<Vec<usize>>,
) {
    let split = if depth < 4 {
        gutter(pieces, items, &group)
    } else {
        None
    };
    let Some(at) = split else {
        let mut line = usize::MAX;
        for i in group {
            if pieces[i].line != line {
                line = pieces[i].line;
                out.push(Vec::new());
            }
            if let Some(last) = out.last_mut() {
                last.push(i);
            }
        }
        return;
    };
    // Pieces across the gutter divide the columns into bands.
    let (mut left, mut right) = (Vec::new(), Vec::new());
    let mut across: Vec<usize> = Vec::new();
    let flush = |left: &mut Vec<usize>, right: &mut Vec<usize>, out: &mut Vec<Vec<usize>>| {
        if !left.is_empty() {
            columns(pieces, items, std::mem::take(left), depth + 1, out);
        }
        if !right.is_empty() {
            columns(pieces, items, std::mem::take(right), depth + 1, out);
        }
    };
    for i in group {
        let piece = &pieces[i];
        if piece.x < at && piece.end > at {
            if across.last().is_some_and(|&l| pieces[l].line != piece.line) {
                out.push(std::mem::take(&mut across));
            }
            flush(&mut left, &mut right, out);
            across.push(i);
        } else {
            if !across.is_empty() {
                out.push(std::mem::take(&mut across));
            }
            if piece.end <= at {
                left.push(i);
            } else {
                right.push(i);
            }
        }
    }
    if !across.is_empty() {
        out.push(across);
    }
    flush(&mut left, &mut right, out);
}

/// Glyph texts in visual order (left to right) into reading order, by the levels UAX #9 gives
/// them.
fn logical(units: &mut [(String, usize)]) {
    let texts: Vec<&str> = units.iter().map(|unit| unit.0.as_str()).collect();
    let Some(order) = guion_unicode::bidi::visual_to_logical(&texts) else {
        return;
    };
    let mut taken: Vec<(String, usize)> = units.iter_mut().map(std::mem::take).collect();
    for (slot, at) in units.iter_mut().zip(order) {
        *slot = std::mem::take(&mut taken[at]);
    }
}

/// Ligatures and Arabic presentation forms as the letters they stand for.
fn expand(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '\u{FB00}'..='\u{FB4F}' | '\u{FB50}'..='\u{FDFF}' | '\u{FE70}'..='\u{FEFE}' => {
                out.push_str(&guion_unicode::normalize::normalize(
                    c.encode_utf8(&mut [0; 4]),
                    guion_unicode::normalize::Form::Nfkc,
                ));
            }
            '\u{A0}' | '\t' => out.push(' '),
            '\0'..='\u{1F}' => {}
            _ => out.push(c),
        }
    }
}

fn write_line(
    pieces: &[Piece],
    items: &[Item],
    line: &[usize],
    text: &mut String,
    runs: &mut Vec<Run>,
) {
    let mut order: Vec<usize> = line.to_vec();
    order.cold_sort_by(|&a, &b| pieces[a].x.total_cmp(&pieces[b].x));
    // The line's glyphs, with a space wherever the pen jumped.
    let mut units: Vec<(String, usize)> = Vec::new();
    let mut end = f64::NEG_INFINITY;
    for &p in &order {
        for (n, &i) in pieces[p].items.iter().enumerate() {
            let item = &items[i];
            let size = item.glyph.size.max(1.0);
            let blank = item.glyph.text.chars().all(char::is_whitespace);
            let gap = item.x - end;
            let spaced = units.last().is_some_and(|(t, _)| t.ends_with(' '));
            if !units.is_empty()
                && !spaced
                && !blank
                && (gap > 0.15 * size || (n == 0 && (gap > 0.0 || gap < -0.5 * size)))
            {
                units.push((" ".to_owned(), usize::MAX));
            }
            if blank {
                if !units.is_empty() && !spaced {
                    units.push((" ".to_owned(), usize::MAX));
                }
            } else {
                units.push((item.glyph.text.clone(), i));
                end = item.end;
            }
        }
    }
    while units.last().is_some_and(|(t, _)| t == " ") {
        units.pop();
    }
    if units.is_empty() {
        return;
    }
    logical(&mut units);
    // Runs: a new one at each change of font or size, and between pieces.
    let mut current: Option<(Run, f64)> = None;
    let mut pending = false;
    let close = |current: &mut Option<(Run, f64)>, runs: &mut Vec<Run>| {
        if let Some((mut run, end)) = current.take() {
            run.width = end - run.x;
            runs.push(run);
        }
    };
    let mut whole = String::new();
    for (unit, i) in &units {
        if *i == usize::MAX {
            pending = true;
            whole.push(' ');
            continue;
        }
        let item = &items[*i];
        expand(unit, &mut whole);
        let glyph = item.glyph;
        let breaks = current.as_ref().is_some_and(|(run, end)| {
            run.font != glyph.font
                || (run.size - glyph.size).abs() > 0.05
                || (item.x - end) > 0.9 * glyph.size.max(1.0)
        });
        if breaks {
            close(&mut current, runs);
        }
        match current.as_mut() {
            Some((run, end)) => {
                if pending {
                    run.text.push(' ');
                }
                expand(unit, &mut run.text);
                *end = end.max(item.end);
            }
            None => {
                let mut run = Run {
                    text: String::new(),
                    x: glyph.x,
                    y: glyph.y,
                    width: 0.0,
                    size: glyph.size,
                    font: glyph.font,
                };
                expand(unit, &mut run.text);
                current = Some((run, item.end));
            }
        }
        pending = false;
    }
    close(&mut current, runs);
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(&whole);
}
