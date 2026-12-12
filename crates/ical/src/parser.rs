//! From content lines to components (RFC 5545 sections 3.1, 3.4 and 3.6).
//!
//! The reading follows what calendar programs have long accepted, because the calendars people
//! hold were written for them: property and component names in any case, BEGIN names matched by
//! their known prefix, values trimmed of white space, a TZID parameter that runs on to the last
//! colon (`TZID=GMT+05:30:2012…`), and a property whose value cannot be read is dropped while the
//! rest of the calendar is kept.

use crate::recur::{parse_recur, Recur};
use crate::scan::is_space;
use crate::time::{parse_time, parse_utc_offset, IcalTime};

/// The longest stretch of a line searched for a delimiter.
const SEARCH_LIMIT: usize = 100_000;
/// After this many lines that cannot be read, reading stops.
const FAILURE_LIMIT: usize = 1_000;
/// At most this many parameters are read on one line.
const PARAMETER_LIMIT: usize = 100;
/// At most this many comma-separated values are read on one line.
const VALUE_LIMIT: usize = 500;
/// Parameter names and values at least this long are read the second way (see `param_heap`).
const SHORT_LIMIT: usize = 79;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComponentKind {
    Calendar,
    Event,
    Timezone,
    Standard,
    Daylight,
    Other,
}

/// Component names in the order calendar programs try them; a BEGIN value names the first one it
/// starts with.
const COMPONENT_NAMES: [(&str, ComponentKind); 29] = [
    ("VEVENT", ComponentKind::Event),
    ("VTODO", ComponentKind::Other),
    ("VJOURNAL", ComponentKind::Other),
    ("VCALENDAR", ComponentKind::Calendar),
    ("VAGENDA", ComponentKind::Other),
    ("VFREEBUSY", ComponentKind::Other),
    ("VTIMEZONE", ComponentKind::Timezone),
    ("VALARM", ComponentKind::Other),
    ("STANDARD", ComponentKind::Standard),
    ("DAYLIGHT", ComponentKind::Daylight),
    ("X", ComponentKind::Other),
    ("SCHEDULE", ComponentKind::Other),
    ("VCAR", ComponentKind::Other),
    ("VCOMMAND", ComponentKind::Other),
    ("VQUERY", ComponentKind::Other),
    ("VREPLY", ComponentKind::Other),
    ("X-LIC-UNKNOWN", ComponentKind::Other),
    ("X-LIC-MIME-PART", ComponentKind::Other),
    ("ANY", ComponentKind::Other),
    ("XROOT", ComponentKind::Other),
    ("VAVAILABILITY", ComponentKind::Other),
    ("AVAILABLE", ComponentKind::Other),
    ("VPOLL", ComponentKind::Other),
    ("VVOTER", ComponentKind::Other),
    ("VOTE", ComponentKind::Other),
    ("VPATCH", ComponentKind::Other),
    ("PATCH", ComponentKind::Other),
    ("PARTICIPANT", ComponentKind::Other),
    ("VLOCATION", ComponentKind::Other),
];

fn component_kind(name: Option<&[u8]>) -> ComponentKind {
    let Some(name) = name else {
        return ComponentKind::Other;
    };
    for (known, kind) in COMPONENT_NAMES
        .iter()
        .chain(&[("VRESOURCE", ComponentKind::Other)])
    {
        if name.len() >= known.len() && name[..known.len()].eq_ignore_ascii_case(known.as_bytes()) {
            return *kind;
        }
    }
    ComponentKind::Other
}

/// The type a value is read as (RFC 5545 section 3.3), as far as it matters for reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ValueKind {
    Binary,
    Boolean,
    CalAddress,
    Date,
    DateTime,
    Duration,
    Float,
    Integer,
    Period,
    Recur,
    Text,
    Uri,
    UtcOffset,
    Uid,
    XmlReference,
    X,
    /// Any other type (an enumeration, GEO, ATTACH, …): every non-empty value is read.
    Other,
    /// Named by a VALUE parameter but not a type: never valid.
    None,
}

