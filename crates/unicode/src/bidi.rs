//! The bidirectional algorithm, UAX #9: rules P1 to P3, X1 to X10, W1 to W7, N0 to N2, I1, I2
//! and L1 to L4.

use crate::props::T_BIDI;
use crate::tables::*;
use guion_sort::ColdSort as _;

/// The paragraph direction a caller asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Direction {
    /// From the first strong character (rules P2 and P3).
    Auto,
    Ltr,
    Rtl,
}

impl Direction {
    /// `auto`, `ltr` or `rtl`.
    pub fn from_name(name: &str) -> Option<Direction> {
        match name {
            "auto" => Some(Direction::Auto),
            "ltr" => Some(Direction::Ltr),
            "rtl" => Some(Direction::Rtl),
            _ => None,
        }
    }
}

const MAX_DEPTH: u8 = 125;

fn class_of(c: char) -> u8 {
    T_BIDI.get8(c as u32)
}

/// Rule X9: these take no part after the explicit levels are known.
fn removed(class: u8) -> bool {
    matches!(class, BC_RLE | BC_LRE | BC_RLO | BC_LRO | BC_PDF | BC_BN)
}

fn initiator(class: u8) -> bool {
    matches!(class, BC_LRI | BC_RLI | BC_FSI)
}

fn of_level(level: u8) -> u8 {
    if level & 1 == 1 {
        BC_R
    } else {
        BC_L
    }
}

/// Rules P2 and P3 over `classes`: the level of the first strong character outside isolates. For
/// an FSI (`isolated`) the search ends at the matching PDI.
fn first_strong(classes: &[u8], isolated: bool) -> u8 {
    let mut depth = 0usize;
    for &class in classes {
        match class {
            _ if initiator(class) => depth += 1,
            BC_PDI if depth == 0 && isolated => break,
            BC_PDI => depth = depth.saturating_sub(1),
            BC_B => break,
            BC_L if depth == 0 => return 0,
            BC_R | BC_AL if depth == 0 => return 1,
            _ => {}
        }
    }
    0
}

#[derive(Clone, Copy)]
struct Entry {
    level: u8,
    forced: Option<u8>,
    isolate: bool,
}

/// The resolved level of each character of one paragraph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paragraph {
    /// 0 for left to right, 1 for right to left.
    pub level: u8,
    /// `None` for a character rule X9 removes.
    pub levels: Vec<Option<u8>>,
}

