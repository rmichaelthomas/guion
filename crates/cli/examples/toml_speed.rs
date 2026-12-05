//! Lane E of the TOML build: parse speed on the largest lock file in the repository and on a generated 10 MB document.
use std::time::Instant;

fn generated() -> String {
    let mut text = String::with_capacity(11 << 20);
    let mut index = 0u64;
    while text.len() < 10 << 20 {
        index += 1;
        text.push_str(&format!("[section_{index}]\n"));
        text.push_str(&format!("name = \"entry number {index} with some text\"\n"));
        text.push_str(&format!("count = {}\n", index * 7919));
        text.push_str(&format!("ratio = {}.{}e-3\n", index % 97, index % 13));
        text.push_str("enabled = true\n");
        text.push_str(&format!(
            "when = 2026-12-{:02}T10:{:02}:00Z\n",
            1 + index % 28,
            index % 60
        ));
        text.push_str("tags = [\"alpha\", \"beta\", \"gamma\", 'delta']\n");
        text.push_str(&format!(
            "inline = {{ a = {}, b = \"x\", c = [1, 2, 3] }}\n",
            index
        ));
        text.push_str("# a comment about this section\n");
        text.push_str("path = 'C:\\some\\literal\\path'\n");
        text.push_str(&format!(
            "[section_{index}.sub]\nkey = \"\"\"multi\nline {index}\"\"\"\nhex = 0xdead_beef\n\n"
        ));
        text.push_str(&format!(
            "[[section_{index}.rows]]\nid = {index}\n[[section_{index}.rows]]\nid = {}\n\n",
            index + 1
        ));
    }
    text
}

fn best<T>(runs: usize, mut work: impl FnMut() -> T) -> f64 {
    let mut least = f64::MAX;
    for _ in 0..runs {
        let started = Instant::now();
        let result = work();
        least = least.min(started.elapsed().as_secs_f64() * 1000.0);
        std::hint::black_box(result);
    }
    least
}

fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut lock = String::new();
    for path in std::env::args().skip(1) {
        lock = std::fs::read_to_string(root.join(path)).unwrap();
    }
    let big = generated();
    println!("lock {} bytes, generated {} bytes", lock.len(), big.len());
    for (label, text, runs) in [("lock", &lock, 200usize), ("generated", &big, 5)] {
        let value = best(runs, || toml::from_str::<toml::Value>(text).unwrap());
        let edit = best(runs, || text.parse::<toml_edit::DocumentMut>().unwrap());
        println!("{label}: toml::from_str {value:.3} ms, toml_edit DocumentMut {edit:.3} ms");
    }
}
