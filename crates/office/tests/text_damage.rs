//! Pieces no word processor's model has, carried whole; and files that are damaged or made to harm.

mod common;

use common::{difference, Maker, Package, Random};
use guion_office::text::*;
use guion_office::{read_text, text_losses, write_text, Limits};

fn package(text: &OfficeText, format: &str) -> Package {
    Package::of(write_text(text, format).expect("written"))
}

fn read(package: &Package) -> Result<OfficeText, guion_office::Error> {
    read_text(&mut package.clone(), "", Limits::default())
}

fn plain() -> OfficeText {
    OfficeText {
        blocks: vec![Block::paragraph(vec![Run::text("MARK")])],
        ..OfficeText::default()
    }
}

/// The package with `MARK`'s paragraph replaced.
fn with(format: &str, body: &str) -> Package {
    let mut package = package(&plain(), format);
    let name = if format == "docx" {
        "word/document.xml"
    } else {
        "content.xml"
    };
    let part = String::from_utf8(package.0[name].clone()).unwrap();
    let mark = part.find("MARK").expect("the mark");
    let tag = if format == "docx" { "w:p" } else { "text:p" };
    let from = part[..mark].rfind(&format!("<{tag}")).unwrap();
    let end = format!("</{tag}>");
    let to = mark + part[mark..].find(&end).unwrap() + end.len();
    let part = format!("{}{body}{}", &part[..from], &part[to..]);
    package.0.insert(name.into(), part.into_bytes());
    package
}

fn add(package: &mut Package, name: &str, text: &str) {
    package.0.insert(name.into(), text.as_bytes().to_vec());
}

/// Read, written and read again it is the same, and its kept pieces' parts are in the file.
fn carried(package: &Package, format: &str) -> OfficeText {
    let first = read(package).expect("read");
    let written = Package::of(write_text(&first, format).expect("written"));
    let second = read(&written).expect("read again");
    assert!(second == first, "{}", difference(&first, &second));
    for part in first.kept.iter().flat_map(|k| &k.parts) {
        assert!(
            part.name.ends_with('/') || written.0.values().any(|data| *data == part.data),
            "{} is not in the file",
            part.name
        );
    }
    first
}

const BOX: &str = r#"<w:p><w:r><w:t>before </w:t></w:r><w:r><mc:AlternateContent xmlns:wps="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><mc:Choice Requires="wps"><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="7" name="Box"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.microsoft.com/office/word/2010/wordprocessingShape"><wps:wsp><wps:cNvSpPr txBox="1"/><wps:spPr/><wps:txbx><w:txbxContent><w:p><w:r><w:t>Call Ana &amp; Ben</w:t></w:r></w:p><w:p><w:r><w:t>on Monday</w:t></w:r></w:p></w:txbxContent></wps:txbx><wps:bodyPr/></wps:wsp></a:graphicData></a:graphic></wp:inline></w:drawing></mc:Choice><mc:Fallback><w:pict/></mc:Fallback></mc:AlternateContent></w:r><w:r><w:t> after</w:t></w:r></w:p>"#;

#[test]
fn a_text_box_is_kept_with_its_words() {
    let found = carried(&with("docx", BOX), "docx");
    assert_eq!(found.kept.len(), 1);
    let kept = &found.kept[0];
    assert_eq!(
        (kept.label.as_str(), kept.format.as_str()),
        ("Text box", "docx")
    );
    assert_eq!(kept.text, "Call Ana & Ben\non Monday");
    // Into the other format only the words go, and that is told.
    assert_eq!(text_losses(&found, "odt"), ["kept"]);
    let other = read(&package(&found, "odt")).unwrap();
    assert!(other.kept.is_empty());
    let words: String = other.blocks[0]
        .runs
        .iter()
        .map(|r| r.text.as_str())
        .collect();
    assert_eq!(words, "before Call Ana & Ben\non Monday after");
}