fn value_kind_of_parameter(text: &[u8]) -> ValueKind {
    const NAMES: [(&str, ValueKind); 16] = [
        ("BINARY", ValueKind::Binary),
        ("BOOLEAN", ValueKind::Boolean),
        ("DATE", ValueKind::Date),
        ("DURATION", ValueKind::Duration),
        ("FLOAT", ValueKind::Float),
        ("INTEGER", ValueKind::Integer),
        ("PERIOD", ValueKind::Period),
        ("RECUR", ValueKind::Recur),
        ("TEXT", ValueKind::Text),
        ("URI", ValueKind::Uri),
        ("ERROR", ValueKind::None),
        ("DATE-TIME", ValueKind::DateTime),
        ("UTC-OFFSET", ValueKind::UtcOffset),
        ("CAL-ADDRESS", ValueKind::CalAddress),
        ("UID", ValueKind::Uid),
        ("XML-REFERENCE", ValueKind::XmlReference),
    ];
    NAMES
        .iter()
        .find(|(name, _)| text.eq_ignore_ascii_case(name.as_bytes()))
        .map(|(_, kind)| *kind)
        // Any other name is an extension type.
        .unwrap_or(ValueKind::X)
}

/// The properties this reader keeps; every other property is read and set aside.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyName {
    Uid,
    Summary,
    Status,
    DtStart,
    DtEnd,
    RRule,
    RDate,
    TzId,
    TzOffsetFrom,
    TzOffsetTo,
    Other,
}

/// What a known property is read as: its name, the type it has without a VALUE parameter, the
/// types a VALUE parameter may give it, and whether one line may carry several values.
struct PropertyKind {
    name: &'static str,
    kept: PropertyName,
    default: ValueKind,
    valid: &'static [ValueKind],
    multivalued: bool,
}

macro_rules! property {
    ($name:literal, $kept:ident, $default:ident, [$($valid:ident),*], $multi:literal) => {
        PropertyKind {
            name: $name,
            kept: PropertyName::$kept,
            default: ValueKind::$default,
            valid: &[$(ValueKind::$valid),*],
            multivalued: $multi,
        }
    };
}

