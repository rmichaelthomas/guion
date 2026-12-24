//! Domain-to-ASCII: UTS #46 ToASCII as the URL Standard calls it (CheckHyphens false, CheckBidi
//! true, CheckJoiners true, UseSTD3ASCIIRules false, Transitional_Processing false,
//! VerifyDnsLength false, IgnoreInvalidPunycode false), and Punycode (RFC 3492).

use crate::{host, ParseError};
use guion_unicode::idna::{joining_type, status, JoiningType, Status};
use guion_unicode::normalize::{is_normalized, normalize, Form};
use guion_unicode::props::{bidi_class, combining_class, general_category};

/// The longest label Punycode is run on. Punycode takes time in the square of a label's length,
/// and a DNS label is at most 63 bytes.
const MAX_LABEL: usize = 4096;

/// The ASCII form of the domain name `input`, lowercased, with each non-ASCII label as `xn--`.
pub fn domain_to_ascii(input: &str) -> Result<String, ParseError> {
    // The URL Standard takes an ASCII domain as it is, `xn--` labels included.
    let ascii = if input.is_ascii() {
        input.to_ascii_lowercase()
    } else {
        process(input).ok_or(ParseError::InvalidDomain)?
    };
    host::check_domain(&ascii)?;
    Ok(ascii)
}

fn process(input: &str) -> Option<String> {
    let mut mapped = String::with_capacity(input.len());
    for c in input.chars() {
        match status(c) {
            Status::Valid | Status::Deviation(_) => mapped.push(c),
            Status::Mapped(to) => mapped.push_str(to),
            Status::Ignored => {}
            Status::Disallowed => return None,
        }
    }
    let mapped = normalize(&mapped, Form::Nfc);

    let mut labels = Vec::new();
    for label in mapped.split('.') {
        let label: Vec<char> = if let Some(encoded) = label.strip_prefix("xn--") {
            if !encoded.is_ascii() || encoded.len() > MAX_LABEL {
                return None;
            }
            let decoded = punycode_decode(encoded)?;
            // A Punycode label must encode something that needed it.
            if decoded.iter().all(char::is_ascii) {
                return None;
            }
            let text: String = decoded.iter().collect();
            if !is_normalized(&text, Form::Nfc) {
                return None;
            }
            decoded
        } else {
            label.chars().collect()
        };
        validate(&label)?;
        labels.push(label);
    }

    let bidi_domain = labels
        .iter()
        .flatten()
        .any(|&c| matches!(bidi_class(c), "R" | "AL" | "AN"));
    let mut out = String::new();
    for (index, label) in labels.iter().enumerate() {
        if bidi_domain && !bidi_rule(label) {
            return None;
        }
        if index > 0 {
            out.push('.');
        }
        if label.iter().all(char::is_ascii) {
            out.extend(label);
        } else {
            if label.len() > MAX_LABEL {
                return None;
            }
            out.push_str("xn--");
            out.push_str(&punycode_encode(label)?);
        }
    }
    Some(out)
}

/// UTS #46 validity criteria for one label.
fn validate(label: &[char]) -> Option<()> {
    let Some(&first) = label.first() else {
        return Some(());
    };
    if label.starts_with(&['x', 'n', '-', '-']) || general_category(first).starts_with('M') {
        return None;
    }
    for (at, &c) in label.iter().enumerate() {
        if c == '.' || !matches!(status(c), Status::Valid | Status::Deviation(_)) {
            return None;
        }
        // CONTEXTJ (RFC 5892 appendix A): the joiners are allowed after a virama, and ZERO WIDTH
        // NON-JOINER also between letters that join across it.
        if c == '\u{200c}' || c == '\u{200d}' {
            let after_virama = at > 0 && combining_class(label[at - 1]) == 9;
            let joins = c == '\u{200c}' && {
                let before = label[..at]
                    .iter()
                    .rev()
                    .map(|&c| joining_type(c))
                    .find(|&t| t != JoiningType::Transparent);
                let after = label[at + 1..]
                    .iter()
                    .map(|&c| joining_type(c))
                    .find(|&t| t != JoiningType::Transparent);
                matches!(
                    before,
                    Some(JoiningType::LeftJoining | JoiningType::DualJoining)
                ) && matches!(
                    after,
                    Some(JoiningType::RightJoining | JoiningType::DualJoining)
                )
            };
            if !after_virama && !joins {
                return None;
            }
        }
    }
    Some(())
}

