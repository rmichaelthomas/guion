//! The Parquet reader and writer (artifact format 96), against the files in
//! `packages/frames/fixtures/parquet`. Cell values are written out literally: they were read
//! from the same files with pyarrow 26.0.1 (see `evaluation/development/frames/verify_parquet.py`
//! for the cell-by-cell comparison of every file).

use guion_compiler::compile_project_with_roots;
use guion_runtime::parquet::read::{self, Source};
use guion_runtime::parquet::write::write_columns;
use guion_runtime::parquet::{Column, ColumnView, Failure, Keys, Kind, Meter};
use guion_runtime::{HostPolicy, Runtime};
use std::path::{Path, PathBuf};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/frames/fixtures/parquet")
        .join(format!("{name}.parquet"))
}

fn with_meter<T>(
    limit: usize,
    work: impl FnOnce(&mut Meter<'_>) -> Result<T, Failure>,
) -> Result<T, Failure> {
    let used = std::cell::Cell::new(0usize);
    let mut charge = |bytes: usize| {
        let total = used.get().saturating_add(bytes);
        if total > limit {
            false
        } else {
            used.set(total);
            true
        }
    };
    let mut release = |bytes: usize| used.set(used.get().saturating_sub(bytes));
    let mut try_charge = |bytes: usize| {
        let total = used.get().saturating_add(bytes);
        if total > limit {
            false
        } else {
            used.set(total);
            true
        }
    };
    let cancelled = || false;
    let mut meter = Meter {
        charge: &mut charge,
        release: &mut release,
        try_charge: &mut try_charge,
        workers: 4,
        cancelled: &cancelled,
        decompress_limit: 1 << 30,
    };
    work(&mut meter)
}

fn read_path(name: &str, columns: &[&str]) -> Result<Vec<Column>, Failure> {
    let names: Vec<String> = columns.iter().map(|name| name.to_string()).collect();
    with_meter(1 << 30, |meter| {
        let mut source = Source::open(&fixture(name))?;
        read::read_columns(&mut source, &names, meter, &Keys::default())
    })
}

fn code(result: Result<Vec<Column>, Failure>) -> String {
    match result {
        Ok(columns) => format!("ok:{}", columns.len()),
        Err(Failure::Code(code, _)) => code.to_string(),
        Err(Failure::Io(error, _)) => format!("io:{error}"),
        Err(Failure::Allocation(_)) => "allocation".into(),
        Err(Failure::Cancelled) => "cancelled".into(),
    }
}

fn column<'a>(columns: &'a [Column], name: &str) -> &'a Column {
    columns.iter().find(|column| column.name == name).unwrap()
}

fn missing(column: &Column) -> usize {
    column.valid.iter().filter(|present| !**present).count()
}

fn present_ints(column: &Column, rows: &[usize]) -> Vec<Option<i64>> {
    rows.iter()
        .map(|row| column.valid[*row].then(|| column.ints[*row]))
        .collect()
}

fn present_floats(column: &Column, rows: &[usize]) -> Vec<Option<f64>> {
    rows.iter()
        .map(|row| column.valid[*row].then(|| column.floats[*row]))
        .collect()
}

