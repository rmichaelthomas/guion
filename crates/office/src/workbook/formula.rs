//! Formulas as text: the references inside one, for moving a shared formula to each of its cells
//! and for writing a formula in the other notation (`SUM(A1:B2,Sheet2!C3)` and OpenFormula's
//! `of:=SUM([.A1:.B2];[$Sheet2.C3])`). Nothing is worked out.

use super::{column_name, MAX_COLUMNS, MAX_ROWS};

#[derive(Clone, Debug, PartialEq)]
struct Reference {
    /// (absolute, index from 0); a whole row has no column and a whole column no row.
    column: Option<(bool, u32)>,
    row: Option<(bool, u32)>,
}

#[derive(Clone, Debug, PartialEq)]
enum Token {
    /// A string literal, a name, a number, an operator: copied as it is.
    Other(String),
    /// A sheet's name before `!`, as written.
    Sheet(String),
    Reference(Reference),
}

fn word_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '$' | '\\' | '?')
}

fn column_part(text: &str) -> Option<(bool, u32)> {
    let (absolute, letters) = match text.strip_prefix('$') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    if letters.is_empty() || letters.len() > 3 || !letters.bytes().all(|b| b.is_ascii_alphabetic())
    {
        return None;
    }
    let column = letters.bytes().fold(0u32, |n, b| {
        n * 26 + u32::from(b.to_ascii_uppercase() - b'A') + 1
    });
    (column <= MAX_COLUMNS).then(|| (absolute, column - 1))
}

fn row_part(text: &str) -> Option<(bool, u32)> {
    let (absolute, digits) = match text.strip_prefix('$') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    if digits.is_empty() || digits.len() > 7 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let row: u32 = digits.parse().ok()?;
    (1..=MAX_ROWS).contains(&row).then(|| (absolute, row - 1))
}

fn cell_reference(word: &str) -> Option<Reference> {
    let at = word
        .char_indices()
        .skip(1)
        .find(|&(_, c)| c == '$' || c.is_ascii_digit())?
        .0;
    let column = column_part(&word[..at])?;
    let row = row_part(&word[at..])?;
    Some(Reference {
        column: Some(column),
        row: Some(row),
    })
}

/// The quoted text that starts at `chars[at]`, its closing quote doubled inside.
fn quoted(chars: &[char], at: usize) -> (String, usize) {
    let quote = chars[at];
    let mut end = at + 1;
    while end < chars.len() {
        if chars[end] == quote {
            if chars.get(end + 1) == Some(&quote) {
                end += 2;
                continue;
            }
            end += 1;
            break;
        }
        end += 1;
    }
    (chars[at..end].iter().collect(), end)
}

fn tokens(formula: &str) -> Vec<Token> {
    let chars: Vec<char> = formula.chars().collect();
    let mut out: Vec<Token> = Vec::new();
    let mut at = 0;
    while at < chars.len() {
        let c = chars[at];
        if c == '"' {
            let (text, end) = quoted(&chars, at);
            out.push(Token::Other(text));
            at = end;
        } else if c == '\'' {
            let (text, end) = quoted(&chars, at);
            if chars.get(end) == Some(&'!') {
                out.push(Token::Sheet(text));
                at = end + 1;
            } else {
                out.push(Token::Other(text));
                at = end;
            }
        } else if c == '[' {
            // A structured reference or another workbook's number: left alone.
            let mut depth = 0usize;
            let mut end = at;
            while end < chars.len() {
                match chars[end] {
                    '[' => depth += 1,
                    ']' => {
                        depth -= 1;
                        if depth == 0 {
                            end += 1;
                            break;
                        }
                    }
                    _ => {}
                }
                end += 1;
            }
            out.push(Token::Other(chars[at..end].iter().collect()));
            at = end;
        } else if c == '#' {
            // An error value: `#REF!`, `#N/A`.
            let mut end = at + 1;
            while end < chars.len()
                && (chars[end].is_ascii_alphanumeric() || matches!(chars[end], '/' | '_'))
            {
                end += 1;
            }
            if matches!(chars.get(end), Some('!' | '?')) {
                end += 1;
            }
            out.push(Token::Other(chars[at..end].iter().collect()));
            at = end;
        } else if word_char(c) {
            let mut end = at + 1;
            while end < chars.len() && word_char(chars[end]) {
                end += 1;
            }
            let word: String = chars[at..end].iter().collect();
            at = end;
            match chars.get(end) {
                Some('!') => {
                    out.push(Token::Sheet(word));
                    at += 1;
                }
                Some('(') => out.push(Token::Other(word)),
                next => {
                    if let Some(reference) = cell_reference(&word) {
                        out.push(Token::Reference(reference));
                        continue;
                    }
                    // `A:C` and `2:5`.
                    let after_colon = matches!(out.last(), Some(Token::Other(o)) if o == ":");
                    if next == Some(&':') || after_colon {
                        let mut ahead = end + 1;
                        while ahead < chars.len() && word_char(chars[ahead]) {
                            ahead += 1;
                        }
                        let partner: String = if next == Some(&':') {
                            chars[end + 1..ahead].iter().collect()
                        } else {
                            String::new()
                        };
                        let paired = |test: fn(&str) -> bool| {
                            if next == Some(&':') {
                                test(&partner)
                            } else {
                                matches!(
                                    out.len().checked_sub(2).map(|i| &out[i]),
                                    Some(Token::Reference(_))
                                )
                            }
                        };
                        if let Some(column) = column_part(&word) {
                            if paired(|p| column_part(p).is_some()) {
                                out.push(Token::Reference(Reference {
                                    column: Some(column),
                                    row: None,
                                }));
                                continue;
                            }
                        }
                        if let Some(row) = row_part(&word) {
                            if paired(|p| row_part(p).is_some()) {
                                out.push(Token::Reference(Reference {
                                    column: None,
                                    row: Some(row),
                                }));
                                continue;
                            }
                        }
                    }
                    out.push(Token::Other(word));
                }
            }
        } else {
            out.push(Token::Other(c.to_string()));
            at += 1;
        }
    }
    out
}

