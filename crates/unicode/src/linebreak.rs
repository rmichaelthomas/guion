//! Line breaking (UAX #14): where a line may break, and where it must.

use crate::segment::seg;
use crate::tables::*;

#[derive(Clone, Copy)]
struct Unit {
    offset: usize,
    class: u8,
    narrow: bool,
    pict_cn: bool,
    pi: bool,
    pf: bool,
    dotted_circle: bool,
    ends_with_zwj: bool,
}

/// A place where a line may break: the byte offset of the first character of the next line, and whether the
/// break is mandatory (after a hard line break).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Break {
    pub offset: usize,
    pub mandatory: bool,
}

#[inline]
fn lb_class(value: u32) -> u8 {
    ((value >> 15) & 63) as u8
}

fn units(text: &str) -> Vec<Unit> {
    let mut out: Vec<Unit> = Vec::with_capacity(text.len());
    for (offset, c) in text.char_indices() {
        let value = seg(c);
        let class = lb_class(value);
        let combining = class == LB_CM || class == LB_ZWJ;
        if combining {
            if let Some(last) = out.last_mut() {
                if !matches!(last.class, LB_BK | LB_CR | LB_LF | LB_NL | LB_SP | LB_ZW) {
                    last.ends_with_zwj = class == LB_ZWJ;
                    continue;
                }
            }
        }
        let (class, narrow, pict_cn, pi, pf) = if combining {
            // LB10: a CM or ZWJ with no base is treated as the letter A.
            (LB_AL, true, false, false, false)
        } else {
            (
                class,
                value >> 24 & 1 == 1,
                value >> 25 & 1 == 1,
                value >> 26 & 1 == 1,
                value >> 27 & 1 == 1,
            )
        };
        out.push(Unit {
            offset,
            class,
            narrow,
            pict_cn,
            pi,
            pf,
            dotted_circle: c == '\u{25CC}',
            ends_with_zwj: class == LB_AL && combining && lb_class(value) == LB_ZWJ,
        });
    }
    out
}

fn num_before(units: &[Unit], mut k: isize) -> bool {
    // NU (SY | IS)* ending at k.
    while k >= 0 && matches!(units[k as usize].class, LB_SY | LB_IS) {
        k -= 1;
    }
    k >= 0 && units[k as usize].class == LB_NU
}

