//! Random workbooks written and read back, and damaged ones read without panicking.

use std::collections::HashMap;

use guion_office::{Error, Parts};
use guion_workbook::dates::{self, Shows};
use guion_workbook::{
    self as workbook, Border, Cell, CellValue, Limits, LineLook, Name, Note, Point, Range, Rule,
    Sheet, Span, Style, StyleSet, Workbook,
};

struct Package(HashMap<String, Vec<u8>>);

impl Parts for Package {
    fn has(&self, name: &str) -> bool {
        self.0.contains_key(name)
    }

    fn read(&mut self, name: &str, limit: usize) -> Result<Option<Vec<u8>>, Error> {
        match self.0.get(name) {
            Some(data) if data.len() > limit => Err(Error::limit("bytes")),
            found => Ok(found.cloned()),
        }
    }
}

struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn pick<'a>(&mut self, items: &[&'a str]) -> &'a str {
        items[self.below(items.len() as u64) as usize]
    }

    fn text(&mut self) -> String {
        let pieces = [
            "a", "Z", "0", " ", "  ", "&", "<", ">", "\"", "'", "\n", "\t", "é", "漢", "😀",
            "_x0041_", "_x", "_", "=", "fee", ";", ",", "]]>",
        ];
        (0..self.below(8)).map(|_| self.pick(&pieces)).collect()
    }
}

const FORMULAS: [&str; 8] = [
    "A1+B2",
    "SUM(A1:A10)",
    "IF(A1>0,\"a & b\",$C$3)",
    "'My sheet'!A1*2",
    "SUM({1,2;3,4})",
    "SUM(A:A)",
    "Rate*B2",
    "TODAY()",
];
const NUMBER_FORMATS: [&str; 6] = ["", "0", "0.00", "#,##0.00", "0%", "0.000"];
const DATE_FORMATS: [&str; 4] = ["yyyy-mm-dd", "d-mmm-yy", "yyyy-mm-dd hh:mm:ss", "hh:mm:ss"];

fn style(random: &mut Random, open: bool) -> Style {
    let mut style = Style {
        bold: random.one_in(3),
        italic: random.one_in(4),
        underline: random.one_in(5),
        wrap: random.one_in(5),
        ..Style::default()
    };
    if random.one_in(4) {
        style.font_name = random
            .pick(&["Arial", "Times New Roman", "A & B"])
            .to_owned();
    }
    if random.one_in(4) {
        style.font_size = [8.0, 9.5, 14.0, 24.0][random.below(4) as usize];
    }
    if random.one_in(4) {
        style.font_color = random.pick(&["#ff0000", "#000000", "#12ab9f"]).to_owned();
    }
    if random.one_in(4) {
        style.fill_color = random.pick(&["#ffff00", "#ffffff", "#336699"]).to_owned();
    }
    if random.one_in(4) {
        style.horizontal = random
            .pick(&["left", "center", "right", "justify"])
            .to_owned();
        if open && random.one_in(4) {
            style.horizontal = random.pick(&["fill", "centerContinuous"]).to_owned();
        }
    }
    if random.one_in(4) {
        style.vertical = random.pick(&["top", "center"]).to_owned();
    }
    if random.one_in(4) {
        let side = random.below(4) as usize;
        let mut line = random.pick(&[
            "thin", "medium", "thick", "double", "dashed", "dotted", "hair",
        ]);
        if open && random.one_in(3) {
            line = random.pick(&["mediumDashed", "slantDashDot", "mediumDashDot"]);
        }
        style.borders[side] = Border {
            line: line.to_owned(),
            color: random.pick(&["", "#ff0000"]).to_owned(),
        };
    }
    style
}

