//! The standard base64 decoding the browser VM and the Python bridge use (build 6, lane F).
//!
//! `evaluation/development/toml/fixtures/baseline-base64.tsv` records, for every input, what the `base64` crate's
//! `STANDARD.decode` answered on `main`: the decoded bytes in hex, or `none`. The test checks Guion's own decoder
//! against it. `GUION_TOML_RECORD=1` rewrites the fixture.

use std::fmt::Write as _;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

fn inputs() -> Vec<String> {
    let mut out: Vec<String> = [
        "",
        "=",
        "==",
        "A",
        "AA",
        "AAA",
        "AAAA",
        "AA==",
        "AAA=",
        "AB==",
        "AAB=",
        "AAB",
        "Zm9v",
        "Zm9vYg==",
        "Zm9vYmE=",
        "Zm9vYmFy",
        "Zm9vYg=",
        "Zm9vYg",
        "Zm9v YmFy",
        "Zm9v\nYmFy",
        "Zm9vYmFy\n",
        " Zm9v",
        "Zm9v ",
        "-_-_",
        "+/+/",
        "====",
        "A===",
        "AA=A",
        "A=AA",
        "=AAA",
        "AAAA====",
        "AAAAAAAA",
        "AAAAAA==",
        "AAAAAAA=",
        "AAAAAAB=",
        "AAAAAB==",
        "\u{e9}\u{e9}\u{e9}\u{e9}",
        "AAA\0",
        "////",
        "++++",
        "/w==",
        "/x==",
        "/+==",
        "+/8=",
        "+/9=",
        "Zg==",
        "Zh==",
        "Zm8=",
        "Zm9=",
    ]
    .iter()
    .map(|text| (*text).to_owned())
    .collect();
    const ALPHABET: &[u8] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=-_ \n";
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    for _ in 0..6000 {
        let length = (rng.next() % 24) as usize;
        let text: String = (0..length)
            .map(|_| ALPHABET[(rng.next() % ALPHABET.len() as u64) as usize] as char)
            .collect();
        out.push(text);
    }
    // Valid encodings of random bytes, then each with one character changed.
    for _ in 0..3000 {
        let length = (rng.next() % 40) as usize;
        let bytes: Vec<u8> = (0..length).map(|_| rng.next() as u8).collect();
        let encoded = encode(&bytes);
        out.push(encoded.clone());
        let mut changed = encoded.into_bytes();
        if !changed.is_empty() {
            let at = (rng.next() % changed.len() as u64) as usize;
            changed[at] = ALPHABET[(rng.next() % ALPHABET.len() as u64) as usize];
            out.push(String::from_utf8(changed).unwrap());
        }
    }
    out
}

fn encode(bytes: &[u8]) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    STANDARD.encode(bytes)
}

fn answer(text: &str) -> String {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    match STANDARD.decode(text) {
        Ok(bytes) => {
            let mut hex = String::from("ok:");
            for byte in bytes {
                let _ = write!(hex, "{byte:02x}");
            }
            hex
        }
        Err(_) => "none".to_owned(),
    }
}

#[test]
fn standard_base64_decoding_matches_the_recorded_answers() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../evaluation/development/toml/fixtures/baseline-base64.tsv");
    let mut rows = Vec::new();
    for text in inputs() {
        rows.push(format!(
            "{}\t{}",
            text.replace('\\', "\\\\").replace('\n', "\\n"),
            answer(&text)
        ));
    }
    let mut text = rows.join("\n");
    text.push('\n');
    if std::env::var_os("GUION_TOML_RECORD").is_some() {
        std::fs::write(&path, text).unwrap();
        return;
    }
    let recorded = std::fs::read_to_string(&path).unwrap();
    assert_eq!(recorded, text);
}