/// The six conditions of RFC 5893 section 2.
fn bidi_rule(label: &[char]) -> bool {
    let Some(&first) = label.first() else {
        return true;
    };
    let rtl = match bidi_class(first) {
        "R" | "AL" => true,
        "L" => false,
        _ => return false,
    };
    let last = label
        .iter()
        .rev()
        .map(|&c| bidi_class(c))
        .find(|&class| class != "NSM");
    let (mut european, mut arabic) = (false, false);
    for &c in label {
        let class = bidi_class(c);
        european |= class == "EN";
        arabic |= class == "AN";
        let neutral = matches!(class, "EN" | "ES" | "CS" | "ET" | "ON" | "BN" | "NSM");
        let allowed = if rtl {
            neutral || matches!(class, "R" | "AL" | "AN")
        } else {
            neutral || class == "L"
        };
        if !allowed {
            return false;
        }
    }
    if rtl {
        matches!(last, Some("R" | "AL" | "EN" | "AN")) && !(european && arabic)
    } else {
        matches!(last, Some("L" | "EN"))
    }
}

const BASE: u32 = 36;
const T_MIN: u32 = 1;
const T_MAX: u32 = 26;
const INITIAL_BIAS: u32 = 72;
const INITIAL_N: u32 = 128;

fn adapt(mut delta: u32, points: u32, first: bool) -> u32 {
    delta /= if first { 700 } else { 2 };
    delta += delta / points;
    let mut k = 0;
    while delta > ((BASE - T_MIN) * T_MAX) / 2 {
        delta /= BASE - T_MIN;
        k += BASE;
    }
    k + (BASE - T_MIN + 1) * delta / (delta + 38)
}

fn threshold(k: u32, bias: u32) -> u32 {
    k.saturating_sub(bias).clamp(T_MIN, T_MAX)
}

fn punycode_decode(input: &str) -> Option<Vec<char>> {
    let (basic, mut rest) = match input.rfind('-') {
        Some(at) => (&input[..at], &input.as_bytes()[at + 1..]),
        None => ("", input.as_bytes()),
    };
    // A delimiter with no basic code points before it is not one.
    if input.starts_with('-') && basic.is_empty() && input.rfind('-') == Some(0) {
        return None;
    }
    let mut out: Vec<char> = basic.chars().collect();
    let (mut n, mut i, mut bias) = (INITIAL_N, 0u32, INITIAL_BIAS);
    while !rest.is_empty() {
        let old = i;
        let mut weight = 1u32;
        let mut k = BASE;
        loop {
            let (&byte, tail) = rest.split_first()?;
            rest = tail;
            let digit = match byte {
                b'a'..=b'z' => u32::from(byte - b'a'),
                b'A'..=b'Z' => u32::from(byte - b'A'),
                b'0'..=b'9' => u32::from(byte - b'0') + 26,
                _ => return None,
            };
            i = i.checked_add(digit.checked_mul(weight)?)?;
            let t = threshold(k, bias);
            if digit < t {
                break;
            }
            weight = weight.checked_mul(BASE - t)?;
            k += BASE;
        }
        let points = out.len() as u32 + 1;
        bias = adapt(i - old, points, old == 0);
        n = n.checked_add(i / points)?;
        i %= points;
        out.insert(i as usize, char::from_u32(n)?);
        i += 1;
    }
    Some(out)
}

fn punycode_encode(input: &[char]) -> Option<String> {
    let digit = |d: u32| {
        if d < 26 {
            (b'a' + d as u8) as char
        } else {
            (b'0' + (d - 26) as u8) as char
        }
    };
    let mut out: String = input.iter().filter(|c| c.is_ascii()).collect();
    let basic = out.len() as u32;
    if basic > 0 {
        out.push('-');
    }
    let (mut n, mut delta, mut bias, mut done) = (INITIAL_N, 0u32, INITIAL_BIAS, basic);
    while (done as usize) < input.len() {
        let next = input.iter().map(|&c| c as u32).filter(|&c| c >= n).min()?;
        delta = delta.checked_add((next - n).checked_mul(done + 1)?)?;
        n = next;
        for &c in input {
            let c = c as u32;
            if c < n {
                delta = delta.checked_add(1)?;
            }
            if c != n {
                continue;
            }
            let mut q = delta;
            let mut k = BASE;
            loop {
                let t = threshold(k, bias);
                if q < t {
                    break;
                }
                out.push(digit(t + (q - t) % (BASE - t)));
                q = (q - t) / (BASE - t);
                k += BASE;
            }
            out.push(digit(q));
            bias = adapt(delta, done + 1, done == basic);
            delta = 0;
            done += 1;
        }
        delta = delta.checked_add(1)?;
        n = n.checked_add(1)?;
    }
    Some(out)
}
