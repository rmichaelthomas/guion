//! Local time resolution and `calendar_parse`: pure computation on Guion's time zone data
//! (`guion-tz`) and iCalendar reader (`guion-ical`), run by the native runtime and the browser VM.

use crate::pure_host::service_error_value;
use crate::services::ServiceError;
use crate::{charge_allocation, cloned_value_allocation, Budget, VmLimits};
use guion_model::{BigInt, RuntimeError, Shared, Span, Value};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub year: i64,
    pub month: i64,
    pub day: i64,
    pub hour: i64,
    pub minute: i64,
    pub second: i64,
    pub microsecond: i64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemporalResolution {
    pub kind: &'static str,
    pub local: LocalDateTime,
    pub timezone: String,
    pub unix_microseconds: Vec<i64>,
}

pub fn resolve_local_time(
    local: LocalDateTime,
    timezone: &str,
) -> Result<TemporalResolution, ServiceError> {
    let as_int = |value: i64, code: &str, field: &str| {
        i32::try_from(value).map_err(|_| {
            ServiceError::new(
                code,
                format!("{field} is outside the supported integer range"),
            )
        })
    };
    let year = as_int(local.year, "E_DATE", "year")?;
    let month = as_int(local.month, "E_DATE", "month")?;
    let day = as_int(local.day, "E_DATE", "day")?;
    let hour = as_int(local.hour, "E_TIME", "hour")?;
    let minute = as_int(local.minute, "E_TIME", "minute")?;
    let second = as_int(local.second, "E_TIME", "second")?;
    let microsecond = as_int(local.microsecond, "E_TIME", "microsecond")?;
    if timezone.contains('\0') {
        return Err(ServiceError::new(
            "E_TIMEZONE_UNKNOWN",
            "time zone identifier contains a NUL byte",
        ));
    }
    let zone = guion_tz::zone_for_tzid(timezone).ok_or_else(|| {
        ServiceError::new(
            "E_TIMEZONE_UNKNOWN",
            "time zone identifier is not present in Guion's packaged data",
        )
    })?;
    let resolution = resolve_in_zone(zone, [year, month, day, hour, minute, second, microsecond])?;
    let count = resolution.len();
    let mut unix_microseconds = Vec::with_capacity(count);
    for seconds in resolution {
        let micros = seconds
            .checked_mul(1_000_000)
            .and_then(|value| value.checked_add(local.microsecond))
            .ok_or_else(|| {
                ServiceError::new(
                    "E_TIME_RANGE",
                    "resolved instant is outside the supported microsecond range",
                )
            })?;
        unix_microseconds.push(micros);
    }
    Ok(TemporalResolution {
        kind: resolution_kind(count),
        local,
        timezone: timezone.to_owned(),
        unix_microseconds,
    })
}

fn resolution_kind(count: usize) -> &'static str {
    match count {
        0 => "gap",
        1 => "exact",
        _ => "fold",
    }
}

fn is_leap_year(year: i32) -> bool {
    year % 4 == 0 && (year % 100 != 0 || year % 400 == 0)
}

