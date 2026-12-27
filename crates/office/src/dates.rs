//! The date a fixed date field's words say, which OpenDocument keeps beside them.

use crate::text::{pattern_pieces, Run};

const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];
const DAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// The date of a `date-fixed` run, by its pattern or, without one, by the usual ways to write one.
pub(crate) fn of_run(run: &Run) -> Option<String> {
    if let Some(pattern) = run.format.get("pattern") {
        return read(pattern, &run.text);
    }
    [
        "yyyy-MM-dd",
        "d MMMM yyyy",
        "MMMM d, yyyy",
        "d MMM yyyy",
        "MMM d, yyyy",
        "dddd, MMMM d, yyyy",
        "dddd, d MMMM yyyy",
        "dddd d MMMM yyyy",
    ]
    .iter()
    .find_map(|pattern| read(pattern, &run.text))
}

/// `yyyy-mm-dd`, with `Thh:mm:ss` where the pattern has a time.
fn read(pattern: &str, words: &str) -> Option<String> {
    let mut rest = words;
    let (mut year, mut month, mut day) = (None, None, None);
    let (mut hour, mut minute, mut second) = (None, 0, 0);
    let mut noon = None;
    for (plain, piece) in pattern_pieces(pattern) {
        if plain {
            rest = rest.strip_prefix(piece.as_str())?;
            continue;
        }
        match piece.as_str() {
            "yyyy" => year = Some(number(&mut rest, 4, 4)?),
            "yy" => {
                let short = number(&mut rest, 2, 2)?;
                year = Some(if short < 70 { 2000 } else { 1900 } + short);
            }
            "MMMM" => month = Some(name(&mut rest, &MONTHS, false)?),
            "MMM" => month = Some(name(&mut rest, &MONTHS, true)?),
            "MM" | "M" => month = Some(number(&mut rest, piece.len(), 2)?),
            "dddd" => _ = name(&mut rest, &DAYS, false)?,
            "ddd" => _ = name(&mut rest, &DAYS, true)?,
            "dd" | "d" => day = Some(number(&mut rest, piece.len(), 2)?),
            "HH" | "H" | "hh" | "h" => hour = Some(number(&mut rest, piece.len(), 2)?),
            "mm" | "m" => minute = number(&mut rest, piece.len(), 2)?,
            "ss" | "s" => second = number(&mut rest, piece.len(), 2)?,
            "am/pm" => {
                let half = rest.get(..2)?.to_ascii_lowercase();
                noon = Some(match half.as_str() {
                    "am" => 0,
                    "pm" => 12,
                    _ => return None,
                });
                rest = &rest[2..];
            }
            _ => return None,
        }
    }
    let (year, month, day) = (year?, month?, day?);
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let long = match month {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1..=12 => 31,
        _ => return None,
    };
    if !rest.is_empty() || !(1..=long).contains(&day) || year == 0 {
        return None;
    }
    let date = format!("{year:04}-{month:02}-{day:02}");
    let Some(mut hour) = hour else {
        return Some(date);
    };
    if let Some(half) = noon {
        if !(1..=12).contains(&hour) {
            return None;
        }
        hour = hour % 12 + half;
    }
    (hour < 24 && minute < 60 && second < 60)
        .then(|| format!("{date}T{hour:02}:{minute:02}:{second:02}"))
}

fn number(rest: &mut &str, least: usize, most: usize) -> Option<u32> {
    let count = rest
        .bytes()
        .take(most)
        .take_while(u8::is_ascii_digit)
        .count();
    if count < least {
        return None;
    }
    let (digits, after) = rest.split_at(count);
    *rest = after;
    digits.parse().ok()
}

/// The place of a name in its list, from 1; `short` for its first three letters.
fn name(rest: &mut &str, names: &[&str], short: bool) -> Option<u32> {
    names.iter().zip(1..).find_map(|(name, at)| {
        let name = if short { &name[..3] } else { name };
        let after = rest.strip_prefix(name)?;
        *rest = after;
        Some(at)
    })
}

#[cfg(test)]
mod tests {
    use super::read;

    #[test]
    fn the_words_of_a_date_say_which_day() {
        let day = |pattern, words| read(pattern, words).unwrap_or_default();
        assert_eq!(day("d MMMM yyyy", "26 December 2026"), "2026-12-26");
        assert_eq!(day("MMM d, yyyy", "Feb 9, 2024"), "2024-02-09");
        assert_eq!(day("dd/MM/yy", "05/03/99"), "1999-03-05");
        assert_eq!(
            day(
                "dddd 'the' d.M.yyyy h:mm am/pm",
                "Friday the 6.3.2026 12:07 AM"
            ),
            "2026-03-06T00:07:00"
        );
        for (pattern, words) in [
            ("d MMMM yyyy", "26 décembre 2026"),
            ("d MMMM yyyy", "30 February 2026"),
            ("d MMMM", "26 December"),
            ("yyyy-MM-dd", "2026-12-26 "),
            ("HH:mm", "10:00"),
        ] {
            assert_eq!(read(pattern, words), None, "{words}");
        }
    }
}
