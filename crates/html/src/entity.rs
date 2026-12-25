//! Character references in text that is not a page: decoding, and writing text with names.

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::entities::entities;
use crate::tokenizer::character_reference;

/// The text with its character references replaced, as the HTML Standard reads them in element content
/// (`in_attribute` false) or in an attribute value, where a name without `;` before `=` or a letter stays.
pub fn decode(text: &str, in_attribute: bool) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(found) = text[at..].find('&') {
        out.push_str(&text[at..at + found]);
        at = character_reference(text, at + found, in_attribute, &mut out);
    }
    out.push_str(&text[at..]);
    out
}

/// The name each single character is written with: the shortest, then lower case first.
fn names() -> &'static HashMap<char, &'static str> {
    static NAMES: OnceLock<HashMap<char, &'static str>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut out: HashMap<char, &'static str> = HashMap::new();
        for &(name, value) in entities() {
            let mut chars = value.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else {
                continue;
            };
            if !name.ends_with(';') {
                continue;
            }
            let rank = |n: &str| (n.len(), n.bytes().filter(u8::is_ascii_uppercase).count());
            let best = out.entry(c).or_insert(name);
            if rank(name) < rank(best) {
                *best = name;
            }
        }
        out
    })
}

/// The text written in ASCII alone: `& < > " '` and every character past U+007F as a reference, by name
/// where the Standard has one.
pub fn encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c if c.is_ascii() => out.push(c),
            c => match names().get(&c) {
                Some(name) => {
                    out.push('&');
                    out.push_str(name);
                }
                None => {
                    out.push_str(&format!("&#x{:X};", u32::from(c)));
                }
            },
        }
    }
    out
}
