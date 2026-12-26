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

/// A workbook as the file a user would give: zipped by this crate.
fn workbook_file(format: &str) -> Vec<u8> {
    use guion_office::workbook::{write, Cell, CellValue, Name, Range, Sheet, Style, Workbook};
    let cell = |row, column, value, formula: &str| Cell {
        row,
        column,
        value,
        formula: formula.to_owned(),
        style: u32::from(row == 0),
    };
    let book = Workbook {
        sheets: vec![Sheet {
            name: "Fees".to_owned(),
            cells: vec![
                cell(0, 0, CellValue::Text("Matter".into()), ""),
                cell(1, 0, CellValue::Date("2026-03-05".to_owned()), ""),
                cell(1, 1, CellValue::Number(1250.5), ""),
                cell(2, 1, CellValue::Empty, "SUM(B2:B2)"),
                cell(3, 0, CellValue::Bool(true), ""),
                cell(3, 1, CellValue::Error("#N/A".to_owned()), ""),
            ],
            column_widths: vec![(0, 14.0)],
            row_heights: vec![(0, 20.0)],
            frozen_rows: 1,
            merged: vec![Range {
                first_row: 5,
                first_column: 0,
                last_row: 6,
                last_column: 1,
            }],
            autofilter: Some(Range {
                first_row: 0,
                first_column: 0,
                last_row: 3,
                last_column: 1,
            }),
            ..Sheet::default()
        }],
        names: vec![Name {
            name: "Total".to_owned(),
            refers_to: "Fees!$B$3".to_owned(),
            sheet: String::new(),
        }],
        styles: vec![
            Style::default(),
            Style {
                bold: true,
                fill_color: "#ddeeff".to_owned(),
                ..Style::default()
            },
        ],
        ..Workbook::default()
    };
    let mut writer = guion_vm_core::zip::Writer::new(Cursor::new(Vec::new()));
    for (name, data) in write(&book, format).unwrap() {
        // Half the parts stored, so that damage to the file reaches the XML too.
        let level = u32::from(name.len() % 2 == 0) * 6;
        writer
            .add(
                &name,
                guion_vm_core::zip::Kind::File,
                0o644,
                315_532_800,
                data.len() as u64,
                &mut data.as_slice(),
                level,
            )
            .unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn read_workbook_file(data: &[u8]) -> bool {
    use guion_office::workbook;
    let mut reader = Cursor::new(data);
    let Ok(entries) = read_directory(&mut reader, 1_000) else {
        return false;
    };
    let mut parts = HashMap::new();
    for entry in &entries {
        let mut out = Vec::new();
        if read_entry(&mut reader, entry, None, 1 << 20, &mut out).is_ok() {
            parts.insert(entry.name.clone(), out);
        }
    }
    let limits = workbook::Limits {
        max_part_bytes: 1 << 22,
        max_cells: 10_000,
        max_text_bytes: 1 << 20,
        ..workbook::Limits::default()
    };
    match workbook::read(&mut Memory(parts), limits) {
        Ok(_) => true,
        Err(error) => {
            assert!(error.code.starts_with("E_WORKBOOK_"), "{error}");
            false
        }
    }
}

fn damaged_workbooks(seed: u64, count: usize) -> usize {
    let files = [workbook_file("xlsx"), workbook_file("ods")];
    assert!(files.iter().all(|f| read_workbook_file(f)));
    let mut random = Random(seed);
    let mut read = 0;
    for n in 0..count {
        let mut data = files[n % 2].clone();
        random.damage(&mut data);
        read += usize::from(read_workbook_file(&data));
    }
    read
}

#[test]
fn damaged_workbook_files_never_panic() {
    damaged_workbooks(0x6A09_E667_F3BC_C908, 2_000);
}

/// `cargo test --release -p guion-vm-core --test document_damage -- --ignored --nocapture`.
#[test]
#[ignore]
fn damaged_workbook_files_at_length() {
    let workers: Vec<_> = (1..=4u64)
        .map(|w| std::thread::spawn(move || damaged_workbooks(w * 0x9E37_79B9_7F4A_7C15, 300_000)))
        .collect();
    let read: usize = workers.into_iter().map(|w| w.join().unwrap()).sum();
    println!("1200000 damaged workbook files, {read} read");
}
