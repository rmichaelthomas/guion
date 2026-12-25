//! Character properties of the Unicode Character Database.

use crate::tables::*;
use crate::trie::{word, Trie};

const T_GC: Trie = Trie::new(&GC);
const T_CCC: Trie = Trie::new(&CCC);
const T_SCRIPT: Trie = Trie::new(&SCRIPT);
const T_SCX: Trie = Trie::new(&SCX);
pub(crate) const T_BIDI: Trie = Trie::new(&BIDI);
const T_EAW: Trie = Trie::new(&EAW);
const T_AGE: Trie = Trie::new(&AGE);
const T_BLOCK: Trie = Trie::new(&BLOCK);
const T_NUMERIC: Trie = Trie::new(&NUMERIC);
const T_DECOMP_RAW: Trie = Trie::new(&DECOMP_RAW);
const T_BINARY0: Trie = Trie::new(&BINARY0);
const T_BINARY1: Trie = Trie::new(&BINARY1);
const T_OTHER: Trie = Trie::new(&OTHER);

pub use crate::tables::{
    BC_L, EA_F, EA_H, EA_W, GC_CC, GC_CF, GC_CN, GC_CO, GC_CS, GC_LL, GC_LT, GC_LU, GC_MC, GC_ME,
    GC_MN, GC_ND, GC_NL, GC_NO, GC_PC, GC_PD, GC_PE, GC_PF, GC_PI, GC_PO, GC_PS, GC_SC, GC_SK,
    GC_SM, GC_SO, GC_ZL, GC_ZP, GC_ZS,
};

/// The general category value (an index into the category names; see [`general_category`]).
#[inline]
pub fn general_category_value(c: char) -> u8 {
    T_GC.get8(c as u32)
}

/// The two-letter general category (`Lu`, `Nd`, `Cn`, ...).
pub fn general_category(c: char) -> &'static str {
    GC_NAMES[usize::from(general_category_value(c))].0
}

/// The long general category name (`Uppercase_Letter`).
pub fn general_category_long(c: char) -> &'static str {
    GC_NAMES[usize::from(general_category_value(c))].1
}

/// The canonical combining class, 0 to 254.
#[inline]
pub fn combining_class(c: char) -> u8 {
    T_CCC.get8(c as u32)
}

/// The script's long name (`Latin`, `Han`, `Unknown`).
pub fn script(c: char) -> &'static str {
    SCRIPT_NAMES[usize::from(T_SCRIPT.get8(c as u32))].1
}

/// The script's four-letter code (`Latn`, `Hani`, `Zzzz`).
pub fn script_code(c: char) -> &'static str {
    SCRIPT_NAMES[usize::from(T_SCRIPT.get8(c as u32))].0
}

/// The Script_Extensions: the long names of the scripts the character is used with. A character with no
/// explicit list has just its script.
pub fn script_extensions(c: char) -> Vec<&'static str> {
    let index = usize::from(T_SCX.get16(c as u32));
    if index == 0 {
        return vec![script(c)];
    }
    SCX_LISTS[index]
        .iter()
        .map(|&script| SCRIPT_NAMES[usize::from(script)].1)
        .collect()
}

/// The four-letter codes of the Script_Extensions.
pub fn script_extension_codes(c: char) -> Vec<&'static str> {
    let index = usize::from(T_SCX.get16(c as u32));
    if index == 0 {
        return vec![script_code(c)];
    }
    SCX_LISTS[index]
        .iter()
        .map(|&script| SCRIPT_NAMES[usize::from(script)].0)
        .collect()
}

/// The bidirectional class (`L`, `R`, `AL`, `EN`, ...).
pub fn bidi_class(c: char) -> &'static str {
    BIDI_NAMES[usize::from(T_BIDI.get8(c as u32))].0
}

/// Bidi_Mirrored.
pub fn is_mirrored(c: char) -> bool {
    has_binary(c, BIN_BIDI_MIRRORED)
}

/// The East Asian Width (`A`, `F`, `H`, `N`, `Na`, `W`).
#[inline]
pub fn east_asian_width(c: char) -> &'static str {
    EAW_NAMES[usize::from(east_asian_width_value(c))].0
}

#[inline]
pub fn east_asian_width_value(c: char) -> u8 {
    T_EAW.get8(c as u32)
}

/// The Unicode version that first assigned the character (`1.1`, `6.0`, ...); `NA` if unassigned.
pub fn age(c: char) -> &'static str {
    AGE_NAMES[usize::from(T_AGE.get8(c as u32))]
}

/// The name of the block (`Basic Latin`); `No_Block` for a code point in none.
pub fn block(c: char) -> &'static str {
    BLOCKS[usize::from(T_BLOCK.get16(c as u32))].2
}

/// Numeric_Type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumericType {
    Decimal,
    Digit,
    Numeric,
}

/// The numeric value as an exact fraction, with its type.
pub fn numeric(c: char) -> Option<(NumericType, i64, u32)> {
    let index = usize::from(T_NUMERIC.get16(c as u32));
    if index == 0 {
        return None;
    }
    let (kind, num, den) = NUMERICS[index];
    let kind = match kind {
        1 => NumericType::Decimal,
        2 => NumericType::Digit,
        _ => NumericType::Numeric,
    };
    Some((kind, num, den))
}