fn workbook(random: &mut Random, open: bool) -> Workbook {
    let date_1904 = random.one_in(4);
    let mut styles = StyleSet::new();
    let mut sheets = Vec::new();
    let count = 1 + random.below(3);
    for at in 0..count {
        let name = format!(
            "{}{at}",
            random.pick(&["Ledger ", "Données", "A&B ", "It's "])
        );
        let mut cells = Vec::new();
        let mut places: Vec<(u32, u32)> = (0..random.below(30))
            .map(|_| {
                if open && random.one_in(20) {
                    (1_048_575 - random.below(2) as u32, 16_383)
                } else {
                    (random.below(12) as u32, random.below(8) as u32)
                }
            })
            .collect();
        places.sort_unstable();
        places.dedup();
        for (row, column) in places {
            let mut style = if random.one_in(2) {
                style(random, open)
            } else {
                Style::default()
            };
            let value = match random.below(7) {
                0 => CellValue::Empty,
                1 => {
                    style.number_format = random.pick(&NUMBER_FORMATS).to_owned();
                    CellValue::Number(
                        [0.0, 1.0, -2.5, 1234567.891, 1e-9, 1e300, 0.1][random.below(7) as usize],
                    )
                }
                2 => CellValue::Text(random.text().into()),
                3 => CellValue::Bool(random.one_in(2)),
                4 => {
                    let format = DATE_FORMATS[random.below(4) as usize];
                    style.number_format = format.to_owned();
                    let shows = dates::shows(format);
                    let serial = match shows {
                        Shows::Time => random.below(86_400) as f64 / 86_400.0,
                        Shows::Date => 1.0 + random.below(80_000) as f64,
                        _ => 1.0 + random.below(80_000 * 86_400) as f64 / 86_400.0,
                    };
                    CellValue::Date(dates::text_of(serial, shows, date_1904).unwrap())
                }
                5 => CellValue::Error(random.pick(&["#DIV/0!", "#N/A", "#REF!"]).to_owned()),
                _ => CellValue::Number(random.below(100) as f64),
            };
            let formula = if random.one_in(4) {
                random.pick(&FORMULAS).to_owned()
            } else {
                String::new()
            };
            let style = styles.insert(style);
            if value == CellValue::Empty && formula.is_empty() && style == 0 {
                continue;
            }
            cells.push(Cell {
                row,
                column,
                value,
                formula,
                style,
            });
        }
        let mut sheet = Sheet {
            name,
            cells,
            visibility: "visible".to_owned(),
            ..Sheet::default()
        };
        if at > 0 && random.one_in(3) {
            sheet.visibility = "hidden".to_owned();
            if open && random.one_in(3) {
                sheet.visibility = "very-hidden".to_owned();
            }
        }
        for column in 0..6 {
            if random.one_in(5) {
                sheet.column_widths.push((
                    column,
                    [0.0, 8.43, 12.5, 40.0, 3.25][random.below(5) as usize],
                ));
            }
        }
        for row in 0..14 {
            if random.one_in(9) {
                sheet
                    .row_heights
                    .push((row, [12.0, 15.75, 30.0, 100.5][random.below(4) as usize]));
            }
        }
        if random.one_in(3) {
            sheet.frozen_rows = random.below(3) as u32;
            sheet.frozen_columns = random.below(3) as u32;
        }
        if random.one_in(4) {
            sheet.merged.push(Range {
                first_row: 13,
                first_column: 1,
                last_row: 13 + random.below(3) as u32,
                last_column: 2 + random.below(3) as u32,
            });
        }
        if random.one_in(4) {
            sheet.autofilter = Some(Range {
                first_row: 0,
                first_column: 0,
                last_row: random.below(10) as u32,
                last_column: random.below(5) as u32,
            });
        }
        sheets.push(sheet);
    }
    let mut names = Vec::new();
    if random.one_in(3) {
        names.push(Name {
            name: "Rate".to_owned(),
            refers_to: format!("'{}'!$A$1", sheets[0].name.replace('\'', "''")),
            sheet: String::new(),
        });
    }
    if random.one_in(5) {
        names.push(Name {
            name: "Local_1".to_owned(),
            refers_to: "0.25".to_owned(),
            sheet: sheets[sheets.len() - 1].name.clone(),
        });
    }
    let mut properties = Vec::new();
    for (key, value) in [
        ("title", "Fees & <costs>"),
        ("subject", "2026"),
        ("creator", "A. Clerk"),
        ("keywords", "fees, ledger"),
        ("description", "Line one\nline two"),
        ("created", "2026-01-31T12:00:00Z"),
        ("modified", "2026-02-01T08:30:00Z"),
    ] {
        if random.one_in(3) {
            properties.push((key.to_owned(), value.to_owned()));
        }
    }
    Workbook {
        sheets,
        names,
        date_1904,
        properties,
        styles: styles.styles,
        ..Workbook::default()
    }
}

/// A workbook with each cell's style in place of its index, which two workbooks may number
/// differently.
fn styled(mut workbook: Workbook) -> (Workbook, Vec<Style>) {
    let mut styles = Vec::new();
    for sheet in &mut workbook.sheets {
        for cell in &mut sheet.cells {
            styles.push(workbook.styles[cell.style as usize].clone());
            cell.style = 0;
        }
    }
    workbook.styles = Vec::new();
    workbook.format = String::new();
    // A file always names the font it is set in, and the usual height of a row.
    workbook.font_name = String::new();
    workbook.font_size = 0.0;
    for sheet in &mut workbook.sheets {
        sheet.usual_height = 0.0;
    }
    (workbook, styles)
}

fn package(parts: Vec<(String, Vec<u8>)>) -> Package {
    Package(parts.into_iter().collect())
}