#[test]
fn the_types_file_reads_with_the_right_kinds_lengths_and_cells() {
    for name in [
        "types.none",
        "types.snappy",
        "types.gzip",
        "types.zstd",
        "types.lz4",
        "types.v2",
    ] {
        let columns = read_path(name, &[]).unwrap_or_else(|error| panic!("{name}: {error:?}"));
        assert_eq!(columns.len(), 20, "{name}");
        let kinds: Vec<(&str, &str)> = columns
            .iter()
            .map(|column| (column.name.as_str(), column.kind.name()))
            .collect();
        assert_eq!(
            kinds,
            [
                ("i64_missing", "i64"),
                ("int32", "i64"),
                ("int8", "i64"),
                ("uint32", "i64"),
                ("uint64", "i64"),
                ("f64_missing", "f64"),
                ("f32", "f64"),
                ("bool_missing", "bool"),
                ("text_missing", "text"),
                ("ts_ms", "timestamp"),
                ("ts_us", "timestamp"),
                ("ts_ns", "timestamp"),
                ("date32", "timestamp"),
                ("dec_10_2", "f64"),
                ("dec_38_10", "f64"),
                ("float16", "f64"),
                ("uuid", "text"),
                ("time_us", "i64"),
                ("time_ms", "i64"),
                ("id", "i64"),
            ],
            "{name}"
        );
        for column in &columns {
            assert_eq!(column.valid.len(), 3000, "{name} {}", column.name);
        }
        let missing_counts: Vec<usize> = columns.iter().map(missing).collect();
        assert_eq!(
            missing_counts,
            [300, 0, 0, 0, 0, 333, 0, 428, 272, 231, 177, 158, 131, 104, 97, 0, 0, 0, 0, 0],
            "{name}"
        );
        assert_eq!(
            present_ints(column(&columns, "i64_missing"), &[0, 1, 2, 3, 11]),
            [
                None,
                Some(67000201),
                Some(55000165),
                Some(20000060),
                Some(9223372036854775807)
            ],
            "{name}"
        );
        assert_eq!(
            column(&columns, "int32").ints[..4],
            [-330000, 515000, -310000, -600000],
            "{name}"
        );
        assert_eq!(
            column(&columns, "int8").ints[..4],
            [-5, -89, 5, -44],
            "{name}"
        );
        assert_eq!(
            column(&columns, "uint64").ints[..3],
            [57000000399, 147000001029, 67000000469],
            "{name}"
        );
        let floats = column(&columns, "f64_missing");
        assert!(
            floats.floats[0] == 0.0 && floats.floats[0].is_sign_negative(),
            "{name}: -0.0"
        );
        assert_eq!(
            present_floats(floats, &[1, 2, 3, 4, 5, 12]),
            [
                Some(1e-300),
                Some(1.7e308),
                Some(5e-324),
                Some(-1.7e308),
                None,
                Some(0.1)
            ],
            "{name}"
        );
        assert_eq!(
            column(&columns, "f32").floats[..4],
            [5.125, -3.125, -8.0, 4.125],
            "{name}"
        );
        assert_eq!(
            column(&columns, "float16").floats[..3],
            [3.25, 0.5625, -4.375],
            "{name}"
        );
        assert_eq!(
            present_floats(column(&columns, "dec_10_2"), &[0, 1, 2, 3]),
            [None, Some(-1.0), Some(-24.0), Some(-16.75)],
            "{name}"
        );
        assert_eq!(
            present_floats(column(&columns, "dec_38_10"), &[0, 1, 2, 3]),
            [
                None,
                Some(0.017578125),
                Some(0.13671875),
                Some(0.0732421875)
            ],
            "{name}"
        );
        // Units: milliseconds and nanoseconds land on microseconds, flooring before 1970.
        assert_eq!(
            present_ints(column(&columns, "ts_ms"), &[0, 1, 6, 7, 8]),
            [
                None,
                Some(1283200004000),
                Some(-1000),
                Some(-1001000),
                Some(0)
            ],
            "{name}"
        );
        assert_eq!(
            present_ints(column(&columns, "ts_us"), &[0, 1, 6, 7, 8]),
            [None, Some(1283200004674), Some(-1), Some(-1000001), Some(0)],
            "{name}"
        );
        assert_eq!(
            present_ints(column(&columns, "ts_ns"), &[0, 1, 6, 7]),
            [None, Some(1283200004674), Some(-1), Some(-1000001)],
            "{name}"
        );
        assert_eq!(
            present_ints(column(&columns, "date32"), &[0, 1, 6, 7]),
            [None, Some(-1036800000000), Some(-86400000000), Some(0)],
            "{name}"
        );
        assert_eq!(
            column(&columns, "time_us").ints[..3],
            [0, 28_800_000, 57_600_000],
            "{name}"
        );
        assert_eq!(
            column(&columns, "time_ms").ints[..3],
            [0, 28_000_000, 56_000_000],
            "{name}"
        );
        let uuid = column(&columns, "uuid");
        let first = &uuid.dictionary[uuid.codes[0] as usize];
        assert_eq!(first, "7a089f30-bf55-2c1b-895b-b4d37117efcb", "{name}");
        let id = column(&columns, "id");
        assert_eq!(id.ints.iter().sum::<i64>(), 4_498_500, "{name}");
        // Text: one dictionary for the whole column, in order of first appearance across the
        // three row groups (each of which brings words the earlier ones did not use).
        let text = column(&columns, "text_missing");
        assert_eq!(
            text.dictionary,
            [
                "alpha",
                "",
                "caf\u{e9}",
                "\u{1f1ef}\u{1f1f5}",
                "gamma",
                "\u{30c7}\u{30fc}\u{30bf}",
                "\u{1f600}",
                "beta",
                "\u{6771}\u{4eac}",
                "cafe\u{301}",
                "tab\there",
                "a,b",
                "line\nbreak",
                "quote\"inside",
                "zeta",
                "omega",
                "\u{65e5}\u{672c}\u{8a9e}\u{30c6}\u{30ad}\u{30b9}\u{30c8}",
                "\u{dc}n\u{ef}code",
            ],
            "{name}"
        );
        let decoded: Vec<Option<&str>> = (0..6)
            .map(|row| text.valid[row].then(|| text.dictionary[text.codes[row] as usize].as_str()))
            .collect();
        assert_eq!(
            decoded,
            [
                Some("alpha"),
                Some(""),
                Some("caf\u{e9}"),
                Some("\u{1f1ef}\u{1f1f5}"),
                Some("gamma"),
                Some("\u{30c7}\u{30fc}\u{30bf}")
            ],
            "{name}"
        );
    }
}

#[test]
fn every_other_fixture_reads_to_the_same_cells() {
    let reference = read_path("types.snappy", &[]).unwrap();
    for name in [
        "types.v2",
        "types.v2.none",
        "types.nodict",
        "types.encodings",
        "types.pages",
    ] {
        let columns = read_path(name, &[]).unwrap_or_else(|error| panic!("{name}: {error:?}"));
        for column in &columns {
            let other = reference
                .iter()
                .find(|other| other.name == column.name)
                .unwrap_or_else(|| panic!("{name}: no column {} in the reference", column.name));
            assert_eq!(column.kind, other.kind, "{name} {}", column.name);
            assert_eq!(column.valid, other.valid, "{name} {}", column.name);
            assert_eq!(
                column.dictionary, other.dictionary,
                "{name} {}",
                column.name
            );
            let wanted = |column: &Column| -> String {
                (0..column.valid.len())
                    .map(|row| match (column.valid[row], column.kind) {
                        (false, _) => "_".to_string(),
                        (true, Kind::I64 | Kind::Timestamp) => column.ints[row].to_string(),
                        (true, Kind::F64) => column.floats[row].to_bits().to_string(),
                        (true, Kind::Bool) => column.flags[row].to_string(),
                        (true, Kind::Text) => column.codes[row].to_string(),
                        (true, _) => unreachable!("the types files hold no nested column"),
                    })
                    .collect::<Vec<_>>()
                    .join(",")
            };
            assert_eq!(wanted(column), wanted(other), "{name} {}", column.name);
        }
    }
}

