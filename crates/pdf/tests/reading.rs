//! Reading known files, encrypted forms of them, hostile files and damaged ones.

use guion_pdf::{read, Document, Error, Limits, Options};

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn options(password: &str) -> Options {
    Options {
        password: password.as_bytes().to_vec(),
        text: true,
        runs: true,
        outline: true,
        ..Options::default()
    }
}

fn open(data: &[u8]) -> Result<Document, Error> {
    read(data, &options(""), Limits::default())
}

fn texts(document: &Document) -> Vec<&str> {
    document.pages.iter().map(|p| p.text.as_str()).collect()
}

#[test]
fn a_known_file_reads_as_written() {
    let document = open(&fixture("known.pdf")).unwrap();
    assert_eq!(document.page_count, 3);
    assert_eq!(document.version, "1.7");
    assert!(!document.encrypted);
    let pages = texts(&document);
    // The heading, then the left column, then the right one.
    let lines: Vec<&str> = pages[0].lines().collect();
    assert_eq!(lines.len(), 9);
    assert!(lines[0].starts_with("A heading that spans"));
    assert!(lines[1].starts_with("The quick brown fox"));
    assert!(lines[4].ends_with("still quite wet."));
    assert!(lines[5].starts_with("A second column"));
    assert_eq!(
        pages[1],
        "Item Count Price\nApples 3 1.50\nPears 12 0.75\nreplaced\ninside a form\n\u{20ac}fi\u{4e2d}\nparen ( ) and \\ backslash\nfirst of two\nsecond of two"
    );
    assert_eq!(pages[2], "on a rotated page");
    let turned = &document.pages[2];
    assert_eq!(
        (turned.width, turned.height, turned.rotation),
        (792.0, 612.0, 90)
    );
    let run = &document.pages[1].runs[0];
    assert_eq!(
        (run.text.as_str(), run.x, run.y, run.size),
        ("Item", 72.0, 740.0, 10.0)
    );
    assert_eq!(document.fonts[run.font], "Helvetica");
    // Helvetica's own widths: I 278, t 278, e 556, m 833.
    assert!((run.width - 19.45).abs() < 0.001, "{}", run.width);
    let info: Vec<(&str, &str)> = document
        .info
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .collect();
    assert_eq!(info[0], ("Title", "Known text"));
    assert!(document.xmp.starts_with("<?xpacket"));
    let outline: Vec<(&str, usize, usize)> = document
        .outline
        .iter()
        .map(|b| (b.title.as_str(), b.level, b.page))
        .collect();
    assert_eq!(
        outline,
        [
            ("Chapter one", 1, 1),
            ("Under one", 2, 2),
            ("Section II \u{14d}", 1, 3)
        ]
    );
}

#[test]
fn pages_are_read_as_asked() {
    let data = fixture("known.pdf");
    let mut wanted = options("");
    (wanted.first, wanted.count) = (2, 1);
    let document = read(&data, &wanted, Limits::default()).unwrap();
    assert_eq!(document.page_count, 3);
    assert_eq!(texts(&document), ["on a rotated page"]);
    wanted.first = 9;
    assert!(read(&data, &wanted, Limits::default())
        .unwrap()
        .pages
        .is_empty());
}

#[test]
fn encrypted_and_packed_files_read_the_same() {
    let plain = open(&fixture("known.pdf")).unwrap();
    for name in [
        "rc4-40",
        "rc4-128",
        "aes-128",
        "aes-256",
        "aes-256-r5",
        "object-streams",
    ] {
        let document =
            open(&fixture(&format!("{name}.pdf"))).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(texts(&document), texts(&plain), "{name}");
        let sorted = |d: &Document| {
            let mut info = d.info.clone();
            info.sort();
            info
        };
        assert_eq!(sorted(&document), sorted(&plain), "{name}");
        assert_eq!(document.encrypted, name != "object-streams", "{name}");
        assert_eq!(document.outline.len(), 3, "{name}");
        assert_eq!(document.outline[2].title, "Section II \u{14d}", "{name}");
    }
    for name in ["locked-rc4.pdf", "locked-aes-256.pdf"] {
        let data = fixture(name);
        assert_eq!(open(&data).unwrap_err().code, "E_PDF_PASSWORD");
        let wrong = read(&data, &options("guess"), Limits::default());
        assert_eq!(wrong.unwrap_err().code, "E_PDF_PASSWORD");
        for password in ["secret", "owner"] {
            let document = read(&data, &options(password), Limits::default()).unwrap();
            assert_eq!(texts(&document), texts(&plain), "{name} {password}");
        }
    }
}

