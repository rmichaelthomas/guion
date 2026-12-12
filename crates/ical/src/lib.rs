//! Guion's own iCalendar reader (RFC 5545).
//!
//! [`parse`] reads a calendar's text and returns its events (the VEVENT components of the
//! VCALENDAR) with their start and end resolved to instants. A time zone a DATE-TIME names is
//! looked up first among the calendar's own VTIMEZONE components, then in the IANA time zone
//! database (`guion-tz`), then as an IANA name behind a prefix calendar programs write
//! (`/freeassociation.sourceforge.net/…`, `/citadel.org/<version>/…`).
//!
//! Reading follows what calendar programs have long accepted, so that the calendars people hold
//! read as they always have. It departs from that only where RFC 5545 says otherwise; the
//! departures are listed with `RFC 5545` references in the comments below.

#![forbid(unsafe_code)]

mod lines;
mod parser;
mod recur;
mod scan;
mod time;
mod zone;

use parser::{Component, ComponentKind, PropertyName, Status, Value};
use time::{days_in_month, IcalTime};
use zone::{EmbeddedZone, Reading, LAST_YEAR};

/// The longest calendar text read, in bytes.
pub const MAX_INPUT_BYTES: usize = 16 * 1024 * 1024;
/// The most events one calendar may hold.
pub const MAX_EVENTS: usize = 100_000;
/// The most years and months the recurrence rules of a calendar's own VTIMEZONEs may be expanded
/// over, together. A zone with yearly rules expanded to 2582 uses about 1,300; the limit keeps a
/// hostile calendar of many zones from taking long.
pub const MAX_ZONE_EXPANSION: u64 = 2_000_000;

/// Why a calendar could not be read: a stable code (`E_ICAL_…`) and a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

impl Error {
    fn new(code: &'static str, message: impl Into<String>) -> Error {
        Error {
            code,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

/// A start or end of an event.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum When {
    /// A DATE: the event lasts whole days.
    Date { year: i32, month: u8, day: u8 },
    /// A DATE-TIME in a time zone.
    Time(Timed),
}

/// A DATE-TIME as written, with the zone it names and the instants it reads as.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Timed {
    /// Year, month, day, hour, minute, second as written.
    pub local: [i32; 6],
    /// `UTC` for a time written with `Z`, otherwise the TZID as written.
    pub timezone: String,
    /// The instants (Unix seconds, ascending) the local time reads as: none when the zone skipped
    /// it, two when it occurred twice.
    pub instants: Vec<i64>,
}

/// One VEVENT.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub uid: String,
    pub summary: String,
    /// `CANCELLED`, `TENTATIVE` or `CONFIRMED` (every other STATUS, or none).
    pub status: &'static str,
    /// The first RRULE, written back in canonical order.
    pub recurrence_rule: Option<String>,
    pub all_day: bool,
    pub start: When,
    /// The DTEND, or the start again when there is none.
    pub end: When,
}

struct Zones<'a> {
    components: &'a [Component],
    /// The calendar's VTIMEZONEs by TZID, in order; built when first needed.
    embedded: Vec<(Vec<u8>, usize, Option<EmbeddedZone>)>,
    /// What is left of `MAX_ZONE_EXPANSION`.
    budget: u64,
}

enum ZoneRef {
    Embedded(usize),
    Database(guion_tz::Zone),
}

impl Zones<'_> {
    fn find(&self, tzid: &[u8]) -> Option<ZoneRef> {
        if let Some(at) = self.embedded.iter().position(|(name, _, _)| name == tzid) {
            return Some(ZoneRef::Embedded(at));
        }
        let name = std::str::from_utf8(tzid).ok()?;
        guion_tz::zone_for_tzid(name).map(ZoneRef::Database)
    }
}

enum Resolved {
    Instants(Vec<i64>),
    Fails,
    OverBudget,
}

fn event_error(uid: &str, message: &str) -> String {
    format!("VEVENT {uid}: {message}")
}

