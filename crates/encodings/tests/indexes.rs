//! Every pointer of every index file decodes to the code point the file gives, through every
//! decoder that can reach it. The index files are read here, independently of `build.rs`, so a
//! generation mistake cannot hide behind itself. The label table is checked against
//! `encodings.json` the same way.

use guion_encodings::{decode, decode_strict, Encoding};
use std::fs;
use std::path::PathBuf;

fn data(name: &str) -> String {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("data")
        .join(name);
    fs::read_to_string(path).unwrap()
}

fn index(name: &str) -> Vec<(u32, u32)> {
    data(&format!("index-{name}.txt"))
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .map(|line| {
            let mut fields = line.split_whitespace();
            let pointer = fields.next().unwrap().parse().unwrap();
            let code =
                u32::from_str_radix(fields.next().unwrap().trim_start_matches("0x"), 16).unwrap();
            (pointer, code)
        })
        .collect()
}

fn expect(bytes: &[u8], encoding: Encoding, code: u32, what: &str) -> usize {
    let want = char::from_u32(code).unwrap().to_string();
    let got = decode_strict(bytes, encoding)
        .unwrap_or_else(|e| panic!("{what}: {bytes:02X?} failed at {}", e.offset));
    assert_eq!(got, want, "{what}: {bytes:02X?}");
    1
}

#[test]
fn every_single_byte_pointer() {
    let mut checked = 0;
    for name in guion_encodings::single_byte_names() {
        let encoding = Encoding::for_label(name).unwrap();
        let table = index(name);
        assert!(table.len() <= 128);
        let mut defined = [false; 128];
        for (pointer, code) in table {
            defined[pointer as usize] = true;
            checked += expect(&[0x80 + pointer as u8], encoding, code, name);
        }
        // Bytes the index leaves out are errors.
        for (pointer, is_defined) in defined.iter().enumerate() {
            if !is_defined {
                assert!(
                    decode_strict(&[0x80 + pointer as u8], encoding).is_err(),
                    "{name}"
                );
            }
        }
        for byte in 0..0x80u8 {
            assert_eq!(decode(&[byte], encoding), (byte as char).to_string());
        }
    }
    // ISO-8859-8-I decodes as ISO-8859-8.
    for (pointer, code) in index("iso-8859-8") {
        checked += expect(
            &[0x80 + pointer as u8],
            Encoding::Iso8859_8I,
            code,
            "iso-8859-8-i",
        );
    }
    assert!(checked > 3000, "{checked}");
}

#[test]
fn every_gb18030_pointer_in_gbk_and_gb18030() {
    let mut checked = 0;
    for (pointer, code) in index("gb18030") {
        let lead = (pointer / 190 + 0x81) as u8;
        let trail = pointer % 190;
        let trail = (if trail < 0x3F {
            trail + 0x40
        } else {
            trail + 0x41
        }) as u8;
        checked += expect(&[lead, trail], Encoding::Gb18030, code, "gb18030");
        checked += expect(&[lead, trail], Encoding::Gbk, code, "gbk");
    }
    assert_eq!(checked, 2 * 23940);
}

fn gb18030_four(pointer: u32) -> [u8; 4] {
    let b1 = pointer / (10 * 126 * 10);
    let rest = pointer % (10 * 126 * 10);
    let b2 = rest / (10 * 126);
    let rest = rest % (10 * 126);
    let b3 = rest / 10;
    let b4 = rest % 10;
    [
        (b1 + 0x81) as u8,
        (b2 + 0x30) as u8,
        (b3 + 0x81) as u8,
        (b4 + 0x30) as u8,
    ]
}