/// Whether a line may break before unit `j` (1 <= j < units.len()): `Some(mandatory)` if it may.
fn decide(u: &[Unit], j: usize) -> Option<bool> {
    let a = u[j - 1];
    let b = u[j];
    let (ac, bc) = (a.class, b.class);
    let ji = j as isize;
    // LB4, LB5
    if ac == LB_BK {
        return Some(true);
    }
    if ac == LB_CR && bc == LB_LF {
        return None;
    }
    if matches!(ac, LB_CR | LB_LF | LB_NL) {
        return Some(true);
    }
    // LB6, LB7
    if matches!(bc, LB_BK | LB_CR | LB_LF | LB_NL | LB_SP | LB_ZW) {
        return None;
    }
    // Position of the last non-space unit before the boundary.
    let mut k = ji - 1;
    while k >= 0 && u[k as usize].class == LB_SP {
        k -= 1;
    }
    let before_spaces = if k >= 0 { Some(u[k as usize]) } else { None };
    // LB8
    if before_spaces.is_some_and(|unit| unit.class == LB_ZW) {
        return Some(false);
    }
    // LB8a
    if a.ends_with_zwj {
        return None;
    }
    // LB11
    if ac == LB_WJ || bc == LB_WJ {
        return None;
    }
    // LB12, LB12a
    if ac == LB_GL {
        return None;
    }
    // LineBreakTest.txt (rule 12.1) keeps every BA, including U+0009 and U+3000, from breaking before GL;
    // only SP, HY and HH allow the break.
    if bc == LB_GL && !matches!(ac, LB_SP | LB_HY | LB_HH) {
        return None;
    }
    // LB13
    if matches!(bc, LB_CL | LB_CP | LB_EX | LB_SY) {
        return None;
    }
    // LB14
    if before_spaces.is_some_and(|unit| unit.class == LB_OP) {
        return None;
    }
    // LB15a
    if let Some(unit) = before_spaces {
        if unit.pi && unit.class == LB_QU {
            let at = k as usize;
            let opening = at == 0
                || matches!(
                    u[at - 1].class,
                    LB_BK | LB_CR | LB_LF | LB_NL | LB_OP | LB_QU | LB_GL | LB_SP | LB_ZW
                );
            if opening {
                return None;
            }
        }
    }
    let next = u.get(j + 1);
    // LB15b
    if b.pf && bc == LB_QU {
        let closing = match next {
            None => true,
            Some(n) => matches!(
                n.class,
                LB_SP
                    | LB_GL
                    | LB_WJ
                    | LB_CL
                    | LB_QU
                    | LB_CP
                    | LB_EX
                    | LB_IS
                    | LB_SY
                    | LB_BK
                    | LB_CR
                    | LB_LF
                    | LB_NL
                    | LB_ZW
            ),
        };
        if closing {
            return None;
        }
    }
    // LB15c, LB15d
    if ac == LB_SP && bc == LB_IS && next.is_some_and(|n| n.class == LB_NU) {
        return Some(false);
    }
    if bc == LB_IS {
        return None;
    }
    // LB16
    if bc == LB_NS && before_spaces.is_some_and(|unit| matches!(unit.class, LB_CL | LB_CP)) {
        return None;
    }
    // LB17
    if bc == LB_B2 && before_spaces.is_some_and(|unit| unit.class == LB_B2) {
        return None;
    }
    // LB18
    if ac == LB_SP {
        return Some(false);
    }
    // LB19
    if bc == LB_QU && !b.pi {
        return None;
    }
    if ac == LB_QU && !a.pf {
        return None;
    }
    // LB19a
    let ea_a = !a.narrow;
    let ea_b = !b.narrow;
    if !ea_a && bc == LB_QU {
        return None;
    }
    if bc == LB_QU && next.is_none_or(|n| n.narrow) {
        return None;
    }
    if ac == LB_QU && !ea_b {
        return None;
    }
    if ac == LB_QU && (j < 2 || u[j - 2].narrow) {
        return None;
    }
    // LB20
    if ac == LB_CB || bc == LB_CB {
        return Some(false);
    }
    // LB20a
    if matches!(ac, LB_HY | LB_HH) && matches!(bc, LB_AL | LB_HL) {
        let word_initial = j < 2
            || matches!(
                u[j - 2].class,
                LB_BK | LB_CR | LB_LF | LB_NL | LB_SP | LB_ZW | LB_CB | LB_GL
            );
        if word_initial {
            return None;
        }
    }
    // LB21
    if matches!(bc, LB_BA | LB_HH | LB_HY | LB_NS) || ac == LB_BB {
        return None;
    }
    // LB21a
    if matches!(ac, LB_HY | LB_HH) && j >= 2 && u[j - 2].class == LB_HL && bc != LB_HL {
        return None;
    }
    // LB21b
    if ac == LB_SY && bc == LB_HL {
        return None;
    }
    // LB22
    if bc == LB_IN {
        return None;
    }
    // LB23
    if (matches!(ac, LB_AL | LB_HL) && bc == LB_NU) || (ac == LB_NU && matches!(bc, LB_AL | LB_HL))
    {
        return None;
    }
    // LB23a
    if (ac == LB_PR && matches!(bc, LB_ID | LB_EB | LB_EM))
        || (matches!(ac, LB_ID | LB_EB | LB_EM) && bc == LB_PO)
    {
        return None;
    }
    // LB24
    if (matches!(ac, LB_PR | LB_PO) && matches!(bc, LB_AL | LB_HL))
        || (matches!(ac, LB_AL | LB_HL) && matches!(bc, LB_PR | LB_PO))
    {
        return None;
    }
    // LB25
    if matches!(ac, LB_CL | LB_CP) && matches!(bc, LB_PO | LB_PR) && num_before(u, ji - 2) {
        return None;
    }
    if matches!(bc, LB_PO | LB_PR) && num_before(u, ji - 1) {
        return None;
    }
    if matches!(ac, LB_PO | LB_PR) && bc == LB_OP {
        if next.is_some_and(|n| n.class == LB_NU) {
            return None;
        }
        if next.is_some_and(|n| n.class == LB_IS) && u.get(j + 2).is_some_and(|n| n.class == LB_NU)
        {
            return None;
        }
    }
    if bc == LB_NU && (matches!(ac, LB_PO | LB_PR | LB_HY | LB_IS) || num_before(u, ji - 1)) {
        return None;
    }
    // LB26
    if (ac == LB_JL && matches!(bc, LB_JL | LB_JV | LB_H2 | LB_H3))
        || (matches!(ac, LB_JV | LB_H2) && matches!(bc, LB_JV | LB_JT))
        || (matches!(ac, LB_JT | LB_H3) && bc == LB_JT)
    {
        return None;
    }
    // LB27
    let korean = |class: u8| matches!(class, LB_JL | LB_JV | LB_JT | LB_H2 | LB_H3);
    if (korean(ac) && bc == LB_PO) || (ac == LB_PR && korean(bc)) {
        return None;
    }
    // LB28
    if matches!(ac, LB_AL | LB_HL) && matches!(bc, LB_AL | LB_HL) {
        return None;
    }
    // LB28a
    let akl = |unit: &Unit| matches!(unit.class, LB_AK | LB_AS) || unit.dotted_circle;
    let ak_dotted = |unit: &Unit| unit.class == LB_AK || unit.dotted_circle;
    if ac == LB_AP && akl(&b) {
        return None;
    }
    if akl(&a) && matches!(bc, LB_VF | LB_VI) {
        return None;
    }
    if ac == LB_VI && j >= 2 && akl(&u[j - 2]) && ak_dotted(&b) {
        return None;
    }
    if akl(&a) && akl(&b) && next.is_some_and(|n| n.class == LB_VF) {
        return None;
    }
    // LB29
    if ac == LB_IS && matches!(bc, LB_AL | LB_HL) {
        return None;
    }
    // LB30
    if matches!(ac, LB_AL | LB_HL | LB_NU) && bc == LB_OP && b.narrow {
        return None;
    }
    if ac == LB_CP && a.narrow && matches!(bc, LB_AL | LB_HL | LB_NU) {
        return None;
    }
    // LB30a
    if ac == LB_RI && bc == LB_RI {
        let mut count = 0;
        let mut m = ji - 1;
        while m >= 0 && u[m as usize].class == LB_RI {
            count += 1;
            m -= 1;
        }
        if count % 2 == 1 {
            return None;
        }
    }
    // LB30b
    if (ac == LB_EB && bc == LB_EM) || (a.pict_cn && bc == LB_EM) {
        return None;
    }
    // LB31
    Some(false)
}

/// The places `text` may break, in order; the last is the end of the text.
pub fn line_breaks(text: &str) -> Vec<Break> {
    let u = units(text);
    let mut out = Vec::new();
    for j in 1..u.len() {
        if let Some(mandatory) = decide(&u, j) {
            out.push(Break {
                offset: u[j].offset,
                mandatory,
            });
        }
    }
    if let Some(last) = u.last() {
        out.push(Break {
            offset: text.len(),
            mandatory: matches!(last.class, LB_BK | LB_CR | LB_LF | LB_NL),
        });
    }
    out
}

/// The pieces `text` splits into at its line break opportunities (each piece keeps its trailing spaces and
/// any hard break).
pub fn lines(text: &str) -> Vec<&str> {
    let mut start = 0;
    let mut out = Vec::new();
    for found in line_breaks(text) {
        out.push(&text[start..found.offset]);
        start = found.offset;
    }
    out
}