#[test]
fn a_chart_is_kept_with_its_parts_and_without_macros() {
    let body = r#"<w:p><w:r><w:drawing><wp:inline><wp:extent cx="914400" cy="914400"/><wp:docPr id="7" name="Chart"/><a:graphic xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main"><a:graphicData uri="http://schemas.openxmlformats.org/drawingml/2006/chart"><c:chart xmlns:c="http://schemas.openxmlformats.org/drawingml/2006/chart" r:id="rId77"/></a:graphicData></a:graphic></wp:inline></w:drawing></w:r></w:p>"#;
    let mut made = with("docx", body);
    let relations =
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\">";
    let kind = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let rels = String::from_utf8(made.0["word/_rels/document.xml.rels"].clone()).unwrap();
    let rels = rels.replace(
        "</Relationships>",
        &format!("<Relationship Id=\"rId77\" Type=\"{kind}/chart\" Target=\"charts/chart1.xml\"/></Relationships>"),
    );
    add(&mut made, "word/_rels/document.xml.rels", &rels);
    add(
        &mut made,
        "word/charts/chart1.xml",
        "<c:chartSpace xmlns:c=\"http://schemas.openxmlformats.org/drawingml/2006/chart\"/>",
    );
    add(
        &mut made,
        "word/charts/_rels/chart1.xml.rels",
        &format!("{relations}<Relationship Id=\"rId1\" Type=\"{kind}/package\" Target=\"../embeddings/book.xlsx\"/><Relationship Id=\"rId2\" Type=\"http://schemas.microsoft.com/office/2006/relationships/vbaProject\" Target=\"../vbaProject.bin\"/></Relationships>"),
    );
    add(&mut made, "word/embeddings/book.xlsx", "PK the numbers");
    add(&mut made, "word/vbaProject.bin", "a macro");
    let found = carried(&made, "docx");
    assert_eq!(found.kept.len(), 1);
    assert_eq!(found.kept[0].label, "Chart");
    assert_eq!(found.kept[0].parts.len(), 2);
    assert!(found.kept[0].parts.iter().all(|p| p.data != b"a macro"));
}

#[test]
fn an_odt_object_is_kept_with_its_folder_and_styles() {
    let frame = r##"<text:p>before <draw:frame draw:style-name="fr7" text:anchor-type="as-char" svg:width="5cm" svg:height="3cm"><draw:object xlink:href="./Object 1" xlink:type="simple"/><draw:image xlink:href="./ObjectReplacements/Object 1"/></draw:frame> after</text:p>"##;
    let mut made = with("odt", frame);
    let content = String::from_utf8(made.0["content.xml"].clone()).unwrap();
    let content = content.replace(
        "<office:automatic-styles>",
        "<office:automatic-styles><style:style style:name=\"fr7\" style:family=\"graphic\"><style:graphic-properties fo:margin-left=\"1cm\"/></style:style>",
    );
    add(&mut made, "content.xml", &content);
    add(
        &mut made,
        "Object 1/content.xml",
        "<office:document-content xmlns:office=\"urn:oasis:names:tc:opendocument:xmlns:office:1.0\"><office:body><office:chart/></office:body></office:document-content>",
    );
    add(&mut made, "Object 1/styles.xml", "<s/>");
    add(&mut made, "Object 1/Basic/script.xml", "a macro");
    add(&mut made, "ObjectReplacements/Object 1", "a picture of it");
    let found = carried(&made, "odt");
    assert_eq!(found.kept.len(), 1);
    let kept = &found.kept[0];
    assert_eq!(
        (kept.label.as_str(), kept.format.as_str()),
        ("Chart", "odt")
    );
    assert!(
        kept.styles.contains("graphic-properties"),
        "{}",
        kept.styles
    );
    let names: Vec<&str> = kept.parts.iter().map(|p| p.name.as_str()).collect();
    assert_eq!(names, ["f1/", "f1/content.xml", "f1/styles.xml", "f2"]);
    // Two of them in one file keep apart.
    let mut twice = found.clone();
    let again = twice.blocks[0].clone();
    twice.blocks.push(again);
    let back = read(&package(&twice, "odt")).unwrap();
    assert_eq!(back.kept.len(), 2);
    assert_eq!(back.kept[0], back.kept[1]);
}

