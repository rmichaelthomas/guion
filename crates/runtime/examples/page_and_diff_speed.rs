// Speed of std:page and std:diff with the interpreter alone (`Runtime::vm_only`) and with machine
// code on (`Runtime::new`), through an embedder that keeps the compiled program loaded:
//
// - `page_read_bytes` of an article page of one megabyte, HTML parse included;
// - `diff_words` of two texts of 10,000 words with 200 scattered edits.
//
// Both inputs are made here from a fixed linear congruential sequence. Each is run 11 times; median
// and worst per call. Run with `cargo run --release --example page_and_diff_speed -p guion-runtime`.
// Given a `.gu` file and function names, it times each `fn name() -> Int` of that file instead.
use guion_compiler::compile_project_with_roots;
use guion_model::Value;
use guion_runtime::{HostPolicy, Instance, Runtime};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

const PROGRAM: &str = r#"import "std:diff"
import "std:page"

fn page(source: Bytes) -> Int:
    let read = unwrap(page_read_bytes(source, "https://speed.example/article.html"))
    return len(read.blocks)

fn words(old: Text, new: Text) -> Int:
    return len(diff_words(old, new).steps)

fn main() -> Int:
    return 0
"#;

struct Sequence(u64);
impl Sequence {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 = (self.0 * 1_103_515_245 + 12_345) % 2_147_483_648;
        (self.0 >> 8) % limit
    }
}

const WORDS: [&str; 40] = [
    "the", "river", "carries", "a", "small", "boat", "past", "old", "mills", "and", "gardens",
    "where", "people", "still", "gather", "in", "evening", "light", "to", "talk", "about",
    "weather", "harvest", "prices", "or", "news", "from", "town", "while", "children", "run",
    "between", "stone", "walls", "until", "someone", "calls", "them", "home", "again",
];

fn sentence(sequence: &mut Sequence, words: u64) -> String {
    let mut out = String::new();
    for index in 0..words {
        if index > 0 {
            out.push(' ');
        }
        out.push_str(WORDS[sequence.below(40) as usize]);
    }
    out.push('.');
    out
}

/// An article as sites publish them: a header, a menu and a footer round paragraphs with links and
/// emphasis, headings, lists, pictures and tables, with the class names and wrappers real pages have.
fn article(size: usize) -> String {
    let mut sequence = Sequence(42);
    let mut out = String::from("<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><title>An article</title><meta property=\"og:title\" content=\"An article\"><script type=\"application/ld+json\">{\"@type\":\"Article\",\"headline\":\"An article\",\"datePublished\":\"2026-01-01\"}</script></head><body class=\"page\"><header class=\"site\"><nav><ul>");
    for index in 0..40 {
        out.push_str(&format!(
            "<li class=\"menu-item\"><a href=\"/section/{index}\">Section {index}</a></li>"
        ));
    }
    out.push_str(
        "</ul></nav></header><main id=\"content\" class=\"article-body\"><h1>An article</h1>",
    );
    let mut part = 0;
    while out.len() < size {
        part += 1;
        out.push_str(&format!(
            "<h2 id=\"part-{part}\" class=\"heading\">{}</h2>\n",
            sentence(&mut sequence, 5)
        ));
        for _ in 0..6 {
            out.push_str(&format!(
                "<p class=\"text\">{} <a class=\"link\" href=\"/wiki/{}\" title=\"more\">{}</a> {} <em>{}</em> {} <strong>{}</strong><sup class=\"note\"><a href=\"#n{part}\">[{part}]</a></sup></p>\n",
                sentence(&mut sequence, 24),
                part * 7,
                sentence(&mut sequence, 2),
                sentence(&mut sequence, 18),
                sentence(&mut sequence, 2),
                sentence(&mut sequence, 14),
                sentence(&mut sequence, 3),
            ));
        }
        out.push_str("<ul class=\"list\">");
        for _ in 0..5 {
            out.push_str(&format!("<li>{}</li>", sentence(&mut sequence, 9)));
        }
        out.push_str("</ul>\n");
        out.push_str(&format!("<figure class=\"picture\"><img src=\"/img/{part}.jpg\" alt=\"{}\" width=\"800\" height=\"600\"><figcaption>{}</figcaption></figure>\n", sentence(&mut sequence, 4), sentence(&mut sequence, 8)));
        if part % 4 == 0 {
            out.push_str("<table class=\"data\"><thead><tr><th scope=\"col\">Name</th><th scope=\"col\">Amount</th><th scope=\"col\">Note</th></tr></thead><tbody>");
            for row in 0..8 {
                out.push_str(&format!(
                    "<tr><td>Row {row}</td><td>{}</td><td>{}</td></tr>",
                    sequence.below(1000),
                    sentence(&mut sequence, 4)
                ));
            }
            out.push_str("</tbody></table>\n");
        }
    }
    out.push_str(
        "</main><footer class=\"site\"><p>The footer of the page.</p></footer></body></html>",
    );
    out
}