#[test]
fn gb18030_ranges_follow_the_algorithm() {
    let ranges = index("gb18030-ranges");
    // Every range start, and the pointer before the next start.
    for window in ranges.windows(2) {
        let (start, code) = window[0];
        let (next, _) = window[1];
        expect(&gb18030_four(start), Encoding::Gb18030, code, "range start");
        let last = next - 1;
        if start != 7457 && last != 7457 && !(last > 39419 && last < 189000) {
            expect(
                &gb18030_four(next - 1),
                Encoding::Gb18030,
                code + next - 1 - start,
                "range end",
            );
        }
    }
    // The standard's fixed points.
    expect(&[0x81, 0x30, 0x81, 0x30], Encoding::Gb18030, 0x80, "first");
    expect(&gb18030_four(7457), Encoding::Gb18030, 0xE7C7, "7457");
    expect(
        &[0x84, 0x31, 0xA4, 0x39],
        Encoding::Gb18030,
        0xFFFF,
        "last BMP",
    );
    expect(
        &[0x90, 0x30, 0x81, 0x30],
        Encoding::Gb18030,
        0x10000,
        "first astral",
    );
    expect(
        &[0xE3, 0x32, 0x9A, 0x35],
        Encoding::Gb18030,
        0x10FFFF,
        "last",
    );
    // Pointers past the defined ranges are errors.
    assert!(decode_strict(&gb18030_four(39420), Encoding::Gb18030).is_err());
    assert!(decode_strict(&[0xE3, 0x32, 0x9A, 0x36], Encoding::Gb18030).is_err());
    expect(&[0x80], Encoding::Gb18030, 0x20AC, "0x80");
    // A bad fourth byte puts the second, third and fourth back.
    assert_eq!(
        decode(&[0x81, 0x30, 0x81, 0x41], Encoding::Gb18030),
        "\u{FFFD}0\u{4E04}"
    );
}

#[test]
fn every_big5_pointer() {
    let mut checked = 0;
    for (pointer, code) in index("big5") {
        let lead = (pointer / 157 + 0x81) as u8;
        if lead < 0x81 {
            continue;
        }
        let trail = pointer % 157;
        let trail = (if trail < 0x3F {
            trail + 0x40
        } else {
            trail + 0x62
        }) as u8;
        let want = match pointer {
            1133 => "\u{CA}\u{304}".to_string(),
            1135 => "\u{CA}\u{30C}".to_string(),
            1164 => "\u{EA}\u{304}".to_string(),
            1166 => "\u{EA}\u{30C}".to_string(),
            _ => char::from_u32(code).unwrap().to_string(),
        };
        assert_eq!(
            decode_strict(&[lead, trail], Encoding::Big5).unwrap(),
            want,
            "{pointer}"
        );
        checked += 1;
    }
    assert!(checked > 18000, "{checked}");
}

#[test]
fn every_jis0208_pointer_in_euc_jp_shift_jis_and_iso_2022_jp() {
    let (mut euc, mut sjis, mut iso) = (0, 0, 0);
    for (pointer, code) in index("jis0208") {
        if pointer < 94 * 94 {
            let lead = (pointer / 94 + 0xA1) as u8;
            let trail = (pointer % 94 + 0xA1) as u8;
            euc += expect(&[lead, trail], Encoding::EucJp, code, "euc-jp");
            let mut bytes = b"\x1b$B".to_vec();
            bytes.push(lead - 0x80);
            bytes.push(trail - 0x80);
            bytes.extend_from_slice(b"\x1b(B");
            iso += expect(&bytes, Encoding::Iso2022Jp, code, "iso-2022-jp");
        }
        let lead = pointer / 188;
        let lead = (if lead < 0x1F {
            lead + 0x81
        } else {
            lead + 0xC1
        }) as u8;
        let trail = pointer % 188;
        let trail = (if trail < 0x3F {
            trail + 0x40
        } else {
            trail + 0x41
        }) as u8;
        if (8836..=10715).contains(&pointer) {
            continue;
        }
        sjis += expect(&[lead, trail], Encoding::ShiftJis, code, "shift_jis");
    }
    assert!(
        euc > 6800 && sjis > 7000 && iso == euc,
        "{euc} {sjis} {iso}"
    );
    // Shift_JIS user-defined area.
    expect(&[0xF0, 0x40], Encoding::ShiftJis, 0xE000, "eudc");
}

