//! Guion's own time zones.
//!
//! The IANA time zone database (release [`TZDB_VERSION`], in the public domain), compiled by
//! Guion's own generator (`cargo xtask tz-data`, which reads the `zic` source format itself) into
//! the table in `src/generated/`. Each zone keeps its transitions explicitly through the last year
//! its source states, then its standing rule, so later years are computed rather than stored.
//! Every `Zone` and `Link` name of the release is known, `backward` included.
//!
//! The table is decoded the first time a zone is used, and is then shared by every thread without
//! a lock.

#![forbid(unsafe_code)]

mod compress;
mod table;
#[path = "zstd_decoder.rs"]
#[allow(dead_code, clippy::all)]
mod zstd;

use guion_sort::ColdSort as _;
pub use table::TZDB_VERSION;

/// One time zone of the database.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Zone {
    index: u32,
}

/// How a local date and time reads in a zone.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolution {
    /// The local time names one instant (Unix seconds).
    Exact(i64),
    /// The local time was skipped by a change of offset.
    Gap,
    /// The local time occurred twice; the instants in ascending order.
    Fold(i64, i64),
    /// The local time occurred more than twice.
    Complex,
}

/// The zone with this IANA name (a `Zone` or `Link` name), matched exactly.
pub fn zone(name: &str) -> Option<Zone> {
    let tables = table::tables();
    tables
        .names
        .binary_search_by(|(candidate, _)| candidate.as_str().cmp(name))
        .ok()
        .map(|at| Zone {
            index: tables.names[at].1,
        })
}

/// The zone a calendar's TZID names: an IANA name, or one carrying a prefix that calendar programs
/// write before it: `/freeassociation.sourceforge.net/` (optionally followed by `Tzfile/`) or
/// `/citadel.org/<version>/`.
pub fn zone_for_tzid(tzid: &str) -> Option<Zone> {
    if let Some(found) = zone(tzid) {
        return Some(found);
    }
    if let Some(rest) = tzid.strip_prefix("/freeassociation.sourceforge.net/") {
        let rest = rest.strip_prefix("Tzfile/").unwrap_or(rest);
        return zone(rest);
    }
    if tzid.starts_with("/citadel.org/") {
        // The name follows the third slash: `/citadel.org/20190914_1/Europe/Paris`.
        let mut slashes = 0;
        for (at, byte) in tzid.bytes().enumerate() {
            if byte == b'/' {
                slashes += 1;
                if slashes == 3 {
                    return zone(&tzid[at + 1..]);
                }
            }
        }
    }
    None
}

/// Every `Zone` and `Link` name, in byte order.
pub fn names() -> impl Iterator<Item = &'static str> {
    table::tables().names.iter().map(|(name, _)| name.as_str())
}

impl Zone {
    /// The UTC offset in effect at `unix_seconds`, in seconds east of UTC.
    pub fn offset_at(&self, unix_seconds: i64) -> i32 {
        table::tables().zones[self.index as usize].offset_at(unix_seconds)
    }

    /// Every change of offset at an instant in `[from, to)`, as (Unix seconds, new offset),
    /// ascending.
    pub fn changes_between(&self, from: i64, to: i64) -> Vec<(i64, i32)> {
        table::tables().zones[self.index as usize].changes_between(from, to)
    }

    /// Every instant at which the local clock in this zone reads the given date and time. The
    /// fields must form a valid proleptic Gregorian date and a time of day (`hour` 0 to 23,
    /// `minute` and `second` 0 to 59); this function does not check them.
    pub fn resolve_local(
        &self,
        year: i64,
        month: u8,
        day: u8,
        hour: u8,
        minute: u8,
        second: u8,
    ) -> Resolution {
        let naive = days_from_civil(year, i64::from(month), i64::from(day)) * 86_400
            + i64::from(hour) * 3600
            + i64::from(minute) * 60
            + i64::from(second);
        let zone = &table::tables().zones[self.index as usize];
        // An instant t reads as `naive` when t + offset_at(t) == naive. Every such offset is in
        // effect within a day and a bit of `naive` read as UTC, so the candidates are the offsets
        // in effect in that window.
        let mut offsets: Vec<i32> = Vec::with_capacity(4);
        zone.offsets_between(naive - 2 * 86_400, naive + 2 * 86_400, &mut offsets);
        let mut instants: Vec<i64> = Vec::with_capacity(2);
        for offset in offsets {
            let candidate = naive - i64::from(offset);
            if zone.offset_at(candidate) == offset && !instants.contains(&candidate) {
                instants.push(candidate);
            }
        }
        instants.cold_sort_unstable();
        match instants.as_slice() {
            [] => Resolution::Gap,
            [one] => Resolution::Exact(*one),
            [first, second] => Resolution::Fold(*first, *second),
            _ => Resolution::Complex,
        }
    }
}

/// Days from 1970-01-01 to a proleptic Gregorian date.
pub fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The proleptic Gregorian date of a day counted from 1970-01-01.
pub fn civil_from_days(days: i64) -> (i64, u8, u8) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}
