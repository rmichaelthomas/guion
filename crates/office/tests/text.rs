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

fn word_file(styles: &str, body: &str) -> Package {
    let names = "xmlns:w=\"http://schemas.openxmlformats.org/wordprocessingml/2006/main\"";
    let kinds = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let relation = |id: &str, kind: &str, target: &str| {
        format!("<Relationship Id=\"{id}\" Type=\"{kinds}/{kind}\" Target=\"{target}\"/>")
    };
    let relations = |inner: String| {
        format!("<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">{inner}</Relationships>")
    };
    let part = |name: &str, text: String| (name.to_owned(), text.into_bytes());
    Package::of(vec![
        part("[Content_Types].xml", "<Types xmlns=\"http://schemas.openxmlformats.org/package/2006/content-types\"><Override PartName=\"/word/document.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml\"/></Types>".into()),
        part("_rels/.rels", relations(relation("r1", "officeDocument", "word/document.xml"))),
        part("word/_rels/document.xml.rels", relations(relation("r1", "styles", "styles.xml"))),
        part("word/styles.xml", format!("<w:styles {names}>{styles}</w:styles>")),
        part("word/document.xml", format!("<w:document {names}><w:body>{body}</w:body></w:document>")),
    ])
}

#[test]
fn a_table_shows_the_parts_of_its_style() {
    let styles = "<w:style w:type=\"table\" w:styleId=\"Base\"><w:name w:val=\"Base\"/><w:tblPr><w:tblBorders><w:insideH w:val=\"single\" w:sz=\"4\" w:color=\"999999\"/></w:tblBorders></w:tblPr></w:style>\
        <w:style w:type=\"table\" w:styleId=\"Banded\"><w:name w:val=\"Banded\"/><w:basedOn w:val=\"Base\"/><w:tblPr><w:tblStyleRowBandSize w:val=\"1\"/></w:tblPr>\
        <w:tblStylePr w:type=\"firstRow\"><w:rPr><w:b/><w:color w:val=\"FFFFFF\"/></w:rPr><w:tcPr><w:tcBorders><w:bottom w:val=\"double\" w:sz=\"4\" w:color=\"auto\"/></w:tcBorders><w:shd w:val=\"clear\" w:fill=\"4472C4\"/></w:tcPr></w:tblStylePr>\
        <w:tblStylePr w:type=\"band1Horz\"><w:tcPr><w:shd w:val=\"clear\" w:fill=\"D9E2F3\"/></w:tcPr></w:tblStylePr></w:style>";
    let cell = |look: &str, words: &str| {
        format!("<w:tc><w:tcPr>{look}</w:tcPr><w:p><w:r><w:t>{words}</w:t></w:r></w:p></w:tc>")
    };
    let row = |look: &str| format!("<w:tr>{}{}</w:tr>", cell(look, "a"), cell("", "b"));
    let own = "<w:shd w:val=\"clear\" w:fill=\"FFFF00\"/>";
    let body = format!(
        "<w:tbl><w:tblPr><w:tblStyle w:val=\"Banded\"/><w:tblLook w:val=\"0420\"/></w:tblPr><w:tblGrid><w:gridCol w:w=\"2000\"/><w:gridCol w:w=\"3000\"/></w:tblGrid>{}{}{}</w:tbl><w:p/>",
        row(""), row(own), row("")
    );
    let read = read_text(&mut word_file(styles, &body), "docx", Limits::default()).unwrap();
    let rows = &read.blocks[0].rows;
    let look =
        |r: usize, c: usize, key: &str| rows[r].cells[c].format.get(key).map_or("", String::as_str);
    assert_eq!(look(0, 0, "background"), "#4472c4");
    assert_eq!(look(0, 1, "border_bottom"), "double 0.5 #000000");
    assert_eq!(look(1, 0, "background"), "#ffff00");
    assert_eq!(look(1, 1, "background"), "#d9e2f3");
    assert_eq!(look(2, 0, "background"), "");
    let words = &rows[0].cells[0].blocks[0].runs[0].format;
    assert_eq!(words["bold"], "true");
    assert_eq!(words["color"], "#ffffff");
    assert!(rows[1].cells[0].blocks[0].runs[0].format.is_empty());
    let base = read.styles.iter().find(|s| s.id == "Base").unwrap();
    assert_eq!(base.format["border_inside_h"], "single 0.5 #999999");
    // OpenDocument has the look too, in the cells.
    let odt = again(&read, "odt");
    let rows = &odt.blocks[0].rows;
    assert_eq!(rows[1].cells[1].format["background"], "#d9e2f3");
    assert_eq!(
        rows[1].cells[1].format["border_bottom"],
        "single 0.5 #999999"
    );
    assert!(!rows[2].cells[1].format.contains_key("border_bottom"));
    assert_eq!(again(&read, "docx"), read);
}

#[test]
fn words_tab_stops_add_to_those_below() {
    let stop = |kind: &str, at: i32| format!("<w:tab w:val=\"{kind}\" w:pos=\"{at}\"/>");
    let styles = format!(
        "<w:style w:type=\"paragraph\" w:default=\"1\" w:styleId=\"Normal\"><w:name w:val=\"Normal\"/><w:pPr><w:tabs>{}</w:tabs></w:pPr></w:style>\
         <w:style w:type=\"paragraph\" w:styleId=\"Line\"><w:name w:val=\"Line\"/><w:basedOn w:val=\"Normal\"/><w:pPr><w:tabs>{}{}</w:tabs></w:pPr></w:style>",
        stop("left", 720), stop("clear", 720), stop("right", 9000)
    );
    let paragraph =
        |inner: &str| format!("<w:p><w:pPr>{inner}</w:pPr><w:r><w:t>x</w:t></w:r></w:p>");
    let body = [
        paragraph(&format!(
            "<w:tabs>{}</w:tabs><w:ind w:left=\"360\"/>",
            stop("center", 4000)
        )),
        paragraph(&format!(
            "<w:pStyle w:val=\"Line\"/><w:tabs>{}</w:tabs>",
            stop("clear", 9000)
        )),
        paragraph("<w:pStyle w:val=\"Line\"/>"),
    ]
    .concat();
    let read = read_text(&mut word_file(&styles, &body), "docx", Limits::default()).unwrap();
    let said = |text: &OfficeText| -> Vec<Option<String>> {
        text.blocks
            .iter()
            .map(|b| b.format.get("tabs").cloned())
            .collect()
    };
    let expected = vec![
        Some("36 left; 200 center".to_owned()),
        Some("none".into()),
        None,
    ];
    assert_eq!(said(&read), expected);
    assert_eq!(read.styles[1].format["tabs"], "450 right");
    for format in ["docx", "odt"] {
        assert_eq!(again(&read, format), read, "{format}");
    }
}