/// Every property name calendar programs know (RFC 5545 and its extensions). A name that is
/// neither here nor an `X-` name is not read: its line counts as one that cannot be read.
const PROPERTIES: &[PropertyKind] = &[
    property!("ACKNOWLEDGED", Other, DateTime, [DateTime], false),
    property!("ACTION", Other, Other, [], false),
    property!("ALLOW-CONFLICT", Other, Text, [Text], false),
    property!("ATTACH", Other, Uri, [Uri, Binary], false),
    property!("ATTENDEE", Other, CalAddress, [CalAddress], false),
    property!("CALID", Other, Text, [Text], false),
    property!("CALMASTER", Other, Text, [Text], false),
    property!("CALSCALE", Other, Text, [Text], false),
    property!("CAP-VERSION", Other, Text, [Text], false),
    property!("CAR-LEVEL", Other, Other, [], false),
    property!("CARID", Other, Text, [Text], false),
    property!("CATEGORIES", Other, Text, [Text], true),
    property!("CLASS", Other, Other, [], false),
    property!("CMD", Other, Other, [], false),
    property!("COMMENT", Other, Text, [Text], false),
    property!("COMPLETED", Other, DateTime, [DateTime, Date], false),
    property!("COMPONENTS", Other, Text, [Text], false),
    property!("CONTACT", Other, Text, [Text], false),
    property!("CREATED", Other, DateTime, [DateTime], false),
    property!("CSID", Other, Uri, [Uri], false),
    property!("DATE-MAX", Other, DateTime, [DateTime], false),
    property!("DATE-MIN", Other, DateTime, [DateTime], false),
    property!("DECREED", Other, Text, [Text], false),
    property!("DEFAULT-CHARSET", Other, Text, [Text], false),
    property!("DEFAULT-LOCALE", Other, Text, [Text], false),
    property!("DEFAULT-TZID", Other, Text, [Text], false),
    property!("DEFAULT-VCARS", Other, Text, [Text], false),
    property!("DENY", Other, Text, [Text], false),
    property!("DESCRIPTION", Other, Text, [Text], false),
    property!("DTEND", DtEnd, DateTime, [DateTime, Date], false),
    property!("DTSTAMP", Other, DateTime, [DateTime], false),
    property!("DTSTART", DtStart, DateTime, [DateTime, Date], false),
    property!("DUE", Other, DateTime, [DateTime, Date], false),
    property!("DURATION", Other, Duration, [Duration], false),
    property!("EXDATE", Other, DateTime, [DateTime, Date], true),
    property!("EXPAND", Other, Integer, [Integer], false),
    property!("EXRULE", Other, Recur, [Recur], false),
    property!("FREEBUSY", Other, Period, [Period], true),
    property!("GEO", Other, Other, [Text], false),
    property!("GRANT", Other, Text, [Text], false),
    property!("ITIP-VERSION", Other, Text, [Text], false),
    property!("LAST-MODIFIED", Other, DateTime, [DateTime], false),
    property!("LOCATION", Other, Text, [Text], false),
    property!("MAX-COMPONENT-SIZE", Other, Integer, [Integer], false),
    property!("MAXDATE", Other, DateTime, [DateTime], false),
    property!("MAXRESULTS", Other, Integer, [Integer], false),
    property!("MAXRESULTSSIZE", Other, Integer, [Integer], false),
    property!("METHOD", Other, Other, [], false),
    property!("MINDATE", Other, DateTime, [DateTime], false),
    property!("MULTIPART", Other, Text, [Text], false),
    property!("ORGANIZER", Other, CalAddress, [CalAddress], false),
    property!("OWNER", Other, Text, [Text], false),
    property!("PERCENT-COMPLETE", Other, Integer, [Integer], false),
    property!("PERMISSION", Other, Text, [Text], false),
    property!("PRIORITY", Other, Integer, [Integer], false),
    property!("PRODID", Other, Text, [Text], false),
    property!("QUERY", Other, Other, [], false),
    property!("QUERY-LEVEL", Other, Other, [], false),
    property!("QUERYID", Other, Text, [Text], false),
    property!("QUERYNAME", Other, Text, [Text], false),
    property!("RDATE", RDate, DateTime, [DateTime, Date, Period], true),
    property!("RECUR-ACCEPTED", Other, Text, [Text], false),
    property!("RECUR-EXPAND", Other, Text, [Text], false),
    property!("RECUR-LIMIT", Other, Text, [Text], false),
    property!("RECURRENCE-ID", Other, DateTime, [DateTime, Date], false),
    property!("RELATED-TO", Other, Text, [Text, Uid, Uri], false),
    property!("RELCALID", Other, Text, [Text], false),
    property!("REPEAT", Other, Integer, [Integer], false),
    property!("REQUEST-STATUS", Other, Other, [], false),
    property!("RESOURCES", Other, Text, [Text], true),
    property!("RESTRICTION", Other, Other, [], false),
    property!("RRULE", RRule, Recur, [Recur], false),
    property!("SCOPE", Other, Text, [Text], false),
    property!("SEQUENCE", Other, Integer, [Integer], false),
    property!("STATUS", Status, Other, [], false),
    property!("STORES-EXPANDED", Other, Text, [Text], false),
    property!("SUMMARY", Summary, Text, [Text], false),
    property!("TARGET", Other, CalAddress, [CalAddress], false),
    property!("TRANSP", Other, Other, [], false),
    property!("TRIGGER", Other, Duration, [Duration, DateTime], false),
    property!("TZID", TzId, Text, [Text], false),
    property!("TZNAME", Other, Text, [Text], false),
    property!("TZOFFSETFROM", TzOffsetFrom, UtcOffset, [UtcOffset], false),
    property!("TZOFFSETTO", TzOffsetTo, UtcOffset, [UtcOffset], false),
    property!("TZURL", Other, Uri, [Uri], false),
    property!("UID", Uid, Text, [Text], false),
    property!("URL", Other, Uri, [Uri], false),
    property!("VERSION", Other, Text, [Text], false),
    property!("X", Other, X, [X], true),
    property!("X-LIC-CLASS", Other, Other, [], false),
    property!("X-LIC-CLUSTERCOUNT", Other, Other, [], false),
    property!("X-LIC-ERROR", Other, Text, [Text], false),
    property!("X-LIC-MIMECHARSET", Other, Other, [], false),
    property!("X-LIC-MIMECID", Other, Other, [], false),
    property!("X-LIC-MIMECONTENTTYPE", Other, Other, [], false),
    property!("X-LIC-MIMEENCODING", Other, Other, [], false),
    property!("X-LIC-MIMEFILENAME", Other, Other, [], false),
    property!("X-LIC-MIMEOPTINFO", Other, Other, [], false),
    property!("BUSYTYPE", Other, Other, [], false),
    property!("ACCEPT-RESPONSE", Other, Text, [Text], true),
    property!("POLL-ITEM-ID", Other, Integer, [Integer], false),
    property!("POLL-MODE", Other, Other, [], false),
    property!("POLL-PROPERTIES", Other, Text, [Text], true),
    property!("POLL-WINNER", Other, Integer, [Integer], false),
    property!("VOTER", Other, CalAddress, [CalAddress], false),
    property!("TZID-ALIAS-OF", Other, Text, [Text], false),
    property!("TZUNTIL", Other, DateTime, [DateTime], false),
    property!("POLL-COMPLETION", Other, Other, [], false),
    property!("REPLY-URL", Other, Uri, [Uri], false),
    property!("RESPONSE", Other, Integer, [Integer], false),
    property!("ESTIMATED-DURATION", Other, Duration, [Duration], false),
    property!("TASK-MODE", Other, Other, [], false),
    property!("NAME", Other, Text, [Text], false),
    property!("REFRESH-INTERVAL", Other, Duration, [Duration], false),
    property!("SOURCE", Other, Uri, [Uri], false),
    property!("COLOR", Other, Other, [], false),
    property!("IMAGE", Other, Uri, [Uri, Binary], false),
    property!("CONFERENCE", Other, Uri, [Uri], false),
    property!("PATCH-VERSION", Other, Text, [Text], false),
    property!("PATCH-ORDER", Other, Integer, [Integer], false),
    property!("PATCH-TARGET", Other, Text, [Text], false),
    property!("PATCH-DELETE", Other, Text, [Text], false),
    property!("PATCH-PARAMETER", Other, Text, [Text], false),
    property!("PROXIMITY", Other, Other, [], false),
    property!("LOCATION-TYPE", Other, Text, [Text], true),
    property!("PARTICIPANT-TYPE", Other, Other, [], false),
    property!("RESOURCE-TYPE", Other, Other, [], false),
    property!("CALENDAR-ADDRESS", Other, CalAddress, [CalAddress], false),
    property!("STYLED-DESCRIPTION", Other, Text, [Text], false),
    property!("STRUCTURED-DATA", Other, Uri, [Uri, Binary], false),
    property!("CONCEPT", Other, Uri, [Uri], false),
    property!("LINK", Other, Uid, [Uid, Uri, XmlReference], false),
    property!("REFID", Other, Text, [Text], false),
];

