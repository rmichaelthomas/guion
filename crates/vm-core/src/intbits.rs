//! Bit operations on `Int` with Python's meaning: an integer is an infinite two's-complement
//! bit string, so `-1 & x == x` and a right shift floors. Operands inside the 64-bit range take
//! a machine-word path; wider ones go through 64-bit limbs. Both paths give the same answers,
//! which the tests below check against each other and the CLI tests check against Python.
//!
//! Shift counts and bit widths run up to [`CodecFunction::MAX_BIT_WIDTH`] (65,536); past that,
//! or below 0 (below 1 for a width), the error is `R_SHIFT_RANGE`. The bound keeps the work of
//! one operation to a thousand limbs; a result with more digits than `max_integer_digits` is
//! then `R_INTEGER_LIMIT`, as for every other `Int` result.

use guion_model::{BigInt, CodecFunction};

type Failure = (&'static str, &'static str);

const COUNT_RANGE: Failure = ("R_SHIFT_RANGE", "a shift count must be between 0 and 65536");
const WIDTH_RANGE: Failure = ("R_SHIFT_RANGE", "a bit width must be between 1 and 65536");

/// Whether `function` is one of the bit operations handled here.
pub fn is_bit_function(function: CodecFunction) -> bool {
    matches!(
        function,
        CodecFunction::IntAnd
            | CodecFunction::IntOr
            | CodecFunction::IntXor
            | CodecFunction::IntShiftLeft
            | CodecFunction::IntShiftRight
            | CodecFunction::IntNot
            | CodecFunction::IntBitLength
            | CodecFunction::IntBitCount
            | CodecFunction::IntToUnsigned
            | CodecFunction::IntToSigned
            | CodecFunction::IntShiftRightLogical
            | CodecFunction::IntRotateLeft
            | CodecFunction::IntRotateRight
    )
}

/// Applies a bit operation to `operands`, listed in push order.
pub fn apply(function: CodecFunction, operands: &[&BigInt]) -> Result<BigInt, Failure> {
    if let Some(result) = fast(function, operands)? {
        return Ok(result);
    }
    general(function, operands)
}

fn count_of(value: &BigInt) -> Result<usize, Failure> {
    match value.to_usize() {
        Some(count) if count <= CodecFunction::MAX_BIT_WIDTH => Ok(count),
        _ => Err(COUNT_RANGE),
    }
}

fn width_of(value: &BigInt) -> Result<usize, Failure> {
    match value.to_usize() {
        Some(bits) if (1..=CodecFunction::MAX_BIT_WIDTH).contains(&bits) => Ok(bits),
        _ => Err(WIDTH_RANGE),
    }
}

fn width_mask(bits: usize) -> u64 {
    if bits >= 64 {
        u64::MAX
    } else {
        (1u64 << bits) - 1
    }
}

/// The machine-word path: every operand inline and, where a width is given, at most 64 bits.
/// `Ok(None)` means the general path decides (including every error that needs a message).
fn fast(function: CodecFunction, operands: &[&BigInt]) -> Result<Option<BigInt>, Failure> {
    let Some(value) = operands[0].small() else {
        return Ok(None);
    };
    let result = match function {
        CodecFunction::IntAnd | CodecFunction::IntOr | CodecFunction::IntXor => {
            let Some(other) = operands[1].small() else {
                return Ok(None);
            };
            BigInt::from_i64(match function {
                CodecFunction::IntAnd => value & other,
                CodecFunction::IntOr => value | other,
                _ => value ^ other,
            })
        }
        CodecFunction::IntShiftLeft => {
            let Some(count) = operands[1].small().filter(|c| (0..64).contains(c)) else {
                return Ok(None);
            };
            match i64::try_from(i128::from(value) << count) {
                Ok(shifted) => BigInt::from_i64(shifted),
                Err(_) => return Ok(None),
            }
        }
        CodecFunction::IntShiftRight => {
            let Some(count) = operands[1].small().filter(|c| (0..=64).contains(c)) else {
                return Ok(None);
            };
            BigInt::from_i64(value >> count.min(63))
        }
        CodecFunction::IntNot => BigInt::from_i64(!value),
        CodecFunction::IntBitLength => {
            BigInt::from_u64(u64::from(64 - value.unsigned_abs().leading_zeros()))
        }
        CodecFunction::IntBitCount => {
            BigInt::from_u64(u64::from(value.unsigned_abs().count_ones()))
        }
        CodecFunction::IntToUnsigned | CodecFunction::IntToSigned => {
            let bits = width_of(operands[1])?;
            if bits > 64 {
                return Ok(None);
            }
            if function == CodecFunction::IntToUnsigned {
                BigInt::from_u64(value as u64 & width_mask(bits))
            } else {
                let shift = 64 - bits;
                BigInt::from_i64((((value as u64) << shift) as i64) >> shift)
            }
        }
        CodecFunction::IntShiftRightLogical
        | CodecFunction::IntRotateLeft
        | CodecFunction::IntRotateRight => {
            let count = count_of(operands[1])?;
            let bits = width_of(operands[2])?;
            if bits > 64 {
                return Ok(None);
            }
            let mask = width_mask(bits);
            let word = value as u64 & mask;
            let rotate = |left: usize| -> u64 {
                let left = left % bits;
                if left == 0 {
                    word
                } else {
                    ((word << left) | (word >> (bits - left))) & mask
                }
            };
            BigInt::from_u64(match function {
                CodecFunction::IntShiftRightLogical => {
                    if count >= 64 {
                        0
                    } else {
                        word >> count
                    }
                }
                CodecFunction::IntRotateLeft => rotate(count),
                _ => rotate((bits - count % bits) % bits),
            })
        }
        _ => return Ok(None),
    };
    Ok(Some(result))
}

