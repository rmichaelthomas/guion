use guion_ical::{parse, When};
use std::time::{Duration, Instant};

fn calendar(body: &str) -> String {
    format!("BEGIN:VCALENDAR\r\nVERSION:2.0\r\nPRODID:-//test//EN\r\n{body}END:VCALENDAR\r\n")
}

fn timed(when: &When) -> &guion_ical::Timed {
    match when {
        When::Time(timed) => timed,
        When::Date { .. } => panic!("expected a timed value, got {when:?}"),
    }
}

#[test]
fn named_zone_exact_gap_and_fold() {
    let text = calendar(
        "BEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=America/Los_Angeles:20260704T120000\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:b\r\nDTSTART;TZID=America/Los_Angeles:20260308T023000\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:c\r\nDTSTART;TZID=America/Los_Angeles:20261101T013000\r\nEND:VEVENT\r\n",
    );
    let events = parse(&text).unwrap();
    assert_eq!(timed(&events[0].start).instants, vec![1_783_191_600]);
    assert!(timed(&events[1].start).instants.is_empty());
    assert_eq!(
        timed(&events[2].start).instants,
        vec![1_793_521_800, 1_793_525_400]
    );
    assert_eq!(timed(&events[0].start).timezone, "America/Los_Angeles");
}

#[test]
fn embedded_vtimezone_comes_first_and_follows_its_rules() {
    // A zone named like an IANA zone but with other rules: the calendar's own wins.
    let text = calendar(
        "BEGIN:VTIMEZONE\r\nTZID:Europe/Paris\r\n\
         BEGIN:STANDARD\r\nDTSTART:19701101T020000\r\nTZOFFSETFROM:-0400\r\nTZOFFSETTO:-0500\r\n\
         RRULE:FREQ=YEARLY;BYMONTH=11;BYDAY=1SU\r\nEND:STANDARD\r\n\
         BEGIN:DAYLIGHT\r\nDTSTART:19700308T020000\r\nTZOFFSETFROM:-0500\r\nTZOFFSETTO:-0400\r\n\
         RRULE:FREQ=YEARLY;BYMONTH=3;BYDAY=2SU\r\nEND:DAYLIGHT\r\nEND:VTIMEZONE\r\n\
         BEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=Europe/Paris:20260704T120000\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:b\r\nDTSTART;TZID=Europe/Paris:20260308T023000\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:c\r\nDTSTART;TZID=Europe/Paris:20261101T013000\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:d\r\nDTSTART;TZID=Europe/Paris:25500704T120000\r\nEND:VEVENT\r\n",
    );
    let events = parse(&text).unwrap();
    // New York's rules: 12:00 EDT is 16:00 UTC.
    assert_eq!(timed(&events[0].start).instants, vec![1_783_180_800]);
    assert!(timed(&events[1].start).instants.is_empty());
    assert_eq!(timed(&events[2].start).instants.len(), 2);
    // A rule with neither COUNT nor UNTIL goes on (RFC 5545 section 3.3.10), here 580 years on.
    let d = timed(&events[3].start);
    let naive = (guion_tz::days_from_civil(2550, 7, 4) * 86_400) + 12 * 3600;
    assert_eq!(d.instants, vec![naive + 4 * 3600]);
}

#[test]
fn prefixed_names_and_the_google_tzid_form() {
    let text = calendar(
        "BEGIN:VEVENT\r\nUID:a\r\nDTSTART;TZID=/freeassociation.sourceforge.net/Tzfile/Europe/Berlin:20260115T120000\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:b\r\nDTSTART;TZID=/citadel.org/20190914_1/Asia/Tokyo:20260115T120000\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:c\r\nDTSTART;TZID=Etc/GMT-5:20260115T120000\r\nEND:VEVENT\r\n\
         BEGIN:VTIMEZONE\r\nTZID:GMT+05:30\r\nBEGIN:STANDARD\r\nDTSTART:19700101T000000\r\n\
         TZOFFSETFROM:+0530\r\nTZOFFSETTO:+0530\r\nEND:STANDARD\r\nEND:VTIMEZONE\r\n\
         BEGIN:VEVENT\r\nUID:d\r\nDTSTART;TZID=GMT+05:30:20120904T020000\r\nEND:VEVENT\r\n\
         BEGIN:VEVENT\r\nUID:e\r\nDTSTART;TZID=GMT+05:30;VALUE=DATE-TIME:20120904T020000\r\nEND:VEVENT\r\n",
    );
    let events = parse(&text).unwrap();
    // The TZID runs on to the last colon (or the next semicolon): `GMT+05:30`.
    for event in &events[3..] {
        let d = timed(&event.start);
        assert_eq!(d.timezone, "GMT+05:30");
        assert_eq!(d.instants, vec![1_346_724_000 - 19_800]);
    }
    assert_eq!(timed(&events[0].start).instants, vec![1_768_474_800]);
    assert_eq!(timed(&events[1].start).instants, vec![1_768_446_000]);
    assert_eq!(timed(&events[2].start).instants, vec![1_768_460_400]);
}

