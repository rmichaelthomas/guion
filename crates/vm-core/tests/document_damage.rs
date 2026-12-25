//! Damaged office documents end in an error or a bounded result: each XML part of the fixtures,
//! and whole RTF and `.doc` files, with bytes changed, removed and repeated.

use std::collections::HashMap;
use std::io::Cursor;

use guion_office::{read_flat, read_package, Error, Limits, Parts};
use guion_vm_core::zip::{read_directory, read_entry};

struct Memory(HashMap<String, Vec<u8>>);

impl Parts for Memory {
    fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    fn read(&mut self, name: &str, limit: usize) -> Result<Option<Vec<u8>>, Error> {
        match self.0.get(name) {
            Some(data) if data.len() > limit => Err(Error::limit("decompressed bytes")),
            found => Ok(found.cloned()),
        }
    }
}

fn fixture(name: &str) -> Vec<u8> {
    let path = format!(
        "{}/../../evaluation/development/documents/office/{name}",
        env!("CARGO_MANIFEST_DIR")
    );
    std::fs::read(path).unwrap()
}

fn unpacked(name: &str) -> HashMap<String, Vec<u8>> {
    let mut reader = Cursor::new(fixture(name));
    read_directory(&mut reader, 10_000)
        .unwrap()
        .iter()
        .map(|entry| {
            let mut out = Vec::new();
            read_entry(&mut reader, entry, None, 1 << 24, &mut out).unwrap();
            (entry.name.clone(), out)
        })
        .collect()
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 % n.max(1) as u64) as usize
    }

    fn damage(&mut self, data: &mut Vec<u8>) {
        for _ in 0..=self.below(6) {
            if data.is_empty() {
                return;
            }
            let at = self.below(data.len());
            let length = 1 + self.below(200).min(data.len() - at - 1);
            match self.below(5) {
                0 => data[at] ^= 1 << self.below(8),
                1 => data[at] = [0, 0xFF, b'<', b'>', b'{', b'}', b'\\', b'9'][self.below(8)],
                2 => {
                    data.drain(at..at + length);
                }
                3 => {
                    let piece = data[at..at + length].to_vec();
                    let to = self.below(data.len());
                    data.splice(to..to, piece);
                }
                _ => data.truncate(at),
            }
        }
    }
}

fn small() -> Limits {
    Limits {
        max_bytes: 1 << 24,
        max_part_bytes: 1 << 24,
        max_items: 100_000,
        max_text_bytes: 1 << 22,
        max_image_bytes: 1 << 22,
    }
}

#[test]
fn damaged_parts_of_packages_never_panic() {
    let mut random = Random(0x9E37_79B9_7F4A_7C15);
    let names = [
        "a.docx",
        "marks.docx",
        "a.pptx",
        "a.odt",
        "marks.odt",
        "a.odp",
        "a.ods",
    ];
    for name in names {
        let parts = unpacked(name);
        let mut xml: Vec<&String> = parts
            .keys()
            .filter(|k| k.ends_with(".xml") || k.ends_with(".rels"))
            .collect();
        xml.sort();
        for _ in 0..600 {
            let mut damaged = Memory(parts.clone());
            // Mostly the parts that are read.
            let part = loop {
                let part = xml[random.below(xml.len())];
                if !part.contains("theme") && !part.contains("slideLayout") {
                    break part;
                }
            };
            random.damage(damaged.0.get_mut(part).unwrap());
            let _ = read_package(&mut damaged, "", true, small());
        }
    }
}

#[test]
fn damaged_rtf_and_doc_files_never_panic() {
    let mut random = Random(0x2545_F491_4F6C_DD1D);
    let files = [
        ("t.rtf", "rtf"),
        ("t.doc", "doc"),
        ("poi-53446.doc", "doc"),
        ("poi-61586.doc", "doc"),
        ("poi-word6.doc", "doc"),
        ("poi-word95.doc", "doc"),
        ("styles.doc", "doc"),
    ];
    for (name, format) in files {
        let whole = fixture(name);
        for _ in 0..800 {
            let mut data = whole.clone();
            random.damage(&mut data);
            let _ = read_flat(&data, format, small());
            if format == "rtf" {
                let _ = guion_office::rtf::text(&data);
            }
        }
    }
    // Groups without end, and a table of nothing but cells.
    let deep = "{\\rtf1 ".repeat(100_000);
    let _ = read_flat(deep.as_bytes(), "rtf", small());
    let cells = format!("{{\\rtf1 {}}}", "\\cell\\row ".repeat(200_000));
    assert!(read_flat(cells.as_bytes(), "rtf", small()).is_err());
}