/// The value of a decimal digit (Numeric_Type=Decimal), as Python's `unicodedata.decimal`.
pub fn decimal(c: char) -> Option<u8> {
    match numeric(c) {
        Some((NumericType::Decimal, value, _)) => Some(value as u8),
        _ => None,
    }
}

/// The value of a digit (Numeric_Type=Decimal or Digit), as Python's `unicodedata.digit`.
pub fn digit(c: char) -> Option<u8> {
    match numeric(c) {
        Some((NumericType::Decimal | NumericType::Digit, value, _)) => Some(value as u8),
        _ => None,
    }
}

/// The numeric value of any numeric character, as Python's `unicodedata.numeric`.
pub fn numeric_value(c: char) -> Option<f64> {
    numeric(c).map(|(_, num, den)| num as f64 / f64::from(den))
}

/// The decomposition type and mapping in the text form of UnicodeData (`<compat> 0020 0308`, `0041 030A`),
/// empty when the character has none. Hangul syllables give their two- or three-jamo form.
pub fn decomposition(c: char) -> String {
    let cp = c as u32;
    if (0xAC00..0xAC00 + 11172).contains(&cp) {
        let s = cp - 0xAC00;
        let (l, v, t) = (0x1100 + s / 588, 0x1161 + (s % 588) / 28, 0x11A7 + s % 28);
        return if t == 0x11A7 {
            format!("{l:04X} {v:04X}")
        } else {
            format!("{l:04X} {v:04X} {t:04X}")
        };
    }
    let at = usize::from(T_DECOMP_RAW.get16(cp));
    if at == 0 {
        return String::new();
    }
    let head = word(DECOMP_RAW_POOL.get(), at);
    let (tag, count) = ((head >> 8) as usize, (head & 0xff) as usize);
    let mut out = String::new();
    if tag != 0 {
        out.push('<');
        out.push_str(DECOMPOSITION_TAGS[tag]);
        out.push('>');
    }
    for i in 0..count {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&format!("{:04X}", word(DECOMP_RAW_POOL.get(), at + 1 + i)));
    }
    out
}

/// Whether the character has the binary property whose index is `property` (a `BIN_*` constant or the
/// result of [`binary_property_index`]).
#[inline]
pub fn has_binary(c: char, property: u8) -> bool {
    let trie = if property < 64 {
        &T_BINARY0
    } else {
        &T_BINARY1
    };
    trie.get64(c as u32) >> (property % 64) & 1 == 1
}

/// The index of a binary property by its name or any alias, matched loosely (case, spaces, hyphens and
/// underscores are ignored): `White_Space`, `space`, `WSpace` and `white space` are one property.
pub fn binary_property_index(name: &str) -> Option<u8> {
    let loose: String = name
        .chars()
        .filter(|c| !matches!(c, ' ' | '_' | '-'))
        .flat_map(char::to_lowercase)
        .collect();
    BINARY_ALIASES
        .binary_search_by(|(alias, _)| (*alias).cmp(loose.as_str()))
        .ok()
        .map(|at| BINARY_ALIASES[at].1)
}

/// Whether `c` has the named binary property; `None` if there is no such property.
pub fn binary_property(c: char, name: &str) -> Option<bool> {
    binary_property_index(name).map(|index| has_binary(c, index))
}

/// The contributory `Other_*` properties of PropList (`Other_Alphabetic`, `Other_Math` and so on):
/// whether `c` has the named one, matched by its exact name; `None` if there is no such property.
pub fn other_property(c: char, name: &str) -> Option<bool> {
    let index = OTHER_NAMES.iter().position(|n| *n == name)?;
    Some(T_OTHER.get64(c as u32) >> index & 1 == 1)
}

/// The names of the `Other_*` contributory properties.
pub fn other_property_names() -> &'static [&'static str] {
    &OTHER_NAMES
}

/// The canonical names of the binary properties.
pub fn binary_property_names() -> &'static [&'static str] {
    &BINARY_NAMES
}

/// White_Space.
#[inline]
pub fn is_white_space(c: char) -> bool {
    if (c as u32) < 0x80 {
        return matches!(c, '\t'..='\r' | ' ');
    }
    has_binary(c, BIN_WHITE_SPACE)
}

/// Python's `str.isspace`: a character whose bidirectional class is WS, B or S, or whose category is Zs.
pub fn is_python_space(c: char) -> bool {
    matches!(bidi_class(c), "WS" | "B" | "S") || general_category(c) == "Zs"
}

/// The Cased property.
#[inline]
pub fn is_cased(c: char) -> bool {
    has_binary(c, BIN_CASED)
}

/// The Case_Ignorable property.
#[inline]
pub fn is_case_ignorable(c: char) -> bool {
    has_binary(c, BIN_CASE_IGNORABLE)
}

/// The Alphabetic property.
pub fn is_alphabetic(c: char) -> bool {
    has_binary(c, BIN_ALPHABETIC)
}

/// The Lowercase property.
pub fn is_lowercase(c: char) -> bool {
    has_binary(c, BIN_LOWERCASE)
}

/// The Uppercase property.
pub fn is_uppercase(c: char) -> bool {
    has_binary(c, BIN_UPPERCASE)
}

/// Whether the character is a letter, mark-free digit or number: the categories of `str.isalnum`
/// (L*, Nd, No, Nl).
pub fn is_alphanumeric(c: char) -> bool {
    let category = general_category(c);
    category.starts_with('L') || matches!(category, "Nd" | "Nl" | "No")
}
