//! Shortest round-trip text for a finite `f64`, laid out the way JSON numbers are written here:
//! plain decimal notation for exponents from -5 to 15 (always with a fraction digit, so `1.0`),
//! otherwise scientific notation with an explicit exponent sign (`1.5e+30`, `1e-7`).

use std::fmt::Write;

/// Appends the text of `value`, which must be finite.
pub(crate) fn write_f64(out: &mut String, value: f64) {
    debug_assert!(value.is_finite());
    if value.is_sign_negative() {
        out.push('-');
    }
    let magnitude = value.abs();
    if magnitude == 0.0 {
        out.push_str("0.0");
        return;
    }
    // `{:e}` writes the shortest digits that read back as the same value: `d.ddde-7`.
    let mut scientific = String::with_capacity(32);
    let _ = write!(scientific, "{magnitude:e}");
    // Of two equally short candidates the shortest-digits routine takes the larger when the value
    // lies exactly halfway; the exact conversion rounds half to even. A tie needs 16 or more
    // digits, so only those are checked.
    let digit_count = scientific
        .bytes()
        .take_while(|byte| *byte != b'e')
        .filter(u8::is_ascii_digit)
        .count();
    if digit_count >= 16 {
        let mut exact = String::with_capacity(32);
        let _ = write!(exact, "{:.*e}", digit_count - 1, magnitude);
        if exact.parse::<f64>().ok() == Some(magnitude) {
            scientific = exact;
        }
    }
    let (mantissa, exponent) = scientific
        .split_once('e')
        .expect("scientific notation has an exponent");
    let exponent: i32 = exponent.parse().expect("the exponent is a number");
    let mut digits = [0u8; 20];
    let mut count = 0;
    for byte in mantissa.bytes() {
        if byte != b'.' {
            digits[count] = byte;
            count += 1;
        }
    }
    let digits = std::str::from_utf8(&digits[..count]).expect("digits are ASCII");
    if (-5..=15).contains(&exponent) {
        if count as i32 - 1 <= exponent {
            out.push_str(digits);
            for _ in 0..(exponent + 1 - count as i32) {
                out.push('0');
            }
            out.push_str(".0");
        } else if exponent >= 0 {
            let split = exponent as usize + 1;
            out.push_str(&digits[..split]);
            out.push('.');
            out.push_str(&digits[split..]);
        } else {
            out.push_str("0.");
            for _ in 0..(-exponent - 1) {
                out.push('0');
            }
            out.push_str(digits);
        }
    } else {
        out.push_str(&digits[..1]);
        if count > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if exponent < 0 { '-' } else { '+' });
        let _ = write!(out, "{}", exponent.unsigned_abs());
    }
}

pub(crate) fn f64_text(value: f64) -> String {
    let mut out = String::with_capacity(24);
    write_f64(&mut out, value);
    out
}