#[test]
fn xlsx_reads_back_what_it_wrote() {
    let mut random = Random(0x9e3779b97f4a7c15);
    for case in 0..3000 {
        let made = workbook(&mut random, true);
        let parts = workbook::write(&made, "xlsx").unwrap();
        assert_eq!(parts, workbook::write(&made, "xlsx").unwrap());
        let read = workbook::read(&mut package(parts), Limits::default())
            .unwrap_or_else(|e| panic!("case {case}: {e}\n{made:#?}"));
        assert_eq!(read.format, "xlsx");
        assert_eq!(styled(read), styled(made), "case {case}");
    }
}

#[test]
fn ods_reads_back_what_it_wrote() {
    let mut random = Random(0x2545f4914f6cdd1d);
    for case in 0..3000 {
        let mut made = workbook(&mut random, false);
        let parts = workbook::write(&made, "ods").unwrap();
        let read = workbook::read(&mut package(parts), Limits::default())
            .unwrap_or_else(|e| panic!("case {case}: {e}\n{made:#?}"));
        assert_eq!(read.format, "ods");
        made.properties.sort();
        let mut read = read;
        read.properties.sort();
        // A sheet's own names are kept with the sheet, so the order among the names is not.
        read.names.sort_by(|a, b| a.name.cmp(&b.name));
        made.names.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(styled(read), styled(made), "case {case}");
    }
}

fn base() -> Vec<Vec<(String, Vec<u8>)>> {
    let mut random = Random(77);
    let mut out = Vec::new();
    while out.len() < 24 {
        let made = workbook(&mut random, false);
        out.push(workbook::write(&made, if out.len() % 2 == 0 { "xlsx" } else { "ods" }).unwrap());
    }
    out.push(crafted());
    out
}

/// The forms this writer does not use: shared and array formulas, inline and rich strings, theme
/// and indexed colours, cells without references, grouped rows.
fn crafted() -> Vec<(String, Vec<u8>)> {
    let part = |name: &str, body: &str| (name.to_owned(), body.as_bytes().to_vec());
    let relation = "http://schemas.openxmlformats.org/officeDocument/2006/relationships";
    let main = "http://schemas.openxmlformats.org/spreadsheetml/2006/main";
    vec![
        part(
            "xl/workbook.xml",
            &format!(
                "<workbook xmlns=\"{main}\" xmlns:r=\"{relation}\"><workbookPr date1904=\"false\"/><sheets><sheet name=\"S\" sheetId=\"1\" r:id=\"a\"/><sheet name=\"Chart\" sheetId=\"2\" r:id=\"c\"/></sheets><definedNames><definedName name=\"n\" localSheetId=\"0\">S!$A$1</definedName></definedNames></workbook>"
            ),
        ),
        part(
            "xl/_rels/workbook.xml.rels",
            &format!(
                "<Relationships><Relationship Id=\"a\" Type=\"{relation}/worksheet\" Target=\"worksheets/sheet1.xml\"/><Relationship Id=\"c\" Type=\"{relation}/chartsheet\" Target=\"chartsheets/sheet1.xml\"/><Relationship Id=\"s\" Type=\"{relation}/styles\" Target=\"styles.xml\"/><Relationship Id=\"t\" Type=\"{relation}/sharedStrings\" Target=\"/xl/sharedStrings.xml\"/><Relationship Id=\"h\" Type=\"{relation}/theme\" Target=\"theme/theme1.xml\"/></Relationships>"
            ),
        ),
        part(
            "xl/sharedStrings.xml",
            "<sst><si><r><t>Ri</t></r><r><rPr><b/></rPr><t>ch_x000D_</t></r><rPh sb=\"0\" eb=\"1\"><t>no</t></rPh></si></sst>",
        ),
        part(
            "xl/theme/theme1.xml",
            "<a:theme xmlns:a=\"http://schemas.openxmlformats.org/drawingml/2006/main\"><a:themeElements><a:clrScheme name=\"x\"><a:dk1><a:sysClr val=\"windowText\" lastClr=\"000000\"/></a:dk1><a:lt1><a:sysClr val=\"window\" lastClr=\"FFFFFF\"/></a:lt1><a:dk2><a:srgbClr val=\"1F497D\"/></a:dk2><a:lt2><a:srgbClr val=\"EEECE1\"/></a:lt2><a:accent1><a:srgbClr val=\"4F81BD\"/></a:accent1></a:clrScheme></a:themeElements></a:theme>",
        ),
        part(
            "xl/styles.xml",
            "<styleSheet><fonts><font><sz val=\"11\"/><name val=\"Calibri\"/></font><font><b val=\"1\"/><i val=\"0\"/><sz val=\"12\"/><color theme=\"4\" tint=\"-0.25\"/><name val=\"Calibri\"/></font></fonts><fills><fill><patternFill patternType=\"solid\"><fgColor theme=\"1\"/></patternFill></fill><fill><patternFill patternType=\"solid\"><fgColor indexed=\"10\"/></patternFill></fill></fills><borders><border><start style=\"thin\"><color theme=\"0\"/></start></border></borders><cellXfs><xf/><xf numFmtId=\"14\" fontId=\"1\" fillId=\"1\"/><xf numFmtId=\"31\"/></cellXfs></styleSheet>",
        ),
        part(
            "xl/worksheets/sheet1.xml",
            "<worksheet><sheetData><row><c t=\"s\"><v>0</v></c><c s=\"1\"><v>45000</v></c><c t=\"inlineStr\"><is><t>in</t><r><t>line</t></r></is></c></row><row r=\"3\" ht=\"20\" customHeight=\"1\"><c r=\"A3\"><f t=\"shared\" si=\"0\" ref=\"A3:A4\">B1+$C$1</f><v>1</v></c></row><row r=\"4\"><c r=\"A4\"><f t=\"shared\" si=\"0\"/><v>2</v></c><c r=\"B4\" t=\"d\"><v>2026-05-06T00:00:00Z</v></c><c r=\"C4\" t=\"b\"><v>1</v></c><c r=\"D4\" t=\"e\"><v>#N/A</v></c><c r=\"E4\" s=\"2\"><f t=\"array\" ref=\"E4\">SUM(A1:A2*B1:B2)</f></c></row></sheetData></worksheet>",
        ),
    ]
}