/// The X-property kind, used for every `X-` name.
const X_PROPERTY: PropertyKind = property!("X", Other, X, [X], true);

/// A value as kept.
#[derive(Clone, Debug)]
pub enum Value {
    Text(Vec<u8>),
    Status(Status),
    Time(IcalTime),
    Recur(Box<Recur>),
    Offset(i32),
    /// A PERIOD (only RDATE keeps one).
    Period,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Cancelled,
    Tentative,
    Other,
}

#[derive(Clone, Debug)]
pub struct Property {
    pub name: PropertyName,
    /// The first TZID parameter's value.
    pub tzid: Option<Vec<u8>>,
    pub value: Value,
}

#[derive(Clone, Debug)]
pub struct Component {
    pub kind: ComponentKind,
    pub properties: Vec<Property>,
    pub children: Vec<usize>,
}

impl Component {
    pub fn first(&self, name: PropertyName) -> Option<&Property> {
        self.properties
            .iter()
            .find(|property| property.name == name)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Success,
    Error,
    Other,
}

pub struct Parsed {
    pub components: Vec<Component>,
    /// The components that closed at the top level, in order.
    pub roots: Vec<usize>,
}

struct Parser {
    components: Vec<Component>,
    stack: Vec<usize>,
    level: i64,
    state: State,
}

/// The position of the next `wanted` byte at or after `from` that is not the first byte
/// searched, not escaped by a backslash and (when `quotes`) not inside double quotes.
fn next_char(line: &[u8], from: usize, wanted: u8, quotes: bool) -> Option<usize> {
    let mut in_quotes = false;
    let mut previous = 0u8;
    let mut at = from;
    let mut searched = 0;
    while at < line.len() && searched < SEARCH_LIMIT {
        searched += 1;
        let byte = line[at];
        if previous != 0 && previous != b'\\' {
            if quotes && byte == b'"' {
                in_quotes = !in_quotes;
            } else if !in_quotes && byte == wanted {
                return Some(at);
            }
        }
        previous = byte;
        at += 1;
    }
    None
}

fn is_wide_space(byte: u8) -> bool {
    is_space(byte)
}

/// `line[start..end]` without trailing white space.
fn segment(line: &[u8], start: usize, end: usize) -> Vec<u8> {
    let mut out = line[start..end.max(start)].to_vec();
    while out
        .last()
        .is_some_and(|&byte| byte == 0 || is_wide_space(byte))
    {
        out.pop();
    }
    out
}

/// White space removed from both ends.
fn trim(text: &mut Vec<u8>) {
    while text.last().is_some_and(|&byte| is_space(byte)) {
        text.pop();
    }
    let leading = text.iter().take_while(|&&byte| is_space(byte)).count();
    text.drain(..leading);
}

/// RFC 6868 decoding of a parameter value: `^n` is a newline, `^^` a caret, `^'` a double quote.
fn decode_parameter(text: &mut Vec<u8>) {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at] == b'^' {
            match text.get(at + 1) {
                Some(b'n') => {
                    out.push(b'\n');
                    at += 2;
                    continue;
                }
                Some(b'^') => {
                    out.push(b'^');
                    at += 2;
                    continue;
                }
                Some(b'\'') => {
                    out.push(b'"');
                    at += 2;
                    continue;
                }
                _ => {}
            }
        }
        out.push(text[at]);
        at += 1;
    }
    *text = out;
}

