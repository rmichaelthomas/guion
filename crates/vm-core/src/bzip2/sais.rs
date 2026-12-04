//! Suffix sorting by induced sorting (Nong, Zhang and Chan's SA-IS), in linear time. The
//! block sorter of the bzip2 encoder runs it, so no input, however repetitive, can make a block
//! slow to sort.

const EMPTY: u32 = u32::MAX;

/// Sorts the suffixes of `s`, whose last symbol is a 0 that occurs nowhere else and whose
/// symbols are all below `k`. `sa` receives the start of every suffix in order; it is as long
/// as `s`.
pub fn sais(s: &[u32], sa: &mut [u32], k: usize) {
    let n = s.len();
    debug_assert_eq!(sa.len(), n);
    if n == 1 {
        sa[0] = 0;
        return;
    }
    // Type of every suffix: true for S (smaller than the next), false for L.
    let mut types = vec![false; n];
    types[n - 1] = true;
    for i in (0..n - 1).rev() {
        types[i] = s[i] < s[i + 1] || (s[i] == s[i + 1] && types[i + 1]);
    }
    let is_lms = |i: usize| i > 0 && types[i] && !types[i - 1];

    let mut counts = vec![0u32; k];
    for &c in s {
        counts[c as usize] += 1;
    }
    let mut ends = vec![0u32; k];
    let mut starts = vec![0u32; k];
    let bucket_ends = |counts: &[u32], out: &mut [u32]| {
        let mut sum = 0;
        for (o, &c) in out.iter_mut().zip(counts) {
            sum += c;
            *o = sum;
        }
    };
    // Stage 1: place the LMS suffixes at the ends of their buckets, induce, and read the LMS
    // substrings off in sorted order.
    sa.fill(EMPTY);
    bucket_ends(&counts, &mut ends);
    for i in 1..n {
        if is_lms(i) {
            let c = s[i] as usize;
            ends[c] -= 1;
            sa[ends[c] as usize] = i as u32;
        }
    }
    induce(s, sa, &types, &counts, &mut starts, &mut ends);

    let mut n1 = 0usize;
    for i in 0..n {
        let p = sa[i];
        if is_lms(p as usize) {
            sa[n1] = p;
            n1 += 1;
        }
    }
    sa[n1..].fill(EMPTY);
    // Name the LMS substrings: equal substrings share a name.
    let mut names = 0u32;
    let mut prev = EMPTY as usize;
    for i in 0..n1 {
        let pos = sa[i] as usize;
        let mut diff = false;
        if prev == EMPTY as usize {
            diff = true;
        } else {
            let mut d = 0;
            loop {
                if s[pos + d] != s[prev + d] || types[pos + d] != types[prev + d] {
                    diff = true;
                    break;
                }
                if d > 0 && (is_lms(pos + d) || is_lms(prev + d)) {
                    break;
                }
                d += 1;
            }
        }
        if diff {
            names += 1;
            prev = pos;
        }
        sa[n1 + pos / 2] = names - 1;
    }
    let mut j = n - 1;
    for i in (n1..n).rev() {
        if sa[i] != EMPTY {
            sa[j] = sa[i];
            j = j.wrapping_sub(1);
        }
    }

    // Stage 2: sort the reduced string.
    {
        let (head, tail) = sa.split_at_mut(n - n1);
        let sa1 = &mut head[..n1];
        let s1 = &tail[..];
        if (names as usize) < n1 {
            sais_reduced(s1, sa1, names as usize);
        } else {
            for (i, &c) in s1.iter().enumerate() {
                sa1[c as usize] = i as u32;
            }
        }
    }

    // Stage 3: induce the full order from the sorted LMS suffixes.
    {
        let mut j = 0;
        let (head, tail) = sa.split_at_mut(n - n1);
        for i in 1..n {
            if is_lms(i) {
                tail[j] = i as u32;
                j += 1;
            }
        }
        for i in 0..n1 {
            head[i] = tail[head[i] as usize];
        }
    }
    sa[n1..].fill(EMPTY);
    bucket_ends(&counts, &mut ends);
    for i in (0..n1).rev() {
        let p = sa[i];
        sa[i] = EMPTY;
        let c = s[p as usize] as usize;
        ends[c] -= 1;
        sa[ends[c] as usize] = p;
    }
    induce(s, sa, &types, &counts, &mut starts, &mut ends);
}

fn sais_reduced(s: &[u32], sa: &mut [u32], k: usize) {
    sais(s, sa, k);
}

fn induce(
    s: &[u32],
    sa: &mut [u32],
    types: &[bool],
    counts: &[u32],
    starts: &mut [u32],
    ends: &mut [u32],
) {
    let n = s.len();
    let mut sum = 0;
    for (o, &c) in starts.iter_mut().zip(counts) {
        *o = sum;
        sum += c;
    }
    // Induce the L-type suffixes, left to right.
    for i in 0..n {
        let p = sa[i];
        if p != EMPTY && p > 0 {
            let j = (p - 1) as usize;
            if !types[j] {
                let c = s[j] as usize;
                sa[starts[c] as usize] = j as u32;
                starts[c] += 1;
            }
        }
    }
    let mut sum = 0;
    for (o, &c) in ends.iter_mut().zip(counts) {
        sum += c;
        *o = sum;
    }
    // Induce the S-type suffixes, right to left.
    for i in (0..n).rev() {
        let p = sa[i];
        if p != EMPTY && p > 0 {
            let j = (p - 1) as usize;
            if types[j] {
                let c = s[j] as usize;
                ends[c] -= 1;
                sa[ends[c] as usize] = j as u32;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(text: &[u8]) {
        let mut s: Vec<u32> = text.iter().map(|&b| u32::from(b) + 1).collect();
        s.push(0);
        let mut sa = vec![0u32; s.len()];
        sais(&s, &mut sa, 257);
        let mut want: Vec<u32> = (0..s.len() as u32).collect();
        want.sort_by(|&a, &b| s[a as usize..].cmp(&s[b as usize..]));
        assert_eq!(sa, want, "{text:?}");
    }

    #[test]
    fn sorts_small_strings() {
        check(b"");
        check(b"a");
        check(b"aa");
        check(b"banana");
        check(b"mississippi");
        check(b"abababababab");
        check(&[0, 0, 0, 255, 255, 0, 255]);
        let mut state = 12345u32;
        for len in [5usize, 17, 100, 1000] {
            for alpha in [2u32, 3, 10, 256] {
                let v: Vec<u8> = (0..len)
                    .map(|_| {
                        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                        ((state >> 16) % alpha) as u8
                    })
                    .collect();
                check(&v);
            }
        }
        check(&vec![7u8; 500]);
    }
}