#[test]
fn a_workbook_written_by_others_reads() {
    let read = workbook::read(&mut package(crafted()), Limits::default()).unwrap();
    assert_eq!(read.sheets.len(), 1);
    let sheet = &read.sheets[0];
    let at = |row: u32, column: u32| {
        sheet
            .cells
            .iter()
            .find(|c| c.row == row && c.column == column)
            .unwrap_or_else(|| panic!("no cell at {row},{column}"))
    };
    assert_eq!(at(0, 0).value, CellValue::Text("Rich\r".into()));
    assert_eq!(at(0, 1).value, CellValue::Date("2023-03-15".into()));
    assert_eq!(at(0, 2).value, CellValue::Text("inline".into()));
    assert_eq!(at(3, 0).formula, "B2+$C$1");
    assert_eq!(
        at(3, 1).value,
        CellValue::Date("2026-05-06T00:00:00".into())
    );
    assert_eq!(at(3, 2).value, CellValue::Bool(true));
    assert_eq!(at(3, 3).value, CellValue::Error("#N/A".into()));
    assert_eq!(at(3, 4).formula, "SUM(A1:A2*B1:B2)");
    let style = &read.styles[at(0, 1).style as usize];
    assert_eq!(style.number_format, "mm-dd-yy");
    assert!(style.bold && !style.italic);
    assert_eq!(style.fill_color, "#ff0000");
    assert_eq!(style.font_color, "#376092");
    assert_eq!(style.borders[0].color, "#ffffff");
    assert_eq!(sheet.row_heights, [(2, 20.0)]);
    assert_eq!(read.names[0].sheet, "S");
}

#[test]
fn limits_are_refused_by_code() {
    let mut random = Random(5);
    let mut made = workbook(&mut random, false);
    while made.sheets.len() < 2 || made.sheets[0].cells.len() < 4 || made.styles.len() < 3 {
        made = workbook(&mut random, false);
    }
    for format in ["xlsx", "ods"] {
        let parts = workbook::write(&made, format).unwrap();
        let cases = [
            Limits {
                max_part_bytes: 100,
                ..Limits::default()
            },
            Limits {
                max_cells: 2,
                ..Limits::default()
            },
            Limits {
                max_sheets: 1,
                ..Limits::default()
            },
            Limits {
                max_styles: 1,
                ..Limits::default()
            },
        ];
        for limits in cases {
            let error = workbook::read(&mut package(parts.clone()), limits).unwrap_err();
            assert_eq!(
                error.code, "E_WORKBOOK_LIMIT",
                "{format} {limits:?} {error}"
            );
        }
    }
    // One long shared string used by every cell is counted at every use.
    let text: std::sync::Arc<str> = "x".repeat(30_000).into();
    let cells = (0..5000)
        .map(|row| Cell {
            row,
            column: 0,
            value: CellValue::Text(text.clone()),
            ..Cell::default()
        })
        .collect();
    let big = Workbook {
        sheets: vec![Sheet {
            name: "S".to_owned(),
            cells,
            ..Sheet::default()
        }],
        styles: vec![Style::default()],
        ..Workbook::default()
    };
    let parts = workbook::write(&big, "xlsx").unwrap();
    let error = workbook::read(&mut package(parts), Limits::default()).unwrap_err();
    assert_eq!(error.code, "E_WORKBOOK_LIMIT");
}