/// Parameters whose value is a list (their quotes are kept as written).
fn parameter_is_multivalued(name: &[u8]) -> bool {
    [
        "DELEGATED-FROM",
        "DELEGATED-TO",
        "DISPLAY",
        "FEATURE",
        "MEMBER",
    ]
    .iter()
    .any(|known| name.eq_ignore_ascii_case(known.as_bytes()))
}

/// A parameter (`NAME=value`, the value perhaps quoted) read the usual way. `None` when there is
/// no `=`, the closing quote is missing, or the name or value is long (then `param_long` reads it).
fn param_short(text: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let equals = next_char(text, 0, b'=', true)?;
    if equals >= SHORT_LIMIT {
        return None;
    }
    let name = text[..equals].to_vec();
    let multivalued = parameter_is_multivalued(&name);
    let mut start = equals + 1;
    let value_end = if text.get(start) == Some(&b'"') && !multivalued {
        start += 1;
        if text.get(start) == Some(&b'"') {
            start
        } else {
            next_char(text, start, b'"', false)?
        }
    } else {
        text.len()
    };
    if value_end - start >= SHORT_LIMIT {
        return None;
    }
    let mut value = text[start..value_end].to_vec();
    if !multivalued {
        decode_parameter(&mut value);
    }
    Some((name, value))
}

