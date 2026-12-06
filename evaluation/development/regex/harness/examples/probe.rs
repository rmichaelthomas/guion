fn min_limit(p: &str) -> usize {
    let (mut lo, mut hi) = (0usize, 1 << 26);
    while lo + 1 < hi {
        let mid = (lo + hi) / 2;
        if regex::RegexBuilder::new(p).size_limit(mid).build().is_ok() { hi = mid } else { lo = mid }
    }
    hi
}
fn main() {
    for p in [".", ".{1,100}", ".{1,2500}", "(?-u:.){1,2500}", "a{1,2500}", "\\w{1,1}", "a{1,10}", "a"] {
        println!("{p:20} {}", min_limit(p));
    }
}