#[test]
fn rows_and_columns_repeated_to_the_end_of_the_sheet_are_bounded() {
    let mut parts = workbook::write(&workbook(&mut Random(3), false), "ods").unwrap();
    for (name, data) in &mut parts {
        if name == "content.xml" {
            let text = String::from_utf8(data.clone()).unwrap();
            let at = text.find("<table:table-row").unwrap();
            let bomb = "<table:table-row table:number-rows-repeated=\"1048576\"><table:table-cell office:value-type=\"float\" office:value=\"1\" table:number-columns-repeated=\"16384\"/></table:table-row>";
            *data = format!("{}{bomb}{}", &text[..at], &text[at..]).into_bytes();
        }
    }
    let error = workbook::read(&mut package(parts), Limits::default()).unwrap_err();
    assert_eq!(error.code, "E_WORKBOOK_LIMIT");
}

#[test]
fn a_model_no_program_opens_is_refused() {
    let good = Workbook {
        sheets: vec![Sheet {
            name: "S".to_owned(),
            ..Sheet::default()
        }],
        styles: vec![Style::default()],
        ..Workbook::default()
    };
    assert!(workbook::write(&good, "xlsx").is_ok());
    let code = |change: &dyn Fn(&mut Workbook)| {
        let mut bad = good.clone();
        change(&mut bad);
        workbook::write(&bad, "xlsx").unwrap_err().code
    };
    let changes: [&dyn Fn(&mut Workbook); 10] = [
        &|w| w.sheets.clear(),
        &|w| w.sheets[0].name = "a/b".to_owned(),
        &|w| w.sheets[0].name = "x".repeat(32),
        &|w| w.sheets[0].visibility = "hidden".to_owned(),
        &|w| w.sheets.push(w.sheets[0].clone()),
        &|w| {
            w.sheets[0].cells = vec![Cell::default(), Cell::default()];
        },
        &|w| {
            w.sheets[0].cells = vec![Cell {
                value: CellValue::Date("2026-02-30".to_owned()),
                ..Cell::default()
            }];
        },
        &|w| {
            let range = Range {
                first_row: 0,
                first_column: 0,
                last_row: 1,
                last_column: 1,
            };
            w.sheets[0].merged = vec![range, range];
        },
        &|w| w.properties = vec![("author".to_owned(), "x".to_owned())],
        &|w| w.styles[0].font_color = "red".to_owned(),
    ];
    for change in changes {
        assert_eq!(code(change), "E_WORKBOOK_INVALID");
    }
}

const PIECES: [&str; 24] = [
    "<",
    ">",
    "/>",
    "\"",
    "=",
    "1048576",
    "4294967295",
    "-1",
    "1e999",
    "NaN",
    "XFD1048576",
    " t=\"s\"",
    " s=\"99999\"",
    "<v>",
    "</v>",
    "<c>",
    "<si>",
    " table:number-rows-repeated=\"9999999\"",
    " table:number-columns-repeated=\"9999999\"",
    "<f t=\"shared\" si=\"0\">",
    "[.A1]",
    "'",
    "&#0;",
    "😀",
];

fn mutate(random: &mut Random, data: &mut Vec<u8>) {
    for _ in 0..1 + random.below(6) {
        let at = random.below(data.len() as u64 + 1) as usize;
        match random.below(5) {
            0 if at < data.len() => data[at] ^= 1 << random.below(8),
            1 => data.truncate(at),
            2 => {
                let end = (at + random.below(200) as usize).min(data.len());
                let copy = data[at..end].to_vec();
                let to = random.below(data.len() as u64 + 1) as usize;
                data.splice(to..to, copy);
            }
            3 => {
                let end = (at + random.below(40) as usize).min(data.len());
                data.drain(at..end);
            }
            _ => {
                let piece = PIECES[random.below(PIECES.len() as u64) as usize];
                data.splice(at..at, piece.bytes());
            }
        }
    }
}

/// Mutated parts are read, or refused with a code of this module; what is read can be written or
/// is refused as invalid.
fn damage(seed: u64, count: u64, until: Option<std::time::Instant>) -> (u64, u64) {
    let base = base();
    let mut random = Random(seed | 1);
    let limits = Limits {
        max_cells: 20_000,
        max_part_bytes: 4 << 20,
        max_text_bytes: 1 << 20,
        ..Limits::default()
    };
    let (mut tried, mut read) = (0, 0);
    loop {
        if tried >= count && until.is_none_or(|end| std::time::Instant::now() >= end) {
            return (tried, read);
        }
        let mut parts = base[random.below(base.len() as u64) as usize].clone();
        let which = random.below(parts.len() as u64) as usize;
        mutate(&mut random, &mut parts[which].1);
        tried += 1;
        match workbook::read(&mut package(parts), limits) {
            Ok(found) => {
                read += 1;
                for format in ["xlsx", "ods"] {
                    if let Err(error) = workbook::write(&found, format) {
                        assert_eq!(error.code, "E_WORKBOOK_INVALID", "{error}");
                    }
                }
            }
            Err(error) => assert!(error.code.starts_with("E_WORKBOOK_"), "{error}"),
        }
    }
}

