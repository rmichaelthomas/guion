//! Time zones a calendar defines for itself (VTIMEZONE, RFC 5545 section 3.6.5).
//!
//! Each STANDARD or DAYLIGHT observance contributes changes of offset: one at its DTSTART, one at
//! each RDATE and one at each occurrence of its RRULE, every one read in the local time the
//! observance starts from (TZOFFSETFROM). The offset at an instant is the TZOFFSETTO of the latest
//! change at or before it; before the first change it is that change's TZOFFSETFROM.

use crate::parser::{Component, ComponentKind, PropertyName, Value};
use crate::recur::{occurrences, Recur};
use crate::time::{civil_from_seconds, civil_seconds, IcalTime};
use guion_sort::ColdSort as _;

/// The last year a calendar time can name.
pub const LAST_YEAR: i64 = 2582;

#[derive(Clone, Copy, Debug)]
struct Change {
    at: i64,
    from: i32,
    to: i32,
}

struct Observance {
    start: IcalTime,
    from: i32,
    to: i32,
    rdates: Vec<IcalTime>,
    rrules: Vec<Recur>,
}

pub enum Reading {
    Instants(Vec<i64>),
    /// The zone has no observance that can be read.
    NoObservance,
    /// The local time occurs more than twice.
    MoreThanTwo,
    /// Expanding the zone's rules would exceed the calendar's budget.
    OverBudget,
}

pub struct EmbeddedZone {
    observances: Vec<Observance>,
    /// The changes through the end of `through`, ascending (equal instants keep their order).
    changes: Vec<Change>,
    /// Every offset the changes name, in the order they first appear.
    offsets: Vec<i32>,
    through: i64,
}

fn local_seconds(time: &IcalTime) -> i64 {
    civil_seconds(
        i64::from(time.year),
        i64::from(time.month),
        i64::from(time.day),
        i64::from(time.hour),
        i64::from(time.minute),
        i64::from(time.second),
    )
}

impl EmbeddedZone {
    pub fn new(component: &Component, components: &[Component]) -> EmbeddedZone {
        let mut observances = Vec::new();
        for &child in &component.children {
            let child = &components[child];
            if !matches!(
                child.kind,
                ComponentKind::Standard | ComponentKind::Daylight
            ) {
                continue;
            }
            let mut start = None;
            let mut from = None;
            let mut to = None;
            let mut rdates = Vec::new();
            let mut rrules = Vec::new();
            // A repeated property: the last one is used.
            for property in &child.properties {
                match (&property.name, &property.value) {
                    (PropertyName::DtStart, Value::Time(time)) => start = Some(*time),
                    (PropertyName::TzOffsetFrom, Value::Offset(offset)) => from = Some(*offset),
                    (PropertyName::TzOffsetTo, Value::Offset(offset)) => to = Some(*offset),
                    (PropertyName::RDate, Value::Time(time)) => rdates.push(*time),
                    (PropertyName::RRule, Value::Recur(recur)) => rrules.push((**recur).clone()),
                    _ => {}
                }
            }
            // An observance with no TZOFFSETFROM keeps one offset (as some programs write it).
            let from = from.or(to);
            let (Some(start), Some(from), Some(to)) = (start, from, to) else {
                continue;
            };
            observances.push(Observance {
                start,
                from,
                to,
                rdates,
                rrules,
            });
        }
        EmbeddedZone {
            observances,
            changes: Vec::new(),
            offsets: Vec::new(),
            through: i64::MIN,
        }
    }

    fn expand(&mut self, through: i64, budget: &mut u64) -> Option<()> {
        let mut changes = Vec::new();
        for observance in &self.observances {
            let start = &observance.start;
            let start_local = local_seconds(start);
            let from = i64::from(observance.from);
            let change = |at: i64| Change {
                at,
                from: observance.from,
                to: observance.to,
            };
            if observance.rrules.is_empty() {
                changes.push(change(start_local - from));
            }
            for rdate in &observance.rdates {
                let mut time = *rdate;
                if time.is_date {
                    time.hour = start.hour;
                    time.minute = start.minute;
                    time.second = start.second;
                }
                let seconds = local_seconds(&time);
                // A UTC RDATE is taken as written; any other is local time.
                changes.push(change(if time.utc { seconds } else { seconds - from }));
            }
            for rule in &observance.rrules {
                changes.push(change(start_local - from));
                let dtstart = (
                    i64::from(start.year),
                    i64::from(start.month),
                    i64::from(start.day),
                    i64::from(start.hour),
                    i64::from(start.minute),
                    i64::from(start.second),
                );
                let until = rule.until.map(|until| {
                    if until.utc {
                        // Read in the local time the occurrences happen in.
                        civil_from_seconds(local_seconds(&until) + from)
                    } else if until.is_date {
                        (
                            i64::from(until.year),
                            i64::from(until.month),
                            i64::from(until.day),
                            23,
                            59,
                            59,
                        )
                    } else {
                        (
                            i64::from(until.year),
                            i64::from(until.month),
                            i64::from(until.day),
                            i64::from(until.hour),
                            i64::from(until.minute),
                            i64::from(until.second),
                        )
                    }
                });
                for occurrence in occurrences(rule, dtstart, until, through, budget)? {
                    if occurrence == dtstart {
                        continue;
                    }
                    let (y, m, d, h, mi, s) = occurrence;
                    changes.push(change(civil_seconds(y, m, d, h, mi, s) - from));
                }
            }
        }
        changes.cold_sort_by_key(|change| change.at);
        let mut offsets: Vec<i32> = Vec::new();
        for change in &changes {
            for offset in [change.from, change.to] {
                if !offsets.contains(&offset) {
                    offsets.push(offset);
                }
            }
        }
        self.offsets = offsets;
        self.changes = changes;
        self.through = through;
        Some(())
    }

    fn ensure(&mut self, year: i64, budget: &mut u64) -> Option<()> {
        let needed = (year + 1).min(LAST_YEAR + 1);
        if self.through < needed {
            // A second, later need expands to the end at once.
            let target = if self.through == i64::MIN {
                needed
            } else {
                LAST_YEAR + 1
            };
            self.expand(target, budget)?;
        }
        Some(())
    }

    fn offset_at(&self, at: i64) -> i32 {
        let after = self.changes.partition_point(|change| change.at <= at);
        if after == 0 {
            self.changes[0].from
        } else {
            self.changes[after - 1].to
        }
    }

    /// Every instant at which the local clock reads the given time, ascending.
    pub fn resolve(&mut self, year: i64, naive: i64, budget: &mut u64) -> Reading {
        if self.ensure(year, budget).is_none() {
            return Reading::OverBudget;
        }
        if self.changes.is_empty() {
            return Reading::NoObservance;
        }
        let mut instants: Vec<i64> = Vec::new();
        for &offset in &self.offsets {
            let candidate = naive - i64::from(offset);
            if self.offset_at(candidate) == offset && !instants.contains(&candidate) {
                if instants.len() == 2 {
                    return Reading::MoreThanTwo;
                }
                instants.push(candidate);
            }
        }
        instants.cold_sort_unstable();
        Reading::Instants(instants)
    }
}