/// Resolves a DATE-TIME's fields in a zone the way `time.resolve_local` does: the year 1 to 2582,
/// a real date, a time of day.
fn resolve(zones: &mut Zones<'_>, zone: &ZoneRef, time: &IcalTime) -> Resolved {
    let (year, month, day) = (
        i64::from(time.year),
        i64::from(time.month),
        i64::from(time.day),
    );
    if !(1..=LAST_YEAR).contains(&year) || !(1..=12).contains(&month) {
        return Resolved::Fails;
    }
    if day < 1 || day > days_in_month(year, month) {
        return Resolved::Fails;
    }
    if !(0..=23).contains(&time.hour)
        || !(0..=59).contains(&time.minute)
        || !(0..=59).contains(&time.second)
    {
        return Resolved::Fails;
    }
    let naive = time::civil_seconds(
        year,
        month,
        day,
        i64::from(time.hour),
        i64::from(time.minute),
        i64::from(time.second),
    );
    match zone {
        ZoneRef::Database(zone) => match zone.resolve_local(
            year,
            month as u8,
            day as u8,
            time.hour as u8,
            time.minute as u8,
            time.second as u8,
        ) {
            guion_tz::Resolution::Exact(at) => Resolved::Instants(vec![at]),
            guion_tz::Resolution::Gap => Resolved::Instants(Vec::new()),
            guion_tz::Resolution::Fold(first, second) => Resolved::Instants(vec![first, second]),
            guion_tz::Resolution::Complex => Resolved::Fails,
        },
        ZoneRef::Embedded(at) => {
            let components = zones.components;
            let entry = &mut zones.embedded[*at];
            let embedded = entry
                .2
                .get_or_insert_with(|| EmbeddedZone::new(&components[entry.1], components));
            match embedded.resolve(year, naive, &mut zones.budget) {
                Reading::Instants(instants) => Resolved::Instants(instants),
                Reading::NoObservance | Reading::MoreThanTwo => Resolved::Fails,
                Reading::OverBudget => Resolved::OverBudget,
            }
        }
    }
}

struct EventTime {
    when: When,
}

fn event_time(
    zones: &mut Zones<'_>,
    component: &Component,
    name: PropertyName,
    uid: &str,
) -> Result<Option<EventTime>, Error> {
    let Some(property) = component.first(name) else {
        return Ok(None);
    };
    let Value::Time(time) = &property.value else {
        return Err(Error::new(
            "E_ICAL_DATE",
            event_error(uid, "contains an invalid date or time in DTSTART or DTEND"),
        ));
    };
    if time.is_null() || !time.is_plausible() {
        return Err(Error::new(
            "E_ICAL_DATE",
            event_error(uid, "contains an invalid date or time in DTSTART or DTEND"),
        ));
    }
    if time.is_date {
        // RFC 5545 section 3.3.4: a DATE names a day of the calendar (month 1 to 12, a day the
        // month has).
        let valid = (1..=12).contains(&time.month)
            && time.day >= 1
            && i64::from(time.day) <= days_in_month(i64::from(time.year), i64::from(time.month));
        if !valid {
            return Err(Error::new(
                "E_ICAL_DATE",
                event_error(uid, "contains an invalid date or time in DTSTART or DTEND"),
            ));
        }
        return Ok(Some(EventTime {
            when: When::Date {
                year: time.year,
                month: time.month as u8,
                day: time.day as u8,
            },
        }));
    }
    let (zone, timezone) = if time.utc {
        (
            ZoneRef::Database(guion_tz::zone("UTC").expect("the database has UTC")),
            "UTC".to_owned(),
        )
    } else {
        match property.tzid.as_deref().filter(|tzid| !tzid.is_empty()) {
            Some(tzid) => {
                let Some(zone) = zones.find(tzid) else {
                    return Err(Error::new(
                        "E_ICAL_TZID",
                        event_error(uid, "names an unknown time zone"),
                    ));
                };
                let timezone = String::from_utf8(tzid.to_vec()).map_err(|_| {
                    Error::new("E_ICAL_UTF8", "calendar timezone is not valid UTF-8")
                })?;
                (zone, timezone)
            }
            None => {
                return Err(Error::new(
                    "E_ICAL_FLOATING",
                    event_error(uid, "floating VEVENT date-times are not accepted"),
                ));
            }
        }
    };
    match resolve(zones, &zone, time) {
        Resolved::Instants(instants) => Ok(Some(EventTime {
            when: When::Time(Timed {
                local: [
                    time.year,
                    time.month,
                    time.day,
                    time.hour,
                    time.minute,
                    time.second,
                ],
                timezone,
                instants,
            }),
        })),
        Resolved::Fails => Err(Error::new(
            "E_ICAL_DATE",
            event_error(uid, "local time cannot be resolved in its time zone"),
        )),
        Resolved::OverBudget => Err(Error::new(
            "E_ICAL_LIMIT",
            "calendar time zones exceed the recurrence expansion limit",
        )),
    }
}

fn text(value: Option<&Value>) -> Option<&[u8]> {
    match value {
        Some(Value::Text(text)) => Some(text),
        _ => None,
    }
}

