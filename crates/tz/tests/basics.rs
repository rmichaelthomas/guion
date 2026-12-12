use guion_tz::{zone, zone_for_tzid, Resolution, TZDB_VERSION};

#[test]
fn los_angeles_2026() {
    assert_eq!(TZDB_VERSION, "2026c");
    let la = zone("America/Los_Angeles").unwrap();
    assert_eq!(
        la.resolve_local(2026, 3, 8, 1, 30, 0),
        Resolution::Exact(1772962200)
    );
    assert_eq!(la.resolve_local(2026, 3, 8, 2, 30, 0), Resolution::Gap);
    assert_eq!(
        la.resolve_local(2026, 11, 1, 1, 30, 0),
        Resolution::Fold(1793521800, 1793525400)
    );
    assert_eq!(la.offset_at(0), -28800);
    assert_eq!(la.offset_at(16752042000 - 1), -25200);
    assert_eq!(la.offset_at(16752042000), -28800);
    assert!(zone("america/los_angeles").is_none());
    assert_eq!(
        zone_for_tzid("/citadel.org/20190914_1/America/Los_Angeles"),
        Some(la)
    );
    assert_eq!(
        zone_for_tzid("/freeassociation.sourceforge.net/Tzfile/America/Los_Angeles"),
        Some(la)
    );
    assert!(zone_for_tzid("/mozilla.org/20050126_1/America/Los_Angeles").is_none());
    assert_eq!(guion_tz::names().count(), 598);
}