#[test]
fn every_jis0212_pointer_in_euc_jp() {
    let mut checked = 0;
    for (pointer, code) in index("jis0212") {
        let lead = (pointer / 94 + 0xA1) as u8;
        let trail = (pointer % 94 + 0xA1) as u8;
        checked += expect(
            &[0x8F, lead, trail],
            Encoding::EucJp,
            code,
            "euc-jp jis0212",
        );
    }
    assert!(checked > 6000, "{checked}");
}

#[test]
fn every_euc_kr_pointer() {
    let mut checked = 0;
    for (pointer, code) in index("euc-kr") {
        let lead = (pointer / 190 + 0x81) as u8;
        let trail = (pointer % 190 + 0x41) as u8;
        checked += expect(&[lead, trail], Encoding::EucKr, code, "euc-kr");
    }
    assert!(checked > 17000, "{checked}");
}

#[test]
fn katakana_and_iso_2022_jp_states() {
    // Half-width katakana through EUC-JP 0x8E, Shift_JIS and ISO-2022-JP ESC ( I.
    for byte in 0xA1..=0xDFu8 {
        let code = 0xFF61 - 0xA1 + byte as u32;
        expect(&[0x8E, byte], Encoding::EucJp, code, "euc-jp katakana");
        expect(&[byte], Encoding::ShiftJis, code, "sjis katakana");
        expect(
            &[0x1B, b'(', b'I', byte - 0x80],
            Encoding::Iso2022Jp,
            code,
            "iso katakana",
        );
    }
    // Roman: backslash is the yen sign, tilde the overline.
    assert_eq!(
        decode(b"\x1b(J\\~a", Encoding::Iso2022Jp),
        "\u{A5}\u{203E}a"
    );
    // Two escapes in a row with nothing between are an error.
    assert_eq!(decode(b"\x1b(B\x1b(Ja", Encoding::Iso2022Jp), "\u{FFFD}a");
    // An unknown escape is an error and its bytes are read again as text.
    assert_eq!(decode(b"\x1b(Za", Encoding::Iso2022Jp), "\u{FFFD}(Za");
    // A lead byte at the end of the input.
    assert_eq!(decode(b"\x1b$B\x30", Encoding::Iso2022Jp), "\u{FFFD}");
    // Shift-out and shift-in are never text.
    assert!(decode_strict(b"\x0e", Encoding::Iso2022Jp).is_err());
}

#[test]
fn utf16_and_x_user_defined() {
    assert_eq!(
        decode(&[0x3D, 0xD8, 0x00, 0xDE], Encoding::Utf16Le),
        "\u{1F600}"
    );
    assert_eq!(
        decode(&[0xD8, 0x3D, 0xDE, 0x00], Encoding::Utf16Be),
        "\u{1F600}"
    );
    // A lone lead surrogate followed by a letter: the letter survives.
    assert_eq!(
        decode(&[0x3D, 0xD8, 0x41, 0x00], Encoding::Utf16Le),
        "\u{FFFD}A"
    );
    // A lone trail surrogate, and an odd byte at the end.
    assert_eq!(
        decode(&[0x00, 0xDC, 0x41], Encoding::Utf16Le),
        "\u{FFFD}\u{FFFD}"
    );
    // A byte order mark that matches is dropped.
    assert_eq!(decode(&[0xFF, 0xFE, 0x41, 0x00], Encoding::Utf16Le), "A");
    for byte in 0..=255u8 {
        let want = if byte < 0x80 {
            byte as u32
        } else {
            0xF780 + byte as u32 - 0x80
        };
        expect(&[byte], Encoding::XUserDefined, want, "x-user-defined");
    }
}

