//! Content lines (RFC 5545 section 3.1): splitting the input into lines and unfolding them.
//!
//! Lines end at LF; when the rest of the input has no LF, a CR ends a line instead. A line that
//! follows a line ending in LF and begins with a space or tab continues it (the line break and
//! the one whitespace character are removed). A leading UTF-8 byte order mark is skipped. Each
//! unfolded line loses its line break and any trailing whitespace (its first character is kept).

/// The unfolded content lines of `input`, in order. Blank lines are returned too (the parser
/// skips them).
pub fn unfolded(input: &[u8]) -> Vec<Vec<u8>> {
    let pieces = pieces(input);
    let mut out = Vec::new();
    let mut index = 0;
    while index < pieces.len() {
        let mut line: Vec<u8> = pieces[index].clone();
        index += 1;
        while index < pieces.len()
            && line.len() > 1
            && line.last() == Some(&b'\n')
            && matches!(pieces[index].first(), Some(b' ') | Some(b'\t'))
        {
            line.pop();
            if line.last() == Some(&b'\r') {
                line.pop();
            }
            line.extend_from_slice(&pieces[index][1..]);
            index += 1;
        }
        out.push(finish(line));
    }
    out
}

/// The input cut after each LF (or, where no LF remains, after each CR, read as LF).
fn pieces(input: &[u8]) -> Vec<Vec<u8>> {
    let mut at = 0;
    if input.len() > 2 && input.starts_with(&[0xEF, 0xBB, 0xBF]) {
        at = 3;
    }
    // Past the last LF, a CR ends a line.
    let last_lf = input.iter().rposition(|&b| b == b'\n');
    let mut out = Vec::new();
    while at < input.len() {
        let rest = &input[at..];
        let lf_remains = last_lf.is_some_and(|last| last >= at);
        let end = if lf_remains {
            rest.iter().position(|&b| b == b'\n')
        } else {
            rest.iter().position(|&b| b == b'\r')
        };
        match end {
            Some(n) => {
                let mut piece = rest[..=n].to_vec();
                if !lf_remains {
                    *piece.last_mut().unwrap() = b'\n';
                }
                out.push(piece);
                at += n + 1;
            }
            None => {
                out.push(rest.to_vec());
                at = input.len();
            }
        }
    }
    out
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\t' | b'\n' | b'\x0b' | b'\x0c' | b'\r')
}

/// Removes the line break and trailing whitespace, keeping the first character.
fn finish(mut line: Vec<u8>) -> Vec<u8> {
    if line.len() > 1 && line.last() == Some(&b'\n') {
        line.pop();
        if line.last() == Some(&b'\r') {
            line.pop();
        }
    }
    while line.len() > 1 && is_space(*line.last().unwrap()) {
        line.pop();
    }
    line
}