#[test]
fn a_second_writer_reads_to_the_same_values() {
    let reference = read_path("types.snappy", &[]).unwrap();
    for name in ["types.duckdb.default", "types.duckdb.zstd"] {
        let columns = read_path(name, &[]).unwrap();
        assert_eq!(columns.len(), 16, "{name}");
        for column in &columns {
            let other = column_of(&reference, &column.name);
            assert_eq!(column.valid, other.valid, "{name} {}", column.name);
            if column.kind != Kind::Text {
                assert_eq!(column.ints, other.ints, "{name} {}", column.name);
                assert_eq!(
                    column
                        .floats
                        .iter()
                        .map(|v| v.to_bits())
                        .collect::<Vec<_>>(),
                    other.floats.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                    "{name} {}",
                    column.name
                );
            }
        }
    }
}

fn column_of<'a>(columns: &'a [Column], name: &str) -> &'a Column {
    column(columns, name)
}

#[test]
fn an_oversized_uint64_names_its_column_and_its_row_in_the_file() {
    let message = |name: &str| match read_path(name, &[]) {
        Err(Failure::Code(code, message)) => {
            assert_eq!(code, "E_PARQUET_VALUE", "{name}");
            message
        }
        other => panic!(
            "{name}: wanted a value error, got {:?}",
            other.map(|c| c.len())
        ),
    };
    // [1, 2**63, 3]: the second row.
    let first = message("uint64_big");
    assert!(first.contains("column `big`"), "{first}");
    assert!(first.contains("row 1 of the file"), "{first}");
    assert!(first.contains("9223372036854775808"), "{first}");
    // [1, null, 3 | 4, null, 2**63] in two row groups: the sixth row, not the third value of
    // its page or of its row group.
    let late = message("uint64_big_late");
    assert!(late.contains("column `big`"), "{late}");
    assert!(late.contains("row 5 of the file"), "{late}");
}

#[test]
fn legacy_int96_and_delta_byte_arrays_read() {
    let columns = read_path("int96", &[]).unwrap();
    assert_eq!(columns.len(), 1);
    assert_eq!(columns[0].kind, Kind::Timestamp);
    assert_eq!(
        present_ints(&columns[0], &[0, 1, 2, 3]),
        [
            Some(946684799123456),
            None,
            Some(-315619199999999),
            Some(9223329600999999)
        ]
    );
    let columns = read_path("bytearray.delta", &[]).unwrap();
    assert_eq!(columns[0].name, "name");
    let name = &columns[0];
    assert_eq!(
        name.dictionary[name.codes[0] as usize],
        "user/0000/item-00000"
    );
    assert_eq!(
        name.dictionary[name.codes[2999] as usize],
        "user/0599/item-02999"
    );
    let tag = &columns[1];
    assert_eq!(tag.dictionary[tag.codes[0] as usize], "0");
    assert_eq!(tag.dictionary[tag.codes[10] as usize], "x10");
}