#[test]
fn damaged_workbooks_are_read_or_refused() {
    damage(1, 4000, None);
}

/// `WORKBOOK_FUZZ=<inputs>` or more: `cargo test --release -p guion-workbook --test workbook
/// -- --ignored --nocapture`.
#[test]
#[ignore]
fn damaged_workbooks_at_length() {
    let count: u64 = std::env::var("WORKBOOK_FUZZ")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(1_000_000);
    let started = std::time::Instant::now();
    let workers: Vec<_> = (0..4u64)
        .map(|w| std::thread::spawn(move || damage(1000 + w * 7919, count / 4 + 1, None)))
        .collect();
    let mut total = (0, 0);
    for worker in workers {
        let (tried, read) = worker.join().unwrap();
        total = (total.0 + tried, total.1 + read);
    }
    println!(
        "{} mutated inputs, {} read, {} refused, {:?}",
        total.0,
        total.1,
        total.0 - total.1,
        started.elapsed()
    );
}

#[test]
fn the_cells_one_formula_fills_are_kept_in_both_formats() {
    let cell = |row, column, value: f64, formula: &str| Cell {
        row,
        column,
        value: CellValue::Number(value),
        formula: formula.to_owned(),
        ..Cell::default()
    };
    let range = |first_row, first_column, last_row, last_column| Range {
        first_row,
        first_column,
        last_row,
        last_column,
    };
    let book = Workbook {
        sheets: vec![Sheet {
            name: "S".to_owned(),
            cells: vec![
                cell(0, 0, 1.0, ""),
                cell(0, 2, 2.0, "A1:A2*2"),
                cell(0, 4, 6.0, "SUM(A1:A2*2)"),
                cell(1, 0, 2.0, ""),
                cell(1, 2, 4.0, ""),
            ],
            arrays: vec![range(0, 2, 1, 2), range(0, 4, 0, 4)],
            ..Sheet::default()
        }],
        styles: vec![Style::default()],
        ..Workbook::default()
    };
    for format in ["xlsx", "ods"] {
        let parts = workbook::write(&book, format).unwrap();
        let back = workbook::read(&mut package(parts), Limits::default()).unwrap();
        assert_eq!(back.sheets[0].arrays, book.sheets[0].arrays, "{format}");
        assert_eq!(back.sheets[0].cells, book.sheets[0].cells, "{format}");
    }
    for arrays in [
        vec![range(0, 0, 1, 0)],
        vec![range(0, 2, 1, 2), range(0, 2, 0, 2)],
        vec![range(1, 2, 0, 2)],
    ] {
        let mut bad = book.clone();
        bad.sheets[0].arrays = arrays;
        let error = workbook::write(&bad, "xlsx").unwrap_err();
        assert_eq!(error.code, "E_WORKBOOK_INVALID");
    }
}

/// A rule of each kind over cells that start at B3.
fn rules() -> Vec<Rule> {
    let range = |first_column| Range {
        first_row: 2,
        first_column,
        last_row: 9,
        last_column: first_column + 1,
    };
    let point = |kind: &str, value: &str, color: &str| Point {
        kind: kind.to_owned(),
        value: value.to_owned(),
        color: color.to_owned(),
    };
    let rule = |kind: &str, first: &str, second: &str, rank: u32| Rule {
        ranges: vec![range(1), range(5)],
        kind: kind.to_owned(),
        first: first.to_owned(),
        second: second.to_owned(),
        rank,
        style: 1,
        ..Rule::default()
    };
    let mut out = vec![
        rule("equal", "\"a, b\"", "", 0),
        rule("not-equal", "$A$1", "", 0),
        rule("greater", "10", "", 0),
        rule("at-least", "A3*2", "", 0),
        rule("less", "SUM(A$1,B3)", "", 0),
        rule("at-most", "-0.5", "", 0),
        rule("between", "1", "MAX(A1,A2)", 0),
        rule("not-between", "1", "2", 0),
        rule("contains", "fee \"x\" & <y>", "", 0),
        rule("not-contains", "fee", "", 0),
        rule("begins", "fee", "", 0),
        rule("ends", "fee", "", 0),
        rule("blank", "", "", 0),
        rule("not-blank", "", "", 0),
        rule("error", "", "", 0),
        rule("not-error", "", "", 0),
        rule("duplicate", "", "", 0),
        rule("unique", "", "", 0),
        rule("above-average", "", "", 0),
        rule("below-average", "", "", 0),
        rule("at-or-above-average", "", "", 0),
        rule("at-or-below-average", "", "", 0),
        rule("top", "", "", 10),
        rule("top-percent", "", "", 10),
        rule("bottom", "", "", 3),
        rule("bottom-percent", "", "", 25),
        rule("formula", "AND($A3>1,B3<>\"x\")", "", 0),
    ];
    let mut scale = rule("scale", "", "", 0);
    scale.points = vec![
        point("min", "", "#ff0000"),
        point("percentile", "50", "#ffff00"),
        point("max", "", "#00ff00"),
    ];
    let mut bars = rule("bars", "", "", 0);
    bars.hides_value = true;
    bars.points = vec![point("number", "0", "#336699"), point("max", "", "")];
    let mut icons = rule("icons", "3Arrows", "", 0);
    icons.points = vec![
        point("percent", "0", ""),
        point("percent", "33", ""),
        point("percent", "67", ""),
    ];
    for mut found in [scale, bars, icons] {
        found.style = 0;
        out.push(found);
    }
    out
}