/// Checks a local date and clock reading (years 1 through 2582) and returns every instant, in Unix
/// seconds and ascending, at which the zone's clock reads it.
fn resolve_in_zone(zone: guion_tz::Zone, fields: [i32; 7]) -> Result<Vec<i64>, ServiceError> {
    let [year, month, day, hour, minute, second, microsecond] = fields;
    if !(1..=2582).contains(&year) || !(1..=12).contains(&month) {
        return Err(ServiceError::new(
            "E_DATE",
            "date is outside the supported Gregorian range (years 1 through 2582)",
        ));
    }
    const MONTH_LENGTHS: [i32; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let max_day = MONTH_LENGTHS[(month - 1) as usize] + i32::from(month == 2 && is_leap_year(year));
    if day < 1 || day > max_day {
        return Err(ServiceError::new(
            "E_DATE",
            "day is not valid for the supplied Gregorian month and year",
        ));
    }
    if !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
        || !(0..=999_999).contains(&microsecond)
    {
        return Err(ServiceError::new(
            "E_TIME",
            "clock fields are outside their supported ranges",
        ));
    }
    match zone.resolve_local(
        i64::from(year),
        month as u8,
        day as u8,
        hour as u8,
        minute as u8,
        second as u8,
    ) {
        guion_tz::Resolution::Exact(t) => Ok(vec![t]),
        guion_tz::Resolution::Gap => Ok(Vec::new()),
        guion_tz::Resolution::Fold(first, second) => Ok(vec![first, second]),
        guion_tz::Resolution::Complex => Err(ServiceError::new(
            "E_TIMEZONE_COMPLEX",
            "local time has more than two valid timezone interpretations",
        )),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CalendarEvent {
    pub uid: String,
    pub summary: String,
    pub start_resolution: Option<TemporalResolution>,
    pub end_resolution: Option<TemporalResolution>,
    pub start_date: Option<(i32, u8, u8)>,
    pub end_date: Option<(i32, u8, u8)>,
    pub status: String,
    pub all_day: bool,
    pub recurrence_rule: Option<String>,
}

/// Reads a calendar with Guion's own iCalendar reader (`guion-ical`).
pub fn calendar_parse(source: &str) -> Result<Vec<CalendarEvent>, ServiceError> {
    let events =
        guion_ical::parse(source).map_err(|error| ServiceError::new(error.code, error.message))?;
    let mut out = Vec::with_capacity(events.len());
    for event in events {
        let (start_resolution, end_resolution, start_date, end_date) = if event.all_day {
            (
                None,
                None,
                calendar_date(&event.start),
                calendar_date(&event.end),
            )
        } else {
            (
                Some(calendar_resolution(&event.start)?),
                Some(calendar_resolution(&event.end)?),
                None,
                None,
            )
        };
        out.push(CalendarEvent {
            uid: event.uid,
            summary: event.summary,
            start_resolution,
            end_resolution,
            start_date,
            end_date,
            status: event.status.to_owned(),
            all_day: event.all_day,
            recurrence_rule: event.recurrence_rule,
        });
    }
    Ok(out)
}

fn calendar_date(when: &guion_ical::When) -> Option<(i32, u8, u8)> {
    match when {
        guion_ical::When::Date { year, month, day } => Some((*year, *month, *day)),
        guion_ical::When::Time(_) => None,
    }
}

fn calendar_resolution(when: &guion_ical::When) -> Result<TemporalResolution, ServiceError> {
    let guion_ical::When::Time(time) = when else {
        return Err(ServiceError::new(
            "E_ICAL_DATE",
            "a timed calendar value is a date",
        ));
    };
    let kind = match time.instants.len() {
        0 => "gap",
        1 => "exact",
        _ => "fold",
    };
    let mut unix_microseconds = Vec::with_capacity(time.instants.len());
    for second in &time.instants {
        unix_microseconds.push(second.checked_mul(1_000_000).ok_or_else(|| {
            ServiceError::new(
                "E_TIME_RANGE",
                "calendar instant exceeds the supported range",
            )
        })?);
    }
    let [year, month, day, hour, minute, second] = time.local;
    Ok(TemporalResolution {
        kind,
        local: LocalDateTime {
            year: i64::from(year),
            month: i64::from(month),
            day: i64::from(day),
            hour: i64::from(hour),
            minute: i64::from(minute),
            second: i64::from(second),
            microsecond: 0,
        },
        timezone: time.timezone.clone(),
        unix_microseconds,
    })
}

fn temporal_resolution_result_value(result: Result<TemporalResolution, ServiceError>) -> Value {
    match result {
        Ok(resolution) => Value::ResultOk(Box::new(temporal_resolution_value(resolution))),
        Err(error) => Value::ResultErr(Box::new(Value::Record(
            "TimeError".into(),
            Shared::new(vec![
                Value::Text(error.code.into()),
                Value::Text(error.message.into()),
            ]),
        ))),
    }
}

fn service_calendar_event(event: CalendarEvent) -> Value {
    let resolution = |resolution: Option<TemporalResolution>| {
        resolution
            .map(|resolution| Value::OptionSome(Box::new(temporal_resolution_value(resolution))))
            .unwrap_or(Value::OptionNone)
    };
    let date = |date: Option<(i32, u8, u8)>| {
        date.map(|(year, month, day)| {
            Value::OptionSome(Box::new(Value::Record(
                "Date".into(),
                Shared::new(vec![
                    Value::Int(BigInt::from_i64(i64::from(year))),
                    Value::Int(BigInt::from_i64(i64::from(month))),
                    Value::Int(BigInt::from_i64(i64::from(day))),
                ]),
            )))
        })
        .unwrap_or(Value::OptionNone)
    };
    let recurrence = event
        .recurrence_rule
        .map(|rule| Value::OptionSome(Box::new(Value::Text(rule.into()))))
        .unwrap_or(Value::OptionNone);
    Value::Record(
        "CalendarEvent".into(),
        Shared::new(vec![
            Value::Text(event.uid.into()),
            Value::Text(event.summary.into()),
            resolution(event.start_resolution),
            resolution(event.end_resolution),
            date(event.start_date),
            date(event.end_date),
            Value::Text(event.status.into()),
            Value::Bool(event.all_day),
            recurrence,
        ]),
    )
}

pub(crate) fn temporal_resolution_value(resolution: TemporalResolution) -> Value {
    let local = resolution.local;
    let instants = resolution
        .unix_microseconds
        .into_iter()
        .map(|microseconds| {
            Value::Record(
                "Instant".into(),
                Shared::new(vec![Value::Int(BigInt::from_i64(microseconds))]),
            )
        })
        .collect();
    Value::Record(
        "TemporalResolution".into(),
        Shared::new(vec![
            Value::Text(resolution.kind.into()),
            Value::Record(
                "LocalDateTime".into(),
                Shared::new(vec![
                    Value::Int(BigInt::from_i64(local.year)),
                    Value::Int(BigInt::from_i64(local.month)),
                    Value::Int(BigInt::from_i64(local.day)),
                    Value::Int(BigInt::from_i64(local.hour)),
                    Value::Int(BigInt::from_i64(local.minute)),
                    Value::Int(BigInt::from_i64(local.second)),
                    Value::Int(BigInt::from_i64(local.microsecond)),
                ]),
            ),
            Value::Text(resolution.timezone.into()),
            Value::from_list_items(instants),
        ]),
    )
}

/// `TimeResolveLocal`: a `LocalDateTime` and a zone name.
pub(crate) fn run_resolve_local(
    local: Value,
    timezone: Value,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let invalid = |message| RuntimeError::new("R_TYPE_INVALID", message, span);
    let Value::Text(timezone) = timezone else {
        return Err(invalid("resolve_local timezone must be Text"));
    };
    let fields = match local {
        Value::Record(name, fields) if name == "LocalDateTime" && fields.len() == 7 => fields,
        _ => return Err(invalid("resolve_local requires a LocalDateTime record")),
    };
    let integer_field = |index: usize, field: &str, code: &str| match &fields[index] {
        Value::Int(value) => value.to_i64().ok_or_else(|| {
            ServiceError::new(
                code,
                format!("{field} is outside the supported integer range"),
            )
        }),
        _ => Err(ServiceError::new(
            "E_TIME_INPUT",
            format!("LocalDateTime.{field} is not an integer"),
        )),
    };
    let local = (|| {
        Ok(LocalDateTime {
            year: integer_field(0, "year", "E_DATE")?,
            month: integer_field(1, "month", "E_DATE")?,
            day: integer_field(2, "day", "E_DATE")?,
            hour: integer_field(3, "hour", "E_TIME")?,
            minute: integer_field(4, "minute", "E_TIME")?,
            second: integer_field(5, "second", "E_TIME")?,
            microsecond: integer_field(6, "microsecond", "E_TIME")?,
        })
    })();
    let value = temporal_resolution_result_value(
        local.and_then(|local| resolve_local_time(local, &timezone)),
    );
    charge_allocation(budget, cloned_value_allocation(&value), span)?;
    Ok(value)
}

/// `CalendarParse`: the text of a calendar.
pub(crate) fn run_calendar_parse(
    source: Value,
    limits: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let Value::Text(source) = source else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "calendar_parse input must be Text",
            span,
        ));
    };
    let failed = |error| Value::ResultErr(Box::new(service_error_value(error)));
    Ok(match calendar_parse(&source) {
        Ok(events) if events.len() <= limits.max_collection_items => {
            let values = events
                .into_iter()
                .map(service_calendar_event)
                .collect::<Vec<_>>();
            let bytes = values
                .iter()
                .map(cloned_value_allocation)
                .fold(0usize, usize::saturating_add);
            charge_allocation(budget, bytes, span)?;
            Value::ResultOk(Box::new(Value::from_list_items(values)))
        }
        Ok(_) => failed(ServiceError::new(
            "E_ICAL_LIMIT",
            "calendar event count exceeds the configured collection limit",
        )),
        Err(error) => failed(error),
    })
}
