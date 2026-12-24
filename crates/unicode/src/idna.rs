//! The IDNA data domain names are processed with: the UTS #46 mapping table and Joining_Type.

use crate::tables::{IDNA, IDNA_POOL, JOINING};
use crate::trie::Trie;

const T_IDNA: Trie = Trie::new(&IDNA);
const T_JOINING: Trie = Trie::new(&JOINING);

const IGNORED: u16 = 1;
const DISALLOWED: u16 = 2;
const FIRST_MAPPING: u16 = 3;
const DEVIATION: u16 = 0x8000;

/// What UTS #46 does with a code point. `UseSTD3ASCIIRules` is not applied: ASCII punctuation and
/// controls are `Valid`, as the table lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Valid,
    Ignored,
    Disallowed,
    Mapped(&'static str),
    /// Kept as it is by nontransitional processing; the text is the transitional mapping.
    Deviation(&'static str),
}

pub fn status(c: char) -> Status {
    let value = T_IDNA.get16(c as u32);
    match value {
        0 => Status::Valid,
        IGNORED => Status::Ignored,
        DISALLOWED => Status::Disallowed,
        _ if value & DEVIATION != 0 => Status::Deviation(mapping(usize::from(value & !DEVIATION))),
        _ => Status::Mapped(mapping(usize::from(value - FIRST_MAPPING))),
    }
}

fn mapping(index: usize) -> &'static str {
    let pool = IDNA_POOL.get();
    let number = |at: usize| {
        let at = at * 4;
        u32::from_le_bytes([pool[at], pool[at + 1], pool[at + 2], pool[at + 3]]) as usize
    };
    let count = number(0);
    let text = (count + 2) * 4;
    std::str::from_utf8(&pool[text + number(index + 1)..text + number(index + 2)])
        .expect("the generator wrote UTF-8 mappings")
}

/// The Joining_Type property (`ArabicShaping.txt`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JoiningType {
    NonJoining,
    JoinCausing,
    DualJoining,
    RightJoining,
    LeftJoining,
    Transparent,
}

pub fn joining_type(c: char) -> JoiningType {
    match T_JOINING.get8(c as u32) {
        1 => JoiningType::JoinCausing,
        2 => JoiningType::DualJoining,
        3 => JoiningType::RightJoining,
        4 => JoiningType::LeftJoining,
        5 => JoiningType::Transparent,
        _ => JoiningType::NonJoining,
    }
}
