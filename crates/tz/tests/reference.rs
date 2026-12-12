//! Guion's tables against the reference: `tests/reference/zic-2026c.jsonl.zst` holds, for every
//! name, the offset at the start of year 1 and every change of offset before 2584 that tzcode
//! 2026c's own `zic` and `zdump` give (written by `cargo xtask tz-data reference`, which the
//! verification script reruns and compares).

use guion_tz::{days_from_civil, zone};

fn numbers(text: &str) -> Vec<i64> {
    let mut out = Vec::new();
    let mut current = String::new();
    for ch in text.chars() {
        if ch == '-' || ch.is_ascii_digit() {
            current.push(ch);
        } else if !current.is_empty() {
            out.push(current.parse().unwrap());
            current.clear();
        }
    }
    if !current.is_empty() {
        out.push(current.parse().unwrap());
    }
    out
}

#[test]
fn every_name_matches_reference_zic_from_year_1_to_2583() {
    let compressed = std::fs::read(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/reference/zic-2026c.jsonl.zst"
    ))
    .unwrap();
    let text = guion_vm_core::compress::zstd_decompress(&compressed, 1 << 28).unwrap();
    let text = String::from_utf8(text).unwrap();
    let low = days_from_civil(1, 1, 1) * 86_400;
    let high = days_from_civil(2584, 1, 1) * 86_400;
    let mut checked = 0;
    let mut failures = Vec::new();
    for line in text.lines() {
        let name = line
            .split("\"zone\":\"")
            .nth(1)
            .and_then(|rest| rest.split('"').next())
            .unwrap();
        let rest = line.split("\"initial\":").nth(1).unwrap();
        let values = numbers(rest);
        let initial = values[0];
        let expected: Vec<(i64, i32)> = values[1..]
            .chunks(2)
            .map(|pair| (pair[0], pair[1] as i32))
            .collect();
        let Some(found) = zone(name) else {
            failures.push(format!("{name}: unknown"));
            continue;
        };
        if i64::from(found.offset_at(low)) != initial {
            failures.push(format!(
                "{name}: offset at year 1 is {}, reference {initial}",
                found.offset_at(low)
            ));
        }
        let actual = found.changes_between(low, high);
        if actual != expected {
            let at = actual
                .iter()
                .zip(expected.iter())
                .position(|(a, e)| a != e)
                .unwrap_or(actual.len().min(expected.len()));
            failures.push(format!(
                "{name}: change {at} is {:?}, reference {:?} ({} vs {} changes)",
                actual.get(at),
                expected.get(at),
                actual.len(),
                expected.len()
            ));
        }
        checked += 1;
    }
    assert_eq!(checked, 598);
    assert_eq!(guion_tz::names().count(), checked);
    assert!(
        failures.is_empty(),
        "{} names differ:\n{}",
        failures.len(),
        failures.join("\n")
    );
}
