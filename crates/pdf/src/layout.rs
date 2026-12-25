//! Reading order: placed glyphs become pieces of lines, columns are found by the gutters between
//! them, and each column reads from top to bottom. Text set at a quarter turn is read in its own
//! direction after the upright text.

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

/// The text and runs of one page, in reading order. Glyphs are in display coordinates.
pub fn read(glyphs: &[Placed]) -> (String, Vec<Run>) {
    let mut text = String::new();
    let mut runs = Vec::new();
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
            write_line(&pieces, &items, &line, &mut text, &mut runs);
        }
    }
    (text, runs)
}

fn pieces(items: &[Item]) -> Vec<Piece> {
    // Lines: glyphs whose baselines lie within half a size of the line's largest glyph.
    let mut down: Vec<usize> = (0..items.len()).collect();
    down.sort_by(|&a, &b| {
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
        line.sort_by(|&a, &b| items[a].x.total_cmp(&items[b].x).then(a.cmp(&b)));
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
    out.sort_by(|a, b| a.line.cmp(&b.line).then(a.x.total_cmp(&b.x)));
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
    sizes.sort_by(f64::total_cmp);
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
    candidates.sort_by(|a, b| b.0.total_cmp(&a.0));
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
            lengths.sort_unstable();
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

fn right_to_left(c: char) -> bool {
    matches!(guion_unicode::props::bidi_class(c), "R" | "AL")
}

fn left_to_right(c: char) -> bool {
    matches!(guion_unicode::props::bidi_class(c), "L" | "EN" | "AN")
}

/// Glyph texts in visual order (left to right) into reading order. This is the reordering of
/// runs, not the whole of UAX #9: the paragraph runs the way most of its letters do.
fn logical(units: &mut [(String, usize)]) {
    let strong = |f: fn(char) -> bool, u: &[(String, usize)]| {
        u.iter().filter(|(t, _)| t.chars().any(f)).count()
    };
    let rtl = strong(right_to_left, units);
    if rtl == 0 {
        return;
    }
    let base_rtl = rtl > strong(|c| guion_unicode::props::bidi_class(c) == "L", units);
    let inner: fn(char) -> bool = if base_rtl {
        left_to_right
    } else {
        right_to_left
    };
    if base_rtl {
        units.reverse();
    }
    let has = |u: &(String, usize)| u.0.chars().any(inner);
    let neutral = |u: &(String, usize)| !u.0.chars().any(|c| right_to_left(c) || left_to_right(c));
    let mut at = 0;
    while at < units.len() {
        if !has(&units[at]) {
            at += 1;
            continue;
        }
        let mut last = at;
        let mut next = at + 1;
        while next < units.len() && (has(&units[next]) || neutral(&units[next])) {
            if has(&units[next]) {
                last = next;
            }
            next += 1;
        }
        units[at..=last].reverse();
        at = last + 1;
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
    order.sort_by(|&a, &b| pieces[a].x.total_cmp(&pieces[b].x));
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