/// The limb path, for any operands. Also the reference the machine-word path is tested against.
fn general(function: CodecFunction, operands: &[&BigInt]) -> Result<BigInt, Failure> {
    match function {
        CodecFunction::IntAnd | CodecFunction::IntOr | CodecFunction::IntXor => {
            let len = operands[0]
                .magnitude_limbs()
                .len()
                .max(operands[1].magnitude_limbs().len())
                + 1;
            let left = twos(operands[0], len);
            let right = twos(operands[1], len);
            let combined: Vec<u64> = left
                .iter()
                .zip(&right)
                .map(|(a, b)| match function {
                    CodecFunction::IntAnd => a & b,
                    CodecFunction::IntOr => a | b,
                    _ => a ^ b,
                })
                .collect();
            Ok(from_twos(&combined))
        }
        CodecFunction::IntShiftLeft => {
            let count = count_of(operands[1])?;
            let magnitude = shift_left(&operands[0].magnitude_limbs(), count);
            Ok(BigInt::from_magnitude_limbs(
                operands[0].is_negative(),
                &magnitude,
            ))
        }
        CodecFunction::IntShiftRight => {
            let count = count_of(operands[1])?;
            if operands[0].is_negative() {
                // Floor: complement, shift the non-negative complement, complement back.
                let complement = not(operands[0]);
                let shifted = shift_right(&complement.magnitude_limbs(), count);
                Ok(not(&BigInt::from_magnitude_limbs(false, &shifted)))
            } else {
                let shifted = shift_right(&operands[0].magnitude_limbs(), count);
                Ok(BigInt::from_magnitude_limbs(false, &shifted))
            }
        }
        CodecFunction::IntNot => Ok(not(operands[0])),
        CodecFunction::IntBitLength => {
            let limbs = operands[0].magnitude_limbs();
            Ok(BigInt::from_usize(match limbs.last() {
                None => 0,
                Some(top) => (limbs.len() - 1) * 64 + (64 - top.leading_zeros() as usize),
            }))
        }
        CodecFunction::IntBitCount => Ok(BigInt::from_usize(
            operands[0]
                .magnitude_limbs()
                .iter()
                .map(|limb| limb.count_ones() as usize)
                .sum(),
        )),
        CodecFunction::IntToUnsigned => {
            let bits = width_of(operands[1])?;
            Ok(BigInt::from_magnitude_limbs(
                false,
                &unsigned(operands[0], bits),
            ))
        }
        CodecFunction::IntToSigned => {
            let bits = width_of(operands[1])?;
            let mut limbs = unsigned(operands[0], bits);
            if limbs[(bits - 1) / 64] >> ((bits - 1) % 64) & 1 == 1 {
                // Sign-extend one limb beyond the width, then read it as two's complement.
                if !bits.is_multiple_of(64) {
                    let last = limbs.len() - 1;
                    limbs[last] |= !((1u64 << (bits % 64)) - 1);
                }
                limbs.push(u64::MAX);
                Ok(from_twos(&limbs))
            } else {
                Ok(BigInt::from_magnitude_limbs(false, &limbs))
            }
        }
        CodecFunction::IntShiftRightLogical => {
            let count = count_of(operands[1])?;
            let bits = width_of(operands[2])?;
            let limbs = unsigned(operands[0], bits);
            Ok(BigInt::from_magnitude_limbs(
                false,
                &shift_right(&limbs, count),
            ))
        }
        CodecFunction::IntRotateLeft | CodecFunction::IntRotateRight => {
            let count = count_of(operands[1])?;
            let bits = width_of(operands[2])?;
            let limbs = unsigned(operands[0], bits);
            let left = if function == CodecFunction::IntRotateLeft {
                count % bits
            } else {
                (bits - count % bits) % bits
            };
            if left == 0 {
                return Ok(BigInt::from_magnitude_limbs(false, &limbs));
            }
            let mut high = shift_left(&limbs, left);
            let low = shift_right(&limbs, bits - left);
            for (index, limb) in low.iter().enumerate() {
                if index >= high.len() {
                    high.push(0);
                }
                high[index] |= limb;
            }
            mask_to(&mut high, bits);
            Ok(BigInt::from_magnitude_limbs(false, &high))
        }
        _ => unreachable!("not a bit operation"),
    }
}