/// Resolves one paragraph given as bidirectional classes (`BC_*` values). `chars` are the
/// characters for the bracket pairs of rule N0; it may be empty when there are none.
pub fn resolve_classes(original: &[u8], chars: &[char], direction: Direction) -> Paragraph {
    let count = original.len();
    let base = match direction {
        Direction::Auto => first_strong(original, false),
        Direction::Ltr => 0,
        Direction::Rtl => 1,
    };
    let mut classes = original.to_vec();
    let mut levels = vec![base; count];

    // X1 to X8.
    let mut stack = vec![Entry {
        level: base,
        forced: None,
        isolate: false,
    }];
    let (mut overflow_isolates, mut overflow_embeddings, mut isolates) = (0usize, 0usize, 0usize);
    for at in 0..count {
        let class = original[at];
        let top = *stack.last().expect("the stack is never emptied");
        match class {
            BC_RLE | BC_LRE | BC_RLO | BC_LRO | BC_RLI | BC_LRI | BC_FSI => {
                let isolate = initiator(class);
                levels[at] = top.level;
                if isolate {
                    if let Some(forced) = top.forced {
                        classes[at] = forced;
                    }
                }
                let right = match class {
                    BC_RLE | BC_RLO | BC_RLI => true,
                    BC_FSI => first_strong(&original[at + 1..], true) == 1,
                    _ => false,
                };
                let next = if right {
                    (top.level + 1) | 1
                } else {
                    (top.level + 2) & !1
                };
                if next <= MAX_DEPTH && overflow_isolates == 0 && overflow_embeddings == 0 {
                    isolates += usize::from(isolate);
                    stack.push(Entry {
                        level: next,
                        forced: match class {
                            BC_RLO => Some(BC_R),
                            BC_LRO => Some(BC_L),
                            _ => None,
                        },
                        isolate,
                    });
                } else if isolate {
                    overflow_isolates += 1;
                } else if overflow_isolates == 0 {
                    overflow_embeddings += 1;
                }
            }
            BC_PDI => {
                if overflow_isolates > 0 {
                    overflow_isolates -= 1;
                } else if isolates > 0 {
                    overflow_embeddings = 0;
                    while stack.last().is_some_and(|entry| !entry.isolate) {
                        stack.pop();
                    }
                    stack.pop();
                    isolates -= 1;
                }
                let top = *stack.last().expect("the stack is never emptied");
                levels[at] = top.level;
                if let Some(forced) = top.forced {
                    classes[at] = forced;
                }
            }
            BC_PDF => {
                levels[at] = top.level;
                if overflow_isolates > 0 {
                } else if overflow_embeddings > 0 {
                    overflow_embeddings -= 1;
                } else if !top.isolate && stack.len() >= 2 {
                    stack.pop();
                }
            }
            BC_B => levels[at] = base,
            BC_BN => levels[at] = top.level,
            _ => {
                levels[at] = top.level;
                if let Some(forced) = top.forced {
                    classes[at] = forced;
                }
            }
        }
    }

    // BD9: the PDI that matches each isolate initiator.
    let mut matching: Vec<Option<usize>> = vec![None; count];
    let mut matched = vec![false; count];
    let mut open = Vec::new();
    for (at, &class) in original.iter().enumerate() {
        if initiator(class) {
            open.push(at);
        } else if class == BC_PDI {
            if let Some(from) = open.pop() {
                matching[from] = Some(at);
                matched[at] = true;
            }
        } else if class == BC_B {
            open.clear();
        }
    }

    // X10: level runs, chained into isolating run sequences.
    let kept: Vec<usize> = (0..count).filter(|&at| !removed(original[at])).collect();
    let mut runs: Vec<(usize, usize)> = Vec::new();
    let mut from = 0;
    for at in 1..=kept.len() {
        if at == kept.len() || levels[kept[at]] != levels[kept[from]] {
            runs.push((from, at));
            from = at;
        }
    }
    let mut starting_at = vec![usize::MAX; count];
    for (number, &(start, _)) in runs.iter().enumerate() {
        starting_at[kept[start]] = number;
    }
    let resolved_from = levels.clone();
    let mut sequence: Vec<usize> = Vec::new();
    for (number, &(start, _)) in runs.iter().enumerate() {
        if original[kept[start]] == BC_PDI && matched[kept[start]] {
            continue;
        }
        sequence.clear();
        let mut run = number;
        let first = start;
        let last = loop {
            let (start, end) = runs[run];
            sequence.extend_from_slice(&kept[start..end]);
            match matching[kept[end - 1]] {
                Some(pdi) if starting_at[pdi] != usize::MAX => run = starting_at[pdi],
                _ => break end - 1,
            }
        };
        let level = resolved_from[sequence[0]];
        let before = if first == 0 {
            base
        } else {
            resolved_from[kept[first - 1]]
        };
        let tail = kept[last];
        let unmatched = initiator(original[tail]) && matching[tail].is_none();
        let after = if unmatched || last + 1 >= kept.len() {
            base
        } else {
            resolved_from[kept[last + 1]]
        };
        let sos = of_level(level.max(before));
        let eos = of_level(level.max(after));
        weak(&mut classes, &sequence, sos);
        brackets(&mut classes, original, chars, &sequence, sos, level);
        neutral(&mut classes, &sequence, sos, eos, level);
        for &at in &sequence {
            // I1 and I2.
            levels[at] = match (level & 1, classes[at]) {
                (0, BC_R) => level + 1,
                (0, BC_AN | BC_EN) => level + 2,
                (1, BC_L | BC_AN | BC_EN) => level + 1,
                _ => level,
            };
        }
    }

    // L1.
    let mut trailing = true;
    for at in (0..count).rev() {
        match original[at] {
            BC_S | BC_B => {
                levels[at] = base;
                trailing = true;
            }
            BC_WS | BC_FSI | BC_LRI | BC_RLI | BC_PDI if trailing => levels[at] = base,
            class if removed(class) => {}
            _ => trailing = false,
        }
    }

    Paragraph {
        level: base,
        levels: (0..count)
            .map(|at| (!removed(original[at])).then_some(levels[at]))
            .collect(),
    }
}