/// A parameter read the second way, for long names and values: both lose trailing white space.
fn param_long(text: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    let equals = next_char(text, 0, b'=', true)?;
    let name = segment(text, 0, equals);
    let multivalued = parameter_is_multivalued(&name);
    let start = equals + 1;
    let mut value = if text.get(start) == Some(&b'"') && !multivalued {
        let inner = start + 1;
        let close = if text.get(inner) == Some(&b'"') {
            inner
        } else {
            next_char(text, inner, b'"', false)?
        };
        segment(text, inner, close)
    } else {
        segment(text, start, text.len())
    };
    if !multivalued {
        decode_parameter(&mut value);
    }
    Some((name, value))
}

fn read_parameter(text: &[u8]) -> Option<(Vec<u8>, Vec<u8>)> {
    param_short(text).or_else(|| param_long(text))
}

/// The next parameter of a line from `from`: the text up to the next `;` before the value's `:`.
fn next_parameter(line: &[u8], from: usize) -> Option<(Vec<u8>, usize)> {
    let colon = next_char(line, from, b':', true);
    let mut next = next_char(line, from, b';', true);
    // Past the colon (or with no colon at all) the parameter ends at the colon.
    let past = match (next, colon) {
        (None, _) => true,
        (Some(_), None) => true,
        (Some(semicolon), Some(colon)) => semicolon > colon,
    };
    if past {
        next = colon;
    }
    let next = next?;
    Some((segment(line, from, next), next + 1))
}

/// The next value of a line that may carry several, separated by commas not escaped by a
/// backslash and not inside quotes.
fn next_value(line: &[u8], from: usize, ignore_commas: bool) -> (Option<Vec<u8>>, usize) {
    let rest = &line[from..];
    let quoted = rest.first() == Some(&b'"') && rest.last() == Some(&b'"');
    let mut found = None;
    if !quoted {
        let mut search = from;
        loop {
            let next = next_char(line, search, b',', true);
            if ignore_commas {
                match next {
                    Some(at) => {
                        search = at + 1;
                        continue;
                    }
                    None => break,
                }
            }
            match next {
                Some(at) if line[at - 1] == b'\\' || (at >= 3 && line[at - 3] == b'\\') => {
                    search = at + 1;
                }
                other => {
                    found = other;
                    break;
                }
            }
        }
    }
    let (end, after) = match found {
        None => (line.len(), line.len()),
        Some(at) => (at, at + 1),
    };
    if end == from {
        return (None, after);
    }
    (Some(segment(line, from, end)), after)
}

/// TEXT unescaping (RFC 5545 section 3.3.11): `\n` or `\N` is a newline, `\;`, `\,` and `\\` are
/// themselves; calendar programs also read `\t`, `\r`, `\b`, `\f` and `\"`, and any other escaped
/// byte as a space.
fn unescape_text(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        if text[at] == b'\\' {
            at += 1;
            let Some(&byte) = text.get(at) else {
                break;
            };
            out.push(match byte {
                b'n' | b'N' => b'\n',
                b't' | b'T' => b'\t',
                b'r' | b'R' => b'\r',
                b'b' | b'B' => b'\x08',
                b'f' | b'F' => b'\x0c',
                b';' | b',' | b'"' | b'\\' => byte,
                _ => b' ',
            });
        } else {
            out.push(text[at]);
        }
        at += 1;
    }
    out
}