/// `-value - 1`.
fn not(value: &BigInt) -> BigInt {
    &BigInt::from_i64(-1) - value
}

/// `value` as `len` two's-complement limbs; `len` must exceed the magnitude's limb count.
fn twos(value: &BigInt, len: usize) -> Vec<u64> {
    let mut limbs = value.magnitude_limbs();
    limbs.resize(len, 0);
    if value.is_negative() {
        negate(&mut limbs);
    }
    limbs
}

/// The two's-complement limbs as an integer: negative when the top bit is set.
fn from_twos(limbs: &[u64]) -> BigInt {
    let negative = limbs.last().is_some_and(|top| top >> 63 == 1);
    if negative {
        let mut magnitude = limbs.to_vec();
        negate(&mut magnitude);
        BigInt::from_magnitude_limbs(true, &magnitude)
    } else {
        BigInt::from_magnitude_limbs(false, limbs)
    }
}

/// Two's-complement negation in place: invert, add one.
fn negate(limbs: &mut [u64]) {
    let mut carry = true;
    for limb in limbs.iter_mut() {
        let (sum, overflow) = (!*limb).overflowing_add(u64::from(carry));
        *limb = sum;
        carry = overflow;
    }
}

/// `value mod 2^bits` as `ceil(bits / 64)` limbs.
fn unsigned(value: &BigInt, bits: usize) -> Vec<u64> {
    let words = bits.div_ceil(64);
    let len = value.magnitude_limbs().len().max(words) + 1;
    let mut limbs = twos(value, len);
    mask_to(&mut limbs, bits);
    limbs
}

fn mask_to(limbs: &mut Vec<u64>, bits: usize) {
    limbs.truncate(bits.div_ceil(64));
    if !bits.is_multiple_of(64) {
        if let Some(last) = limbs.last_mut() {
            *last &= (1u64 << (bits % 64)) - 1;
        }
    }
}

fn shift_left(limbs: &[u64], count: usize) -> Vec<u64> {
    if limbs.is_empty() {
        return Vec::new();
    }
    let (words, bits) = (count / 64, count % 64);
    let mut out = vec![0u64; words];
    if bits == 0 {
        out.extend_from_slice(limbs);
    } else {
        let mut carry = 0u64;
        for limb in limbs {
            out.push((limb << bits) | carry);
            carry = limb >> (64 - bits);
        }
        if carry != 0 {
            out.push(carry);
        }
    }
    out
}

