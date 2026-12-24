//! The host parser: domains, IPv4 in every numeric form, IPv6 and opaque hosts.

use crate::percent::{self, Set};
use crate::{domain_to_ascii, ParseError};

fn is_forbidden_host(c: char) -> bool {
    matches!(
        c,
        '\0' | '\t'
            | '\n'
            | '\r'
            | ' '
            | '#'
            | '/'
            | ':'
            | '<'
            | '>'
            | '?'
            | '@'
            | '['
            | '\\'
            | ']'
            | '^'
            | '|'
    )
}

fn is_forbidden_domain(c: char) -> bool {
    is_forbidden_host(c) || c <= '\u{1f}' || c == '%' || c == '\u{7f}'
}

/// The serialized form of the host `input`; `special` URLs take domains and IP addresses, others
/// keep the host as text.
pub(crate) fn parse(input: &str, special: bool) -> Result<String, ParseError> {
    if let Some(rest) = input.strip_prefix('[') {
        let inner = rest
            .strip_suffix(']')
            .ok_or(ParseError::InvalidIpv6Address)?;
        let address = parse_ipv6(inner).ok_or(ParseError::InvalidIpv6Address)?;
        return Ok(format!("[{}]", serialize_ipv6(&address)));
    }
    if !special {
        if input.chars().any(is_forbidden_host) {
            return Err(ParseError::InvalidDomainCharacter);
        }
        let mut out = String::with_capacity(input.len());
        for c in input.chars() {
            percent::push_encoded(&mut out, c, Set::C0Control);
        }
        return Ok(out);
    }
    let decoded = percent::decode(input);
    let domain = String::from_utf8_lossy(&decoded);
    let ascii = domain_to_ascii(&domain)?;
    if ends_in_a_number(&ascii) {
        return parse_ipv4(&ascii)
            .map(serialize_ipv4)
            .ok_or(ParseError::InvalidIpv4Address);
    }
    Ok(ascii)
}

/// Domain-to-ASCII's last step: the result may not be empty or hold a character a domain cannot.
pub(crate) fn check_domain(ascii: &str) -> Result<(), ParseError> {
    if ascii.is_empty() {
        return Err(ParseError::EmptyHost);
    }
    if ascii.chars().any(is_forbidden_domain) {
        return Err(ParseError::InvalidDomainCharacter);
    }
    Ok(())
}

fn ends_in_a_number(input: &str) -> bool {
    let input = input.strip_suffix('.').unwrap_or(input);
    let last = input.rsplit('.').next().unwrap_or("");
    (!last.is_empty() && last.bytes().all(|byte| byte.is_ascii_digit()))
        || ipv4_number(last).is_some()
}

/// A decimal, `0x` hexadecimal or leading-zero octal number. Values too large for any address
/// saturate, so they are still numbers.
fn ipv4_number(input: &str) -> Option<u64> {
    if input.is_empty() {
        return None;
    }
    let (digits, radix) = if let Some(hex) = input
        .strip_prefix("0x")
        .or_else(|| input.strip_prefix("0X"))
    {
        (hex, 16)
    } else if input.len() > 1 && input.starts_with('0') {
        (&input[1..], 8)
    } else {
        (input, 10)
    };
    let mut value = 0u64;
    for c in digits.chars() {
        let digit = c.to_digit(radix)?;
        value = value
            .saturating_mul(u64::from(radix))
            .saturating_add(u64::from(digit));
    }
    Some(value)
}

fn parse_ipv4(input: &str) -> Option<u32> {
    let mut parts: Vec<&str> = input.split('.').collect();
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    if parts.len() > 4 {
        return None;
    }
    let numbers = parts
        .iter()
        .map(|part| ipv4_number(part))
        .collect::<Option<Vec<_>>>()?;
    let (&last, rest) = numbers.split_last()?;
    if rest.iter().any(|&number| number > 255) || last >= 1u64 << (8 * (4 - rest.len())) {
        return None;
    }
    let mut address = last;
    for (index, &number) in rest.iter().enumerate() {
        address += number << (8 * (3 - index));
    }
    u32::try_from(address).ok()
}

fn serialize_ipv4(address: u32) -> String {
    let [a, b, c, d] = address.to_be_bytes();
    format!("{a}.{b}.{c}.{d}")
}

fn parse_ipv6(input: &str) -> Option<[u16; 8]> {
    let input: Vec<char> = input.chars().collect();
    let at = |index: usize| input.get(index).copied();
    let mut address = [0u16; 8];
    let mut piece = 0usize;
    let mut compress = None;
    let mut pointer = 0usize;
    if at(0) == Some(':') {
        if at(1) != Some(':') {
            return None;
        }
        pointer = 2;
        piece = 1;
        compress = Some(1);
    }
    while at(pointer).is_some() {
        if piece == 8 {
            return None;
        }
        if at(pointer) == Some(':') {
            if compress.is_some() {
                return None;
            }
            pointer += 1;
            piece += 1;
            compress = Some(piece);
            continue;
        }
        let mut value = 0u32;
        let mut length = 0;
        while length < 4 {
            let Some(digit) = at(pointer).and_then(|c| c.to_digit(16)) else {
                break;
            };
            value = value * 16 + digit;
            pointer += 1;
            length += 1;
        }
        match at(pointer) {
            Some('.') => {
                // An IPv4 address as the last 32 bits, in plain decimal.
                if length == 0 || piece > 6 {
                    return None;
                }
                pointer -= length;
                let mut seen = 0;
                while at(pointer).is_some() {
                    if seen > 0 {
                        if at(pointer) != Some('.') || seen >= 4 {
                            return None;
                        }
                        pointer += 1;
                    }
                    let mut number: Option<u32> = None;
                    while let Some(digit) = at(pointer).and_then(|c| c.to_digit(10)) {
                        number = match number {
                            None => Some(digit),
                            Some(0) => return None,
                            Some(number) => Some(number * 10 + digit),
                        };
                        if number.is_some_and(|number| number > 255) {
                            return None;
                        }
                        pointer += 1;
                    }
                    address[piece] = (u32::from(address[piece]) * 256 + number?) as u16;
                    seen += 1;
                    if seen == 2 || seen == 4 {
                        piece += 1;
                    }
                }
                if seen != 4 {
                    return None;
                }
                break;
            }
            Some(':') => {
                pointer += 1;
                at(pointer)?;
            }
            Some(_) => return None,
            None => {}
        }
        address[piece] = value as u16;
        piece += 1;
    }
    match compress {
        Some(compress) => {
            let mut swaps = piece - compress;
            piece = 7;
            while piece != 0 && swaps > 0 {
                address.swap(piece, compress + swaps - 1);
                piece -= 1;
                swaps -= 1;
            }
        }
        None if piece != 8 => return None,
        None => {}
    }
    Some(address)
}

fn serialize_ipv6(address: &[u16; 8]) -> String {
    // The first longest run of two or more zero pieces is written `::`.
    let mut best = (0, 0);
    let mut start = 0;
    while start < 8 {
        let length = address[start..].iter().take_while(|&&p| p == 0).count();
        if length > best.1 && length > 1 {
            best = (start, length);
        }
        start += length.max(1);
    }
    let join = |pieces: &[u16]| {
        pieces
            .iter()
            .map(|piece| format!("{piece:x}"))
            .collect::<Vec<_>>()
            .join(":")
    };
    if best.1 == 0 {
        join(address)
    } else {
        format!(
            "{}::{}",
            join(&address[..best.0]),
            join(&address[best.0 + best.1..])
        )
    }
}