#[test]
fn error_codes() {
    let one = |event: &str| {
        parse(&calendar(&format!("BEGIN:VEVENT\r\n{event}END:VEVENT\r\n")))
            .unwrap_err()
            .code
    };
    assert_eq!(one("DTSTART:20260101T000000Z\r\n"), "E_ICAL_UID");
    assert_eq!(one("UID:x\r\n"), "E_ICAL_EVENT");
    assert_eq!(
        one("UID:x\r\nDTSTART:20260101T000000\r\n"),
        "E_ICAL_FLOATING"
    );
    assert_eq!(
        one("UID:x\r\nDTSTART;TZID=Nowhere/Else:20260101T000000\r\n"),
        "E_ICAL_TZID"
    );
    assert_eq!(one("UID:x\r\nDTSTART:20260101T250000Z\r\n"), "E_ICAL_DATE");
    assert_eq!(
        one("UID:x\r\nDTSTART:20260101T100000Z\r\nDTEND:20260101T090000Z\r\n"),
        "E_ICAL_RANGE"
    );
    assert_eq!(
        one("UID:x\r\nDTSTART;VALUE=DATE:20260101\r\nDTEND:20260102T000000Z\r\n"),
        "E_ICAL_DATE"
    );
    // RFC 5545 section 3.3.4: a DATE must name a day the month has.
    assert_eq!(
        one("UID:x\r\nDTSTART;VALUE=DATE:20260230\r\n"),
        "E_ICAL_DATE"
    );
    assert_eq!(
        one("UID:x\r\nDTSTART;VALUE=DATE:20260000\r\n"),
        "E_ICAL_DATE"
    );
    assert_eq!(
        parse("BEGIN:VEVENT\r\nEND:VEVENT\r\n").unwrap_err().code,
        "E_ICAL_PARSE"
    );
    assert_eq!(parse("not a calendar").unwrap_err().code, "E_ICAL_PARSE");
    assert_eq!(
        parse(&calendar("").replace("VERSION", "VER\0SION"))
            .unwrap_err()
            .code,
        "E_ICAL_PARSE"
    );
}

#[test]
fn values_read_as_calendar_programs_read_them() {
    let text = calendar(
        "BEGIN:VEVENT\r\nUID:a\r\nSUMMARY:One\\, two\\; three\\\\ four\\nfive\r\n \
         folded\r\nSTATUS:cancelled\r\nDTSTART;VALUE=DATE:20260101\r\n\
         RRULE:BYDAY=FR,-1MO,SU;FREQ=MONTHLY;INTERVAL=2;COUNT=4;WKST=SU\r\nEND:VEVENT\r\n",
    );
    let events = parse(&text).unwrap();
    let event = &events[0];
    assert_eq!(event.summary, "One, two; three\\ four\nfivefolded");
    assert_eq!(event.status, "CANCELLED");
    assert!(event.all_day);
    assert_eq!(
        event.start,
        When::Date {
            year: 2026,
            month: 1,
            day: 1
        }
    );
    assert_eq!(event.end, event.start);
    assert_eq!(
        event.recurrence_rule.as_deref(),
        Some("FREQ=MONTHLY;INTERVAL=2;WKST=SU;BYDAY=SU,-1MO,FR;COUNT=4")
    );
}

fn timed_run(text: &str) -> Duration {
    let started = Instant::now();
    let _ = parse(text);
    let took = started.elapsed();
    eprintln!("{} bytes: {took:?}", text.len());
    took
}

#[test]
fn hostile_inputs_finish_quickly() {
    // Lines ended by CR alone, near the size limit.
    let mut cr_only = String::from("BEGIN:VCALENDAR\rVERSION:2.0\r");
    while cr_only.len() < 15 * 1024 * 1024 {
        cr_only.push_str("X-PAD:xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\r");
    }
    cr_only.push_str("END:VCALENDAR\r");
    assert!(timed_run(&cr_only) < Duration::from_secs(5));

    // Many zones of their own, each with a monthly rule from the year 1 and an event in 2582.
    let mut zones = String::new();
    let mut index = 0;
    while zones.len() < 15 * 1024 * 1024 {
        zones.push_str(&format!(
            "BEGIN:VTIMEZONE\r\nTZID:Z{index}\r\nBEGIN:STANDARD\r\nDTSTART:00010101T000000\r\n\
             TZOFFSETFROM:+0100\r\nTZOFFSETTO:+0000\r\nRRULE:FREQ=MONTHLY;BYDAY=1SU\r\nEND:STANDARD\r\n\
             END:VTIMEZONE\r\nBEGIN:VEVENT\r\nUID:e{index}\r\nDTSTART;TZID=Z{index}:25821231T120000\r\nEND:VEVENT\r\n"
        ));
        index += 1;
    }
    let text = calendar(&zones);
    let started = Instant::now();
    let outcome = parse(&text);
    let took = started.elapsed();
    assert!(took < Duration::from_secs(5), "{took:?}");
    assert_eq!(outcome.unwrap_err().code, "E_ICAL_LIMIT");

    // One very long line with many separators, and deep nesting.
    let long = calendar(&format!(
        "X-LONG;{}:{}\r\n",
        "A=\";:,\";".repeat(50_000),
        ",:;".repeat(200_000)
    ));
    assert!(timed_run(&long) < Duration::from_secs(5));
    let deep = calendar(&"BEGIN:VEVENT\r\n".repeat(200_000));
    assert!(timed_run(&deep) < Duration::from_secs(5));
}
