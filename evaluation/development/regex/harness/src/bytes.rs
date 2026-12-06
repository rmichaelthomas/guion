//! Function-level timing of byte and substring search: the `memchr` crate against
//! `guion-bytes-search`, best of N, on rebar's English text and the frames CSV.

use std::fmt::Write as _;
use std::hint::black_box;
use std::time::Instant;

fn best(runs: usize, mut f: impl FnMut() -> usize) -> f64 {
    let mut best = f64::MAX;
    let mut sink = 0;
    for _ in 0..runs {
        let start = Instant::now();
        sink += f();
        best = best.min(start.elapsed().as_secs_f64());
    }
    black_box(sink);
    best * 1e3
}

pub fn run(data: &str, csv: &str, out: &str, runs: usize) {
    let text = std::fs::read(format!("{data}/haystacks/opensubtitles/en-sampled.txt")).unwrap();
    let mut big = Vec::new();
    while big.len() < 8 << 20 {
        big.extend_from_slice(&text);
    }
    let csv_data = std::fs::read(csv).unwrap_or_else(|_| big.clone());
    let mut tail = big.clone();
    tail.extend_from_slice(b"\x01needle-at-the-very-end");
    let mut front = vec![2u8];
    front.extend_from_slice(&big);
    let mut dense = Vec::new();
    while dense.len() < 7 << 20 {
        dense.extend_from_slice(b"the quick brown fox jumps over the lazy dog,0123456789;\n");
    }
    dense.extend_from_slice(b"needle-at-the-very-end");
    let lanes: Vec<(&str, Box<dyn Fn() -> usize>, Box<dyn Fn() -> usize>)> = {
        let (b1, b2, b3, b4) = (tail.clone(), tail.clone(), tail.clone(), tail.clone());
        let (c1, c2, c3, c4) = (csv_data.clone(), csv_data.clone(), csv_data.clone(), csv_data.clone());
        let (c1b, c2b) = (csv_data.clone(), csv_data.clone());
        let (t1, t2, t3, t4, t5, t6) = (tail.clone(), tail.clone(), tail.clone(), tail.clone(), front.clone(), big.clone());
        vec![
            ("find_byte_rare_tail", Box::new(move || memchr::memchr(1u8, &b1).unwrap()), {
                let b = b2;
                Box::new(move || guion_bytes_search::find_byte(1u8, &b).unwrap())
            }),
            ("find_byte2_miss", Box::new({ let b = b3.clone(); move || memchr::memchr2(3u8, 4u8, &b).map_or(0, |x| x) }), {
                let b = b3;
                Box::new(move || guion_bytes_search::find_byte2(3u8, 4u8, &b).map_or(0, |x| x))
            }),
            ("find_byte3_miss", Box::new({ let b = b4.clone(); move || memchr::memchr3(3u8, 4u8, 5u8, &b).map_or(0, |x| x) }), {
                let b = b4;
                Box::new(move || guion_bytes_search::find_byte3(3u8, 4u8, 5u8, &b).map_or(0, |x| x))
            }),
            ("rfind_byte", Box::new({ let b = t5.clone(); move || memchr::memrchr(2u8, &b).unwrap() }), {
                let b = t5;
                Box::new(move || guion_bytes_search::rfind_byte(2u8, &b).unwrap())
            }),
            ("find_byte_iter_comma", Box::new(move || memchr::memchr_iter(b',', &c1).count()), {
                Box::new(move || guion_bytes_search::find_byte_iter(b',', &c2).count())
            }),
            ("find_byte_iter_sum_comma", Box::new({ let c = c1b.clone(); move || memchr::memchr_iter(b',', &c).map(|p| p & 7).sum() }), {Box::new({ let c = c2b.clone(); move || guion_bytes_search::find_byte_iter(b',', &c).map(|p| p & 7).sum() })}),
            ("find_byte_iter_newline", Box::new({ let c = c3.clone(); move || memchr::memchr_iter(b'\n', &c).count() }), {
                Box::new(move || guion_bytes_search::find_byte_iter(b'\n', &c4).count())
            }),
            ("find_substring_tail", Box::new({ let t = t1.clone(); move || memchr::memmem::find(&t, b"needle-at-the-very-end").unwrap() }), {
                Box::new(move || guion_bytes_search::find(&t2, b"needle-at-the-very-end").unwrap())
            }),
            ("find_substring_miss_phrase", Box::new({ let t = t3.clone(); move || memchr::memmem::find(&t, b"Sherlock Holmesx").map_or(0, |x| x) }), {
                Box::new(move || guion_bytes_search::find(&t4, b"Sherlock Holmesx").map_or(0, |x| x))
            }),
            ("find_iter_common_word", Box::new({ let t = t6.clone(); move || memchr::memmem::find_iter(&t, b"the ").count() }), {
                Box::new(move || guion_bytes_search::find_iter(&t6.clone(), b"the ").count())
            }),
            ("find_iter_phrase", Box::new({ let t = big.clone(); move || memchr::memmem::find_iter(&t, b"Sherlock Holmes").count() }), {
                let t = big.clone();
                Box::new(move || guion_bytes_search::find_iter(&t, b"Sherlock Holmes").count())
            }),
            ("find_dense_false_candidates", Box::new({ let t = dense.clone(); move || memchr::memmem::find(&t, b"dog,0123456789;\nneedle").unwrap() }), {
                let t = dense.clone();
                Box::new(move || guion_bytes_search::find(&t, b"dog,0123456789;\nneedle").unwrap())
            }),
            ("find_iter_fox", Box::new({ let t = dense.clone(); move || memchr::memmem::find_iter(&t, b"fox").count() }), {
                let t = dense.clone();
                Box::new(move || guion_bytes_search::find_iter(&t, b"fox").count())
            }),
            ("count_byte_direct", Box::new({ let c = c1b.clone(); move || memchr::memchr_iter(b',', &c).count() }), {
                let c = c2b.clone();
                Box::new(move || guion_bytes_search::count_byte(b',', &c))
            }),
        ]
    };
    let mut json = String::from("{\n  \"runs\": ");
    let _ = write!(json, "{runs},\n  \"lanes\": [\n");
    for (index, (name, memchr_side, ours)) in lanes.iter().enumerate() {
        let a = best(runs, || (0..10).map(|_| memchr_side()).sum());
        let b = best(runs, || (0..10).map(|_| ours()).sum());
        println!("{name:32} memchr {a:9.3} ms   ours {b:9.3} ms   ratio {:.2}", b / a);
        if index > 0 {
            json.push_str(",\n");
        }
        let _ = write!(json, "    {{\"name\": \"{name}\", \"memchr_ms\": {a:.4}, \"guion_ms\": {b:.4}}}");
    }
    json.push_str("\n  ]\n}\n");
    std::fs::write(out, json).unwrap();
}