fn reference_text(reference: &Reference) -> String {
    let mut out = String::new();
    if let Some((absolute, column)) = reference.column {
        if absolute {
            out.push('$');
        }
        out.push_str(&column_name(column));
    }
    if let Some((absolute, row)) = reference.row {
        if absolute {
            out.push('$');
        }
        out.push_str(&(u64::from(row) + 1).to_string());
    }
    out
}

fn moved(part: Option<(bool, u32)>, by: i64, limit: u32) -> Option<Option<(bool, u32)>> {
    match part {
        Some((false, at)) => {
            let to = i64::from(at) + by;
            (0..i64::from(limit))
                .contains(&to)
                .then_some(Some((false, to as u32)))
        }
        other => Some(other),
    }
}

/// The formula as it reads `rows` down and `columns` right of where it was written: relative
/// references move, absolute ones stay, and one that would leave the sheet is `#REF!`.
pub fn shift_formula(formula: &str, rows: i64, columns: i64) -> String {
    let mut out = String::with_capacity(formula.len());
    for token in tokens(formula) {
        match token {
            Token::Other(text) => out.push_str(&text),
            Token::Sheet(name) => {
                out.push_str(&name);
                out.push('!');
            }
            Token::Reference(reference) => {
                match (
                    moved(reference.column, columns, MAX_COLUMNS),
                    moved(reference.row, rows, MAX_ROWS),
                ) {
                    (Some(column), Some(row)) => {
                        out.push_str(&reference_text(&Reference { column, row }))
                    }
                    _ => out.push_str("#REF!"),
                }
            }
        }
    }
    out
}

/// `Sheet1` and `'My sheet'` as OpenFormula writes them: `$Sheet1`, `$'My sheet'`.
fn open_sheet(name: &str) -> String {
    format!("${name}")
}

/// The formula in OpenFormula, as an `.ods` cell holds it.
pub(crate) fn to_open_formula(formula: &str) -> String {
    let tokens = tokens(formula);
    let mut out = String::from("of:=");
    let mut braces = 0usize;
    let mut at = 0;
    while at < tokens.len() {
        let (sheet, start) = match &tokens[at] {
            Token::Sheet(name) => (Some(name.as_str()), at + 1),
            _ => (None, at),
        };
        if let Some(Token::Reference(first)) = tokens.get(start) {
            out.push('[');
            if let Some(sheet) = sheet {
                out.push_str(&open_sheet(sheet));
            }
            out.push('.');
            out.push_str(&reference_text(first));
            at = start + 1;
            if let (Some(Token::Other(colon)), Some(Token::Reference(second))) =
                (tokens.get(at), tokens.get(at + 1))
            {
                if colon == ":" {
                    out.push_str(":.");
                    out.push_str(&reference_text(second));
                    at += 2;
                }
            }
            out.push(']');
            continue;
        }
        match &tokens[at] {
            Token::Sheet(name) => {
                // A sheet before something that is not a reference, such as a local name.
                out.push_str(&open_sheet(name));
                out.push('.');
            }
            Token::Reference(reference) => out.push_str(&reference_text(reference)),
            Token::Other(text) => match text.as_str() {
                "{" => {
                    braces += 1;
                    out.push('{');
                }
                "}" => {
                    braces = braces.saturating_sub(1);
                    out.push('}');
                }
                "," => out.push(';'),
                ";" if braces > 0 => out.push('|'),
                other => out.push_str(other),
            },
        }
        at += 1;
    }
    out
}

