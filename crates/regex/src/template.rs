//! Replacement templates: the `regex` crate's `$1` / `${name}` syntax and Python's `\1`,
//! `\g<name>` and backslash escapes.

use crate::Captures;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateError(pub String);

fn group_text<'h>(hay: &'h str, caps: &Captures, group: usize) -> &'h str {
    caps.get(group).map_or("", |(s, e)| &hay[s..e])
}

fn valid_cap_letter(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// Expands `$name`, `${name}`, `$1`, `${1}` and `$$` as the `regex` crate does: a group that does
/// not exist or did not take part is empty.
pub fn expand_rust(
    template: &str,
    caps: &Captures,
    names: &[Option<String>],
    hay: &str,
    out: &mut String,
) {
    let mut rest = template;
    while !rest.is_empty() {
        let Some(i) = rest.find('$') else {
            out.push_str(rest);
            return;
        };
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let bytes = rest.as_bytes();
        if bytes.get(1) == Some(&b'$') {
            out.push('$');
            rest = &rest[2..];
            continue;
        }
        // find_cap_ref
        let (name, end) = if bytes.get(1) == Some(&b'{') {
            let mut j = 2;
            while j < bytes.len() && valid_cap_letter(bytes[j]) {
                j += 1;
            }
            if j == 2 || bytes.get(j) != Some(&b'}') {
                (None, 0)
            } else {
                (Some(&rest[2..j]), j + 1)
            }
        } else {
            let mut j = 1;
            while j < bytes.len() && valid_cap_letter(bytes[j]) {
                j += 1;
            }
            if j == 1 {
                (None, 0)
            } else {
                (Some(&rest[1..j]), j)
            }
        };
        let Some(name) = name else {
            out.push('$');
            rest = &rest[1..];
            continue;
        };
        rest = &rest[end..];
        match name.parse::<usize>() {
            Ok(n) => out.push_str(group_text(hay, caps, n)),
            Err(_) => {
                if let Some(index) = names.iter().position(|n| n.as_deref() == Some(name)) {
                    out.push_str(group_text(hay, caps, index));
                }
            }
        }
    }
}

/// Expands a Python replacement template: `\1`, `\g<1>`, `\g<name>`, and the escapes `\n`, `\t`,
/// `\\` and the like. A group that did not take part is empty.
pub fn expand_python(
    template: &str,
    caps: &Captures,
    names: &[Option<String>],
    hay: &str,
    out: &mut String,
) -> Result<(), TemplateError> {
    let chars: Vec<char> = template.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c != '\\' {
            out.push(c);
            continue;
        }
        let Some(&next) = chars.get(i) else {
            return Err(TemplateError("bad escape (end of pattern)".to_string()));
        };
        i += 1;
        match next {
            'g' => {
                if chars.get(i) != Some(&'<') {
                    return Err(TemplateError("missing <".to_string()));
                }
                let close = chars[i..]
                    .iter()
                    .position(|&c| c == '>')
                    .ok_or_else(|| TemplateError("missing >, unterminated name".to_string()))?;
                let name: String = chars[i + 1..i + close].iter().collect();
                i += close + 1;
                if name.is_empty() {
                    return Err(TemplateError("missing group name".to_string()));
                }
                let index = match name.parse::<usize>() {
                    Ok(n) => n,
                    Err(_) => names
                        .iter()
                        .position(|n| n.as_deref() == Some(name.as_str()))
                        .ok_or_else(|| TemplateError(format!("unknown group name '{name}'")))?,
                };
                if index >= names.len() {
                    return Err(TemplateError(format!("invalid group reference {index}")));
                }
                out.push_str(group_text(hay, caps, index));
            }
            '0' => {
                let mut value = 0u32;
                let mut count = 0;
                while count < 2 && chars.get(i).is_some_and(|d| ('0'..='7').contains(d)) {
                    value = value * 8 + chars[i].to_digit(8).unwrap();
                    i += 1;
                    count += 1;
                }
                out.push(char::from_u32(value).unwrap_or('\0'));
            }
            '1'..='9' => {
                let mut digits = String::from(next);
                if chars.get(i).is_some_and(char::is_ascii_digit) {
                    digits.push(chars[i]);
                    i += 1;
                    let octal = |d: char| ('0'..='7').contains(&d);
                    let d: Vec<char> = digits.chars().collect();
                    if octal(d[0]) && octal(d[1]) && chars.get(i).is_some_and(|&c| octal(c)) {
                        digits.push(chars[i]);
                        i += 1;
                        let value = u32::from_str_radix(&digits, 8).unwrap();
                        if value > 0o377 {
                            return Err(TemplateError(format!(
                                "octal escape value \\{digits} outside of range 0-0o377"
                            )));
                        }
                        out.push(char::from_u32(value).unwrap());
                        continue;
                    }
                }
                let index: usize = digits.parse().unwrap();
                if index >= names.len() {
                    return Err(TemplateError(format!("invalid group reference {index}")));
                }
                out.push_str(group_text(hay, caps, index));
            }
            'a' => out.push('\x07'),
            'b' => out.push('\x08'),
            'f' => out.push('\x0C'),
            'n' => out.push('\n'),
            'r' => out.push('\r'),
            't' => out.push('\t'),
            'v' => out.push('\x0B'),
            '\\' => out.push('\\'),
            other if other.is_ascii_alphabetic() => {
                return Err(TemplateError(format!("bad escape \\{other}")));
            }
            other => {
                out.push('\\');
                out.push(other);
            }
        }
    }
    Ok(())
}