#[test]
fn a_government_form_agrees_with_pdftotext() {
    let document = open(&fixture("irs-fw9.pdf")).unwrap();
    assert_eq!(document.page_count, 6);
    let reference = String::from_utf8(fixture("irs-fw9.pdftotext.txt")).unwrap();
    let count = |text: &str| {
        let mut words = std::collections::HashMap::new();
        // Words split at a line's end are joined by pdftotext; take hyphens out of both.
        for word in text.replace("-\n", "").split_whitespace() {
            *words.entry(word.to_owned()).or_insert(0usize) += 1;
        }
        words
    };
    let ours = count(&texts(&document).join("\n"));
    let theirs = count(&reference);
    let common: usize = theirs
        .iter()
        .map(|(w, &n)| n.min(*ours.get(w).unwrap_or(&0)))
        .sum();
    let total: usize = theirs.values().sum();
    let recall = common as f64 / total as f64;
    assert!(recall > 0.985, "{recall} of {total} words");
}

/// A file from object bodies, numbered from 1; object 1 is the catalog.
fn file(objects: &[&str]) -> Vec<u8> {
    let mut out = b"%PDF-1.7\n".to_vec();
    for (at, body) in objects.iter().enumerate() {
        out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", at + 1).as_bytes());
    }
    // No cross-reference table: the reader scans for the objects.
    out.extend_from_slice(b"trailer\n<</Root 1 0 R>>\n%%EOF\n");
    out
}

fn stream(entries: &str, data: &str) -> String {
    format!(
        "<<{entries} /Length {}>>\nstream\n{data}\nendstream",
        data.len()
    )
}

const CATALOG: &str = "<</Type /Catalog /Pages 2 0 R /Outlines 5 0 R>>";

#[test]
fn loops_end() {
    // The page tree holds itself, the outline loops, a length refers to its own stream, and a
    // form draws itself.
    let page = "<</Type /Page /Parent 2 0 R /Contents 4 0 R /Resources <</XObject <</F 6 0 R>>>>>>";
    let data = file(&[
        CATALOG,
        "<</Type /Pages /Kids [3 0 R 2 0 R 3 0 R] /Count 3>>",
        page,
        &stream("", "BT (x) Tj ET /F Do"),
        "<</First 7 0 R>>",
        "<</Type /XObject /Subtype /Form /Resources <</XObject <</F 6 0 R>>>> /Length 6 0 R>>\nstream\n/F Do /F Do\nendstream",
        "<</Title (a) /Next 7 0 R /First 7 0 R>>",
    ]);
    let document = open(&data).unwrap();
    assert_eq!(document.page_count, 1);
    assert_eq!(document.outline.len(), 1);
    // A reference to itself, and two that refer to each other.
    let data = file(&["<</Type /Catalog /Pages 2 0 R>>", "3 0 R", "2 0 R"]);
    assert_eq!(open(&data).unwrap().page_count, 0);
}

#[test]
fn forms_that_multiply_stop_at_the_limit() {
    let mut objects: Vec<String> = vec![
        "<</Type /Catalog /Pages 2 0 R>>".into(),
        "<</Type /Pages /Kids [3 0 R]>>".into(),
        "<</Type /Page /Contents 4 0 R /Resources <</XObject <</F 5 0 R>>>>>>".into(),
        stream("", "/F Do"),
    ];
    // Fourteen forms, each drawing the next ten times.
    for n in 5..19 {
        let entries = format!(
            "/Type /XObject /Subtype /Form /Resources <</XObject <</F {} 0 R>>>>",
            n + 1
        );
        objects.push(stream(&entries, &"/F Do ".repeat(10)));
    }
    objects.push(stream("/Type /XObject /Subtype /Form", "BT (x) Tj ET"));
    let objects: Vec<&str> = objects.iter().map(String::as_str).collect();
    let limits = Limits {
        max_operations: 100_000,
        max_decoded_bytes: 1 << 20,
        ..Limits::default()
    };
    let error = read(&file(&objects), &options(""), limits).unwrap_err();
    assert_eq!(error.code, "E_PDF_LIMIT");
}

#[test]
fn a_stream_that_expands_without_end_is_refused() {
    let bomb = guion_deflate::zlib_compress(&vec![b' '; 64 << 20], 9);
    let mut data = b"%PDF-1.7\n1 0 obj\n<</Type /Catalog /Pages 2 0 R>>\nendobj\n2 0 obj\n<</Type /Pages /Kids [3 0 R]>>\nendobj\n3 0 obj\n<</Type /Page /Contents 4 0 R>>\nendobj\n4 0 obj\n".to_vec();
    data.extend_from_slice(
        format!("<</Filter /FlateDecode /Length {}>>\nstream\n", bomb.len()).as_bytes(),
    );
    data.extend_from_slice(&bomb);
    data.extend_from_slice(b"\nendstream\nendobj\ntrailer\n<</Root 1 0 R>>\n%%EOF\n");
    let limits = Limits {
        max_decoded_bytes: 1 << 20,
        ..Limits::default()
    };
    assert_eq!(
        read(&data, &options(""), limits).unwrap_err().code,
        "E_PDF_LIMIT"
    );
}