/// Reads one value of a property. `None` when it cannot be read as its type.
fn read_value(name: PropertyName, kind: ValueKind, text: &[u8]) -> Option<Value> {
    match kind {
        ValueKind::Date | ValueKind::DateTime => parse_time(text).map(Value::Time),
        ValueKind::Recur => parse_recur(text).map(|recur| Value::Recur(Box::new(recur))),
        ValueKind::UtcOffset => Some(Value::Offset(parse_utc_offset(text))),
        ValueKind::Boolean => (text == b"TRUE" || text == b"FALSE").then_some(Value::Period),
        ValueKind::Period => Some(Value::Period),
        ValueKind::None => None,
        ValueKind::Text | ValueKind::Uid | ValueKind::X => Some(Value::Text(unescape_text(text))),
        ValueKind::Other if name == PropertyName::Status => {
            let mut at = 0;
            while text.get(at) == Some(&b' ') {
                at += 1;
            }
            let word = &text[at..];
            Some(Value::Status(if word.eq_ignore_ascii_case(b"CANCELLED") {
                Status::Cancelled
            } else if word.eq_ignore_ascii_case(b"TENTATIVE") {
                Status::Tentative
            } else {
                Status::Other
            }))
        }
        _ => Some(Value::Text(text.to_vec())),
    }
}

fn lookup_property(name: &[u8]) -> Option<&'static PropertyKind> {
    if let Some(kind) = PROPERTIES
        .iter()
        .find(|kind| name.eq_ignore_ascii_case(kind.name.as_bytes()))
    {
        return Some(kind);
    }
    if name.len() >= 2 && name[..2].eq_ignore_ascii_case(b"X-") {
        return Some(&X_PROPERTY);
    }
    None
}

impl Parser {
    fn top(&self) -> Option<usize> {
        self.stack.last().copied()
    }

    fn add_child(&mut self, parent: usize, child: usize) {
        self.components[parent].children.push(child);
    }