fn read_event(zones: &mut Zones<'_>, component: &Component) -> Result<Event, Error> {
    let uid_bytes = text(
        component
            .first(PropertyName::Uid)
            .map(|property| &property.value),
    )
    .filter(|uid| !uid.is_empty())
    .ok_or_else(|| Error::new("E_ICAL_UID", "VEVENT requires a non-empty UID"))?;
    // Messages name the event; bytes that are not UTF-8 are shown replaced.
    let uid_shown = String::from_utf8_lossy(uid_bytes).into_owned();
    if component.first(PropertyName::DtStart).is_none() {
        return Err(Error::new(
            "E_ICAL_EVENT",
            event_error(&uid_shown, "requires DTSTART"),
        ));
    }
    let start = event_time(zones, component, PropertyName::DtStart, &uid_shown)?
        .expect("DTSTART is present");
    let end = event_time(zones, component, PropertyName::DtEnd, &uid_shown)?;
    let end = match end {
        None => start.when.clone(),
        Some(end) => {
            match (&start.when, &end.when) {
                (When::Date { .. }, When::Time(_)) | (When::Time(_), When::Date { .. }) => {
                    return Err(Error::new(
                        "E_ICAL_DATE",
                        event_error(
                            &uid_shown,
                            "DTSTART and DTEND must both be date-only or both timed",
                        ),
                    ));
                }
                (
                    When::Date {
                        year: start_year,
                        month: start_month,
                        day: start_day,
                    },
                    When::Date { year, month, day },
                ) => {
                    if (year, month, day) < (start_year, start_month, start_day) {
                        return Err(Error::new(
                            "E_ICAL_RANGE",
                            event_error(&uid_shown, "DTEND precedes DTSTART"),
                        ));
                    }
                }
                (When::Time(start), When::Time(end)) => {
                    if let ([start], [end]) = (start.instants.as_slice(), end.instants.as_slice()) {
                        if end < start {
                            return Err(Error::new(
                                "E_ICAL_RANGE",
                                event_error(&uid_shown, "DTEND precedes DTSTART"),
                            ));
                        }
                    }
                }
            }
            end.when
        }
    };
    let recurrence_rule = match component
        .first(PropertyName::RRule)
        .map(|property| &property.value)
    {
        Some(Value::Recur(rule)) => Some(recur::render_recur(rule)),
        _ => None,
    };
    let uid = String::from_utf8(uid_bytes.to_vec())
        .map_err(|_| Error::new("E_ICAL_UTF8", "VEVENT UID is not valid UTF-8"))?;
    let summary = match text(
        component
            .first(PropertyName::Summary)
            .map(|property| &property.value),
    ) {
        Some(summary) => String::from_utf8(summary.to_vec())
            .map_err(|_| Error::new("E_ICAL_UTF8", "VEVENT SUMMARY is not valid UTF-8"))?,
        None => String::new(),
    };
    let status = match component
        .first(PropertyName::Status)
        .map(|property| &property.value)
    {
        Some(Value::Status(Status::Cancelled)) => "CANCELLED",
        Some(Value::Status(Status::Tentative)) => "TENTATIVE",
        _ => "CONFIRMED",
    };
    let all_day = matches!(start.when, When::Date { .. });
    Ok(Event {
        uid,
        summary,
        status,
        recurrence_rule,
        all_day,
        start: start.when,
        end,
    })
}

/// Reads a calendar: its text must hold one VCALENDAR (at most [`MAX_INPUT_BYTES`] bytes, no NUL
/// byte) with at most [`MAX_EVENTS`] events. The events come in the order the calendar lists
/// them; the first event that cannot be read is the error.
pub fn parse(source: &str) -> Result<Vec<Event>, Error> {
    if source.len() > MAX_INPUT_BYTES {
        return Err(Error::new(
            "E_ICAL_LIMIT",
            "calendar exceeds the configured input limit",
        ));
    }
    if source.as_bytes().contains(&0) {
        return Err(Error::new("E_ICAL_PARSE", "calendar contains a NUL byte"));
    }
    let parsed = parser::parse(source.as_bytes());
    let root = match parsed.roots.as_slice() {
        [root] if parsed.components[*root].kind == ComponentKind::Calendar => *root,
        _ => {
            return Err(Error::new(
                "E_ICAL_PARSE",
                "input is not a valid VCALENDAR component",
            ));
        }
    };
    let components = parsed.components.as_slice();
    let calendar = &components[root];
    let events: Vec<usize> = calendar
        .children
        .iter()
        .copied()
        .filter(|&child| components[child].kind == ComponentKind::Event)
        .collect();
    if events.len() > MAX_EVENTS {
        return Err(Error::new(
            "E_ICAL_LIMIT",
            "calendar exceeds the event count limit",
        ));
    }
    let mut zones = Zones {
        components,
        embedded: Vec::new(),
        budget: MAX_ZONE_EXPANSION,
    };
    for &child in &calendar.children {
        let component = &components[child];
        if component.kind != ComponentKind::Timezone {
            continue;
        }
        // A VTIMEZONE without a TZID cannot be named.
        if let Some(tzid) = text(
            component
                .first(PropertyName::TzId)
                .map(|property| &property.value),
        ) {
            zones.embedded.push((tzid.to_vec(), child, None));
        }
    }
    events
        .into_iter()
        .map(|event| read_event(&mut zones, &components[event]))
        .collect()
}