fn two_texts(words: usize, edits: usize) -> (String, String) {
    let mut sequence = Sequence(7);
    let old: Vec<String> = (0..words)
        .map(|index| {
            let word = WORDS[sequence.below(40) as usize];
            if index % 12 == 11 {
                format!("{word}.")
            } else {
                word.to_owned()
            }
        })
        .collect();
    let mut new = old.clone();
    let gap = words / edits;
    for edit in (0..edits).rev() {
        let at = edit * gap + sequence.below(gap as u64) as usize;
        match edit % 3 {
            0 => new[at] = "changed".to_owned(),
            1 => {
                new.remove(at);
            }
            _ => new.insert(at, "added".to_owned()),
        }
    }
    (old.join(" "), new.join(" "))
}

fn load(runtime: &Runtime, source: &str) -> Instance {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let dir = std::env::temp_dir().join(format!("guion-page-speed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("main.gu"), source).unwrap();
    let artifact = compile_project_with_roots(
        &dir.join("main.gu"),
        &dir,
        Some(&root.join("language/stdlib")),
        &HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{error:?}"));
    let _ = std::fs::remove_dir_all(&dir);
    let policy = HostPolicy {
        instruction_limit: 50_000_000_000,
        allocation_limit_bytes: match std::env::var("ALLOCATION_LIMIT_MB") {
            Ok(limit) => limit.parse::<usize>().unwrap() << 20,
            Err(_) => 8 << 30,
        },
        ..HostPolicy::default()
    };
    runtime
        .load(artifact, policy)
        .unwrap_or_else(|error| panic!("{}: {}", error.code, error.message))
}

fn timed(
    instance: &mut Instance,
    name: &str,
    args: &[Value],
    runs: usize,
) -> (Value, Duration, Duration) {
    let mut times = Vec::new();
    let mut last = Value::Unit;
    for _ in 0..runs {
        let args = args.to_vec();
        let started = Instant::now();
        last = instance
            .invoke(name, args)
            .unwrap_or_else(|error| panic!("{name}: {}: {}", error.code, error.message));
        times.push(started.elapsed());
    }
    times.sort();
    (last, times[runs / 2], times[runs - 1])
}

fn ms(duration: Duration) -> String {
    format!("{:.1}", duration.as_secs_f64() * 1e3)
}

fn main() {
    let given: Vec<String> = std::env::args().skip(1).collect();
    if let Some((file, names)) = given.split_first() {
        let source = std::fs::read_to_string(Path::new(file)).unwrap();
        let mut instance = load(&Runtime::vm_only(), &source);
        for name in names {
            let (value, median, worst) = timed(&mut instance, name, &[], 3);
            println!("{name}: {value} in {} ms (worst {})", ms(median), ms(worst));
        }
        return;
    }
    let page = article(1_000_000);
    let (old, new) = two_texts(10_000, 200);
    println!("| row | mode | median ms | worst ms |");
    println!("|---|---|---|---|");
    for (mode, runtime) in [
        ("interpreter only", Runtime::vm_only()),
        ("machine code on", Runtime::new()),
    ] {
        let mut instance = load(&runtime, PROGRAM);
        let (blocks, median, worst) = timed(
            &mut instance,
            "page",
            &[Value::Bytes(page.as_bytes().to_vec().into())],
            11,
        );
        println!(
            "| page_read_bytes, an article of {} bytes ({blocks} blocks) | {mode} | {} | {} |",
            page.len(),
            ms(median),
            ms(worst)
        );
        let (steps, median, worst) = timed(
            &mut instance,
            "words",
            &[
                Value::Text(old.as_str().into()),
                Value::Text(new.as_str().into()),
            ],
            11,
        );
        println!(
            "| diff_words, 10,000 words with 200 edits ({steps} steps) | {mode} | {} | {} |",
            ms(median),
            ms(worst)
        );
    }
}
