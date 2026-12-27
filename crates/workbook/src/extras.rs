//! What a sheet holds beside its cells and their styles: notes, hidden rows and columns, the
//! looks of whole rows and columns, and the rules that colour cells by what they hold.

use guion_sort::ColdSort as _;

use super::{check_color, check_overlaps, check_range, shorten, Error, Range, Sheet};
use super::{MAX_COLUMNS, MAX_ROWS};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Note {
    pub row: u32,
    pub column: u32,
    pub author: String,
    pub text: String,
}

/// Rows or columns, both ends included.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub first: u32,
    pub last: u32,
}

/// The style of whole rows or columns, an index into [`super::Workbook::styles`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LineLook {
    pub first: u32,
    pub last: u32,
    pub style: u32,
}

/// An end or a middle of a colour scale, a bar's end, or where an icon starts.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Point {
    /// `min`, `max`, `number`, `percent`, `percentile` or `formula`.
    pub kind: String,
    pub value: String,
    pub color: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Rule {
    pub ranges: Vec<Range>,
    /// One of [`KINDS`].
    pub kind: String,
    /// A formula for the comparisons and `formula`, plain text for `contains` and its like, the
    /// name of the set for `icons`.
    pub first: String,
    /// The other formula of `between`; `reverse` for icons in the other order.
    pub second: String,
    /// How many, or what percentage, of the highest or lowest; standard deviations from the
    /// average.
    pub rank: u32,
    /// What the cells look like, an index into [`super::Workbook::styles`].
    pub style: u32,
    /// The rules after this one leave the cells it holds for alone.
    pub stop: bool,
    pub hides_value: bool,
    pub points: Vec<Point>,
}

pub const KINDS: [&str; 30] = [
    "equal",
    "not-equal",
    "greater",
    "at-least",
    "less",
    "at-most",
    "between",
    "not-between",
    "contains",
    "not-contains",
    "begins",
    "ends",
    "blank",
    "not-blank",
    "error",
    "not-error",
    "duplicate",
    "unique",
    "above-average",
    "below-average",
    "at-or-above-average",
    "at-or-below-average",
    "top",
    "top-percent",
    "bottom",
    "bottom-percent",
    "formula",
    "scale",
    "bars",
    "icons",
];

/// The kinds of a point, with the names `.xlsx` and `.ods` give them.
pub(crate) const POINTS: [(&str, &str, &str); 6] = [
    ("min", "min", "minimum"),
    ("max", "max", "maximum"),
    ("number", "num", "number"),
    ("percent", "percent", "percent"),
    ("percentile", "percentile", "percentile"),
    ("formula", "formula", "formula"),
];

/// The first cell of a rule's ranges, which its formulas are written for.
pub(crate) fn rule_base(rule: &Rule) -> (u32, u32) {
    rule.ranges
        .first()
        .map_or((0, 0), |r| (r.first_row, r.first_column))
}

/// The spans in order, those that touch or overlap joined.
pub(crate) fn joined(mut spans: Vec<Span>) -> Vec<Span> {
    spans.cold_sort_by_key(|s| s.first);
    let mut out: Vec<Span> = Vec::new();
    for span in spans {
        match out.last_mut() {
            Some(last) if span.first <= last.last.saturating_add(1) => {
                last.last = last.last.max(span.last);
            }
            _ => out.push(span),
        }
    }
    out
}

/// The looks in order, without those that overlap an earlier one and with those that go on
/// joined.
pub(crate) fn tidied(mut looks: Vec<LineLook>) -> Vec<LineLook> {
    looks.cold_sort_by_key(|l| l.first);
    let mut out: Vec<LineLook> = Vec::new();
    for look in looks {
        match out.last_mut() {
            Some(last) if look.first <= last.last => {}
            Some(last) if look.first == last.last + 1 && look.style == last.style => {
                last.last = look.last;
            }
            _ => out.push(look),
        }
    }
    out
}

pub(crate) fn within(spans: &[Span], line: u32) -> bool {
    let at = spans.partition_point(|s| s.last < line);
    spans.get(at).is_some_and(|s| s.first <= line)
}

pub(crate) fn look_at(looks: &[LineLook], line: u32) -> Option<u32> {
    let at = looks.partition_point(|l| l.last < line);
    looks.get(at).filter(|l| l.first <= line).map(|l| l.style)
}

/// Columns that are described alike.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Columns {
    pub first: u32,
    pub last: u32,
    pub width: Option<f64>,
    pub hidden: bool,
    pub style: Option<u32>,
}

