//! Looking things up by name: a character's property as text, a binary property as a flag, and text split
//! into segments by kind. These are what `std:unicode` calls.

use crate::props;
use crate::segment::seg;
use crate::tables::*;

fn loose(name: &str) -> String {
    name.chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .flat_map(char::to_lowercase)
        .collect()
}

/// The names `property` accepts.
pub const PROPERTIES: [&str; 22] = [
    "general_category",
    "general_category_long",
    "combining_class",
    "script",
    "script_code",
    "script_extensions",
    "bidi_class",
    "east_asian_width",
    "age",
    "block",
    "numeric_type",
    "numeric_value",
    "decimal",
    "digit",
    "decomposition",
    "name",
    "name_aliases",
    "line_break",
    "grapheme_break",
    "word_break",
    "sentence_break",
    "width",
];

/// A character's property as text; `None` for an unknown property. A property the character has no value
/// for (the name of an unassigned character, the numeric value of a letter) is the empty text.
pub fn property(c: char, name: &str) -> Option<String> {
    let value = seg(c);
    Some(match loose(name).as_str() {
        "generalcategory" | "gc" => props::general_category(c).to_owned(),
        "generalcategorylong" => props::general_category_long(c).to_owned(),
        "combiningclass" | "ccc" => props::combining_class(c).to_string(),
        "script" | "sc" => props::script(c).to_owned(),
        "scriptcode" => props::script_code(c).to_owned(),
        "scriptextensions" | "scx" => props::script_extensions(c).join(","),
        "bidiclass" | "bc" => props::bidi_class(c).to_owned(),
        "eastasianwidth" | "ea" => props::east_asian_width(c).to_owned(),
        "age" => props::age(c).to_owned(),
        "block" | "blk" => props::block(c).to_owned(),
        "numerictype" | "nt" => match props::numeric(c) {
            Some((kind, _, _)) => format!("{kind:?}"),
            None => "None".to_owned(),
        },
        "numericvalue" | "nv" => match props::numeric(c) {
            Some((_, numerator, 1)) => numerator.to_string(),
            Some((_, numerator, denominator)) => format!("{numerator}/{denominator}"),
            None => String::new(),
        },
        "decimal" => props::decimal(c).map(|d| d.to_string()).unwrap_or_default(),
        "digit" => props::digit(c).map(|d| d.to_string()).unwrap_or_default(),
        "decomposition" | "dm" => props::decomposition(c),
        "name" | "na" => crate::names::name(c).unwrap_or_default(),
        "namealiases" => crate::names::aliases(c).join(","),
        "linebreak" | "lb" => LB_NAMES[usize::from((value >> 15 & 63) as u8)].0.to_owned(),
        "graphemebreak" | "gcb" => GCB_NAMES[usize::from((value & 31) as u8)].1.to_owned(),
        "wordbreak" | "wb" => WB_NAMES[usize::from((value >> 5 & 31) as u8)].1.to_owned(),
        "sentencebreak" | "sb" => SB_NAMES[usize::from((value >> 10 & 31) as u8)].1.to_owned(),
        "width" => crate::width::char_width(c).to_string(),
        _ => return None,
    })
}

/// A character's binary property by name; `None` for an unknown property.
pub fn flag(c: char, name: &str) -> Option<bool> {
    props::binary_property(c, name)
}

/// The text split into pieces: kind is `grapheme`, `word`, `sentence` or `line`; `None` for another kind.
pub fn segments<'a>(text: &'a str, kind: &str) -> Option<Vec<&'a str>> {
    Some(match kind {
        "grapheme" => crate::segment::graphemes(text),
        "word" => crate::segment::words(text),
        "sentence" => crate::segment::sentences(text),
        "line" => crate::linebreak::lines(text),
        _ => return None,
    })
}
