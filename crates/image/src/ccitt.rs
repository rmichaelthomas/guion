//! The fax codings of ITU-T T.4 and T.6, as TIFF compressions 2, 3 and 4 use them.

use std::sync::LazyLock;

use crate::Error;

/// The terminating codes of runs 0 to 63, then those of 64 to 1728 in steps of 64.
const WHITE: &str = "00110101 000111 0111 1000 1011 1100 1110 1111 10011 10100 00111 01000 001000 000011 110100 110101 101010 101011 0100111 0001100 0001000 0010111 0000011 0000100 0101000 0101011 0010011 0100100 0011000 00000010 00000011 00011010 00011011 00010010 00010011 00010100 00010101 00010110 00010111 00101000 00101001 00101010 00101011 00101100 00101101 00000100 00000101 00001010 00001011 01010010 01010011 01010100 01010101 00100100 00100101 01011000 01011001 01011010 01011011 01001010 01001011 00110010 00110011 00110100 11011 10010 010111 0110111 00110110 00110111 01100100 01100101 01101000 01100111 011001100 011001101 011010010 011010011 011010100 011010101 011010110 011010111 011011000 011011001 011011010 011011011 010011000 010011001 010011010 011000 010011011";
const BLACK: &str = "0000110111 010 11 10 011 0011 0010 00011 000101 000100 0000100 0000101 0000111 00000100 00000111 000011000 0000010111 0000011000 0000001000 00001100111 00001101000 00001101100 00000110111 00000101000 00000010111 00000011000 000011001010 000011001011 000011001100 000011001101 000001101000 000001101001 000001101010 000001101011 000011010010 000011010011 000011010100 000011010101 000011010110 000011010111 000001101100 000001101101 000011011010 000011011011 000001010100 000001010101 000001010110 000001010111 000001100100 000001100101 000001010010 000001010011 000000100100 000000110111 000000111000 000000100111 000000101000 000001011000 000001011001 000000101011 000000101100 000001011010 000001100110 000001100111 0000001111 000011001000 000011001001 000001011011 000000110011 000000110100 000000110101 0000001101100 0000001101101 0000001001010 0000001001011 0000001001100 0000001001101 0000001110010 0000001110011 0000001110100 0000001110101 0000001110110 0000001110111 0000001010010 0000001010011 0000001010100 0000001010101 0000001011010 0000001011011 0000001100100 0000001100101";
/// Runs of 1792 to 2560, the same for both colours.
const LONG: &str = "00000001000 00000001100 00000001101 000000010010 000000010011 000000010100 000000010101 000000010110 000000010111 000000011100 000000011101 000000011110 000000011111";

const LONGEST: u32 = 13;

/// The next 13 bits to (run, length of its code); length 0 for no code.
fn table(codes: &str) -> Vec<(u16, u8)> {
    let mut out = vec![(0u16, 0u8); 1 << LONGEST];
    let own = codes
        .split(' ')
        .enumerate()
        .map(|(i, code)| (if i < 64 { i } else { (i - 63) * 64 }, code));
    let long = LONG
        .split(' ')
        .enumerate()
        .map(|(i, code)| (1792 + i * 64, code));
    for (run, code) in own.chain(long) {
        let length = code.len() as u32;
        let value = code
            .bytes()
            .fold(0usize, |v, b| v << 1 | usize::from(b == b'1'));
        let base = value << (LONGEST - length);
        for slot in &mut out[base..base + (1 << (LONGEST - length))] {
            *slot = (run as u16, length as u8);
        }
    }
    out
}

fn damaged() -> Error {
    Error::format("the TIFF's fax data is damaged")
}

struct Bits<'a> {
    data: &'a [u8],
    /// In bits.
    at: usize,
    reversed: bool,
}

impl Bits<'_> {
    /// The next `count` bits, at most 24; zeros past the end.
    fn peek(&self, count: u32) -> u32 {
        let start = self.at / 8;
        let mut word = 0u32;
        for i in 0..4 {
            let mut byte = self.data.get(start + i).copied().unwrap_or(0);
            if self.reversed {
                byte = byte.reverse_bits();
            }
            word = word << 8 | u32::from(byte);
        }
        word << (self.at % 8) >> (32 - count)
    }

    fn take(&mut self, count: u32) -> u32 {
        let value = self.peek(count);
        self.at += count as usize;
        value
    }

    /// Steps over an end-of-line code and the fill bits before it, if one comes next.
    fn end_of_line(&mut self) -> bool {
        let start = self.at;
        while self.at < self.data.len() * 8 && self.peek(1) == 0 {
            self.at += 1;
        }
        if self.at - start >= 11 && self.peek(1) == 1 {
            self.at += 1;
            return true;
        }
        self.at = start;
        false
    }

    /// A whole run: make-up codes and the terminating code after them.
    fn run(&mut self, table: &[(u16, u8)], most: usize) -> Result<usize, Error> {
        let mut total = 0;
        loop {
            let (run, length) = table[self.peek(LONGEST) as usize];
            if length == 0 || self.at >= self.data.len() * 8 {
                return Err(damaged());
            }
            self.at += usize::from(length);
            total += usize::from(run);
            if total > most {
                return Err(damaged());
            }
            if run < 64 {
                return Ok(total);
            }
        }
    }
}

