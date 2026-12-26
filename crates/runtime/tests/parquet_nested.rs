//! Nested columns, bytes, LZO pages and Parquet Modular Encryption (artifact format 112), against
//! the files in `packages/frames/fixtures/parquet` and `parquet-testing`. The expected text of
//! every file is what pyarrow 26.0.1 reads from it (`evaluation/development/frames/
//! parquet_reference.py` writes it; the layout is described there). The encrypted files of the
//! Apache parquet-testing repository are read with its published keys.

use guion_runtime::parquet::read::{self, Source};
use guion_runtime::parquet::write::{write_columns, Encryption};
use guion_runtime::parquet::{Column, ColumnView, Failure, Keys, Kind, Meter};
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../packages/frames/fixtures")
}

fn with_meter<T>(work: impl FnOnce(&mut Meter<'_>) -> Result<T, Failure>) -> Result<T, Failure> {
    let mut charge = |_: usize| true;
    let mut release = |_: usize| {};
    let mut try_charge = |_: usize| true;
    let cancelled = || false;
    let mut meter = Meter {
        charge: &mut charge,
        release: &mut release,
        try_charge: &mut try_charge,
        workers: 2,
        cancelled: &cancelled,
        decompress_limit: 1 << 30,
    };
    work(&mut meter)
}

fn read_file(path: &Path, keys: &Keys) -> Result<Vec<Column>, Failure> {
    with_meter(|meter| read::read_columns(&mut Source::open(path)?, &[], meter, keys))
}

fn failure_code(result: Result<Vec<Column>, Failure>) -> String {
    match result {
        Ok(columns) => format!("ok:{}", columns.len()),
        Err(Failure::Code(code, _)) => code.to_string(),
        Err(other) => format!("{other:?}"),
    }
}

fn quote(text: &str) -> String {
    let mut out = String::from("\"");
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn cell(column: &Column, row: usize) -> String {
    if !column.valid[row] {
        return "null".into();
    }
    let span = |at: usize| (column.offsets[at] as usize)..(column.offsets[at + 1] as usize);
    match column.kind {
        Kind::I64 | Kind::Timestamp => column.ints[row].to_string(),
        Kind::F64 => format!("f:{:?}", column.floats[row]),
        Kind::Bool => column.flags[row].to_string(),
        Kind::Text => quote(&column.dictionary[column.codes[row] as usize]),
        Kind::Bytes => format!(
            "x:{}",
            column.data[span(row)]
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect::<String>()
        ),
        Kind::List => format!(
            "[{}]",
            span(row)
                .map(|at| cell(&column.children[0], at))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Kind::Struct => format!(
            "{{{}}}",
            column
                .children
                .iter()
                .map(|child| format!("{}:{}", quote(&child.name), cell(child, row)))
                .collect::<Vec<_>>()
                .join(",")
        ),
        Kind::Map => format!(
            "{{{}}}",
            span(row)
                .map(|at| format!(
                    "[{},{}]",
                    cell(&column.children[0], at),
                    cell(&column.children[1], at)
                ))
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

fn render(columns: &[Column]) -> String {
    let mut out = String::new();
    for column in columns {
        out.push_str(&format!("column {} {}\n", column.name, column.kind.name()));
        for row in 0..column.valid.len() {
            out.push_str(&cell(column, row));
            out.push('\n');
        }
    }
    out
}

fn expected(path: &str) -> String {
    std::fs::read_to_string(fixtures().join(path)).unwrap()
}

fn same_text(wanted: &str, got: &str, what: &str) {
    let wanted: Vec<&str> = wanted.lines().collect();
    let got: Vec<&str> = got.lines().collect();
    assert_eq!(wanted.len(), got.len(), "{what}: line count");
    for (at, (w, g)) in wanted.iter().zip(&got).enumerate() {
        assert_eq!(w, g, "{what}: line {at}");
    }
}

#[test]
fn nested_files_read_to_what_pyarrow_reads() {
    for (file, golden) in [
        (
            "parquet/nested_deep.zstd",
            "parquet/expected/nested_deep.zstd",
        ),
        ("parquet/nested_deep.v2", "parquet/expected/nested_deep.v2"),
        (
            "parquet/nested_deep.gzip",
            "parquet/expected/nested_deep.gzip",
        ),
        (
            "parquet/nested_deep.empty",
            "parquet/expected/nested_deep.empty",
        ),
        (
            "parquet-testing/nested_lists.snappy",
            "parquet-testing/expected/nested_lists.snappy",
        ),
        (
            "parquet-testing/nested_maps.snappy",
            "parquet-testing/expected/nested_maps.snappy",
        ),
        (
            "parquet-testing/nested_structs.rust",
            "parquet-testing/expected/nested_structs.rust",
        ),
        (
            "parquet-testing/list_columns",
            "parquet-testing/expected/list_columns",
        ),
        (
            "parquet-testing/old_list_structure",
            "parquet-testing/expected/old_list_structure",
        ),
    ] {
        let columns = read_file(
            &fixtures().join(format!("{file}.parquet")),
            &Keys::default(),
        )
        .unwrap_or_else(|failure| panic!("{file}: {failure:?}"));
        same_text(&expected(&format!("{golden}.txt")), &render(&columns), file);
    }
}

#[test]
fn bytes_columns_hold_what_is_not_text() {
    let columns = read_file(&fixtures().join("parquet/binary.parquet"), &Keys::default()).unwrap();
    assert_eq!(columns[0].kind, Kind::Bytes);
    assert_eq!(columns[0].offsets, [0, 2, 8, 8]);
    assert_eq!(columns[0].data, b"ok\xff\xfe\x00bad");
    assert_eq!(columns[0].valid, [true, true, false]);
    assert_eq!(columns[1].kind, Kind::I64);
}

#[test]
fn lzo_pages_read_raw_and_in_hadoop_framing() {
    let wanted = expected("parquet/expected/lzo.txt");
    for file in ["lzo_raw", "lzo_hadoop"] {
        let columns = read_file(
            &fixtures().join(format!("parquet/{file}.parquet")),
            &Keys::default(),
        )
        .unwrap();
        same_text(&wanted, &render(&columns), file);
    }
}

fn keys_of(file: &str) -> Vec<Vec<u8>> {
    // `encrypted.keys.json` is `{"file": ["hex", ...], ...}`; the data keys in the order the key
    // tools wrapped them: the footer key, then one for each column key.
    let text = expected("parquet/encrypted.keys.json");
    let start = text.find(&format!("\"{file}\"")).unwrap();
    let list = &text[text.find('[').map(|_| start).unwrap()..];
    let open = list.find('[').unwrap();
    let close = list.find(']').unwrap();
    list[open + 1..close]
        .split(',')
        .map(|item| item.trim().trim_matches('"'))
        .filter(|item| !item.is_empty())
        .map(|hex| {
            (0..hex.len() / 2)
                .map(|at| u8::from_str_radix(&hex[at * 2..at * 2 + 2], 16).unwrap())
                .collect()
        })
        .collect()
}

#[test]
fn pyarrow_encrypted_files_read_with_their_keys() {
    let wanted = expected("parquet/expected/encrypted.txt");
    for (file, names) in [
        ("encrypted", vec!["id"]),
        ("encrypted_plain_footer", vec!["id"]),
        ("encrypted_ctr", vec!["id", "tags"]),
        ("encrypted_nested", vec!["tags", "pt.x"]),
        ("encrypted_uniform", vec![]),
    ] {
        let keys = keys_of(&format!("{file}.parquet"));
        let given = Keys {
            footer: keys[0].clone(),
            columns: names
                .iter()
                .zip(&keys[1..])
                .map(|(name, key)| (name.to_string(), key.clone()))
                .collect(),
            aad_prefix: vec![],
            pack_text: None,
        };
        let path = fixtures().join(format!("parquet/{file}.parquet"));
        let columns =
            read_file(&path, &given).unwrap_or_else(|failure| panic!("{file}: {failure:?}"));
        same_text(&wanted, &render(&columns), file);
        // The wrong footer key, and no key at all, are `E_PARQUET_KEY`.
        let wrong = Keys {
            footer: vec![0; 16],
            ..given.clone()
        };
        assert_eq!(
            failure_code(read_file(&path, &wrong)),
            "E_PARQUET_KEY",
            "{file}"
        );
        assert_eq!(
            failure_code(read_file(&path, &Keys::default())),
            "E_PARQUET_KEY",
            "{file}"
        );
        if !names.is_empty() {
            // The footer key alone opens the footer and the columns it encrypts, not the others.
            let footer_only = Keys {
                columns: vec![],
                ..given.clone()
            };
            if file != "encrypted_plain_footer" {
                assert_eq!(
                    failure_code(read_file(&path, &footer_only)),
                    "E_PARQUET_KEY",
                    "{file}"
                );
            }
        }
    }
}

#[test]
fn a_plaintext_footer_still_lets_the_open_columns_read_without_keys() {
    // The file keeps its footer in the clear; with no key at all the columns that are not
    // encrypted read, and the encrypted one is refused by name.
    let path = fixtures().join("parquet/encrypted_plain_footer.parquet");
    let names: Vec<String> = vec!["v".into(), "tags".into()];
    let columns = with_meter(|meter| {
        read::read_columns(&mut Source::open(&path)?, &names, meter, &Keys::default())
    })
    .unwrap();
    assert_eq!(columns.len(), 2);
    assert_eq!(columns[0].kind, Kind::F64);
    let message = match with_meter(|meter| {
        read::read_columns(
            &mut Source::open(&path)?,
            &["id".to_string()],
            meter,
            &Keys::default(),
        )
    }) {
        Err(Failure::Code("E_PARQUET_KEY", message)) => message,
        other => panic!("{other:?}"),
    };
    assert!(message.contains("id"), "{message}");
}

fn string(text: &str) -> Vec<u8> {
    text.as_bytes().to_vec()
}

#[test]
fn the_apache_encrypted_files_read_with_the_published_keys() {
    let wanted = expected("parquet-testing/expected/encrypted.txt");
    let sixteen = |double: &str, float: &str| Keys {
        footer: string("0123456789012345"),
        columns: vec![
            ("double_field".into(), string(double)),
            ("float_field".into(), string(float)),
        ],
        aad_prefix: vec![],
        pack_text: None,
    };
    let thirty_two = |prefix: &[u8]| Keys {
        footer: string("01234567890123456789012345678901"),
        columns: (1..=8)
            .map(|n| {
                (
                    format!("kc{n}"),
                    format!("1234567890123456789012345678901{}", n + 1).into_bytes(),
                )
            })
            .collect(),
        aad_prefix: prefix.to_vec(),
        pack_text: None,
    };
    let plain = sixteen("1234567890123450", "1234567890123451");
    let mut tester = plain.clone();
    tester.aad_prefix = string("tester");
    let mut thirty_two_keys = thirty_two(b"");
    thirty_two_keys.columns[0].1 = string("12345678901234567890123456789012");
    for (file, keys) in [
        (
            "uniform_encryption",
            Keys {
                footer: string("0123456789012345"),
                ..Keys::default()
            },
        ),
        ("encrypt_columns_and_footer", plain.clone()),
        ("encrypt_columns_and_footer_ctr", plain.clone()),
        ("encrypt_columns_plaintext_footer", plain.clone()),
        ("encrypt_columns_plaintext_footer_ctr", plain.clone()),
        ("encrypt_columns_and_footer_aad", tester.clone()),
        (
            "encrypt_columns_and_footer_disable_aad_storage",
            tester.clone(),
        ),
        (
            "aes256/uniform_encryption",
            Keys {
                footer: string("01234567890123456789012345678901"),
                ..Keys::default()
            },
        ),
        ("aes256/encrypt_columns_and_footer", thirty_two(b"")),
        ("aes256/encrypt_columns_and_footer_ctr", thirty_two(b"")),
        ("aes256/encrypt_columns_plaintext_footer", thirty_two(b"")),
        (
            "aes256/encrypt_columns_and_footer_disable_aad_storage",
            thirty_two(b"tester"),
        ),
    ] {
        let path = fixtures().join(format!("parquet-testing/{file}.parquet.encrypted"));
        let columns =
            read_file(&path, &keys).unwrap_or_else(|failure| panic!("{file}: {failure:?}"));
        same_text(&wanted, &render(&columns), file);
    }
    // The values themselves, from the way the files were made (the Parquet C++ writer test):
    // `boolean_field` alternates, `int32_field` counts in thousands, `double_field` is `i * 1.1111111`.
    let columns = read_file(
        &fixtures().join("parquet-testing/uniform_encryption.parquet.encrypted"),
        &Keys {
            footer: string("0123456789012345"),
            ..Keys::default()
        },
    )
    .unwrap();
    let named = |name: &str| columns.iter().find(|column| column.name == name).unwrap();
    for row in 0..50usize {
        assert_eq!(named("boolean_field").flags[row], row % 2 == 0);
        assert_eq!(named("int32_field").ints[row], row as i64 * 1000);
        assert_eq!(named("double_field").floats[row], row as f64 * 1.1111111);
        assert_eq!(
            named("float_field").floats[row],
            f64::from(row as f32 * 1.1f32)
        );
    }
    // A file whose AAD prefix is not stored needs the prefix: without it, or with another,
    // nothing opens.
    let path = fixtures()
        .join("parquet-testing/encrypt_columns_and_footer_disable_aad_storage.parquet.encrypted");
    assert_eq!(failure_code(read_file(&path, &plain)), "E_PARQUET_KEY");
    let mut other = plain.clone();
    other.aad_prefix = string("testes");
    assert_eq!(failure_code(read_file(&path, &other)), "E_PARQUET_KEY");
    // A stored prefix checked against the caller's: a different one is refused.
    let path = fixtures().join("parquet-testing/encrypt_columns_and_footer_aad.parquet.encrypted");
    assert_eq!(failure_code(read_file(&path, &other)), "E_PARQUET_KEY");
    let _ = thirty_two_keys;
}

// ---- writing ------------------------------------------------------------------------------

fn text_child(name: &str, values: &[Option<&str>]) -> Column {
    let mut dictionary: Vec<String> = Vec::new();
    let mut codes = Vec::new();
    for value in values {
        let word = value.unwrap_or("");
        let at = dictionary
            .iter()
            .position(|entry| entry == word)
            .unwrap_or_else(|| {
                dictionary.push(word.to_string());
                dictionary.len() - 1
            });
        codes.push(at as i64);
    }
    Column {
        valid: values.iter().map(Option::is_some).collect(),
        codes,
        dictionary,
        ..Column::empty(name, Kind::Text)
    }
}

fn int_child(name: &str, values: &[Option<i64>]) -> Column {
    Column {
        ints: values.iter().map(|value| value.unwrap_or(0)).collect(),
        valid: values.iter().map(Option::is_some).collect(),
        ..Column::empty(name, Kind::I64)
    }
}

/// A list of integers, a struct holding a list of text, a map of text to integer, bytes, and a
/// list of lists, with a missing value at every level.
fn nested_columns() -> Vec<Column> {
    let ints = Column {
        offsets: vec![0, 3, 3, 5, 5],
        valid: vec![true, true, true, false],
        children: vec![int_child(
            "element",
            &[Some(1), None, Some(3), Some(4), Some(5)],
        )],
        ..Column::empty("ints", Kind::List)
    };
    let inner = Column {
        offsets: vec![0, 2, 2, 3, 3],
        valid: vec![true, true, true, false],
        children: vec![text_child("element", &[Some("a"), None, Some("c")])],
        ..Column::empty("tags", Kind::List)
    };
    let record = Column {
        valid: vec![true, false, true, true],
        children: vec![int_child("n", &[Some(7), Some(8), None, Some(9)]), inner],
        ..Column::empty("record", Kind::Struct)
    };
    let map = Column {
        offsets: vec![0, 2, 2, 3, 3],
        valid: vec![true, true, false, true],
        children: vec![
            text_child("key", &[Some("x"), Some("y"), Some("z")]),
            int_child("value", &[Some(1), None, Some(3)]),
        ],
        ..Column::empty("pairs", Kind::Map)
    };
    let bytes = Column {
        offsets: vec![0, 2, 2, 5, 5],
        data: vec![0xff, 0x00, 1, 2, 3],
        valid: vec![true, true, true, false],
        ..Column::empty("blob", Kind::Bytes)
    };
    let rows = Column {
        offsets: vec![0, 2, 3, 3, 4],
        valid: vec![true, true, false, true],
        children: vec![Column {
            offsets: vec![0, 1, 1, 3, 3],
            valid: vec![true, false, true, true],
            children: vec![int_child("element", &[Some(1), Some(2), Some(3)])],
            ..Column::empty("element", Kind::List)
        }],
        ..Column::empty("grid", Kind::List)
    };
    vec![ints, record, map, bytes, rows]
}

fn write(path: &Path, columns: &[Column], codec: &str, encryption: Option<&Encryption>) {
    let views: Vec<ColumnView<'_>> = columns.iter().map(Column::view).collect();
    with_meter(|meter| {
        write_columns(
            path,
            &views,
            codec,
            "guion test",
            meter,
            encryption,
            &mut |bytes| {
                for (at, byte) in bytes.iter_mut().enumerate() {
                    *byte = (at * 37 + 11) as u8;
                }
                Ok(())
            },
        )
    })
    .unwrap_or_else(|failure| panic!("{failure:?}"));
}

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("guion-parquet-nested-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    dir.join(name)
}

#[test]
fn nested_and_bytes_columns_round_trip_through_every_codec() {
    let columns = nested_columns();
    let wanted = render(&columns);
    for codec in ["none", "snappy", "gzip", "zstd", "brotli", "lz4_raw"] {
        let path = scratch(&format!("nested-{codec}.parquet"));
        write(&path, &columns, codec, None);
        let back = read_file(&path, &Keys::default()).unwrap();
        same_text(&wanted, &render(&back), codec);
    }
}

#[test]
fn encrypted_files_round_trip_in_every_layout_and_refuse_wrong_keys() {
    let columns = nested_columns();
    let wanted = render(&columns);
    let footer = string("0123456789abcdef");
    let column_key = string("fedcba9876543210fedcba9876543210");
    for (ctr, plaintext_footer, store_aad_prefix, per_column) in [
        (false, false, true, false),
        (true, false, true, false),
        (false, true, true, false),
        (true, true, true, true),
        (false, false, false, true),
        (true, false, false, true),
    ] {
        let encryption = Encryption {
            ctr,
            plaintext_footer,
            store_aad_prefix,
            footer_key: footer.clone(),
            footer_key_metadata: b"kf".to_vec(),
            columns: if per_column {
                vec![
                    ("ints".into(), column_key.clone(), b"kc1".to_vec()),
                    ("record.tags".into(), column_key.clone(), vec![]),
                    ("pairs".into(), column_key.clone(), b"kc2".to_vec()),
                ]
            } else {
                vec![]
            },
            aad_prefix: string("guion-test"),
        };
        let label = format!(
            "ctr={ctr} plain={plaintext_footer} store={store_aad_prefix} cols={per_column}"
        );
        let path = scratch("encrypted.parquet");
        write(&path, &columns, "zstd", Some(&encryption));
        let keys = Keys {
            footer: footer.clone(),
            columns: if per_column {
                vec![
                    ("ints".into(), column_key.clone()),
                    ("record.tags".into(), column_key.clone()),
                    ("kc2".into(), column_key.clone()),
                ]
            } else {
                vec![]
            },
            aad_prefix: string("guion-test"),
            pack_text: None,
        };
        let back = read_file(&path, &keys).unwrap_or_else(|failure| panic!("{label}: {failure:?}"));
        same_text(&wanted, &render(&back), &label);
        // Wrong footer key.
        let wrong = Keys {
            footer: string("0123456789abcdeX"),
            ..keys.clone()
        };
        assert_eq!(
            failure_code(read_file(&path, &wrong)),
            "E_PARQUET_KEY",
            "{label}"
        );
        // Wrong column key.
        if per_column {
            let mut wrong = keys.clone();
            wrong.columns[0].1 = string("fedcba9876543210fedcba987654321X");
            assert_eq!(
                failure_code(read_file(&path, &wrong)),
                "E_PARQUET_KEY",
                "{label}"
            );
        }
        // A prefix that is not stored must be given; a different one is refused either way.
        let mut other = keys.clone();
        other.aad_prefix = string("other");
        assert_eq!(
            failure_code(read_file(&path, &other)),
            "E_PARQUET_KEY",
            "{label}"
        );
        if !store_aad_prefix {
            let mut none = keys.clone();
            none.aad_prefix = vec![];
            assert_eq!(
                failure_code(read_file(&path, &none)),
                "E_PARQUET_KEY",
                "{label}"
            );
        }
        // Flipping one byte inside the file is refused: an encrypted file is never read wrongly.
        let bytes = std::fs::read(&path).unwrap();
        let mut refused = 0;
        for at in (8..bytes.len().saturating_sub(40)).step_by(61) {
            let mut damaged = bytes.clone();
            damaged[at] ^= 0x40;
            let result = with_meter(|meter| {
                read::read_columns(&mut Source::Bytes(&damaged), &[], meter, &keys)
            });
            match result {
                Ok(columns) => {
                    // The flip may land in plaintext data of an unencrypted column or footer
                    // padding; what it never does is change an encrypted value silently.
                    let rendered = render(&columns);
                    if rendered != wanted {
                        // AES-CTR pages carry no authentication tag (the format says so): a
                        // flipped bit in one reads as a flipped value. Every header, the
                        // metadata and the footer are authenticated in both modes, and a GCM
                        // page is too.
                        assert!(ctr, "{label}: byte {at} changed a value without an error");
                    }
                }
                Err(_) => refused += 1,
            }
        }
        assert!(refused > 0, "{label}: no damaged byte was refused");
    }
}

#[test]
fn an_encrypted_write_with_a_bad_key_is_a_typed_error() {
    let columns = nested_columns();
    let encryption = Encryption {
        footer_key: vec![1, 2, 3],
        ..Encryption::default()
    };
    let views: Vec<ColumnView<'_>> = columns.iter().map(Column::view).collect();
    let result = with_meter(|meter| {
        write_columns(
            &scratch("bad-key.parquet"),
            &views,
            "snappy",
            "guion test",
            meter,
            Some(&encryption),
            &mut |_| Ok(()),
        )
    });
    assert!(
        matches!(result, Err(Failure::Code("E_PARQUET_KEY", _))),
        "{result:?}"
    );
}

// ---- a group with no field ---------------------------------------------------------------------

#[test]
fn a_group_with_no_field_is_refused_wherever_it_is_and_never_panics() {
    // Written by `evaluation/development/frames/craft_parquet_edges.py`: a top-level empty group,
    // and an empty group first, in the middle and last in a struct.
    for name in [
        "empty_group_top",
        "empty_group_first",
        "empty_group_middle",
        "empty_group_last",
    ] {
        let path = fixtures().join(format!("parquet/{name}.parquet"));
        match read_file(&path, &Keys::default()) {
            Err(Failure::Code("E_PARQUET_UNSUPPORTED", message)) => {
                assert!(message.contains("no fields"), "{name}: {message}");
            }
            other => panic!("{name}: {}", failure_code(other)),
        }
    }
    // The schema still lists the fields, and the columns beside an empty group read.
    let top = fixtures().join("parquet/empty_group_top.parquet");
    let fields =
        with_meter(|meter| read::schema(&mut Source::open(&top)?, meter, &Keys::default()))
            .unwrap();
    assert_eq!(fields.len(), 2);
    let only = with_meter(|meter| {
        read::read_columns(
            &mut Source::open(&top)?,
            &["id".to_string()],
            meter,
            &Keys::default(),
        )
    })
    .unwrap();
    assert_eq!(only[0].ints, [1, 2, 3]);
    // The same writer's file with no empty group reads.
    let plain = fixtures().join("parquet/plain_ids.parquet");
    assert_eq!(failure_code(read_file(&plain, &Keys::default())), "ok:1");
}

// ---- keys for a file that is not encrypted -------------------------------------------------------

#[test]
fn keys_given_for_a_plaintext_file_are_refused_not_ignored() {
    let plain = fixtures().join("parquet/types.zstd.parquet");
    assert!(failure_code(read_file(&plain, &Keys::default())).starts_with("ok:"));
    let footer = Keys {
        footer: vec![7; 16],
        ..Keys::default()
    };
    let column = Keys {
        columns: vec![("id".to_string(), vec![7; 16])],
        ..Keys::default()
    };
    let prefix = Keys {
        aad_prefix: b"prefix".to_vec(),
        pack_text: None,
        ..Keys::default()
    };
    for (what, keys) in [
        ("footer key", &footer),
        ("column key", &column),
        ("aad prefix", &prefix),
    ] {
        assert_eq!(
            failure_code(read_file(&plain, keys)),
            "E_PARQUET_KEY",
            "{what}"
        );
        match with_meter(|meter| read::rows(&mut Source::open(&plain)?, meter, keys)) {
            Err(Failure::Code("E_PARQUET_KEY", message)) => {
                assert!(message.contains("not encrypted"), "{what}: {message}");
            }
            other => panic!("{what}: {other:?}"),
        }
        assert!(
            with_meter(|meter| read::schema(&mut Source::open(&plain)?, meter, keys)).is_err(),
            "{what}"
        );
    }
    // An encrypted file still reads with its keys, so the check is only for plaintext files.
    let encrypted = fixtures().join("parquet/encrypted_uniform.parquet");
    let keys = keys_of("encrypted_uniform.parquet");
    let uniform = Keys {
        footer: keys[0].clone(),
        ..Keys::default()
    };
    assert!(failure_code(read_file(&encrypted, &uniform)).starts_with("ok:"));
}