#[test]
fn files_made_to_harm_are_refused_or_bounded() {
    let refused = |package: &Package| read(package).expect_err("refused").code;
    for (format, open, close) in [
        ("docx", "<w:tbl><w:tr><w:tc>", "</w:tc></w:tr></w:tbl>"),
        (
            "odt",
            "<table:table><table:table-row><table:table-cell>",
            "</table:table-cell></table:table-row></table:table>",
        ),
        ("docx", "<w:sdt><w:sdtContent>", "</w:sdtContent></w:sdt>"),
        ("odt", "<text:section>", "</text:section>"),
    ] {
        let deep = format!("{}{}", open.repeat(100_000), close.repeat(100_000));
        assert_eq!(
            refused(&with(format, &deep)),
            "E_DOCUMENT_LIMIT",
            "{format}"
        );
    }
    // A billion columns, rows and spaces.
    let wide = "<table:table><table:table-column table:number-columns-repeated=\"1000000000\"/><table:table-row table:number-rows-repeated=\"1000000000\"><table:table-cell table:number-columns-repeated=\"1000000000\" table:number-columns-spanned=\"1000000000\"><text:p>x<text:s text:c=\"1000000000\"/></text:p></table:table-cell></table:table-row></table:table>";
    match read(&with("odt", wide)) {
        Ok(found) => assert!(found.blocks[0].rows.len() <= 1000),
        Err(error) => assert_eq!(error.code, "E_DOCUMENT_LIMIT"),
    }
    let wide = "<w:tbl><w:tblGrid><w:gridCol w:w=\"99999999999\"/></w:tblGrid><w:tr><w:tc><w:tcPr><w:gridSpan w:val=\"1000000000\"/></w:tcPr><w:p/></w:tc></w:tr></w:tbl>";
    if let Ok(found) = read(&with("docx", wide)) {
        assert!(found.blocks[0].rows[0].cells[0].column_span <= 1000);
    }
    // Entities, letters that are not UTF-8, and a part cut short.
    let mut bomb = package(&plain(), "docx");
    add(
        &mut bomb,
        "word/document.xml",
        "<!DOCTYPE a [<!ENTITY b \"bbbb\">]><a>&b;</a>",
    );
    assert_eq!(refused(&bomb), "E_DOCUMENT_FORMAT");
    for (format, name) in [("docx", "word/document.xml"), ("odt", "content.xml")] {
        let mut broken = package(&plain(), format);
        let whole = broken.0[name].clone();
        let at = whole.windows(4).position(|w| w == b"MARK").unwrap();
        broken.0.get_mut(name).unwrap()[at] = 0xFF;
        assert_eq!(refused(&broken), "E_DOCUMENT_FORMAT");
        broken
            .0
            .insert(name.into(), whole[..whole.len() / 2].to_vec());
        assert_eq!(refused(&broken), "E_DOCUMENT_FORMAT");
    }
    // A part that names itself, and styles that stand on each other.
    let itself =
        "<w:p><w:r><w:drawing><c:chart xmlns:c=\"urn:c\" r:id=\"rId1\"/></w:drawing></w:r></w:p>";
    let mut made = with("docx", itself);
    add(
        &mut made,
        "word/_rels/document.xml.rels",
        "<Relationships xmlns=\"http://schemas.openxmlformats.org/package/2006/relationships\"><Relationship Id=\"rId1\" Type=\"urn:x/chart\" Target=\"document.xml\"/></Relationships>",
    );
    if let Ok(found) = read(&made) {
        assert!(found.kept[0].parts.len() <= 2);
    }
    let mut round = Maker::document(3, true);
    round.styles[0].based_on = "Quote".into();
    for format in ["docx", "odt"] {
        assert!(read(&package(&round, format)).is_ok());
    }
    let small = Limits {
        max_items: 3,
        ..Limits::default()
    };
    let made = package(&Maker::document(5, true), "odt");
    let error = read_text(&mut made.clone(), "", small).expect_err("too many");
    assert_eq!(error.code, "E_DOCUMENT_LIMIT");
}

#[test]
fn comments_that_share_an_id_are_all_kept() {
    let comment = |parent: &str, words: &str| {
        format!("<office:annotation xmlns:loext=\"urn:org:documentfoundation:names:experimental:office:xmlns:loext:1.0\" office:name=\"same\"{parent}><text:p>{words}</text:p></office:annotation>")
    };
    let answers = " loext:parent-name=\"same\"";
    let body = format!(
        "<text:p>a{}b{}c{}</text:p>",
        comment("", "one"),
        comment(answers, "two"),
        comment(answers, "three")
    );
    let found = read(&with("odt", &body)).unwrap();
    let said: Vec<(&str, &str, &str)> = found
        .comments
        .iter()
        .map(|c| {
            (
                c.id.as_str(),
                c.parent.as_str(),
                c.blocks[0].runs[0].text.as_str(),
            )
        })
        .collect();
    assert_eq!(
        said,
        [("1", "", "one"), ("2", "1", "two"), ("3", "1", "three")]
    );
    for format in ["docx", "odt"] {
        assert_eq!(read(&package(&found, format)).unwrap(), found, "{format}");
    }
}

#[test]
fn documents_that_say_what_there_is_no_word_for_are_refused() {
    type Slip = fn(&mut OfficeText);
    let slips: [(&str, Slip); 9] = [
        ("riddle", |t| t.blocks[0].kind = "riddle".into()),
        ("blood red", |t| {
            t.blocks[0].runs[0]
                .format
                .insert("color".into(), "blood red".into());
        }),
        ("weight", |t| {
            t.blocks[0].runs[0]
                .format
                .insert("weight".into(), "9".into());
        }),
        ("footnote-9", |t| {
            t.blocks[0].runs[0].kind = "footnote".into();
            t.blocks[0].runs[0].target = "footnote-9".into();
        }),
        ("the picture 4", |t| {
            t.blocks[0].runs[0].kind = "image".into();
            t.blocks[0].runs[0].item = 4;
        }),
        ("nobody", |t| t.blocks[0].runs[0].inserted = "nobody".into()),
        ("missing", |t| {
            t.blocks[0].runs[0].comments = vec!["missing".into()]
        }),
        ("no-list", |t| t.blocks[0].list = "no-list".into()),
        ("page whose size", |t| {
            t.sections.push(Section {
                width: 0.0,
                ..Section::new()
            });
        }),
    ];
    for (said, slip) in slips {
        let mut text = plain();
        slip(&mut text);
        let error = write_text(&text, "docx").expect_err(said);
        assert_eq!(error.code, "E_DOCUMENT_VALUE");
        assert!(error.message.contains(said), "{}", error.message);
    }
    assert_eq!(
        write_text(&plain(), "rtf").unwrap_err().code,
        "E_DOCUMENT_UNSUPPORTED"
    );
}