/// What the sheets of a workbook hold beside their cells, with the styles in place.
fn details(book: &Workbook) -> Vec<Sheet> {
    let mut out = book.sheets.clone();
    for sheet in &mut out {
        sheet.cells.clear();
        sheet.visibility.clear();
    }
    out
}

fn looks(book: &Workbook) -> Vec<Style> {
    let at = |style: u32| book.styles[style as usize].clone();
    let sheet = &book.sheets[0];
    let lines = sheet.row_looks.iter().chain(&sheet.column_looks);
    lines
        .map(|l| at(l.style))
        .chain(sheet.rules.iter().map(|r| at(r.style)))
        .collect()
}

#[test]
fn what_a_sheet_holds_beside_its_cells_is_kept_in_both_formats() {
    let mut red = Style {
        bold: true,
        strike: true,
        font_color: "#990000".to_owned(),
        fill_color: "#ffeeee".to_owned(),
        number_format: "0.00".to_owned(),
        ..Style::default()
    };
    red.borders[3] = Border {
        line: "thin".to_owned(),
        color: "#112233".to_owned(),
    };
    let filled = Style {
        fill_color: "#eeeeee".to_owned(),
        font_name: "Georgia".to_owned(),
        ..Style::default()
    };
    let struck = Style {
        strike: true,
        indent: 2,
        horizontal: "left".to_owned(),
        ..Style::default()
    };
    let note = |row, column, author: &str, text: &str| Note {
        row,
        column,
        author: author.to_owned(),
        text: text.to_owned(),
    };
    let book = Workbook {
        sheets: vec![
            Sheet {
                name: "It's one".to_owned(),
                visibility: "visible".to_owned(),
                cells: vec![Cell {
                    row: 4,
                    column: 3,
                    value: CellValue::Text("gone".into()),
                    style: 3,
                    ..Cell::default()
                }],
                column_widths: vec![(1, 20.0), (3, 4.0)],
                row_heights: vec![(7, 30.0)],
                notes: vec![
                    note(0, 0, "A. Clerk", "Ask first.\n  Then & only then <file>."),
                    note(4, 3, "", "No one said this"),
                    note(6, 8, "B", "Far"),
                ],
                hidden_rows: vec![Span { first: 2, last: 3 }, Span { first: 7, last: 9 }],
                hidden_columns: vec![Span { first: 3, last: 6 }],
                row_looks: vec![LineLook {
                    first: 3,
                    last: 5,
                    style: 2,
                }],
                column_looks: vec![
                    LineLook {
                        first: 0,
                        last: 1,
                        style: 1,
                    },
                    LineLook {
                        first: 6,
                        last: 8,
                        style: 2,
                    },
                ],
                rules: rules(),
                usual_width: 12.0,
                usual_height: 18.0,
                no_grid_lines: true,
                tab_color: "#00aa55".to_owned(),
                ..Sheet::default()
            },
            Sheet {
                name: "Two".to_owned(),
                visibility: "visible".to_owned(),
                notes: vec![note(1, 1, "C", "Second drawing")],
                hidden_rows: vec![Span {
                    first: 40,
                    last: 1_048_575,
                }],
                ..Sheet::default()
            },
        ],
        names: vec![Name {
            name: "Local".to_owned(),
            refers_to: "'It''s one'!$A$1".to_owned(),
            sheet: "It's one".to_owned(),
        }],
        styles: vec![Style::default(), red, filled, struck],
        font_name: "Arial".to_owned(),
        font_size: 10.0,
        ..Workbook::default()
    };
    for format in ["xlsx", "ods"] {
        let parts = workbook::write(&book, format).unwrap();
        let back = workbook::read(&mut package(parts), Limits::default()).unwrap();
        assert_eq!(
            (back.font_name.as_str(), back.font_size),
            ("Arial", 10.0),
            "{format}"
        );
        assert_eq!(looks(&back), looks(&book), "{format}");
        let cell = &back.sheets[0].cells[0];
        assert_eq!(back.styles[cell.style as usize], book.styles[3], "{format}");
        assert_eq!(back.names, book.names, "{format}");
        let (mut found, mut made) = (details(&back), details(&book));
        for sheet in found.iter_mut().chain(&mut made) {
            // An .ods file gives the usual size at every column and row it speaks of.
            let (width, height) = (sheet.usual_width, sheet.usual_height);
            sheet.column_widths.retain(|w| w.1 != width);
            sheet.row_heights.retain(|h| h.1 != height);
            for rule in &mut sheet.rules {
                (rule.style, rule.stop) = (0, false);
                // A bar has one colour, and icons none.
                if rule.kind == "bars" {
                    rule.points[1].color.clear();
                }
            }
            for look in sheet.row_looks.iter_mut().chain(&mut sheet.column_looks) {
                look.style = 0;
            }
        }
        made[1].usual_height = found[1].usual_height;
        assert_eq!(found, made, "{format}");
    }
}