    /// Reads one unfolded line. Returns a component that closed at the top level.
    fn add_line(&mut self, line: &[u8]) -> Option<usize> {
        if line
            .iter()
            .all(|&byte| matches!(byte, b' ' | b'\n' | b'\t'))
        {
            return None;
        }
        let colon = next_char(line, 0, b':', true);
        let semicolon = next_char(line, 0, b';', true);
        let (name, mut end) = match (semicolon, colon) {
            (None, None) => {
                self.state = State::Error;
                return None;
            }
            (semicolon, Some(colon)) if semicolon.is_none_or(|semicolon| semicolon > colon) => {
                (segment(line, 0, colon), colon + 1)
            }
            (Some(semicolon), _) => (segment(line, 0, semicolon), semicolon + 1),
            (None, Some(_)) => unreachable!(),
        };
        if name.is_empty() {
            self.state = State::Error;
            return None;
        }

        if name.eq_ignore_ascii_case(b"BEGIN") {
            self.level += 1;
            let (value, _) = next_value(line, end, false);
            let kind = component_kind(value.as_deref());
            self.components.push(Component {
                kind,
                properties: Vec::new(),
                children: Vec::new(),
            });
            self.stack.push(self.components.len() - 1);
            self.state = State::Other;
            return None;
        }
        if name.eq_ignore_ascii_case(b"END") {
            self.level -= 1;
            let closed = self.stack.pop();
            if let (Some(closed), Some(parent)) = (closed, self.top()) {
                self.add_child(parent, closed);
            }
            if self.level < 0 {
                self.state = State::Error;
                self.level = 0;
                return None;
            }
            if self.level == 0 {
                self.state = State::Success;
                return closed;
            }
            self.state = State::Other;
            return None;
        }

        let Some(tail) = self.top() else {
            self.state = State::Error;
            return None;
        };
        let Some(kind) = lookup_property(&name) else {
            // A name that is neither known nor an X- name.
            self.state = State::Error;
            return None;
        };
        let is_x = std::ptr::eq(kind, &X_PROPERTY);
        let mut value_kind = kind.default;
        let mut tzid: Option<Vec<u8>> = None;

        // Parameters.
        let mut count = 0;
        while count < PARAMETER_LIMIT {
            if line[end - 1] == b':' {
                break;
            }
            let Some((mut text, after)) = next_parameter(line, end) else {
                break;
            };
            end = after;
            trim(&mut text);
            let Some((parameter_name, mut parameter_value)) = read_parameter(&text) else {
                // A parameter without a name ends the parameters.
                break;
            };
            if parameter_name.eq_ignore_ascii_case(b"TZID") && line[end - 1] != b';' {
                // TZID=GMT+05:30:20120904T020000 means the zone `GMT+05:30`: the value runs to
                // the next semicolon or the last colon.
                let mut last_colon = None;
                let mut search = end;
                while let Some(at) = next_char(line, search, b':', true) {
                    last_colon = Some(at);
                    search = at;
                    // `next_char` never matches the byte it starts on, so this moves on.
                }
                let next_semicolon = next_char(line, end, b';', true);
                if let (Some(colon), Some(semicolon)) = (last_colon, next_semicolon) {
                    if semicolon < colon {
                        last_colon = Some(semicolon);
                    }
                }
                if let Some(colon) = last_colon {
                    if colon + 1 < line.len() {
                        let start = parameter_name.len() + 2;
                        end = colon + 1;
                        text = segment(line, start.min(colon), colon);
                    }
                }
                match read_parameter(&text) {
                    Some((_, value)) => parameter_value = value,
                    None => {
                        // The value cannot be read: the parameter is set aside.
                        self.state = State::Error;
                        continue;
                    }
                }
                if tzid.is_none() {
                    tzid = Some(parameter_value);
                }
                count += 1;
                continue;
            }
            if parameter_name.eq_ignore_ascii_case(b"VALUE") {
                let named = value_kind_of_parameter(&parameter_value);
                let valid = named != ValueKind::None && (is_x || kind.valid.contains(&named));
                if !valid {
                    value_kind = kind.default;
                    self.state = State::Error;
                    count += 1;
                    continue;
                }
                value_kind = named;
            } else if parameter_name.eq_ignore_ascii_case(b"TZID") && tzid.is_none() {
                tzid = Some(parameter_value);
            }
            count += 1;
        }

        // Values.
        let multivalued = kind.multivalued
            && matches!(
                value_kind,
                ValueKind::Date
                    | ValueKind::DateTime
                    | ValueKind::Duration
                    | ValueKind::Float
                    | ValueKind::Integer
                    | ValueKind::Period
                    | ValueKind::Text
                    | ValueKind::X
            );
        let mut values = 0;
        let mut kept: Vec<Property> = Vec::new();
        while values < VALUE_LIMIT {
            let (text, after) = if multivalued {
                next_value(line, end, value_kind == ValueKind::X)
            } else if end < line.len() {
                (Some(segment(line, end, line.len())), line.len())
            } else {
                (None, end)
            };
            end = after;
            let Some(mut text) = text else {
                if values == 0 {
                    // No value: the property is dropped.
                    self.state = State::Error;
                    self.components[tail].properties.extend(kept);
                    return None;
                }
                break;
            };
            trim(&mut text);
            match read_value(kind.kept, value_kind, &text) {
                Some(value) => {
                    values += 1;
                    if kind.kept != PropertyName::Other {
                        kept.push(Property {
                            name: kind.kept,
                            tzid: tzid.clone(),
                            value,
                        });
                    }
                }
                None => {
                    // The value cannot be read as its type: this property is dropped (values
                    // already read from the same line stay).
                    self.state = State::Error;
                    self.components[tail].properties.extend(kept);
                    return None;
                }
            }
        }
        self.components[tail].properties.extend(kept);
        self.state = State::Other;
        None
    }
}

/// Reads a calendar's text into components.
pub fn parse(input: &[u8]) -> Parsed {
    let mut parser = Parser {
        components: Vec::new(),
        stack: Vec::new(),
        level: 0,
        state: State::Success,
    };
    let mut roots = Vec::new();
    let mut failures = 0;
    for line in crate::lines::unfolded(input) {
        match parser.add_line(&line) {
            Some(component) => roots.push(component),
            None => {
                if parser.state == State::Error {
                    failures += 1;
                }
            }
        }
        if failures >= FAILURE_LIMIT {
            break;
        }
    }
    Parsed {
        components: parser.components,
        roots,
    }
}
