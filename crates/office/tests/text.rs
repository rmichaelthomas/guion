//! Documents written and read back.

mod common;

use common::{difference, Maker, Package};
use guion_office::text::OfficeText;
use guion_office::{read_text, text_losses, write_text, Limits};

fn again(text: &OfficeText, format: &str) -> OfficeText {
    let parts = write_text(text, format).expect("written");
    read_text(&mut Package::of(parts), "", Limits::default()).expect("read")
}

fn seeds() -> std::ops::Range<u64> {
    let from = std::env::var("SEED").ok().and_then(|s| s.parse().ok());
    from.map_or(1..2001, |s: u64| s..s + 1)
}

fn round_trip(format: &str, plain: bool) {
    let mut lossless = 0;
    for seed in seeds() {
        let text = Maker::document(seed, plain);
        let losses = text_losses(&text, format);
        let back = again(&text, format);
        if losses.is_empty() {
            lossless += 1;
            assert!(
                back == text,
                "seed {seed} {format}\n{}",
                difference(&text, &back)
            );
        } else {
            // What came through goes through again without another change.
            let left = text_losses(&back, format);
            let twice = again(&back, format);
            assert!(
                twice == back || !left.is_empty(),
                "seed {seed} {format} twice, after {losses:?}\n{}",
                difference(&back, &twice)
            );
        }
        assert_eq!(
            write_text(&text, format).unwrap(),
            write_text(&text, format).unwrap()
        );
    }
    println!("{format}: {lossless} without a loss");
}

#[test]
fn docx_comes_back_as_it_was() {
    round_trip("docx", false);
}

#[test]
fn odt_comes_back_as_it_was() {
    round_trip("odt", true);
}

#[test]
fn each_goes_through_the_other() {
    round_trip("docx", true);
    round_trip("odt", false);
}

/// Writes made-up documents as folders of parts into `$OFFICE_OUT`, for other programs to read:
/// `scripts/check-office-files.py`.
#[test]
#[ignore = "writes files"]
fn documents_for_other_programs() {
    let out = std::path::PathBuf::from(std::env::var("OFFICE_OUT").expect("OFFICE_OUT"));
    for seed in 1..=60 {
        let mut text = Maker::document(seed, seed % 2 == 0);
        // LibreOffice stops at a picture in a Word comment, which Word has.
        for block in text.comments.iter_mut().flat_map(|c| &mut c.blocks) {
            block.runs.retain(|r| r.kind != "image");
        }
        for format in ["docx", "odt"] {
            for (name, data) in write_text(&text, format).unwrap() {
                let path = out.join(format!("{seed:03}.{format}.parts")).join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, data).unwrap();
            }
        }
    }
}

/// Every `.docx` and `.odt` among the fixtures.
fn files() -> Vec<std::path::PathBuf> {
    let root =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evaluation/development");
    let mut out = Vec::new();
    for folder in ["documents/office", "xml/office"] {
        for entry in std::fs::read_dir(root.join(folder)).expect("fixtures") {
            let path = entry.unwrap().path();
            if path.extension().is_some_and(|e| e == "docx" || e == "odt") {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

#[test]
fn files_of_other_programs_settle_when_read_and_written() {
    let files = files();
    assert!(files.len() >= 8);
    for path in files {
        let name = path.display();
        let data = std::fs::read(&path).unwrap();
        let mut package = Package::open(&data);
        let format = if package.0.contains_key("mimetype") {
            "odt"
        } else {
            "docx"
        };
        let first = read_text(&mut package, "", Limits::default()).expect("read");
        assert!(!first.blocks.is_empty(), "{name}");
        assert_eq!(text_losses(&first, format), Vec::<String>::new(), "{name}");
        let second = again(&first, format);
        assert!(second == first, "{name}\n{}", difference(&first, &second));
        // The other format holds it too, short of what is told.
        let other = if format == "odt" { "docx" } else { "odt" };
        let losses = text_losses(&first, other);
        let through = again(&first, other);
        println!(
            "{name}: {} blocks, to {other}: {losses:?}",
            first.blocks.len()
        );
        if losses.is_empty() {
            assert!(
                through == first,
                "{name} {other}\n{}",
                difference(&first, &through)
            );
        }
    }
}