/// W1 to W7.
fn weak(classes: &mut [u8], sequence: &[usize], sos: u8) {
    let mut previous = sos;
    let mut strong = sos;
    for &at in sequence {
        let mut class = classes[at];
        if class == BC_NSM {
            class = if initiator(previous) || previous == BC_PDI {
                BC_ON
            } else {
                previous
            };
        }
        previous = class;
        match class {
            BC_L | BC_R | BC_AL => strong = class,
            BC_EN if strong == BC_AL => class = BC_AN,
            _ => {}
        }
        classes[at] = class;
    }
    for &at in sequence {
        if classes[at] == BC_AL {
            classes[at] = BC_R;
        }
    }
    for index in 1..sequence.len().saturating_sub(1) {
        let (before, at, after) = (
            classes[sequence[index - 1]],
            sequence[index],
            classes[sequence[index + 1]],
        );
        match classes[at] {
            BC_ES if before == BC_EN && after == BC_EN => classes[at] = BC_EN,
            BC_CS if before == after && matches!(before, BC_EN | BC_AN) => classes[at] = before,
            _ => {}
        }
    }
    let mut index = 0;
    while index < sequence.len() {
        if classes[sequence[index]] != BC_ET {
            index += 1;
            continue;
        }
        let mut end = index;
        while end < sequence.len() && classes[sequence[end]] == BC_ET {
            end += 1;
        }
        let number = (index > 0 && classes[sequence[index - 1]] == BC_EN)
            || (end < sequence.len() && classes[sequence[end]] == BC_EN);
        if number {
            for &at in &sequence[index..end] {
                classes[at] = BC_EN;
            }
        }
        index = end;
    }
    let mut strong = sos;
    for &at in sequence {
        match classes[at] {
            BC_ES | BC_ET | BC_CS => classes[at] = BC_ON,
            BC_L | BC_R => strong = classes[at],
            BC_EN if strong == BC_L => classes[at] = BC_L,
            _ => {}
        }
    }
}

/// The direction a resolved class counts as for rules N0 to N2: numbers are right to left.
fn strong_of(class: u8) -> Option<u8> {
    match class {
        BC_L => Some(BC_L),
        BC_R | BC_EN | BC_AN => Some(BC_R),
        _ => None,
    }
}

/// The bracket a character is, as the closing bracket its pair ends with and whether it opens.
/// The angle brackets U+2329 and U+232A are equivalent to U+3008 and U+3009.
fn bracket(c: char) -> Option<(u32, bool)> {
    let code = c as u32;
    let found = BIDI_BRACKETS
        .binary_search_by_key(&code, |entry| entry.0)
        .ok()?;
    let (_, pair, open) = BIDI_BRACKETS[found];
    let closing = if open { pair } else { code };
    Some((if closing == 0x232A { 0x3009 } else { closing }, open))
}

