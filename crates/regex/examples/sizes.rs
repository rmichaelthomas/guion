use guion_regex::{Flags, Regex};
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = if args.is_empty() {
        [
            "\\w",
            "\\w{2}",
            "\\pL",
            "\\p{Greek}",
            "[^a]",
            ".",
            "(?i)[a-z]",
            "\\d",
            "\\s",
            "a{100}",
            "(a|b|c)",
            "\\p{Han}",
            "\\p{Alphabetic}",
            "[\\w&&\\p{Greek}]",
            "\\w+",
            "\\W",
            "(?s).",
            "\\b",
            "\\p{Lu}",
        ]
        .map(String::from)
        .to_vec()
    } else {
        args
    };
    for p in &args {
        match Regex::with_limit(p, Flags::default(), usize::MAX) {
            Ok(r) => println!("{p:60} {}", r.compiled_size()),
            Err(e) => println!("{p:60} ERR {e}"),
        }
    }
}