#[test]
fn details_that_do_not_fit_are_refused() {
    let span = |first, last| Span { first, last };
    let bad: Vec<Sheet> = vec![
        Sheet {
            hidden_rows: vec![span(3, 2)],
            ..Sheet::default()
        },
        Sheet {
            hidden_columns: vec![span(0, 16_384)],
            ..Sheet::default()
        },
        Sheet {
            notes: vec![Note::default(), Note::default()],
            ..Sheet::default()
        },
        Sheet {
            tab_color: "red".to_owned(),
            ..Sheet::default()
        },
        Sheet {
            rules: vec![Rule {
                kind: "equal".to_owned(),
                ..Rule::default()
            }],
            ..Sheet::default()
        },
        Sheet {
            column_looks: vec![
                LineLook {
                    first: 0,
                    last: 4,
                    style: 0,
                },
                LineLook {
                    first: 4,
                    last: 5,
                    style: 0,
                },
            ],
            ..Sheet::default()
        },
    ];
    for mut sheet in bad {
        sheet.name = "S".to_owned();
        let book = Workbook {
            sheets: vec![sheet],
            styles: vec![Style::default()],
            ..Workbook::default()
        };
        for format in ["xlsx", "ods"] {
            let error = workbook::write(&book, format).unwrap_err();
            assert_eq!(error.code, "E_WORKBOOK_INVALID");
        }
    }
}

/// LibreOffice spells a style's name out for XML and has the rules use the one people see.
#[test]
fn an_ods_rule_finds_its_style_by_the_name_people_see() {
    let book = Workbook {
        sheets: vec![Sheet {
            name: "One".to_owned(),
            visibility: "visible".to_owned(),
            rules: vec![Rule {
                style: 1,
                ..rules()
                    .into_iter()
                    .find(|r| r.kind == "greater")
                    .expect("a rule of its own look")
            }],
            ..Sheet::default()
        }],
        styles: vec![
            Style::default(),
            Style {
                fill_color: "#ffcccc".to_owned(),
                ..Style::default()
            },
        ],
        ..Workbook::default()
    };
    let mut parts = workbook::write(&book, "ods").unwrap();
    let find = |parts: &[(String, Vec<u8>)], part: &str| {
        let found = parts.iter().find(|(n, _)| n == part).unwrap();
        String::from_utf8(found.1.clone()).unwrap()
    };
    let content = find(&parts, "content.xml");
    let name = content.split("apply-style-name=\"").nth(1).unwrap();
    let name = name.split('"').next().unwrap().to_owned();
    let mut renamed = 0;
    for (_, data) in &mut parts {
        let Ok(text) = String::from_utf8(data.clone()) else {
            continue;
        };
        let said = format!("style:name=\"{name}\" ");
        renamed += text.matches(&said).count();
        let spelled = format!("style:name=\"spelled_20_out\" style:display-name=\"{name}\" ");
        *data = text.replace(&said, &spelled).into_bytes();
    }
    assert_eq!(renamed, 1);
    let back = workbook::read(&mut package(parts), Limits::default()).unwrap();
    let style = back.sheets[0].rules[0].style as usize;
    assert_eq!(back.styles[style].fill_color, "#ffcccc");
}