/// One end of a bracketed OpenFormula reference: its sheet as `'name'!` or "", and the rest.
fn open_end(end: &str) -> (String, &str) {
    let Some(dot) = end.rfind('.') else {
        return (String::new(), end);
    };
    let sheet = end[..dot].strip_prefix('$').unwrap_or(&end[..dot]);
    let sheet = if sheet.is_empty() {
        String::new()
    } else {
        format!("{sheet}!")
    };
    (sheet, &end[dot + 1..])
}

/// The formula of an `.ods` cell in the notation spreadsheets show: `of:=` and brackets gone,
/// arguments separated by commas.
pub(crate) fn from_open_formula(formula: &str) -> String {
    let body = ["of:=", "oooc:=", "msoxl:=", "="]
        .iter()
        .find_map(|p| formula.strip_prefix(p))
        .unwrap_or(formula);
    let chars: Vec<char> = body.chars().collect();
    let mut out = String::with_capacity(body.len());
    let mut braces = 0usize;
    let mut at = 0;
    while at < chars.len() {
        match chars[at] {
            '"' | '\'' => {
                let (text, end) = quoted(&chars, at);
                out.push_str(&text);
                at = end;
                continue;
            }
            '[' => {
                let mut end = at + 1;
                while end < chars.len() && chars[end] != ']' {
                    if chars[end] == '\'' {
                        end = quoted(&chars, end).1;
                    } else {
                        end += 1;
                    }
                }
                let inner: String = chars[at + 1..end].iter().collect();
                // The colon between the two ends is one outside a quoted sheet name.
                let mut inside = false;
                let split = inner.char_indices().find(|&(_, c)| {
                    inside ^= c == '\'';
                    c == ':' && !inside
                });
                match split {
                    Some((colon, _)) => {
                        let (sheet, first) = open_end(&inner[..colon]);
                        let (other, second) = open_end(&inner[colon + 1..]);
                        out.push_str(&sheet);
                        out.push_str(first);
                        out.push(':');
                        if other != sheet {
                            out.push_str(&other);
                        }
                        out.push_str(second);
                    }
                    None => {
                        let (sheet, first) = open_end(&inner);
                        out.push_str(&sheet);
                        out.push_str(first);
                    }
                }
                at = end + 1;
                continue;
            }
            '{' => {
                braces += 1;
                out.push('{');
            }
            '}' => {
                braces = braces.saturating_sub(1);
                out.push('}');
            }
            ';' => out.push(','),
            '|' if braces > 0 => out.push(';'),
            c => out.push(c),
        }
        at += 1;
    }
    out.replace("COM.MICROSOFT.", "")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shared_formulas_move() {
        for (formula, rows, columns, expected) in [
            ("A1+B$2+$C3+$D$4", 2, 1, "B3+C$2+$C5+$D$4"),
            ("SUM(A1:A10)", 1, 0, "SUM(A2:A11)"),
            ("SUM(A:A)+SUM(2:3)", 1, 1, "SUM(B:B)+SUM(3:4)"),
            ("LOG10(A1)&\"A1\"", 1, 0, "LOG10(A2)&\"A1\""),
            ("'My A1'!B2+Sheet1!C3", 1, 0, "'My A1'!B3+Sheet1!C4"),
            ("A1", -1, 0, "#REF!"),
            ("Total_2+1E5", 3, 0, "Total_2+1E5"),
        ] {
            assert_eq!(shift_formula(formula, rows, columns), expected, "{formula}");
        }
    }

    #[test]
    fn open_formula_and_back() {
        for (ours, open) in [
            ("SUM(A1:B2)", "of:=SUM([.A1:.B2])"),
            (
                "IF(A1>0,\"a,b;c\",$C$3)",
                "of:=IF([.A1]>0;\"a,b;c\";[.$C$3])",
            ),
            (
                "Sheet2!A1+'My sheet'!B2:C3",
                "of:=[$Sheet2.A1]+[$'My sheet'.B2:.C3]",
            ),
            ("SUM({1,2;3,4})", "of:=SUM({1;2|3;4})"),
            ("SUM(A:A)", "of:=SUM([.A:.A])"),
        ] {
            assert_eq!(to_open_formula(ours), open, "{ours}");
            assert_eq!(from_open_formula(open), ours, "{open}");
        }
    }

    #[test]
    fn any_text_is_taken() {
        let mut seed = 7u64;
        let alphabet: Vec<char> = "A1$:;,!'\"[]{}()#.|+ é9Z".chars().collect();
        for _ in 0..200_000 {
            let text: String = (0..(seed % 24))
                .map(|_| {
                    seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
                    alphabet[(seed >> 33) as usize % alphabet.len()]
                })
                .collect();
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(3);
            shift_formula(&text, 1, -1);
            from_open_formula(&text);
            to_open_formula(&text);
        }
    }
}
