//! Strict DAG-CBOR decoding. The property every test here leans on: a decoded input re-encodes to
//! exactly the input bytes, and every other input is refused with `E_DAGCBOR_DECODE`.

use guion_crypto::{dagcbor_decode, dagcbor_encode};
use guion_json::{Map, Number, Value};

fn unhex(text: &str) -> Vec<u8> {
    let text: String = text.chars().filter(|c| !c.is_whitespace()).collect();
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

fn round_trips(bytes: &[u8]) {
    let value = dagcbor_decode(bytes).unwrap_or_else(|error| panic!("{error} for {bytes:02x?}"));
    assert_eq!(dagcbor_encode(&value).unwrap(), bytes, "{value:?}");
}

fn refused(hex: &str) -> String {
    let error = dagcbor_decode(&unhex(hex)).expect_err(hex);
    assert_eq!(error.code, "E_DAGCBOR_DECODE", "{hex}: {error}");
    error.message
}

const CID: &str = "bafyriqa5k2d3t3r774geicueaed2wc2fosjwqeexfhwbptfgq7rcn5mwucnhfeuxu2nxbrch3rl6yqjlozhuswo5ln3xwjm35iftt3tpqlcgs";

/// Every JSON input of `dagcbor_vectors.rs` that encodes, decoded back.
#[test]
fn encoder_vectors_decode_and_reencode() {
    let mut inputs: Vec<String> = [
        "0",
        "23",
        "24",
        "255",
        "256",
        "65535",
        "65536",
        "4294967295",
        "4294967296",
        "18446744073709551615",
        "-1",
        "-24",
        "-25",
        "-256",
        "-257",
        "-65537",
        "-18446744073709551616",
        "null",
        "true",
        "false",
        "\"\"",
        "\"a\"",
        "\"\u{e9}\"",
        "{}",
        "[]",
        "[1,[2],{}]",
        "1.5",
        "-0.0",
        "1.0",
        "1e2",
        r#"{"bbb":0,"ab":4,"aa":3,"b":1,"a":2}"#,
        r#"{"x":{"10":1,"z":2},"a":[{"q":1,"p":2}]}"#,
        r#"{"/":{"bytes":"AQID"}}"#,
        r#"{"/":{"bytes":"AQI"}}"#,
        r#"{"/":{"bytes":"AQI="}}"#,
        r#"{"/":{"bytes":""}}"#,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    inputs.push(format!("\"{}\"", "x".repeat(24)));
    inputs.push(format!(r#"{{"/":"{CID}"}}"#));
    inputs.push(format!(r#"{{"cid":{{"/":"{CID}"}},"n":1}}"#));
    inputs.push(format!("{}{}", "[".repeat(100), "]".repeat(100)));
    for input in &inputs {
        let value: Value = guion_json::from_str(input).unwrap();
        round_trips(&dagcbor_encode(&value).unwrap());
    }
    // The CURBy chain records the encoder test hashes.
    let chains: Value = guion_json::from_str(include_str!("fixtures/twine/chains.json")).unwrap();
    for record in chains.as_array().unwrap() {
        round_trips(&dagcbor_encode(&record["data"]).unwrap());
        round_trips(&dagcbor_encode(record).unwrap());
    }
    // A decoded link and byte string have the encoder's JSON shapes.
    let link = dagcbor_decode(
        &dagcbor_encode(&guion_json::from_str::<Value>(&format!(r#"{{"/":"{CID}"}}"#)).unwrap())
            .unwrap(),
    )
    .unwrap();
    assert_eq!(link["/"].as_str(), Some(CID));
    let bytes = dagcbor_decode(&unhex("420102")).unwrap();
    assert_eq!(bytes["/"]["bytes"].as_str(), Some("AQI="));
    // Integers are integer text; floats keep a point or an exponent.
    assert_eq!(
        dagcbor_decode(&unhex("fb4000000000000000"))
            .unwrap()
            .to_string(),
        "2.0"
    );
    assert_eq!(dagcbor_decode(&unhex("02")).unwrap().to_string(), "2");
    assert_eq!(
        dagcbor_decode(&unhex("fb8000000000000000"))
            .unwrap()
            .to_string(),
        "-0.0"
    );
}

#[test]
fn rule_1_non_shortest_arguments() {
    refused("1817"); // 23 in one extra byte
    refused("190017"); // 23 in two
    refused("1a000000ff");
    refused("1b00000000ffffffff");
    refused("3817"); // negative
    refused("7801 61"); // text length
    refused("5801 00"); // byte length
    refused("9801 00"); // array length
    refused("b801 6161 00"); // map length
    refused("d9002a 4500 01711400".replace(' ', "").as_str()); // tag 42 in two bytes
}

#[test]
fn rule_2_indefinite_lengths_and_break() {
    refused("9f01ff");
    refused("bf616101ff");
    refused("5f4101ff");
    refused("7f6161ff");
    refused("ff");
    refused("1f");
}

#[test]
fn rule_3_map_keys() {
    let message = refused("a10101"); // integer key
    assert!(message.contains("byte 1"), "{message}");
    refused("a1410101"); // byte string key
    refused("a2616202616101"); // b before a
    refused("a262616101616102"); // "aa" (longer) before "b"
    refused("a2616101616102"); // duplicate
}

#[test]
fn rule_4_tags() {
    refused("c249010000000000000000"); // bignum tag 2
    refused("c349010000000000000000"); // bignum tag 3
    refused("c11a00000000"); // epoch time
    refused("d82a6161"); // tag 42 around text
    refused("d82a4101"); // without the 0x00 prefix
    refused("d82a4100"); // 0x00 and no CID
    refused("d82a450002711400"); // CID version 2
    refused("d82a4600017114020a"); // digest length 2, one byte present
}

#[test]
fn rule_5_floats() {
    refused("f93c00"); // half
    refused("fa3f800000"); // single
    refused("fb7ff8000000000000"); // NaN
    refused("fb7ff0000000000000"); // infinity
    refused("fbfff0000000000000"); // -infinity
}

#[test]
fn rule_6_simple_values() {
    refused("f7"); // undefined
    refused("e0");
    refused("f3");
    refused("f820");
    refused("f814"); // false spelled in two bytes
    refused("fc");
}

#[test]
fn rule_7_utf8() {
    let message = refused("6261ff");
    assert!(message.contains("byte 2"), "{message}");
    refused("63eda080"); // a surrogate
    refused("a162c328 00".replace(' ', "").as_str()); // invalid key
}

#[test]
fn rule_8_trailing_empty_truncated() {
    let message = refused("0101");
    assert!(message.contains("byte 1"), "{message}");
    refused("");
    refused("19 01".replace(' ', "").as_str());
    refused("62 61".replace(' ', "").as_str());
    refused("82 01".replace(' ', "").as_str());
    refused("a1 6161".replace(' ', "").as_str());
    refused("fb 0000".replace(' ', "").as_str());
    refused("5b ffffffffffffffff".replace(' ', "").as_str()); // absurd length
    refused("9b ffffffffffffffff".replace(' ', "").as_str());
}

#[test]
fn rule_9_depth() {
    // 128 nested arrays around null encode and decode; 129 do neither.
    let ok = [vec![0x81; 128], vec![0xf6]].concat();
    round_trips(&ok);
    let deep = [vec![0x81; 129], vec![0xf6]].concat();
    assert_eq!(dagcbor_decode(&deep).unwrap_err().code, "E_DAGCBOR_DECODE");
    let mut value = Value::Null;
    for _ in 0..129 {
        value = Value::Array(vec![value]);
    }
    assert!(dagcbor_encode(&value).is_err());
    // Far deeper is refused, not a crash.
    let huge = [vec![0x81; 100_000], vec![0xf6]].concat();
    assert_eq!(dagcbor_decode(&huge).unwrap_err().code, "E_DAGCBOR_DECODE");
}

#[test]
fn rule_10_slash_key() {
    refused("a1612f01"); // {"/": 1}
    refused("a1612f6162"); // {"/": "b"}, which JSON would read as a link
                           // The decoded JSON of a link is never confused with a map: a map with "/" never decodes.
}

#[test]
fn rule_11_integer_range() {
    // The widest integers CBOR major types 0 and 1 hold decode; anything wider needs a bignum tag.
    round_trips(&unhex("1bffffffffffffffff"));
    round_trips(&unhex("3bffffffffffffffff"));
    refused("c250010000000000000000000000000000");
}

// ---- seeded random values ---------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // splitmix64
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

const EDGE_FLOATS: [f64; 12] = [
    0.0,
    -0.0,
    2.0,
    -2.0,
    0.1,
    5e-324,
    -5e-324,
    2.2250738585072014e-308,
    2.225073858507201e-308,
    1.7976931348623157e308,
    -1.7976931348623157e308,
    1e-7,
];

fn random_text(rng: &mut Rng) -> String {
    const PIECES: [&str; 10] = ["a", "z", "é", "€", "😀", "𝄞", "\u{0}", "\"", "/", "Ω"];
    (0..rng.below(8))
        .map(|_| PIECES[rng.below(PIECES.len() as u64) as usize])
        .collect()
}

fn random_cid(rng: &mut Rng) -> String {
    let mut bytes = vec![0x01, 0x71, 0x12, 0x20];
    for _ in 0..32 {
        bytes.push(rng.next() as u8);
    }
    format!("b{}", base32_lower(&bytes))
}

fn base32_lower(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::new();
    let (mut buffer, mut bits) = (0u32, 0u32);
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            out.push(ALPHABET[((buffer >> (bits - 5)) & 31) as usize] as char);
            bits -= 5;
        }
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn random_value(rng: &mut Rng, depth: u32) -> Value {
    let leaf_only = depth >= 8;
    match rng.below(if leaf_only { 8 } else { 10 }) {
        0 => Value::Null,
        1 => Value::Bool(rng.below(2) == 1),
        2 => {
            let edges: [i128; 8] = [
                0,
                -1,
                23,
                24,
                (1 << 64) - 1,
                -(1 << 64),
                (1 << 32),
                -(1 << 32) - 1,
            ];
            let n = if rng.below(2) == 0 {
                edges[rng.below(8) as usize]
            } else {
                i128::from(rng.next() as i64) >> rng.below(64)
            };
            Value::Number(Number::from_i128(n).unwrap())
        }
        3 => {
            let float = if rng.below(2) == 0 {
                EDGE_FLOATS[rng.below(EDGE_FLOATS.len() as u64) as usize]
            } else {
                loop {
                    let candidate = f64::from_bits(rng.next());
                    if candidate.is_finite() {
                        break candidate;
                    }
                }
            };
            Value::Number(Number::from_f64(float).unwrap())
        }
        4 | 5 => Value::String(random_text(rng)),
        6 => {
            let bytes: Vec<u8> = (0..rng.below(40)).map(|_| rng.next() as u8).collect();
            let mut inner = Map::new();
            inner.insert("bytes".to_owned(), Value::String(base64(&bytes)));
            let mut outer = Map::new();
            outer.insert("/".to_owned(), Value::Object(inner));
            Value::Object(outer)
        }
        7 => {
            let mut outer = Map::new();
            outer.insert("/".to_owned(), Value::String(random_cid(rng)));
            Value::Object(outer)
        }
        8 => Value::Array(
            (0..rng.below(5))
                .map(|_| random_value(rng, depth + 1))
                .collect(),
        ),
        _ => {
            let mut map = Map::new();
            for _ in 0..rng.below(5) {
                let mut key = random_text(rng);
                if key == "/" {
                    key.push('k');
                }
                map.insert(key, random_value(rng, depth + 1));
            }
            Value::Object(map)
        }
    }
}

/// With `GUION_DAGCBOR_DUMP` set to a path, also writes each encoding and its decoded value, one
/// `hex<TAB>json` line each, for the verification script to decode with an independent
/// implementation and compare.
#[test]
fn seeded_random_round_trip() {
    let mut rng = Rng(0x5eed_da90_cb0e);
    let mut dump = String::new();
    for _ in 0..10_000 {
        let value = random_value(&mut rng, 0);
        let bytes = dagcbor_encode(&value).unwrap();
        let decoded = dagcbor_decode(&bytes).unwrap();
        assert_eq!(dagcbor_encode(&decoded).unwrap(), bytes, "{value:?}");
        let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
        dump.push_str(&format!("{hex}\t{decoded}\n"));
    }
    if let Ok(path) = std::env::var("GUION_DAGCBOR_DUMP") {
        std::fs::write(path, dump).unwrap();
    }
}

#[test]
fn seeded_mutations_are_refused_or_exact() {
    let mut rng = Rng(0x0dd_b17e);
    let mut checked = 0u64;
    for _ in 0..2_000 {
        let value = random_value(&mut rng, 4);
        let bytes = dagcbor_encode(&value).unwrap();
        for position in 0..bytes.len() {
            for replacement in 0..=255u8 {
                if replacement == bytes[position] {
                    continue;
                }
                let mut changed = bytes.clone();
                changed[position] = replacement;
                if let Ok(decoded) = dagcbor_decode(&changed) {
                    assert_eq!(
                        dagcbor_encode(&decoded).unwrap(),
                        changed,
                        "position {position} of {bytes:02x?}"
                    );
                }
                checked += 1;
            }
        }
        // Every one-byte truncation is refused: a complete item never ends early.
        assert!(dagcbor_decode(&bytes[..bytes.len() - 1]).is_err());
    }
    assert!(checked > 100_000);
}