fn shift_right(limbs: &[u64], count: usize) -> Vec<u64> {
    let (words, bits) = (count / 64, count % 64);
    if words >= limbs.len() {
        return Vec::new();
    }
    let source = &limbs[words..];
    (0..source.len())
        .map(|index| {
            let low = source[index] >> bits;
            let high = if bits != 0 {
                source.get(index + 1).map_or(0, |next| next << (64 - bits))
            } else {
                0
            };
            low | high
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn int(text: &str) -> BigInt {
        BigInt::parse(text).unwrap()
    }

    fn run(function: CodecFunction, operands: &[&str]) -> Result<String, Failure> {
        let values: Vec<BigInt> = operands.iter().map(|text| int(text)).collect();
        let refs: Vec<&BigInt> = values.iter().collect();
        apply(function, &refs).map(|value| value.to_string())
    }

    /// A small deterministic generator, so a failure repeats.
    struct Lcg(u64);
    impl Lcg {
        fn next(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 11 ^ self.0 << 7
        }
    }

    #[test]
    fn wide_operands_follow_infinite_twos_complement() {
        use CodecFunction::*;
        let two64 = "18446744073709551616";
        assert_eq!(run(IntAnd, &[two64, "1"]).unwrap(), "0");
        assert_eq!(run(IntOr, &[two64, "1"]).unwrap(), "18446744073709551617");
        assert_eq!(
            run(IntXor, &[two64, "-1"]).unwrap(),
            "-18446744073709551617"
        );
        assert_eq!(run(IntAnd, &["-1", two64]).unwrap(), two64);
        assert_eq!(
            run(IntShiftRight, &["-18446744073709551617", "64"]).unwrap(),
            "-2"
        );
        assert_eq!(run(IntShiftLeft, &["1", "64"]).unwrap(), two64);
        assert_eq!(
            run(IntShiftLeft, &["-3", "70"]).unwrap(),
            "-3541774862152233910272"
        );
        assert_eq!(run(IntNot, &[two64]).unwrap(), "-18446744073709551617");
        assert_eq!(run(IntBitLength, &[two64]).unwrap(), "65");
        assert_eq!(run(IntBitLength, &["0"]).unwrap(), "0");
        assert_eq!(run(IntBitCount, &["-255"]).unwrap(), "8");
        assert_eq!(
            run(IntToUnsigned, &["-1", "100"]).unwrap(),
            "1267650600228229401496703205375"
        );
        assert_eq!(
            run(IntToSigned, &["1267650600228229401496703205375", "100"]).unwrap(),
            "-1"
        );
        assert_eq!(run(IntToSigned, &["128", "8"]).unwrap(), "-128");
        assert_eq!(
            run(IntShiftRightLogical, &["-1", "60", "64"]).unwrap(),
            "15"
        );
        assert_eq!(run(IntRotateLeft, &["1", "1", "8"]).unwrap(), "2");
        assert_eq!(run(IntRotateLeft, &["128", "1", "8"]).unwrap(), "1");
        assert_eq!(run(IntRotateRight, &["1", "1", "8"]).unwrap(), "128");
        assert_eq!(
            run(IntRotateRight, &["1", "1", "100"]).unwrap(),
            "633825300114114700748351602688"
        );
    }

    #[test]
    fn counts_and_widths_are_bounded() {
        use CodecFunction::*;
        for call in [
            run(IntShiftLeft, &["1", "-1"]),
            run(IntShiftLeft, &["1", "65537"]),
            run(IntShiftRight, &["1", "100000000000000000000"]),
            run(IntShiftRightLogical, &["1", "65537", "8"]),
            run(IntRotateLeft, &["1", "-1", "8"]),
            run(IntRotateRight, &["1", "65537", "8"]),
        ] {
            assert_eq!(call.unwrap_err().0, "R_SHIFT_RANGE");
        }
        for call in [
            run(IntToUnsigned, &["1", "0"]),
            run(IntToUnsigned, &["1", "65537"]),
            run(IntToSigned, &["1", "-3"]),
            run(IntRotateLeft, &["1", "1", "0"]),
            run(IntShiftRightLogical, &["1", "1", "65537"]),
        ] {
            assert_eq!(call.unwrap_err().0, "R_SHIFT_RANGE");
        }
        assert!(run(IntShiftLeft, &["1", "65536"]).is_ok());
        assert!(run(IntToUnsigned, &["-1", "65536"]).is_ok());
    }

    #[test]
    fn the_machine_word_path_matches_the_limb_path() {
        use CodecFunction::*;
        let mut random = Lcg(7);
        let edges = [
            0i64,
            1,
            -1,
            2,
            i64::MAX,
            i64::MIN,
            i64::MIN + 1,
            255,
            -256,
            1 << 40,
        ];
        let mut values: Vec<i64> = edges.to_vec();
        for _ in 0..300 {
            values.push(random.next() as i64);
            values.push((random.next() % 2000) as i64 - 1000);
        }
        let check = |function, operands: &[&BigInt]| {
            let fast = apply(function, operands);
            let slow = general(function, operands);
            assert_eq!(
                fast.as_ref().map(|v| v.to_string()),
                slow.as_ref().map(|v| v.to_string()),
                "{function:?} {operands:?}"
            );
        };
        for &a in &values {
            let a = BigInt::from_i64(a);
            for function in [IntNot, IntBitLength, IntBitCount] {
                check(function, &[&a]);
            }
            for &b in values.iter().step_by(7) {
                let b = BigInt::from_i64(b);
                for function in [IntAnd, IntOr, IntXor] {
                    check(function, &[&a, &b]);
                }
            }
            for count in [0i64, 1, 5, 31, 32, 62, 63, 64, 65, 100, 4000] {
                let count = BigInt::from_i64(count);
                check(IntShiftLeft, &[&a, &count]);
                check(IntShiftRight, &[&a, &count]);
            }
            for bits in [1i64, 2, 7, 8, 16, 31, 32, 33, 63, 64, 65, 128] {
                let bits = BigInt::from_i64(bits);
                check(IntToUnsigned, &[&a, &bits]);
                check(IntToSigned, &[&a, &bits]);
                for count in [0i64, 1, 3, 7, 8, 63, 64, 65, 129, 1000] {
                    let count = BigInt::from_i64(count);
                    for function in [IntShiftRightLogical, IntRotateLeft, IntRotateRight] {
                        check(function, &[&a, &count, &bits]);
                    }
                }
            }
        }
    }
}
