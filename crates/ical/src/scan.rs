//! Small number readers with the C library's rules, which calendar files in the wild rely on:
//! leading white space is skipped, a sign is optional, and reading stops at the first byte that is
//! not a digit.

/// White space as the C locale defines it.
pub fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

/// Reads a base-10 integer the way `strtol` does. Returns the value (saturated to the `i64`
/// range) and the index just past it; when no digits follow the optional white space and sign,
/// the value is 0 and the index is `at` (nothing was read).
pub fn strtol(bytes: &[u8], at: usize) -> (i64, usize) {
    let mut index = at;
    while index < bytes.len() && is_space(bytes[index]) {
        index += 1;
    }
    let mut negative = false;
    if index < bytes.len() && (bytes[index] == b'+' || bytes[index] == b'-') {
        negative = bytes[index] == b'-';
        index += 1;
    }
    let digits_start = index;
    let mut value: i64 = 0;
    let mut overflow = false;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        let digit = i64::from(bytes[index] - b'0');
        match value.checked_mul(10).and_then(|v| {
            if negative {
                v.checked_sub(digit)
            } else {
                v.checked_add(digit)
            }
        }) {
            Some(next) => value = next,
            None => overflow = true,
        }
        index += 1;
    }
    if index == digits_start {
        return (0, at);
    }
    if overflow {
        value = if negative { i64::MIN } else { i64::MAX };
    }
    (value, index)
}

/// `atoi`: `strtol` truncated to 32 bits.
pub fn atoi(bytes: &[u8]) -> i32 {
    strtol(bytes, 0).0 as i32
}

/// One `%Nd` conversion of `sscanf`: white space is skipped, then at most `width` bytes are read
/// (a sign counts toward the width), and at least one digit must be read.
pub fn scan_int(bytes: &[u8], at: &mut usize, width: usize) -> Option<i32> {
    let mut index = *at;
    while index < bytes.len() && is_space(bytes[index]) {
        index += 1;
    }
    let limit = index + width;
    let mut negative = false;
    if index < bytes.len() && index < limit && (bytes[index] == b'+' || bytes[index] == b'-') {
        negative = bytes[index] == b'-';
        index += 1;
    }
    let digits_start = index;
    let mut value: i64 = 0;
    while index < bytes.len() && index < limit && bytes[index].is_ascii_digit() {
        value = value * 10 + i64::from(bytes[index] - b'0');
        index += 1;
    }
    if index == digits_start {
        return None;
    }
    *at = index;
    Some(if negative { -value } else { value } as i32)
}

/// One `%c` conversion of `sscanf`: the next byte, whatever it is.
pub fn scan_char(bytes: &[u8], at: &mut usize) -> Option<u8> {
    let byte = *bytes.get(*at)?;
    *at += 1;
    Some(byte)
}