/// The columns of which a sheet says something, in order.
pub(crate) fn columns_of(sheet: &Sheet) -> Vec<Columns> {
    let end = |last: u32| last.min(MAX_COLUMNS - 1) as usize + 1;
    let count = sheet
        .column_widths
        .iter()
        .map(|w| end(w.0))
        .chain(sheet.hidden_columns.iter().map(|s| end(s.last)))
        .chain(sheet.column_looks.iter().map(|l| end(l.last)))
        .max()
        .unwrap_or(0);
    let mut held = vec![Columns::default(); count];
    for &(column, width) in &sheet.column_widths {
        held[column as usize].width = Some(width);
    }
    for span in &sheet.hidden_columns {
        for column in &mut held[span.first as usize..end(span.last)] {
            column.hidden = true;
        }
    }
    for look in &sheet.column_looks {
        for column in &mut held[look.first as usize..end(look.last)] {
            column.style = Some(look.style);
        }
    }
    let mut out: Vec<Columns> = Vec::new();
    for (at, mut found) in held.into_iter().enumerate() {
        let at = at as u32;
        if found == Columns::default() {
            continue;
        }
        (found.first, found.last) = (at, at);
        match out.last_mut() {
            Some(last)
                if last.last + 1 == at
                    && last.width.is_none()
                    && found.width.is_none()
                    && last.hidden == found.hidden
                    && last.style == found.style =>
            {
                last.last = at;
            }
            _ => out.push(found),
        }
    }
    out
}

/// Refuses what cannot be written. The ends are checked first, so that nothing after this meets
/// a place outside the sheet.
pub(crate) fn check(sheet: &Sheet) -> Result<(), Error> {
    let name = &sheet.name;
    let mut places = Vec::with_capacity(sheet.notes.len());
    for note in &sheet.notes {
        if note.row >= MAX_ROWS || note.column >= MAX_COLUMNS {
            return Err(Error::invalid(format!(
                "a note of `{name}` is outside the sheet"
            )));
        }
        if note.text.chars().count() > super::MAX_CELL_CHARS || note.author.chars().count() > 255 {
            return Err(Error::invalid(format!("a note of `{name}` is too long")));
        }
        places.push(super::place(note.row, note.column));
    }
    places.cold_sort_unstable();
    if places.windows(2).any(|w| w[0] == w[1]) {
        return Err(Error::invalid(format!(
            "`{name}` has two notes on one cell"
        )));
    }
    for (spans, looks, limit) in [
        (&sheet.hidden_rows, &sheet.row_looks, MAX_ROWS),
        (&sheet.hidden_columns, &sheet.column_looks, MAX_COLUMNS),
    ] {
        let mut ends: Vec<(u32, u32)> = looks.iter().map(|l| (l.first, l.last)).collect();
        ends.cold_sort_unstable();
        let apart = ends.windows(2).all(|w| w[0].1 < w[1].0);
        let good = spans
            .iter()
            .map(|s| (s.first, s.last))
            .chain(ends)
            .all(|(first, last)| first <= last && last < limit);
        if !good || !apart {
            return Err(Error::invalid(format!(
                "the hidden or styled rows and columns of `{name}` are not in the sheet, or are given two looks"
            )));
        }
    }
    if !(0.0..=255.0).contains(&sheet.usual_width) || !(0.0..=409.0).contains(&sheet.usual_height) {
        return Err(Error::invalid(
            "a usual width is from 0 to 255 characters and a usual height from 0 to 409 points",
        ));
    }
    check_color(&sheet.tab_color)?;
    for rule in &sheet.rules {
        check_rule(rule)?;
    }
    Ok(())
}

pub(crate) fn check_rule(rule: &Rule) -> Result<(), Error> {
    if !KINDS.contains(&rule.kind.as_str()) {
        return Err(Error::invalid(format!(
            "`{}` is not a kind of rule",
            shorten(&rule.kind)
        )));
    }
    if rule.ranges.is_empty() {
        return Err(Error::invalid("a rule has no cells"));
    }
    for range in &rule.ranges {
        check_range(range, "a rule's range")?;
    }
    check_overlaps(&rule.ranges, "ranges of a rule")?;
    if rule.first.chars().count() > 8_192 || rule.second.chars().count() > 8_192 {
        return Err(Error::invalid("a rule's formula is too long"));
    }
    let points = match rule.kind.as_str() {
        "scale" => 2..=3,
        "bars" => 2..=2,
        "icons" => 3..=5,
        _ => 0..=0,
    };
    let needs = matches!(
        rule.kind.as_str(),
        "equal"
            | "not-equal"
            | "greater"
            | "at-least"
            | "less"
            | "at-most"
            | "between"
            | "not-between"
            | "contains"
            | "not-contains"
            | "begins"
            | "ends"
            | "formula"
            | "icons"
    );
    let ranked = match rule.kind.as_str() {
        "top" | "bottom" => 1..=1_048_576,
        "top-percent" | "bottom-percent" => 1..=100,
        _ => 0..=1_048_576,
    };
    if needs && rule.first.is_empty()
        || matches!(rule.kind.as_str(), "between" | "not-between") && rule.second.is_empty()
        || !points.contains(&rule.points.len())
        || !ranked.contains(&rule.rank)
        || rule.kind == "icons" && !rule.first.bytes().all(|b| b.is_ascii_alphanumeric())
    {
        return Err(Error::invalid(format!(
            "a `{}` rule does not say what it needs to",
            rule.kind
        )));
    }
    for point in &rule.points {
        check_color(&point.color)?;
        if !POINTS.iter().any(|(kind, _, _)| *kind == point.kind)
            || point.value.chars().count() > 8_192
        {
            return Err(Error::invalid(format!(
                "`{}` is not where a scale, a bar or an icon starts",
                shorten(&point.kind)
            )));
        }
    }
    Ok(())
}
