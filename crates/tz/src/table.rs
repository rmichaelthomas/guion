//! The compiled table (`generated/zones.bin.zst`, written by `cargo xtask tz-data`) and its decoding.
//! It is stored compressed with Guion's own zstd; the decoder is `guion-vm-core`'s
//! (`crates/vm-core/src/zstd`), included by path as `guion-unicode` includes it, so this crate has
//! no dependencies.
//!
//! Layout, all integers LEB128 (signed ones zigzag-encoded):
//! - `GTZ1`, then the release name (length, bytes).
//! - The zone count, then per zone: the offset before its first transition; the transition count
//!   and each transition as (seconds since the previous one, or since 1970 for the first; the new
//!   offset); the first year its standing rule governs (0 when it has none) and, when it has one,
//!   the standard offset and the two rules (month 0-11, day code 0 fixed / 1 weekday on or after /
//!   2 weekday on or before, day of month, weekday 0-6 from Sunday, time of day in seconds, time
//!   kind 0 wall / 1 standard / 2 UT, saved seconds).
//! - The name count, then per name (in byte order): length, bytes, zone index.

use std::sync::OnceLock;

/// The IANA tz database release the table was compiled from.
pub const TZDB_VERSION: &str = "2026c";

static TABLE: &[u8] = include_bytes!("generated/zones.bin.zst");

pub(crate) struct Tables {
    pub names: Vec<(String, u32)>,
    pub zones: Vec<ZoneData>,
}

#[derive(Clone, Copy)]
struct StandingRule {
    month: u8,
    dycode: u8,
    dayofmonth: u8,
    wday: u8,
    tod: i32,
    kind: u8,
    save: i32,
}

struct Standing {
    first_year: i64,
    stdoff: i32,
    rules: [StandingRule; 2],
}

pub(crate) struct ZoneData {
    initial: i32,
    /// (UT seconds, offset), ascending; each changes the offset.
    transitions: Vec<(i64, i32)>,
    standing: Option<Standing>,
    /// The first transition the standing rule makes, from which it governs.
    standing_from: i64,
}

pub(crate) fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| {
        let bytes = crate::zstd::decode::decompress(
            TABLE,
            1 << 24,
            None,
            crate::zstd::decode::DEFAULT_MAX_WINDOW_LOG,
        )
        .expect("the time zone table is valid zstd (the generator wrote it)");
        decode(&bytes).expect("the time zone table is well formed (the generator wrote it)")
    })
}

struct Cursor<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl Cursor<'_> {
    fn unsigned(&mut self) -> Option<u64> {
        let mut value = 0u64;
        let mut shift = 0;
        loop {
            let byte = *self.bytes.get(self.at)?;
            self.at += 1;
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
            shift += 7;
            if shift > 63 {
                return None;
            }
        }
    }
    fn signed(&mut self) -> Option<i64> {
        let raw = self.unsigned()?;
        Some((raw >> 1) as i64 ^ -((raw & 1) as i64))
    }
    fn small(&mut self) -> Option<u8> {
        u8::try_from(self.unsigned()?).ok()
    }
    fn offset(&mut self) -> Option<i32> {
        i32::try_from(self.signed()?).ok()
    }
    fn text(&mut self) -> Option<String> {
        let len = usize::try_from(self.unsigned()?).ok()?;
        let bytes = self.bytes.get(self.at..self.at.checked_add(len)?)?;
        self.at += len;
        String::from_utf8(bytes.to_vec()).ok()
    }
}

fn decode(bytes: &[u8]) -> Option<Tables> {
    let mut c = Cursor { bytes, at: 0 };
    if bytes.get(..4)? != b"GTZ1" {
        return None;
    }
    c.at = 4;
    if c.text()? != TZDB_VERSION {
        return None;
    }
    let zone_count = usize::try_from(c.unsigned()?).ok()?;
    let mut zones = Vec::with_capacity(zone_count);
    for _ in 0..zone_count {
        let initial = c.offset()?;
        let count = usize::try_from(c.unsigned()?).ok()?;
        let mut transitions = Vec::with_capacity(count);
        let mut time = 0i64;
        for _ in 0..count {
            time = time.checked_add(c.signed()?)?;
            transitions.push((time, c.offset()?));
        }
        let first_year = c.signed()?;
        let standing = if first_year == 0 {
            None
        } else {
            let stdoff = c.offset()?;
            let mut rules = [StandingRule {
                month: 0,
                dycode: 0,
                dayofmonth: 1,
                wday: 0,
                tod: 0,
                kind: 0,
                save: 0,
            }; 2];
            for rule in &mut rules {
                *rule = StandingRule {
                    month: c.small()?,
                    dycode: c.small()?,
                    dayofmonth: c.small()?,
                    wday: c.small()?,
                    tod: c.offset()?,
                    kind: c.small()?,
                    save: c.offset()?,
                };
            }
            Some(Standing {
                first_year,
                stdoff,
                rules,
            })
        };
        let mut zone = ZoneData {
            initial,
            transitions,
            standing,
            standing_from: i64::MAX,
        };
        if let Some(standing) = &zone.standing {
            zone.standing_from = standing.transitions(standing.first_year)[0].0;
        }
        zones.push(zone);
    }
    let name_count = usize::try_from(c.unsigned()?).ok()?;
    let mut names = Vec::with_capacity(name_count);
    for _ in 0..name_count {
        let name = c.text()?;
        let index = u32::try_from(c.unsigned()?).ok()?;
        if index as usize >= zones.len() {
            return None;
        }
        names.push((name, index));
    }
    (c.at == bytes.len()).then_some(Tables { names, zones })
}