#[test]
fn utf8_follows_maximal_subparts() {
    // The standard's examples of how many U+FFFD an ill-formed sequence gives.
    assert_eq!(
        decode(b"\xF0\x80\x80", Encoding::Utf8),
        "\u{FFFD}\u{FFFD}\u{FFFD}"
    );
    assert_eq!(decode(b"\xE1\x80", Encoding::Utf8), "\u{FFFD}");
    assert_eq!(
        decode(b"\xED\xA0\x80", Encoding::Utf8),
        "\u{FFFD}\u{FFFD}\u{FFFD}"
    );
    assert_eq!(decode(b"\xEF\xBB\xBFa", Encoding::Utf8), "a");
    // Incremental decoding over every split gives the same text.
    let text = "aé€😀中";
    let bytes = text.as_bytes();
    for split in 0..=bytes.len() {
        let mut decoder = guion_encodings::Decoder::new(Encoding::Utf8);
        let mut out = String::new();
        decoder
            .decode(&bytes[..split], false, &mut out, true)
            .unwrap();
        decoder
            .decode(&bytes[split..], true, &mut out, true)
            .unwrap();
        assert_eq!(out, text);
    }
}

#[test]
fn replacement_gives_one_error() {
    assert_eq!(decode(b"anything", Encoding::Replacement), "\u{FFFD}");
    assert_eq!(decode(b"", Encoding::Replacement), "");
    assert_eq!(
        Encoding::for_label("iso-2022-kr"),
        Some(Encoding::Replacement)
    );
}

#[test]
fn the_label_table_is_the_standards() {
    let text = data("encodings.json");
    // Every "labels" array, read with a tiny scanner independent of build.rs.
    let mut count = 0;
    let mut rest = text.as_str();
    while let Some(at) = rest.find("\"labels\"") {
        let after = &rest[at..];
        let open = after.find('[').unwrap();
        let close = after.find(']').unwrap();
        let labels: Vec<&str> = after[open + 1..close]
            .split(',')
            .map(|s| s.trim().trim_matches('"'))
            .filter(|s| !s.is_empty())
            .collect();
        let name_at = after.find("\"name\"").unwrap();
        let name = after[name_at + 6..].split('"').nth(1).unwrap();
        for label in labels {
            let encoding = Encoding::for_label(label).unwrap_or_else(|| panic!("{label}"));
            assert_eq!(encoding.name(), name, "{label}");
            // Matching ignores ASCII case and surrounding ASCII whitespace.
            assert_eq!(
                Encoding::for_label(&format!("\t {}\n", label.to_uppercase())),
                Some(encoding)
            );
            count += 1;
        }
        rest = &after[close..];
    }
    assert_eq!(count, guion_encodings::LABELS.len());
    assert!(count > 200);
}

#[test]
fn every_split_point_of_every_decoder_agrees_with_one_shot() {
    // A mixed stream for each multi-byte decoder, fed in two pieces at every offset.
    let samples: Vec<(Encoding, Vec<u8>)> = vec![
        (
            Encoding::ShiftJis,
            vec![0x82, 0xA0, b'a', 0x88, 0x9F, 0xB1, 0x81],
        ),
        (
            Encoding::EucJp,
            vec![0xA4, 0xA2, 0x8E, 0xB1, 0x8F, 0xB0, 0xA1, b'z', 0xA4],
        ),
        (
            Encoding::Gb18030,
            vec![
                0xC4, 0xE3, 0x81, 0x30, 0x81, 0x30, b'x', 0x90, 0x30, 0x81, 0x30, 0x81,
            ],
        ),
        (Encoding::Big5, vec![0xA4, 0x40, 0x88, 0x62, b'q', 0xA4]),
        (Encoding::EucKr, vec![0xB0, 0xA1, b'k', 0xB0]),
        (
            Encoding::Iso2022Jp,
            b"a\x1b$B\x30\x21\x1b(Bb\x1b(I\x31".to_vec(),
        ),
        (
            Encoding::Utf16Le,
            vec![0x41, 0x00, 0x3D, 0xD8, 0x00, 0xDE, 0x00],
        ),
    ];
    for (encoding, bytes) in samples {
        let whole = decode(&bytes, encoding);
        for split in 0..=bytes.len() {
            let mut decoder = guion_encodings::Decoder::new(encoding);
            let mut out = String::new();
            decoder
                .decode(&bytes[..split], false, &mut out, false)
                .unwrap();
            decoder
                .decode(&bytes[split..], true, &mut out, false)
                .unwrap();
            assert_eq!(out, whole, "{encoding:?} split at {split}");
        }
    }
}