/// N0, the bracket pairs of BD16.
fn brackets(
    classes: &mut [u8],
    original: &[u8],
    chars: &[char],
    sequence: &[usize],
    sos: u8,
    level: u8,
) {
    if chars.is_empty() {
        return;
    }
    let mut stack: Vec<(u32, usize)> = Vec::new();
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    for (index, &at) in sequence.iter().enumerate() {
        if classes[at] != BC_ON {
            continue;
        }
        match bracket(chars[at]) {
            Some((closing, true)) => {
                if stack.len() == 63 {
                    break;
                }
                stack.push((closing, index));
            }
            Some((closing, false)) => {
                if let Some(depth) = stack.iter().rposition(|entry| entry.0 == closing) {
                    pairs.push((stack[depth].1, index));
                    stack.truncate(depth);
                }
            }
            None => {}
        }
    }
    pairs.cold_sort_unstable();
    let embedding = of_level(level);
    for (open, close) in pairs {
        let mut opposite = false;
        let mut direction = None;
        for &at in &sequence[open + 1..close] {
            match strong_of(classes[at]) {
                Some(found) if found == embedding => {
                    direction = Some(embedding);
                    break;
                }
                Some(_) => opposite = true,
                None => {}
            }
        }
        if direction.is_none() && opposite {
            let context = sequence[..open]
                .iter()
                .rev()
                .find_map(|&at| strong_of(classes[at]))
                .unwrap_or(sos);
            direction = Some(if context == embedding {
                embedding
            } else {
                context
            });
        }
        let Some(direction) = direction else { continue };
        for index in [open, close] {
            classes[sequence[index]] = direction;
            for &at in &sequence[index + 1..] {
                if original[at] != BC_NSM {
                    break;
                }
                classes[at] = direction;
            }
        }
    }
}

/// N1 and N2.
fn neutral(classes: &mut [u8], sequence: &[usize], sos: u8, eos: u8, level: u8) {
    let is_neutral = |class: u8| {
        matches!(
            class,
            BC_B | BC_S | BC_WS | BC_ON | BC_FSI | BC_LRI | BC_RLI | BC_PDI
        )
    };
    let mut before = sos;
    let mut index = 0;
    while index < sequence.len() {
        let class = classes[sequence[index]];
        if !is_neutral(class) {
            before = strong_of(class).unwrap_or(before);
            index += 1;
            continue;
        }
        let mut end = index;
        while end < sequence.len() && is_neutral(classes[sequence[end]]) {
            end += 1;
        }
        let after = match sequence.get(end) {
            Some(&at) => strong_of(classes[at]).unwrap_or(eos),
            None => eos,
        };
        let resolved = if before == after {
            before
        } else {
            of_level(level)
        };
        for &at in &sequence[index..end] {
            classes[at] = resolved;
        }
        index = end;
    }
}

/// Rule L2: the indices of the characters in visual order, left to right. Characters without a
/// level are left out.
pub fn reorder(levels: &[Option<u8>]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..levels.len())
        .filter(|&at| levels[at].is_some())
        .collect();
    let level = |at: usize| levels[at].unwrap_or(0);
    let highest = order.iter().map(|&at| level(at)).max().unwrap_or(0);
    let lowest_odd = order
        .iter()
        .map(|&at| level(at))
        .filter(|l| l & 1 == 1)
        .min()
        .unwrap_or(highest + 1);
    for least in (lowest_odd..=highest).rev() {
        let mut start = 0;
        while start < order.len() {
            if level(order[start]) < least {
                start += 1;
                continue;
            }
            let mut end = start;
            while end < order.len() && level(order[end]) >= least {
                end += 1;
            }
            order[start..end].reverse();
            start = end;
        }
    }
    order
}

/// Resolves one paragraph of text.
pub fn resolve(chars: &[char], direction: Direction) -> Paragraph {
    let classes: Vec<u8> = chars.iter().map(|&c| class_of(c)).collect();
    resolve_classes(&classes, chars, direction)
}