fn is_leap(year: i64) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

impl StandingRule {
    /// Local seconds (as if UT) at which the rule takes effect in `year`.
    fn local_time(&self, year: i64) -> i64 {
        let first = crate::days_from_civil(year, i64::from(self.month) + 1, 1);
        let mut day = i64::from(self.dayofmonth);
        if self.month == 1 && day == 29 && !is_leap(year) {
            day = 28;
        }
        let mut days = first + day - 1;
        if self.dycode != 0 {
            // 1970-01-01 was a Thursday (4).
            let weekday = (days + 4).rem_euclid(7);
            let wanted = i64::from(self.wday);
            if self.dycode == 1 {
                days += (wanted - weekday).rem_euclid(7);
            } else {
                days -= (weekday - wanted).rem_euclid(7);
            }
        }
        days * 86_400 + i64::from(self.tod)
    }
}

impl Standing {
    /// The two transitions in `year`, ascending, as (UT seconds, offset).
    fn transitions(&self, year: i64) -> [(i64, i32); 2] {
        let local = [
            self.rules[0].local_time(year),
            self.rules[1].local_time(year),
        ];
        let (first, second) = if local[0] <= local[1] { (0, 1) } else { (1, 0) };
        // The earlier rule takes over from the later one of the year before.
        let at = |rule: &StandingRule, local: i64, prior_save: i32| -> i64 {
            match rule.kind {
                2 => local,
                1 => local - i64::from(self.stdoff),
                _ => local - i64::from(self.stdoff) - i64::from(prior_save),
            }
        };
        let r0 = &self.rules[first];
        let r1 = &self.rules[second];
        [
            (at(r0, local[first], r1.save), self.stdoff + r0.save),
            (at(r1, local[second], r0.save), self.stdoff + r1.save),
        ]
    }
}

impl ZoneData {
    pub fn offset_at(&self, t: i64) -> i32 {
        if t >= self.standing_from {
            let standing = self
                .standing
                .as_ref()
                .expect("standing_from is set only with a rule");
            let (year, _, _) = crate::civil_from_days(t.div_euclid(86_400));
            let mut best: Option<(i64, i32)> = None;
            for y in (year - 1).max(standing.first_year)..=year + 1 {
                for (at, offset) in standing.transitions(y) {
                    if at <= t && best.is_none_or(|(b, _)| at >= b) {
                        best = Some((at, offset));
                    }
                }
            }
            return best.map(|(_, offset)| offset).unwrap_or(self.last_offset());
        }
        match self.transitions.partition_point(|&(at, _)| at <= t) {
            0 => self.initial,
            n => self.transitions[n - 1].1,
        }
    }

    fn last_offset(&self) -> i32 {
        self.transitions
            .last()
            .map(|&(_, o)| o)
            .unwrap_or(self.initial)
    }

    pub fn changes_between(&self, from: i64, to: i64) -> Vec<(i64, i32)> {
        let mut out = Vec::new();
        let mut current = self.offset_at(from);
        let explicit_to = to.min(self.standing_from);
        let start = self.transitions.partition_point(|&(at, _)| at < from);
        for &(at, offset) in &self.transitions[start..] {
            if at >= explicit_to {
                break;
            }
            if at > from || offset != current {
                if offset != current {
                    out.push((at, offset));
                }
                current = offset;
            }
        }
        if let Some(standing) = &self.standing {
            if to > self.standing_from {
                let (low, _, _) =
                    crate::civil_from_days(from.max(self.standing_from).div_euclid(86_400));
                let (high, _, _) = crate::civil_from_days(to.div_euclid(86_400));
                for y in (low - 1).max(standing.first_year)..=high + 1 {
                    for (at, offset) in standing.transitions(y) {
                        if at >= from.max(self.standing_from) && at < to && offset != current {
                            out.push((at, offset));
                            current = offset;
                        }
                    }
                }
            }
        }
        out
    }

    /// Adds to `out` every offset in effect at some instant in `[from, to]`.
    pub fn offsets_between(&self, from: i64, to: i64, out: &mut Vec<i32>) {
        let mut push = |offset: i32| {
            if !out.contains(&offset) {
                out.push(offset);
            }
        };
        push(self.offset_at(from));
        let explicit_to = to.min(self.standing_from - 1);
        if from <= explicit_to {
            let start = self.transitions.partition_point(|&(at, _)| at <= from);
            for &(at, offset) in &self.transitions[start..] {
                if at > explicit_to {
                    break;
                }
                push(offset);
            }
        }
        if let Some(standing) = &self.standing {
            if to >= self.standing_from {
                push(self.offset_at(self.standing_from));
                let (low, _, _) =
                    crate::civil_from_days(from.max(self.standing_from).div_euclid(86_400));
                let (high, _, _) = crate::civil_from_days(to.div_euclid(86_400));
                for y in (low - 1).max(standing.first_year)..=high + 1 {
                    for (at, offset) in standing.transitions(y) {
                        if at >= from && at <= to && at >= self.standing_from {
                            push(offset);
                        }
                    }
                }
            }
        }
    }
}