#[test]
fn an_empty_file_has_columns_and_no_rows() {
    let columns = read_path("empty", &[]).unwrap();
    assert_eq!(columns.len(), 2);
    assert_eq!(columns[0].kind, Kind::I64);
    assert_eq!(columns[1].kind, Kind::Text);
    assert!(columns.iter().all(|column| column.valid.is_empty()));
    let rows = with_meter(1 << 20, |meter| {
        read::rows(
            &mut Source::open(&fixture("empty"))?,
            meter,
            &Keys::default(),
        )
    })
    .unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn the_refusal_fixtures_give_their_exact_codes() {
    for (name, wanted) in [
        ("uint64_big", "E_PARQUET_VALUE"),
        ("uint64_big_late", "E_PARQUET_VALUE"),
        ("cut", "E_PARQUET_FORMAT"),
        ("corrupt_footer", "E_PARQUET_FORMAT"),
        ("footer_too_long", "E_PARQUET_FORMAT"),
        ("not_parquet", "E_PARQUET_FORMAT"),
        ("encrypted", "E_PARQUET_KEY"),
    ] {
        assert_eq!(code(read_path(name, &[])), wanted, "{name}");
    }
    // Brotli pages read.
    assert!(code(read_path("brotli", &[])).starts_with("ok:"));
    // A list column reads, and the rest of the file with it.
    assert_eq!(code(read_path("nested", &["id", "label"])), "ok:2");
    assert_eq!(code(read_path("nested", &[])), "ok:3");
    assert_eq!(code(read_path("binary", &["n"])), "ok:1");
    // Bytes that are not UTF-8 read as bytes.
    let columns = read_path("binary", &[]).unwrap();
    assert_eq!(columns[0].kind, Kind::Bytes);
    assert_eq!(columns[0].offsets, [0, 2, 8, 8]);
    assert_eq!(columns[0].data, b"ok\xff\xfe\x00bad");
    assert_eq!(columns[0].valid, [true, true, false]);
    // Bytes that are UTF-8 read as text without an annotation.
    let columns = read_path("binary_utf8", &[]).unwrap();
    assert_eq!(columns[0].kind, Kind::Text);
    assert_eq!(columns[0].dictionary, ["plain", "ascii"]);
    // An encrypted file with no key says what to give.
    match read_path("encrypted", &[]) {
        Err(Failure::Code(_, message)) => assert!(message.contains("key"), "{message}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_column_subset_keeps_the_callers_order_and_unknown_names_are_refused() {
    let columns = read_path("types.zstd", &["id", "text_missing", "i64_missing"]).unwrap();
    let names: Vec<&str> = columns.iter().map(|column| column.name.as_str()).collect();
    assert_eq!(names, ["id", "text_missing", "i64_missing"]);
    assert_eq!(columns[0].ints[2999], 2999);
    assert_eq!(
        code(read_path("types.zstd", &["id", "nope"])),
        "E_PARQUET_COLUMN"
    );
}

#[test]
fn the_bytes_form_matches_the_path_form() {
    let names: Vec<String> = vec![];
    for name in ["types.snappy", "types.v2", "types.encodings", "int96"] {
        let bytes = std::fs::read(fixture(name)).unwrap();
        let from_bytes = with_meter(1 << 30, |meter| {
            read::read_columns(&mut Source::Bytes(&bytes), &names, meter, &Keys::default())
        })
        .unwrap();
        let from_path = read_path(name, &[]).unwrap();
        assert_eq!(from_bytes.len(), from_path.len(), "{name}");
        for (a, b) in from_bytes.iter().zip(&from_path) {
            assert_eq!(
                (&a.name, a.kind, &a.ints, &a.codes, &a.dictionary, &a.valid),
                (&b.name, b.kind, &b.ints, &b.codes, &b.dictionary, &b.valid),
                "{name}"
            );
            assert_eq!(
                a.floats.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                b.floats.iter().map(|v| v.to_bits()).collect::<Vec<_>>(),
                "{name}"
            );
            assert_eq!(a.flags, b.flags, "{name}");
        }
    }
}

#[test]
fn the_allocation_budget_stops_a_large_read_with_a_failure_and_not_an_abort() {
    let result = with_meter(10_000, |meter| {
        let mut source = Source::open(&fixture("types.snappy"))?;
        read::read_columns(&mut source, &[], meter, &Keys::default())
    });
    assert!(matches!(result, Err(Failure::Allocation(_))), "{result:?}");
}

#[test]
fn a_page_that_decompresses_past_the_ceiling_is_refused() {
    let mut charge = |_: usize| true;
    let mut release = |_: usize| {};
    let mut try_charge = |_: usize| true;
    let cancelled = || false;
    let mut meter = Meter {
        charge: &mut charge,
        release: &mut release,
        try_charge: &mut try_charge,
        workers: 4,
        cancelled: &cancelled,
        decompress_limit: 100,
    };
    let mut source = Source::open(&fixture("types.zstd")).unwrap();
    match read::read_columns(&mut source, &[], &mut meter, &Keys::default()) {
        Err(Failure::Code(code, _)) => assert_eq!(code, "E_COMPRESS_LIMIT"),
        other => panic!("{other:?}"),
    }
}

/// Seeded bytes (xorshift64).
fn seeded(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

fn read_bytes_quietly(bytes: &[u8]) -> Result<usize, Failure> {
    with_meter(64 << 20, |meter| {
        read::read_columns(&mut Source::Bytes(bytes), &[], meter, &Keys::default())
            .map(|columns| columns.len())
    })
}

#[test]
fn damaged_files_are_errors_and_never_panics() {
    for name in [
        "types.pages",
        "types.v2",
        "bytearray.delta",
        "types.encodings",
        "int96",
        "types.zstd",
    ] {
        let original = std::fs::read(fixture(name)).unwrap();
        // Every prefix of the first and last kilobyte, and a stride through the rest.
        let mut lengths: Vec<usize> = (0..1024.min(original.len())).collect();
        lengths.extend(original.len().saturating_sub(1024)..original.len());
        lengths.extend((0..original.len()).step_by(997));
        for length in lengths {
            let _ = read_bytes_quietly(&original[..length]);
        }
        // Flipped bytes: every byte of the footer region and a seeded sample of the rest.
        let footer = original.len().saturating_sub(1500);
        let mut seed = 0x9e3779b97f4a7c15u64 ^ (name.len() as u64);
        let mut positions: Vec<usize> = (footer..original.len()).collect();
        for _ in 0..1500 {
            positions.push(seeded(&mut seed) as usize % original.len());
        }
        for position in positions {
            let mut damaged = original.clone();
            damaged[position] ^= (seeded(&mut seed) as u8) | 1;
            let _ = read_bytes_quietly(&damaged);
            damaged[position] = 0xff;
            let _ = read_bytes_quietly(&damaged);
            damaged[position] = 0;
            let _ = read_bytes_quietly(&damaged);
        }
    }
}

#[test]
fn hostile_sizes_in_a_footer_do_not_allocate_what_they_claim() {
    // A footer that names enormous counts must fail on the bytes it has, not on a huge buffer.
    let original = std::fs::read(fixture("types.pages")).unwrap();
    let mut seed = 77u64;
    for _ in 0..300 {
        let mut damaged = original.clone();
        let footer_length = u32::from_le_bytes(
            damaged[damaged.len() - 8..damaged.len() - 4]
                .try_into()
                .unwrap(),
        ) as usize;
        let start = damaged.len() - 8 - footer_length;
        for _ in 0..4 {
            let at = start + seeded(&mut seed) as usize % footer_length;
            damaged[at] = 0x7f;
            if at + 1 < damaged.len() - 8 {
                damaged[at + 1] = 0xff;
            }
        }
        let _ = read_bytes_quietly(&damaged);
    }
}

fn demo_columns() -> Vec<Column> {
    let rows = 2500usize;
    let valid_every = |n: usize| -> Vec<bool> { (0..rows).map(|row| row % n != 0).collect() };
    vec![
        Column {
            name: "ints".into(),
            kind: Kind::I64,
            ints: (0..rows as i64)
                .map(|n| n * 1_000_003 - 1_500_000_000)
                .collect(),
            floats: vec![],
            flags: vec![],
            codes: vec![],
            dictionary: vec![],
            valid: valid_every(7),
            offsets: vec![],
            data: vec![],
            children: vec![],
        },
        Column {
            name: "floats".into(),
            kind: Kind::F64,
            ints: vec![],
            floats: (0..rows).map(|n| (n as f64) / 8.0 - 100.0).collect(),
            flags: vec![],
            codes: vec![],
            dictionary: vec![],
            valid: valid_every(5),
            offsets: vec![],
            data: vec![],
            children: vec![],
        },
        Column {
            name: "flags".into(),
            kind: Kind::Bool,
            ints: vec![],
            floats: vec![],
            flags: (0..rows).map(|n| n % 3 == 0).collect(),
            codes: vec![],
            dictionary: vec![],
            valid: valid_every(4),
            offsets: vec![],
            data: vec![],
            children: vec![],
        },
        Column {
            name: "words".into(),
            kind: Kind::Text,
            ints: vec![],
            floats: vec![],
            flags: vec![],
            codes: (0..rows as i64).map(|n| n % 5).collect(),
            dictionary: ["one", "", "caf\u{e9}", "\u{1f600}", "line\nbreak"]
                .map(String::from)
                .to_vec(),
            valid: valid_every(3),
            offsets: vec![],
            data: vec![],
            children: vec![],
        },
        Column {
            name: "stamps".into(),
            kind: Kind::Timestamp,
            ints: (0..rows as i64)
                .map(|n| n * 86_400_000_001 - 1_000_000_000_000)
                .collect(),
            floats: vec![],
            flags: vec![],
            codes: vec![],
            dictionary: vec![],
            valid: valid_every(11),
            offsets: vec![],
            data: vec![],
            children: vec![],
        },
    ]
}

fn write_to(path: &Path, columns: &[Column], codec: &str) -> Result<usize, Failure> {
    let views: Vec<ColumnView<'_>> = columns.iter().map(Column::view).collect();
    with_meter(1 << 30, |meter| {
        write_columns(
            path,
            &views,
            codec,
            "guion test",
            meter,
            None,
            &mut |bytes: &mut [u8]| {
                bytes.fill(7);
                Ok(())
            },
        )
    })
}

fn same_cells(a: &Column, b: &Column) {
    assert_eq!(
        (a.name.as_str(), a.kind, &a.valid),
        (b.name.as_str(), b.kind, &b.valid)
    );
    for row in 0..a.valid.len() {
        if !a.valid[row] {
            continue;
        }
        match a.kind {
            Kind::I64 | Kind::Timestamp => assert_eq!(a.ints[row], b.ints[row], "{} {row}", a.name),
            Kind::F64 => assert_eq!(
                a.floats[row].to_bits(),
                b.floats[row].to_bits(),
                "{} {row}",
                a.name
            ),
            Kind::Bool => assert_eq!(a.flags[row], b.flags[row], "{} {row}", a.name),
            Kind::Text => assert_eq!(
                a.dictionary[a.codes[row] as usize], b.dictionary[b.codes[row] as usize],
                "{} {row}",
                a.name
            ),
            Kind::Bytes | Kind::List | Kind::Struct | Kind::Map => {
                panic!("the plain write tests hold no nested column")
            }
        }
    }
}

#[test]
fn what_is_written_reads_back_for_every_kind_and_codec() {
    let dir = std::env::temp_dir().join(format!("guion-parquet-write-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let columns = demo_columns();
    for codec in ["none", "snappy", "gzip", "zstd", "brotli", "lz4_raw"] {
        let path = dir.join(format!("{codec}.parquet"));
        assert_eq!(write_to(&path, &columns, codec).unwrap(), 2500);
        let back = with_meter(1 << 30, |meter| {
            read::read_columns(&mut Source::open(&path)?, &[], meter, &Keys::default())
        })
        .unwrap();
        assert_eq!(back.len(), columns.len(), "{codec}");
        for (a, b) in columns.iter().zip(&back) {
            same_cells(a, b);
        }
        // The same frame written twice is the same file.
        let again = dir.join(format!("{codec}-again.parquet"));
        write_to(&again, &columns, codec).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            std::fs::read(&again).unwrap(),
            "{codec}"
        );
        // The footer says who wrote it.
        let bytes = std::fs::read(&path).unwrap();
        assert!(
            bytes.windows(10).any(|window| window == b"guion test"),
            "{codec}"
        );
    }
    // An empty frame (no rows) and a frame with no column.
    let empty: Vec<Column> = columns
        .iter()
        .map(|column| Column {
            name: column.name.clone(),
            kind: column.kind,
            ints: vec![],
            floats: vec![],
            flags: vec![],
            codes: vec![],
            dictionary: vec![],
            valid: vec![],
            offsets: vec![],
            data: vec![],
            children: vec![],
        })
        .collect();
    let path = dir.join("empty.parquet");
    assert_eq!(write_to(&path, &empty, "snappy").unwrap(), 0);
    let back = with_meter(1 << 20, |meter| {
        read::read_columns(&mut Source::open(&path)?, &[], meter, &Keys::default())
    })
    .unwrap();
    assert_eq!(back.len(), 5);
    assert!(back.iter().all(|column| column.valid.is_empty()));
    let path = dir.join("no-columns.parquet");
    assert_eq!(write_to(&path, &[], "snappy").unwrap(), 0);
    let back = with_meter(1 << 20, |meter| {
        read::read_columns(&mut Source::open(&path)?, &[], meter, &Keys::default())
    })
    .unwrap();
    assert!(back.is_empty());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_column_over_a_million_rows_is_split_into_row_groups_and_reads_back() {
    let dir = std::env::temp_dir().join(format!("guion-parquet-groups-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rows = 1_048_576 + 12_345;
    let column = Column {
        name: "n".into(),
        kind: Kind::I64,
        ints: (0..rows as i64).collect(),
        floats: vec![],
        flags: vec![],
        codes: vec![],
        dictionary: vec![],
        valid: vec![true; rows],
        offsets: vec![],
        data: vec![],
        children: vec![],
    };
    let path = dir.join("big.parquet");
    write_to(&path, std::slice::from_ref(&column), "zstd").unwrap();
    let back = with_meter(1 << 30, |meter| {
        read::read_columns(&mut Source::open(&path)?, &[], meter, &Keys::default())
    })
    .unwrap();
    same_cells(&column, &back[0]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn text_with_a_huge_dictionary_falls_back_to_plain_pages() {
    let dir = std::env::temp_dir().join(format!("guion-parquet-plain-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let rows = 40_000usize;
    let dictionary: Vec<String> = (0..rows).map(|n| format!("{n:0>60}")).collect();
    let column = Column {
        name: "t".into(),
        kind: Kind::Text,
        ints: vec![],
        floats: vec![],
        flags: vec![],
        codes: (0..rows as i64).collect(),
        dictionary,
        valid: vec![true; rows],
        offsets: vec![],
        data: vec![],
        children: vec![],
    };
    let path = dir.join("plain.parquet");
    write_to(&path, std::slice::from_ref(&column), "snappy").unwrap();
    let back = with_meter(1 << 30, |meter| {
        read::read_columns(&mut Source::open(&path)?, &[], meter, &Keys::default())
    })
    .unwrap();
    same_cells(&column, &back[0]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bad_write_arguments_are_typed_errors_and_leave_no_file() {
    let dir = std::env::temp_dir().join(format!("guion-parquet-bad-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let columns = demo_columns();
    let path = dir.join("bad.parquet");
    let codec = write_to(&path, &columns, "bogus").unwrap_err();
    assert!(
        matches!(codec, Failure::Code("E_PARQUET_ARGUMENT", _)),
        "{codec:?}"
    );
    let mut short = demo_columns();
    short[1].valid.pop();
    short[1].floats.pop();
    assert!(matches!(
        write_to(&path, &short, "snappy"),
        Err(Failure::Code("E_PARQUET_SHAPE", _))
    ));
    let mut twice = demo_columns();
    twice[1].name = "ints".into();
    assert!(matches!(
        write_to(&path, &twice, "snappy"),
        Err(Failure::Code("E_PARQUET_SHAPE", _))
    ));
    let mut outside = demo_columns();
    outside[3].codes[1] = 9;
    assert!(matches!(
        write_to(&path, &outside, "snappy"),
        Err(Failure::Code("E_PARQUET_SHAPE", _))
    ));
    assert!(!path.exists());
    let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
    assert!(leftovers.is_empty(), "{leftovers:?}");
    let _ = std::fs::remove_dir_all(&dir);
}

fn run_guion(source: &str, policy: HostPolicy, root: &Path) -> Result<String, String> {
    std::fs::create_dir_all(root).unwrap();
    let entry = root.join("main.gu");
    std::fs::write(&entry, source).unwrap();
    let stdlib = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../language/stdlib");
    let artifact = compile_project_with_roots(
        &entry,
        root,
        Some(&stdlib),
        &std::collections::HashMap::new(),
    )
    .unwrap_or_else(|error| panic!("{error:?}"));
    let mut runtime = Runtime::new().load(artifact, policy).unwrap();
    runtime
        .invoke("main", vec![])
        .map_err(|error| format!("{} {}", error.code, error.message))?;
    Ok(runtime.take_output())
}

const PROGRAM: &str = r#"import "std:parquet"
import "std:types"

fn text_of(result: Result[List[ParquetColumn], StdError]) -> Text:
    match result:
        Ok(columns):
            return int_to_text(len(columns)) + " columns"
        Err(problem):
            return problem.code + " " + problem.path

fn main() -> Unit:
    print(text_of(parquet_read_columns("types.parquet", [])))
    print(text_of(parquet_read_columns("types.parquet", ["id"])))
    print(text_of(parquet_read_columns("types.parquet", ["nope"])))
    print(text_of(parquet_read_columns("absent.parquet", [])))
    match parquet_rows("types.parquet"):
        Ok(rows):
            print(rows)
        Err(problem):
            print(problem.code)
    match parquet_schema("types.parquet"):
        Ok(fields):
            print(fields[1].name + " " + fields[1].physical + " " + fields[1].logical + " " + fields[1].kind)
            print(fields[3].name + " " + fields[3].physical + " " + fields[3].logical + " " + fields[3].kind)
        Err(problem):
            print(problem.code)
    match parquet_read_columns("types.parquet", ["text_missing", "id"]):
        Ok(columns):
            let words = columns[0]
            print(words.name + " " + words.kind + " " + int_to_text(len(words.dictionary)) + " " + words.dictionary[0])
            print(int_to_text(array_get(columns[1].ints, 2999)))
            match parquet_write_columns("out.parquet", columns, "zstd"):
                Ok(rows):
                    print(rows)
                Err(problem):
                    print(problem.code + " " + problem.message)
            match parquet_write_columns("out.parquet", columns, "snappy"):
                Ok(rows):
                    print(rows)
                Err(problem):
                    print(problem.code)
            match parquet_write_columns("out2.parquet", columns, "bogus"):
                Ok(rows):
                    print(rows)
                Err(problem):
                    print(problem.code)
            match parquet_read_columns("out.parquet", []):
                Ok(back):
                    print(int_to_text(len(back)) + " " + back[0].name + " " + back[1].name)
                Err(problem):
                    print(problem.code)
        Err(problem):
            print(problem.code)
"#;

#[test]
fn a_guion_program_reads_writes_and_reports_typed_errors() {
    let root = std::env::temp_dir().join(format!("guion-parquet-program-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::copy(fixture("types.snappy"), root.join("types.parquet")).unwrap();
    let policy = HostPolicy {
        file_root: Some(root.clone()),
        allow_file_read: true,
        allow_file_write: true,
        ..HostPolicy::default()
    };
    let output = run_guion(PROGRAM, policy, &root).unwrap();
    let _ = std::fs::remove_dir_all(&root);
    assert_eq!(
        output,
        "20 columns\n1 columns\nE_PARQUET_COLUMN types.parquet\nR_FILE_NOT_FOUND absent.parquet\n3000\n\
         int32 INT32  i64\nuint32 INT32 INT(32,false) i64\n\
         text_missing text 18 alpha\n2999\n3000\n3000\nE_PARQUET_ARGUMENT\n2 text_missing id\n"
    );
}

#[test]
fn a_read_over_the_allocation_limit_is_an_error_the_program_can_handle() {
    let root = std::env::temp_dir().join(format!("guion-parquet-limit-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    std::fs::copy(fixture("types.snappy"), root.join("types.parquet")).unwrap();
    let policy = HostPolicy {
        file_root: Some(root.clone()),
        allow_file_read: true,
        allow_file_write: true,
        allocation_limit_bytes: 50_000,
        ..HostPolicy::default()
    };
    let output = run_guion(PROGRAM, policy, &root).unwrap();
    let _ = std::fs::remove_dir_all(&root);
    println!("{output}");
    // a read that needs more than the allowance is a typed error the program handles, not a fault
    assert!(output.contains("E_PARQUET_LIMIT"), "{output}");
}

#[test]
fn a_program_without_the_file_grant_is_refused() {
    let root = std::env::temp_dir().join(format!("guion-parquet-deny-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let output = run_guion(
        r#"import "std:parquet"
import "std:types"

fn main() -> Unit:
    match parquet_rows("types.parquet"):
        Ok(rows):
            print(rows)
        Err(problem):
            print(problem.code)
"#,
        HostPolicy::default(),
        &root,
    )
    .unwrap();
    let _ = std::fs::remove_dir_all(&root);
    assert!(output.starts_with("R_HOST_DENIED"), "{output}");
}

/// Reads `name` with `workers` threads allowed and a budget of `limit` bytes; returns the
/// columns and the bytes still charged at the end (the columns' own storage is charged to the
/// builders and not given back, so the reading's transient charges are what is compared).
fn read_with_workers(
    name: &str,
    workers: usize,
    limit: usize,
) -> (Result<Vec<Column>, Failure>, usize) {
    let used = std::cell::Cell::new(0usize);
    let take = |bytes: usize| {
        let total = used.get().saturating_add(bytes);
        if total > limit {
            false
        } else {
            used.set(total);
            true
        }
    };
    let mut charge = take;
    let mut try_charge = take;
    let mut release = |bytes: usize| used.set(used.get().saturating_sub(bytes));
    let cancelled = || false;
    let mut meter = Meter {
        charge: &mut charge,
        release: &mut release,
        try_charge: &mut try_charge,
        workers,
        cancelled: &cancelled,
        decompress_limit: 1 << 30,
    };
    let result = Source::open(&fixture(name))
        .and_then(|mut source| read::read_columns(&mut source, &[], &mut meter, &Keys::default()));
    (result, used.get())
}

#[test]
fn pages_decompressed_on_several_threads_give_the_same_columns_and_charges() {
    for name in [
        "types.zstd",
        "types.snappy",
        "types.gzip",
        "types.lz4",
        "types.pages",
        "types.duckdb.zstd",
        "types.v2",
        "brotli",
    ] {
        let (serial, serial_used) = read_with_workers(name, 1, usize::MAX / 2);
        let serial = serial.unwrap_or_else(|error| panic!("{name}: {error:?}"));
        for workers in [2, 4, 64] {
            let (parallel, used) = read_with_workers(name, workers, usize::MAX / 2);
            assert_eq!(
                parallel.unwrap_or_else(|error| panic!("{name}: {error:?}")),
                serial,
                "{name} with {workers} workers"
            );
            // Nothing a page was charged is left charged, whichever way it was read.
            assert_eq!(used, serial_used, "{name} with {workers} workers");
        }
    }
}

#[test]
fn a_budget_too_small_for_read_ahead_still_reads_and_a_smaller_one_still_refuses() {
    let (whole, used) = read_with_workers("types.pages", 1, usize::MAX / 2);
    let whole = whole.unwrap();
    // The tightest budget the serial read passes is passed with threads too: read-ahead that
    // does not fit is skipped rather than refused.
    let mut tight = used + 1;
    while read_with_workers("types.pages", 1, tight).0.is_err() {
        tight += tight / 8 + 1;
    }
    let (parallel, _) = read_with_workers("types.pages", 8, tight);
    assert_eq!(parallel.unwrap(), whole);
    let (refused, left) = read_with_workers("types.pages", 8, 1000);
    assert!(
        matches!(refused, Err(Failure::Allocation(_))),
        "{refused:?}"
    );
    assert_eq!(left, 0);
}

#[test]
fn a_pandas_file_gives_each_timestamp_its_zone() {
    let columns = read_path("tz.pandas", &[]).unwrap();
    let zone = |name: &str| column_of(&columns, name).dictionary.clone();
    assert_eq!(zone("utc"), ["UTC"]);
    assert_eq!(zone("ny"), ["America/New_York"]);
    assert_eq!(zone("naive"), Vec::<String>::new());
    assert_eq!(zone("fixed"), ["+05:30"]);
    // The values are the instants: 2024-03-01 10:20:30 UTC and 2024-07-01 00:00:00 UTC.
    for name in ["utc", "ny", "naive", "fixed"] {
        let column = column_of(&columns, name);
        assert_eq!(column.valid, [true, true, false], "{name}");
        assert_eq!(
            [column.ints[0], column.ints[1]],
            [1_709_288_430_000_000, 1_719_792_000_000_000],
            "{name}"
        );
    }
}

#[test]
fn a_timestamp_zone_is_written_and_read_back() {
    let stamp = |name: &str, zone: Option<&str>| Column {
        name: name.into(),
        kind: Kind::Timestamp,
        ints: vec![1_709_288_430_000_000, 0, 5],
        floats: vec![],
        flags: vec![],
        codes: vec![],
        dictionary: zone.map(String::from).into_iter().collect(),
        valid: vec![true, false, true],
        offsets: vec![],
        data: vec![],
        children: vec![],
    };
    let columns = vec![
        stamp("paris", Some("Europe/Paris")),
        stamp("utc", Some("UTC")),
        stamp("naive", None),
    ];
    let path = std::env::temp_dir().join(format!("guion-tz-{}.parquet", std::process::id()));
    write_to(&path, &columns, "snappy").unwrap();
    let names: Vec<String> = Vec::new();
    let back = with_meter(1 << 30, |meter| {
        let mut source = Source::open(&path)?;
        read::read_columns(&mut source, &names, meter, &Keys::default())
    })
    .unwrap();
    let _ = std::fs::remove_file(&path);
    assert_eq!(column_of(&back, "paris").dictionary, ["Europe/Paris"]);
    assert_eq!(column_of(&back, "utc").dictionary, ["UTC"]);
    assert!(column_of(&back, "naive").dictionary.is_empty());
    for name in ["paris", "utc", "naive"] {
        same_cells(column_of(&columns, name), column_of(&back, name));
    }
}

/// The unit of a timestamp column rides in `offsets` (1 milliseconds, 3 nanoseconds), `ints` stay whole microseconds and `codes` hold the
/// nanoseconds below them; a time of day is an `i64` column with `offsets` 12 or 13. Each unit is written and read as itself.
#[test]
fn timestamp_and_time_units_are_written_and_read_as_themselves() {
    let column = |name: &str, kind: Kind, ints: Vec<i64>, codes: Vec<i64>, unit: i64| Column {
        name: name.into(),
        kind,
        ints,
        floats: vec![],
        flags: vec![],
        codes,
        dictionary: vec![],
        valid: vec![true, false, true, true],
        offsets: vec![unit],
        data: vec![],
        children: vec![],
    };
    // 2020-01-01 00:00:00.123456789, nothing, the instant before the epoch (-1 ns), and a whole millisecond
    let columns = vec![
        column(
            "ns",
            Kind::Timestamp,
            vec![1_577_836_800_123_456, 0, -1, 7_000],
            vec![789, 0, 999, 0],
            3,
        ),
        column(
            "ms",
            Kind::Timestamp,
            vec![1_577_836_800_123_000, 0, -1_000, 7_000],
            vec![],
            1,
        ),
        column(
            "tn",
            Kind::I64,
            vec![3_661_123_456, 0, 0, 86_399_999_999],
            vec![789, 0, 1, 999],
            13,
        ),
        column("tu", Kind::I64, vec![3_661_123_456, 0, 0, 5], vec![], 12),
    ];
    let path = std::env::temp_dir().join(format!("guion-units-{}.parquet", std::process::id()));
    write_to(&path, &columns, "snappy").unwrap();
    let names: Vec<String> = Vec::new();
    let back = with_meter(1 << 30, |meter| {
        let mut source = Source::open(&path)?;
        read::read_columns(&mut source, &names, meter, &Keys::default())
    })
    .unwrap();
    let _ = std::fs::remove_file(&path);
    for name in ["ns", "ms", "tn", "tu"] {
        let (want, got) = (column_of(&columns, name), column_of(&back, name));
        assert_eq!(got.ints, want.ints, "{name}");
        assert_eq!(got.offsets, want.offsets, "{name}");
        assert_eq!(got.codes, want.codes, "{name}");
        assert_eq!(got.valid, want.valid, "{name}");
    }
}

/// A duration is an `i64` column whose `offsets` are 20 (seconds) to 23 (nanoseconds), flat or inside a list; the file's Arrow schema carries
/// the type, and the smallest nanosecond timestamp (whole microseconds -9223372036854776 and 192 nanoseconds) is written and read exactly.
#[test]
fn durations_ride_in_the_arrow_schema_and_the_smallest_nanosecond_timestamp_is_exact() {
    let leaf = |name: &str, kind: Kind, ints: Vec<i64>, codes: Vec<i64>, unit: i64| Column {
        name: name.into(),
        kind,
        ints,
        floats: vec![],
        flags: vec![],
        codes,
        dictionary: vec![],
        valid: vec![true, false, true],
        offsets: vec![unit],
        data: vec![],
        children: vec![],
    };
    let mut list = leaf("l", Kind::List, vec![], vec![], 0);
    list.valid = vec![true, true, false];
    list.offsets = vec![0, 2, 3, 3];
    let mut element = leaf("element", Kind::I64, vec![5, -6, 7], vec![], 21);
    element.valid = vec![true, true, true];
    list.children = vec![element];
    let columns = vec![
        leaf("s", Kind::I64, vec![1, 0, i64::MIN], vec![], 20),
        leaf("n", Kind::I64, vec![i64::MAX, 0, -3], vec![], 23),
        leaf("plain", Kind::I64, vec![1, 0, 3], vec![], 0),
        leaf(
            "t",
            Kind::Timestamp,
            vec![-9_223_372_036_854_776, 0, 9_223_372_036_854_775],
            vec![192, 0, 807],
            3,
        ),
        list,
    ];
    let path = std::env::temp_dir().join(format!("guion-durations-{}.parquet", std::process::id()));
    write_to(&path, &columns, "none").unwrap();
    let names: Vec<String> = Vec::new();
    let back = with_meter(1 << 30, |meter| {
        let mut source = Source::open(&path)?;
        read::read_columns(&mut source, &names, meter, &Keys::default())
    })
    .unwrap();
    let _ = std::fs::remove_file(&path);
    for name in ["s", "n", "plain", "t"] {
        let (want, got) = (column_of(&columns, name), column_of(&back, name));
        assert_eq!(got.ints, want.ints, "{name}");
        if name != "plain" {
            assert_eq!(got.offsets, want.offsets, "{name}");
        }
        assert_eq!(got.codes, want.codes, "{name}");
    }
    let inner = &column_of(&back, "l").children[0];
    assert_eq!(inner.offsets, vec![21]);
    assert_eq!(inner.ints, vec![5, -6, 7]);
}