/// Parts damaged a little at a time are read, or refused, without a panic; what is read is
/// written and read again.
#[test]
fn damaged_parts_never_panic() {
    let seconds = std::env::var("FUZZ_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok());
    let until = std::time::Instant::now() + std::time::Duration::from_secs(seconds.unwrap_or(8));
    let seed = std::env::var("FUZZ_SEED").ok().and_then(|s| s.parse().ok());
    let mut random = Random(seed.unwrap_or(0x5EED_CAFE));
    let mut made: Vec<(Package, &str)> = Vec::new();
    for seed in 1..=12 {
        for format in ["docx", "odt"] {
            made.push((
                package(&Maker::document(seed, seed % 2 == 0), format),
                format,
            ));
        }
    }
    made.push((with("docx", BOX), "docx"));
    let tight = Limits {
        max_items: 200_000,
        max_part_bytes: 8 << 20,
        max_text_bytes: 8 << 20,
        ..Limits::default()
    };
    let (mut tried, mut whole) = (0, 0);
    while std::time::Instant::now() < until {
        let at = random.below(made.len());
        let (mut package, format) = made[at].clone();
        let xml: Vec<String> = package
            .0
            .keys()
            .filter(|n| n.ends_with(".xml") || n.ends_with(".rels"))
            .cloned()
            .collect();
        for _ in 0..1 + random.below(3) {
            let name = &xml[random.below(xml.len())];
            let data = package.0.get_mut(name).unwrap();
            harm(data, &mut random);
        }
        tried += 1;
        if let Ok(found) = read_text(&mut package, "", tight) {
            whole += 1;
            match write_text(&found, format) {
                Ok(parts) => {
                    let back = read(&Package::of(parts)).expect("what was written is read");
                    assert!(
                        back == found || !text_losses(&found, format).is_empty(),
                        "{format} {tried}\n{}",
                        difference(&found, &back)
                    );
                }
                Err(error) => panic!("{format} {tried}: {error}"),
            }
        }
    }
    println!("{tried} damaged, {whole} still read");
    assert!(whole > 10);
}

/// One change of the kinds that leave most files well formed: a value, a tag or a stretch.
fn harm(data: &mut Vec<u8>, random: &mut Random) {
    if data.len() < 40 {
        return;
    }
    let text = String::from_utf8_lossy(data).into_owned();
    let quotes: Vec<usize> = text.match_indices('"').map(|(at, _)| at).collect();
    let tags: Vec<usize> = text.match_indices('<').map(|(at, _)| at).collect();
    let values = [
        "",
        "0",
        "-1",
        "99999999999999999999",
        "NaN",
        "true",
        "none",
        "#",
        "1e308",
        "0.5pt",
        "x",
        "%1%2",
        "../../..",
        "\u{202e}",
        "rId1",
        "1",
    ];
    let mut out = text.clone();
    match random.below(8) {
        0..=3 if quotes.len() > 8 => {
            // A value for another.
            let pick = random.below(quotes.len() / 2) * 2;
            if let Some(end) = quotes.get(pick + 1) {
                let value = random.pick(&values);
                out.replace_range(quotes[pick] + 1..*end, value);
            }
        }
        4 | 5 if tags.len() > 4 => {
            // An element that is empty is taken out, or put in twice.
            let pick = tags[random.below(tags.len())];
            if let Some(end) = text[pick..].find('>').map(|e| pick + e + 1) {
                if text[pick..end].ends_with("/>") {
                    let element = text[pick..end].to_owned();
                    if random.one_in(2) {
                        out.replace_range(pick..end, "");
                    } else {
                        out.insert_str(pick, &element);
                    }
                }
            }
        }
        6 => {
            let at = random.below(data.len());
            data[at] = random.next() as u8;
            return;
        }
        _ => {
            let at = random.below(data.len());
            data.truncate(at);
            return;
        }
    }
    *data = out.into_bytes();
}
