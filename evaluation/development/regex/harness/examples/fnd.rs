use std::time::Instant;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let unit = "the quick brown fox jumps over the lazy dog,0123456789;\n";
    let mut text = unit.to_string();
    for _ in 0..17 { text = text.clone() + &text; }
    let h = text.as_bytes();
    let needle = a[1].as_bytes();
    for _ in 0..5 {
        let t = Instant::now();
        let mut n = 0;
        for _ in 0..30 { n += guion_bytes_search::find_iter(h, needle).count(); }
        let ours = t.elapsed();
        let t = Instant::now();
        let mut m = 0;
        for _ in 0..30 { m += memchr::memmem::find_iter(h, needle).count(); }
        let theirs = t.elapsed();
        println!("{n} {m} ours {ours:?} memchr {theirs:?} ratio {:.2}", ours.as_secs_f64() / theirs.as_secs_f64());
    }
}
