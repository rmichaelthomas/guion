//! Display width in terminal columns (UAX #11 and the usual terminal convention).

use crate::props::{
    east_asian_width_value, general_category_value, EA_F, EA_W, GC_CF, GC_ME, GC_MN,
};

/// The columns one character takes when printed: 2 for East Asian Wide and Fullwidth characters (which
/// include emoji with emoji presentation), 0 for nonspacing and enclosing marks and format characters
/// (zero-width space, joiners, directional marks), and 1 for everything else, including controls and the
/// soft hyphen.
#[inline]
pub fn char_width(c: char) -> usize {
    let cp = c as u32;
    if cp < 0x300 {
        return 1;
    }
    let east_asian = east_asian_width_value(c);
    if east_asian == EA_W || east_asian == EA_F {
        return 2;
    }
    match general_category_value(c) {
        GC_MN | GC_ME | GC_CF => 0,
        _ => 1,
    }
}

/// The columns `text` takes when printed: the sum of its characters' widths.
pub fn str_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}