/// Rule P1: the paragraphs of `text`, each with its separator.
fn paragraphs(text: &str) -> impl Iterator<Item = Vec<char>> + '_ {
    let mut rest = text.chars().peekable();
    std::iter::from_fn(move || {
        rest.peek()?;
        let mut paragraph = Vec::new();
        while let Some(c) = rest.next() {
            paragraph.push(c);
            // CR LF is one separator.
            if class_of(c) == BC_B && !(c == '\r' && rest.peek() == Some(&'\n')) {
                break;
            }
        }
        Some(paragraph)
    })
}

/// The embedding level of each character of `text`. A character rule X9 removes has the level of
/// the character before it, as section 5.2 of the annex suggests.
pub fn levels(text: &str, direction: Direction) -> Vec<u8> {
    let mut out = Vec::new();
    for paragraph in paragraphs(text) {
        let resolved = resolve(&paragraph, direction);
        let mut last = resolved.level;
        for level in resolved.levels {
            last = level.unwrap_or(last);
            out.push(last);
        }
    }
    out
}

/// The character a mirrored character is drawn as in right-to-left text (rule L4).
pub fn mirrored(c: char) -> Option<char> {
    let found = BIDI_MIRRORING
        .binary_search_by_key(&(c as u32), |entry| entry.0)
        .ok()?;
    char::from_u32(BIDI_MIRRORING[found].1)
}

fn control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// `text` in the order it is displayed, left to right: each paragraph reordered, mirrored
/// characters replaced, combining marks kept after their base and the directional controls
/// left out. Paragraph separators stay at the ends of their paragraphs.
pub fn display(text: &str, direction: Direction) -> String {
    let mut out = String::with_capacity(text.len());
    for paragraph in paragraphs(text) {
        let resolved = resolve(&paragraph, direction);
        let mut body = paragraph.len();
        while body > 0 && class_of(paragraph[body - 1]) == BC_B {
            body -= 1;
        }
        let order = reorder(&resolved.levels[..body]);
        let odd = |at: usize| resolved.levels[at].is_some_and(|level| level & 1 == 1);
        let mut index = 0;
        while index < order.len() {
            // L3: the marks of a right-to-left base come before it after L2; put them back.
            let mut base = index;
            while odd(order[base])
                && class_of(paragraph[order[base]]) == BC_NSM
                && base + 1 < order.len()
                && odd(order[base + 1])
            {
                base += 1;
            }
            for &at in order[index..=base].iter().rev() {
                let c = paragraph[at];
                if control(c) {
                    continue;
                }
                out.push(if odd(at) { mirrored(c).unwrap_or(c) } else { c });
            }
            index = base + 1;
        }
        out.extend(&paragraph[body..]);
    }
    out
}

/// Text read off a page from left to right, one entry per glyph cluster, into reading order:
/// the positions to take the entries in. The paragraph runs the way most of its strong
/// characters do, and the reordering of rule L2 is applied to the levels of the visual text,
/// which undoes it for text without explicit directional controls.
pub fn visual_to_logical(units: &[&str]) -> Option<Vec<usize>> {
    let representative: Vec<char> = units
        .iter()
        .map(|unit| {
            unit.chars()
                .find(|&c| matches!(class_of(c), BC_L | BC_R | BC_AL))
                .or_else(|| unit.chars().next())
                .unwrap_or(' ')
        })
        .collect();
    let count = |wanted: &[u8]| {
        representative
            .iter()
            .filter(|&&c| wanted.contains(&class_of(c)))
            .count()
    };
    let right = count(&[BC_R, BC_AL]);
    if right == 0 {
        return None;
    }
    let direction = if right > count(&[BC_L]) {
        Direction::Rtl
    } else {
        Direction::Ltr
    };
    Some(reorder(&resolve(&representative, direction).levels))
}

/// The `BC_*` value of a character, as [`resolve_classes`] takes it.
pub fn class_value(c: char) -> u8 {
    class_of(c)
}