#[test]
fn huge_counts_and_deep_nesting_are_bounded() {
    let deep = "[".repeat(100_000);
    let data = file(&["<</Type /Catalog /Pages 2 0 R>>", &deep]);
    assert_eq!(open(&data).unwrap().page_count, 0);
    let data = b"%PDF-1.7\nxref\n0 999999999999\ntrailer\n<</Root 1 0 R /Size 999999999>>\nstartxref\n9\n%%EOF\n";
    assert_eq!(open(data).unwrap_err().code, "E_PDF_READ");
    assert_eq!(open(b"not a pdf").unwrap_err().code, "E_PDF_READ");
    assert_eq!(open(b"%PDF-1.7\n").unwrap_err().code, "E_PDF_READ");
}

#[test]
fn damaged_files_are_an_error_or_a_result() {
    let limits = Limits {
        max_decoded_bytes: 8 << 20,
        max_operations: 200_000,
        max_glyphs: 100_000,
        max_objects: 10_000,
        ..Limits::default()
    };
    let mut state = 0x2545_F491_4F6C_DD1D_u64;
    let mut random = move |below: usize| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state % below.max(1) as u64) as usize
    };
    let mut cases = 0;
    for name in [
        "known.pdf",
        "object-streams.pdf",
        "rc4-128.pdf",
        "aes-256.pdf",
        "irs-fw9.pdf",
    ] {
        let original = fixture(name);
        let rounds = if name == "irs-fw9.pdf" { 100 } else { 1000 };
        for round in 0..rounds {
            let mut data = original.clone();
            if round % 5 == 0 {
                data.truncate(random(data.len()));
            }
            for _ in 0..1 + random(8) {
                if data.is_empty() {
                    break;
                }
                let at = random(data.len());
                match random(5) {
                    0 => data[at] = random(256) as u8,
                    1 => data[at] ^= 1 << random(8),
                    2 => {
                        data.drain(at..(at + 1 + random(40)).min(data.len()));
                    }
                    3 => {
                        let from = random(data.len());
                        let piece = data[from..(from + 1 + random(60)).min(data.len())].to_vec();
                        data.splice(at..at, piece);
                    }
                    _ => {
                        let text: &[u8] = [
                            &b"999999999"[..],
                            b"-1",
                            b" 1 0 R ",
                            b"<<",
                            b"[",
                            b"/Prev 0",
                            b"stream",
                        ][random(7)];
                        data.splice(at..at, text.iter().copied());
                    }
                }
            }
            let _ = read(&data, &options(""), limits);
            cases += 1;
        }
    }
    assert_eq!(cases, 4100);
}

/// A one-page file with a content stream and Helvetica as F1; `more` follows as objects 6 on.
fn page(catalog: &str, content: &str, more: &[&str]) -> Vec<u8> {
    let body = stream("", content);
    let mut objects = vec![
        catalog,
        "<</Type /Pages /Kids [3 0 R] /Count 1>>",
        "<</Type /Page /Parent 2 0 R /MediaBox [0 0 600 800] /Contents 4 0 R /Resources <</Font <</F1 5 0 R>>>>>>",
        &body,
        "<</Type /Font /Subtype /Type1 /BaseFont /Helvetica>>",
    ];
    objects.extend_from_slice(more);
    file(&objects)
}

#[test]
fn a_tagged_file_reads_in_the_order_of_its_structure() {
    // The second paragraph is drawn first and higher on the page.
    let content = "BT /F1 12 Tf /P <</MCID 0>> BDC 72 700 Td (second) Tj EMC \
                   /P <</MCID 1>> BDC 0 -100 Td (first) Tj EMC ET";
    let tree = [
        "<</Type /StructTreeRoot /K [7 0 R 8 0 R]>>",
        "<</Type /StructElem /S /P /Pg 3 0 R /K 1>>",
        "<</Type /StructElem /S /P /Pg 3 0 R /K 0>>",
    ];
    let tagged = "<</Type /Catalog /Pages 2 0 R /MarkInfo <</Marked true>> /StructTreeRoot 6 0 R>>";
    let document = open(&page(tagged, content, &tree)).unwrap();
    assert_eq!(texts(&document), ["first\nsecond"]);
    let plain = "<</Type /Catalog /Pages 2 0 R>>";
    let document = open(&page(plain, content, &[])).unwrap();
    assert_eq!(texts(&document), ["second\nfirst"]);
}

#[test]
fn divided_words_and_drawn_accents_are_put_together() {
    let content = "BT /F1 12 Tf 72 700 Td (A self-made exam-) Tj 0 -14 Td (ple of self-) Tj \
                   0 -14 Td (made text.) Tj 0 -14 Td (e) Tj 0 0 Td (\\301) Tj ET";
    let document = open(&page("<</Type /Catalog /Pages 2 0 R>>", content, &[])).unwrap();
    assert_eq!(
        texts(&document),
        ["A self-made example\nof self-made\ntext.\n\u{e8}"]
    );
}
