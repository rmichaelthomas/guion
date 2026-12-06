use guion_bytes_search::*;

struct Rng(u64);
impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

fn naive_find(haystack: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from + needle.len() > haystack.len() {
        return None;
    }
    (from..=haystack.len() - needle.len()).find(|&at| &haystack[at..at + needle.len()] == needle)
}

fn naive_iter(haystack: &[u8], needle: &[u8]) -> Vec<usize> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(found) = naive_find(haystack, needle, at) {
        out.push(found);
        at = found + needle.len();
    }
    out
}

#[test]
fn single_bytes_match_a_scan_at_every_length_and_position() {
    let mut rng = Rng(0x1234_5678_9abc_def1);
    for length in 0..200 {
        let haystack: Vec<u8> = (0..length).map(|_| rng.below(5) as u8).collect();
        for needle in 0..6u8 {
            let want = haystack.iter().position(|&b| b == needle);
            assert_eq!(find_byte(needle, &haystack), want);
            let want_last = haystack.iter().rposition(|&b| b == needle);
            assert_eq!(rfind_byte(needle, &haystack), want_last);
            assert_eq!(
                count_byte(needle, &haystack),
                haystack.iter().filter(|&&b| b == needle).count()
            );
            let other = (needle + 1) % 6;
            let want2 = haystack.iter().position(|&b| b == needle || b == other);
            assert_eq!(find_byte2(needle, other, &haystack), want2);
            let want2r = haystack.iter().rposition(|&b| b == needle || b == other);
            assert_eq!(rfind_byte2(needle, other, &haystack), want2r);
            let third = (needle + 2) % 6;
            let want3 = haystack
                .iter()
                .position(|&b| b == needle || b == other || b == third);
            assert_eq!(find_byte3(needle, other, third, &haystack), want3);
            let want3r = haystack
                .iter()
                .rposition(|&b| b == needle || b == other || b == third);
            assert_eq!(rfind_byte3(needle, other, third, &haystack), want3r);
            let all: Vec<usize> = (0..haystack.len())
                .filter(|&i| haystack[i] == needle)
                .collect();
            assert_eq!(find_byte_iter(needle, &haystack).collect::<Vec<_>>(), all);
            let mut back: Vec<usize> = find_byte_iter(needle, &haystack).rev().collect();
            back.reverse();
            assert_eq!(back, all);
        }
    }
}

#[test]
fn a_hit_in_every_position_of_a_long_buffer_is_found() {
    for length in [31usize, 32, 33, 63, 64, 65, 255, 256, 257, 1000] {
        for position in 0..length {
            let mut buffer = vec![b'a'; length];
            buffer[position] = b'z';
            assert_eq!(find_byte(b'z', &buffer), Some(position));
            assert_eq!(rfind_byte(b'z', &buffer), Some(position));
            assert_eq!(count_byte(b'z', &buffer), 1);
        }
    }
}

#[test]
fn substrings_match_a_naive_search_on_small_alphabets() {
    let mut rng = Rng(0xdead_beef_cafe_f00d);
    for round in 0..40_000 {
        let alphabet = 1 + rng.below(4);
        let hay_len = rng.below(if round % 10 == 0 { 600 } else { 90 });
        let needle_len = rng.below(14);
        let haystack: Vec<u8> = (0..hay_len)
            .map(|_| b'a' + rng.below(alphabet) as u8)
            .collect();
        let needle: Vec<u8> = if rng.below(3) == 0 && hay_len > needle_len {
            let start = rng.below(hay_len - needle_len + 1);
            haystack[start..start + needle_len].to_vec()
        } else {
            (0..needle_len)
                .map(|_| b'a' + rng.below(alphabet) as u8)
                .collect()
        };
        let finder = Finder::new(&needle);
        assert_eq!(finder.find(&haystack), naive_find(&haystack, &needle, 0));
        for from in [0, 1, hay_len / 2, hay_len.saturating_sub(1)] {
            assert_eq!(
                finder.find_from(&haystack, from),
                naive_find(&haystack, &needle, from),
                "needle {needle:?} haystack {haystack:?} from {from}"
            );
        }
        if !needle.is_empty() {
            assert_eq!(
                finder.find_iter(&haystack).collect::<Vec<_>>(),
                naive_iter(&haystack, &needle),
                "needle {needle:?} haystack {haystack:?}"
            );
            assert_eq!(
                find_iter(&haystack, &needle).collect::<Vec<_>>(),
                naive_iter(&haystack, &needle)
            );
        }
        assert_eq!(find(&haystack, &needle), naive_find(&haystack, &needle, 0));
    }
}

#[test]
fn periodic_needles_and_haystacks_find_every_overlap_boundary() {
    for unit in ["ab", "aab", "abab", "aaaa", "abcab", "abaabaab"] {
        for reps in 1..8 {
            let needle = unit.repeat(reps);
            for pad in 0..6 {
                let haystack = format!(
                    "{}{}{}",
                    "a".repeat(pad),
                    unit.repeat(reps + 3),
                    "b".repeat(pad)
                );
                let finder = Finder::new(needle.as_bytes());
                assert_eq!(
                    finder.find_iter(haystack.as_bytes()).collect::<Vec<_>>(),
                    naive_iter(haystack.as_bytes(), needle.as_bytes()),
                    "{needle} in {haystack}"
                );
                assert_eq!(
                    finder.find(haystack.as_bytes()),
                    naive_find(haystack.as_bytes(), needle.as_bytes(), 0)
                );
            }
        }
    }
}

#[test]
fn the_empty_needle_matches_at_the_start_and_every_position() {
    assert_eq!(Finder::new("").find(b"abc"), Some(0));
    assert_eq!(find(b"", b""), Some(0));
    assert_eq!(find_iter(b"abc", b"").collect::<Vec<_>>(), vec![0, 1, 2, 3]);
}

#[test]
fn a_long_haystack_of_false_hits_still_finishes_quickly() {
    // Every window starts with the needle's rare byte and nearly matches: a naive scan is quadratic.
    let haystack = vec![b'a'; 2_000_000];
    let mut needle = vec![b'a'; 999];
    needle.push(b'b');
    let started = std::time::Instant::now();
    assert_eq!(Finder::new(&needle).find(&haystack), None);
    let mut haystack = haystack;
    haystack.extend_from_slice(&needle);
    assert_eq!(Finder::new(&needle).find(&haystack), Some(2_000_000));
    assert!(started.elapsed().as_secs_f64() < 2.0);
}

#[test]
fn bytes_beyond_ascii_and_nul_bytes_are_ordinary() {
    let haystack = "héllo wörld, 日本語 and 😀 emoji".as_bytes();
    for needle in ["日本語", "😀", "ö", "wörld,", "emoji", "\u{e9}llo"] {
        assert_eq!(
            find(haystack, needle.as_bytes()),
            naive_find(haystack, needle.as_bytes(), 0)
        );
    }
    let with_nul = b"abc\0def\0\0ghi";
    assert_eq!(find(with_nul, b"\0\0g"), Some(7));
    assert_eq!(find_byte(0, with_nul), Some(3));
}