/// How a two-dimensional line goes on.
enum Mode {
    Pass,
    Horizontal,
    Vertical(isize),
}

fn mode(bits: &mut Bits<'_>) -> Result<Mode, Error> {
    let next = bits.peek(7);
    let (mode, length) = if next >= 0b100_0000 {
        (Mode::Vertical(0), 1)
    } else if next >= 0b011_0000 {
        (Mode::Vertical(1), 3)
    } else if next >= 0b010_0000 {
        (Mode::Vertical(-1), 3)
    } else if next >= 0b001_0000 {
        (Mode::Horizontal, 3)
    } else if next >= 0b000_1000 {
        (Mode::Pass, 4)
    } else if next >= 0b000_0110 {
        (Mode::Vertical(2), 6)
    } else if next >= 0b000_0100 {
        (Mode::Vertical(-2), 6)
    } else if next == 0b000_0011 {
        (Mode::Vertical(3), 7)
    } else if next == 0b000_0010 {
        (Mode::Vertical(-3), 7)
    } else {
        return Err(damaged());
    };
    bits.at += length;
    Ok(mode)
}

/// The places where a line changes colour, from white first, coded against the line above.
fn two_dimensional(
    bits: &mut Bits<'_>,
    above: &[usize],
    width: usize,
    white: &[(u16, u8)],
    black: &[(u16, u8)],
    line: &mut Vec<usize>,
) -> Result<(), Error> {
    // Before the line's first place; 0 stands for the place to its left until then.
    let mut a0 = 0usize;
    let mut started = false;
    let mut is_black = false;
    let mut b = 0usize;
    while a0 < width {
        if line.len() > width * 2 + 4 || bits.at >= bits.data.len() * 8 {
            return Err(damaged());
        }
        // The first change above to the right of a0 that turns away from a0's colour.
        let right = |place: usize| place > a0 || !started && place == 0;
        while b > 0 && right(above[b - 1]) {
            b -= 1;
        }
        while b < above.len() && !right(above[b]) {
            b += 1;
        }
        let mut b1 = b;
        if b1 % 2 != usize::from(is_black) {
            b1 += 1;
        }
        let b1_place = above.get(b1).copied().unwrap_or(width);
        match mode(bits)? {
            Mode::Pass => {
                a0 = above.get(b1 + 1).copied().unwrap_or(width);
            }
            Mode::Horizontal => {
                let (first, second) = if is_black {
                    (black, white)
                } else {
                    (white, black)
                };
                let a1 = a0 + bits.run(first, width)?;
                let a2 = a1 + bits.run(second, width)?;
                if a2 > width {
                    return Err(damaged());
                }
                line.push(a1);
                line.push(a2);
                a0 = a2;
            }
            Mode::Vertical(offset) => {
                let a1 = b1_place
                    .checked_add_signed(offset)
                    .filter(|&a1| a1 <= width && a1 >= a0)
                    .ok_or_else(damaged)?;
                line.push(a1);
                a0 = a1;
                is_black = !is_black;
            }
        }
        started = true;
    }
    Ok(())
}

fn one_dimensional(
    bits: &mut Bits<'_>,
    width: usize,
    white: &[(u16, u8)],
    black: &[(u16, u8)],
    line: &mut Vec<usize>,
) -> Result<(), Error> {
    let mut at = 0;
    let mut is_black = false;
    while at < width {
        if line.len() > width * 2 + 4 {
            return Err(damaged());
        }
        at += bits.run(if is_black { black } else { white }, width - at)?;
        line.push(at);
        is_black = !is_black;
    }
    Ok(())
}

/// `rows` rows of `width` pixels, a bit each, 1 for black, each row in whole bytes.
/// `options` is TIFF's T4Options; `reversed` is a fill order from the low bit up.
pub(crate) fn decode(
    data: &[u8],
    compression: u32,
    options: u32,
    reversed: bool,
    width: usize,
    rows: usize,
) -> Result<Vec<u8>, Error> {
    // Made once: a picture can have a strip to every row.
    static TABLES: LazyLock<[Vec<(u16, u8)>; 2]> = LazyLock::new(|| [table(WHITE), table(BLACK)]);
    let [white, black] = &*TABLES;
    let mut bits = Bits {
        data,
        at: 0,
        reversed,
    };
    let row_bytes = width.div_ceil(8);
    let mut out = vec![0u8; row_bytes * rows];
    let mut above: Vec<usize> = vec![width, width];
    let mut line = Vec::new();
    for row in out.chunks_exact_mut(row_bytes) {
        line.clear();
        let two = match compression {
            2 => {
                bits.at = bits.at.div_ceil(8) * 8;
                false
            }
            3 => {
                bits.end_of_line();
                options & 1 != 0 && bits.take(1) == 0
            }
            _ => true,
        };
        if two {
            two_dimensional(&mut bits, &above, width, white, black, &mut line)?;
        } else {
            one_dimensional(&mut bits, width, white, black, &mut line)?;
        }
        for pair in line.chunks(2) {
            let from = pair[0];
            let to = pair.get(1).copied().unwrap_or(width).min(width);
            for x in from..to {
                row[x / 8] |= 0x80 >> (x % 8);
            }
        }
        above.clear();
        above.extend_from_slice(&line);
        above.extend_from_slice(&[width, width]);
    }
    Ok(out)
}
