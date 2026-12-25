/// `SharedText` manages its own allocation; these tests also run under Miri
/// (`cargo +nightly miri test -p guion-model shared_text`).
#[cfg(test)]
mod shared_text_tests {
    use super::{ShareAcrossThreads, SharedText, Value};

    #[test]
    fn shared_text_reads_back_what_it_was_made_from() {
        for text in [
            "",
            "a",
            "héllo wörld",
            "日本語のテキスト",
            &"x".repeat(1000),
        ] {
            assert_eq!(&*SharedText::from(text), text);
            assert_eq!(&*SharedText::from(text.to_string()), text);
            assert_eq!(&*SharedText::from(Box::<str>::from(text)), text);
            assert_eq!(SharedText::from(text).capacity(), text.len());
        }
        assert_eq!(&*SharedText::default(), "");
    }

    #[test]
    fn shared_text_clones_share_storage_until_the_last_drop() {
        let text = SharedText::from("shared");
        let copy = text.clone();
        assert!(SharedText::ptr_eq(&text, &copy));
        assert_eq!(SharedText::strong_count(&text), 2);
        drop(copy);
        assert_eq!(SharedText::strong_count(&text), 1);
        assert!(!SharedText::ptr_eq(&text, &SharedText::from("shared")));
        assert_eq!(text, SharedText::from("shared"));
    }

    #[test]
    fn shared_text_appends_in_place_only_when_growable_and_unshared() {
        let mut fixed = SharedText::from("fixed");
        assert!(!SharedText::try_append(&mut fixed, "!"));
        assert_eq!(&*fixed, "fixed");

        let mut frozen = SharedText::concat("con", "cat", 64, false);
        assert_eq!(&*frozen, "concat");
        assert_eq!(frozen.capacity(), 64);
        assert!(!SharedText::try_append(&mut frozen, "!"));

        let mut text = SharedText::concat("a", "b", 4, true);
        assert_eq!(text.capacity(), 4);
        let held = text.clone();
        assert!(!SharedText::try_append(&mut text, "c"));
        drop(held);
        assert!(SharedText::try_append(&mut text, "cd"));
        assert_eq!((&*text, text.capacity()), ("abcd", 4));
        // Outgrowing the capacity at least doubles it.
        assert!(SharedText::try_append(&mut text, "é"));
        assert_eq!((&*text, text.capacity()), ("abcdé", 8));
        assert!(SharedText::try_append(&mut text, &"z".repeat(100)));
        assert_eq!(text.len(), 106);
        assert_eq!(text.capacity(), 106);
        assert!(SharedText::try_append(&mut text, ""));
        assert_eq!(text.len(), 106);
    }

    #[test]
    fn shared_text_built_by_many_appends_keeps_every_byte() {
        let mut text = SharedText::concat("", "", 0, true);
        let mut expected = String::new();
        for i in 0..300 {
            let piece = format!("{i}ü,");
            assert!(SharedText::try_append(&mut text, &piece));
            expected.push_str(&piece);
        }
        assert_eq!(&*text, expected);
        let snapshot = text.clone();
        assert!(!SharedText::try_append(&mut text, "tail"));
        assert_eq!(&*snapshot, expected);
    }

    #[test]
    fn shared_text_remembers_its_scalar_count_through_appends() {
        let plain = SharedText::from("plain");
        assert_eq!(plain.char_count(), 5);
        assert_eq!(plain.char_count(), 5);

        let mut text = SharedText::concat("ab", "", 0, true);
        assert_eq!(text.char_count(), 2);
        assert!(SharedText::try_append(&mut text, "é!"));
        assert_eq!((text.char_count(), text.len()), (4, 5));

        // Text never counted stays uncounted through an append, and counts correctly later.
        let mut uncounted = SharedText::concat("ü", "", 0, true);
        assert!(SharedText::try_append(&mut uncounted, "x"));
        assert_eq!(uncounted.char_count(), 2);
    }

    #[test]
    fn shared_text_crosses_threads() {
        let text = SharedText::concat("from ", "main", 0, true);
        text.share_across_threads();
        let workers: Vec<_> = (0..4)
            .map(|_| {
                let text = text.clone();
                std::thread::spawn(move || {
                    let copies: Vec<SharedText> = (0..50).map(|_| text.clone()).collect();
                    copies.iter().all(|copy| &**copy == "from main")
                })
            })
            .collect();
        for worker in workers {
            assert!(worker.join().unwrap());
        }
        assert_eq!(SharedText::strong_count(&text), 1);
    }

    #[test]
    fn shared_text_is_one_pointer_wide() {
        assert_eq!(size_of::<SharedText>(), size_of::<usize>());
        assert_eq!(size_of::<Option<SharedText>>(), size_of::<usize>());
        assert_eq!(size_of::<Value>(), 24);
    }
}

#[cfg(test)]
mod tests {
    use super::int_text_order;
    use super::CollectionFunction;
    use super::Shared;
    use super::{
        ArchiveFunction, Artifact, BigInt, BrotliFunction, BuildMetadata, Bzip2Function,
        CharsetFunction, CodecFunction, CryptoFunction, DeflateFunction, DocumentFunction,
        ExternalFunction, ExternalKind, FileErrorValue, FramesFunction, FsFunction, Function,
        HtmlFunction, Instruction, JsonErrorValue, ListFunction, NetFunction, Op, PackageIdentity,
        ParquetFunction, ProcessFunction, RegexFunction, ResourceLimits, SharedJson, Span,
        TlsFunction, Type, Value, XmlFunction, XzFunction, ZstdFunction,
    };

    #[test]
    fn record_field_labels_require_format_106_and_round_trip() {
        use super::{RecordDefinition, RecordField};
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "labels.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![],
            externals: vec![],
            records: vec![RecordDefinition {
                name: "Participant".into(),
                fields: vec![
                    RecordField {
                        name: "first_name".into(),
                        ty: Type::Text,
                        labels: vec!["youth_record".into(), "contact".into()],
                    },
                    RecordField {
                        name: "cohort".into(),
                        ty: Type::Text,
                        labels: vec![],
                    },
                ],
            }],
        };
        let encoded = artifact
            .to_bytes()
            .expect("labels round-trip at the current format");
        assert_eq!(Artifact::from_bytes(&encoded).unwrap(), artifact);

        // A format 105 artifact has no label counts, and reads back with no labels.
        let mut format_105 = artifact.clone();
        format_105.format_version = 105;
        for field in &mut format_105.records[0].fields {
            field.labels.clear();
        }
        let older = format_105.to_bytes().unwrap();
        assert!(older.len() < encoded.len());
        assert_eq!(Artifact::from_bytes(&older).unwrap(), format_105);

        let mut format_105_with_labels = artifact.clone();
        format_105_with_labels.format_version = 105;
        let error = format_105_with_labels.to_bytes().unwrap_err();
        assert_eq!(error.code, "E_ARTIFACT_VERSION");
        assert!(error.message.contains("format 106"), "{}", error.message);
    }

    #[test]
    fn http_response_text_requires_format_45_and_round_trips() {
        let artifact = Artifact {
            format_version: 45,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "http-response-text.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![Instruction {
                    op: Op::HttpResponseText,
                    span: Span::default(),
                }],
            }],
            externals: vec![],
            records: vec![],
        };
        let encoded = artifact.to_bytes().expect("format 45 artifacts round-trip");
        assert_eq!(Artifact::from_bytes(&encoded).unwrap(), artifact);

        let mut format_44 = artifact.clone();
        format_44.format_version = 44;
        format_44.functions[0].code.clear();
        assert_eq!(
            Artifact::from_bytes(&format_44.to_bytes().unwrap()).unwrap(),
            format_44
        );

        let mut format_44_with_new_op = artifact.clone();
        format_44_with_new_op.format_version = 44;
        assert_eq!(
            format_44_with_new_op.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );

        let mut legacy_header_with_new_instruction = encoded;
        legacy_header_with_new_instruction[4..8].copy_from_slice(&44u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&legacy_header_with_new_instruction)
                .unwrap_err()
                .code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn text_slice_requires_format_46_and_round_trips() {
        let artifact = Artifact {
            format_version: 46,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "text-slice.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![Instruction {
                    op: Op::TextSlice,
                    span: Span::default(),
                }],
            }],
            externals: vec![],
            records: vec![],
        };
        let encoded = artifact.to_bytes().expect("format 46 artifacts round-trip");
        assert_eq!(Artifact::from_bytes(&encoded).unwrap(), artifact);

        let mut format_45 = artifact.clone();
        format_45.format_version = 45;
        format_45.functions[0].code.clear();
        assert_eq!(
            Artifact::from_bytes(&format_45.to_bytes().unwrap()).unwrap(),
            format_45
        );

        let mut format_45_with_new_op = artifact.clone();
        format_45_with_new_op.format_version = 45;
        assert_eq!(
            format_45_with_new_op.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );

        let mut legacy_header_with_new_instruction = encoded;
        legacy_header_with_new_instruction[4..8].copy_from_slice(&45u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&legacy_header_with_new_instruction)
                .unwrap_err()
                .code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn http_response_json_requires_format_47_and_round_trips() {
        let artifact = Artifact {
            format_version: 47,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "http-response-json.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![Instruction {
                    op: Op::HttpResponseJson,
                    span: Span::default(),
                }],
            }],
            externals: vec![],
            records: vec![],
        };
        let encoded = artifact.to_bytes().expect("format 47 artifact encodes");
        assert_eq!(Artifact::from_bytes(&encoded).unwrap(), artifact);

        let mut format_46 = artifact.clone();
        format_46.format_version = 46;
        format_46.functions[0].code.clear();
        assert_eq!(
            Artifact::from_bytes(&format_46.to_bytes().unwrap()).unwrap(),
            format_46
        );

        let mut format_46_with_new_op = artifact.clone();
        format_46_with_new_op.format_version = 46;
        assert_eq!(
            format_46_with_new_op.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );

        let mut legacy_header_with_new_instruction = encoded;
        legacy_header_with_new_instruction[4..8].copy_from_slice(&46u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&legacy_header_with_new_instruction)
                .unwrap_err()
                .code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn utc_date_formatting_requires_format_48_and_round_trips() {
        let artifact = Artifact {
            format_version: 48,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "utc-date.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![Instruction {
                    op: Op::TimeFormatUtcDate,
                    span: Span::default(),
                }],
            }],
            externals: vec![],
            records: vec![],
        };
        let encoded = artifact.to_bytes().expect("format 48 artifact encodes");
        assert_eq!(Artifact::from_bytes(&encoded).unwrap(), artifact);

        let mut format_47 = artifact.clone();
        format_47.format_version = 47;
        format_47.functions[0].code.clear();
        assert_eq!(
            Artifact::from_bytes(&format_47.to_bytes().unwrap()).unwrap(),
            format_47
        );

        let mut format_47_with_new_op = artifact.clone();
        format_47_with_new_op.format_version = 47;
        assert_eq!(
            format_47_with_new_op.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );

        let mut legacy_header_with_new_instruction = encoded;
        legacy_header_with_new_instruction[4..8].copy_from_slice(&47u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&legacy_header_with_new_instruction)
                .unwrap_err()
                .code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn native_text_search_requires_format_51_and_round_trips() {
        let artifact = Artifact {
            format_version: 51,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "text-search.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: [Op::TextFind, Op::TextSplit, Op::TextReplace, Op::TextTrim]
                    .into_iter()
                    .map(|op| Instruction {
                        op,
                        span: Span::default(),
                    })
                    .collect(),
            }],
            externals: vec![],
            records: vec![],
        };
        let encoded = artifact.to_bytes().expect("format 51 artifact encodes");
        assert_eq!(Artifact::from_bytes(&encoded).unwrap(), artifact);

        let mut format_50_with_new_op = artifact.clone();
        format_50_with_new_op.format_version = 50;
        assert_eq!(
            format_50_with_new_op.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );

        let mut legacy_header_with_new_instruction = encoded;
        legacy_header_with_new_instruction[4..8].copy_from_slice(&50u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&legacy_header_with_new_instruction)
                .unwrap_err()
                .code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn fused_json_accessors_require_format_50_and_round_trip() {
        let artifact = Artifact {
            format_version: 50,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "fused-json.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::JsonTryGetText,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::JsonTryGetInt,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let encoded = artifact.to_bytes().expect("format 50 artifact encodes");
        assert_eq!(Artifact::from_bytes(&encoded).unwrap(), artifact);

        let mut format_49_with_new_op = artifact.clone();
        format_49_with_new_op.format_version = 49;
        assert_eq!(
            format_49_with_new_op.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );

        let mut legacy_header_with_new_instruction = encoded;
        legacy_header_with_new_instruction[4..8].copy_from_slice(&49u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&legacy_header_with_new_instruction)
                .unwrap_err()
                .code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn typed_map_record_updates_require_format_49_and_round_trip() {
        let artifact = Artifact {
            format_version: 49,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "map-record-update.gu".into(),
            sources: vec![],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::MapRecordGet(0, 1, true),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::MapRecordSet(0, 1, false),
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let encoded = artifact.to_bytes().expect("format 49 artifact encodes");
        assert_eq!(Artifact::from_bytes(&encoded).unwrap(), artifact);

        let mut format_48 = artifact.clone();
        format_48.format_version = 48;
        format_48.functions[0].code.clear();
        assert_eq!(
            Artifact::from_bytes(&format_48.to_bytes().unwrap()).unwrap(),
            format_48
        );

        let mut format_48_with_new_op = artifact.clone();
        format_48_with_new_op.format_version = 48;
        assert_eq!(
            format_48_with_new_op.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );

        let mut legacy_header_with_new_instruction = encoded;
        legacy_header_with_new_instruction[4..8].copy_from_slice(&48u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&legacy_header_with_new_instruction)
                .unwrap_err()
                .code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn cloned_text_values_share_immutable_storage() {
        let value = Value::Text("a sufficiently long immutable string value".into());
        let cloned = value.clone();
        let (Value::Text(original), Value::Text(copy)) = (value, cloned) else {
            panic!("text values remain text after cloning")
        };

        assert_eq!(original.as_ptr(), copy.as_ptr());
    }

    /// The machine (i128), limb and power-of-ten paths of `+`, `-`, `*` and truncating division
    /// against the digit-by-digit algorithms they replaced, over values of 1 to 90 digits with
    /// both signs, around i64's and i128's ends, and over powers of ten.
    #[test]
    fn bigint_fast_paths_equal_the_digit_algorithms() {
        let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
        let mut next = || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        let mut values: Vec<BigInt> = Vec::new();
        for text in [
            "0",
            "1",
            "-1",
            "9223372036854775807",
            "-9223372036854775808",
            "9223372036854775808",
            "-9223372036854775809",
            "18446744073709551615",
            "18446744073709551616",
            "99999999999999999999999999999999999999",
            "100000000000000000000000000000000000000",
            "170141183460469231731687303715884105727",
            "-170141183460469231731687303715884105728",
            "999999999",
            "1000000000",
            "1000000000000000000",
        ] {
            values.push(BigInt::parse(text).unwrap());
        }
        for k in 0..80 {
            let mut text = String::from("1");
            text.push_str(&"0".repeat(k));
            values.push(BigInt::parse(&text).unwrap());
            values.push(BigInt::parse(&format!("-{text}")).unwrap());
        }
        for _ in 0..400 {
            let length = (next() % 90 + 1) as usize;
            let mut text: String = (0..length)
                .map(|_| char::from(b'0' + (next() % 10) as u8))
                .collect();
            if next() % 4 == 0 {
                // Runs of nines and zeros, where carries and borrows travel.
                let fill = if next() % 2 == 0 { '9' } else { '0' };
                let start = (next() as usize) % length;
                let end = start + (next() as usize) % (length - start + 1);
                text.replace_range(start..end, &fill.to_string().repeat(end - start));
            }
            if next() % 2 == 0 {
                text.insert(0, '-');
            }
            values.push(BigInt::parse(&text).unwrap());
        }
        let mut checked = 0;
        for (i, a) in values.iter().enumerate() {
            for b in values.iter().skip(i % 7).step_by(7) {
                assert_eq!(a + b, a.add_by_digits(b), "{a} + {b}");
                let negated_b = BigInt::zero().add_by_digits(&BigInt::zero()); // zero
                let minus_b = &negated_b - b;
                assert_eq!(a - b, a.add_by_digits(&minus_b), "{a} - {b}");
                assert_eq!(a * b, a.mul_by_digits(b), "{a} * {b}");
                assert_eq!(
                    a.trunc_div_rem(b),
                    a.trunc_div_rem_by_digits(b),
                    "{a} / {b}"
                );
                if let Some((quotient, remainder)) = a.trunc_div_rem(b) {
                    assert_eq!(&(&quotient * b) + &remainder, *a, "{a} = q * {b} + r");
                }
                checked += 1;
            }
        }
        assert!(checked > 10_000, "{checked}");
    }

    #[test]
    fn cloned_bigints_share_immutable_digit_storage() {
        let value = BigInt::parse("12345678901234567890").unwrap();
        let cloned = value.clone();

        let (Some(original), Some(copy)) = (&value.digits, &cloned.digits) else {
            panic!("an out-of-range integer uses shared large storage")
        };
        assert!(Shared::ptr_eq(original, copy));
    }

    #[test]
    fn machine_sized_bigints_use_inline_storage_and_overflow_promotes() {
        assert_eq!(BigInt::from_i64(42).small_or_sign, 42);
        assert_eq!(BigInt::from_i64(i64::MAX).small_or_sign, i64::MAX);
        assert!(BigInt::from_i64(42).digits.is_none());
        assert!((&BigInt::from_i64(i64::MAX) + &BigInt::one())
            .digits
            .is_some());
        #[allow(dead_code)]
        struct PreviousBigIntLayout {
            sign: i8,
            digits: Shared<Vec<u8>>,
        }
        assert_eq!(
            std::mem::size_of::<BigInt>(),
            std::mem::size_of::<PreviousBigIntLayout>()
        );
        assert_eq!(
            (&BigInt::from_i64(i64::MAX) + &BigInt::one()).to_string(),
            "9223372036854775808"
        );
    }

    #[test]
    fn shared_json_direct_output_matches_value_conversion() {
        let value = SharedJson::from_value(guion_json::json!({
            "z": "line\nbreak",
            "a": ["é", 3, true, null],
            "float": 1.25,
        }));

        let direct = guion_json::to_string(value.as_ref()).unwrap();
        let legacy = guion_json::to_string(&value.to_value()).unwrap();

        assert_eq!(direct, legacy);
    }

    #[test]
    fn decimal_integer_math_is_unbounded_and_normalized() {
        let a = BigInt::parse("999999999999999999999999999999").unwrap();
        let b = BigInt::parse("1").unwrap();
        assert_eq!((&a + &b).to_string(), "1000000000000000000000000000000");
        assert_eq!((&b - &a).to_string(), "-999999999999999999999999999998");
        assert_eq!(BigInt::parse("-00042").unwrap().to_string(), "-42");
        assert_eq!(BigInt::parse("-0").unwrap().to_string(), "0");
    }

    #[test]
    fn inline_integer_arithmetic_matches_wide_signed_arithmetic() {
        let mut values = (-100i64..=100).collect::<Vec<_>>();
        values.extend([i64::MIN, i64::MIN + 1, -1, 0, 1, i64::MAX - 1, i64::MAX]);

        for left in &values {
            let left_big = BigInt::from_i64(*left);
            for right in &values {
                let right_big = BigInt::from_i64(*right);
                let (left_wide, right_wide) = (i128::from(*left), i128::from(*right));
                assert_eq!(
                    (&left_big + &right_big).to_string(),
                    (left_wide + right_wide).to_string()
                );
                assert_eq!(
                    (&left_big - &right_big).to_string(),
                    (left_wide - right_wide).to_string()
                );
                assert_eq!(
                    (&left_big * &right_big).to_string(),
                    (left_wide * right_wide).to_string()
                );
                assert_eq!(left_big.cmp(&right_big), left_wide.cmp(&right_wide));

                if *right != 0 {
                    let (quotient, remainder) = left_big.trunc_div_rem(&right_big).unwrap();
                    assert_eq!(quotient.to_string(), (left_wide / right_wide).to_string());
                    assert_eq!(remainder.to_string(), (left_wide % right_wide).to_string());

                    let (quotient, remainder) = left_big.floor_div_rem(&right_big).unwrap();
                    let mut expected_quotient = left_wide / right_wide;
                    if left_wide % right_wide != 0 && (left_wide < 0) != (right_wide < 0) {
                        expected_quotient -= 1;
                    }
                    assert_eq!(quotient.to_string(), expected_quotient.to_string());
                    assert_eq!(
                        remainder.to_string(),
                        (left_wide - expected_quotient * right_wide).to_string()
                    );
                }
            }
        }
    }

    #[test]
    fn arbitrary_precision_integer_converts_to_usize_without_string_roundtrip() {
        assert_eq!(BigInt::parse("0").unwrap().to_usize(), Some(0));
        assert_eq!(BigInt::parse("42").unwrap().to_usize(), Some(42));
        assert_eq!(BigInt::from_usize(usize::MAX).to_usize(), Some(usize::MAX));
        assert_eq!(BigInt::parse("-1").unwrap().to_usize(), None);
        assert_eq!(
            (&BigInt::from_usize(usize::MAX) + &BigInt::one()).to_usize(),
            None
        );
        assert_eq!(
            BigInt::parse("100000000000000000000000000000000000000")
                .unwrap()
                .to_usize(),
            None
        );
    }

    #[test]
    fn arbitrary_precision_integer_converts_to_i64_only_when_in_range() {
        assert_eq!(BigInt::parse("0").unwrap().to_i64(), Some(0));
        assert_eq!(
            BigInt::parse("9223372036854775807").unwrap().to_i64(),
            Some(i64::MAX)
        );
        assert_eq!(
            BigInt::parse("-9223372036854775808").unwrap().to_i64(),
            Some(i64::MIN)
        );
        assert_eq!(BigInt::parse("9223372036854775808").unwrap().to_i64(), None);
        assert_eq!(
            BigInt::parse("-9223372036854775809").unwrap().to_i64(),
            None
        );
        assert_eq!(
            BigInt::parse("12345678901234567890").unwrap().to_i64(),
            None
        );
    }

    #[test]
    fn signed_and_unsigned_machine_integers_convert_without_decimal_parsing() {
        for value in [0, 1, -1, i64::MIN, i64::MAX] {
            assert_eq!(BigInt::from_i64(value).to_i64(), Some(value));
        }
        for value in [0, 1, u64::MAX] {
            assert_eq!(BigInt::from_u64(value).to_string(), value.to_string());
        }
    }

    #[test]
    fn decimal_integer_multiplication_and_order_are_exact() {
        let a = BigInt::parse("-12345678901234567890").unwrap();
        let b = BigInt::parse("98765432109876543210").unwrap();
        assert_eq!(
            (&a * &b).to_string(),
            "-1219326311370217952237463801111263526900"
        );
        assert!(a < b);
    }

    #[test]
    fn arbitrary_precision_division_truncates_and_floors_with_contract_signs() {
        let negative_seven = BigInt::parse("-7").unwrap();
        let positive_three = BigInt::parse("3").unwrap();
        let (truncated, truncated_remainder) =
            negative_seven.trunc_div_rem(&positive_three).unwrap();
        assert_eq!(truncated.to_string(), "-2");
        assert_eq!(truncated_remainder.to_string(), "-1");
        let (floored, floored_remainder) = negative_seven.floor_div_rem(&positive_three).unwrap();
        assert_eq!(floored.to_string(), "-3");
        assert_eq!(floored_remainder.to_string(), "2");

        let positive_seven = BigInt::parse("7").unwrap();
        let negative_three = BigInt::parse("-3").unwrap();
        let (floored, remainder) = positive_seven.floor_div_rem(&negative_three).unwrap();
        assert_eq!(floored.to_string(), "-3");
        assert_eq!(remainder.to_string(), "-2");

        let large = BigInt::parse("123456789012345678901234567890").unwrap();
        let seven = BigInt::parse("7").unwrap();
        assert_eq!(
            large.trunc_div_rem(&seven).unwrap().0.to_string(),
            "17636684144620811271604938270"
        );
        assert!(positive_seven.trunc_div_rem(&BigInt::zero()).is_none());
    }

    #[test]
    fn arbitrary_precision_long_division_handles_the_runtime_digit_ceiling() {
        let dividend = BigInt::parse(&"9".repeat(4096)).unwrap();
        let divisor = BigInt::parse("9").unwrap();
        let (quotient, remainder) = dividend.trunc_div_rem(&divisor).unwrap();
        assert_eq!(quotient.to_string(), "1".repeat(4096));
        assert_eq!(remainder, BigInt::zero());
    }

    #[test]
    fn task5_service_opcodes_and_resource_types_require_format_37_or_newer() {
        let operations = [
            Op::TextCaseFold,
            Op::TextCollapseWhitespace,
            Op::TextNormalize,
            Op::CryptoHmacSha256,
            Op::CryptoVerifyHmacSha256,
            Op::SqliteOpen,
            Op::SqliteBegin,
            Op::SqliteExecute,
            Op::SqliteQuery,
            Op::SqliteCommit,
            Op::SqliteRollback,
            Op::SqliteClose,
            Op::TomlParse,
            Op::TomlHas,
            Op::TomlGetText,
            Op::TomlGetInt,
            Op::TomlGetBool,
            Op::TomlPutText,
            Op::TomlPutInt,
            Op::TomlPutBool,
            Op::TomlRender,
            Op::CalendarParse,
        ];
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "services.gu".into(),
            sources: vec!["services.gu".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::NativeResource("TomlDocument".into()),
                local_count: 0,
                code: operations
                    .into_iter()
                    .map(|op| Instruction {
                        op,
                        span: Span::default(),
                    })
                    .chain([Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    }])
                    .collect(),
            }],
            externals: vec![],
            records: vec![],
        };

        assert_eq!(
            Artifact::from_bytes(&artifact.to_bytes().unwrap()).unwrap(),
            artifact
        );
        let mut legacy = artifact;
        legacy.format_version = 36;
        assert_eq!(legacy.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    }

    #[test]
    fn byte_http_opcode_requires_format_38_or_newer() {
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "http-bytes.gu".into(),
            sources: vec!["http-bytes.gu".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 5,
                code: vec![Instruction {
                    op: Op::HttpRequestBytes,
                    span: Span::default(),
                }],
            }],
            externals: vec![],
            records: vec![],
        };
        assert_eq!(
            Artifact::from_bytes(&artifact.to_bytes().unwrap()).unwrap(),
            artifact
        );
        let mut previous = artifact;
        previous.format_version = 37;
        assert_eq!(previous.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    }

    #[test]
    fn clock_opcodes_require_format_39_or_newer() {
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "clock.gu".into(),
            sources: vec!["clock.gu".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::UnixTimeMs,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::TimeTodayLocal,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Pop,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        assert_eq!(
            Artifact::from_bytes(&artifact.to_bytes().unwrap()).unwrap(),
            artifact
        );
        let mut previous = artifact;
        previous.format_version = 38;
        assert_eq!(previous.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    }

    #[test]
    fn temporal_opcodes_round_trip_in_format_40_and_current_format_with_append_only_tags() {
        for (op, expected_tag) in [(Op::TimeResolveLocal, 158), (Op::TimeZoneDataVersion, 159)] {
            let artifact = Artifact {
                format_version: 40,
                build_metadata: None,
                compiled_source_sha256: None,
                source_name: "temporal.gu".into(),
                sources: vec!["temporal.gu".into()],
                entry: "main".into(),
                functions: vec![Function {
                    name: "main".into(),
                    parameters: vec![],
                    result: Type::Int,
                    local_count: 0,
                    code: vec![
                        Instruction {
                            op,
                            span: Span::default(),
                        },
                        Instruction {
                            op: Op::Return,
                            span: Span::default(),
                        },
                    ],
                }],
                externals: vec![],
                records: vec![],
            };
            let bytes = artifact.to_bytes().unwrap();
            assert!(bytes.contains(&expected_tag));
            assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);

            let mut legacy_bytes = bytes;
            legacy_bytes[4..8].copy_from_slice(&39u32.to_le_bytes());
            assert_eq!(
                Artifact::from_bytes(&legacy_bytes).unwrap_err().code,
                "E_ARTIFACT_VERSION"
            );
            let mut legacy = artifact.clone();
            legacy.format_version = 39;
            assert_eq!(legacy.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");

            let mut current = artifact;
            current.format_version = Artifact::CURRENT_VERSION;
            let current_tag = match expected_tag {
                158 => 161,
                159 => 162,
                _ => unreachable!(),
            };
            let current_bytes = current.to_bytes().unwrap();
            assert!(current_bytes.contains(&current_tag));
            assert_eq!(Artifact::from_bytes(&current_bytes).unwrap(), current);
        }
    }

    #[test]
    fn http_bytecode_round_trips_only_in_format_19() {
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "http.gu".into(),
            sources: vec!["http.gu".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::Const(Value::Text("https://example.com".into())),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::HttpGet,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let encoded = artifact.to_bytes().unwrap();
        let decoded = Artifact::from_bytes(&encoded).unwrap();
        assert_eq!(decoded, artifact);

        let mut legacy = artifact;
        legacy.format_version = 18;
        assert_eq!(legacy.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    }

    #[test]
    fn json_construction_bytecode_requires_format_20_or_newer() {
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "json-builder.gu".into(),
            sources: vec!["json-builder.gu".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Json,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::JsonArray,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let encoded = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&encoded).unwrap(), artifact);
        let mut mislabeled = encoded;
        mislabeled[4..8].copy_from_slice(&19u32.to_be_bytes());
        assert_eq!(
            Artifact::from_bytes(&mislabeled).unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );
        let mut legacy = artifact;
        legacy.format_version = 19;
        assert_eq!(legacy.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    }

    #[test]
    fn atomic_text_write_bytecode_requires_format_21_or_newer() {
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "atomic.gu".into(),
            sources: vec!["atomic.gu".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::Const(Value::Text("state.json".into())),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Const(Value::Text("{}".into())),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::WriteTextAtomic,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let encoded = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&encoded).unwrap(), artifact);
        let mut mislabeled = encoded;
        mislabeled[4..8].copy_from_slice(&20u32.to_be_bytes());
        assert_eq!(
            Artifact::from_bytes(&mislabeled).unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );
        let mut legacy = artifact;
        legacy.format_version = 20;
        assert_eq!(legacy.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
    }

    #[test]
    fn artifacts_round_trip_with_versioned_source_maps() {
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: Some(BuildMetadata {
                metadata_schema_version: 1,
                compiler_version: "0.1.0".into(),
                target: "linux-x86_64-gnu".into(),
                source_sha256: Some("a".repeat(64)),
                dependency_lock_sha256: Some("b".repeat(64)),
                resource_limits: ResourceLimits {
                    instruction_limit: 20_000,
                    allocation_limit_bytes: 16 * 1024 * 1024,
                    call_depth_limit: 32,
                    output_limit_bytes: 10_000,
                    max_integer_digits: 4096,
                    max_text_bytes: 16 * 1024 * 1024,
                    max_collection_items: 1_000_000,
                    max_parallelism: 8,
                    max_file_bytes: 32 * 1024 * 1024,
                },
                packages: Vec::new(),
            }),
            compiled_source_sha256: Some("a".repeat(64)),
            source_name: "sum.gu".into(),
            sources: vec!["sum.gu".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![
                    Type::List(Box::new(Type::Int)),
                    Type::Bytes,
                    Type::JsonError,
                    Type::FileError,
                ],
                result: Type::Int,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::Const(Value::List(Shared::new(vec![
                            Value::Int(BigInt::parse("123456789012345678901234567890").unwrap()),
                            Value::List(Shared::new(vec![
                                Value::Bool(true),
                                Value::Text("é".into()),
                            ])),
                        ]))),
                        span: Span {
                            source_id: 0,
                            start: 10,
                            end: 40,
                            line: 2,
                            column: 12,
                        },
                    },
                    Instruction {
                        op: Op::Const(Value::Bytes(Shared::new(vec![0, 0xff, 0x80, b'a']))),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::MakeList(3),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::ParallelMap(0),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::ReadText,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::WriteText,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::ReadBytes,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::WriteBytes,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Args,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Assert,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::PythonCall(0, 1),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::PythonCallKw(0, 0, vec!["value".into()]),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Const(Value::Json(SharedJson::from_value(
                            guion_json::from_str(
                                "{\"count\":123456789012345678901,\"name\":\"Guion\"}",
                            )
                            .unwrap(),
                        ))),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Const(Value::JsonError(Box::new(JsonErrorValue {
                            code: "R_JSON_PARSE".into(),
                            message: "unexpected end of input".into(),
                            line: 1,
                            column: 1,
                        }))),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Const(Value::FileError(Box::new(FileErrorValue {
                            code: "R_FILE_READ".into(),
                            message: "file is missing".into(),
                            trace: vec![Span {
                                source_id: 0,
                                start: 5,
                                end: 14,
                                line: 3,
                                column: 7,
                            }],
                        }))),
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![ExternalFunction {
                kind: ExternalKind::Python,
                name: "factorial".into(),
                module: "math".into(),
                callable: "factorial".into(),
                parameter_names: vec!["value".into()],
                parameters: vec![Type::Int],
                result: Type::Int,
            }],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);

        let mut incompatible = artifact.clone();
        incompatible.format_version = 16;
        assert_eq!(
            incompatible.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );

        let mut keyword_version = artifact.clone();
        keyword_version.format_version = 17;
        keyword_version.functions[0]
            .parameters
            .retain(|ty| *ty != Type::Bytes);
        keyword_version.functions[0].code.retain(|instruction| {
            !matches!(instruction.op, Op::ReadBytes | Op::WriteBytes)
                && !matches!(&instruction.op, Op::Const(Value::Bytes(_)))
        });
        assert_eq!(
            keyword_version.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );

        let mut unsupported_format = artifact.clone();
        unsupported_format.format_version = Artifact::CURRENT_VERSION + 1;
        assert_eq!(
            unsupported_format.to_bytes().unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );

        let mut unsupported_schema = artifact.clone();
        unsupported_schema
            .build_metadata
            .as_mut()
            .unwrap()
            .metadata_schema_version = 2;
        assert_eq!(
            unsupported_schema.to_bytes().unwrap_err().code,
            "E_ARTIFACT_METADATA_SCHEMA"
        );

        let mut legacy = artifact.clone();
        legacy.format_version = 15;
        legacy.functions[0]
            .parameters
            .retain(|ty| *ty != Type::Bytes);
        legacy.functions[0].code.retain(|instruction| {
            !matches!(instruction.op, Op::ReadBytes | Op::WriteBytes)
                && !matches!(instruction.op, Op::PythonCallKw(_, _, _))
                && !matches!(&instruction.op, Op::Const(Value::Bytes(_)))
        });
        legacy
            .build_metadata
            .as_mut()
            .unwrap()
            .metadata_schema_version = 0;
        legacy.build_metadata.as_mut().unwrap().source_sha256 = None;
        legacy
            .build_metadata
            .as_mut()
            .unwrap()
            .dependency_lock_sha256 = None;
        legacy.compiled_source_sha256 = None;
        let legacy_bytes = legacy.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&legacy_bytes).unwrap(), legacy);

        legacy.format_version = 14;
        legacy.build_metadata = None;
        let legacy_bytes = legacy.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&legacy_bytes).unwrap(), legacy);
        let mut corrupted = bytes;
        corrupted[0] ^= 0xff;
        assert_eq!(
            Artifact::from_bytes(&corrupted).unwrap_err().code,
            "E_ARTIFACT_MAGIC"
        );
    }

    #[test]
    fn regex_instructions_are_gated_on_format_55() {
        let mut artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::Regex(RegexFunction::Split),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = 54;
        assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
        let mut old = bytes;
        old[4..8].copy_from_slice(&54u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&old).unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn process_instructions_are_gated_on_format_56() {
        let mut artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::Process(ProcessFunction::Pid),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = 55;
        assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
        let mut old = bytes;
        old[4..8].copy_from_slice(&55u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&old).unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn socket_instructions_are_gated_on_format_57() {
        let mut artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::Net(NetFunction::Close),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = 56;
        assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
        let mut old = bytes;
        old[4..8].copy_from_slice(&56u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&old).unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn tls_instructions_are_gated_on_format_58() {
        let mut artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::Tls(TlsFunction::Connect),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = 57;
        assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
        let mut old = bytes;
        old[4..8].copy_from_slice(&57u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&old).unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );
    }

    /// The first artifact format with the timelock encryption crypto functions.
    const TLOCK_FIRST_FORMAT: u32 = 81;

    /// The first artifact format with DAG-CBOR encoding.
    const DAGCBOR_FIRST_FORMAT: u32 = 82;

    /// The first artifact format with the tlock chain hash and the X.509 issuer check.
    const CHAIN_ISSUER_FIRST_FORMAT: u32 = 84;

    /// The first artifact format with the X.509 name and validity reads.
    const X509_NAME_FIRST_FORMAT: u32 = 85;

    /// The first artifact format with the Ed25519 reads and signatures.
    const ED25519_FIRST_FORMAT: u32 = 86;

    /// The first artifact format with the RFC 3161 timestamp request and token functions.
    const TSA_FIRST_FORMAT: u32 = 87;

    /// Writing or reading an artifact that uses `op` below `first_format` is `E_ARTIFACT_VERSION`;
    /// at `first_format` and at the current format it round-trips.
    fn assert_gated(op: Op, first_format: u32) {
        gate_messages(op, first_format);
    }

    /// Checks the gate as `assert_gated` does and returns the rejection messages on write and
    /// on read.
    fn gate_messages(op: Op, first_format: u32) -> (String, String) {
        let mut artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = first_format;
        let at_first = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&at_first).unwrap(), artifact);
        artifact.format_version = first_format - 1;
        let write_error = artifact.to_bytes().unwrap_err();
        assert_eq!(write_error.code, "E_ARTIFACT_VERSION");
        let mut old = bytes;
        old[4..8].copy_from_slice(&(first_format - 1).to_le_bytes());
        let read_error = Artifact::from_bytes(&old).unwrap_err();
        assert_eq!(read_error.code, "E_ARTIFACT_VERSION");
        (write_error.message, read_error.message)
    }

    #[test]
    fn old_format_rejects_bit_operations() {
        // The first format with the integer bit operations; they ride on `Op::Codec`.
        const BIT_OPS_FIRST_FORMAT: u32 = 83;
        for function in [
            CodecFunction::IntAnd,
            CodecFunction::IntOr,
            CodecFunction::IntXor,
            CodecFunction::IntShiftLeft,
            CodecFunction::IntShiftRight,
        ] {
            assert_gated(Op::Codec(function), BIT_OPS_FIRST_FORMAT);
        }
    }

    #[test]
    fn old_format_rejects_crypto_ops() {
        assert_gated(Op::Crypto(CryptoFunction::Sha512), 78);
        assert_gated(Op::Crypto(CryptoFunction::Sha3_512), 78);
    }

    #[test]
    fn old_format_rejects_bls_crypto_ops() {
        assert_gated(Op::Crypto(CryptoFunction::Bls12381VerifyG1), 80);
    }

    #[test]
    fn old_format_rejects_dagcbor_crypto_op() {
        assert_gated(
            Op::Crypto(CryptoFunction::DagCborEncode),
            DAGCBOR_FIRST_FORMAT,
        );
    }

    #[test]
    fn old_format_rejects_tlock_crypto_ops() {
        assert_gated(Op::Crypto(CryptoFunction::TlockEncrypt), TLOCK_FIRST_FORMAT);
        assert_gated(Op::Crypto(CryptoFunction::TlockDecrypt), TLOCK_FIRST_FORMAT);
        assert_gated(Op::Crypto(CryptoFunction::TlockRound), TLOCK_FIRST_FORMAT);
    }

    #[test]
    fn old_format_rejects_chain_hash_and_issuer_crypto_ops() {
        assert_gated(
            Op::Crypto(CryptoFunction::TlockChainHash),
            CHAIN_ISSUER_FIRST_FORMAT,
        );
        assert_gated(
            Op::Crypto(CryptoFunction::X509VerifyIssuedBy),
            CHAIN_ISSUER_FIRST_FORMAT,
        );
    }

    #[test]
    fn old_format_rejects_x509_name_and_validity_crypto_ops() {
        assert_gated(
            Op::Crypto(CryptoFunction::X509DnsNames),
            X509_NAME_FIRST_FORMAT,
        );
        assert_gated(
            Op::Crypto(CryptoFunction::X509Validity),
            X509_NAME_FIRST_FORMAT,
        );
    }

    #[test]
    fn old_format_rejects_ed25519_crypto_ops() {
        assert_gated(
            Op::Crypto(CryptoFunction::Ed25519PublicKey),
            ED25519_FIRST_FORMAT,
        );
        assert_gated(
            Op::Crypto(CryptoFunction::Ed25519Sign),
            ED25519_FIRST_FORMAT,
        );
        assert_gated(
            Op::Crypto(CryptoFunction::Ed25519Verify),
            ED25519_FIRST_FORMAT,
        );
        assert_eq!(CryptoFunction::Ed25519PublicKey.code(), 14);
        assert_eq!(CryptoFunction::Ed25519Sign.code(), 15);
        assert_eq!(CryptoFunction::Ed25519Verify.code(), 16);
    }

    #[test]
    fn old_format_rejects_x25519_hkdf_and_argon2id_crypto_ops() {
        for (function, code, arity) in [
            (CryptoFunction::X25519PublicKey, 24, 1),
            (CryptoFunction::X25519, 25, 2),
            (CryptoFunction::HkdfSha256, 26, 4),
            (CryptoFunction::Argon2id, 27, 6),
        ] {
            assert_gated(Op::Crypto(function), CryptoFunction::SYNC_FIRST_FORMAT);
            assert_eq!(function.code(), code);
            assert_eq!(function.arity(), arity);
            assert_eq!(CryptoFunction::from_code(code), Some(function));
            assert_eq!(
                CryptoFunction::from_op_name(function.op_name()),
                Some(function)
            );
        }
        assert_eq!(CryptoFunction::SYNC_FIRST_FORMAT, 110);
        assert_eq!(CryptoFunction::from_code(28), None);
        // Codes 0 to 23 keep their first formats.
        assert_gated(Op::Crypto(CryptoFunction::Seal), 107);
        assert_gated(
            Op::Crypto(CryptoFunction::Ed25519Sign),
            ED25519_FIRST_FORMAT,
        );
    }

    #[test]
    fn old_format_rejects_seal_and_decode_crypto_ops() {
        for (function, code) in [
            (CryptoFunction::Seal, 21),
            (CryptoFunction::Open, 22),
            (CryptoFunction::DagCborDecode, 23),
        ] {
            assert_gated(Op::Crypto(function), 107);
            assert_eq!(function.code(), code);
        }
        // Codes 0 to 20 keep their first formats.
        assert_gated(Op::Crypto(CryptoFunction::TsaVerify), TSA_FIRST_FORMAT);
        assert_gated(Op::Crypto(CryptoFunction::DagCborEncode), 82);
    }

    #[test]
    fn old_format_rejects_tsa_crypto_ops() {
        for (function, code) in [
            (CryptoFunction::TsaRequest, 17),
            (CryptoFunction::TsaResponseToken, 18),
            (CryptoFunction::TsaVerify, 19),
            (CryptoFunction::TsaCertificates, 20),
        ] {
            assert_gated(Op::Crypto(function), TSA_FIRST_FORMAT);
            assert_eq!(function.code(), code);
        }
        // Ed25519 stays at 86: the new gate does not move it.
        assert_gated(
            Op::Crypto(CryptoFunction::Ed25519Verify),
            ED25519_FIRST_FORMAT,
        );
    }

    #[test]
    fn old_format_rejects_signature_crypto_ops() {
        assert_gated(Op::Crypto(CryptoFunction::RsaVerify), 79);
        assert_gated(Op::Crypto(CryptoFunction::EcdsaP256Verify), 79);
        assert_gated(Op::Crypto(CryptoFunction::X509RsaPublicKey), 79);
    }

    #[test]
    fn sha256_instructions_are_gated_on_format_67() {
        assert_gated(Op::Codec(CodecFunction::Sha256), 67);
        assert_gated(Op::Fs(FsFunction::Sha256), 67);
    }

    #[test]
    fn random_bytes_instruction_is_gated_on_format_68() {
        assert_gated(Op::RandomBytes, 68);
    }

    #[test]
    fn bytes_index_is_gated_on_format_89() {
        // The first format with `Bytes` indexing (`data[i]`), which rides on `Op::Codec`.
        const BYTES_INDEX_FIRST_FORMAT: u32 = 89;
        assert_gated(Op::Codec(CodecFunction::BytesAt), BYTES_INDEX_FIRST_FORMAT);
        // The bit operations keep their own first format.
        assert_gated(Op::Codec(CodecFunction::IntShiftRight), 83);
    }

    #[test]
    fn bytes_search_is_gated_on_format_109() {
        for function in [
            CodecFunction::BytesFind,
            CodecFunction::BytesFindLast,
            CodecFunction::BytesFindAny,
            CodecFunction::BytesCount,
        ] {
            assert_gated(
                Op::Codec(function),
                CodecFunction::BYTES_SEARCH_FIRST_FORMAT,
            );
        }
        // The codes are appended after bytes_at (20) and never renumber an earlier one.
        assert_eq!(CodecFunction::BytesAt.code(), 20);
        assert_eq!(CodecFunction::BytesFind.code(), 21);
        assert_eq!(CodecFunction::BytesFindLast.code(), 22);
        assert_eq!(CodecFunction::BytesFindAny.code(), 23);
        assert_eq!(CodecFunction::BytesCount.code(), 24);
    }

    #[test]
    fn wide_bit_operations_are_gated_on_format_111() {
        for (function, code, arity) in [
            (CodecFunction::IntNot, 25, 1),
            (CodecFunction::IntBitLength, 26, 1),
            (CodecFunction::IntBitCount, 27, 1),
            (CodecFunction::IntToUnsigned, 28, 2),
            (CodecFunction::IntToSigned, 29, 2),
            (CodecFunction::IntShiftRightLogical, 30, 3),
            (CodecFunction::IntRotateLeft, 31, 3),
            (CodecFunction::IntRotateRight, 32, 3),
        ] {
            assert_gated(Op::Codec(function), CodecFunction::WIDE_BITS_FIRST_FORMAT);
            assert_eq!(function.code(), code);
            assert_eq!(function.arity(), arity);
            assert_eq!(CodecFunction::from_code(code), Some(function));
            assert_eq!(
                CodecFunction::from_op_name(function.op_name()),
                Some(function)
            );
        }
        assert_eq!(CodecFunction::WIDE_BITS_FIRST_FORMAT, 111);
        assert_eq!(CodecFunction::from_code(33), None);
        assert_eq!(CodecFunction::BytesCount.code(), 24);
    }

    #[test]
    fn limbs_round_trip_through_decimal() {
        for text in [
            "0",
            "1",
            "-1",
            "9223372036854775807",
            "9223372036854775808",
            "-9223372036854775808",
            "-9223372036854775809",
            "18446744073709551615",
            "18446744073709551616",
            "-18446744073709551616",
            "340282366920938463463374607431768211456",
            "123456789012345678901234567890123456789012345678901234567890123456789",
        ] {
            let value = BigInt::parse(text).unwrap();
            let limbs = value.magnitude_limbs();
            let back = BigInt::from_magnitude_limbs(value.is_negative(), &limbs);
            assert_eq!(back, value, "{text}");
            assert_eq!(back.to_string(), text);
        }
        assert_eq!(
            BigInt::parse("18446744073709551616")
                .unwrap()
                .magnitude_limbs(),
            vec![0, 1]
        );
    }

    #[test]
    fn sleep_instruction_is_gated_on_format_88() {
        assert_gated(Op::Sleep, 88);
    }

    #[test]
    fn text_case_and_json_instructions_are_gated_on_format_90() {
        assert_gated(Op::TextLower, 90);
        assert_gated(Op::TextUpper, 90);
        assert_gated(Op::JsonKeys, 90);
        assert_gated(Op::JsonStringifyPretty, 90);
    }

    #[test]
    fn json_write_options_are_gated_on_format_101() {
        assert_gated(Op::JsonStringifyWith, 101);
        assert_gated(Op::JsonReformat, 101);
        assert_gated(Op::JsonKeysOrdered, 101);
    }

    #[test]
    fn the_keyed_parquet_operations_are_gated_on_format_112() {
        for code in 0..=u8::MAX {
            if let Some(function) = ParquetFunction::from_code(code) {
                assert_eq!(
                    ParquetFunction::from_op_name(function.op_name()),
                    Some(function)
                );
                assert_eq!(function.code(), code);
                assert_gated(Op::Parquet(function), 112);
            }
        }
    }

    #[test]
    fn the_frames_operations_are_gated_on_format_113() {
        let mut seen = 0;
        for code in 0..=u8::MAX {
            if let Some(function) = FramesFunction::from_code(code) {
                assert_eq!(
                    FramesFunction::from_op_name(function.op_name()),
                    Some(function)
                );
                assert_eq!(function.code(), code);
                assert_gated(Op::Frames(function), function.min_format());
                seen += 1;
            }
        }
        assert_eq!(seen, FramesFunction::ALL.len());
    }

    #[test]
    fn the_html_operations_are_gated_on_format_118() {
        for function in HtmlFunction::ALL {
            assert_eq!(
                HtmlFunction::from_op_name(function.op_name()),
                Some(function)
            );
            assert_gated(Op::Html(function), 118);
        }
    }

    #[test]
    fn the_document_operations_are_gated_on_format_118() {
        for function in DocumentFunction::ALL {
            assert_eq!(
                DocumentFunction::from_op_name(function.op_name()),
                Some(function)
            );
            assert_gated(Op::Document(function), 118);
        }
    }

    #[test]
    fn the_xml_and_charset_operations_are_gated_on_format_105() {
        for code in 0..=u8::MAX {
            if let Some(function) = XmlFunction::from_code(code) {
                assert_eq!(
                    XmlFunction::from_op_name(function.op_name()),
                    Some(function)
                );
                assert_gated(Op::Xml(function), 105);
            }
            if let Some(function) = CharsetFunction::from_code(code) {
                assert_eq!(
                    CharsetFunction::from_op_name(function.op_name()),
                    Some(function)
                );
                assert_gated(Op::Charset(function), 105);
            }
        }
    }

    #[test]
    fn the_complete_regex_operations_are_gated_on_format_104() {
        for function in [
            RegexFunction::Compile,
            RegexFunction::SearchSpans,
            RegexFunction::AllSpans,
            RegexFunction::AllSpansBytes,
            RegexFunction::GroupNames,
            RegexFunction::Sub,
            RegexFunction::SplitLimit,
            RegexFunction::ReplaceCount,
        ] {
            assert_gated(Op::Regex(function), 104);
        }
        // The first seven keep tag 184 and their own format.
        assert_gated(Op::Regex(RegexFunction::IsMatch), 55);
    }

    #[test]
    fn the_complete_unicode_operations_are_gated_on_format_103() {
        assert_gated(Op::UnicodeCase, 103);
        assert_gated(Op::UnicodeIsNormalized, 103);
        assert_gated(Op::UnicodeSegments, 103);
        assert_gated(Op::UnicodeWidth, 103);
        assert_gated(Op::UnicodeProperty, 103);
        assert_gated(Op::UnicodeFlag, 103);
        assert_gated(Op::UnicodeLookup, 103);
        assert_gated(Op::UnicodeCompare, 103);
        assert_gated(Op::UnicodeSortKey, 103);
        assert_gated(Op::UnicodeCaselessEq, 103);
        assert_gated(Op::UnicodeVersion, 103);
        assert_gated(Op::UnicodeLocales, 103);
        assert_gated(Op::UnicodeBidiLevels, super::BIDI_FIRST_FORMAT);
        assert_gated(Op::UnicodeBidiReorder, super::BIDI_FIRST_FORMAT);
    }

    #[test]
    fn the_complete_toml_operations_are_gated_on_format_102() {
        assert_gated(Op::TomlParseWith, 102);
        assert_gated(Op::TomlGetJson, 102);
        assert_gated(Op::TomlPutJson, 102);
        assert_gated(Op::TomlRemove, 102);
        assert_gated(Op::TomlFromJson, 102);
        assert_gated(Op::TomlKind, 102);
        assert_gated(Op::TomlGetFloat, 102);
        assert_gated(Op::TomlGetDatetime, 102);
        assert_gated(Op::TomlPutFloat, 102);
        assert_gated(Op::TomlPutDatetime, 102);
        assert_gated(Op::TomlVersion, 102);
        assert_gated(Op::TomlLen, 102);
        assert_gated(Op::TomlGetInstant, 102);
    }

    #[test]
    fn json_keys_in_order_is_gated_on_format_93() {
        assert_gated(Op::JsonKeysInOrder, 93);
    }

    fn host_artifact(kind: ExternalKind, format_version: u32, op: Op) -> Artifact {
        Artifact {
            format_version,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Int,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::Const(Value::Int(BigInt::from_usize(1))),
                        span: Span::default(),
                    },
                    Instruction {
                        op,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![ExternalFunction {
                kind,
                name: "ping".into(),
                module: "app.core".into(),
                callable: "ping".into(),
                parameter_names: vec!["n".into()],
                parameters: vec![Type::Int],
                result: Type::Int,
            }],
            records: vec![],
        }
    }

    #[test]
    fn host_call_is_gated_on_format_95() {
        assert_gated(Op::HostCall(0, 1), 95);
    }

    #[test]
    fn host_external_round_trips_at_the_current_format() {
        let artifact = host_artifact(
            ExternalKind::Host,
            Artifact::CURRENT_VERSION,
            Op::HostCall(0, 1),
        );
        let bytes = artifact.to_bytes().unwrap();
        let decoded = Artifact::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, artifact);
        assert_eq!(decoded.externals[0].kind, ExternalKind::Host);
        assert_eq!(decoded.externals[0].module, "app.core");
        assert_eq!(decoded.externals[0].callable, "ping");
        // A Python external keeps its kind at the same format.
        let python = host_artifact(
            ExternalKind::Python,
            Artifact::CURRENT_VERSION,
            Op::PythonCall(0, 1),
        );
        let decoded = Artifact::from_bytes(&python.to_bytes().unwrap()).unwrap();
        assert_eq!(decoded.externals[0].kind, ExternalKind::Python);
    }

    /// The format that introduced host externals and `HostCall`; the tests below sit on its edge.
    const HOST_FORMAT: u32 = 95;

    #[test]
    fn host_external_alone_requires_format_95() {
        // The declaration needs the format even when no instruction calls it.
        let mut artifact = host_artifact(ExternalKind::Host, Artifact::CURRENT_VERSION, Op::Pop);
        artifact.to_bytes().unwrap();
        artifact.format_version = HOST_FORMAT - 1;
        let error = artifact.to_bytes().unwrap_err();
        assert_eq!(error.code, "E_ARTIFACT_VERSION");
        assert!(error.message.contains("format 95"), "{}", error.message);
    }

    #[test]
    fn host_call_below_format_95_is_refused_on_write_and_read() {
        // Written at the current format, then the version field is lowered by hand: the
        // reader must refuse tag 238 below format 95 as well.
        let artifact = host_artifact(
            ExternalKind::Host,
            Artifact::CURRENT_VERSION,
            Op::HostCall(0, 1),
        );
        let mut lowered = artifact.clone();
        lowered.format_version = HOST_FORMAT - 1;
        assert_eq!(lowered.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
        let mut python_form =
            host_artifact(ExternalKind::Python, HOST_FORMAT - 1, Op::HostCall(0, 1));
        let write_error = python_form.to_bytes().unwrap_err();
        assert_eq!(write_error.code, "E_ARTIFACT_VERSION");
        assert!(write_error.message.contains("format 95"));
        // Read side: encode the call at the current format with a Python external, then patch
        // the version to the previous one. The layout differs (no kind byte below 95), so the
        // read must fail on the version rule or on the layout, never succeed.
        python_form.format_version = Artifact::CURRENT_VERSION;
        let mut bytes = python_form.to_bytes().unwrap();
        bytes[4..8].copy_from_slice(&(HOST_FORMAT - 1).to_le_bytes());
        assert!(Artifact::from_bytes(&bytes).is_err());
    }

    #[test]
    fn previous_format_artifact_decodes_every_external_as_python() {
        let artifact = host_artifact(ExternalKind::Python, HOST_FORMAT - 1, Op::PythonCall(0, 1));
        let bytes = artifact.to_bytes().unwrap();
        let decoded = Artifact::from_bytes(&bytes).unwrap();
        assert_eq!(decoded, artifact);
        assert_eq!(decoded.externals[0].kind, ExternalKind::Python);
    }

    #[test]
    fn file_writer_instructions_are_gated_on_format_94() {
        assert_gated(Op::FileOpenWriter, 94);
        assert_gated(Op::FileWrite, 94);
        assert_gated(Op::FileCloseWriter, 94);
    }

    #[test]
    fn codec_and_parquet_instructions_are_gated_on_format_96() {
        assert_gated(Op::ZstdCompress, 96);
        assert_gated(Op::ZstdDecompress, 96);
        assert_gated(Op::SnappyCompress, 96);
        assert_gated(Op::SnappyDecompress, 96);
        assert_gated(Op::Lz4Compress, 96);
        assert_gated(Op::Lz4Decompress, 96);
        assert_gated(Op::ParquetSchema, 96);
        assert_gated(Op::ParquetRows, 96);
        assert_gated(Op::ParquetReadColumns, 96);
        assert_gated(Op::ParquetReadColumnsBytes, 96);
        assert_gated(Op::ParquetWriteColumns, 96);
    }

    #[test]
    fn zstd_extensions_are_gated_on_format_97() {
        for function in ZstdFunction::ALL {
            assert_gated(Op::Zstd(function), 97);
        }
        assert_gated(Op::Fs(FsFunction::ZstdCompressFile), 97);
        assert_gated(Op::Fs(FsFunction::ZstdDecompressFile), 97);
    }

    #[test]
    fn brotli_functions_are_gated_on_the_format_that_added_them() {
        for function in BrotliFunction::ALL {
            assert_gated(Op::Brotli(function), 98);
        }
        assert_gated(Op::Fs(FsFunction::BrotliCompressFile), 98);
        assert_gated(Op::Fs(FsFunction::BrotliDecompressFile), 98);
    }

    #[test]
    fn bzip2_and_xz_functions_are_gated_on_the_format_that_added_them() {
        for function in Bzip2Function::ALL {
            assert_gated(Op::Bzip2(function), 100);
        }
        for function in XzFunction::ALL {
            assert_gated(Op::Xz(function), 100);
        }
        assert_gated(Op::Archive(ArchiveFunction::ZipPackMethod), 100);
        for function in [
            FsFunction::Bzip2CompressFile,
            FsFunction::Bzip2DecompressFile,
            FsFunction::XzCompressFile,
            FsFunction::XzDecompressFile,
            FsFunction::LzmaAloneCompressFile,
            FsFunction::LzmaAloneDecompressFile,
            FsFunction::LzmaRawCompressFile,
            FsFunction::LzmaRawDecompressFile,
            FsFunction::ZipWriteMethod,
        ] {
            assert_gated(Op::Fs(function), 100);
        }
    }

    #[test]
    fn deflate_functions_are_gated_on_the_format_that_added_them() {
        for function in DeflateFunction::ALL {
            assert_gated(Op::Deflate(function), 99);
        }
        for function in ArchiveFunction::ALL {
            if function != ArchiveFunction::ZipPackMethod {
                assert_gated(Op::Archive(function), 99);
            }
        }
        for function in [
            FsFunction::GzipCompressFileLevel,
            FsFunction::TarWriteCompressed,
            FsFunction::TarReadCompressed,
            FsFunction::TarListCompressed,
            FsFunction::ZipList,
            FsFunction::ZipReadEntry,
            FsFunction::ZipExtract,
            FsFunction::ZipWrite,
        ] {
            assert_gated(Op::Fs(function), 99);
        }
    }

    #[test]
    fn radix_instructions_are_gated_on_format_90() {
        assert_gated(Op::IntToTextRadix, 90);
        assert_gated(Op::TextParseIntRadix, 90);
    }

    #[test]
    fn list_instructions_are_gated_on_format_92() {
        for function in ListFunction::ALL {
            assert_gated(Op::List(function), 92);
            assert_eq!(ListFunction::from_code(function.code()), Some(function));
            assert_eq!(
                ListFunction::from_op_name(function.op_name()),
                Some(function)
            );
        }
        assert_eq!(ListFunction::from_code(14), None);
    }

    #[test]
    fn int_keys_order_as_numbers() {
        let mut keys = vec!["10", "-2", "9", "0", "-10", "100000000000000000000", "-9"];
        keys.sort_unstable_by(|left, right| int_text_order(left, right));
        assert_eq!(
            keys,
            ["-10", "-9", "-2", "0", "9", "10", "100000000000000000000"]
        );
    }

    #[test]
    fn workbook_scans_are_gated_on_format_118() {
        for function in [
            FramesFunction::XlsxSheet,
            FramesFunction::XlsxSharedStrings,
            FramesFunction::Moments,
            FramesFunction::RoundEven,
            FramesFunction::RunningExtreme,
            FramesFunction::ArrowColumn,
            FramesFunction::XmlRows,
            FramesFunction::HtmlTable,
            FramesFunction::ArrowText,
        ] {
            assert_gated(Op::Frames(function), 118);
            assert_eq!(FramesFunction::from_code(function.code()), Some(function));
            assert_eq!(
                FramesFunction::from_op_name(function.op_name()),
                Some(function)
            );
        }
    }

    #[test]
    fn collection_instructions_are_gated_on_format_117() {
        for function in CollectionFunction::ALL {
            assert_gated(Op::Collection(function), 117);
            assert_eq!(
                CollectionFunction::from_code(function.code()),
                Some(function)
            );
            assert_eq!(
                CollectionFunction::from_op_name(function.op_name()),
                Some(function)
            );
            if function.updates_local() {
                assert_gated(Op::CollectionLocal(function, 0), 117);
                assert_eq!(
                    CollectionFunction::from_local_op_name(function.local_op_name()),
                    Some(function)
                );
            }
        }
    }

    #[test]
    fn disk_usage_instructions_are_gated_on_format_91() {
        assert_gated(Op::Fs(FsFunction::DiskUsage), 91);
        assert_gated(Op::Fs(FsFunction::FreeSpace), 91);
        assert_gated(Op::Fs(FsFunction::IsLink), 91);
    }

    #[test]
    fn make_link_is_gated_on_format_91_and_is_code_25() {
        let (write, read) = gate_messages(Op::Fs(FsFunction::MakeLink), 91);
        assert_eq!(write, "fs_make_link requires artifact format 91");
        assert_eq!(read, "fs_make_link requires artifact format 91");
        assert_eq!(FsFunction::MakeLink.code(), 25);
        assert_eq!(FsFunction::from_code(25), Some(FsFunction::MakeLink));
        assert_eq!(FsFunction::from_code(47), None);
        assert_eq!(FsFunction::MakeLink.arity(), 2);
        assert!(FsFunction::MakeLink.writes());
        assert_eq!(
            FsFunction::from_op_name("FsOpMakeLink"),
            Some(FsFunction::MakeLink)
        );
    }

    #[test]
    fn disk_usage_fs_codes_are_22_to_24() {
        assert_eq!(FsFunction::DiskUsage.code(), 22);
        assert_eq!(FsFunction::FreeSpace.code(), 23);
        assert_eq!(FsFunction::IsLink.code(), 24);
        assert_eq!(
            FsFunction::from_op_name("FsOpIsLink"),
            Some(FsFunction::IsLink)
        );
    }

    #[test]
    fn toml_list_instructions_are_gated_on_format_91() {
        assert_gated(Op::TomlGetTextList, 91);
        assert_gated(Op::TomlKeys, 91);
    }

    #[test]
    fn file_mode_instructions_are_gated_on_format_90() {
        assert_gated(Op::Fs(FsFunction::SetMode), 90);
        assert_gated(Op::Fs(FsFunction::Mode), 90);
    }

    #[test]
    fn stop_requested_instruction_is_gated_on_format_90() {
        assert_gated(Op::Process(ProcessFunction::StopRequested), 90);
    }

    #[test]
    fn peer_address_instruction_is_gated_on_format_90() {
        assert_gated(Op::Net(NetFunction::PeerAddress), 90);
    }

    #[test]
    fn stdin_instructions_are_gated_on_format_77() {
        assert_gated(Op::StdinReadLine, 77);
        assert_gated(Op::StdinReadAll, 77);
    }

    #[test]
    fn sqlite_begin_read_instruction_is_gated_on_format_69() {
        assert_gated(Op::SqliteBeginRead, 69);
    }

    #[test]
    fn log_instructions_are_gated_on_format_70() {
        assert_gated(Op::LogAppend, 70);
        assert_gated(Op::LogDefaultLevel, 70);
    }

    #[test]
    fn compression_instructions_are_gated_on_format_71() {
        assert_gated(Op::GzipCompress, 71);
        assert_gated(Op::GzipDecompress, 71);
        assert_gated(Op::ZlibCompress, 71);
        assert_gated(Op::ZlibDecompress, 71);
        assert_gated(Op::Fs(FsFunction::GzipCompressFile), 71);
        assert_gated(Op::Fs(FsFunction::GzipDecompressFile), 71);
        assert_gated(Op::Fs(FsFunction::TarWrite), 71);
        assert_gated(Op::Fs(FsFunction::TarRead), 71);
        assert_gated(Op::Fs(FsFunction::TarList), 71);
    }

    #[test]
    fn static_file_instructions_are_gated_on_format_73() {
        assert_gated(Op::Fs(FsFunction::ReadRange), 73);
        assert_gated(Op::Fs(FsFunction::ConfinedPath), 73);
    }

    #[test]
    fn the_yaml_instruction_is_gated_on_format_72() {
        assert_gated(Op::YamlParse, 72);
    }

    #[test]
    fn a_format_72_artifact_still_loads() {
        let mut artifact = Artifact {
            format_version: 72,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::YamlParse,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = 73;
        assert!(artifact.to_bytes().is_ok());
    }

    #[test]
    fn a_format_71_artifact_still_loads() {
        let mut artifact = Artifact {
            format_version: 71,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::GzipCompress,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = 72;
        assert!(artifact.to_bytes().is_ok());
    }

    #[test]
    fn a_format_70_artifact_still_loads() {
        let mut artifact = Artifact {
            format_version: 70,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::LogDefaultLevel,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = 71;
        assert!(artifact.to_bytes().is_ok());
    }

    #[test]
    fn a_format_69_artifact_still_loads() {
        let mut artifact = Artifact {
            format_version: 69,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::SqliteBeginRead,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = 70;
        assert!(artifact.to_bytes().is_ok());
    }

    #[test]
    fn a_format_68_artifact_with_a_write_transaction_still_loads() {
        let mut artifact = Artifact {
            format_version: 68,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::SqliteBegin,
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = 69;
        assert!(artifact.to_bytes().is_ok());
    }

    #[test]
    fn sha1_and_xor_instructions_are_gated_on_format_59() {
        let mut artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![
                    Instruction {
                        op: Op::Codec(CodecFunction::Sha1),
                        span: Span::default(),
                    },
                    Instruction {
                        op: Op::Return,
                        span: Span::default(),
                    },
                ],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);
        artifact.format_version = 58;
        assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
        let mut old = bytes;
        old[4..8].copy_from_slice(&58u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&old).unwrap_err().code,
            "E_ARTIFACT_VERSION"
        );
    }

    #[test]
    fn package_identities_round_trip_and_are_gated_on_format_60() {
        let limits = ResourceLimits {
            instruction_limit: 1000,
            allocation_limit_bytes: 1 << 20,
            call_depth_limit: 32,
            output_limit_bytes: 1000,
            max_integer_digits: 4096,
            max_text_bytes: 1 << 20,
            max_collection_items: 1000,
            max_parallelism: 4,
            max_file_bytes: 1 << 20,
        };
        let mut artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: Some(BuildMetadata {
                metadata_schema_version: 1,
                compiler_version: "0.1.0".into(),
                target: "test".into(),
                source_sha256: Some("a".repeat(64)),
                dependency_lock_sha256: None,
                resource_limits: limits,
                packages: vec![
                    PackageIdentity {
                        name: "alpha".into(),
                        version: "1.2.3".into(),
                        sha256: "c".repeat(64),
                    },
                    PackageIdentity {
                        name: "beta".into(),
                        version: "0.1.0".into(),
                        sha256: "d".repeat(64),
                    },
                ],
            }),
            compiled_source_sha256: Some("a".repeat(64)),
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![Instruction {
                    op: Op::Return,
                    span: Span::default(),
                }],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&bytes).unwrap(), artifact);

        // An older format cannot carry identities, but an empty list still writes as before.
        artifact.format_version = 59;
        assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_VERSION");
        artifact.build_metadata.as_mut().unwrap().packages.clear();
        let old = artifact.to_bytes().unwrap();
        assert_eq!(Artifact::from_bytes(&old).unwrap(), artifact);

        // A malformed digest is refused on write.
        artifact.format_version = Artifact::CURRENT_VERSION;
        artifact.build_metadata.as_mut().unwrap().packages = vec![PackageIdentity {
            name: "alpha".into(),
            version: "1.0.0".into(),
            sha256: "not-a-digest".into(),
        }];
        assert_eq!(artifact.to_bytes().unwrap_err().code, "E_ARTIFACT_METADATA");
    }

    #[test]
    fn artifact_reader_rejects_truncation_and_oversized_fields() {
        let artifact = Artifact {
            format_version: Artifact::CURRENT_VERSION,
            build_metadata: None,
            compiled_source_sha256: None,
            source_name: "x".into(),
            sources: vec!["x".into()],
            entry: "main".into(),
            functions: vec![Function {
                name: "main".into(),
                parameters: vec![],
                result: Type::Unit,
                local_count: 0,
                code: vec![Instruction {
                    op: Op::Return,
                    span: Span::default(),
                }],
            }],
            externals: vec![],
            records: vec![],
        };
        let bytes = artifact.to_bytes().unwrap();

        let mut truncated = bytes.clone();
        truncated.pop();
        assert_eq!(
            Artifact::from_bytes(&truncated).unwrap_err().code,
            "E_ARTIFACT_TRUNCATED"
        );

        let mut oversized_string = bytes.clone();
        oversized_string[8..12].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&oversized_string).unwrap_err().code,
            "E_ARTIFACT_SIZE"
        );

        // The source count follows the source name and entry strings.
        let source_count_offset = 8 + 4 + artifact.source_name.len() + 4 + artifact.entry.len();
        let mut oversized_count = bytes.clone();
        oversized_count[source_count_offset..source_count_offset + 4]
            .copy_from_slice(&1_000_001_u32.to_le_bytes());
        assert_eq!(
            Artifact::from_bytes(&oversized_count).unwrap_err().code,
            "E_ARTIFACT_SIZE"
        );

        // This fixture has a fixed header through instruction count, then the
        // 36-byte span, followed by the one-byte Return opcode.
        let mut opcode_offset = 8;
        opcode_offset += 4 + artifact.source_name.len();
        opcode_offset += 4 + artifact.entry.len();
        opcode_offset += 4; // source count
        opcode_offset += 4 + artifact.sources[0].len();
        opcode_offset += 4; // record count
        opcode_offset += 4; // external count
        opcode_offset += 4; // function count
        opcode_offset += 4 + "main".len();
        opcode_offset += 4; // parameter count
        opcode_offset += 1; // result type
        opcode_offset += 4; // local count
        opcode_offset += 4; // instruction count
        opcode_offset += 36; // source span
        let mut bad_opcode = bytes;
        bad_opcode[opcode_offset] = u8::MAX;
        assert_eq!(
            Artifact::from_bytes(&bad_opcode).unwrap_err().code,
            "E_ARTIFACT_OPCODE"
        );
    }

    #[test]
    fn cloning_json_values_shares_immutable_storage() {
        let original = Value::Json(SharedJson::from_value(guion_json::json!({
            "rows": [{"amount": 10}, {"amount": 20}]
        })));
        let copied = original.clone();
        let (Value::Json(original), Value::Json(copied)) = (&original, &copied) else {
            panic!("expected JSON values")
        };
        assert!(Shared::ptr_eq(original, copied));

        let original_list = Value::List(Shared::new(vec![Value::Int(BigInt::from_usize(1))]));
        let copied_list = original_list.clone();
        let (Value::List(original_list), Value::List(copied_list)) = (&original_list, &copied_list)
        else {
            panic!("expected list values")
        };
        assert!(Shared::ptr_eq(original_list, copied_list));
    }
}

mod array;
mod show;
pub use show::{inspect_value, FormatOperand, FormatSpec};
pub use show::{FORMAT_DECIMALS_LIMIT, FORMAT_WIDTH_LIMIT};
mod shared;
mod table;

pub use array::{
    shape_size, ArrayData, ArrayFunction, ArrayOperand, ArrayValue, ElementClass, ElementType,
    MAX_ARRAY_RANK,
};
use shared::HybridCount;
pub use shared::{ShareAcrossThreads, Shared};
use std::{
    cmp::Ordering,
    collections::{HashMap, HashSet},
    fmt,
    ops::{Add, Mul, Sub},
};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Span {
    pub source_id: u32,
    pub start: usize,
    pub end: usize,
    pub line: usize,
    pub column: usize,
}

/// Behind a box so a `Diagnostic` in a `Result::Err` stays under clippy's size limit.
#[derive(Clone, Debug, PartialEq, Eq)]
struct SuggestionList(Vec<String>);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
    pub span: Span,
    pub source_name: Option<String>,
    /// Near-miss names the author may have meant, nearest first; read it with
    /// `suggestions()`. Boxed and optional so `Diagnostic` stays small in `Result` errors.
    suggestions: Option<Box<SuggestionList>>,
}

impl Diagnostic {
    pub fn new(code: impl Into<String>, message: impl Into<String>, span: Span) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            span,
            source_name: None,
            suggestions: None,
        }
    }

    pub fn with_suggestions(mut self, suggestions: Vec<String>) -> Self {
        self.suggestions = (!suggestions.is_empty()).then(|| Box::new(SuggestionList(suggestions)));
        self
    }

    /// Candidate names for an unknown call, nearest first; empty when there are none.
    /// They are only ever shown, never substituted.
    pub fn suggestions(&self) -> &[String] {
        self.suggestions
            .as_deref()
            .map_or(&[], |list| list.0.as_slice())
    }

    pub fn with_source_name(mut self, source_name: impl Into<String>) -> Self {
        self.source_name = Some(source_name.into());
        self
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BigInt {
    // `digits` uses Option's null pointer niche, so this tagged form remains
    // two machine words while storing every i64 inline.
    small_or_sign: i64,
    // Base 10, least significant digit first; present only outside i64.
    digits: Option<Shared<Vec<u8>>>,
}

impl BigInt {
    pub fn parse(input: &str) -> Result<Self, &'static str> {
        if input.is_empty() {
            return Err("empty integer");
        }
        let (sign, digits) = match input.strip_prefix('-') {
            Some(rest) => (-1, rest),
            None => (1, input.strip_prefix('+').unwrap_or(input)),
        };
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return Err("invalid integer");
        }
        if let Ok(value) = input.parse::<i64>() {
            return Ok(Self::from_i64(value));
        }
        Ok(Self::from_parts(
            sign,
            digits.bytes().rev().map(|b| b - b'0').collect(),
        ))
    }

    /// The value of `digits`, an unsigned run of digits in `radix` (2 to 36, either case), negated
    /// when `negative`. An empty run or a character that is not a digit of the radix is an error.
    pub fn parse_radix(digits: &str, radix: u32, negative: bool) -> Result<Self, &'static str> {
        assert!((2..=36).contains(&radix), "radix is 2 to 36");
        if digits.is_empty() {
            return Err("empty integer");
        }
        let mut values = Vec::with_capacity(digits.len());
        for character in digits.chars() {
            match character.to_digit(radix) {
                Some(value) => values.push(value),
                None => return Err("invalid digit"),
            }
        }
        let sign: i8 = if negative { -1 } else { 1 };
        // Most values fit a machine word.
        let machine = values.iter().try_fold(0u64, |total, digit| {
            total
                .checked_mul(u64::from(radix))?
                .checked_add(u64::from(*digit))
        });
        if let Some(magnitude) = machine {
            if let Ok(magnitude) = i64::try_from(magnitude) {
                return Ok(Self::from_i64(if negative {
                    -magnitude
                } else {
                    magnitude
                }));
            }
        }
        // Decimal digits, least significant first, multiplied by the radix and added to per digit.
        let mut decimal: Vec<u8> = vec![0];
        for digit in values {
            let mut carry = digit;
            for place in decimal.iter_mut() {
                let product = u32::from(*place) * radix + carry;
                *place = (product % 10) as u8;
                carry = product / 10;
            }
            while carry != 0 {
                decimal.push((carry % 10) as u8);
                carry /= 10;
            }
        }
        Ok(Self::from_parts(sign, decimal))
    }

    /// The digits of the value in `radix` (2 to 36): lowercase, `-` first for a negative value, no
    /// prefix.
    pub fn to_radix_string(&self, radix: u32) -> String {
        assert!((2..=36).contains(&radix), "radix is 2 to 36");
        let mut reversed: Vec<u8> = Vec::new();
        if let Some(value) = self.small() {
            let mut magnitude = value.unsigned_abs();
            if magnitude == 0 {
                reversed.push(b'0');
            }
            while magnitude != 0 {
                reversed.push(radix_digit((magnitude % u64::from(radix)) as u32));
                magnitude /= u64::from(radix);
            }
        } else {
            // Long division of the decimal digits (most significant first) by the radix.
            let mut remaining: Vec<u8> = self.decimal_digits().iter().rev().copied().collect();
            while !(remaining.is_empty()) {
                let mut remainder = 0u32;
                let mut quotient = Vec::with_capacity(remaining.len());
                for digit in &remaining {
                    let current = remainder * 10 + u32::from(*digit);
                    let next = current / radix;
                    remainder = current % radix;
                    if !quotient.is_empty() || next != 0 {
                        quotient.push(next as u8);
                    }
                }
                reversed.push(radix_digit(remainder));
                remaining = quotient;
            }
        }
        if self.is_negative() {
            reversed.push(b'-');
        }
        reversed.reverse();
        String::from_utf8(reversed).expect("digits are ASCII")
    }

    /// The magnitude as little-endian 64-bit limbs, with no zero limb at the top (zero is empty).
    /// The sign is `is_negative`.
    pub fn magnitude_limbs(&self) -> Vec<u64> {
        if let Some(value) = self.small() {
            let magnitude = value.unsigned_abs();
            return if magnitude == 0 {
                Vec::new()
            } else {
                vec![magnitude]
            };
        }
        let digits = self.decimal_digits();
        let mut limbs: Vec<u64> = Vec::with_capacity(digits.len() / 19 + 2);
        // Nineteen decimal digits at a time: limbs = limbs * 10^k + chunk.
        let mut end = digits.len();
        while end > 0 {
            let start = end.saturating_sub(19);
            let mut chunk = 0u64;
            for digit in digits[start..end].iter().rev() {
                chunk = chunk * 10 + u64::from(*digit);
            }
            let scale = 10u64.pow((end - start) as u32);
            let mut carry = u128::from(chunk);
            for limb in limbs.iter_mut() {
                let product = u128::from(*limb) * u128::from(scale) + carry;
                *limb = product as u64;
                carry = product >> 64;
            }
            if carry != 0 {
                limbs.push(carry as u64);
            }
            end = start;
        }
        while limbs.last() == Some(&0) {
            limbs.pop();
        }
        limbs
    }

    /// The integer with the given little-endian 64-bit magnitude limbs, negated when `negative`.
    pub fn from_magnitude_limbs(negative: bool, limbs: &[u64]) -> Self {
        let mut limbs = limbs.to_vec();
        while limbs.last() == Some(&0) {
            limbs.pop();
        }
        match limbs.as_slice() {
            [] => return Self::zero(),
            [one] => {
                return if negative {
                    if *one == 1u64 << 63 {
                        Self::from_i64(i64::MIN)
                    } else if let Ok(small) = i64::try_from(*one) {
                        Self::from_i64(-small)
                    } else {
                        Self::from_parts(-1, u128_to_decimal(u128::from(*one)))
                    }
                } else {
                    Self::from_u64(*one)
                };
            }
            _ => {}
        }
        const CHUNK: u64 = 10_000_000_000_000_000_000;
        let mut digits: Vec<u8> = Vec::with_capacity(limbs.len() * 20);
        while !limbs.is_empty() {
            let mut remainder = 0u128;
            for limb in limbs.iter_mut().rev() {
                let current = (remainder << 64) | u128::from(*limb);
                *limb = (current / u128::from(CHUNK)) as u64;
                remainder = current % u128::from(CHUNK);
            }
            while limbs.last() == Some(&0) {
                limbs.pop();
            }
            let mut chunk = remainder as u64;
            for _ in 0..19 {
                digits.push((chunk % 10) as u8);
                chunk /= 10;
            }
        }
        Self::from_parts(if negative { -1 } else { 1 }, digits)
    }

    pub fn zero() -> Self {
        Self::from_i64(0)
    }

    pub fn one() -> Self {
        Self::from_i64(1)
    }

    pub fn from_usize(value: usize) -> Self {
        match u64::try_from(value) {
            Ok(value) => Self::from_u64(value),
            Err(_) => Self::parse(&value.to_string()).expect("usize is a decimal integer"),
        }
    }

    pub fn from_u64(mut value: u64) -> Self {
        if let Ok(value) = i64::try_from(value) {
            return Self::from_i64(value);
        }
        let mut digits = Vec::new();
        while value != 0 {
            digits.push((value % 10) as u8);
            value /= 10;
        }
        Self::from_parts(1, digits)
    }

    pub fn from_i64(value: i64) -> Self {
        Self {
            small_or_sign: value,
            digits: None,
        }
    }

    pub fn to_usize(&self) -> Option<usize> {
        match &self.digits {
            None => usize::try_from(self.small_or_sign).ok(),
            Some(digits) => {
                if self.small_or_sign < 0 {
                    return None;
                }
                digits.iter().rev().try_fold(0usize, |value, digit| {
                    value.checked_mul(10)?.checked_add(usize::from(*digit))
                })
            }
        }
    }

    pub fn to_i64(&self) -> Option<i64> {
        match &self.digits {
            None => Some(self.small_or_sign),
            Some(digits) => digits_to_i64(self.small_or_sign.signum() as i8, digits),
        }
    }

    /// The value, when it is stored inline.
    #[inline(always)]
    pub fn small(&self) -> Option<i64> {
        if self.digits.is_none() {
            Some(self.small_or_sign)
        } else {
            None
        }
    }

    /// Whether the value has more decimal digits than `limit`. An inline value has at
    /// most 19, so ordinary limits answer without counting.
    #[inline(always)]
    pub fn exceeds_digits(&self, limit: usize) -> bool {
        (self.digits.is_some() || limit < 19) && self.digit_count() > limit
    }

    pub fn is_zero(&self) -> bool {
        self.digits.is_none() && self.small_or_sign == 0
    }

    pub fn is_negative(&self) -> bool {
        self.sign() < 0
    }

    pub fn digit_count(&self) -> usize {
        match &self.digits {
            Some(digits) => digits.len(),
            None if self.small_or_sign == 0 => 1,
            None => self.small_or_sign.unsigned_abs().ilog10() as usize + 1,
        }
    }

    pub fn trunc_div_rem(&self, rhs: &Self) -> Option<(Self, Self)> {
        if rhs.is_zero() {
            return None;
        }
        if let (Some(left), Some(right)) = (self.to_i64(), rhs.to_i64()) {
            if let (Some(quotient), Some(remainder)) =
                (left.checked_div(right), left.checked_rem(right))
            {
                return Some((Self::from_i64(quotient), Self::from_i64(remainder)));
            }
        }
        if self.is_zero() {
            return Some((Self::zero(), Self::zero()));
        }
        let quotient_negative = (self.sign() < 0) != (rhs.sign() < 0);
        let remainder_negative = self.sign() < 0;
        // Both within 38 digits: one machine division.
        if let (Some(left), Some(right)) = (self.magnitude_u128(), rhs.magnitude_u128()) {
            return Some((
                Self::from_magnitude_u128(quotient_negative, left / right),
                Self::from_magnitude_u128(remainder_negative, left % right),
            ));
        }
        let dividend = self.decimal_digits();
        let divisor = rhs.decimal_digits();
        if compare_decimal_digits(&dividend, &divisor) == Ordering::Less {
            return Some((Self::zero(), self.clone()));
        }
        // A power of ten: the digits split.
        let last = divisor.len() - 1;
        if divisor[last] == 1 && divisor[..last].iter().all(|digit| *digit == 0) {
            let quotient = dividend[last..].to_vec();
            let remainder = dividend[..last].to_vec();
            return Some((
                Self::from_parts(if quotient_negative { -1 } else { 1 }, quotient),
                Self::from_parts(if remainder_negative { -1 } else { 1 }, remainder),
            ));
        }
        let (quotient, remainder) =
            divide_limbs(&decimal_to_limbs(&dividend), &decimal_to_limbs(&divisor));
        Some((
            Self::from_parts(
                if quotient_negative { -1 } else { 1 },
                limbs_to_decimal(&quotient),
            ),
            Self::from_parts(
                if remainder_negative { -1 } else { 1 },
                limbs_to_decimal(&remainder),
            ),
        ))
    }

    /// The magnitude, when the value has at most 38 digits (every such value fits `i128`).
    #[inline]
    fn magnitude_u128(&self) -> Option<u128> {
        match &self.digits {
            None => Some(u128::from(self.small_or_sign.unsigned_abs())),
            Some(digits) if digits.len() <= 38 => Some(decimal_to_u128(digits)),
            Some(_) => None,
        }
    }

    /// The value, when it has at most 38 digits.
    #[inline]
    fn to_i128(&self) -> Option<i128> {
        let magnitude = self.magnitude_u128()? as i128;
        Some(if self.small_or_sign < 0 {
            -magnitude
        } else {
            magnitude
        })
    }

    fn from_i128(value: i128) -> Self {
        match i64::try_from(value) {
            Ok(small) => Self::from_i64(small),
            Err(_) => Self::from_magnitude_u128(value < 0, value.unsigned_abs()),
        }
    }

    fn from_magnitude_u128(negative: bool, magnitude: u128) -> Self {
        if let Ok(small) = i64::try_from(magnitude) {
            return Self::from_i64(if negative { -small } else { small });
        }
        if negative && magnitude == u128::from(i64::MAX as u64) + 1 {
            return Self::from_i64(i64::MIN);
        }
        Self {
            small_or_sign: if negative { -1 } else { 1 },
            digits: Some(Shared::new(u128_to_decimal(magnitude))),
        }
    }

    /// The digit-by-digit product `Mul` used before its machine and limb paths; the tests' reference.
    #[cfg(test)]
    fn mul_by_digits(&self, rhs: &Self) -> Self {
        if self.is_zero() || rhs.is_zero() {
            return Self::zero();
        }
        let left_digits = self.decimal_digits();
        let right_digits = rhs.decimal_digits();
        let mut out = vec![0u64; left_digits.len() + right_digits.len()];
        for (i, a) in left_digits.iter().enumerate() {
            for (j, b) in right_digits.iter().enumerate() {
                out[i + j] += u64::from(*a) * u64::from(*b);
            }
        }
        for i in 0..out.len() - 1 {
            let carry = out[i] / 10;
            out[i] %= 10;
            out[i + 1] += carry;
        }
        Self::from_parts(
            self.sign() * rhs.sign(),
            out.into_iter().map(|digit| digit as u8).collect(),
        )
    }

    /// The digit-by-digit sum, as `Add` computed beyond i64 before its machine path.
    #[cfg(test)]
    fn add_by_digits(&self, rhs: &Self) -> Self {
        match (self.sign(), rhs.sign()) {
            (0, _) => rhs.clone(),
            (_, 0) => self.clone(),
            (left_sign, right_sign) if left_sign == right_sign => {
                Self::from_parts(left_sign, Self::add_abs(self, rhs))
            }
            _ => match self.cmp_abs(rhs) {
                Ordering::Equal => Self::zero(),
                Ordering::Greater => Self::from_parts(self.sign(), Self::sub_abs(self, rhs)),
                Ordering::Less => Self::from_parts(rhs.sign(), Self::sub_abs(rhs, self)),
            },
        }
    }

    /// The digit-by-digit long division `trunc_div_rem` used before its machine and limb paths;
    /// kept as the reference the tests compare them with.
    #[cfg(test)]
    fn trunc_div_rem_by_digits(&self, rhs: &Self) -> Option<(Self, Self)> {
        if rhs.is_zero() {
            return None;
        }
        if self.is_zero() {
            return Some((Self::zero(), Self::zero()));
        }
        let dividend_digits = self.decimal_digits();
        let divisor_digits = rhs.decimal_digits();
        let multiples = (1..=9)
            .map(|factor| multiply_decimal_digits(&divisor_digits, factor))
            .collect::<Vec<_>>();
        let mut remainder = vec![0];
        let mut quotient_msd = Vec::with_capacity(dividend_digits.len());
        for digit in dividend_digits.iter().rev() {
            if remainder.as_slice() == [0] {
                remainder[0] = *digit;
            } else {
                remainder.insert(0, *digit);
            }
            normalize_decimal_digits(&mut remainder);
            let (mut low, mut high) = (0usize, multiples.len());
            while low < high {
                let middle = low + (high - low).div_ceil(2);
                if compare_decimal_digits(&multiples[middle - 1], &remainder) != Ordering::Greater {
                    low = middle;
                } else {
                    high = middle - 1;
                }
            }
            let qdigit = low;
            if qdigit != 0 {
                remainder = subtract_decimal_digits(&remainder, &multiples[qdigit - 1]);
            }
            quotient_msd.push(qdigit as u8);
        }
        Some((
            Self::from_parts(
                self.sign() * rhs.sign(),
                quotient_msd.into_iter().rev().collect(),
            ),
            Self::from_parts(self.sign(), remainder),
        ))
    }

    pub fn floor_div_rem(&self, rhs: &Self) -> Option<(Self, Self)> {
        let (mut quotient, mut remainder) = self.trunc_div_rem(rhs)?;
        if !remainder.is_zero() && self.sign() != rhs.sign() {
            quotient = &quotient - &Self::one();
            remainder = &remainder + rhs;
        }
        Some((quotient, remainder))
    }

    fn from_parts(sign: i8, mut digits: Vec<u8>) -> Self {
        normalize_decimal_digits(&mut digits);
        if let Some(value) = digits_to_i64(sign, &digits) {
            return Self::from_i64(value);
        }
        Self {
            small_or_sign: if sign < 0 { -1 } else { 1 },
            digits: Some(Shared::new(digits)),
        }
    }

    fn sign(&self) -> i8 {
        self.small_or_sign.signum() as i8
    }

    fn decimal_digits(&self) -> std::borrow::Cow<'_, [u8]> {
        match &self.digits {
            Some(digits) => std::borrow::Cow::Borrowed(digits),
            None => {
                let mut magnitude = self.small_or_sign.unsigned_abs();
                if magnitude == 0 {
                    return std::borrow::Cow::Owned(vec![0]);
                }
                let mut digits = Vec::with_capacity(magnitude.ilog10() as usize + 1);
                while magnitude != 0 {
                    digits.push((magnitude % 10) as u8);
                    magnitude /= 10;
                }
                std::borrow::Cow::Owned(digits)
            }
        }
    }

    fn cmp_abs(&self, other: &Self) -> Ordering {
        compare_decimal_digits(&self.decimal_digits(), &other.decimal_digits())
    }

    fn add_abs(a: &Self, b: &Self) -> Vec<u8> {
        let a_digits = a.decimal_digits();
        let b_digits = b.decimal_digits();
        let n = a_digits.len().max(b_digits.len());
        let mut out = Vec::with_capacity(n + 1);
        let mut carry = 0u16;
        for i in 0..n {
            let sum = u16::from(*a_digits.get(i).unwrap_or(&0))
                + u16::from(*b_digits.get(i).unwrap_or(&0))
                + carry;
            out.push((sum % 10) as u8);
            carry = sum / 10;
        }
        if carry != 0 {
            out.push(carry as u8);
        }
        out
    }

    // Requires |a| >= |b|.
    fn sub_abs(a: &Self, b: &Self) -> Vec<u8> {
        let a_digits = a.decimal_digits();
        let b_digits = b.decimal_digits();
        let mut out = Vec::with_capacity(a_digits.len());
        let mut borrow = 0i16;
        for i in 0..a_digits.len() {
            let mut value =
                i16::from(a_digits[i]) - i16::from(*b_digits.get(i).unwrap_or(&0)) - borrow;
            if value < 0 {
                value += 10;
                borrow = 1;
            } else {
                borrow = 0;
            }
            out.push(value as u8);
        }
        out
    }
}

fn radix_digit(value: u32) -> u8 {
    char::from_digit(value, 36).expect("a digit below 36") as u8
}

fn normalize_decimal_digits(digits: &mut Vec<u8>) {
    while digits.len() > 1 && digits.last() == Some(&0) {
        digits.pop();
    }
    if digits.is_empty() {
        digits.push(0);
    }
}

fn compare_decimal_digits(left: &[u8], right: &[u8]) -> Ordering {
    left.len()
        .cmp(&right.len())
        .then_with(|| left.iter().rev().cmp(right.iter().rev()))
}

// Used by the digit-by-digit division kept as the tests' reference.
#[cfg(test)]
fn subtract_decimal_digits(left: &[u8], right: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(left.len());
    let mut borrow = 0i16;
    for (index, left_digit) in left.iter().enumerate() {
        let mut value =
            i16::from(*left_digit) - i16::from(*right.get(index).unwrap_or(&0)) - borrow;
        if value < 0 {
            value += 10;
            borrow = 1;
        } else {
            borrow = 0;
        }
        out.push(value as u8);
    }
    normalize_decimal_digits(&mut out);
    out
}

// Used by the digit-by-digit division kept as the tests' reference.
#[cfg(test)]
fn multiply_decimal_digits(source: &[u8], factor: u8) -> Vec<u8> {
    let mut digits = Vec::with_capacity(source.len() + 1);
    let mut carry = 0u16;
    for digit in source {
        let product = u16::from(*digit) * u16::from(factor) + carry;
        digits.push((product % 10) as u8);
        carry = product / 10;
    }
    while carry != 0 {
        digits.push((carry % 10) as u8);
        carry /= 10;
    }
    normalize_decimal_digits(&mut digits);
    digits
}

fn digits_to_i64(sign: i8, digits: &[u8]) -> Option<i64> {
    if digits.len() > 19 {
        return None;
    }
    let magnitude = digits.iter().rev().try_fold(0u64, |value, digit| {
        value.checked_mul(10)?.checked_add(u64::from(*digit))
    })?;
    if sign < 0 {
        let minimum_magnitude = (i64::MAX as u64) + 1;
        if magnitude == minimum_magnitude {
            Some(i64::MIN)
        } else {
            i64::try_from(magnitude).ok()?.checked_neg()
        }
    } else {
        i64::try_from(magnitude).ok()
    }
}

/// A run of at most 38 decimal digits (least significant first) as a number.
#[inline]
fn decimal_to_u128(digits: &[u8]) -> u128 {
    let mut value: u128 = 0;
    let mut chunk: u64 = 0;
    let mut scale: u64 = 1;
    for digit in digits.iter().rev() {
        chunk = chunk * 10 + u64::from(*digit);
        scale *= 10;
        if scale == 10_000_000_000_000_000_000 {
            value = value * u128::from(scale) + u128::from(chunk);
            chunk = 0;
            scale = 1;
        }
    }
    value * u128::from(scale) + u128::from(chunk)
}

/// The decimal digits of a magnitude above zero, least significant first.
fn u128_to_decimal(mut magnitude: u128) -> Vec<u8> {
    let mut out = Vec::with_capacity(39);
    while magnitude > u128::from(u64::MAX) {
        let mut low = (magnitude % 10_000_000_000_000_000_000) as u64;
        magnitude /= 10_000_000_000_000_000_000;
        for _ in 0..19 {
            out.push((low % 10) as u8);
            low /= 10;
        }
    }
    let mut rest = magnitude as u64;
    while rest != 0 {
        out.push((rest % 10) as u8);
        rest /= 10;
    }
    out
}

const LIMB: u64 = 1_000_000_000;

/// Decimal digits (least significant first) as base-10^9 limbs, least significant first.
fn decimal_to_limbs(digits: &[u8]) -> Vec<u64> {
    let mut limbs = Vec::with_capacity(digits.len() / 9 + 1);
    for chunk in digits.chunks(9) {
        let mut limb = 0u64;
        for digit in chunk.iter().rev() {
            limb = limb * 10 + u64::from(*digit);
        }
        limbs.push(limb);
    }
    limbs
}

/// Base-10^9 limbs (least significant first) as decimal digits, normalized.
fn limbs_to_decimal(limbs: &[u64]) -> Vec<u8> {
    let mut digits = Vec::with_capacity(limbs.len() * 9);
    for limb in limbs {
        let mut value = *limb;
        for _ in 0..9 {
            digits.push((value % 10) as u8);
            value /= 10;
        }
    }
    normalize_decimal_digits(&mut digits);
    digits
}

fn trim_limbs(limbs: &mut Vec<u64>) {
    while limbs.len() > 1 && limbs.last() == Some(&0) {
        limbs.pop();
    }
}

/// The product of two magnitudes in base-10^9 limbs.
fn multiply_limbs(left: &[u64], right: &[u64]) -> Vec<u64> {
    let mut out = vec![0u64; left.len() + right.len()];
    for (i, a) in left.iter().enumerate() {
        if *a == 0 {
            continue;
        }
        let mut carry = 0u64;
        for (j, b) in right.iter().enumerate() {
            let total = out[i + j] + a * b + carry;
            out[i + j] = total % LIMB;
            carry = total / LIMB;
        }
        let mut k = i + right.len();
        while carry != 0 {
            let total = out[k] + carry;
            out[k] = total % LIMB;
            carry = total / LIMB;
            k += 1;
        }
    }
    trim_limbs(&mut out);
    out
}

/// The quotient and remainder of two magnitudes in base-10^9 limbs, `divisor` not zero: a short
/// division for a one-limb divisor, otherwise Knuth's algorithm D (The Art of Computer Programming,
/// volume 2, 4.3.1).
fn divide_limbs(dividend: &[u64], divisor: &[u64]) -> (Vec<u64>, Vec<u64>) {
    let mut dividend = dividend.to_vec();
    let mut divisor = divisor.to_vec();
    trim_limbs(&mut dividend);
    trim_limbs(&mut divisor);
    if divisor.len() == 1 {
        let d = divisor[0];
        let mut quotient = vec![0u64; dividend.len()];
        let mut remainder = 0u64;
        for index in (0..dividend.len()).rev() {
            let current = remainder * LIMB + dividend[index];
            quotient[index] = current / d;
            remainder = current % d;
        }
        trim_limbs(&mut quotient);
        return (quotient, vec![remainder]);
    }
    if dividend.len() < divisor.len() {
        return (vec![0], dividend);
    }
    let n = divisor.len();
    let m = dividend.len() - n;
    // Normalize so the divisor's top limb is at least half the base.
    let factor = LIMB / (divisor[n - 1] + 1);
    let scale = |limbs: &[u64], extra: bool| -> Vec<u64> {
        let mut out = Vec::with_capacity(limbs.len() + 1);
        let mut carry = 0u64;
        for limb in limbs {
            let total = limb * factor + carry;
            out.push(total % LIMB);
            carry = total / LIMB;
        }
        if extra {
            out.push(carry);
        }
        out
    };
    let u_len = dividend.len();
    let mut u = scale(&dividend, true);
    let v = scale(&divisor, false);
    debug_assert_eq!(u.len(), u_len + 1);
    let top = v[n - 1];
    let second = v[n - 2];
    let mut quotient = vec![0u64; m + 1];
    for j in (0..=m).rev() {
        let numerator = u[j + n] * LIMB + u[j + n - 1];
        let mut qhat = numerator / top;
        let mut rhat = numerator % top;
        while qhat >= LIMB || qhat * second > rhat * LIMB + u[j + n - 2] {
            qhat -= 1;
            rhat += top;
            if rhat >= LIMB {
                break;
            }
        }
        // u[j..=j+n] -= qhat * v
        let mut borrow: i64 = 0;
        let mut carry: u64 = 0;
        for i in 0..n {
            let product = qhat * v[i] + carry;
            carry = product / LIMB;
            let value = u[i + j] as i64 - (product % LIMB) as i64 - borrow;
            if value < 0 {
                u[i + j] = (value + LIMB as i64) as u64;
                borrow = 1;
            } else {
                u[i + j] = value as u64;
                borrow = 0;
            }
        }
        let value = u[j + n] as i64 - carry as i64 - borrow;
        if value < 0 {
            u[j + n] = (value + LIMB as i64) as u64;
            // Added back once: qhat was one too large.
            qhat -= 1;
            let mut carry = 0u64;
            for i in 0..n {
                let total = u[i + j] + v[i] + carry;
                u[i + j] = total % LIMB;
                carry = total / LIMB;
            }
            u[j + n] = (u[j + n] + carry) % LIMB;
        } else {
            u[j + n] = value as u64;
        }
        quotient[j] = qhat;
    }
    // The remainder is u[0..n] divided by the factor.
    let mut remainder = vec![0u64; n];
    let mut rest = 0u64;
    for index in (0..n).rev() {
        let current = rest * LIMB + u[index];
        remainder[index] = current / factor;
        rest = current % factor;
    }
    trim_limbs(&mut quotient);
    trim_limbs(&mut remainder);
    (quotient, remainder)
}

impl Add<&BigInt> for &BigInt {
    type Output = BigInt;
    fn add(self, rhs: &BigInt) -> BigInt {
        if let (Some(left), Some(right)) = (self.to_i64(), rhs.to_i64()) {
            if let Some(value) = left.checked_add(right) {
                return BigInt::from_i64(value);
            }
        }
        if let (Some(left), Some(right)) = (self.to_i128(), rhs.to_i128()) {
            if let Some(value) = left.checked_add(right) {
                return BigInt::from_i128(value);
            }
        }
        match (self.sign(), rhs.sign()) {
            (0, _) => rhs.clone(),
            (_, 0) => self.clone(),
            (left_sign, right_sign) if left_sign == right_sign => {
                BigInt::from_parts(left_sign, BigInt::add_abs(self, rhs))
            }
            _ => match self.cmp_abs(rhs) {
                Ordering::Equal => BigInt::zero(),
                Ordering::Greater => BigInt::from_parts(self.sign(), BigInt::sub_abs(self, rhs)),
                Ordering::Less => BigInt::from_parts(rhs.sign(), BigInt::sub_abs(rhs, self)),
            },
        }
    }
}

impl Sub<&BigInt> for &BigInt {
    type Output = BigInt;
    fn sub(self, rhs: &BigInt) -> BigInt {
        if let (Some(left), Some(right)) = (self.to_i64(), rhs.to_i64()) {
            if let Some(value) = left.checked_sub(right) {
                return BigInt::from_i64(value);
            }
        }
        if let (Some(left), Some(right)) = (self.to_i128(), rhs.to_i128()) {
            if let Some(value) = left.checked_sub(right) {
                return BigInt::from_i128(value);
            }
        }
        let neg = match (&rhs.digits, rhs.small_or_sign) {
            (None, value) => value.checked_neg().map_or_else(
                || BigInt::from_parts(1, rhs.decimal_digits().into_owned()),
                BigInt::from_i64,
            ),
            (Some(digits), sign) => BigInt {
                small_or_sign: -sign,
                digits: Some(Shared::clone(digits)),
            },
        };
        self + &neg
    }
}

impl Mul<&BigInt> for &BigInt {
    type Output = BigInt;
    fn mul(self, rhs: &BigInt) -> BigInt {
        if let (Some(left), Some(right)) = (self.to_i64(), rhs.to_i64()) {
            if let Some(value) = left.checked_mul(right) {
                return BigInt::from_i64(value);
            }
        }
        if self.is_zero() || rhs.is_zero() {
            return BigInt::zero();
        }
        if let (Some(left), Some(right)) = (self.to_i128(), rhs.to_i128()) {
            if let Some(value) = left.checked_mul(right) {
                return BigInt::from_i128(value);
            }
        }
        let product = multiply_limbs(
            &decimal_to_limbs(&self.decimal_digits()),
            &decimal_to_limbs(&rhs.decimal_digits()),
        );
        BigInt::from_parts(self.sign() * rhs.sign(), limbs_to_decimal(&product))
    }
}

impl PartialOrd for BigInt {
    fn partial_cmp(&self, rhs: &Self) -> Option<Ordering> {
        Some(self.cmp(rhs))
    }
}

impl Ord for BigInt {
    fn cmp(&self, rhs: &Self) -> Ordering {
        if let (Some(left), Some(right)) = (self.to_i64(), rhs.to_i64()) {
            return left.cmp(&right);
        }
        match self.sign().cmp(&rhs.sign()) {
            Ordering::Equal if self.is_negative() => rhs.cmp_abs(self),
            Ordering::Equal => self.cmp_abs(rhs),
            other => other,
        }
    }
}

impl fmt::Display for BigInt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.digits {
            None => write!(f, "{}", self.small_or_sign),
            Some(digits) => {
                if self.small_or_sign < 0 {
                    f.write_str("-")?;
                }
                for digit in digits.iter().rev() {
                    write!(f, "{digit}")?;
                }
                Ok(())
            }
        }
    }
}

#[repr(transparent)]
#[derive(Clone, Copy, Debug)]
pub struct Float64(u64);

impl Float64 {
    pub fn new(value: f64) -> Option<Self> {
        value.is_finite().then_some(Self(value.to_bits()))
    }
    pub fn get(self) -> f64 {
        f64::from_bits(self.0)
    }
}
impl PartialEq for Float64 {
    fn eq(&self, other: &Self) -> bool {
        self.get() == other.get()
    }
}
impl Eq for Float64 {}

/// The order `sort` and `sort_by` give `Float64` values: a total order in which every NaN
/// sorts after every number (and equal to every other NaN) and `-0.0` sorts before `0.0`.
/// Values the language produces are always finite; this is total so that it never panics
/// and never depends on a payload.
pub fn sort_order_f64(left: f64, right: f64) -> std::cmp::Ordering {
    match (left.is_nan(), right.is_nan()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => left.total_cmp(&right),
    }
}

/// Text shared between values. Cloning shares the bytes. The bytes follow a header holding
/// the reference count, length and capacity in one allocation, so reading text is one pointer
/// step. Text built by appending to a local is marked growable, so that appending to it while
/// it is held in only one place costs only the appended bytes rather than a full copy.
pub struct SharedText(std::ptr::NonNull<TextHeader>);

#[repr(C)]
struct TextHeader {
    count: HybridCount,
    len: usize,
    /// Capacity in bytes; the top bit marks text that appends may extend in place.
    capacity: usize,
    /// The number of Unicode scalars once counted, or `SCALARS_UNKNOWN`. Any thread that
    /// counts stores the same number, so relaxed loads and stores suffice.
    scalars: std::sync::atomic::AtomicUsize,
    /// `TextMap::hash_key` of the bytes once computed, or `HASH_UNKNOWN`, cleared when an
    /// append changes them.
    hash: std::sync::atomic::AtomicU64,
}

const TEXT_HEADER_BYTES: usize = std::mem::size_of::<TextHeader>();
const TEXT_GROWABLE: usize = 1 << (usize::BITS - 1);
const SCALARS_UNKNOWN: usize = usize::MAX;
const HASH_UNKNOWN: u64 = 0;

// SAFETY: the bytes are mutated only through `&mut SharedText` while the count is one, and the
// count follows the rules in the `shared` module.
unsafe impl Send for SharedText {}
// SAFETY: as above.
unsafe impl Sync for SharedText {}

impl SharedText {
    fn layout(capacity: usize) -> std::alloc::Layout {
        TEXT_HEADER_BYTES
            .checked_add(capacity)
            .and_then(|size| {
                std::alloc::Layout::from_size_align(size, std::mem::align_of::<TextHeader>()).ok()
            })
            .expect("text capacity fits in memory")
    }

    fn with_capacity(text: &str, capacity: usize, growable: bool) -> Self {
        let capacity = capacity.max(text.len());
        let layout = Self::layout(capacity);
        // SAFETY: the layout is never zero-sized, since it includes the header.
        let raw = unsafe { std::alloc::alloc(layout) };
        let Some(header) = std::ptr::NonNull::new(raw.cast::<TextHeader>()) else {
            std::alloc::handle_alloc_error(layout)
        };
        // SAFETY: `raw` is a fresh allocation with room for the header and `capacity` bytes.
        unsafe {
            header.as_ptr().write(TextHeader {
                count: HybridCount::new(),
                len: text.len(),
                capacity: capacity | if growable { TEXT_GROWABLE } else { 0 },
                scalars: std::sync::atomic::AtomicUsize::new(SCALARS_UNKNOWN),
                hash: std::sync::atomic::AtomicU64::new(HASH_UNKNOWN),
            });
            std::ptr::copy_nonoverlapping(text.as_ptr(), raw.add(TEXT_HEADER_BYTES), text.len());
        }
        Self(header)
    }

    #[inline]
    fn header(&self) -> &TextHeader {
        // SAFETY: the header lives as long as any `SharedText` pointing at it.
        unsafe { self.0.as_ref() }
    }

    /// `left` followed by `right` in one allocation of at least `min_capacity` bytes. Growable
    /// text is extended in place by later appends while it is held in only one place.
    pub fn concat(left: &str, right: &str, min_capacity: usize, growable: bool) -> Self {
        let len = left
            .len()
            .checked_add(right.len())
            .expect("text length fits in memory");
        let mut text = Self::with_capacity(left, len.max(min_capacity), true);
        let appended = Self::try_append(&mut text, right);
        debug_assert!(
            appended,
            "a fresh text has room for the bytes it was sized for"
        );
        if !growable {
            // SAFETY: the count is one and `text` is owned here.
            unsafe { (*text.0.as_ptr()).capacity &= !TEXT_GROWABLE };
        }
        text
    }

    /// The number of Unicode scalars, counted on first use and remembered.
    #[inline]
    pub fn char_count(&self) -> usize {
        let scalars = self
            .header()
            .scalars
            .load(std::sync::atomic::Ordering::Relaxed);
        if scalars != SCALARS_UNKNOWN {
            return scalars;
        }
        let scalars = self.chars().count();
        self.header()
            .scalars
            .store(scalars, std::sync::atomic::Ordering::Relaxed);
        scalars
    }

    /// `TextMap::hash_key` of this text, computed once and remembered, as Python remembers a
    /// string's hash. A text whose hash is `HASH_UNKNOWN` is hashed each time.
    #[inline]
    pub fn key_hash(&self) -> u64 {
        let cached = self
            .header()
            .hash
            .load(std::sync::atomic::Ordering::Relaxed);
        if cached != HASH_UNKNOWN {
            return cached;
        }
        let hash = TextMap::hash_key(self);
        self.header()
            .hash
            .store(hash, std::sync::atomic::Ordering::Relaxed);
        hash
    }

    pub fn ptr_eq(left: &Self, right: &Self) -> bool {
        left.0 == right.0
    }

    pub fn strong_count(text: &Self) -> usize {
        text.header().count.get()
    }

    pub fn as_str(&self) -> &str {
        self
    }

    /// The text of `bytes` when every byte is ASCII, which is checked a word at a time and is
    /// what most lines of most files are. `None` leaves the general check to the caller.
    #[inline]
    pub fn from_ascii(bytes: &[u8]) -> Option<Self> {
        if !bytes.is_ascii() {
            return None;
        }
        // SAFETY: ASCII bytes are UTF-8.
        let text = unsafe { std::str::from_utf8_unchecked(bytes) };
        let made = Self::from(text);
        made.header()
            .scalars
            .store(bytes.len(), std::sync::atomic::Ordering::Relaxed);
        Some(made)
    }

    /// Takes over text that another thread made, still held in one place, as this thread's own.
    #[inline]
    pub fn take_over(text: &mut Self) {
        text.header().count.take_over();
    }

    /// Text that is never freed and never counted, for process-wide caches.
    pub fn immortal(text: &str) -> Self {
        let text = Self::with_capacity(text, text.len(), false);
        // SAFETY: the text was just made and is held only here.
        unsafe { (*text.0.as_ptr()).count = HybridCount::immortal() };
        text
    }

    /// Append `more` in place when the text is growable and no other value shares it,
    /// doubling the capacity when it runs out. Returns whether it appended.
    pub fn try_append(text: &mut Self, more: &str) -> bool {
        let header = text.header();
        if header.capacity & TEXT_GROWABLE == 0 || !header.count.claim_unique() {
            return false;
        }
        let len = header.len;
        let capacity = header.capacity & !TEXT_GROWABLE;
        let needed = len
            .checked_add(more.len())
            .expect("text length fits in memory");
        if needed > capacity {
            let grown = needed.max(capacity.saturating_mul(2));
            let new_layout = Self::layout(grown);
            // SAFETY: the allocation was made with `layout(capacity)`, and no other value
            // shares it, so moving it cannot leave a dangling pointer.
            let raw = unsafe {
                std::alloc::realloc(
                    text.0.as_ptr().cast(),
                    Self::layout(capacity),
                    new_layout.size(),
                )
            };
            let Some(header) = std::ptr::NonNull::new(raw.cast::<TextHeader>()) else {
                std::alloc::handle_alloc_error(new_layout)
            };
            text.0 = header;
            // SAFETY: the count is one and `text` is borrowed mutably.
            unsafe { (*text.0.as_ptr()).capacity = grown | TEXT_GROWABLE };
        }
        // SAFETY: the count is one and `text` is borrowed mutably, so nothing reads the bytes
        // being written, and the capacity covers them.
        unsafe {
            let bytes = text.0.as_ptr().cast::<u8>().add(TEXT_HEADER_BYTES);
            std::ptr::copy_nonoverlapping(more.as_ptr(), bytes.add(len), more.len());
            (*text.0.as_ptr()).len = needed;
            *(*text.0.as_ptr()).hash.get_mut() = HASH_UNKNOWN;
            let scalars = (*text.0.as_ptr()).scalars.get_mut();
            if *scalars != SCALARS_UNKNOWN {
                *scalars += more.chars().count();
            }
        }
        true
    }

    /// Whether `try_append` would extend this text in place: it is growable and held in only
    /// one place.
    pub fn appends_in_place(&self) -> bool {
        let header = self.header();
        header.capacity & TEXT_GROWABLE != 0 && header.count.get() == 1
    }

    /// Bytes reserved for this text, which can exceed its length after appends.
    pub fn capacity(&self) -> usize {
        self.header().capacity & !TEXT_GROWABLE
    }
}

impl Clone for SharedText {
    #[inline]
    fn clone(&self) -> Self {
        self.header().count.increment();
        Self(self.0)
    }
}

impl Drop for SharedText {
    #[inline]
    fn drop(&mut self) {
        if !self.header().count.decrement() {
            return;
        }
        let layout = Self::layout(self.capacity());
        // SAFETY: this was the last reference, and the allocation was made with this layout.
        unsafe { std::alloc::dealloc(self.0.as_ptr().cast(), layout) };
    }
}

impl ShareAcrossThreads for SharedText {
    fn share_across_threads(&self) {
        self.header().count.share();
    }
}

impl ShareAcrossThreads for Float64 {
    fn share_across_threads(&self) {}
}

impl ShareAcrossThreads for BigInt {
    fn share_across_threads(&self) {
        if let Some(digits) = &self.digits {
            digits.share_across_threads();
        }
    }
}

impl ShareAcrossThreads for RecordName {
    fn share_across_threads(&self) {
        self.0.share_across_threads();
    }
}

/// A handle holds no counted value: its kind's text is never counted.
impl ShareAcrossThreads for NativeResourceValue {
    fn share_across_threads(&self) {}
}

impl ShareAcrossThreads for SharedJson {
    fn share_across_threads(&self) {
        match self {
            Self::Null | Self::Bool(_) | Self::Number(_) => {}
            Self::String(text) => text.share_across_threads(),
            Self::Array(values) => values.share_across_threads(),
            Self::Object(values) => values.share_across_threads(),
        }
    }
}

impl ShareAcrossThreads for JsonMembers {
    fn share_across_threads(&self) {
        for (key, value) in self.iter() {
            key.share_across_threads();
            value.share_across_threads();
        }
    }
}

impl ShareAcrossThreads for TextMap {
    fn share_across_threads(&self) {
        for (key, value) in self.iter_unordered() {
            key.share_across_threads();
            value.share_across_threads();
        }
    }
}

impl ShareAcrossThreads for Artifact {
    /// Shares the constants and record names that every thread running this artifact reads.
    fn share_across_threads(&self) {
        for function in &self.functions {
            for instruction in &function.code {
                match &instruction.op {
                    Op::Const(value) => value.share_across_threads(),
                    Op::Constant(constant) => constant.value.share_across_threads(),
                    _ => {}
                }
            }
        }
        for record in &self.records {
            record.name.share_across_threads();
        }
    }
}

impl ShareAcrossThreads for Value {
    fn share_across_threads(&self) {
        match self {
            Value::Int(value) => value.share_across_threads(),
            Value::Record(name, fields) => {
                name.share_across_threads();
                fields.share_across_threads();
            }
            Value::Closure(_, captured) => captured.share_across_threads(),
            Value::Bytes(bytes) => bytes.share_across_threads(),
            Value::Text(text) => text.share_across_threads(),
            Value::List(items) => items.share_across_threads(),
            Value::Float64List(items) => items.share_across_threads(),
            Value::Array(array) => array.share_across_threads(),
            Value::Map(items) => items.share_across_threads(),
            Value::SomeOf(value) | Value::OkOf(value) | Value::ErrOf(value) => {
                value.share_across_threads()
            }
            Value::TaskError(error) => error.index.share_across_threads(),
            Value::Json(json) => json.share_across_threads(),
            Value::Float64(_)
            | Value::Bool(_)
            | Value::OptionNone
            | Value::JsonError(_)
            | Value::FileError(_)
            | Value::HttpError(_)
            | Value::Function(_)
            | Value::Task(_)
            | Value::Channel(_)
            | Value::Unit => {}
            Value::NativeResource(resource) => resource.share_across_threads(),
        }
    }
}

impl Default for SharedText {
    fn default() -> Self {
        Self::from("")
    }
}

impl std::ops::Deref for SharedText {
    type Target = str;

    #[inline]
    fn deref(&self) -> &str {
        // SAFETY: the first `len` bytes after the header are initialised and were copied from
        // a `str`, so they are valid UTF-8.
        unsafe {
            std::str::from_utf8_unchecked(std::slice::from_raw_parts(
                self.0.as_ptr().cast::<u8>().add(TEXT_HEADER_BYTES),
                self.header().len,
            ))
        }
    }
}

impl PartialEq for SharedText {
    /// Text read from one constant, or copied from one value, shares its allocation, so equal
    /// pointers settle most comparisons without reading the bytes.
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Self::ptr_eq(self, other) || **self == **other
    }
}

impl Eq for SharedText {}

impl PartialOrd for SharedText {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for SharedText {
    fn cmp(&self, other: &Self) -> Ordering {
        (**self).cmp(&**other)
    }
}

impl std::hash::Hash for SharedText {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl AsRef<str> for SharedText {
    fn as_ref(&self) -> &str {
        self
    }
}

impl std::borrow::Borrow<str> for SharedText {
    fn borrow(&self) -> &str {
        self
    }
}

impl fmt::Debug for SharedText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, formatter)
    }
}

impl fmt::Display for SharedText {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self)
    }
}

impl From<String> for SharedText {
    fn from(text: String) -> Self {
        Self::from(text.as_str())
    }
}

impl From<&str> for SharedText {
    #[inline]
    fn from(text: &str) -> Self {
        Self::with_capacity(text, text.len(), false)
    }
}

impl From<&String> for SharedText {
    fn from(text: &String) -> Self {
        Self::from(text.as_str())
    }
}

impl From<Box<str>> for SharedText {
    fn from(text: Box<str>) -> Self {
        Self::from(&*text)
    }
}

impl From<std::borrow::Cow<'_, str>> for SharedText {
    fn from(text: std::borrow::Cow<'_, str>) -> Self {
        Self::from(&*text)
    }
}

impl PartialEq<str> for SharedText {
    fn eq(&self, other: &str) -> bool {
        &**self == other
    }
}

impl PartialEq<&str> for SharedText {
    fn eq(&self, other: &&str) -> bool {
        &**self == *other
    }
}

/// Immutable JSON nodes with shared child storage. Reading a nested value
/// clones a `Shared` pointer instead of recursively copying the entire subtree.
#[derive(Clone, Debug, PartialEq)]
pub enum SharedJson {
    Null,
    Bool(bool),
    Number(guion_json::Number),
    String(SharedText),
    Array(Shared<Vec<Shared<SharedJson>>>),
    Object(Shared<JsonMembers>),
}

/// The members of a shared JSON object. A key is shared text, so the keys that every object of
/// a stream repeats can be one text each.
pub type JsonMembers = guion_json::Members<SharedText, Shared<SharedJson>>;

/// A [`SharedJson`] written with each object's members in the order they were inserted in.
pub struct SharedJsonInOrder<'a>(pub &'a SharedJson);

impl guion_json::ToJson for SharedJsonInOrder<'_> {
    fn to_json<E: guion_json::Emitter>(&self, out: &mut E) -> guion_json::Result<()> {
        match self.0 {
            SharedJson::Array(values) => {
                out.begin_array();
                for value in values.iter() {
                    out.array_item();
                    SharedJsonInOrder(value.as_ref()).to_json(out)?;
                }
                out.end_array();
                Ok(())
            }
            SharedJson::Object(values) => {
                out.begin_object();
                for (key, value) in values.iter_in_order() {
                    out.object_key(key);
                    SharedJsonInOrder(value.as_ref()).to_json(out)?;
                }
                out.end_object();
                Ok(())
            }
            scalar => guion_json::ToJson::to_json(scalar, out),
        }
    }
}

impl guion_json::ToJson for SharedJson {
    fn to_json<E: guion_json::Emitter>(&self, out: &mut E) -> guion_json::Result<()> {
        match self {
            Self::Null => out.null(),
            Self::Bool(value) => out.boolean(*value),
            Self::Number(value) => out.number_text(value.as_str()),
            Self::String(value) => out.string(value),
            Self::Array(values) => {
                out.begin_array();
                for value in values.iter() {
                    out.array_item();
                    value.as_ref().to_json(out)?;
                }
                out.end_array();
            }
            Self::Object(values) => {
                out.begin_object();
                for (key, value) in values.iter() {
                    out.object_key(key);
                    value.as_ref().to_json(out)?;
                }
                out.end_object();
            }
        }
        Ok(())
    }
}

/// Builds a [`SharedJson`] tree straight from the JSON parser, with no intermediate value.
#[derive(Default)]
pub struct SharedJsonBuilder;

impl guion_json::Builder for SharedJsonBuilder {
    type Value = SharedJson;
    type Array = Vec<Shared<SharedJson>>;
    type Object = JsonMembers;
    type Key = SharedText;

    fn null(&mut self) -> SharedJson {
        SharedJson::Null
    }

    fn boolean(&mut self, value: bool) -> SharedJson {
        SharedJson::Bool(value)
    }

    fn number(&mut self, number: guion_json::Number) -> SharedJson {
        SharedJson::Number(number)
    }

    fn string(&mut self, text: &str) -> SharedJson {
        SharedJson::String(SharedText::from(text))
    }

    fn new_array(&mut self) -> Self::Array {
        Vec::new()
    }

    fn push(&mut self, array: &mut Self::Array, value: SharedJson) {
        array.push(Shared::new(value));
    }

    fn finish_array(&mut self, array: Self::Array) -> SharedJson {
        SharedJson::Array(Shared::new(array))
    }

    fn new_object(&mut self) -> Self::Object {
        guion_json::Members::new()
    }

    fn contains(&self, object: &Self::Object, key: &str) -> bool {
        object.contains_key(key)
    }

    fn key(&mut self, text: &str) -> SharedText {
        SharedText::from(text)
    }

    fn insert(&mut self, object: &mut Self::Object, key: SharedText, value: SharedJson) {
        object.insert(key, Shared::new(value));
    }

    fn finish_object(&mut self, object: Self::Object) -> SharedJson {
        SharedJson::Object(Shared::new(object))
    }
}

impl SharedJson {
    pub fn from_value(value: guion_json::Value) -> Shared<Self> {
        Shared::new(match value {
            guion_json::Value::Null => Self::Null,
            guion_json::Value::Bool(value) => Self::Bool(value),
            guion_json::Value::Number(value) => Self::Number(value),
            guion_json::Value::String(value) => Self::String(SharedText::from(value)),
            guion_json::Value::Array(values) => Self::Array(Shared::new(
                values.into_iter().map(Self::from_value).collect(),
            )),
            guion_json::Value::Object(values) => Self::Object(Shared::new(
                values
                    .into_iter_in_order()
                    .map(|(key, value)| (SharedText::from(key), Self::from_value(value)))
                    .collect(),
            )),
        })
    }

    pub fn to_value(&self) -> guion_json::Value {
        match self {
            Self::Null => guion_json::Value::Null,
            Self::Bool(value) => guion_json::Value::Bool(*value),
            Self::Number(value) => guion_json::Value::Number(value.clone()),
            Self::String(value) => guion_json::Value::String(value.to_string()),
            Self::Array(values) => {
                guion_json::Value::Array(values.iter().map(|value| value.to_value()).collect())
            }
            Self::Object(values) => guion_json::Value::Object(
                values
                    .iter_in_order()
                    .into_iter()
                    .map(|(key, value)| (key.to_string(), value.to_value()))
                    .collect(),
            ),
        }
    }

    pub fn as_array(&self) -> Option<&[Shared<SharedJson>]> {
        match self {
            Self::Array(values) => Some(values),
            _ => None,
        }
    }

    pub fn as_array_mut(&mut self) -> Option<&mut Vec<Shared<SharedJson>>> {
        match self {
            Self::Array(values) => Some(Shared::make_mut(values)),
            _ => None,
        }
    }

    pub fn as_object(&self) -> Option<&JsonMembers> {
        match self {
            Self::Object(values) => Some(values),
            _ => None,
        }
    }

    pub fn as_object_mut(&mut self) -> Option<&mut JsonMembers> {
        match self {
            Self::Object(values) => Some(Shared::make_mut(values)),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<&guion_json::Number> {
        match self {
            Self::Number(value) => Some(value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn is_number(&self) -> bool {
        matches!(self, Self::Number(_))
    }

    pub fn is_boolean(&self) -> bool {
        matches!(self, Self::Bool(_))
    }

    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }
}

impl fmt::Display for SharedJson {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match guion_json::to_string(self) {
            Ok(value) => f.write_str(&value),
            Err(_) => f.write_str("null"),
        }
    }
}

/// A record value's type name: one pointer wide so `Value` stays small, and cheap to clone.
/// The record an `enum` lowers to also carries its variants, so a value of it is shown the way
/// it was written (`Circle(3)`, format 117).
#[derive(Clone)]
pub struct RecordName(Shared<NameData>);

struct NameData {
    text: String,
    /// The variants of an enum, in declaration order, with the number of fields each has;
    /// empty for every other record.
    variants: Box<[(String, usize)]>,
}

impl ShareAcrossThreads for NameData {
    fn share_across_threads(&self) {}
}

impl std::fmt::Debug for RecordName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("RecordName").field(&self.as_str()).finish()
    }
}

/// Names made from a record definition share its allocation, so equal pointers settle most
/// comparisons without reading the text.
impl PartialEq for RecordName {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Self::ptr_eq(self, other) || self.as_str() == other.as_str()
    }
}

impl Eq for RecordName {}

impl PartialOrd for RecordName {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for RecordName {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.as_str().cmp(other.as_str())
    }
}

/// Hashes the text, as equality compares it (equal pointers are equal text).
impl std::hash::Hash for RecordName {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.as_str().hash(state);
    }
}

impl RecordName {
    fn data(text: String, variants: Box<[(String, usize)]>) -> NameData {
        NameData { text, variants }
    }

    /// The name of the record an `enum` lowers to: an Int `tag` field, then the fields of each
    /// variant in turn.
    pub fn of_enum(name: impl Into<String>, variants: Vec<(String, usize)>) -> Self {
        Self(Shared::new(Self::data(name.into(), variants.into())))
    }

    /// The enum's variants and their field counts; empty when the record is not an enum.
    pub fn variants(&self) -> &[(String, usize)] {
        &self.0.variants
    }

    /// The variant `fields` holds and that variant's own values, for a record of an enum.
    pub fn variant_of<'a>(&'a self, fields: &'a [Value]) -> Option<(&'a str, &'a [Value])> {
        let (Value::Int(tag), rest) = fields.split_first()? else {
            return None;
        };
        let tag = usize::try_from(tag.to_i64()?).ok()?;
        let (name, count) = self.variants().get(tag)?;
        let start: usize = self.variants()[..tag].iter().map(|(_, count)| count).sum();
        Some((name, rest.get(start..start.checked_add(*count)?)?))
    }

    /// Whether both names are the same allocation (then they are equal).
    #[inline]
    pub fn ptr_eq(left: &Self, right: &Self) -> bool {
        Shared::ptr_eq(&left.0, &right.0)
    }

    /// A name that is never freed and never counted, for process-wide caches.
    pub fn immortal(name: &str) -> Self {
        Self(Shared::immortal(Self::data(
            name.to_owned(),
            Box::default(),
        )))
    }

    pub fn as_str(&self) -> &str {
        self.0.text.as_str()
    }
}

impl std::ops::Deref for RecordName {
    type Target = str;
    fn deref(&self) -> &str {
        self.as_str()
    }
}

impl std::borrow::Borrow<str> for RecordName {
    fn borrow(&self) -> &str {
        self.as_str()
    }
}

impl From<&str> for RecordName {
    fn from(name: &str) -> Self {
        Self::from(name.to_owned())
    }
}

impl From<String> for RecordName {
    fn from(name: String) -> Self {
        Self(Shared::new(Self::data(name, Box::default())))
    }
}

impl From<RecordName> for String {
    fn from(name: RecordName) -> Self {
        name.as_str().to_owned()
    }
}

impl PartialEq<str> for RecordName {
    fn eq(&self, other: &str) -> bool {
        self.as_str() == other
    }
}

impl PartialEq<&str> for RecordName {
    fn eq(&self, other: &&str) -> bool {
        self.as_str() == *other
    }
}

impl PartialEq<String> for RecordName {
    fn eq(&self, other: &String) -> bool {
        self.as_str() == other.as_str()
    }
}

impl PartialEq<RecordName> for String {
    fn eq(&self, other: &RecordName) -> bool {
        self.as_str() == other.as_str()
    }
}

impl std::fmt::Display for RecordName {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// `Map`'s storage: hashed for lookups, and sorted by key whenever it is observed in order.
#[derive(Clone, Default)]
pub struct TextMap {
    entries: table::Table<(SharedText, Value)>,
}

impl TextMap {
    /// What a map's own header counts for against the allocation budget. It is a fixed
    /// figure so that the budget does not depend on how maps are stored.
    pub const ACCOUNTED_HEADER_BYTES: usize = 24;

    pub fn new() -> Self {
        Self::default()
    }

    /// The hash of a key, valid for every map in this process. SipHash with a random key, as
    /// in Python, so that input data cannot be crafted to collide.
    #[inline]
    pub fn hash_key(key: &str) -> u64 {
        use std::hash::BuildHasher;
        static STATE: std::sync::OnceLock<std::collections::hash_map::RandomState> =
            std::sync::OnceLock::new();
        STATE.get_or_init(Default::default).hash_one(key)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.get_hashed(Self::hash_key(key), key)
    }

    /// `get` for a caller that already has `hash_key(key)`.
    #[inline]
    pub fn get_hashed(&self, hash: u64, key: &str) -> Option<&Value> {
        self.entries
            .find(hash, |entry| &*entry.0 == key)
            .map(|position| &self.entries.get(position).1)
    }

    pub fn get_key_value(&self, key: &str) -> Option<(&SharedText, &Value)> {
        self.entries
            .find(Self::hash_key(key), |entry| &*entry.0 == key)
            .map(|position| {
                let entry = self.entries.get(position);
                (&entry.0, &entry.1)
            })
    }

    #[inline]
    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        self.get_mut_hashed(Self::hash_key(key), key)
    }

    /// `get_mut` for a caller that already has `hash_key(key)`.
    #[inline]
    pub fn get_mut_hashed(&mut self, hash: u64, key: &str) -> Option<&mut Value> {
        let position = self.entries.find(hash, |entry| &*entry.0 == key)?;
        Some(&mut self.entries.get_mut(position).1)
    }

    #[inline]
    pub fn contains_key(&self, key: &str) -> bool {
        self.get(key).is_some()
    }

    /// [`Self::get`] for a key that is a text value, which remembers its hash.
    #[inline]
    pub fn get_text(&self, key: &SharedText) -> Option<&Value> {
        self.get_hashed(key.key_hash(), key)
    }

    /// Where the entry of `key` is, for [`Self::value_at_mut`]: good until the map next changes.
    #[inline]
    pub fn position_of_text(&self, key: &SharedText) -> Option<usize> {
        self.entries.find(key.key_hash(), |entry| *entry.0 == **key)
    }

    /// The value of the entry [`Self::position_of_text`] found.
    #[inline]
    pub fn value_at_mut(&mut self, position: usize) -> &mut Value {
        &mut self.entries.get_mut(position).1
    }

    /// [`Self::get_mut`] for a key that is a text value.
    #[inline]
    pub fn get_text_mut(&mut self, key: &SharedText) -> Option<&mut Value> {
        self.get_mut_hashed(key.key_hash(), key)
    }

    /// [`Self::contains_key`] for a key that is a text value.
    #[inline]
    pub fn contains_text(&self, key: &SharedText) -> bool {
        self.get_text(key).is_some()
    }

    /// Keys are shared, so copying a map or adding a `Text` value as a key copies no key bytes.
    pub fn insert(&mut self, key: impl Into<SharedText>, value: Value) -> Option<Value> {
        let key = key.into();
        let hash = key.key_hash();
        if let Some(existing) = self.get_mut_hashed(hash, &key) {
            return Some(std::mem::replace(existing, value));
        }
        self.entries.insert_unique(hash, (key, value));
        None
    }

    pub fn remove(&mut self, key: &str) -> Option<Value> {
        let position = self
            .entries
            .find(Self::hash_key(key), |entry| &*entry.0 == key)?;
        Some(self.entries.remove_at(position).1)
    }

    /// Entries in key order.
    pub fn iter(&self) -> std::vec::IntoIter<(&SharedText, &Value)> {
        let mut entries: Vec<_> = self.iter_unordered().collect();
        entries.sort_unstable_by_key(|entry| entry.0);
        entries.into_iter()
    }

    /// Keys in key order.
    pub fn keys(&self) -> impl ExactSizeIterator<Item = &SharedText> {
        self.iter().map(|entry| entry.0)
    }

    /// Values in key order.
    pub fn values(&self) -> impl ExactSizeIterator<Item = &Value> {
        self.iter().map(|entry| entry.1)
    }

    /// Entries in no particular order, for work whose result does not depend on it.
    pub fn iter_unordered(&self) -> impl ExactSizeIterator<Item = (&SharedText, &Value)> {
        self.entries.iter().map(|entry| (&entry.0, &entry.1))
    }
}

impl PartialEq for TextMap {
    fn eq(&self, other: &Self) -> bool {
        self.len() == other.len()
            && self
                .iter_unordered()
                .all(|(key, value)| other.get(key) == Some(value))
    }
}

impl std::fmt::Debug for TextMap {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_map().entries(self.iter()).finish()
    }
}

impl FromIterator<(String, Value)> for TextMap {
    fn from_iter<I: IntoIterator<Item = (String, Value)>>(entries: I) -> Self {
        let mut map = Self::new();
        for (key, value) in entries {
            map.insert(key, value);
        }
        map
    }
}

impl<const N: usize> From<[(String, Value); N]> for TextMap {
    fn from(entries: [(String, Value); N]) -> Self {
        entries.into_iter().collect()
    }
}

impl IntoIterator for TextMap {
    type Item = (SharedText, Value);
    type IntoIter = std::vec::IntoIter<(SharedText, Value)>;

    /// Entries in key order.
    fn into_iter(self) -> Self::IntoIter {
        let mut entries: Vec<_> = self.entries.into_iter().collect();
        entries.sort_unstable_by(|left, right| left.0.cmp(&right.0));
        entries.into_iter()
    }
}

impl<'a> IntoIterator for &'a TextMap {
    type Item = (&'a SharedText, &'a Value);
    type IntoIter = std::vec::IntoIter<(&'a SharedText, &'a Value)>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

/// The value inside `Some`, `Ok` or `Err`.
///
/// It is a kind and one word. A value that is one word beside its kind (an `Int` that fits 64
/// bits, a `Float64`, a `Bool`, `Unit`, `None`, a function, and every value that is one counted
/// pointer: `Text`, `Bytes`, a list, a map, an array, JSON, a resource) is that word, so
/// wrapping it allocates nothing. Any other value (a record, a closure, an error value, a wider
/// `Int`) is the word of a box that holds it. Up to five wrappers around such a value are
/// written in the kind too, so `Ok(Some(x))` is still one word.
///
/// What a program is charged for `Some(x)` does not depend on how `x` is held.
pub struct Held {
    /// The payload: the bits of a scalar, or the pointer of a counted value or of the box.
    word: *mut (),
    /// The low `KIND_BITS` bits say what `word` is. Above them, two bits for each wrapper
    /// around that value, the outermost in the lowest two.
    tag: u16,
}

const KIND_BITS: u32 = 5;
const KIND_MASK: u16 = (1 << KIND_BITS) - 1;
/// The most wrappers written in the tag: two bits each above the kind.
const HELD_WRAPPERS: u32 = (u16::BITS - KIND_BITS) / 2;
const WRAP_SOME: u16 = 1;
const WRAP_OK: u16 = 2;
const WRAP_ERR: u16 = 3;

const HELD_UNIT: u16 = 0;
const HELD_NONE: u16 = 1;
const HELD_BOOL: u16 = 2;
const HELD_INT: u16 = 3;
const HELD_FLOAT64: u16 = 4;
const HELD_FUNCTION: u16 = 5;
const HELD_TASK: u16 = 6;
const HELD_CHANNEL: u16 = 7;
/// Kinds from here on own what `word` points at.
const HELD_FIRST_OWNING: u16 = 8;
const HELD_TEXT: u16 = 8;
const HELD_BYTES: u16 = 9;
const HELD_LIST: u16 = 10;
const HELD_FLOAT64_LIST: u16 = 11;
const HELD_ARRAY: u16 = 12;
const HELD_MAP: u16 = 13;
const HELD_JSON: u16 = 14;
const HELD_NATIVE_RESOURCE: u16 = 15;
const HELD_BOXED: u16 = 16;

// SAFETY: a `Held` owns its payload exactly as the `Value` it stands for does, and `Value` is
// `Send` and `Sync`; the raw word only keeps a pointer's provenance.
unsafe impl Send for Held {}
// SAFETY: as above.
unsafe impl Sync for Held {}

/// The word of a counted pointer, which the word then owns.
#[inline(always)]
fn word_of<T>(pointer: T) -> *mut () {
    const { assert!(size_of::<T>() == size_of::<*mut ()>()) };
    let pointer = std::mem::ManuallyDrop::new(pointer);
    // SAFETY: `T` is one of the one-pointer types below (checked to be pointer sized), so
    // its bits are a pointer and reading them as one keeps its provenance.
    unsafe { std::mem::transmute_copy::<T, *mut ()>(&pointer) }
}

/// The counted pointer a word was made from.
///
/// # Safety
/// `word` came from `word_of::<T>`, and the caller owns it or wraps the result in
/// `ManuallyDrop`.
#[inline(always)]
unsafe fn pointer_of<T>(word: *mut ()) -> T {
    const { assert!(size_of::<T>() == size_of::<*mut ()>()) };
    std::mem::transmute_copy::<*mut (), T>(&word)
}

#[inline(always)]
fn word_of_bits(bits: u64) -> *mut () {
    std::ptr::without_provenance_mut(bits as usize)
}

impl Held {
    #[inline(always)]
    fn kind(&self) -> u16 {
        self.tag & KIND_MASK
    }

    /// The wrappers written in the tag, the outermost in the lowest two bits.
    #[inline(always)]
    fn chain(&self) -> u16 {
        self.tag >> KIND_BITS
    }

    #[inline(always)]
    fn bits(&self) -> u64 {
        self.word.addr() as u64
    }

    #[inline]
    pub fn new(value: Value) -> Self {
        let (kind, word) = match value {
            Value::Unit => (HELD_UNIT, word_of_bits(0)),
            Value::OptionNone => (HELD_NONE, word_of_bits(0)),
            Value::Bool(value) => (HELD_BOOL, word_of_bits(u64::from(value))),
            Value::Int(value) => match value.small() {
                Some(small) => (HELD_INT, word_of_bits(small as u64)),
                None => return Self::boxed_value(Value::Int(value)),
            },
            Value::Float64(value) => (HELD_FLOAT64, word_of_bits(value.0)),
            Value::Function(index) => (HELD_FUNCTION, word_of_bits(index as u64)),
            Value::Task(index) => (HELD_TASK, word_of_bits(index as u64)),
            Value::Channel(index) => (HELD_CHANNEL, word_of_bits(index as u64)),
            Value::Text(value) => (HELD_TEXT, word_of(value)),
            Value::Bytes(value) => (HELD_BYTES, word_of(value)),
            Value::List(value) => (HELD_LIST, word_of(value)),
            Value::Float64List(value) => (HELD_FLOAT64_LIST, word_of(value)),
            Value::Array(value) => (HELD_ARRAY, word_of(value)),
            Value::Map(value) => (HELD_MAP, word_of(value)),
            Value::Json(value) => (HELD_JSON, word_of(value)),
            Value::NativeResource(value) => (HELD_NATIVE_RESOURCE, word_of(value)),
            Value::SomeOf(inner) => return Self::wrapping(inner, WRAP_SOME),
            Value::OkOf(inner) => return Self::wrapping(inner, WRAP_OK),
            Value::ErrOf(inner) => return Self::wrapping(inner, WRAP_ERR),
            other => return Self::boxed_value(other),
        };
        Held { word, tag: kind }
    }

    #[inline(never)]
    fn boxed_value(value: Value) -> Self {
        Held {
            word: Box::into_raw(Box::new(value)).cast(),
            tag: HELD_BOXED,
        }
    }

    /// `wrapper(inner)` held: one more wrapper in the tag while there is room for it.
    #[inline]
    fn wrapping(inner: Held, wrapper: u16) -> Self {
        let chain = inner.chain();
        if chain >> (2 * (HELD_WRAPPERS - 1)) != 0 {
            return Self::boxed_value(match wrapper {
                WRAP_SOME => Value::SomeOf(inner),
                WRAP_OK => Value::OkOf(inner),
                _ => Value::ErrOf(inner),
            });
        }
        let inner = std::mem::ManuallyDrop::new(inner);
        Held {
            word: inner.word,
            tag: inner.kind() | (((chain << 2) | wrapper) << KIND_BITS),
        }
    }

    /// The value this word and tag stand for, which then owns what the word owned.
    ///
    /// # Safety
    /// The caller owns the payload of `word` under `tag` and gives it up, or keeps the result
    /// from being dropped.
    #[inline(always)]
    unsafe fn value_of(word: *mut (), tag: u16) -> Value {
        let chain = tag >> KIND_BITS;
        if chain != 0 {
            let inner = Held {
                word,
                tag: (tag & KIND_MASK) | ((chain >> 2) << KIND_BITS),
            };
            return match chain & 3 {
                WRAP_SOME => Value::SomeOf(inner),
                WRAP_OK => Value::OkOf(inner),
                _ => Value::ErrOf(inner),
            };
        }
        let bits = word.addr() as u64;
        match tag {
            HELD_UNIT => Value::Unit,
            HELD_NONE => Value::OptionNone,
            HELD_BOOL => Value::Bool(bits != 0),
            HELD_INT => Value::Int(BigInt::from_i64(bits as i64)),
            HELD_FLOAT64 => Value::Float64(Float64(bits)),
            HELD_FUNCTION => Value::Function(bits as usize),
            HELD_TASK => Value::Task(bits as usize),
            HELD_CHANNEL => Value::Channel(bits as usize),
            HELD_TEXT => Value::Text(pointer_of(word)),
            HELD_BYTES => Value::Bytes(pointer_of(word)),
            HELD_LIST => Value::List(pointer_of(word)),
            HELD_FLOAT64_LIST => Value::Float64List(pointer_of(word)),
            HELD_ARRAY => Value::Array(pointer_of(word)),
            HELD_MAP => Value::Map(pointer_of(word)),
            HELD_JSON => Value::Json(pointer_of(word)),
            HELD_NATIVE_RESOURCE => Value::NativeResource(pointer_of(word)),
            _ => *Box::from_raw(word.cast::<Value>()),
        }
    }

    /// The value, taken out.
    #[inline]
    pub fn into_value(self) -> Value {
        let held = std::mem::ManuallyDrop::new(self);
        // SAFETY: `held` owned the payload and is not dropped.
        unsafe { Self::value_of(held.word, held.tag) }
    }

    /// The value, read in place. No reference count changes: a value held as a counted pointer
    /// is seen through the same pointer, with the count it has.
    #[inline]
    pub fn get(&self) -> HeldRef<'_> {
        if self.tag == HELD_BOXED {
            // SAFETY: a boxed word points at a `Value` this `Held` owns, which lives while
            // `self` is borrowed.
            return HeldRef(HeldRefRepr::Boxed(unsafe { &*self.word.cast::<Value>() }));
        }
        // SAFETY: the value made here aliases the payload without owning it. It is wrapped
        // in `ManuallyDrop`, so nothing is given back, and it is only lent out by shared
        // reference for as long as `self` is borrowed, during which `self` keeps the payload
        // alive. The tag is not `HELD_BOXED` alone, so no box is opened: a boxed value under
        // wrappers comes back as a wrapper around a `Held` of the same box.
        let value = unsafe { Self::value_of(self.word, self.tag) };
        HeldRef(HeldRefRepr::InPlace(
            std::mem::ManuallyDrop::new(value),
            std::marker::PhantomData,
        ))
    }

    /// A copy of the value: a count for a counted value, a deep copy of a boxed one.
    #[inline]
    pub fn to_value(&self) -> Value {
        self.clone().into_value()
    }

    /// How many wrappers are written in the tag, around the value `base` gives.
    #[inline]
    pub fn wrappers(&self) -> usize {
        ((u16::BITS - self.chain().leading_zeros()).div_ceil(2)) as usize
    }

    /// The value inside the wrappers written in the tag: the value itself where there are
    /// none.
    #[inline]
    pub fn base(&self) -> HeldRef<'_> {
        if self.kind() == HELD_BOXED {
            // SAFETY: as in `get`.
            return HeldRef(HeldRefRepr::Boxed(unsafe { &*self.word.cast::<Value>() }));
        }
        // SAFETY: as in `get`; the kind is not boxed.
        let value = unsafe { Self::value_of(self.word, self.kind()) };
        HeldRef(HeldRefRepr::InPlace(
            std::mem::ManuallyDrop::new(value),
            std::marker::PhantomData,
        ))
    }

    /// The value where it is held in a box with no wrapper written in the tag: a record, a
    /// closure, an error value or an integer outside 64 bits.
    #[inline]
    pub fn boxed(&self) -> Option<&Value> {
        if self.tag == HELD_BOXED {
            // SAFETY: as in `get`.
            Some(unsafe { &*self.word.cast::<Value>() })
        } else {
            None
        }
    }

    #[inline]
    pub fn as_json(&self) -> Option<&Shared<SharedJson>> {
        if self.tag == HELD_JSON {
            // SAFETY: under this tag the word is the pointer of a `Shared<SharedJson>`, which
            // has the layout of that pointer, and `self` owns it while borrowed.
            Some(unsafe { &*(&raw const self.word).cast::<Shared<SharedJson>>() })
        } else {
            None
        }
    }

    #[inline]
    pub fn as_text(&self) -> Option<&SharedText> {
        if self.tag == HELD_TEXT {
            // SAFETY: as in `as_json`, for `SharedText`.
            Some(unsafe { &*(&raw const self.word).cast::<SharedText>() })
        } else {
            None
        }
    }

    /// What is held, for the checks that only need to know that much. Wrappers written in
    /// the tag make it `Other`.
    #[inline(always)]
    pub fn class(&self) -> HeldClass<'_> {
        match self.tag {
            HELD_INT => HeldClass::Int(self.bits() as i64),
            HELD_TEXT => {
                // SAFETY: as in `as_json`, for `SharedText`.
                HeldClass::Text(unsafe { &*(&raw const self.word).cast::<SharedText>() })
            }
            HELD_JSON => HeldClass::Json,
            HELD_UNIT | HELD_NONE | HELD_BOOL | HELD_FLOAT64 | HELD_FUNCTION | HELD_TASK
            | HELD_CHANNEL => HeldClass::Scalar,
            _ => HeldClass::Other,
        }
    }

    /// Whether the value inside the wrappers written in the tag is a scalar or shared data
    /// (a text, bytes, a list, an array, a map, JSON): a value whose copy is a count or
    /// nothing at all.
    #[inline(always)]
    pub fn base_is_data(&self) -> bool {
        self.kind() < HELD_NATIVE_RESOURCE
    }

    /// The integer, where it fits 64 bits.
    #[inline]
    pub fn as_small_int(&self) -> Option<i64> {
        (self.tag == HELD_INT).then(|| self.bits() as i64)
    }

    #[inline]
    pub fn as_record(&self) -> Option<(&RecordName, &Shared<Vec<Value>>)> {
        match self.boxed()? {
            Value::Record(name, fields) => Some((name, fields)),
            _ => None,
        }
    }

    /// Changes the value in place.
    pub fn update<R>(&mut self, change: impl FnOnce(&mut Value) -> R) -> R {
        if self.tag == HELD_BOXED {
            // SAFETY: the box is this `Held`'s own, borrowed mutably with it.
            return change(unsafe { &mut *self.word.cast::<Value>() });
        }
        let unit = Held {
            word: word_of_bits(0),
            tag: HELD_UNIT,
        };
        let mut value = std::mem::replace(self, unit).into_value();
        let result = change(&mut value);
        *self = Held::new(value);
        result
    }
}

/// What a [`Held`] holds, as far as [`Held::class`] tells.
pub enum HeldClass<'a> {
    /// `Unit`, `None`, a `Bool`, a `Float64`, a function, a task or a channel.
    Scalar,
    Int(i64),
    Text(&'a SharedText),
    Json,
    /// Anything else, and any value under wrappers written in the tag.
    Other,
}

impl Clone for Held {
    #[inline(always)]
    fn clone(&self) -> Self {
        if self.kind() < HELD_FIRST_OWNING {
            return Held {
                word: self.word,
                tag: self.tag,
            };
        }
        self.clone_owning()
    }
}

impl Held {
    /// `clone` of a value that owns what its word points at.
    fn clone_owning(&self) -> Self {
        let kind = self.kind();
        /// A second owner of the counted value behind `word`.
        ///
        /// # Safety
        /// `word` is the word of a live `T`.
        #[inline(always)]
        unsafe fn counted<T: Clone>(word: *mut ()) -> *mut () {
            let original = std::mem::ManuallyDrop::new(pointer_of::<T>(word));
            word_of(T::clone(&original))
        }
        // SAFETY: each kind names the type its word was made from, and `self` keeps that
        // value alive.
        let word = unsafe {
            match kind {
                HELD_TEXT => counted::<SharedText>(self.word),
                HELD_BYTES => counted::<Shared<Vec<u8>>>(self.word),
                HELD_LIST => counted::<Shared<Vec<Value>>>(self.word),
                HELD_FLOAT64_LIST => counted::<Shared<Vec<Float64>>>(self.word),
                HELD_ARRAY => counted::<Shared<ArrayValue>>(self.word),
                HELD_MAP => counted::<Shared<TextMap>>(self.word),
                HELD_JSON => counted::<Shared<SharedJson>>(self.word),
                HELD_NATIVE_RESOURCE => counted::<Shared<NativeResourceValue>>(self.word),
                _ => Box::into_raw(Box::new(Value::clone(&*self.word.cast::<Value>()))).cast(),
            }
        };
        Held {
            word,
            tag: self.tag,
        }
    }
}

impl Drop for Held {
    #[inline(always)]
    fn drop(&mut self) {
        if self.kind() >= HELD_FIRST_OWNING {
            self.drop_owning();
        }
    }
}

impl Held {
    /// `drop` of a value that owns what its word points at.
    fn drop_owning(&mut self) {
        let kind = self.kind();
        // SAFETY: each kind names the type its word was made from, this `Held` owns it, and
        // it is given up exactly once, here.
        unsafe {
            match kind {
                HELD_TEXT => drop(pointer_of::<SharedText>(self.word)),
                HELD_BYTES => drop(pointer_of::<Shared<Vec<u8>>>(self.word)),
                HELD_LIST => drop(pointer_of::<Shared<Vec<Value>>>(self.word)),
                HELD_FLOAT64_LIST => drop(pointer_of::<Shared<Vec<Float64>>>(self.word)),
                HELD_ARRAY => drop(pointer_of::<Shared<ArrayValue>>(self.word)),
                HELD_MAP => drop(pointer_of::<Shared<TextMap>>(self.word)),
                HELD_JSON => drop(pointer_of::<Shared<SharedJson>>(self.word)),
                HELD_NATIVE_RESOURCE => drop(pointer_of::<Shared<NativeResourceValue>>(self.word)),
                _ => drop(Box::from_raw(self.word.cast::<Value>())),
            }
        }
    }
}

impl std::fmt::Display for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Display::fmt(&*self.get(), f)
    }
}

impl ShareAcrossThreads for Held {
    fn share_across_threads(&self) {
        self.get().share_across_threads()
    }
}

impl From<Value> for Held {
    #[inline]
    fn from(value: Value) -> Self {
        Held::new(value)
    }
}

impl From<Box<Value>> for Held {
    #[inline]
    fn from(value: Box<Value>) -> Self {
        Held::new(*value)
    }
}

impl PartialEq for Held {
    fn eq(&self, other: &Self) -> bool {
        *self.get() == *other.get()
    }
}

impl std::fmt::Debug for Held {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(&*self.get(), f)
    }
}

/// A [`Held`] value lent out as a [`Value`].
pub struct HeldRef<'a>(HeldRefRepr<'a>);

enum HeldRefRepr<'a> {
    Boxed(&'a Value),
    InPlace(
        std::mem::ManuallyDrop<Value>,
        std::marker::PhantomData<&'a Held>,
    ),
}

impl std::ops::Deref for HeldRef<'_> {
    type Target = Value;

    #[inline]
    fn deref(&self) -> &Value {
        match &self.0 {
            HeldRefRepr::Boxed(value) => value,
            HeldRefRepr::InPlace(value, _) => value,
        }
    }
}

#[derive(Clone)]
pub enum Value {
    Int(BigInt),
    Float64(Float64),
    Record(RecordName, Shared<Vec<Value>>),
    Bytes(Shared<Vec<u8>>),
    Bool(bool),
    Text(SharedText),
    List(Shared<Vec<Value>>),
    Float64List(Shared<Vec<Float64>>),
    Array(Shared<ArrayValue>),
    Map(Shared<TextMap>),
    OptionNone,
    /// `Some(value)`. Built with [`Value::OptionSome`].
    SomeOf(Held),
    /// `Ok(value)`. Built with [`Value::ResultOk`].
    OkOf(Held),
    /// `Err(value)`. Built with [`Value::ResultErr`].
    ErrOf(Held),
    TaskError(Box<TaskErrorValue>),
    Json(Shared<SharedJson>),
    JsonError(Box<JsonErrorValue>),
    FileError(Box<FileErrorValue>),
    HttpError(Box<HttpErrorValue>),
    /// Shared, so that a copy of a handle, which every operation on a resource makes, is a
    /// count and not an allocation.
    NativeResource(Shared<NativeResourceValue>),
    Function(usize),
    /// A background task of a `together:` block: its index in the instance's task table (format 76).
    Task(usize),
    /// A channel of a `together:` block: its index in the shared channel table (format 76).
    Channel(usize),
    /// A function value with captured values (artifact format 74): the function index and
    /// the values it was created with, passed before its own arguments.
    Closure(usize, Shared<Vec<Value>>),
    Unit,
}

impl Value {
    /// `Some(value)`. Takes the value itself or a box of it.
    #[allow(non_snake_case)]
    #[inline]
    pub fn OptionSome(value: impl Into<Held>) -> Self {
        Value::SomeOf(value.into())
    }

    /// `Ok(value)`. Takes the value itself or a box of it.
    #[allow(non_snake_case)]
    #[inline]
    pub fn ResultOk(value: impl Into<Held>) -> Self {
        Value::OkOf(value.into())
    }

    /// `Err(value)`. Takes the value itself or a box of it.
    #[allow(non_snake_case)]
    #[inline]
    pub fn ResultErr(value: impl Into<Held>) -> Self {
        Value::ErrOf(value.into())
    }

    /// Build a list, using packed Float64 storage when every element has that type.
    pub fn from_list_items(items: Vec<Value>) -> Self {
        if !items.is_empty() && items.iter().all(|item| matches!(item, Value::Float64(_))) {
            Value::Float64List(Shared::new(
                items
                    .into_iter()
                    .map(|item| match item {
                        Value::Float64(value) => value,
                        _ => unreachable!("the list was checked to contain only Float64 values"),
                    })
                    .collect(),
            ))
        } else {
            Value::List(Shared::new(items))
        }
    }

    pub fn list_len(&self) -> Option<usize> {
        match self {
            Value::List(items) => Some(items.len()),
            Value::Float64List(items) => Some(items.len()),
            _ => None,
        }
    }

    pub fn list_item(&self, index: usize) -> Option<Value> {
        match self {
            Value::List(items) => items.get(index).cloned(),
            Value::Float64List(items) => items.get(index).copied().map(Value::Float64),
            _ => None,
        }
    }
}

/// Written as the variants were named when `Some`, `Ok` and `Err` held a box.
impl std::fmt::Debug for Value {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Value::Int(value) => f.debug_tuple("Int").field(value).finish(),
            Value::Float64(value) => f.debug_tuple("Float64").field(value).finish(),
            Value::Bytes(value) => f.debug_tuple("Bytes").field(value).finish(),
            Value::Bool(value) => f.debug_tuple("Bool").field(value).finish(),
            Value::Text(value) => f.debug_tuple("Text").field(value).finish(),
            Value::List(value) => f.debug_tuple("List").field(value).finish(),
            Value::Float64List(value) => f.debug_tuple("Float64List").field(value).finish(),
            Value::Array(value) => f.debug_tuple("Array").field(value).finish(),
            Value::Map(value) => f.debug_tuple("Map").field(value).finish(),
            Value::TaskError(value) => f.debug_tuple("TaskError").field(value).finish(),
            Value::Json(value) => f.debug_tuple("Json").field(value).finish(),
            Value::JsonError(value) => f.debug_tuple("JsonError").field(value).finish(),
            Value::FileError(value) => f.debug_tuple("FileError").field(value).finish(),
            Value::HttpError(value) => f.debug_tuple("HttpError").field(value).finish(),
            Value::NativeResource(value) => f.debug_tuple("NativeResource").field(value).finish(),
            Value::Function(value) => f.debug_tuple("Function").field(value).finish(),
            Value::Task(value) => f.debug_tuple("Task").field(value).finish(),
            Value::Channel(value) => f.debug_tuple("Channel").field(value).finish(),
            Value::Record(name, fields) => {
                f.debug_tuple("Record").field(name).field(fields).finish()
            }
            Value::Closure(index, captured) => f
                .debug_tuple("Closure")
                .field(index)
                .field(captured)
                .finish(),
            Value::OptionNone => f.write_str("OptionNone"),
            Value::Unit => f.write_str("Unit"),
            Value::SomeOf(value) => f.debug_tuple("OptionSome").field(value).finish(),
            Value::OkOf(value) => f.debug_tuple("ResultOk").field(value).finish(),
            Value::ErrOf(value) => f.debug_tuple("ResultErr").field(value).finish(),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Value::Float64List(left), Value::Float64List(right)) => left == right,
            (Value::Float64List(left), Value::List(right)) => {
                left.len() == right.len()
                    && left.iter().zip(right.iter()).all(
                        |(left, right)| matches!(right, Value::Float64(right) if left == right),
                    )
            }
            (Value::List(left), Value::Float64List(right)) => {
                left.len() == right.len()
                    && left
                        .iter()
                        .zip(right.iter())
                        .all(|(left, right)| matches!(left, Value::Float64(left) if left == right))
            }
            (Value::Int(left), Value::Int(right)) => left == right,
            (Value::Float64(left), Value::Float64(right)) => left == right,
            (Value::Record(left_name, left), Value::Record(right_name, right)) => {
                left_name == right_name && left == right
            }
            (Value::Bytes(left), Value::Bytes(right)) => left == right,
            (Value::Array(left), Value::Array(right)) => left == right,
            (Value::Bool(left), Value::Bool(right)) => left == right,
            (Value::Text(left), Value::Text(right)) => left == right,
            (Value::List(left), Value::List(right)) => left == right,
            (Value::Map(left), Value::Map(right)) => left == right,
            (Value::OptionNone, Value::OptionNone) => true,
            (Value::SomeOf(left), Value::SomeOf(right))
            | (Value::OkOf(left), Value::OkOf(right))
            | (Value::ErrOf(left), Value::ErrOf(right)) => left == right,
            (Value::TaskError(left), Value::TaskError(right)) => left == right,
            (Value::Json(left), Value::Json(right)) => left == right,
            (Value::JsonError(left), Value::JsonError(right)) => left == right,
            (Value::FileError(left), Value::FileError(right)) => left == right,
            (Value::HttpError(left), Value::HttpError(right)) => left == right,
            (Value::NativeResource(left), Value::NativeResource(right)) => left == right,
            (Value::Function(left), Value::Function(right)) => left == right,
            (Value::Task(left), Value::Task(right)) => left == right,
            (Value::Channel(left), Value::Channel(right)) => left == right,
            (Value::Closure(left, left_captured), Value::Closure(right, right_captured)) => {
                left == right && left_captured == right_captured
            }
            (Value::Unit, Value::Unit) => true,
            _ => false,
        }
    }
}

impl Eq for Value {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaskErrorValue {
    pub index: BigInt,
    pub code: String,
    pub message: String,
    pub trace: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JsonErrorValue {
    pub code: String,
    pub message: String,
    pub line: usize,
    pub column: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileErrorValue {
    pub code: String,
    pub message: String,
    pub trace: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpErrorValue {
    pub code: String,
    pub message: String,
    pub trace: Vec<Span>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NativeResourceValue {
    /// The kind's one text (see `kind_text`), so a copy of the handle does not copy the name.
    kind: SharedText,
    owner: u64,
    id: u64,
}

impl NativeResourceValue {
    pub fn new(kind: impl Into<String>, owner: u64, id: u64) -> Self {
        Self {
            kind: Self::kind_text(&kind.into()),
            owner,
            id,
        }
    }

    /// The one text of a kind's name. A program has a handful of kinds, each kept for the rest
    /// of the process and never counted, so handles on any thread share it freely.
    fn kind_text(kind: &str) -> SharedText {
        static KINDS: std::sync::Mutex<Vec<SharedText>> = std::sync::Mutex::new(Vec::new());
        let mut kinds = KINDS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(known) = kinds.iter().find(|known| known.as_ref() as &str == kind) {
            return SharedText::clone(known);
        }
        let made = SharedText::immortal(kind);
        kinds.push(SharedText::clone(&made));
        made
    }
    pub fn kind(&self) -> &str {
        &self.kind
    }
    pub fn parts(&self) -> (&str, u64, u64) {
        (&self.kind, self.owner, self.id)
    }
}

/// Whether a record is a `Set[Int]` or `Set[Text]`: its one field holds the items as keys.
pub fn is_set_name(name: &str) -> bool {
    name.starts_with("Set[")
}

/// Whether a record is a tuple: its name is the types of its items in brackets.
pub fn is_tuple_name(name: &str) -> bool {
    name.starts_with('(')
}

/// The items of the set record `fields` belongs to, in the order `for` gives them.
pub fn set_items<'a>(name: &str, fields: &'a [Value]) -> Vec<&'a str> {
    let Some(Value::Map(items)) = fields.first() else {
        return Vec::new();
    };
    let mut keys: Vec<&str> = items.iter_unordered().map(|(key, _)| &**key).collect();
    if name == "Set[Int]" {
        keys.sort_unstable_by(|left, right| int_text_order(left, right));
    } else {
        keys.sort_unstable();
    }
    keys
}

/// Orders the decimal text of two `Int`s as the numbers they are. The text is as `int_to_text`
/// writes it: no `+` and no leading zeros.
pub fn int_text_order(left: &str, right: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let size = |a: &str, b: &str| a.len().cmp(&b.len()).then_with(|| a.cmp(b));
    match (left.strip_prefix('-'), right.strip_prefix('-')) {
        (Some(left), Some(right)) => size(right, left),
        (Some(_), None) => Ordering::Less,
        (None, Some(_)) => Ordering::Greater,
        (None, None) => size(left, right),
    }
}

impl fmt::Display for Value {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Value::Int(i) => write!(f, "{i}"),
            Value::Float64(value) => write!(f, "{}", value.get()),
            Value::Bytes(value) => write!(f, "Bytes({})", value.len()),
            Value::Array(array) => write!(f, "{array}"),
            Value::Record(name, fields) if is_set_name(name) => {
                f.write_str("{")?;
                for (index, item) in set_items(name, fields).iter().enumerate() {
                    if index != 0 {
                        f.write_str(", ")?;
                    }
                    f.write_str(item)?;
                }
                f.write_str("}")
            }
            Value::Record(name, fields) => {
                let shown = match name.variant_of(fields) {
                    Some((variant, values)) => {
                        f.write_str(variant)?;
                        if values.is_empty() {
                            return Ok(());
                        }
                        values
                    }
                    None => {
                        if !is_tuple_name(name) {
                            write!(f, "{name}")?;
                        }
                        fields.as_slice()
                    }
                };
                f.write_str("(")?;
                for (index, field) in shown.iter().enumerate() {
                    if index != 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{field}")?;
                }
                f.write_str(")")
            }
            Value::Bool(b) => write!(f, "{b}"),
            Value::Text(t) => f.write_str(t),
            Value::List(items) => {
                f.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{item}")?;
                }
                f.write_str("]")
            }
            Value::Float64List(items) => {
                f.write_str("[")?;
                for (i, item) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{}", item.get())?;
                }
                f.write_str("]")
            }
            Value::Map(items) => {
                f.write_str("{")?;
                for (i, (key, value)) in items.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{key:?}: {value}")?;
                }
                f.write_str("}")
            }
            Value::OptionNone => f.write_str("None"),
            Value::SomeOf(value) => write!(f, "Some({value})"),
            Value::OkOf(value) => write!(f, "Ok({value})"),
            Value::ErrOf(value) => write!(f, "Err({value})"),
            Value::TaskError(error) => write!(
                f,
                "TaskError({}, {}, {})",
                error.index, error.code, error.message
            ),
            Value::Json(value) => write!(f, "{value}"),
            Value::JsonError(error) => write!(f, "JsonError({}, {})", error.code, error.message),
            Value::FileError(error) => write!(f, "FileError({}, {})", error.code, error.message),
            Value::HttpError(error) => write!(f, "HttpError({}, {})", error.code, error.message),
            Value::NativeResource(resource) => write!(f, "<{} resource>", resource.kind()),
            Value::Function(index) => write!(f, "<function {index}>"),
            Value::Task(index) => write!(f, "<task {index}>"),
            Value::Channel(index) => write!(f, "<channel {index}>"),
            Value::Closure(index, _) => write!(f, "<function {index}>"),
            Value::Unit => f.write_str("()"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Type {
    Int,
    Float64,
    Record(String),
    Bytes,
    Bool,
    Text,
    List(Box<Type>),
    Map(Box<Type>),
    IntMap(Box<Type>),
    RecordApp(String, Vec<Type>),
    Option(Box<Type>),
    Result(Box<Type>, Box<Type>),
    TaskError,
    Json,
    JsonError,
    FileError,
    HttpError,
    NativeResource(String),
    Array(ElementType),
    Fn(Vec<Type>, Box<Type>),
    Task(Box<Type>),
    Channel(Box<Type>),
    Unit,
}

/// `Type::Fn` is the type of a function value: the parameter types and the result type of a
/// named top-level function (artifact format 66). `Value::Function` is an index into the function
/// table of the artifact that made it, and `Op::MakeFn`, `Op::CallFn` and `Op::HigherOrder` form,
/// call and pass function values. A function value captures nothing.
impl Type {
    /// Whether this type is, or holds, a function value.
    /// This type with every `Map[Int, T]` replaced by `Map[Text, T]`: the two share a runtime
    /// representation, so the verifier checks the erased form.
    pub fn without_int_map(&self) -> Type {
        match self {
            Type::IntMap(item) | Type::Map(item) => Type::Map(Box::new(item.without_int_map())),
            Type::List(item) => Type::List(Box::new(item.without_int_map())),
            Type::Option(item) => Type::Option(Box::new(item.without_int_map())),
            Type::Result(ok, err) => Type::Result(
                Box::new(ok.without_int_map()),
                Box::new(err.without_int_map()),
            ),
            Type::Fn(parameters, result) => Type::Fn(
                parameters.iter().map(Type::without_int_map).collect(),
                Box::new(result.without_int_map()),
            ),
            other => other.clone(),
        }
    }

    /// Whether this type is, or holds, a `Map[Int, T]` (artifact format 75).
    pub fn contains_int_map(&self) -> bool {
        match self {
            Type::IntMap(_) => true,
            Type::List(item) | Type::Map(item) | Type::Option(item) => item.contains_int_map(),
            Type::Result(ok, err) => ok.contains_int_map() || err.contains_int_map(),
            Type::Fn(parameters, result) => {
                parameters.iter().any(Type::contains_int_map) || result.contains_int_map()
            }
            _ => false,
        }
    }

    /// Whether this type is, or holds, a channel.
    pub fn contains_channel(&self) -> bool {
        match self {
            Type::Channel(_) => true,
            Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
                item.contains_channel()
            }
            Type::Result(ok, err) => ok.contains_channel() || err.contains_channel(),
            Type::Fn(parameters, result) => {
                parameters.iter().any(Type::contains_channel) || result.contains_channel()
            }
            _ => false,
        }
    }

    pub fn contains_fn(&self) -> bool {
        match self {
            Type::Fn(_, _) => true,
            Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
                item.contains_fn()
            }
            Type::Result(ok, err) => ok.contains_fn() || err.contains_fn(),
            _ => false,
        }
    }
}

/// The higher-order builtins that take a function value from the stack (`Op::HigherOrder`).
/// Codes are part of artifact format 66.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HigherOrderKind {
    SortBy,
    SortByKey,
    SortByIntKey,
    MergeSortedByIntKey,
    ParallelMap,
    MapList,
    FilterList,
    FoldList,
    AnyList,
    AllList,
    TryMapList,
    /// `try_parallel_map(list, f, Workers(...))` (format 76): workers with per-item results and
    /// deadlines.
    TryParallelMap,
    /// `start(f, argument)` inside a `together:` block (format 76).
    StartTask,
}

impl HigherOrderKind {
    pub const ALL: [HigherOrderKind; 13] = [
        HigherOrderKind::SortBy,
        HigherOrderKind::SortByKey,
        HigherOrderKind::SortByIntKey,
        HigherOrderKind::MergeSortedByIntKey,
        HigherOrderKind::ParallelMap,
        HigherOrderKind::MapList,
        HigherOrderKind::FilterList,
        HigherOrderKind::FoldList,
        HigherOrderKind::AnyList,
        HigherOrderKind::AllList,
        HigherOrderKind::TryMapList,
        HigherOrderKind::TryParallelMap,
        HigherOrderKind::StartTask,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|kind| *kind == self)
            .expect("every kind is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(code as usize).copied()
    }

    pub fn name(self) -> &'static str {
        match self {
            HigherOrderKind::SortBy => "SortBy",
            HigherOrderKind::SortByKey => "SortByKey",
            HigherOrderKind::SortByIntKey => "SortByIntKey",
            HigherOrderKind::MergeSortedByIntKey => "MergeSortedByIntKey",
            HigherOrderKind::ParallelMap => "ParallelMap",
            HigherOrderKind::MapList => "MapList",
            HigherOrderKind::FilterList => "FilterList",
            HigherOrderKind::FoldList => "FoldList",
            HigherOrderKind::AnyList => "AnyList",
            HigherOrderKind::AllList => "AllList",
            HigherOrderKind::TryMapList => "TryMapList",
            HigherOrderKind::TryParallelMap => "TryParallelMap",
            HigherOrderKind::StartTask => "StartTask",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.iter().copied().find(|kind| kind.name() == name)
    }
}

/// Pure list functions behind `Op::List` (artifact format 92). Codes are part of the format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ListFunction {
    /// `list_slice(xs, start, end)`: the half-open range `start..end` as a new list.
    Slice,
    /// `list_concat(a, b)` and `a + b` on two lists.
    Concat,
    /// `list_reverse(xs)`.
    Reverse,
    /// `list_contains(xs, value) -> Bool`, using the equality of `==`.
    Contains,
    /// `list_index_of(xs, value) -> Option[Int]`, the first index.
    IndexOf,
    /// `list_count(xs, value) -> Int`.
    Count,
    /// `list_range(start, end) -> List[Int]`.
    Range,
    /// `list_range_step(start, end, step) -> List[Int]`.
    RangeStep,
    /// `list_sum(xs)` for `List[Int]` and `List[Float64]`.
    Sum,
    /// `list_min(xs) -> Option[T]` for `List[Int]` and `List[Float64]`.
    Min,
    /// `list_max(xs) -> Option[T]` for `List[Int]` and `List[Float64]`.
    Max,
    /// `list_argsort(xs) -> List[Int]`: the stable order `sort` uses, as indices.
    Argsort,
    /// `list_take(xs, indices) -> List[T]`: a gather.
    Take,
    /// `list_sum(xs)` for `List[Float64]`: its own code so an empty list sums to `0.0`.
    SumFloat,
}

impl ListFunction {
    pub const ALL: [ListFunction; 14] = [
        ListFunction::Slice,
        ListFunction::Concat,
        ListFunction::Reverse,
        ListFunction::Contains,
        ListFunction::IndexOf,
        ListFunction::Count,
        ListFunction::Range,
        ListFunction::RangeStep,
        ListFunction::Sum,
        ListFunction::Min,
        ListFunction::Max,
        ListFunction::Argsort,
        ListFunction::Take,
        ListFunction::SumFloat,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every list function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            ListFunction::Slice => "ListSlice",
            ListFunction::Concat => "ListConcat",
            ListFunction::Reverse => "ListReverse",
            ListFunction::Contains => "ListContains",
            ListFunction::IndexOf => "ListIndexOf",
            ListFunction::Count => "ListCount",
            ListFunction::Range => "ListRange",
            ListFunction::RangeStep => "ListRangeStep",
            ListFunction::Sum => "ListSum",
            ListFunction::Min => "ListMin",
            ListFunction::Max => "ListMax",
            ListFunction::Argsort => "ListArgsort",
            ListFunction::Take => "ListTake",
            ListFunction::SumFloat => "ListSumFloat",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// The name of the builtin the function implements, used in error messages.
    pub fn builtin_name(self) -> &'static str {
        match self {
            ListFunction::Slice => "list_slice",
            ListFunction::Concat => "list_concat",
            ListFunction::Reverse => "list_reverse",
            ListFunction::Contains => "list_contains",
            ListFunction::IndexOf => "list_index_of",
            ListFunction::Count => "list_count",
            ListFunction::Range => "list_range",
            ListFunction::RangeStep => "list_range_step",
            ListFunction::Sum => "list_sum",
            ListFunction::Min => "list_min",
            ListFunction::Max => "list_max",
            ListFunction::Argsort => "list_argsort",
            ListFunction::Take => "list_take",
            ListFunction::SumFloat => "list_sum",
        }
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            ListFunction::Slice | ListFunction::RangeStep => 3,
            ListFunction::Concat
            | ListFunction::Contains
            | ListFunction::IndexOf
            | ListFunction::Count
            | ListFunction::Range
            | ListFunction::Take => 2,
            ListFunction::Reverse
            | ListFunction::Sum
            | ListFunction::Min
            | ListFunction::Max
            | ListFunction::Argsort
            | ListFunction::SumFloat => 1,
        }
    }
}

/// Pure `Float64` math functions behind `Op::Math`. Codes are part of artifact format 52.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MathFunction {
    Sin,
    Cos,
    Tan,
    Asin,
    Acos,
    Atan,
    Sinh,
    Cosh,
    Tanh,
    Exp,
    Ln,
    Log10,
    Log2,
    Floor,
    Ceil,
    Round,
    Abs,
    Pow,
    Atan2,
    Hypot,
}

impl MathFunction {
    const ALL: [MathFunction; 20] = [
        MathFunction::Sin,
        MathFunction::Cos,
        MathFunction::Tan,
        MathFunction::Asin,
        MathFunction::Acos,
        MathFunction::Atan,
        MathFunction::Sinh,
        MathFunction::Cosh,
        MathFunction::Tanh,
        MathFunction::Exp,
        MathFunction::Ln,
        MathFunction::Log10,
        MathFunction::Log2,
        MathFunction::Floor,
        MathFunction::Ceil,
        MathFunction::Round,
        MathFunction::Abs,
        MathFunction::Pow,
        MathFunction::Atan2,
        MathFunction::Hypot,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every math function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            MathFunction::Sin => "MathSin",
            MathFunction::Cos => "MathCos",
            MathFunction::Tan => "MathTan",
            MathFunction::Asin => "MathAsin",
            MathFunction::Acos => "MathAcos",
            MathFunction::Atan => "MathAtan",
            MathFunction::Sinh => "MathSinh",
            MathFunction::Cosh => "MathCosh",
            MathFunction::Tanh => "MathTanh",
            MathFunction::Exp => "MathExp",
            MathFunction::Ln => "MathLn",
            MathFunction::Log10 => "MathLog10",
            MathFunction::Log2 => "MathLog2",
            MathFunction::Floor => "MathFloor",
            MathFunction::Ceil => "MathCeil",
            MathFunction::Round => "MathRound",
            MathFunction::Abs => "MathAbs",
            MathFunction::Pow => "MathPow",
            MathFunction::Atan2 => "MathAtan2",
            MathFunction::Hypot => "MathHypot",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of `Float64` operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            MathFunction::Pow | MathFunction::Atan2 | MathFunction::Hypot => 2,
            _ => 1,
        }
    }
}

/// Pure byte, text-encoding, percent-encoding and integer bit functions behind `Op::Codec`. Codes
/// are part of artifact format 53 and append-only (see the format notes for each later addition).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodecFunction {
    Base64Encode,
    Base64UrlEncode,
    Base64Decode,
    Base64UrlDecode,
    HexEncode,
    HexDecode,
    BytesToInts,
    BytesSlice,
    TextFromBytes,
    TextFromBytesLossy,
    PercentEncode,
    PercentDecode,
    /// SHA-1 digest (format 59); needed by the WebSocket handshake, not for new security uses.
    Sha1,
    /// XOR of a byte string with a repeating key (format 59); used for WebSocket masking.
    BytesXor,
    /// SHA-256 digest of a byte string (format 67).
    Sha256,
    /// Bitwise AND of two 64-bit signed integers (format 83).
    IntAnd,
    /// Bitwise OR of two 64-bit signed integers (format 83).
    IntOr,
    /// Bitwise XOR of two 64-bit signed integers (format 83).
    IntXor,
    /// Left shift of a 64-bit signed integer by 0 to 63 bits, without wrapping (format 83).
    IntShiftLeft,
    /// Arithmetic right shift of a 64-bit signed integer by 0 to 63 bits (format 83).
    IntShiftRight,
    /// The byte at an index of a byte string, as an `Int` 0 to 255 (`data[i]`, format 89).
    BytesAt,
    /// Index of the first match of a byte string at or after a start, or -1 (format 109).
    BytesFind,
    /// Index of the last match of a byte string that ends at or before an end, or -1 (format 109).
    BytesFindLast,
    /// Index of the first byte at or after a start that is in a set of bytes, or -1 (format 109).
    BytesFindAny,
    /// Number of non-overlapping matches of a byte string (format 109).
    BytesCount,
    /// Bitwise complement, `-v - 1` (code 25, format 111).
    IntNot,
    /// Bits of the magnitude: 0 for 0 (code 26, format 111).
    IntBitLength,
    /// Set bits of the magnitude (code 27, format 111).
    IntBitCount,
    /// The value modulo 2^bits, as a non-negative integer (code 28, format 111).
    IntToUnsigned,
    /// The value modulo 2^bits read as a signed `bits`-bit integer (code 29, format 111).
    IntToSigned,
    /// Logical right shift within a width: the value modulo 2^bits shifted right (code 30, format 111).
    IntShiftRightLogical,
    /// Rotate left within a width (code 31, format 111).
    IntRotateLeft,
    /// Rotate right within a width (code 32, format 111).
    IntRotateRight,
}

impl CodecFunction {
    /// Whether this is one of the integer bit operations (`int_and` to `int_rotate_right`), which
    /// take and give `Int` only and have a machine-word fast path.
    pub fn is_integer_bit_operation(self) -> bool {
        matches!(
            self,
            CodecFunction::IntAnd
                | CodecFunction::IntOr
                | CodecFunction::IntXor
                | CodecFunction::IntShiftLeft
                | CodecFunction::IntShiftRight
                | CodecFunction::IntNot
                | CodecFunction::IntBitLength
                | CodecFunction::IntBitCount
                | CodecFunction::IntToUnsigned
                | CodecFunction::IntToSigned
                | CodecFunction::IntShiftRightLogical
                | CodecFunction::IntRotateLeft
                | CodecFunction::IntRotateRight
        )
    }

    /// The first format with `bytes_find`, `bytes_find_last`, `bytes_find_any` and `bytes_count`.
    pub const BYTES_SEARCH_FIRST_FORMAT: u32 = 109;
    /// The first format with arbitrary-width bit operations and `int_not`, `int_bit_length`,
    /// `int_bit_count`, `int_to_unsigned`, `int_to_signed`, `int_shift_right_logical`,
    /// `int_rotate_left` and `int_rotate_right`.
    pub const WIDE_BITS_FIRST_FORMAT: u32 = 111;
    /// The largest shift count and bit width the bit operations accept.
    pub const MAX_BIT_WIDTH: usize = 65536;

    const ALL: [CodecFunction; 33] = [
        CodecFunction::Base64Encode,
        CodecFunction::Base64UrlEncode,
        CodecFunction::Base64Decode,
        CodecFunction::Base64UrlDecode,
        CodecFunction::HexEncode,
        CodecFunction::HexDecode,
        CodecFunction::BytesToInts,
        CodecFunction::BytesSlice,
        CodecFunction::TextFromBytes,
        CodecFunction::TextFromBytesLossy,
        CodecFunction::PercentEncode,
        CodecFunction::PercentDecode,
        CodecFunction::Sha1,
        CodecFunction::BytesXor,
        CodecFunction::Sha256,
        CodecFunction::IntAnd,
        CodecFunction::IntOr,
        CodecFunction::IntXor,
        CodecFunction::IntShiftLeft,
        CodecFunction::IntShiftRight,
        CodecFunction::BytesAt,
        CodecFunction::BytesFind,
        CodecFunction::BytesFindLast,
        CodecFunction::BytesFindAny,
        CodecFunction::BytesCount,
        CodecFunction::IntNot,
        CodecFunction::IntBitLength,
        CodecFunction::IntBitCount,
        CodecFunction::IntToUnsigned,
        CodecFunction::IntToSigned,
        CodecFunction::IntShiftRightLogical,
        CodecFunction::IntRotateLeft,
        CodecFunction::IntRotateRight,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every codec function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            CodecFunction::Base64Encode => "CodecBase64Encode",
            CodecFunction::Base64UrlEncode => "CodecBase64UrlEncode",
            CodecFunction::Base64Decode => "CodecBase64Decode",
            CodecFunction::Base64UrlDecode => "CodecBase64UrlDecode",
            CodecFunction::HexEncode => "CodecHexEncode",
            CodecFunction::HexDecode => "CodecHexDecode",
            CodecFunction::BytesToInts => "CodecBytesToInts",
            CodecFunction::BytesSlice => "CodecBytesSlice",
            CodecFunction::TextFromBytes => "CodecTextFromBytes",
            CodecFunction::TextFromBytesLossy => "CodecTextFromBytesLossy",
            CodecFunction::PercentEncode => "CodecPercentEncode",
            CodecFunction::PercentDecode => "CodecPercentDecode",
            CodecFunction::Sha1 => "CodecSha1",
            CodecFunction::BytesXor => "CodecBytesXor",
            CodecFunction::Sha256 => "CodecSha256",
            CodecFunction::IntAnd => "CodecIntAnd",
            CodecFunction::IntOr => "CodecIntOr",
            CodecFunction::IntXor => "CodecIntXor",
            CodecFunction::IntShiftLeft => "CodecIntShiftLeft",
            CodecFunction::IntShiftRight => "CodecIntShiftRight",
            CodecFunction::BytesAt => "CodecBytesAt",
            CodecFunction::BytesFind => "CodecBytesFind",
            CodecFunction::BytesFindLast => "CodecBytesFindLast",
            CodecFunction::BytesFindAny => "CodecBytesFindAny",
            CodecFunction::BytesCount => "CodecBytesCount",
            CodecFunction::IntNot => "CodecIntNot",
            CodecFunction::IntBitLength => "CodecIntBitLength",
            CodecFunction::IntBitCount => "CodecIntBitCount",
            CodecFunction::IntToUnsigned => "CodecIntToUnsigned",
            CodecFunction::IntToSigned => "CodecIntToSigned",
            CodecFunction::IntShiftRightLogical => "CodecIntShiftRightLogical",
            CodecFunction::IntRotateLeft => "CodecIntRotateLeft",
            CodecFunction::IntRotateRight => "CodecIntRotateRight",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            CodecFunction::BytesSlice
            | CodecFunction::BytesFind
            | CodecFunction::BytesFindLast
            | CodecFunction::BytesFindAny
            | CodecFunction::IntShiftRightLogical
            | CodecFunction::IntRotateLeft
            | CodecFunction::IntRotateRight => 3,
            CodecFunction::BytesXor
            | CodecFunction::IntAnd
            | CodecFunction::IntOr
            | CodecFunction::IntXor
            | CodecFunction::IntShiftLeft
            | CodecFunction::IntShiftRight
            | CodecFunction::BytesAt
            | CodecFunction::BytesCount
            | CodecFunction::IntToUnsigned
            | CodecFunction::IntToSigned => 2,
            _ => 1,
        }
    }
}

/// Pure cryptographic functions behind `Op::Crypto`, implemented in the `guion-crypto` crate.
/// Codes are part of artifact formats 78 to 110 (see `first_format`) and append-only: a later release adds codes after the
/// last one and never renumbers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CryptoFunction {
    /// SHA-512 digest of a byte string (code 0).
    Sha512,
    /// SHA3-512 digest of a byte string (code 1).
    Sha3_512,
    /// RSA signature verification over modulus, exponent, message, signature and scheme name
    /// (code 2, format 79).
    RsaVerify,
    /// ECDSA P-256 signature verification over SEC1 key, message and raw r||s (code 3, format 79).
    EcdsaP256Verify,
    /// The RSA modulus and exponent of a DER X.509 certificate (code 4, format 79).
    X509RsaPublicKey,
    /// BLS12-381 min-signature verification over compressed G2 public key, message, compressed
    /// G1 signature and domain separation tag (code 5, format 80).
    Bls12381VerifyG1,
    /// drand timelock encryption to a round, armored age, with the randomness as an argument
    /// (code 6, format 81).
    TlockEncrypt,
    /// Decryption of armored tlock age with the round signature (code 7, format 81).
    TlockDecrypt,
    /// The round named by an armored tlock file's stanza (code 8, format 81).
    TlockRound,
    /// DAG-CBOR encoding of a `Json` value (code 9, format 82).
    DagCborEncode,
    /// The chain hash named by an armored tlock file's stanza (code 10, format 84).
    TlockChainHash,
    /// Whether an X.509 certificate was signed by the key of an issuer certificate (code 11,
    /// format 84).
    X509VerifyIssuedBy,
    /// The DNS names of an X.509 certificate: SubjectAltName dNSName entries, or the subject CN
    /// when there is no SubjectAltName extension (code 12, format 85).
    X509DnsNames,
    /// The `[notBefore, notAfter]` of an X.509 certificate as Unix seconds (code 13, format 85).
    X509Validity,
    /// The 32-byte Ed25519 public key for a 32-byte seed (code 14, format 86).
    Ed25519PublicKey,
    /// The deterministic 64-byte Ed25519 signature of a message under a seed (code 15, format 86).
    Ed25519Sign,
    /// Strict Ed25519 verification (code 16, format 86).
    Ed25519Verify,
    /// An RFC 3161 `TimeStampReq` for a SHA-512 digest and an optional nonce (code 17, format 87).
    TsaRequest,
    /// The `timeStampToken` of an RFC 3161 `TimeStampResp` (code 18, format 87).
    TsaResponseToken,
    /// Verification of an RFC 3161 token against a digest and a pinned TSA certificate (code 19, format 87).
    TsaVerify,
    /// The certificates embedded in an RFC 3161 token (code 20, format 87).
    TsaCertificates,
    /// XChaCha20-Poly1305 sealing over key, nonce, plaintext and associated data, the nonce an
    /// operand so the instruction stays pure (code 21, format 107).
    Seal,
    /// Opening of a sealed value under key and associated data (code 22, format 107).
    Open,
    /// Strict DAG-CBOR decoding into a `Json` value (code 23, format 107).
    DagCborDecode,
    /// The 32-byte X25519 public key for a 32-byte seed, RFC 7748 (code 24, format 110).
    X25519PublicKey,
    /// The 32-byte X25519 shared secret of a seed and a public key; an all-zero result is refused
    /// (code 25, format 110).
    X25519,
    /// HKDF-SHA-256 over key material, salt, info and a length of 1 to 8160, RFC 5869 (code 26,
    /// format 110).
    HkdfSha256,
    /// Argon2id version 0x13 over passphrase, salt, memory, passes, lanes and length, RFC 9106
    /// (code 27, format 110).
    Argon2id,
}

impl CryptoFunction {
    const ALL: [CryptoFunction; 28] = [
        CryptoFunction::Sha512,
        CryptoFunction::Sha3_512,
        CryptoFunction::RsaVerify,
        CryptoFunction::EcdsaP256Verify,
        CryptoFunction::X509RsaPublicKey,
        CryptoFunction::Bls12381VerifyG1,
        CryptoFunction::TlockEncrypt,
        CryptoFunction::TlockDecrypt,
        CryptoFunction::TlockRound,
        CryptoFunction::DagCborEncode,
        CryptoFunction::TlockChainHash,
        CryptoFunction::X509VerifyIssuedBy,
        CryptoFunction::X509DnsNames,
        CryptoFunction::X509Validity,
        CryptoFunction::Ed25519PublicKey,
        CryptoFunction::Ed25519Sign,
        CryptoFunction::Ed25519Verify,
        CryptoFunction::TsaRequest,
        CryptoFunction::TsaResponseToken,
        CryptoFunction::TsaVerify,
        CryptoFunction::TsaCertificates,
        CryptoFunction::Seal,
        CryptoFunction::Open,
        CryptoFunction::DagCborDecode,
        CryptoFunction::X25519PublicKey,
        CryptoFunction::X25519,
        CryptoFunction::HkdfSha256,
        CryptoFunction::Argon2id,
    ];

    /// The first artifact format with X25519, HKDF and Argon2id.
    pub const SYNC_FIRST_FORMAT: u32 = 110;

    /// The first artifact format that may carry this function; older formats reject it.
    pub fn first_format(self) -> u32 {
        match self {
            CryptoFunction::Sha512 | CryptoFunction::Sha3_512 => 78,
            CryptoFunction::RsaVerify
            | CryptoFunction::EcdsaP256Verify
            | CryptoFunction::X509RsaPublicKey => 79,
            CryptoFunction::Bls12381VerifyG1 => 80,
            CryptoFunction::TlockEncrypt
            | CryptoFunction::TlockDecrypt
            | CryptoFunction::TlockRound => 81,
            CryptoFunction::DagCborEncode => 82,
            CryptoFunction::TlockChainHash | CryptoFunction::X509VerifyIssuedBy => 84,
            CryptoFunction::X509DnsNames | CryptoFunction::X509Validity => 85,
            CryptoFunction::Ed25519PublicKey
            | CryptoFunction::Ed25519Sign
            | CryptoFunction::Ed25519Verify => 86,
            CryptoFunction::TsaRequest
            | CryptoFunction::TsaResponseToken
            | CryptoFunction::TsaVerify
            | CryptoFunction::TsaCertificates => 87,
            CryptoFunction::Seal | CryptoFunction::Open | CryptoFunction::DagCborDecode => 107,
            CryptoFunction::X25519PublicKey
            | CryptoFunction::X25519
            | CryptoFunction::HkdfSha256
            | CryptoFunction::Argon2id => Self::SYNC_FIRST_FORMAT,
        }
    }

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every crypto function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            CryptoFunction::Sha512 => "CryptoSha512",
            CryptoFunction::Sha3_512 => "CryptoSha3_512",
            CryptoFunction::RsaVerify => "CryptoRsaVerify",
            CryptoFunction::EcdsaP256Verify => "CryptoEcdsaP256Verify",
            CryptoFunction::X509RsaPublicKey => "CryptoX509RsaPublicKey",
            CryptoFunction::Bls12381VerifyG1 => "CryptoBls12381VerifyG1",
            CryptoFunction::TlockEncrypt => "CryptoTlockEncrypt",
            CryptoFunction::TlockDecrypt => "CryptoTlockDecrypt",
            CryptoFunction::TlockRound => "CryptoTlockRound",
            CryptoFunction::DagCborEncode => "CryptoDagCborEncode",
            CryptoFunction::TlockChainHash => "CryptoTlockChainHash",
            CryptoFunction::X509VerifyIssuedBy => "CryptoX509VerifyIssuedBy",
            CryptoFunction::X509DnsNames => "CryptoX509DnsNames",
            CryptoFunction::X509Validity => "CryptoX509Validity",
            CryptoFunction::Ed25519PublicKey => "CryptoEd25519PublicKey",
            CryptoFunction::Ed25519Sign => "CryptoEd25519Sign",
            CryptoFunction::Ed25519Verify => "CryptoEd25519Verify",
            CryptoFunction::TsaRequest => "CryptoTsaRequest",
            CryptoFunction::TsaResponseToken => "CryptoTsaResponseToken",
            CryptoFunction::TsaVerify => "CryptoTsaVerify",
            CryptoFunction::TsaCertificates => "CryptoTsaCertificates",
            CryptoFunction::Seal => "CryptoSeal",
            CryptoFunction::Open => "CryptoOpen",
            CryptoFunction::DagCborDecode => "CryptoDagCborDecode",
            CryptoFunction::X25519PublicKey => "CryptoX25519PublicKey",
            CryptoFunction::X25519 => "CryptoX25519",
            CryptoFunction::HkdfSha256 => "CryptoHkdfSha256",
            CryptoFunction::Argon2id => "CryptoArgon2id",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            CryptoFunction::Sha512
            | CryptoFunction::Sha3_512
            | CryptoFunction::X509RsaPublicKey => 1,
            CryptoFunction::EcdsaP256Verify => 3,
            CryptoFunction::RsaVerify => 5,
            CryptoFunction::Bls12381VerifyG1 => 4,
            CryptoFunction::TlockEncrypt => 5,
            CryptoFunction::TlockDecrypt => 2,
            CryptoFunction::TlockRound => 1,
            CryptoFunction::DagCborEncode => 1,
            CryptoFunction::TlockChainHash => 1,
            CryptoFunction::X509VerifyIssuedBy => 2,
            CryptoFunction::X509DnsNames | CryptoFunction::X509Validity => 1,
            CryptoFunction::Ed25519PublicKey => 1,
            CryptoFunction::Ed25519Sign => 2,
            CryptoFunction::Ed25519Verify => 3,
            CryptoFunction::TsaRequest => 2,
            CryptoFunction::TsaResponseToken | CryptoFunction::TsaCertificates => 1,
            CryptoFunction::TsaVerify => 4,
            CryptoFunction::Seal => 4,
            CryptoFunction::Open => 3,
            CryptoFunction::DagCborDecode => 1,
            CryptoFunction::X25519PublicKey => 1,
            CryptoFunction::X25519 => 2,
            CryptoFunction::HkdfSha256 => 4,
            CryptoFunction::Argon2id => 6,
        }
    }
}

/// Filesystem operations behind `Op::Fs`. Every path is checked against the host's file grants.
/// Codes are part of artifact format 54.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FsFunction {
    Exists,
    Kind,
    Size,
    ModifiedMs,
    ListDir,
    MakeDir,
    Remove,
    RemoveAll,
    Rename,
    Copy,
    TempDir,
    TempFile,
    /// Streamed SHA-256 digest of a file (format 67); needs the file-read grant.
    Sha256,
    /// Streamed gzip compression of one file into another (format 71).
    GzipCompressFile,
    /// Streamed gzip decompression of one file into another, bounded by the runtime ceiling
    /// (format 71).
    GzipDecompressFile,
    /// Writes a directory's contents as a tar archive, gzip-compressed for `.tar.gz` and `.tgz`
    /// names (format 71).
    TarWrite,
    /// Extracts a tar archive under the file-confinement rules (format 71).
    TarRead,
    /// Lists the entry names of a tar archive (format 71).
    TarList,
    /// Reads a bounded byte range of a file (format 73); needs the file-read grant.
    ReadRange,
    /// Checks that a relative path stays inside a root after symlink resolution (format 73).
    ConfinedPath,
    /// Sets the permission bits of a file or directory from octal text, following symlinks
    /// (format 90); needs the file-write grant.
    SetMode,
    /// Reads the permission bits of a file or directory as octal text, following symlinks
    /// (format 90); needs the file-read grant.
    Mode,
    /// Allocated disk bytes (`st_blocks * 512`) of every entry under a path, directories and links
    /// included, links not followed (format 91); needs the file-read grant.
    DiskUsage,
    /// Bytes available to the program on the filesystem holding a path (format 91); needs the
    /// file-read grant.
    FreeSpace,
    /// Whether a path is itself a symbolic link (format 91); needs the file-read grant.
    IsLink,
    /// Creates a symbolic link holding the given target text as is (format 91); needs the
    /// file-write grant.
    MakeLink,
    /// Streamed zstd compression of one file into another at a level given as decimal text
    /// (format 97); needs the file-read and file-write grants.
    ZstdCompressFile,
    /// Streamed zstd decompression of one file into another, bounded by the runtime ceiling
    /// (format 97).
    ZstdDecompressFile,
    /// Streamed Brotli compression of one file into another at a quality given as decimal
    /// text (format 98); needs the file-read and file-write grants.
    BrotliCompressFile,
    /// Streamed Brotli decompression of one file into another, bounded by the runtime ceiling
    /// (format 98).
    BrotliDecompressFile,
    /// Streamed gzip compression of one file into another at a level given as decimal text
    /// (format 99); needs the file-read and file-write grants.
    GzipCompressFileLevel,
    /// A tar archive of a directory written compressed with gzip, zstd or Brotli, or plain
    /// (format 99); operands directory, archive, compression name, level as decimal text.
    TarWriteCompressed,
    /// A tar archive extracted, undoing the named compression (format 99).
    TarReadCompressed,
    /// A tar archive's entry names, undoing the named compression (format 99).
    TarListCompressed,
    /// A zip archive's entries as flat text fields (format 99).
    ZipList,
    /// One zip entry's bytes (format 99).
    ZipReadEntry,
    /// A zip archive extracted into a directory (format 99).
    ZipExtract,
    /// A directory written as a zip archive at a level (format 99).
    ZipWrite,
    /// Streamed bzip2 compression of one file into another at a block size given as decimal text
    /// (format 100).
    Bzip2CompressFile,
    /// Streamed bzip2 decompression of one file into another, bounded by the runtime ceiling
    /// (format 100).
    Bzip2DecompressFile,
    /// Streamed `.xz` compression of one file into another at a preset given as text such as
    /// `6` or `6e` (format 100).
    XzCompressFile,
    /// Streamed `.xz` decompression of one file into another (format 100).
    XzDecompressFile,
    /// `.lzma` compression of one file into another at a preset given as text (format 100).
    LzmaAloneCompressFile,
    /// `.lzma` decompression of one file into another (format 100).
    LzmaAloneDecompressFile,
    /// Raw LZMA compression of one file into another through a filter chain given as text
    /// (format 100).
    LzmaRawCompressFile,
    /// Raw LZMA decompression of one file into another through a filter chain given as text
    /// (format 100).
    LzmaRawDecompressFile,
    /// `zip_write` with the entry method (`deflate`, `bzip2` or `lzma`) named (format 100):
    /// directory, archive, method, level, comment.
    ZipWriteMethod,
}

impl FsFunction {
    const ALL: [FsFunction; 47] = [
        FsFunction::Exists,
        FsFunction::Kind,
        FsFunction::Size,
        FsFunction::ModifiedMs,
        FsFunction::ListDir,
        FsFunction::MakeDir,
        FsFunction::Remove,
        FsFunction::RemoveAll,
        FsFunction::Rename,
        FsFunction::Copy,
        FsFunction::TempDir,
        FsFunction::TempFile,
        FsFunction::Sha256,
        FsFunction::GzipCompressFile,
        FsFunction::GzipDecompressFile,
        FsFunction::TarWrite,
        FsFunction::TarRead,
        FsFunction::TarList,
        FsFunction::ReadRange,
        FsFunction::ConfinedPath,
        FsFunction::SetMode,
        FsFunction::Mode,
        FsFunction::DiskUsage,
        FsFunction::FreeSpace,
        FsFunction::IsLink,
        FsFunction::MakeLink,
        FsFunction::ZstdCompressFile,
        FsFunction::ZstdDecompressFile,
        FsFunction::BrotliCompressFile,
        FsFunction::BrotliDecompressFile,
        FsFunction::GzipCompressFileLevel,
        FsFunction::TarWriteCompressed,
        FsFunction::TarReadCompressed,
        FsFunction::TarListCompressed,
        FsFunction::ZipList,
        FsFunction::ZipReadEntry,
        FsFunction::ZipExtract,
        FsFunction::ZipWrite,
        FsFunction::Bzip2CompressFile,
        FsFunction::Bzip2DecompressFile,
        FsFunction::XzCompressFile,
        FsFunction::XzDecompressFile,
        FsFunction::LzmaAloneCompressFile,
        FsFunction::LzmaAloneDecompressFile,
        FsFunction::LzmaRawCompressFile,
        FsFunction::LzmaRawDecompressFile,
        FsFunction::ZipWriteMethod,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every filesystem function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            FsFunction::Exists => "FsOpExists",
            FsFunction::Kind => "FsOpKind",
            FsFunction::Size => "FsOpSize",
            FsFunction::ModifiedMs => "FsOpModifiedMs",
            FsFunction::ListDir => "FsOpListDir",
            FsFunction::MakeDir => "FsOpMakeDir",
            FsFunction::Remove => "FsOpRemove",
            FsFunction::RemoveAll => "FsOpRemoveAll",
            FsFunction::Rename => "FsOpRename",
            FsFunction::Copy => "FsOpCopy",
            FsFunction::TempDir => "FsOpTempDir",
            FsFunction::TempFile => "FsOpTempFile",
            FsFunction::Sha256 => "FsOpSha256",
            FsFunction::GzipCompressFile => "FsOpGzipCompressFile",
            FsFunction::GzipDecompressFile => "FsOpGzipDecompressFile",
            FsFunction::TarWrite => "FsOpTarWrite",
            FsFunction::TarRead => "FsOpTarRead",
            FsFunction::TarList => "FsOpTarList",
            FsFunction::ReadRange => "FsOpReadRange",
            FsFunction::ConfinedPath => "FsOpConfinedPath",
            FsFunction::SetMode => "FsOpSetMode",
            FsFunction::Mode => "FsOpMode",
            FsFunction::DiskUsage => "FsOpDiskUsage",
            FsFunction::FreeSpace => "FsOpFreeSpace",
            FsFunction::IsLink => "FsOpIsLink",
            FsFunction::MakeLink => "FsOpMakeLink",
            FsFunction::ZstdCompressFile => "FsOpZstdCompressFile",
            FsFunction::ZstdDecompressFile => "FsOpZstdDecompressFile",
            FsFunction::BrotliCompressFile => "FsOpBrotliCompressFile",
            FsFunction::BrotliDecompressFile => "FsOpBrotliDecompressFile",
            FsFunction::GzipCompressFileLevel => "FsOpGzipCompressFileLevel",
            FsFunction::TarWriteCompressed => "FsOpTarWriteCompressed",
            FsFunction::TarReadCompressed => "FsOpTarReadCompressed",
            FsFunction::TarListCompressed => "FsOpTarListCompressed",
            FsFunction::ZipList => "FsOpZipList",
            FsFunction::ZipReadEntry => "FsOpZipReadEntry",
            FsFunction::ZipExtract => "FsOpZipExtract",
            FsFunction::ZipWrite => "FsOpZipWrite",
            FsFunction::Bzip2CompressFile => "FsOpBzip2CompressFile",
            FsFunction::Bzip2DecompressFile => "FsOpBzip2DecompressFile",
            FsFunction::XzCompressFile => "FsOpXzCompressFile",
            FsFunction::XzDecompressFile => "FsOpXzDecompressFile",
            FsFunction::LzmaAloneCompressFile => "FsOpLzmaAloneCompressFile",
            FsFunction::LzmaAloneDecompressFile => "FsOpLzmaAloneDecompressFile",
            FsFunction::LzmaRawCompressFile => "FsOpLzmaRawCompressFile",
            FsFunction::LzmaRawDecompressFile => "FsOpLzmaRawDecompressFile",
            FsFunction::ZipWriteMethod => "FsOpZipWriteMethod",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of `Text` operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            FsFunction::Rename
            | FsFunction::Copy
            | FsFunction::GzipCompressFile
            | FsFunction::GzipDecompressFile
            | FsFunction::TarWrite
            | FsFunction::TarRead
            | FsFunction::ConfinedPath
            | FsFunction::SetMode
            | FsFunction::MakeLink
            | FsFunction::ZstdDecompressFile
            | FsFunction::BrotliDecompressFile
            | FsFunction::TarListCompressed
            | FsFunction::Bzip2DecompressFile
            | FsFunction::XzDecompressFile
            | FsFunction::LzmaAloneDecompressFile
            | FsFunction::ZipList => 2,
            FsFunction::ReadRange
            | FsFunction::ZstdCompressFile
            | FsFunction::BrotliCompressFile
            | FsFunction::GzipCompressFileLevel
            | FsFunction::TarReadCompressed
            | FsFunction::Bzip2CompressFile
            | FsFunction::XzCompressFile
            | FsFunction::LzmaAloneCompressFile
            | FsFunction::LzmaRawCompressFile
            | FsFunction::LzmaRawDecompressFile
            | FsFunction::ZipExtract => 3,
            FsFunction::TarWriteCompressed | FsFunction::ZipReadEntry | FsFunction::ZipWrite => 4,
            FsFunction::ZipWriteMethod => 5,
            _ => 1,
        }
    }

    /// Whether the function needs the host's file-write grant (otherwise file-read).
    pub fn writes(self) -> bool {
        !matches!(
            self,
            FsFunction::Exists
                | FsFunction::Kind
                | FsFunction::Size
                | FsFunction::ModifiedMs
                | FsFunction::ListDir
                | FsFunction::Sha256
                | FsFunction::TarList
                | FsFunction::TarListCompressed
                | FsFunction::ZipList
                | FsFunction::ZipReadEntry
                | FsFunction::ReadRange
                | FsFunction::ConfinedPath
                | FsFunction::Mode
                | FsFunction::DiskUsage
                | FsFunction::FreeSpace
                | FsFunction::IsLink
        )
    }

    /// Whether the function also reads files, in addition to the grant `writes` reports.
    pub fn also_reads(self) -> bool {
        matches!(
            self,
            FsFunction::GzipCompressFile
                | FsFunction::GzipDecompressFile
                | FsFunction::TarWrite
                | FsFunction::TarRead
                | FsFunction::ZstdCompressFile
                | FsFunction::ZstdDecompressFile
                | FsFunction::BrotliCompressFile
                | FsFunction::BrotliDecompressFile
                | FsFunction::GzipCompressFileLevel
                | FsFunction::TarWriteCompressed
                | FsFunction::TarReadCompressed
                | FsFunction::ZipExtract
                | FsFunction::ZipWrite
                | FsFunction::Bzip2CompressFile
                | FsFunction::Bzip2DecompressFile
                | FsFunction::XzCompressFile
                | FsFunction::XzDecompressFile
                | FsFunction::LzmaAloneCompressFile
                | FsFunction::LzmaAloneDecompressFile
                | FsFunction::LzmaRawCompressFile
                | FsFunction::LzmaRawDecompressFile
                | FsFunction::ZipWriteMethod
        )
    }
}

/// The zstd operations of format 97 behind `Op::Zstd`: levels, dictionaries, parallel and
/// long-distance compression and a window limit on decoding. Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ZstdFunction {
    /// `(data, level)` to `Result[Bytes, StdError]`.
    CompressLevel,
    /// `(samples, size)` to `Result[Bytes, StdError]`.
    TrainDictionary,
    /// `(data, dictionary, level)` to `Result[Bytes, StdError]`.
    CompressWithDictionary,
    /// `(data, dictionary, max_output)` to `Result[Bytes, StdError]`.
    DecompressWithDictionary,
    /// `(data, level, workers)` to `Result[Bytes, StdError]`; the bytes do not depend on
    /// `workers`.
    CompressParallel,
    /// `(data, level, window_log)` to `Result[Bytes, StdError]`.
    CompressLong,
    /// `(data, max_output, max_window_log)` to `Result[Bytes, StdError]`.
    DecompressWindow,
}

impl ZstdFunction {
    const ALL: [ZstdFunction; 7] = [
        ZstdFunction::CompressLevel,
        ZstdFunction::TrainDictionary,
        ZstdFunction::CompressWithDictionary,
        ZstdFunction::DecompressWithDictionary,
        ZstdFunction::CompressParallel,
        ZstdFunction::CompressLong,
        ZstdFunction::DecompressWindow,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every zstd function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            ZstdFunction::CompressLevel => "ZstdCompressLevel",
            ZstdFunction::TrainDictionary => "ZstdTrainDictionary",
            ZstdFunction::CompressWithDictionary => "ZstdCompressWithDictionary",
            ZstdFunction::DecompressWithDictionary => "ZstdDecompressWithDictionary",
            ZstdFunction::CompressParallel => "ZstdCompressParallel",
            ZstdFunction::CompressLong => "ZstdCompressLong",
            ZstdFunction::DecompressWindow => "ZstdDecompressWindow",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            ZstdFunction::CompressLevel | ZstdFunction::TrainDictionary => 2,
            _ => 3,
        }
    }
}

/// The Brotli operations of format 98 behind `Op::Brotli`. Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrotliFunction {
    /// `(data)` to `Bytes`: quality 11, window 22.
    Compress,
    /// `(data, max_output)` to `Result[Bytes, StdError]`.
    Decompress,
    /// `(data, quality, window_log)` to `Result[Bytes, StdError]`.
    CompressLevel,
    /// `(data, max_output, max_window_log)` to `Result[Bytes, StdError]`.
    DecompressWindow,
}

impl BrotliFunction {
    pub const ALL: [BrotliFunction; 4] = [
        BrotliFunction::Compress,
        BrotliFunction::Decompress,
        BrotliFunction::CompressLevel,
        BrotliFunction::DecompressWindow,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every Brotli function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            BrotliFunction::Compress => "BrotliCompress",
            BrotliFunction::Decompress => "BrotliDecompress",
            BrotliFunction::CompressLevel => "BrotliCompressLevel",
            BrotliFunction::DecompressWindow => "BrotliDecompressWindow",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            BrotliFunction::Compress => 1,
            BrotliFunction::Decompress => 2,
            _ => 3,
        }
    }
}

/// The deflate operations of format 99 behind `Op::Deflate`: levels 0 to 9 for gzip, zlib and raw
/// deflate, raw deflate decoding, and the two checksums. Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeflateFunction {
    /// `(data, level)` to `Result[Bytes, StdError]`: one gzip member.
    GzipCompressLevel,
    /// `(data, level)` to `Result[Bytes, StdError]`: one zlib stream.
    ZlibCompressLevel,
    /// `(data, level)` to `Result[Bytes, StdError]`: a raw deflate stream.
    Compress,
    /// `(data, max_output)` to `Result[Bytes, StdError]`: a raw deflate stream.
    Decompress,
    /// `(data)` to `Int`: the CRC-32.
    Crc32,
    /// `(data)` to `Int`: the Adler-32.
    Adler32,
    /// `(crc, data)` to `Int`: a CRC-32 continued over more bytes.
    Crc32Update,
    /// `(adler, data)` to `Int`: an Adler-32 continued over more bytes.
    Adler32Update,
    /// `(data, dictionary, level)` to `Result[Bytes, StdError]`: a zlib stream that names the dictionary.
    ZlibCompressDict,
    /// `(data, dictionary, max_output)` to `Result[Bytes, StdError]`: a zlib stream.
    ZlibDecompressDict,
    /// `(data, dictionary, level)` to `Result[Bytes, StdError]`: a raw deflate stream.
    CompressDict,
    /// `(data, dictionary, max_output)` to `Result[Bytes, StdError]`: a raw deflate stream.
    DecompressDict,
}

impl DeflateFunction {
    pub const ALL: [DeflateFunction; 12] = [
        DeflateFunction::GzipCompressLevel,
        DeflateFunction::ZlibCompressLevel,
        DeflateFunction::Compress,
        DeflateFunction::Decompress,
        DeflateFunction::Crc32,
        DeflateFunction::Adler32,
        DeflateFunction::Crc32Update,
        DeflateFunction::Adler32Update,
        DeflateFunction::ZlibCompressDict,
        DeflateFunction::ZlibDecompressDict,
        DeflateFunction::CompressDict,
        DeflateFunction::DecompressDict,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every deflate function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            DeflateFunction::GzipCompressLevel => "DeflateGzipCompressLevel",
            DeflateFunction::ZlibCompressLevel => "DeflateZlibCompressLevel",
            DeflateFunction::Compress => "DeflateCompress",
            DeflateFunction::Decompress => "DeflateDecompress",
            DeflateFunction::Crc32 => "DeflateCrc32",
            DeflateFunction::Adler32 => "DeflateAdler32",
            DeflateFunction::Crc32Update => "DeflateCrc32Update",
            DeflateFunction::Adler32Update => "DeflateAdler32Update",
            DeflateFunction::ZlibCompressDict => "DeflateZlibCompressDict",
            DeflateFunction::ZlibDecompressDict => "DeflateZlibDecompressDict",
            DeflateFunction::CompressDict => "DeflateCompressDict",
            DeflateFunction::DecompressDict => "DeflateDecompressDict",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            DeflateFunction::Crc32 | DeflateFunction::Adler32 => 1,
            DeflateFunction::ZlibCompressDict
            | DeflateFunction::ZlibDecompressDict
            | DeflateFunction::CompressDict
            | DeflateFunction::DecompressDict => 3,
            _ => 2,
        }
    }
}

impl Op {
    /// The bzip2, xz and in-memory zip operations of format 100 by their instruction names.
    pub fn format_100_from_op_name(name: &str) -> Option<Op> {
        if let Some(function) = Bzip2Function::from_op_name(name) {
            return Some(Op::Bzip2(function));
        }
        if let Some(function) = XzFunction::from_op_name(name) {
            return Some(Op::Xz(function));
        }
        None
    }
}

/// The bzip2 operations of format 100 behind `Op::Bzip2`. Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Bzip2Function {
    /// `(data)` to `Bytes`: one stream at level 9.
    Compress,
    /// `(data, max_output)` to `Result[Bytes, StdError]`: every stream, concatenated.
    Decompress,
    /// `(data, level)` to `Result[Bytes, StdError]`: level 1 to 9, or -1 for 9.
    CompressLevel,
}

impl Bzip2Function {
    pub const ALL: [Bzip2Function; 3] = [
        Bzip2Function::Compress,
        Bzip2Function::Decompress,
        Bzip2Function::CompressLevel,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every bzip2 function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            Bzip2Function::Compress => "Bzip2Compress",
            Bzip2Function::Decompress => "Bzip2Decompress",
            Bzip2Function::CompressLevel => "Bzip2CompressLevel",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            Bzip2Function::Compress => 1,
            _ => 2,
        }
    }
}

/// The xz and LZMA operations of format 100 behind `Op::Xz`. Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XzFunction {
    /// `(data)` to `Bytes`: one `.xz` stream at preset 6 with a CRC-64 check.
    Compress,
    /// `(data, preset, extreme, check)` to `Result[Bytes, StdError]`.
    CompressPreset,
    /// `(data, filters, check)` to `Result[Bytes, StdError]`: a filter chain written as text.
    CompressFilters,
    /// `(data, max_output)` to `Result[Bytes, StdError]`: every stream, concatenated.
    Decompress,
    /// `(data, max_output, memlimit)` to `Result[Bytes, StdError]`.
    DecompressMemlimit,
    /// `(data, preset, extreme)` to `Result[Bytes, StdError]`: a `.lzma` file.
    AloneCompress,
    /// `(data, filters)` to `Result[Bytes, StdError]`: a `.lzma` file from one lzma1 filter.
    AloneCompressFilters,
    /// `(data, max_output, memlimit)` to `Result[Bytes, StdError]`: a `.lzma` file.
    AloneDecompress,
    /// `(data, filters)` to `Result[Bytes, StdError]`: a raw stream.
    RawCompress,
    /// `(data, filters, max_output, memlimit)` to `Result[Bytes, StdError]`: a raw stream.
    RawDecompress,
}

impl XzFunction {
    pub const ALL: [XzFunction; 10] = [
        XzFunction::Compress,
        XzFunction::CompressPreset,
        XzFunction::CompressFilters,
        XzFunction::Decompress,
        XzFunction::DecompressMemlimit,
        XzFunction::AloneCompress,
        XzFunction::AloneCompressFilters,
        XzFunction::AloneDecompress,
        XzFunction::RawCompress,
        XzFunction::RawDecompress,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every xz function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            XzFunction::Compress => "XzCompress",
            XzFunction::CompressPreset => "XzCompressPreset",
            XzFunction::CompressFilters => "XzCompressFilters",
            XzFunction::Decompress => "XzDecompress",
            XzFunction::DecompressMemlimit => "XzDecompressMemlimit",
            XzFunction::AloneCompress => "XzAloneCompress",
            XzFunction::AloneCompressFilters => "XzAloneCompressFilters",
            XzFunction::AloneDecompress => "XzAloneDecompress",
            XzFunction::RawCompress => "XzRawCompress",
            XzFunction::RawDecompress => "XzRawDecompress",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            XzFunction::Compress => 1,
            XzFunction::Decompress | XzFunction::AloneCompressFilters | XzFunction::RawCompress => {
                2
            }
            XzFunction::RawDecompress | XzFunction::CompressPreset => 4,
            _ => 3,
        }
    }
}

/// The in-memory zip operations of format 99 behind `Op::Archive`. Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFunction {
    /// `(data, password)` to `Result[List[Text], StdError]`: nine fields per entry.
    ZipListBytes,
    /// `(data, name, max_output, password)` to `Result[Bytes, StdError]`.
    ZipReadEntryBytes,
    /// `(names, datas, modes, modified, level)` to `Result[Bytes, StdError]`.
    ZipPack,
    /// `(name)` to `Result[Text, StdError]`: the entry name made relative, or `E_ZIP_PATH`.
    ZipSafePath,
    /// `(names, datas, modes, modified, comments, method, level, comment)` to
    /// `Result[Bytes, StdError]` (format 100): `ZipPack` with the entry method named.
    ZipPackMethod,
}

impl ArchiveFunction {
    pub const ALL: [ArchiveFunction; 5] = [
        ArchiveFunction::ZipListBytes,
        ArchiveFunction::ZipReadEntryBytes,
        ArchiveFunction::ZipPack,
        ArchiveFunction::ZipSafePath,
        ArchiveFunction::ZipPackMethod,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every archive function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    pub fn op_name(self) -> &'static str {
        match self {
            ArchiveFunction::ZipListBytes => "ArchiveZipListBytes",
            ArchiveFunction::ZipReadEntryBytes => "ArchiveZipReadEntryBytes",
            ArchiveFunction::ZipPack => "ArchiveZipPack",
            ArchiveFunction::ZipSafePath => "ArchiveZipSafePath",
            ArchiveFunction::ZipPackMethod => "ArchiveZipPackMethod",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    pub fn arity(self) -> usize {
        match self {
            ArchiveFunction::ZipListBytes => 2,
            ArchiveFunction::ZipReadEntryBytes => 4,
            ArchiveFunction::ZipPack => 7,
            ArchiveFunction::ZipSafePath => 1,
            ArchiveFunction::ZipPackMethod => 8,
        }
    }
}

/// Regular-expression functions behind `Op::Regex`. Patterns use the syntax of Guion's own engine
/// (`guion-regex`): the RE2-style syntax with Unicode classes, plus Python's backreferences,
/// lookaround, atomic groups, possessive quantifiers and conditionals. The first seven codes are
/// part of artifact format 55 (tag 184); the rest are format 104 and are written in group 5 of tag
/// 254.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RegexFunction {
    IsMatch,
    Find,
    FindAll,
    Replace,
    ReplaceFirst,
    Split,
    Escape,
    /// `(pattern, flags)`: compiles (and caches) the pattern; `Result[Bool, StdError]`.
    Compile,
    /// `(pattern, flags, text, start, mode)`: the spans of one match (flat list of group start and
    /// end scalar indexes, -1 for a group that did not take part); mode 0 searches from `start`,
    /// 1 matches at `start`, 2 must match from `start` to the end.
    SearchSpans,
    /// `(pattern, flags, text, mode)`: the spans of every match; mode 0 lists them as the `regex`
    /// crate does (an empty match right after a match is skipped), mode 1 as Python 3.7 does.
    AllSpans,
    /// `(pattern, flags)`: the name of every group after group 0 (empty when unnamed).
    GroupNames,
    /// `(pattern, flags, text, template, count)`: Python's `re.sub` with `\1` and `\g<name>`.
    Sub,
    /// `(pattern, flags, text, maxsplit)`: Python's `re.split`, captured groups included.
    SplitLimit,
    /// `(pattern, flags, text, template, count)`: `regex_replace` (`$1`, `${name}`) with a count.
    ReplaceCount,
    /// `(pattern, flags, bytes, mode)`: the byte spans of every match in a byte string that need
    /// not be UTF-8; the pattern matches bytes (`(?-u)` classes, `.` and `\xHH` stand for bytes).
    AllSpansBytes,
}

/// How many operands a function of a family takes: the length of its `operand_types`, which
/// builds the types anew, counted once for the whole family and looked up after that. Every
/// instruction of the family asks for this each time it runs.
macro_rules! operand_count {
    ($function:expr) => {{
        static COUNTS: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
        let counts = COUNTS.get_or_init(|| {
            let mut counts = vec![u8::MAX; Self::ALL.len()];
            for function in Self::ALL {
                let place = function as usize;
                if counts.len() <= place {
                    counts.resize(place + 1, u8::MAX);
                }
                counts[place] = function.operand_types().len().min(255) as u8;
            }
            counts
        });
        match counts.get($function as usize) {
            Some(&count) if count != u8::MAX => usize::from(count),
            _ => $function.operand_types().len(),
        }
    }};
}

impl RegexFunction {
    const ALL: [RegexFunction; 15] = [
        RegexFunction::IsMatch,
        RegexFunction::Find,
        RegexFunction::FindAll,
        RegexFunction::Replace,
        RegexFunction::ReplaceFirst,
        RegexFunction::Split,
        RegexFunction::Escape,
        RegexFunction::Compile,
        RegexFunction::SearchSpans,
        RegexFunction::AllSpans,
        RegexFunction::GroupNames,
        RegexFunction::Sub,
        RegexFunction::SplitLimit,
        RegexFunction::ReplaceCount,
        RegexFunction::AllSpansBytes,
    ];

    /// The first code written in group 5 of tag 254 (artifact format 104).
    pub const FIRST_GROUP5_CODE: u8 = 7;

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every regex function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            RegexFunction::IsMatch => "RegexIsMatch",
            RegexFunction::Find => "RegexFind",
            RegexFunction::FindAll => "RegexFindAll",
            RegexFunction::Replace => "RegexReplace",
            RegexFunction::ReplaceFirst => "RegexReplaceFirst",
            RegexFunction::Split => "RegexSplit",
            RegexFunction::Escape => "RegexEscape",
            RegexFunction::Compile => "RegexCompile",
            RegexFunction::SearchSpans => "RegexSearchSpans",
            RegexFunction::AllSpans => "RegexAllSpans",
            RegexFunction::GroupNames => "RegexGroupNames",
            RegexFunction::Sub => "RegexSub",
            RegexFunction::SplitLimit => "RegexSplitLimit",
            RegexFunction::ReplaceCount => "RegexReplaceCount",
            RegexFunction::AllSpansBytes => "RegexAllSpansBytes",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// The operand types, in push order.
    pub fn operand_types(self) -> Vec<Type> {
        let (t, i) = (Type::Text, Type::Int);
        match self {
            RegexFunction::Replace | RegexFunction::ReplaceFirst => vec![t.clone(), t.clone(), t],
            RegexFunction::Escape => vec![t],
            RegexFunction::IsMatch
            | RegexFunction::Find
            | RegexFunction::FindAll
            | RegexFunction::Split => vec![t.clone(), t],
            RegexFunction::Compile | RegexFunction::GroupNames => vec![t, i],
            RegexFunction::SearchSpans => vec![t.clone(), i.clone(), t, i.clone(), i],
            RegexFunction::AllSpans => vec![t.clone(), i.clone(), t, i],
            RegexFunction::Sub | RegexFunction::ReplaceCount => {
                vec![t.clone(), i.clone(), t.clone(), t, i]
            }
            RegexFunction::SplitLimit => vec![t.clone(), i.clone(), t, i],
            RegexFunction::AllSpansBytes => vec![t, i.clone(), Type::Bytes, i],
        }
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        operand_count!(self)
    }

    /// Whether the function is encoded in group 5 of tag 254 (artifact format 104).
    pub fn is_group5(self) -> bool {
        self.code() >= Self::FIRST_GROUP5_CODE
    }
}

/// XML operations behind `Op::Xml` (artifact format 105, written in group 6 of tag 254): the
/// tree, stream reader and writer of `std:xml`, run by `guion-xml`. Handles are the native
/// resources `XmlDocument`, `XmlReader` and `XmlWriter`; failures are `StdError` records.
/// Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XmlFunction {
    /// `(source: Bytes, limits: List[Int])` -> `Result[XmlDocument, StdError]`.
    Parse,
    /// `(namespace, local, prefix)` -> `Result[XmlDocument, StdError]`.
    New,
    /// `(document)` -> `Int`, the root element's node id.
    Root,
    /// `(document, node)` -> `Text`: element, text, cdata, comment, instruction ("" when gone).
    Kind,
    /// `(document, node)` -> `List[Text]`: namespace, local, prefix.
    Name,
    /// `(document, node)` -> `List[Text]`: namespace, local, prefix, value for each attribute.
    Attributes,
    /// `(document, node, namespace, local)` -> `Option[Text]`.
    Attribute,
    /// `(document, node)` -> `List[Int]`.
    Children,
    /// `(document, node, namespace, local)` -> `List[Int]`.
    ChildElements,
    /// `(document, node)` -> `Int`, -1 for none.
    Parent,
    /// `(document, node)` -> `Text`.
    Text,
    /// `(document, node, namespace, local, prefix, value)` -> `Result[Unit, StdError]`.
    SetAttribute,
    /// `(document, node, namespace, local)` -> `Result[Bool, StdError]`.
    RemoveAttribute,
    /// `(document, node, text)` -> `Result[Unit, StdError]`.
    SetText,
    /// `(document, parent, namespace, local, prefix)` -> `Result[Int, StdError]`.
    AppendElement,
    /// `(document, sibling, namespace, local, prefix)` -> `Result[Int, StdError]`.
    InsertElementBefore,
    /// `(document, parent, text)` -> `Result[Int, StdError]`.
    AppendText,
    /// `(document, node)` -> `Result[Unit, StdError]`.
    Remove,
    /// `(document)` -> `Bytes`.
    Render,
    /// `(source: Bytes, limits)` -> `Result[XmlReader, StdError]`.
    Reader,
    /// `(path, limits)` -> `Result[XmlReader, StdError]`: a reader the guest feeds with the file's
    /// bytes (read through the file grant), piece by piece.
    ReaderFile,
    /// `(reader)` -> `Result[List[Text], StdError]`: kind, namespace, local, prefix, text, empty
    /// ("1" or "0"), then namespace, local, prefix, value per attribute; `["more"]` when input is
    /// needed.
    Next,
    /// `(reader, bytes, last)` -> `Result[Unit, StdError]`.
    Feed,
    /// `(reader)` -> `List[Text]`: the path a file reader reads, and how many bytes it has.
    ReaderSource,
    /// `(reader)` -> `Result[Bool, StdError]`: false when input is needed to go on.
    Skip,
    /// `()` -> `XmlWriter`.
    Writer,
    /// `(writer)` -> `Result[Unit, StdError]`.
    WriteDeclaration,
    /// `(writer, namespace, local, prefix, attributes: List[Text])` -> `Result[Unit, StdError]`.
    WriteStart,
    /// `(writer, text)` -> `Result[Unit, StdError]`.
    WriteText,
    /// `(writer)` -> `Result[Unit, StdError]`.
    WriteEnd,
    /// `(writer)` -> `Result[Bytes, StdError]`.
    WriterFinish,
    /// `(text)` -> `Text`.
    EscapeText,
    /// `(text)` -> `Text`.
    EscapeAttribute,
}

impl XmlFunction {
    const ALL: [XmlFunction; 33] = [
        XmlFunction::Parse,
        XmlFunction::New,
        XmlFunction::Root,
        XmlFunction::Kind,
        XmlFunction::Name,
        XmlFunction::Attributes,
        XmlFunction::Attribute,
        XmlFunction::Children,
        XmlFunction::ChildElements,
        XmlFunction::Parent,
        XmlFunction::Text,
        XmlFunction::SetAttribute,
        XmlFunction::RemoveAttribute,
        XmlFunction::SetText,
        XmlFunction::AppendElement,
        XmlFunction::InsertElementBefore,
        XmlFunction::AppendText,
        XmlFunction::Remove,
        XmlFunction::Render,
        XmlFunction::Reader,
        XmlFunction::ReaderFile,
        XmlFunction::Next,
        XmlFunction::Feed,
        XmlFunction::ReaderSource,
        XmlFunction::Skip,
        XmlFunction::Writer,
        XmlFunction::WriteDeclaration,
        XmlFunction::WriteStart,
        XmlFunction::WriteText,
        XmlFunction::WriteEnd,
        XmlFunction::WriterFinish,
        XmlFunction::EscapeText,
        XmlFunction::EscapeAttribute,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every XML function has a code") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(code as usize).copied()
    }

    pub fn op_name(self) -> &'static str {
        match self {
            XmlFunction::Parse => "XmlParse",
            XmlFunction::New => "XmlNew",
            XmlFunction::Root => "XmlRoot",
            XmlFunction::Kind => "XmlKind",
            XmlFunction::Name => "XmlName",
            XmlFunction::Attributes => "XmlAttributes",
            XmlFunction::Attribute => "XmlAttribute",
            XmlFunction::Children => "XmlChildren",
            XmlFunction::ChildElements => "XmlChildElements",
            XmlFunction::Parent => "XmlParent",
            XmlFunction::Text => "XmlText",
            XmlFunction::SetAttribute => "XmlSetAttribute",
            XmlFunction::RemoveAttribute => "XmlRemoveAttribute",
            XmlFunction::SetText => "XmlSetText",
            XmlFunction::AppendElement => "XmlAppendElement",
            XmlFunction::InsertElementBefore => "XmlInsertElementBefore",
            XmlFunction::AppendText => "XmlAppendText",
            XmlFunction::Remove => "XmlRemove",
            XmlFunction::Render => "XmlRender",
            XmlFunction::Reader => "XmlReader",
            XmlFunction::ReaderFile => "XmlReaderFile",
            XmlFunction::Next => "XmlNext",
            XmlFunction::Feed => "XmlFeed",
            XmlFunction::ReaderSource => "XmlReaderSource",
            XmlFunction::Skip => "XmlSkip",
            XmlFunction::Writer => "XmlWriter",
            XmlFunction::WriteDeclaration => "XmlWriteDeclaration",
            XmlFunction::WriteStart => "XmlWriteStart",
            XmlFunction::WriteText => "XmlWriteText",
            XmlFunction::WriteEnd => "XmlWriteEnd",
            XmlFunction::WriterFinish => "XmlWriterFinish",
            XmlFunction::EscapeText => "XmlEscapeText",
            XmlFunction::EscapeAttribute => "XmlEscapeAttribute",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// The operand types, in push order.
    pub fn operand_types(self) -> Vec<Type> {
        use XmlFunction as X;
        let document = Type::NativeResource("XmlDocument".into());
        let reader = Type::NativeResource("XmlReader".into());
        let writer = Type::NativeResource("XmlWriter".into());
        let (t, i, b) = (Type::Text, Type::Int, Type::Bytes);
        let ints = Type::List(Box::new(Type::Int));
        let texts = Type::List(Box::new(Type::Text));
        match self {
            X::Parse | X::Reader => vec![b, ints],
            X::New => vec![t.clone(), t.clone(), t],
            X::Root | X::Render => vec![document],
            X::Kind | X::Name | X::Attributes | X::Children | X::Parent | X::Text | X::Remove => {
                vec![document, i]
            }
            X::Attribute | X::ChildElements | X::RemoveAttribute => {
                vec![document, i, t.clone(), t]
            }
            X::SetAttribute => vec![document, i, t.clone(), t.clone(), t.clone(), t],
            X::SetText | X::AppendText => vec![document, i, t],
            X::AppendElement | X::InsertElementBefore => vec![document, i, t.clone(), t.clone(), t],
            X::ReaderFile => vec![t, ints],
            X::Next | X::ReaderSource | X::Skip => vec![reader],
            X::Feed => vec![reader, b, Type::Bool],
            X::Writer => vec![],
            X::WriteDeclaration | X::WriteEnd | X::WriterFinish => vec![writer],
            X::WriteStart => vec![writer, t.clone(), t.clone(), t, texts],
            X::WriteText => vec![writer, t],
            X::EscapeText | X::EscapeAttribute => vec![t],
        }
    }

    pub fn arity(self) -> usize {
        operand_count!(self)
    }

    /// The type the function pushes.
    pub fn result_type(self) -> Type {
        use XmlFunction as X;
        let fallible =
            |ok: Type| Type::Result(Box::new(ok), Box::new(Type::Record("StdError".into())));
        let texts = Type::List(Box::new(Type::Text));
        let ints = Type::List(Box::new(Type::Int));
        match self {
            X::Parse | X::New => fallible(Type::NativeResource("XmlDocument".into())),
            X::Reader | X::ReaderFile => fallible(Type::NativeResource("XmlReader".into())),
            X::Writer => Type::NativeResource("XmlWriter".into()),
            X::Root | X::Parent => Type::Int,
            X::Kind | X::Text | X::EscapeText | X::EscapeAttribute => Type::Text,
            X::Name | X::Attributes | X::ReaderSource => texts,
            X::Attribute => Type::Option(Box::new(Type::Text)),
            X::Children | X::ChildElements => ints,
            X::SetAttribute
            | X::SetText
            | X::Remove
            | X::Feed
            | X::WriteDeclaration
            | X::WriteStart
            | X::WriteText
            | X::WriteEnd => fallible(Type::Unit),
            X::RemoveAttribute | X::Skip => fallible(Type::Bool),
            X::AppendElement | X::InsertElementBefore | X::AppendText => fallible(Type::Int),
            X::Render => Type::Bytes,
            X::Next => fallible(texts),
            X::WriterFinish => fallible(Type::Bytes),
        }
    }
}

/// Text-encoding operations behind `Op::Charset` (artifact format 105, written in group 7 of tag
/// 254): the WHATWG Encoding Standard decoders and quoted-printable of `guion-encodings`.
/// Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CharsetFunction {
    /// `(data: Bytes, label: Text, strict: Bool)` -> `Result[Text, StdError]`.
    Decode,
    /// `(label)` -> `Result[Text, StdError]`: the standard's name for the label.
    Name,
    /// `(text: Bytes)` -> `Bytes`.
    QuotedPrintableDecode,
    /// `(data: Bytes)` -> `Bytes`.
    QuotedPrintableEncode,
}

impl CharsetFunction {
    const ALL: [CharsetFunction; 4] = [
        CharsetFunction::Decode,
        CharsetFunction::Name,
        CharsetFunction::QuotedPrintableDecode,
        CharsetFunction::QuotedPrintableEncode,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every charset function has a code") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(code as usize).copied()
    }

    pub fn op_name(self) -> &'static str {
        match self {
            CharsetFunction::Decode => "CharsetDecode",
            CharsetFunction::Name => "CharsetName",
            CharsetFunction::QuotedPrintableDecode => "QuotedPrintableDecode",
            CharsetFunction::QuotedPrintableEncode => "QuotedPrintableEncode",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    pub fn operand_types(self) -> Vec<Type> {
        match self {
            CharsetFunction::Decode => vec![Type::Bytes, Type::Text, Type::Bool],
            CharsetFunction::Name => vec![Type::Text],
            CharsetFunction::QuotedPrintableDecode | CharsetFunction::QuotedPrintableEncode => {
                vec![Type::Bytes]
            }
        }
    }

    pub fn arity(self) -> usize {
        operand_count!(self)
    }

    pub fn result_type(self) -> Type {
        let fallible =
            |ok: Type| Type::Result(Box::new(ok), Box::new(Type::Record("StdError".into())));
        match self {
            CharsetFunction::Decode | CharsetFunction::Name => fallible(Type::Text),
            CharsetFunction::QuotedPrintableDecode | CharsetFunction::QuotedPrintableEncode => {
                Type::Bytes
            }
        }
    }
}

/// Parquet operations that take the caller's keys (artifact format 112, written in group 16 of
/// tag 254): the same five as `Op::ParquetSchema`, `ParquetRows`, `ParquetReadColumns`,
/// `ParquetReadColumnsBytes` and `ParquetWriteColumns`, with one more operand, a
/// `Record[ParquetKeys]` that holds the footer key, the column keys and the AAD prefix (reading) or
/// how to encrypt (writing), and with `ParquetColumn` records that carry the nested kinds. All are
/// native only. Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParquetFunction {
    /// `(path: Text, keys: Record[ParquetKeys])` -> `Result[List[Record[ParquetField]], FileError]`.
    Schema,
    /// `(path: Text, keys)` -> `Result[Int, FileError]`.
    Rows,
    /// `(path: Text, columns: List[Text], keys)` -> `Result[List[Record[ParquetColumn]], FileError]`.
    ReadColumns,
    /// `(data: Bytes, columns: List[Text], keys)` -> `Result[List[Record[ParquetColumn]], FileError]`.
    ReadColumnsBytes,
    /// `(path: Text, columns: List[Record[ParquetColumn]], codec: Text, keys)` ->
    /// `Result[Int, FileError]`.
    WriteColumns,
}

impl ParquetFunction {
    pub const FIRST_FORMAT: u32 = 112;

    const ALL: [ParquetFunction; 5] = [
        ParquetFunction::Schema,
        ParquetFunction::Rows,
        ParquetFunction::ReadColumns,
        ParquetFunction::ReadColumnsBytes,
        ParquetFunction::WriteColumns,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every parquet function has a code") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(code as usize).copied()
    }

    pub fn op_name(self) -> &'static str {
        match self {
            ParquetFunction::Schema => "ParquetSchemaKeyed",
            ParquetFunction::Rows => "ParquetRowsKeyed",
            ParquetFunction::ReadColumns => "ParquetReadColumnsKeyed",
            ParquetFunction::ReadColumnsBytes => "ParquetReadColumnsBytesKeyed",
            ParquetFunction::WriteColumns => "ParquetWriteColumnsKeyed",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    pub fn operand_types(self) -> Vec<Type> {
        let keys = Type::Record("ParquetKeys".into());
        let names = Type::List(Box::new(Type::Text));
        match self {
            ParquetFunction::Schema | ParquetFunction::Rows => vec![Type::Text, keys],
            ParquetFunction::ReadColumns => vec![Type::Text, names, keys],
            ParquetFunction::ReadColumnsBytes => vec![Type::Bytes, names, keys],
            ParquetFunction::WriteColumns => vec![
                Type::Text,
                Type::List(Box::new(Type::Record("ParquetColumn".into()))),
                Type::Text,
                keys,
            ],
        }
    }

    pub fn arity(self) -> usize {
        operand_count!(self)
    }

    pub fn result_type(self) -> Type {
        let fallible = |ok: Type| Type::Result(Box::new(ok), Box::new(Type::FileError));
        match self {
            ParquetFunction::Schema => {
                fallible(Type::List(Box::new(Type::Record("ParquetField".into()))))
            }
            ParquetFunction::Rows | ParquetFunction::WriteColumns => fallible(Type::Int),
            ParquetFunction::ReadColumns | ParquetFunction::ReadColumnsBytes => {
                fallible(Type::List(Box::new(Type::Record("ParquetColumn".into()))))
            }
        }
    }
}

/// Runtime support for the frames package (artifact format 113, written in group 17 of tag 254):
/// time zone lookup, batch timestamp parsing, the LZ4 frame format, CSV into columns with options,
/// Parquet row groups and a byte-stream file writer. Codes are append-only. The first five and
/// `CsvReadColumnsBytes` are pure and run in the browser VM too; the rest read or write files and
/// are native only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FramesFunction {
    /// `(instant: Record[Instant], zone: Text)` -> `Result[Record[LocalDateTime], Record[TimeError]]`.
    TimeLocalDatetime,
    /// `(instant: Record[Instant], zone: Text)` -> `Result[Int, Record[TimeError]]`: seconds east of UTC.
    TimeZoneOffset,
    /// `(texts: List[Text], format: Text)` -> `Result[Record[TimestampBatch], Record[TimeError]]`.
    TimeParseTimestamps,
    /// `(data: Bytes)` -> `Bytes`.
    Lz4FrameCompress,
    /// `(data: Bytes, max_output: Int)` -> `Result[Bytes, Record[StdError]]`.
    Lz4FrameDecompress,
    /// `(path: Text, options: Map[Text, Text])` -> `Result[List[Record[CsvColumn]], FileError]`.
    CsvReadColumnsWith,
    /// `(data: Bytes, options: Map[Text, Text])` -> `Result[List[Record[CsvColumn]], FileError]`.
    CsvReadColumnsBytes,
    /// `(path: Text, options: Map[Text, Text])` -> `Result[FileReader, FileError]`.
    CsvOpenColumns,
    /// `(reader: FileReader, rows: Int)` -> `Result[Option[List[Record[CsvColumn]]], FileError]`.
    CsvNextColumns,
    /// `(path: Text, keys: Record[ParquetKeys])` -> `Result[List[Record[ParquetRowGroup]], FileError]`.
    ParquetRowGroups,
    /// `(path: Text, columns: List[Text], groups: List[Int], keys: Record[ParquetKeys])` ->
    /// `Result[List[Record[ParquetColumn]], FileError]`.
    ParquetReadColumnsGroups,
    /// `(writer: FileWriter, data: Bytes)` -> `Result[Unit, FileError]`.
    FileWriteBytes,
    /// `(text: Text, format: Text)` -> `Result[Record[Instant], Record[TimeError]]`: the one-value form
    /// of `TimeParseTimestamps`, which gives the same result for a list of one.
    TimeParseTimestampWith,
    /// `(entries: List[Text], op: Int)` -> `Array[i64]` (format 114): per entry, op 0 its length in
    /// scalars, op 1 the row hash of its UTF-8 bytes (SipHash-2-4 under the pandas key, then the
    /// integer mixer, as a signed 64-bit integer).
    TextEntryInts,
    /// `(entries: List[Text], op: Int, first: Text, second: Text, ints: List[Int])` ->
    /// `Record[TextMapping]` (format 114): the distinct results (`unique`, in order of first
    /// appearance) and the result each entry has (`codes` into `unique`). Op 0 replaces `first` by `second` (`ints` is `[count]`, a
    /// negative count meaning all); op 1 is `str.slice` (`ints` is `[has_start, start, has_stop,
    /// stop, step]`).
    TextEntryMap,
    /// `(entries: List[Text], pattern: Text, flags: Int)` -> `Result[Array[bool], Text]` (format
    /// 114): whether the regular expression matches anywhere in each entry.
    TextEntryMask,
    /// `(entries: List[Text])` -> `Record[TextMapping]` (format 114): the distinct entries in order
    /// of first appearance and the code of each entry among them.
    TextDictionary,
    /// `(micros: Array[i64], format: Text)` -> `Option[Record[TextMapping]]` (format 114): each
    /// instant written by a `strftime` format of the directives that need no zone; `None` when the
    /// format uses another directive or an instant lies outside the years 0 to 9999.
    FormatInstants,
    /// `(data: Bytes, options: Map[Text, Text])` -> `Result[List[Record[CsvColumn]], FileError]`
    /// (format 115): a JSON array of objects, or JSON lines (`lines` `true`), as columns; a column
    /// of nested or mixed values is kind `json`, with the JSON text of each value in its dictionary.
    JsonReadColumns,
    /// `(ints: List[Array[i64]], floats: List[Array[f64]], flags: List[Array[bool]], entries:
    /// List[List[Text]], texts: List[Text])` -> `Text` (format 115): rows of cells written as
    /// text, for `to_json` and `to_csv`. `ints[0]` is a control array.
    RenderRows,
    /// `(transaction: Transaction, sql: Text, values: List[Record[SqlValue]])` ->
    /// `Result[List[Record[SqlColumn]], Record[StdError]]` (format 115): runs a query and returns
    /// its columns as typed arrays (`i64`, `f64` or `text` with a dictionary and codes; NULL is
    /// not valid), as `SqliteQuery` would give the rows. A column of any other mix of values is
    /// `E_SQLITE_COLUMNS`, and the caller reads the rows instead. Native only.
    SqliteQueryColumns,
    /// `(transaction: Transaction, prefix: Text, columns: List[Record[SqlColumn]], per_statement:
    /// Int)` -> `Result[Int, Record[StdError]]` (format 115): inserts the columns' rows with
    /// multi-row statements `prefix (?, ...), (?, ...)` of at most `per_statement` rows each, every
    /// value bound as a parameter, and gives the number of rows. Native only.
    SqliteInsertColumns,
    /// `(name: Text, cells: List[Text], options: Map[Text, Text])` ->
    /// `Result[List[Record[CsvColumn]], FileError]` (format 115): one column from text cells that
    /// are already in memory, read with the delimited-file reader's own rules (`na_values`,
    /// `keep_default_na`, `na_filter`, `true_values`, `false_values`, `thousands`, `decimal`; the
    /// kind is the first of `i64`, `f64`, `bool` and `text` that holds every present cell; a
    /// column with no present cell is `f64`). Pure.
    TextParseColumn,
    /// `(page: Bytes)` -> `Result[Record[HtmlNodes], Record[StdError]]` (format 115): a tolerant
    /// HTML page as a tree of parallel lists (the tag, text, parent, first, last and next node of
    /// each node, and the attributes of each); the `Err` is a limit (more than 20,000,000 nodes, or
    /// elements nested deeper than 512). Pure.
    HtmlParse,
    /// `(name: Text)` -> `Int` (format 115): one of the run's limits, so that a reader can refuse input too big for
    /// it with an `Err` instead of meeting the limit as a fault: `collection_items` (the most items in a
    /// list, map or set), `file_bytes`, `text_bytes` and `allocation_bytes`; `-1` for another name. Pure.
    RuntimeLimit,
    /// `(data: Bytes, start: Int, stride: Int, width: Int, rows: Int, reverse: Bool)` ->
    /// `Result[Bytes, Record[StdError]]` (format 115): the `width` bytes at `start + i * stride` of
    /// each row `i`, one after another (with `reverse`, the bytes of each value in the opposite
    /// order, to read big-endian numbers with `array_*_from_bytes`). A negative number, a range
    /// outside `data`, an overflow or a result over the allocation limit is an `Err`. Pure.
    BytesGather,
    /// `(data: Bytes, offsets: Array[i64], encoding: Text, trim: Int)` ->
    /// `Result[Record[TextMapping], Record[StdError]]` (format 115): the text between successive
    /// offsets (`rows = len(offsets) - 1`, each pair within `data` and not decreasing) read in the
    /// encoding (UTF-8 is checked, `latin-1`, `ascii` and the labels of the Encoding Standard such
    /// as `cp1252`), as a dictionary and the code of each row. `trim`: 0 none, 1 trailing NULs,
    /// 2 trailing spaces and NULs, 3 everything from the first NUL on. A byte the encoding
    /// cannot read is an `Err`. Pure.
    BytesTextColumn,
    /// `(data: Bytes, ats: Array[i64], sls: Array[i64], row_length: Int, how: Int)` ->
    /// `Result[Bytes, Record[StdError]]` (format 115): the rows of a SAS data set held in data
    /// subheaders (subheader `i` is `sls[i]` bytes at `ats[i]`; one as long as a row is the row),
    /// expanded to `row_length` bytes each, one after another; `how` 1 is SASYZCRL (run-length), 2
    /// SASYZCR2 (Ross Data Compression). A place outside `data`, a command cut short, a copy
    /// from before the row's start, a row that expands to more or fewer bytes than `row_length`
    /// or a result over the allocation limit is an `Err`. Pure.
    SasExpand,
    /// `(data: Bytes, header_length: Int, page_length: Int, bit_offset: Int, int_len: Int, ptr_len: Int,
    /// flags: Int)` -> `Result[Array[i64], Record[StdError]]` (format 115): the page walk of a
    /// `.sas7bdat` file (`flags` bit 0 little-endian, bit 1 64-bit). Five numbers for each whole
    /// page (type word, block count, subheader count, metadata subheaders, data subheaders), then
    /// page after page the metadata subheaders (place, length, kind 0 to 7) and the places and
    /// then the lengths of the data subheaders. A pointer or subheader outside its page, a subheader count
    /// that does not fit in its page or a subheader of no known kind is an `Err`. Pure.
    SasPages,
    /// `(data: Bytes, width: Int)` -> `Array[i64]` (format 115): the rows (0-based) of 4-byte
    /// (`width` 4) or 8-byte (`width` 8) little-endian floats in `data` that hold a NaN or an
    /// infinity, in order; any other width, or bytes that are not a whole number of values, give an
    /// empty array. One pass over the bytes. Pure.
    NonfiniteRows,
    /// `(data: Bytes, count: Int)` -> `Array[bool]` (format 115): the first `count` bits of `data`
    /// (least significant bit of each byte first), as flags. A `count` that is negative or more
    /// than the bits there are gives an empty array. Pure.
    BitsUnpack,
    /// `(flags: Array[bool])` -> `Bytes` (format 115): the flags packed into bytes, least
    /// significant bit first, padded with zero bits to a whole number of bytes. Pure.
    BitsPack,
    /// `(data: Bytes, offsets: Array[i64], codes: Array[i64])` -> `Result[Bytes, Record[StdError]]`
    /// (format 115): the bytes `data[offsets[c]..offsets[c + 1]]` of each code `c`, one after
    /// another (a dictionary of texts expanded to the rows that use it). A code outside
    /// `0..len(offsets) - 1`, offsets that decrease or lie outside `data`, or a result over the
    /// allocation limit is an `Err`. Pure.
    BytesExpand,
    /// `(data: Bytes, width: Int)` -> `Bytes` (format 115): the bytes with every NaN and every
    /// infinity of 4-byte (`width` 4) or 8-byte (`width` 8) little-endian floats set to zero; any
    /// other width, or bytes that are not a whole number of values, give the bytes as they are.
    /// Pure.
    F64Blank,
    /// `(data: Bytes, width: Int)` -> `Array[i64]` (format 115): the rows (0-based) of 4-byte
    /// (`width` 4) or 8-byte (`width` 8) little-endian floats in `data` that hold an infinity (a NaN
    /// is not one), in order; any other width, or bytes that are not a whole number of values, give
    /// an empty array. Pure.
    InfiniteRows,
    /// `(data: Bytes, width: Int)` -> `Array[bool]` (format 115): for each 4-byte (`width` 4) or
    /// 8-byte (`width` 8) little-endian float in `data`, whether it is finite (not a NaN, not an
    /// infinity); any other width, or bytes that are not a whole number of values, give an empty
    /// array. Pure.
    FiniteFlags,
    /// `(data: Bytes, count: Int, mode: Int)` -> `Result[Array[i64], Record[StdError]]` (format 116): `count` integers of an ORC integer run-length stream; `mode` bit 0 is run-length encoding version 2 (version 1 when clear), bit 1 is signed. A stream that cannot hold `count` values, a run cut short or a result over the allocation limit is an `Err`. Pure.
    OrcRleDecode,
    /// `(data: Bytes, count: Int)` -> `Result[Bytes, Record[StdError]]` (format 116): `count` bytes of an ORC byte run-length stream. Pure.
    OrcByteRleDecode,
    /// `(values: Array[i64], mode: Int)` -> `Bytes` (format 116): the values as an ORC integer run-length version 2 stream (short repeat, delta and direct runs); `mode` bit 1 is signed. Pure.
    OrcRleEncode,
    /// `(data: Bytes)` -> `Bytes` (format 116): the bytes as an ORC byte run-length stream. Pure.
    OrcByteRleEncode,
    /// `(flags: Array[bool])` -> `Bytes` (format 116): the flags packed most significant bit first and byte run-length encoded, as ORC writes a boolean or present stream. Pure.
    OrcBoolEncode,
    /// `(data: Bytes, scales: Array[i64], scale: Int, precision: Int)` -> `Result[Bytes, Record[StdError]]` (format 116): the zigzag varints of an ORC decimal column, each rescaled from its own scale to `scale` and checked against `precision`, as 16 little-endian two's-complement bytes each. A value that loses digits, has too many digits or a stream cut short is an `Err`. Pure.
    OrcDecimalsDecode,
    /// `(data: Bytes)` -> `Result[Bytes, Record[StdError]]` (format 116): 16-byte little-endian two's-complement decimals as the zigzag varints of an ORC decimal column. Pure.
    OrcDecimalsEncode,
    /// `(mode: Int, ints: Array[i64], data: Bytes, offsets: Array[i64], bits: Int, hashes: Int)` -> `Result[Bytes, Record[StdError]]`
    /// (format 116): the bit set of an ORC bloom filter (a multiple of 64 `bits`, `hashes` hash functions) holding the integers
    /// (`mode` 0) or the byte strings `data[offsets[i]..offsets[i + 1]]` (`mode` 1), 8 little-endian bytes for each 64 bits. Pure.
    OrcBloomBuild,
    /// `(data: Bytes, scale: Int)` -> `Result[Bytes, Record[StdError]]` (format 116): the smallest and largest of the 16-byte
    /// little-endian two's-complement decimals in `data`, as texts with `scale` digits after the point joined by a line feed. Pure.
    OrcDecimalsRange,
    /// `(values: Array[i64], valid: Array[bool])` -> `Result[Array[i64], Record[StdError]]` (format 116): one entry for each flag, the next of `values` where the
    /// flag is set and 0 where it is not; `values` must be as many as the set flags, or the result is an `Err`. Pure.
    OrcSpreadI64,
    /// `(values: Array[f64], valid: Array[bool])` -> `Result[Array[f64], Record[StdError]]` (format 116): as `OrcSpreadI64`, for floats. Pure.
    OrcSpreadF64,
    /// `(data: Bytes, size: Int)` -> `Result[Bytes, Record[StdError]]` (format 116): LZO1X data (the
    /// HDF5 filter that PyTables writes as 305) decompressed into exactly `size` bytes. Data that
    /// ends early, a match that points before the output, or a result of another size is an `Err`.
    /// Pure.
    LzoDecompress,
    /// `(data: Bytes, size: Int)` -> `Result[Bytes, Record[StdError]]` (format 116): a Blosc 1
    /// chunk, or the Blosc 2 frame that PyTables stores, decompressed into exactly `size` bytes
    /// (BloscLZ, LZ4, zlib and Zstandard blocks, byte and bit shuffle). Anything that does not fit
    /// its own header, or a result of another size, is an `Err`. Pure.
    BloscDecompress,
    /// `(data: Bytes, size: Int)` -> `Result[Bytes, Record[StdError]]` (format 116): LZF data (the
    /// HDF5 filter that h5py writes as 32000) decompressed into exactly `size` bytes. Data that
    /// ends early, a match that points before the output, or a result of another size is an
    /// `Err`. Pure.
    LzfDecompress,
    /// `(data: Bytes)` -> `Result[Record[TextMapping], Record[StdError]]` (format 116): the items of a
    /// pickled numpy object array whose items are all texts or `None`, as codes with the shape of
    /// the array (-1 for `None`) and the distinct texts in order of first appearance. Nothing is run
    /// or resolved. A pickle of any other shape, an item that is not a text, or a text that is not
    /// UTF-8 is an `Err` and the caller reads the pickle in full. Pure.
    PickleTexts,
    /// `(data: Bytes)` -> `Result[Bytes, Record[StdError]]` (format 116): one LZO1X stream (the
    /// HDF5 filter 305 PyTables writes) that `LzoDecompress` and the LZO library read back. Pure.
    LzoCompress,
    /// `(data: Bytes, typesize: Int, level: Int, codec: Int, shuffle: Bool)` ->
    /// `Result[Bytes, Record[StdError]]` (format 116): one Blosc 1 chunk (the HDF5 filter 32001
    /// PyTables writes). `codec` is Blosc's compressor code: 0 BloscLZ, 1 LZ4, 2 LZ4HC (written
    /// as LZ4), 3 Snappy, 4 zlib, 5 Zstandard; `level` 1 to 9; `shuffle` byte-shuffles each block
    /// by `typesize`. An argument outside those is an `Err`. Pure.
    BloscCompress,
    /// `(path: Text)` -> `Result[FileWriter, FileError]` (format 116): a new, empty piece file
    /// beside the file `path` will be written to, opened for writing. A link at `path` (a chain
    /// of links, a relative target, a dangling one) is resolved to the file it names, which is
    /// where the piece is made and what `FileFinishPiece` replaces; a loop is an `Err`. The piece
    /// is created exclusively (`O_CREAT | O_EXCL`, named after the file and 48 random bits) with
    /// the mode of the file that is there, or `0666` less the umask, so it is never wider than
    /// the file it will become. Uses the file-write grant (the resolved file must lie in the
    /// granted root) and the `filesystem.write` effect; the browser VM refuses it.
    FileCreatePiece,
    /// `(writer: FileWriter, keep: Bool)` -> `Result[Unit, FileError]` (format 116): ends a piece
    /// made by `FileCreatePiece`. With `keep` the writer is flushed and closed, the name is
    /// checked to still be the file that was made (device and inode of the descriptor), and the
    /// piece is renamed over the file; without it the writer is closed and the piece removed.
    /// Uses the file-write grant and the `filesystem.write` effect; the browser VM refuses it.
    FileFinishPiece,
    /// `(path: Text, start: Int, length: Int)` -> `Result[TextMapping, StdError]` (format 116):
    /// `PickleTexts` for the `length` bytes at `start` of the file `path`, read inside the host and
    /// decoded there, so a pickle may be longer than a `Bytes` value (64 MiB). The path, the grant,
    /// the limits and the `filesystem.read` effect are those of `FsFunction::ReadRange`; what is
    /// read is charged to the allocation limit (a pickle that does not fit stops the run as any
    /// allocation does, so the package checks the length against the file first), and a range that
    /// is cut short, or is not a pickled array of texts, is an `Err` (`E_PICKLE_SHAPE`). The
    /// browser VM refuses it.
    PickleTextsRange,
    /// `(data: Bytes, limits: List[Int], classes: List[Int], shared: List[Text], max_cells: Int)`
    /// -> `Result[XlsxCells, StdError]` (format 118): the cells of one worksheet part of an
    /// `.xlsx` workbook, read with `guion-xml`'s stream reader under the six XML limits, with the
    /// number class of each cell style and the shared strings. Pure.
    XlsxSheet,
    /// `(data: Bytes, limits: List[Int])` -> `Result[List[Text], StdError]` (format 118): the
    /// strings of an `.xlsx` shared-strings part, in order. Pure.
    XlsxSharedStrings,
    /// `(values: Array[f64])` -> `Array[f64]` (format 118): the mean, then the sums of the squares,
    /// cubes and fourth powers of the deviations from it, then the smallest and largest value; all
    /// zero for no values. The sums are added in the order `array_sum` adds. Pure.
    Moments,
    /// `(values: Array[f64], scale: Float64, up: Bool)` -> `Array[f64]` (format 118): numpy's `round`:
    /// with `up` the halves-to-even of `value * scale` divided by `scale`, else that of
    /// `value / scale` multiplied by it; a zero from a negative value keeps its sign. Pure.
    RoundEven,
    /// `(values: Array[f64], valid: Array[bool], largest: Bool)` -> `Array[f64]` (format 118): at each
    /// valid row the largest (or smallest) valid value up to that row, a later tie taking the place of
    /// an earlier one; 0 at a row that is not valid. Pure.
    RunningExtreme,
    /// `(bodies: List[Bytes], plan: Array[i64], kind: Int, limit: Int)` -> `ColumnParts` (format 118): one
    /// column of an Arrow IPC file from the buffers of all its record batches. `plan` holds ten numbers
    /// for each batch: the body, the rows, the nulls, the codec (-1 none, 0 LZ4, 1 Zstandard) and the
    /// offset and length of the validity, value or offset, and data buffers. `kind` is 0 int64, 1
    /// float64, 2 bool, 3 utf8, 4 large utf8; `limit` is the most one buffer may unpack to. `ok` is
    /// false for anything wrong or over a limit. Pure.
    ArrowColumn,
    /// `(document: XmlDocument, nodes: List[Int], attrs_only: Bool, elems_only: Bool,
    /// names_given: Bool, max_cells: Int)` -> `Result[XmlRows, StdError]` (format 118): the names and
    /// cell texts of the row elements of a parsed document, as the frames package's `read_xml` lists
    /// them; nodes that are not elements are passed over. More cells than `max_cells` is an `Err`.
    /// Pure.
    XmlRows,
    /// `(tag, text, parent, first, next, attr_start, attr_count, attr_name, attr_value: the lists
    /// of HtmlNodes, table: Int, displayed_only: Bool, header: List[Int], skiprows: Int,
    /// skip_rows: List[Int], want_links: Bool, max_cells: Int)` -> `Result[HtmlTableCells, StdError]`
    /// (format 118): the cells of one table of a parsed page as the frames package's `read_html`
    /// reads them, or for `table` below 0 the page's `table` elements. Pure.
    HtmlTable,
    /// `(dictionary: List[Text], codes: Array[i64], valid: Array[bool], max_bytes: Int)` ->
    /// `Result[List[Bytes], StdError]` (format 118): the offsets and bytes of a text column as an
    /// Arrow file holds them. Pure.
    ArrowText,
}

impl FramesFunction {
    pub const FIRST_FORMAT: u32 = 113;
    /// The first format of the text and `strftime` functions.
    pub const TEXT_FIRST_FORMAT: u32 = 114;
    /// The first format of the JSON reader, the row writer, the SQLite column functions, the text
    /// cell reader and the HTML reader.
    pub const IO_FIRST_FORMAT: u32 = 115;
    /// The first format of the ORC run-length kernels.
    pub const ORC_FIRST_FORMAT: u32 = 116;
    /// The first format of the HDF5 filter kernels (LZO and Blosc).
    pub const HDF_FIRST_FORMAT: u32 = 116;
    /// The first format of the worksheet scan.
    pub const XLSX_FIRST_FORMAT: u32 = 118;

    /// The first artifact format that has the function.
    pub fn min_format(self) -> u32 {
        match self {
            FramesFunction::TextEntryInts
            | FramesFunction::TextEntryMap
            | FramesFunction::TextEntryMask
            | FramesFunction::TextDictionary
            | FramesFunction::FormatInstants => Self::TEXT_FIRST_FORMAT,
            FramesFunction::JsonReadColumns
            | FramesFunction::RenderRows
            | FramesFunction::SqliteQueryColumns
            | FramesFunction::SqliteInsertColumns
            | FramesFunction::TextParseColumn
            | FramesFunction::HtmlParse
            | FramesFunction::RuntimeLimit
            | FramesFunction::BytesGather
            | FramesFunction::BytesTextColumn
            | FramesFunction::SasExpand
            | FramesFunction::SasPages
            | FramesFunction::NonfiniteRows
            | FramesFunction::BitsUnpack
            | FramesFunction::BitsPack
            | FramesFunction::BytesExpand
            | FramesFunction::F64Blank
            | FramesFunction::InfiniteRows
            | FramesFunction::FiniteFlags => Self::IO_FIRST_FORMAT,
            FramesFunction::OrcRleDecode
            | FramesFunction::OrcByteRleDecode
            | FramesFunction::OrcRleEncode
            | FramesFunction::OrcByteRleEncode
            | FramesFunction::OrcBoolEncode
            | FramesFunction::OrcDecimalsDecode
            | FramesFunction::OrcDecimalsEncode
            | FramesFunction::OrcBloomBuild
            | FramesFunction::OrcDecimalsRange
            | FramesFunction::OrcSpreadI64
            | FramesFunction::OrcSpreadF64 => Self::ORC_FIRST_FORMAT,
            FramesFunction::LzoDecompress
            | FramesFunction::BloscDecompress
            | FramesFunction::LzfDecompress
            | FramesFunction::PickleTexts
            | FramesFunction::LzoCompress
            | FramesFunction::BloscCompress
            | FramesFunction::FileCreatePiece
            | FramesFunction::FileFinishPiece
            | FramesFunction::PickleTextsRange => Self::HDF_FIRST_FORMAT,
            FramesFunction::XlsxSheet
            | FramesFunction::XlsxSharedStrings
            | FramesFunction::ArrowColumn
            | FramesFunction::RunningExtreme
            | FramesFunction::RoundEven
            | FramesFunction::Moments
            | FramesFunction::XmlRows
            | FramesFunction::HtmlTable
            | FramesFunction::ArrowText => Self::XLSX_FIRST_FORMAT,
            _ => Self::FIRST_FORMAT,
        }
    }

    pub const ALL: [FramesFunction; 65] = [
        FramesFunction::TimeLocalDatetime,
        FramesFunction::TimeZoneOffset,
        FramesFunction::TimeParseTimestamps,
        FramesFunction::Lz4FrameCompress,
        FramesFunction::Lz4FrameDecompress,
        FramesFunction::CsvReadColumnsWith,
        FramesFunction::CsvReadColumnsBytes,
        FramesFunction::CsvOpenColumns,
        FramesFunction::CsvNextColumns,
        FramesFunction::ParquetRowGroups,
        FramesFunction::ParquetReadColumnsGroups,
        FramesFunction::FileWriteBytes,
        FramesFunction::TimeParseTimestampWith,
        FramesFunction::TextEntryInts,
        FramesFunction::TextEntryMap,
        FramesFunction::TextEntryMask,
        FramesFunction::TextDictionary,
        FramesFunction::FormatInstants,
        FramesFunction::JsonReadColumns,
        FramesFunction::RenderRows,
        FramesFunction::SqliteQueryColumns,
        FramesFunction::SqliteInsertColumns,
        FramesFunction::TextParseColumn,
        FramesFunction::HtmlParse,
        FramesFunction::RuntimeLimit,
        FramesFunction::BytesGather,
        FramesFunction::BytesTextColumn,
        FramesFunction::SasExpand,
        FramesFunction::SasPages,
        FramesFunction::NonfiniteRows,
        FramesFunction::BitsUnpack,
        FramesFunction::BitsPack,
        FramesFunction::BytesExpand,
        FramesFunction::F64Blank,
        FramesFunction::InfiniteRows,
        FramesFunction::FiniteFlags,
        FramesFunction::OrcRleDecode,
        FramesFunction::OrcByteRleDecode,
        FramesFunction::OrcRleEncode,
        FramesFunction::OrcByteRleEncode,
        FramesFunction::OrcBoolEncode,
        FramesFunction::OrcDecimalsDecode,
        FramesFunction::OrcDecimalsEncode,
        FramesFunction::OrcBloomBuild,
        FramesFunction::OrcDecimalsRange,
        FramesFunction::OrcSpreadI64,
        FramesFunction::OrcSpreadF64,
        FramesFunction::LzoDecompress,
        FramesFunction::BloscDecompress,
        FramesFunction::LzfDecompress,
        FramesFunction::PickleTexts,
        FramesFunction::LzoCompress,
        FramesFunction::BloscCompress,
        FramesFunction::FileCreatePiece,
        FramesFunction::FileFinishPiece,
        FramesFunction::PickleTextsRange,
        FramesFunction::XlsxSheet,
        FramesFunction::XlsxSharedStrings,
        FramesFunction::Moments,
        FramesFunction::RoundEven,
        FramesFunction::RunningExtreme,
        FramesFunction::ArrowColumn,
        FramesFunction::XmlRows,
        FramesFunction::HtmlTable,
        FramesFunction::ArrowText,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every frames function has a code") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(code as usize).copied()
    }

    pub fn op_name(self) -> &'static str {
        match self {
            FramesFunction::TimeLocalDatetime => "TimeLocalDatetime",
            FramesFunction::TimeZoneOffset => "TimeZoneOffset",
            FramesFunction::TimeParseTimestamps => "TimeParseTimestamps",
            FramesFunction::Lz4FrameCompress => "Lz4FrameCompress",
            FramesFunction::Lz4FrameDecompress => "Lz4FrameDecompress",
            FramesFunction::CsvReadColumnsWith => "CsvReadColumnsWith",
            FramesFunction::CsvReadColumnsBytes => "CsvReadColumnsBytes",
            FramesFunction::CsvOpenColumns => "CsvOpenColumns",
            FramesFunction::CsvNextColumns => "CsvNextColumns",
            FramesFunction::ParquetRowGroups => "ParquetRowGroups",
            FramesFunction::ParquetReadColumnsGroups => "ParquetReadColumnsGroups",
            FramesFunction::FileWriteBytes => "FileWriteBytes",
            FramesFunction::TimeParseTimestampWith => "TimeParseTimestampWith",
            FramesFunction::TextEntryInts => "TextEntryInts",
            FramesFunction::TextEntryMap => "TextEntryMap",
            FramesFunction::TextEntryMask => "TextEntryMask",
            FramesFunction::TextDictionary => "TextDictionary",
            FramesFunction::FormatInstants => "FormatInstants",
            FramesFunction::JsonReadColumns => "JsonReadColumns",
            FramesFunction::RenderRows => "RenderRows",
            FramesFunction::SqliteQueryColumns => "SqliteQueryColumns",
            FramesFunction::SqliteInsertColumns => "SqliteInsertColumns",
            FramesFunction::TextParseColumn => "TextParseColumn",
            FramesFunction::HtmlParse => "HtmlParse",
            FramesFunction::RuntimeLimit => "RuntimeLimit",
            FramesFunction::BytesGather => "BytesGather",
            FramesFunction::NonfiniteRows => "NonfiniteRows",
            FramesFunction::BitsUnpack => "BitsUnpack",
            FramesFunction::BitsPack => "BitsPack",
            FramesFunction::BytesExpand => "BytesExpand",
            FramesFunction::F64Blank => "F64Blank",
            FramesFunction::InfiniteRows => "InfiniteRows",
            FramesFunction::FiniteFlags => "FiniteFlags",
            FramesFunction::OrcRleDecode => "OrcRleDecode",
            FramesFunction::OrcByteRleDecode => "OrcByteRleDecode",
            FramesFunction::OrcRleEncode => "OrcRleEncode",
            FramesFunction::OrcByteRleEncode => "OrcByteRleEncode",
            FramesFunction::OrcBoolEncode => "OrcBoolEncode",
            FramesFunction::OrcDecimalsDecode => "OrcDecimalsDecode",
            FramesFunction::OrcDecimalsEncode => "OrcDecimalsEncode",
            FramesFunction::OrcBloomBuild => "OrcBloomBuild",
            FramesFunction::OrcDecimalsRange => "OrcDecimalsRange",
            FramesFunction::OrcSpreadI64 => "OrcSpreadI64",
            FramesFunction::OrcSpreadF64 => "OrcSpreadF64",
            FramesFunction::LzoDecompress => "LzoDecompress",
            FramesFunction::BloscDecompress => "BloscDecompress",
            FramesFunction::LzfDecompress => "LzfDecompress",
            FramesFunction::PickleTexts => "PickleTexts",
            FramesFunction::LzoCompress => "LzoCompress",
            FramesFunction::BloscCompress => "BloscCompress",
            FramesFunction::FileCreatePiece => "FileCreatePiece",
            FramesFunction::FileFinishPiece => "FileFinishPiece",
            FramesFunction::PickleTextsRange => "PickleTextsRange",
            FramesFunction::XlsxSheet => "XlsxSheet",
            FramesFunction::XlsxSharedStrings => "XlsxSharedStrings",
            FramesFunction::ArrowColumn => "ArrowColumn",
            FramesFunction::XmlRows => "XmlRows",
            FramesFunction::HtmlTable => "HtmlTable",
            FramesFunction::ArrowText => "ArrowText",
            FramesFunction::RunningExtreme => "RunningExtreme",
            FramesFunction::RoundEven => "RoundEven",
            FramesFunction::Moments => "Moments",
            FramesFunction::BytesTextColumn => "BytesTextColumn",
            FramesFunction::SasExpand => "SasExpand",
            FramesFunction::SasPages => "SasPages",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Whether the function touches the host's files (and so needs a grant, and is refused by the
    /// browser VM) rather than being a pure function of its operands.
    pub fn needs_host(self) -> bool {
        !matches!(
            self,
            FramesFunction::TimeLocalDatetime
                | FramesFunction::TimeZoneOffset
                | FramesFunction::TimeParseTimestamps
                | FramesFunction::TimeParseTimestampWith
                | FramesFunction::Lz4FrameCompress
                | FramesFunction::Lz4FrameDecompress
                | FramesFunction::CsvReadColumnsBytes
                | FramesFunction::TextEntryInts
                | FramesFunction::TextEntryMap
                | FramesFunction::TextEntryMask
                | FramesFunction::TextDictionary
                | FramesFunction::FormatInstants
                | FramesFunction::JsonReadColumns
                | FramesFunction::RenderRows
                | FramesFunction::TextParseColumn
                | FramesFunction::HtmlParse
                | FramesFunction::RuntimeLimit
                | FramesFunction::BytesGather
                | FramesFunction::BytesTextColumn
                | FramesFunction::SasExpand
                | FramesFunction::SasPages
                | FramesFunction::NonfiniteRows
                | FramesFunction::BitsUnpack
                | FramesFunction::BitsPack
                | FramesFunction::BytesExpand
                | FramesFunction::F64Blank
                | FramesFunction::InfiniteRows
                | FramesFunction::FiniteFlags
                | FramesFunction::OrcRleDecode
                | FramesFunction::OrcByteRleDecode
                | FramesFunction::OrcRleEncode
                | FramesFunction::OrcByteRleEncode
                | FramesFunction::OrcBoolEncode
                | FramesFunction::OrcDecimalsDecode
                | FramesFunction::OrcDecimalsEncode
                | FramesFunction::OrcBloomBuild
                | FramesFunction::OrcDecimalsRange
                | FramesFunction::OrcSpreadI64
                | FramesFunction::OrcSpreadF64
                | FramesFunction::LzoDecompress
                | FramesFunction::BloscDecompress
                | FramesFunction::LzfDecompress
                | FramesFunction::XlsxSheet
                | FramesFunction::XlsxSharedStrings
                | FramesFunction::ArrowColumn
                | FramesFunction::RunningExtreme
                | FramesFunction::RoundEven
                | FramesFunction::Moments
                | FramesFunction::XmlRows
                | FramesFunction::HtmlTable
                | FramesFunction::ArrowText
                | FramesFunction::PickleTexts
                | FramesFunction::LzoCompress
                | FramesFunction::BloscCompress
        )
    }

    pub fn operand_types(self) -> Vec<Type> {
        let instant = Type::Record("Instant".into());
        let options = Type::Map(Box::new(Type::Text));
        let reader = Type::NativeResource("FileReader".into());
        let keys = Type::Record("ParquetKeys".into());
        match self {
            FramesFunction::ArrowColumn => vec![
                Type::List(Box::new(Type::Bytes)),
                Type::Array(ElementType::I64),
                Type::Int,
                Type::Int,
            ],
            FramesFunction::RunningExtreme => vec![
                Type::Array(ElementType::F64),
                Type::Array(ElementType::Bool),
                Type::Bool,
            ],
            FramesFunction::RoundEven => {
                vec![Type::Array(ElementType::F64), Type::Float64, Type::Bool]
            }
            FramesFunction::Moments => vec![Type::Array(ElementType::F64)],
            FramesFunction::TimeLocalDatetime | FramesFunction::TimeZoneOffset => {
                vec![instant, Type::Text]
            }
            FramesFunction::TimeParseTimestamps => {
                vec![Type::List(Box::new(Type::Text)), Type::Text]
            }
            FramesFunction::TimeParseTimestampWith => vec![Type::Text, Type::Text],
            FramesFunction::TextEntryInts => vec![Type::List(Box::new(Type::Text)), Type::Int],
            FramesFunction::TextEntryMap => vec![
                Type::List(Box::new(Type::Text)),
                Type::Int,
                Type::Text,
                Type::Text,
                Type::List(Box::new(Type::Int)),
            ],
            FramesFunction::TextEntryMask => {
                vec![Type::List(Box::new(Type::Text)), Type::Text, Type::Int]
            }
            FramesFunction::TextDictionary => vec![Type::List(Box::new(Type::Text))],
            FramesFunction::FormatInstants => {
                vec![Type::Array(ElementType::I64), Type::Text]
            }
            FramesFunction::Lz4FrameCompress => vec![Type::Bytes],
            FramesFunction::Lz4FrameDecompress => vec![Type::Bytes, Type::Int],
            FramesFunction::CsvReadColumnsWith | FramesFunction::CsvOpenColumns => {
                vec![Type::Text, options]
            }
            FramesFunction::CsvReadColumnsBytes | FramesFunction::JsonReadColumns => {
                vec![Type::Bytes, options]
            }
            FramesFunction::RenderRows => {
                let list = |inner: Type| Type::List(Box::new(inner));
                vec![
                    list(Type::Array(ElementType::I64)),
                    list(Type::Array(ElementType::F64)),
                    list(Type::Array(ElementType::Bool)),
                    list(list(Type::Text)),
                    list(Type::Text),
                ]
            }
            FramesFunction::CsvNextColumns => vec![reader, Type::Int],
            FramesFunction::ParquetRowGroups => vec![Type::Text, keys],
            FramesFunction::ParquetReadColumnsGroups => vec![
                Type::Text,
                Type::List(Box::new(Type::Text)),
                Type::List(Box::new(Type::Int)),
                keys,
            ],
            FramesFunction::FileWriteBytes => {
                vec![Type::NativeResource("FileWriter".into()), Type::Bytes]
            }
            FramesFunction::FileCreatePiece => vec![Type::Text],
            FramesFunction::PickleTextsRange => vec![Type::Text, Type::Int, Type::Int],
            FramesFunction::FileFinishPiece => {
                vec![Type::NativeResource("FileWriter".into()), Type::Bool]
            }
            FramesFunction::TextParseColumn => {
                vec![Type::Text, Type::List(Box::new(Type::Text)), options]
            }
            FramesFunction::HtmlParse => vec![Type::Bytes],
            FramesFunction::XlsxSharedStrings => {
                vec![Type::Bytes, Type::List(Box::new(Type::Int))]
            }
            FramesFunction::XlsxSheet => vec![
                Type::Bytes,
                Type::List(Box::new(Type::Int)),
                Type::List(Box::new(Type::Int)),
                Type::List(Box::new(Type::Text)),
                Type::Int,
            ],
            FramesFunction::RuntimeLimit => vec![Type::Text],
            FramesFunction::ArrowText => vec![
                Type::List(Box::new(Type::Text)),
                Type::Array(ElementType::I64),
                Type::Array(ElementType::Bool),
                Type::Int,
            ],
            FramesFunction::HtmlTable => {
                let ints = || Type::List(Box::new(Type::Int));
                let texts = || Type::List(Box::new(Type::Text));
                vec![
                    texts(),
                    texts(),
                    ints(),
                    ints(),
                    ints(),
                    ints(),
                    ints(),
                    texts(),
                    texts(),
                    Type::Int,
                    Type::Bool,
                    ints(),
                    Type::Int,
                    ints(),
                    Type::Bool,
                    Type::Int,
                ]
            }
            FramesFunction::XmlRows => vec![
                Type::NativeResource("XmlDocument".into()),
                Type::List(Box::new(Type::Int)),
                Type::Bool,
                Type::Bool,
                Type::Bool,
                Type::Int,
            ],
            FramesFunction::BytesGather => vec![
                Type::Bytes,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Bool,
            ],
            FramesFunction::NonfiniteRows => vec![Type::Bytes, Type::Int],
            FramesFunction::F64Blank => vec![Type::Bytes, Type::Int],
            FramesFunction::InfiniteRows => vec![Type::Bytes, Type::Int],
            FramesFunction::FiniteFlags => vec![Type::Bytes, Type::Int],
            FramesFunction::OrcRleDecode => vec![Type::Bytes, Type::Int, Type::Int],
            FramesFunction::OrcByteRleDecode => vec![Type::Bytes, Type::Int],
            FramesFunction::OrcRleEncode => vec![Type::Array(ElementType::I64), Type::Int],
            FramesFunction::OrcByteRleEncode => vec![Type::Bytes],
            FramesFunction::OrcBoolEncode => vec![Type::Array(ElementType::Bool)],
            FramesFunction::OrcDecimalsDecode => vec![
                Type::Bytes,
                Type::Array(ElementType::I64),
                Type::Int,
                Type::Int,
            ],
            FramesFunction::OrcDecimalsEncode => vec![Type::Bytes],
            FramesFunction::OrcDecimalsRange => vec![Type::Bytes, Type::Int],
            FramesFunction::OrcSpreadI64 => vec![
                Type::Array(ElementType::I64),
                Type::Array(ElementType::Bool),
            ],
            FramesFunction::OrcSpreadF64 => vec![
                Type::Array(ElementType::F64),
                Type::Array(ElementType::Bool),
            ],
            FramesFunction::OrcBloomBuild => vec![
                Type::Int,
                Type::Array(ElementType::I64),
                Type::Bytes,
                Type::Array(ElementType::I64),
                Type::Int,
                Type::Int,
            ],
            FramesFunction::LzoDecompress
            | FramesFunction::BloscDecompress
            | FramesFunction::LzfDecompress => {
                vec![Type::Bytes, Type::Int]
            }
            FramesFunction::PickleTexts | FramesFunction::LzoCompress => vec![Type::Bytes],
            FramesFunction::BloscCompress => {
                vec![Type::Bytes, Type::Int, Type::Int, Type::Int, Type::Bool]
            }
            FramesFunction::BitsUnpack => vec![Type::Bytes, Type::Int],
            FramesFunction::BitsPack => vec![Type::Array(ElementType::Bool)],
            FramesFunction::BytesExpand => vec![
                Type::Bytes,
                Type::Array(ElementType::I64),
                Type::Array(ElementType::I64),
            ],
            FramesFunction::BytesTextColumn => vec![
                Type::Bytes,
                Type::Array(ElementType::I64),
                Type::Text,
                Type::Int,
            ],
            FramesFunction::SasExpand => vec![
                Type::Bytes,
                Type::Array(ElementType::I64),
                Type::Array(ElementType::I64),
                Type::Int,
                Type::Int,
            ],
            FramesFunction::SasPages => vec![
                Type::Bytes,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
                Type::Int,
            ],
            FramesFunction::SqliteQueryColumns => vec![
                Type::NativeResource("Transaction".into()),
                Type::Text,
                Type::List(Box::new(Type::Record("SqlValue".into()))),
            ],
            FramesFunction::SqliteInsertColumns => vec![
                Type::NativeResource("Transaction".into()),
                Type::Text,
                Type::List(Box::new(Type::Record("SqlColumn".into()))),
                Type::Int,
            ],
        }
    }

    pub fn arity(self) -> usize {
        operand_count!(self)
    }

    pub fn result_type(self) -> Type {
        let time_error = || Box::new(Type::Record("TimeError".into()));
        let file = |ok: Type| Type::Result(Box::new(ok), Box::new(Type::FileError));
        let columns = || Type::List(Box::new(Type::Record("CsvColumn".into())));
        match self {
            FramesFunction::TimeLocalDatetime => {
                Type::Result(Box::new(Type::Record("LocalDateTime".into())), time_error())
            }
            FramesFunction::TimeZoneOffset => Type::Result(Box::new(Type::Int), time_error()),
            FramesFunction::TimeParseTimestamps => Type::Result(
                Box::new(Type::Record("TimestampBatch".into())),
                time_error(),
            ),
            FramesFunction::TimeParseTimestampWith => {
                Type::Result(Box::new(Type::Record("Instant".into())), time_error())
            }
            FramesFunction::TextEntryInts => Type::Array(ElementType::I64),
            FramesFunction::TextEntryMap | FramesFunction::TextDictionary => {
                Type::Record("TextMapping".into())
            }
            FramesFunction::TextEntryMask => Type::Result(
                Box::new(Type::Array(ElementType::Bool)),
                Box::new(Type::Text),
            ),
            FramesFunction::FormatInstants => {
                Type::Option(Box::new(Type::Record("TextMapping".into())))
            }
            FramesFunction::Lz4FrameCompress => Type::Bytes,
            FramesFunction::Lz4FrameDecompress => Type::Result(
                Box::new(Type::Bytes),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::CsvReadColumnsWith
            | FramesFunction::CsvReadColumnsBytes
            | FramesFunction::TextParseColumn
            | FramesFunction::JsonReadColumns => file(columns()),
            FramesFunction::RenderRows => Type::Text,
            FramesFunction::CsvOpenColumns => file(Type::NativeResource("FileReader".into())),
            FramesFunction::CsvNextColumns => file(Type::Option(Box::new(columns()))),
            FramesFunction::ParquetRowGroups => {
                file(Type::List(Box::new(Type::Record("ParquetRowGroup".into()))))
            }
            FramesFunction::ParquetReadColumnsGroups => {
                file(Type::List(Box::new(Type::Record("ParquetColumn".into()))))
            }
            FramesFunction::FileWriteBytes => file(Type::Unit),
            FramesFunction::FileCreatePiece => file(Type::NativeResource("FileWriter".into())),
            FramesFunction::FileFinishPiece => file(Type::Unit),
            FramesFunction::SqliteQueryColumns => Type::Result(
                Box::new(Type::List(Box::new(Type::Record("SqlColumn".into())))),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::SqliteInsertColumns => Type::Result(
                Box::new(Type::Int),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::HtmlParse => Type::Result(
                Box::new(Type::Record("HtmlNodes".into())),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::XlsxSharedStrings => Type::Result(
                Box::new(Type::List(Box::new(Type::Text))),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::XlsxSheet => Type::Result(
                Box::new(Type::Record("XlsxCells".into())),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::Moments => Type::Array(ElementType::F64),
            FramesFunction::RoundEven => Type::Array(ElementType::F64),
            FramesFunction::RunningExtreme => Type::Array(ElementType::F64),
            FramesFunction::ArrowColumn => Type::Record("ColumnParts".into()),
            FramesFunction::ArrowText => Type::Result(
                Box::new(Type::List(Box::new(Type::Bytes))),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::HtmlTable => Type::Result(
                Box::new(Type::Record("HtmlTableCells".into())),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::XmlRows => Type::Result(
                Box::new(Type::Record("XmlRows".into())),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::RuntimeLimit => Type::Int,
            FramesFunction::BytesGather => Type::Result(
                Box::new(Type::Bytes),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::NonfiniteRows => Type::Array(ElementType::I64),
            FramesFunction::BitsUnpack => Type::Array(ElementType::Bool),
            FramesFunction::BitsPack => Type::Bytes,
            FramesFunction::F64Blank => Type::Bytes,
            FramesFunction::InfiniteRows => Type::Array(ElementType::I64),
            FramesFunction::FiniteFlags => Type::Array(ElementType::Bool),
            FramesFunction::OrcRleDecode => Type::Result(
                Box::new(Type::Array(ElementType::I64)),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::OrcByteRleDecode => Type::Result(
                Box::new(Type::Bytes),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::OrcRleEncode => Type::Bytes,
            FramesFunction::OrcByteRleEncode => Type::Bytes,
            FramesFunction::OrcBoolEncode => Type::Bytes,
            FramesFunction::OrcDecimalsDecode => Type::Result(
                Box::new(Type::Bytes),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::OrcDecimalsEncode => Type::Result(
                Box::new(Type::Bytes),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::OrcSpreadI64 => Type::Result(
                Box::new(Type::Array(ElementType::I64)),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::OrcSpreadF64 => Type::Result(
                Box::new(Type::Array(ElementType::F64)),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::OrcDecimalsRange => Type::Result(
                Box::new(Type::Bytes),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::OrcBloomBuild => Type::Result(
                Box::new(Type::Bytes),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::LzoDecompress
            | FramesFunction::BloscDecompress
            | FramesFunction::LzfDecompress
            | FramesFunction::LzoCompress
            | FramesFunction::BloscCompress => Type::Result(
                Box::new(Type::Bytes),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::PickleTexts | FramesFunction::PickleTextsRange => Type::Result(
                Box::new(Type::Record("TextMapping".into())),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::BytesExpand => Type::Result(
                Box::new(Type::Bytes),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::BytesTextColumn => Type::Result(
                Box::new(Type::Record("TextMapping".into())),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::SasExpand => Type::Result(
                Box::new(Type::Bytes),
                Box::new(Type::Record("StdError".into())),
            ),
            FramesFunction::SasPages => Type::Result(
                Box::new(Type::Array(ElementType::I64)),
                Box::new(Type::Record("StdError".into())),
            ),
        }
    }
}

/// Subprocess and signal operations behind `Op::Process`. `run` needs the host's command grant;
/// codes are part of artifact format 56.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProcessFunction {
    Run,
    Pid,
    SignalPoll,
    /// The number of processor cores the program may use (format 76). Pure; no grant.
    CoreCount,
    /// Starts a granted command without waiting for it (format 76).
    Start,
    /// Reads the next line of a started command's output (format 76).
    Line,
    /// Writes text to a started command's input (format 76).
    Write,
    /// Closes a started command's input (format 76).
    CloseInput,
    /// Waits for a started command to exit (format 76).
    Wait,
    /// Whether an `INT`, `TERM` or `HUP` has arrived in a program that polls for signals (format
    /// 90). Sticky and shared by every thread; does not read the pending signal.
    StopRequested,
}

impl ProcessFunction {
    const ALL: [ProcessFunction; 10] = [
        ProcessFunction::Run,
        ProcessFunction::Pid,
        ProcessFunction::SignalPoll,
        ProcessFunction::CoreCount,
        ProcessFunction::Start,
        ProcessFunction::Line,
        ProcessFunction::Write,
        ProcessFunction::CloseInput,
        ProcessFunction::Wait,
        ProcessFunction::StopRequested,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every process function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            ProcessFunction::Run => "ProcessRun",
            ProcessFunction::Pid => "ProcessPid",
            ProcessFunction::SignalPoll => "ProcessSignalPoll",
            ProcessFunction::CoreCount => "ProcessCoreCount",
            ProcessFunction::Start => "ProcessStart",
            ProcessFunction::Line => "ProcessLine",
            ProcessFunction::Write => "ProcessWrite",
            ProcessFunction::CloseInput => "ProcessCloseInput",
            ProcessFunction::Wait => "ProcessWait",
            ProcessFunction::StopRequested => "ProcessStopRequested",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of operands the function pops (`run` takes command, arguments, standard input).
    pub fn arity(self) -> usize {
        match self {
            ProcessFunction::Run => 3,
            ProcessFunction::Start | ProcessFunction::Write => 2,
            ProcessFunction::Line | ProcessFunction::CloseInput | ProcessFunction::Wait => 1,
            ProcessFunction::Pid
            | ProcessFunction::SignalPoll
            | ProcessFunction::CoreCount
            | ProcessFunction::StopRequested => 0,
        }
    }
}

/// TCP and UDP socket operations behind `Op::Net`. Sockets are integer handles; every call is
/// bounded by a timeout and checked against the host's `host:port` grants. Codes are part of
/// artifact format 57.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NetFunction {
    TcpConnect,
    TcpListen,
    TcpAccept,
    LocalPort,
    Send,
    Recv,
    Close,
    UdpBind,
    UdpSendTo,
    UdpRecvFrom,
    /// The remote address of a connected TCP or TLS socket as `host:port`, IPv6 in brackets
    /// (format 90); needs no grant beyond holding the connection.
    PeerAddress,
}

impl NetFunction {
    const ALL: [NetFunction; 11] = [
        NetFunction::TcpConnect,
        NetFunction::TcpListen,
        NetFunction::TcpAccept,
        NetFunction::LocalPort,
        NetFunction::Send,
        NetFunction::Recv,
        NetFunction::Close,
        NetFunction::UdpBind,
        NetFunction::UdpSendTo,
        NetFunction::UdpRecvFrom,
        NetFunction::PeerAddress,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every socket function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            NetFunction::TcpConnect => "NetTcpConnect",
            NetFunction::TcpListen => "NetTcpListen",
            NetFunction::TcpAccept => "NetTcpAccept",
            NetFunction::LocalPort => "NetLocalPort",
            NetFunction::Send => "NetSend",
            NetFunction::Recv => "NetRecv",
            NetFunction::Close => "NetClose",
            NetFunction::UdpBind => "NetUdpBind",
            NetFunction::UdpSendTo => "NetUdpSendTo",
            NetFunction::UdpRecvFrom => "NetUdpRecvFrom",
            NetFunction::PeerAddress => "NetPeerAddress",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            NetFunction::LocalPort | NetFunction::Close | NetFunction::PeerAddress => 1,
            NetFunction::TcpListen | NetFunction::TcpAccept | NetFunction::UdpBind => 2,
            NetFunction::Send => 2,
            NetFunction::TcpConnect | NetFunction::Recv | NetFunction::UdpRecvFrom => 3,
            NetFunction::UdpSendTo => 4,
        }
    }
}

/// TLS handshakes behind `Op::Tls`. Both return a socket handle that the `Op::Net` send, receive,
/// port and close functions then accept. Codes are part of artifact format 58.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TlsFunction {
    Connect,
    Accept,
    /// Format 61: a client that presents a certificate (mutual TLS).
    ConnectIdentity,
    /// Format 61: a server that requires and verifies a client certificate.
    AcceptVerified,
}

impl TlsFunction {
    const ALL: [TlsFunction; 4] = [
        TlsFunction::Connect,
        TlsFunction::Accept,
        TlsFunction::ConnectIdentity,
        TlsFunction::AcceptVerified,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every TLS function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form.
    pub fn op_name(self) -> &'static str {
        match self {
            TlsFunction::Connect => "TlsConnect",
            TlsFunction::Accept => "TlsAccept",
            TlsFunction::ConnectIdentity => "TlsConnectIdentity",
            TlsFunction::AcceptVerified => "TlsAcceptVerified",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    /// Number of operands the function pops.
    pub fn arity(self) -> usize {
        match self {
            TlsFunction::Connect | TlsFunction::Accept => 4,
            TlsFunction::ConnectIdentity => 6,
            TlsFunction::AcceptVerified => 5,
        }
    }

    /// The first artifact format that has this function.
    pub fn format_version(self) -> u32 {
        match self {
            TlsFunction::Connect | TlsFunction::Accept => 58,
            TlsFunction::ConnectIdentity | TlsFunction::AcceptVerified => 61,
        }
    }
}

/// The list, map and Set functions behind `Op::Collection` and `Op::CollectionLocal` (artifact
/// format 117). Codes are part of the format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CollectionFunction {
    /// `list_insert(xs, i, value) -> List[T]`, `i` from 0 to `len(xs)`.
    ListInsert,
    /// `list_remove(xs, i) -> List[T]`: the list without the item at `i`.
    ListRemove,
    /// `map_remove(m, key)`: the map without `key`; the same map when it has no such key.
    MapRemove,
    /// `map_values(m)` of a `Map[Text, T]`, in the order of its keys.
    MapValues,
    /// The keys of a `Map[Int, T]` as a `List[Int]`, ascending.
    IntMapKeys,
    /// `map_values(m)` of a `Map[Int, T]`, in ascending key order.
    IntMapValues,
    /// The item of a list or map at an index or key, moved out of the local that holds it, so
    /// an update inside it (`set grid[i][j] = v`) copies nothing. The instructions that follow
    /// put it back; only the local form exists.
    TakeItem,
    /// `set_of(xs)`: the keys of a set, a map from each item's text to `true`. The record that
    /// is the set is made by the instruction after it.
    SetFromList,
    /// The `set_` functions, on a set record.
    SetAdd,
    SetRemove,
    SetUnion,
    SetIntersection,
    SetDifference,
}

impl CollectionFunction {
    pub const ALL: [CollectionFunction; 13] = [
        CollectionFunction::ListInsert,
        CollectionFunction::ListRemove,
        CollectionFunction::MapRemove,
        CollectionFunction::MapValues,
        CollectionFunction::IntMapKeys,
        CollectionFunction::IntMapValues,
        CollectionFunction::TakeItem,
        CollectionFunction::SetFromList,
        CollectionFunction::SetAdd,
        CollectionFunction::SetRemove,
        CollectionFunction::SetUnion,
        CollectionFunction::SetIntersection,
        CollectionFunction::SetDifference,
    ];

    pub fn code(self) -> u8 {
        Self::ALL
            .iter()
            .position(|candidate| *candidate == self)
            .expect("every collection function is listed") as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    /// The instruction name used by builtin catalogs and the textual bytecode form. The form
    /// that updates a local in place is the same name with `Local` after it.
    pub fn op_name(self) -> &'static str {
        match self {
            CollectionFunction::ListInsert => "ListInsert",
            CollectionFunction::ListRemove => "ListRemove",
            CollectionFunction::MapRemove => "MapRemove",
            CollectionFunction::MapValues => "MapValues",
            CollectionFunction::IntMapKeys => "IntMapKeys",
            CollectionFunction::IntMapValues => "IntMapValues",
            CollectionFunction::TakeItem => "TakeItem",
            CollectionFunction::SetFromList => "SetFromList",
            CollectionFunction::SetAdd => "SetAdd",
            CollectionFunction::SetRemove => "SetRemove",
            CollectionFunction::SetUnion => "SetUnion",
            CollectionFunction::SetIntersection => "SetIntersection",
            CollectionFunction::SetDifference => "SetDifference",
        }
    }

    pub fn local_op_name(self) -> &'static str {
        match self {
            CollectionFunction::ListInsert => "ListInsertLocal",
            CollectionFunction::ListRemove => "ListRemoveLocal",
            CollectionFunction::MapRemove => "MapRemoveLocal",
            CollectionFunction::MapValues => "MapValuesLocal",
            CollectionFunction::IntMapKeys => "IntMapKeysLocal",
            CollectionFunction::IntMapValues => "IntMapValuesLocal",
            CollectionFunction::TakeItem => "TakeItemLocal",
            CollectionFunction::SetFromList => "SetFromListLocal",
            CollectionFunction::SetAdd => "SetAddLocal",
            CollectionFunction::SetRemove => "SetRemoveLocal",
            CollectionFunction::SetUnion => "SetUnionLocal",
            CollectionFunction::SetIntersection => "SetIntersectionLocal",
            CollectionFunction::SetDifference => "SetDifferenceLocal",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.op_name() == name)
    }

    pub fn from_local_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .copied()
            .find(|candidate| candidate.updates_local() && candidate.local_op_name() == name)
    }

    /// The name of the builtin the function implements, used in error messages.
    pub fn builtin_name(self) -> &'static str {
        match self {
            CollectionFunction::ListInsert => "list_insert",
            CollectionFunction::ListRemove => "list_remove",
            CollectionFunction::MapRemove => "map_remove",
            CollectionFunction::MapValues | CollectionFunction::IntMapValues => "map_values",
            CollectionFunction::IntMapKeys => "map_keys",
            CollectionFunction::TakeItem => "set",
            CollectionFunction::SetFromList => "set_of",
            CollectionFunction::SetAdd => "set_add",
            CollectionFunction::SetRemove => "set_remove",
            CollectionFunction::SetUnion => "set_union",
            CollectionFunction::SetIntersection => "set_intersection",
            CollectionFunction::SetDifference => "set_difference",
        }
    }

    /// Number of operands `Op::Collection` pops; `Op::CollectionLocal` takes the first from its
    /// local and pops the rest.
    pub fn arity(self) -> usize {
        match self {
            CollectionFunction::ListInsert => 3,
            CollectionFunction::ListRemove
            | CollectionFunction::MapRemove
            | CollectionFunction::TakeItem
            | CollectionFunction::SetAdd
            | CollectionFunction::SetRemove
            | CollectionFunction::SetUnion
            | CollectionFunction::SetIntersection
            | CollectionFunction::SetDifference => 2,
            CollectionFunction::MapValues
            | CollectionFunction::IntMapKeys
            | CollectionFunction::IntMapValues
            | CollectionFunction::SetFromList => 1,
        }
    }

    /// Whether the function has a form that updates a local in place (`Op::CollectionLocal`).
    pub fn updates_local(self) -> bool {
        matches!(
            self,
            CollectionFunction::ListInsert
                | CollectionFunction::ListRemove
                | CollectionFunction::MapRemove
                | CollectionFunction::TakeItem
                | CollectionFunction::SetAdd
                | CollectionFunction::SetRemove
                | CollectionFunction::SetUnion
                | CollectionFunction::SetIntersection
                | CollectionFunction::SetDifference
        )
    }
}

/// A list, map, record, `Option`, `Result` or long text worked out when the program was built.
/// Every instruction that uses it shares the one value; an update of a copy copies it first.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Constant {
    pub ty: Type,
    pub value: Value,
    pub extent: ValueExtent,
}

impl Constant {
    pub fn new(ty: Type, value: Value) -> Self {
        let mut extent = ValueExtent::default();
        extent.add(&value);
        Self { ty, value, extent }
    }
}

impl Op {
    /// Calls `found` with every text the instruction holds: a literal, or any text in a constant.
    /// Static readers of a program's URLs and paths look here.
    pub fn each_literal_text(&self, found: &mut impl FnMut(&str)) {
        fn walk(value: &Value, found: &mut impl FnMut(&str)) {
            match value {
                Value::Text(text) => found(text),
                Value::List(items) => items.iter().for_each(|item| walk(item, found)),
                Value::Map(items) => {
                    let mut entries: Vec<_> = items.iter_unordered().collect();
                    entries.sort_by(|left, right| left.0.cmp(right.0));
                    for (key, item) in entries {
                        found(key);
                        walk(item, found);
                    }
                }
                Value::Record(_, fields) => fields.iter().for_each(|field| walk(field, found)),
                Value::SomeOf(inner) | Value::OkOf(inner) | Value::ErrOf(inner) => {
                    walk(&inner.get(), found)
                }
                _ => {}
            }
        }
        match self {
            Op::Const(value) => walk(value, found),
            Op::Constant(constant) => walk(&constant.value, found),
            _ => {}
        }
    }
}

/// The largest list or map, the longest text and the longest integer anywhere in a value, so
/// that a runtime's limits are checked without walking it again at each use.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ValueExtent {
    pub collection_items: usize,
    pub text_bytes: usize,
    pub integer_digits: usize,
}

impl ValueExtent {
    fn add(&mut self, value: &Value) {
        match value {
            Value::Int(int) => self.integer_digits = self.integer_digits.max(int.digit_count()),
            Value::Text(text) => self.text_bytes = self.text_bytes.max(text.len()),
            Value::List(items) => {
                self.collection_items = self.collection_items.max(items.len());
                items.iter().for_each(|item| self.add(item));
            }
            Value::Float64List(items) => {
                self.collection_items = self.collection_items.max(items.len());
            }
            Value::Map(items) => {
                self.collection_items = self.collection_items.max(items.len());
                for (key, item) in items.iter_unordered() {
                    self.text_bytes = self.text_bytes.max(key.len());
                    self.add(item);
                }
            }
            Value::Record(_, fields) => fields.iter().for_each(|field| self.add(field)),
            Value::SomeOf(inner) | Value::OkOf(inner) | Value::ErrOf(inner) => {
                self.add(&inner.get())
            }
            _ => {}
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Op {
    /// A list, map or Set function (format 117).
    Collection(CollectionFunction),
    /// The same on the collection in a local, updated in place when nothing else holds it
    /// (format 117): the other operands are popped.
    CollectionLocal(CollectionFunction, usize),
    /// The library's ways of showing values (format 117).
    Show(ShowFunction),
    /// The value on the stack in the format spec of an f-text hole, as Text (format 117).
    Format(String),
    /// `assert` of a comparison: pops the `Bool` it gave, then the right and left operands, and
    /// raises `R_ASSERTION` with both when the `Bool` is false. Passing takes no branch.
    AssertValues,
    /// A failed `assert` that says more than that it failed (format 117): pops the message when
    /// `message` is set, then the right and left operands of the comparison when `operands` is,
    /// and always raises `R_ASSERTION`. It leaves nothing: the code after it is where a passing
    /// `assert` jumps to.
    AssertFail {
        operands: bool,
        message: bool,
    },
    Const(Value),
    /// Pushes a value built at compile time, shared and not copied (format 117).
    Constant(Box<Constant>),
    Load(usize),
    Store(usize),
    Pop,
    Add,
    Subtract,
    Multiply,
    Negate,
    Not,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Jump(usize),
    JumpIfFalse(usize),
    Call(usize, usize),
    Print,
    PrintErr,
    Return,
    Length,
    Index,
    MakeList(usize),
    MakeMap(usize),
    MakeTypedList(Type),
    MakeTypedMap(Type),
    MapKeys,
    MapSet,
    MapRecordGet(usize, usize, bool),
    MapRecordSet(usize, usize, bool),
    MapHas,
    ListPush,
    ListPushLocal(usize),
    ListSet,
    ListSetLocal(usize),
    Divide,
    FloatSqrt,
    JsonAsFloat,
    IntegerDivide,
    FloorDivide,
    Remainder,
    MakeRecord(usize, usize),
    GetField(usize, usize),
    ParallelMap(usize),
    ReadText,
    WriteText,
    WriteTextAtomic,
    ReadBytes,
    WriteBytes,
    Args,
    ArgsFrom,
    Assert,
    IsOk,
    Unwrap,
    GetError,
    TaskIndex,
    TaskCode,
    TaskMessage,
    PythonCall(usize, usize),
    PythonCallKw(usize, usize, Vec<String>),
    HostCall(usize, usize),
    HttpGet,
    JsonParse,
    JsonStringify,
    JsonStringifyPairs,
    JsonNull,
    JsonBool,
    JsonInt,
    JsonFloat,
    JsonText,
    JsonArray,
    JsonObject,
    JsonPush,
    JsonSet,
    JsonGet,
    JsonIndex,
    JsonHas,
    JsonLength,
    JsonAsText,
    JsonAsInt,
    JsonAsBool,
    JsonIsNull,
    JsonIntColumn,
    JsonTextCategories,
    JsonAsIntList,
    JsonProjectColumns,
    JsonTextCategoriesValues,
    JsonPushLocal(usize),
    JsonSetLocal(usize),
    JsonErrorMessage,
    JsonErrorLine,
    JsonErrorColumn,
    JsonErrorCode,
    FileErrorCode,
    FileErrorMessage,
    FileErrorLine,
    FileErrorColumn,
    HttpErrorCode,
    HttpErrorMessage,
    MakeNone,
    MakeSome,
    IsSome,
    MakeOk,
    MakeErr,
    TryResult,
    HttpRequest,
    HttpRequestWithTimeout,
    HttpRequestBytes,
    Environment,
    TextChars,
    TextSlice,
    TextJoin,
    TextFind,
    TextSplit,
    TextReplace,
    TextTrim,
    Math(MathFunction),
    Codec(CodecFunction),
    Fs(FsFunction),
    Regex(RegexFunction),
    /// `std:xml` (format 105).
    Xml(XmlFunction),
    /// `std:html` (format 118).
    Html(HtmlFunction),
    /// Reading PDF files, office documents and images (format 118).
    Document(DocumentFunction),
    /// Legacy text decoding and quoted-printable (format 105).
    Charset(CharsetFunction),
    /// `std:parquet` with keys and nested columns (format 112).
    Parquet(ParquetFunction),
    /// Runtime support for the frames package (format 113).
    Frames(FramesFunction),
    Zstd(ZstdFunction),
    Brotli(BrotliFunction),
    Deflate(DeflateFunction),
    Archive(ArchiveFunction),
    Bzip2(Bzip2Function),
    Xz(XzFunction),
    Process(ProcessFunction),
    Net(NetFunction),
    Tls(TlsFunction),
    Array(ArrayFunction, ElementType),
    List(ListFunction),
    ArraySetLocal(usize),
    CsvReadColumns,
    SortNatural,
    SortByKey(usize),
    MakeFn(usize),
    MakeClosure(usize, usize),
    CallFn(usize),
    HigherOrder(HigherOrderKind),
    TogetherEnter,
    TogetherExit,
    TaskWait,
    TaskWaitWithin,
    ChannelNew(Type),
    ChannelSend,
    ChannelReceive,
    ChannelClose,
    FirstReady(usize),
    FirstValue(usize),
    StdinReadLine,
    StdinReadAll,
    Crypto(CryptoFunction),
    Sleep,
    TextLower,
    TextUpper,
    JsonKeys,
    JsonKeysInOrder,
    FileOpenWriter,
    FileWrite,
    FileCloseWriter,
    ZstdCompress,
    ZstdDecompress,
    SnappyCompress,
    SnappyDecompress,
    Lz4Compress,
    Lz4Decompress,
    ParquetSchema,
    ParquetRows,
    ParquetReadColumns,
    ParquetReadColumnsBytes,
    ParquetWriteColumns,
    JsonStringifyPretty,
    JsonStringifyWith,
    JsonReformat,
    JsonKeysOrdered,
    TomlParseWith,
    TomlGetJson,
    TomlPutJson,
    TomlRemove,
    TomlFromJson,
    TomlKind,
    TomlGetFloat,
    TomlGetDatetime,
    TomlPutFloat,
    TomlPutDatetime,
    TomlVersion,
    TomlLen,
    TomlGetInstant,
    UnicodeCase,
    UnicodeIsNormalized,
    UnicodeSegments,
    UnicodeWidth,
    UnicodeProperty,
    UnicodeFlag,
    UnicodeLookup,
    UnicodeCompare,
    UnicodeSortKey,
    UnicodeCaselessEq,
    UnicodeVersion,
    UnicodeLocales,
    UnicodeBidiLevels,
    UnicodeBidiReorder,
    IntToTextRadix,
    TextParseIntRadix,
    TomlGetTextList,
    TomlKeys,
    RandomBytes,
    SqliteBeginRead,
    LogAppend,
    LogDefaultLevel,
    GzipCompress,
    GzipDecompress,
    ZlibCompress,
    ZlibDecompress,
    YamlParse,
    IntToFloat,
    FloatToInt,
    NumberToText,
    RandomMix,
    RandomSeed,
    RandomAdvance,
    RandomBits,
    RandomUnitFloat,
    RandomBelow,
    BytesFromInts,
    BytesFromText,
    BytesJoin,
    Float64Bits,
    FileOpenLines,
    FileNextLine,
    FileClose,
    CsvOpen,
    CsvNext,
    CsvEncode,
    JsonTryGet,
    JsonTryIndex,
    JsonTryText,
    JsonTryInt,
    JsonTryBool,
    JsonTryFloat,
    JsonTryGetText,
    JsonTryGetInt,
    TimeParseDate,
    TimeParseTimestamp,
    TimeFormatUtc,
    UnixTimeMs,
    TimeTodayLocal,
    TimeResolveLocal,
    TimeZoneDataVersion,
    SemVerParse,
    SemVerCompare,
    CliParse,
    FsWalk,
    ListGetOption,
    MapGetOption,
    TextParseInt,
    TextParseFloat,
    SortBy(usize),
    SortByIntKey(usize),
    MergeSortedByIntKey(usize),
    TextCaseFold,
    TextCollapseWhitespace,
    TextNormalize,
    CryptoHmacSha256,
    CryptoVerifyHmacSha256,
    SqliteOpen,
    SqliteBegin,
    SqliteExecute,
    SqliteQuery,
    SqliteCommit,
    SqliteRollback,
    SqliteClose,
    TomlParse,
    TomlHas,
    TomlGetText,
    TomlGetInt,
    TomlGetBool,
    TomlPutText,
    TomlPutInt,
    TomlPutBool,
    TomlRender,
    CalendarParse,
    HttpResponseText,
    HttpResponseJson,
    TimeFormatUtcDate,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instruction {
    pub op: Op,
    pub span: Span,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub name: String,
    pub parameters: Vec<Type>,
    pub result: Type,
    pub local_count: usize,
    pub code: Vec<Instruction>,
}

/// What provides an external function (artifact format 95). Every external in a format 94 or
/// earlier artifact is `Python`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExternalKind {
    /// `extern python "module:callable"`: `module` and `callable` name a Python callable.
    #[default]
    Python,
    /// `extern host "namespace:function"`: the application embedding Guion provides it.
    /// `module` holds the namespace and `callable` the function.
    Host,
}

impl ExternalKind {
    fn tag(self) -> u8 {
        match self {
            ExternalKind::Python => 0,
            ExternalKind::Host => 1,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExternalFunction {
    pub kind: ExternalKind,
    pub name: String,
    pub module: String,
    pub callable: String,
    pub parameter_names: Vec<String>,
    pub parameters: Vec<Type>,
    pub result: Type,
}

/// The first artifact format with `Op::Html`.
pub const HTML_FIRST_FORMAT: u32 = 118;

/// `std:html` operations behind `Op::Html` (artifact format 118, written in group 25 of tag 254), run
/// by `guion-html`. All are pure. Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HtmlFunction {
    /// `(source: Bytes, context: Text, sniff: Bool, limits: List[Int])` ->
    /// `Result[Record[HtmlDocument], Record[StdError]]`: a document, or with a context element the
    /// fragment `innerHTML` would read.
    Read,
    /// `(source: Text, context: Text, links: Bool, images: Bool, bullet: Text, quote: Text)` ->
    /// `Result[Text, Record[StdError]]`: the page as plain text.
    InnerText,
    /// `(source: Text, elements: List[Text], attributes: List[Text], schemes: List[Text],
    /// data_images: Bool, remote_images: Bool, styles: Bool)` ->
    /// `Result[Record[HtmlSanitized], Record[StdError]]`.
    Sanitize,
    /// `(text: Text, in_attribute: Bool)` -> `Text`: character references replaced.
    Decode,
    /// `(text: Text)` -> `Text`: written in ASCII with character references.
    Encode,
}

impl HtmlFunction {
    pub const ALL: [Self; 5] = [
        Self::Read,
        Self::InnerText,
        Self::Sanitize,
        Self::Decode,
        Self::Encode,
    ];

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    pub fn op_name(self) -> &'static str {
        match self {
            Self::Read => "HtmlRead",
            Self::InnerText => "HtmlInnerText",
            Self::Sanitize => "HtmlSanitize",
            Self::Decode => "HtmlDecode",
            Self::Encode => "HtmlEncode",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|function| function.op_name() == name)
    }

    /// The operand types, in push order.
    pub fn operand_types(self) -> Vec<Type> {
        let (t, b) = (Type::Text, Type::Bool);
        let texts = Type::List(Box::new(Type::Text));
        match self {
            Self::Read => vec![Type::Bytes, t, b, Type::List(Box::new(Type::Int))],
            Self::InnerText => vec![t.clone(), t.clone(), b.clone(), b, t.clone(), t],
            Self::Sanitize => vec![
                t,
                texts.clone(),
                texts.clone(),
                texts,
                b.clone(),
                b.clone(),
                b,
            ],
            Self::Decode => vec![t, b],
            Self::Encode => vec![t],
        }
    }

    pub fn arity(self) -> usize {
        operand_count!(self)
    }

    /// The type the function pushes.
    pub fn result_type(self) -> Type {
        let fallible =
            |ok: Type| Type::Result(Box::new(ok), Box::new(Type::Record("StdError".into())));
        match self {
            Self::Read => fallible(Type::Record("HtmlDocument".into())),
            Self::InnerText => fallible(Type::Text),
            Self::Sanitize => fallible(Type::Record("HtmlSanitized".into())),
            Self::Decode | Self::Encode => Type::Text,
        }
    }
}

/// The first artifact format with `Op::Document`.
pub const DOCUMENT_FIRST_FORMAT: u32 = 118;
/// `unicode_bidi_levels` and `unicode_bidi_reorder`.
pub const BIDI_FIRST_FORMAT: u32 = 118;

/// The `std:pdf` reader, `std:document` and `std:image` behind `Op::Document` (artifact format
/// 118, written in group 26 of tag 254), run by `guion-pdf`, `guion-office` and `guion-image`.
/// All are pure. Codes are append-only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DocumentFunction {
    /// `(data: Bytes, password: Text, parts: Int, first: Int, count: Int, limits: List[Int])` ->
    /// `Result[Record[PdfContent], Record[StdError]]`: what a PDF says. `parts` adds 1 for page
    /// text, 2 for positioned runs and 4 for the outline; pages are counted from 0, and a count
    /// of 0 is all of them from `first`.
    PdfRead,
    /// `(data: Bytes, format: Text, parts: Int, limits: List[Int])` ->
    /// `Result[Record[Document], Record[StdError]]`: an office document as blocks. `format` is
    /// "" to tell from the bytes; `parts` 1 lists tracked changes.
    DocumentRead,
    /// `(data: Bytes)` -> `Record[RtfText]`: the words of an RTF text, or the HTML inside it.
    RtfText,
    /// `(data: Bytes)` -> `Result[Record[ImageInfo], Record[StdError]]`: what a picture's header
    /// says.
    ImageProbe,
    /// `(data: Bytes, parts: Int, max_pixels: Int)` ->
    /// `Result[List[Record[ImageFrame]], Record[StdError]]`: a picture's pixels. `parts` adds 1
    /// to turn it as its Exif orientation says and 2 for every frame or page; `max_pixels` 0 is
    /// the most the instance's limits allow.
    ImageRead,
    /// `(data: Bytes)` -> `Result[Record[ImageMetadata], Record[StdError]]`.
    ImageMetadata,
    /// `(frames: List[Record[ImageFrame]], format: Text, options: List[Int])` ->
    /// `Result[Bytes, Record[StdError]]`: a PNG, JPEG, GIF, BMP or TIFF.
    ImageEncode,
    /// `(image: Record[Image], operation: Text, detail: Text, arguments: List[Int])` ->
    /// `Result[Record[Image], Record[StdError]]`: "convert", "crop", "resize", "rotate",
    /// "flip" or "alpha".
    ImageTransform,
}

impl DocumentFunction {
    pub const ALL: [Self; 8] = [
        Self::PdfRead,
        Self::DocumentRead,
        Self::RtfText,
        Self::ImageProbe,
        Self::ImageRead,
        Self::ImageMetadata,
        Self::ImageEncode,
        Self::ImageTransform,
    ];

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    pub fn op_name(self) -> &'static str {
        match self {
            Self::PdfRead => "PdfRead",
            Self::DocumentRead => "DocumentRead",
            Self::RtfText => "RtfText",
            Self::ImageProbe => "ImageProbe",
            Self::ImageRead => "ImageRead",
            Self::ImageMetadata => "ImageMetadata",
            Self::ImageEncode => "ImageEncode",
            Self::ImageTransform => "ImageTransform",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|function| function.op_name() == name)
    }

    /// The operand types, in push order.
    pub fn operand_types(self) -> Vec<Type> {
        let limits = Type::List(Box::new(Type::Int));
        match self {
            Self::PdfRead => vec![
                Type::Bytes,
                Type::Text,
                Type::Int,
                Type::Int,
                Type::Int,
                limits,
            ],
            Self::DocumentRead => vec![Type::Bytes, Type::Text, Type::Int, limits],
            Self::RtfText | Self::ImageProbe | Self::ImageMetadata => vec![Type::Bytes],
            Self::ImageRead => vec![Type::Bytes, Type::Int, Type::Int],
            Self::ImageEncode => vec![
                Type::List(Box::new(Type::Record("ImageFrame".into()))),
                Type::Text,
                limits,
            ],
            Self::ImageTransform => {
                vec![Type::Record("Image".into()), Type::Text, Type::Text, limits]
            }
        }
    }

    pub fn arity(self) -> usize {
        operand_count!(self)
    }

    /// The type the function pushes.
    pub fn result_type(self) -> Type {
        let or_error =
            |ok: Type| Type::Result(Box::new(ok), Box::new(Type::Record("StdError".into())));
        let fallible = |ok: &str| or_error(Type::Record(ok.into()));
        match self {
            Self::ImageProbe => fallible("ImageInfo"),
            Self::ImageRead => or_error(Type::List(Box::new(Type::Record("ImageFrame".into())))),
            Self::ImageMetadata => fallible("ImageMetadata"),
            Self::ImageEncode => or_error(Type::Bytes),
            Self::ImageTransform => fallible("Image"),
            Self::PdfRead => fallible("PdfContent"),
            Self::DocumentRead => fallible("Document"),
            Self::RtfText => Type::Record("RtfText".into()),
        }
    }
}

/// The first artifact format with `Op::Show`, `Op::Format`, `Op::AssertFail` and enum variants.
pub const SHOW_FIRST_FORMAT: u32 = 117;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShowFunction {
    /// `to_text(value)`: the text `print` shows.
    ToText,
    /// `format_float(value, decimals)`.
    FormatFloat,
    /// `text_repeat(text, count)`.
    TextRepeat,
    /// `text_pad_left(text, width)`.
    TextPadLeft,
    /// `text_pad_right(text, width)`.
    TextPadRight,
}

impl ShowFunction {
    pub const ALL: [Self; 5] = [
        Self::ToText,
        Self::FormatFloat,
        Self::TextRepeat,
        Self::TextPadLeft,
        Self::TextPadRight,
    ];

    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.get(usize::from(code)).copied()
    }

    pub fn op_name(self) -> &'static str {
        match self {
            Self::ToText => "ToText",
            Self::FormatFloat => "FormatFloat",
            Self::TextRepeat => "TextRepeat",
            Self::TextPadLeft => "TextPadLeft",
            Self::TextPadRight => "TextPadRight",
        }
    }

    pub fn from_op_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|function| function.op_name() == name)
    }

    pub fn arity(self) -> usize {
        match self {
            Self::ToText => 1,
            _ => 2,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RecordField {
    pub name: String,
    pub ty: Type,
    /// Data labels the field carries (`first_name: Text labelled youth_record`), artifact format
    /// 106. They have no effect when the program runs; the data-terms flow analysis reads them.
    pub labels: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct RecordDefinition {
    /// The name, which for an `enum` also carries the variants (format 117).
    pub name: RecordName,
    pub fields: Vec<RecordField>,
}

/// Unlike `RecordName`, two definitions are equal only when their variants are too.
impl PartialEq for RecordDefinition {
    fn eq(&self, other: &Self) -> bool {
        self.name == other.name
            && self.name.variants() == other.name.variants()
            && self.fields == other.fields
    }
}

impl Eq for RecordDefinition {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceLimits {
    pub instruction_limit: u64,
    pub allocation_limit_bytes: usize,
    pub call_depth_limit: usize,
    pub output_limit_bytes: usize,
    pub max_integer_digits: usize,
    pub max_text_bytes: usize,
    pub max_collection_items: usize,
    pub max_parallelism: usize,
    pub max_file_bytes: usize,
}

/// A package linked into a build: its name, exact version and content hash (artifact format 60).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackageIdentity {
    pub name: String,
    pub version: String,
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildMetadata {
    pub metadata_schema_version: u32,
    pub compiler_version: String,
    pub target: String,
    pub source_sha256: Option<String>,
    pub dependency_lock_sha256: Option<String>,
    pub resource_limits: ResourceLimits,
    /// Packages the program links, recorded from format 60; empty before then.
    pub packages: Vec<PackageIdentity>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Artifact {
    pub format_version: u32,
    pub build_metadata: Option<BuildMetadata>,
    /// Digest of source bytes used by the compiler; serialized only in build metadata.
    pub compiled_source_sha256: Option<String>,
    pub source_name: String,
    pub sources: Vec<String>,
    pub entry: String,
    pub functions: Vec<Function>,
    pub externals: Vec<ExternalFunction>,
    pub records: Vec<RecordDefinition>,
}

impl Artifact {
    /// A copy with `Map[Int, T]` erased to `Map[Text, T]` everywhere a type is written; the
    /// verifier checks this form, since both maps are one runtime value.
    pub fn without_int_maps(&self) -> Artifact {
        let mut erased = self.clone();
        for record in &mut erased.records {
            for field in &mut record.fields {
                field.ty = field.ty.without_int_map();
            }
        }
        for external in &mut erased.externals {
            external.parameters = external
                .parameters
                .iter()
                .map(Type::without_int_map)
                .collect();
            external.result = external.result.without_int_map();
        }
        for function in &mut erased.functions {
            function.parameters = function
                .parameters
                .iter()
                .map(Type::without_int_map)
                .collect();
            function.result = function.result.without_int_map();
            for instruction in &mut function.code {
                match &mut instruction.op {
                    Op::MakeTypedList(ty) | Op::MakeTypedMap(ty) => *ty = ty.without_int_map(),
                    Op::Constant(constant) => constant.ty = constant.ty.without_int_map(),
                    _ => {}
                }
            }
        }
        erased
    }

    /// Whether any written type is or holds a `Map[Int, T]`.
    pub fn uses_int_map(&self) -> bool {
        artifact_uses_int_map(self)
    }

    /// Whether the artifact declares any `extern python` function.
    pub fn has_python_externals(&self) -> bool {
        self.externals
            .iter()
            .any(|external| external.kind == ExternalKind::Python)
    }

    pub const CURRENT_VERSION: u32 = 118;
    pub fn entry(&self) -> &str {
        &self.entry
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>, ArtifactError> {
        if !(14..=Self::CURRENT_VERSION).contains(&self.format_version) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                format!("unsupported artifact format {}", self.format_version),
            ));
        }
        if self.format_version < 17 && artifact_uses_bytes(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "Bytes values and byte host operations require artifact format 17",
            ));
        }
        if self.format_version < 18 && artifact_uses_python_keywords(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "Python keyword calls require artifact format 18",
            ));
        }
        if self.format_version < 19 && artifact_uses_http(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "HTTP host calls require artifact format 19",
            ));
        }
        if self.format_version < 20 && artifact_uses_json_construction(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "JSON construction operations require artifact format 20",
            ));
        }
        if self.format_version < 21 && artifact_uses_atomic_text_write(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "atomic text replacement requires artifact format 21",
            ));
        }
        if self.format_version < 22 && artifact_uses_args_from(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "args_from requires artifact format 22",
            ));
        }
        if self.format_version < 23 && artifact_uses_http_request(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "general HTTP requests require artifact format 23",
            ));
        }
        if self.format_version < 24 && artifact_uses_environment(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "environment access requires artifact format 24",
            ));
        }
        if self.format_version < 25 && artifact_uses_typed_empty_collections(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "typed empty collection literals require artifact format 25",
            ));
        }
        if self.format_version < 26 && artifact_uses_list_updates_or_float_sqrt(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "immutable list updates and Float64 square root require artifact format 26",
            ));
        }
        if self.format_version < 27 && artifact_uses_http_request_timeout(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "per-request HTTP timeouts require artifact format 27",
            ));
        }
        if self.format_version < 28 && artifact_uses_program_stderr(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "program stderr output requires artifact format 28",
            ));
        }
        if self.format_version < 29 && artifact_uses_json_columns(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "JSON column operations require artifact format 29",
            ));
        }
        if self.format_version < 30 && artifact_uses_json_projection(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "streaming JSON column projection requires artifact format 30",
            ));
        }
        if self.format_version < 31 && artifact_uses_text_chars(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "text_chars requires artifact format 31",
            ));
        }
        if self.format_version < 32 && artifact_uses_list_push_local(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "in-place list push requires artifact format 32",
            ));
        }
        if self.format_version < 33 && artifact_uses_json_push_local(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "in-place JSON array push requires artifact format 33",
            ));
        }
        if self.format_version < 34 && artifact_uses_byte_construction(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "bounded byte construction operations require artifact format 34",
            ));
        }
        if self.format_version < 35 && artifact_uses_task4_data(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "Task 4 data operations require artifact format 35",
            ));
        }
        if self.format_version < 36 && artifact_uses_sort_by(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "stable generic sorting requires artifact format 36",
            ));
        }
        if self.format_version < 37 && artifact_uses_task5_services(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "Unicode, cryptography, SQLite, TOML, calendar, and native resource types require artifact format 37",
            ));
        }
        if self.format_version < 38 && artifact_uses_http_request_bytes(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "byte HTTP requests require artifact format 38",
            ));
        }
        if self.format_version < 39 && artifact_uses_clock(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "clock operations require artifact format 39",
            ));
        }
        if self.format_version < 41 && artifact_uses_sort_by_int_key(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "stable integer-key sorting requires artifact format 41",
            ));
        }
        if self.format_version < 41 && artifact_uses_merge_sorted_by_int_key(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "stable integer-key feed merging requires artifact format 41",
            ));
        }
        if self.format_version < 41 && artifact_uses_json_set_local(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "in-place JSON object field updates require artifact format 41",
            ));
        }
        if (self.format_version < 40 || self.format_version == 41)
            && artifact_uses_temporal_resolution(self)
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "local time resolution requires artifact format 40 or 42",
            ));
        }
        if self.format_version < 43 && artifact_uses_text_join(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "native text joining requires artifact format 43",
            ));
        }
        if self.format_version < 44 && artifact_uses_json_stringify_pairs(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "streaming grouped text-pair JSON serialization requires artifact format 44",
            ));
        }
        if self.format_version < 45 && artifact_uses_http_response_text(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "HTTP response text decoding requires artifact format 45",
            ));
        }
        if self.format_version < 46 && artifact_uses_text_slice(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "Unicode scalar text slicing requires artifact format 46",
            ));
        }
        if self.format_version < 47 && artifact_uses_http_response_json(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "direct JSON decoding from HTTP response bytes requires artifact format 47",
            ));
        }
        if self.format_version < 48 && artifact_uses_time_format_utc_date(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "UTC date formatting requires artifact format 48",
            ));
        }
        if self.format_version < 49 && artifact_uses_map_record_update(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "typed map-record updates require artifact format 49",
            ));
        }
        if self.format_version < 50 && artifact_uses_fused_json_accessors(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "fused JSON field accessors require artifact format 50",
            ));
        }
        if self.format_version < 51 && artifact_uses_native_text_search(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "native text search, split, replace and trim require artifact format 51",
            ));
        }
        if self.format_version < 52 && artifact_uses_math_and_conversions(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "math, numeric conversion and random instructions require artifact format 52",
            ));
        }
        if self.format_version < 53 && artifact_uses_codecs(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "byte, encoding and percent-encoding instructions require artifact format 53",
            ));
        }
        if self.format_version < 54 && artifact_uses_fs(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "filesystem instructions require artifact format 54",
            ));
        }
        if self.format_version < 55 && artifact_uses_regex(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "regular-expression instructions require artifact format 55",
            ));
        }
        if self.format_version < 56 && artifact_uses_process(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "subprocess and signal instructions require artifact format 56",
            ));
        }
        if self.format_version < 57 && artifact_uses_net(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "socket instructions require artifact format 57",
            ));
        }
        if self.format_version < 59 && artifact_uses_sha1_or_xor(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "SHA-1 and byte XOR instructions require artifact format 59",
            ));
        }
        if self.format_version < 61 && artifact_uses_mutual_tls(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "mutual TLS instructions require artifact format 61",
            ));
        }
        if self.format_version < 62 && artifact_uses_arrays(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "arrays require artifact format 62",
            ));
        }
        if self.format_version < 63 && artifact_uses_format_63_arrays(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "grouping and joining array instructions require artifact format 63",
            ));
        }
        if self.format_version < 114 && artifact_uses_format_114_arrays(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the frames package's array kernels (rolling min, max, quantile and moments, ewm, calendar, select, fill index, rank, running extremes and product, group median and distinct count, hash mixer, merge index) require artifact format 114",
            ));
        }
        if self.format_version < 64 && artifact_uses_csv_read_columns(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "csv_read_columns requires artifact format 64",
            ));
        }
        if self.format_version < 65 && artifact_uses_general_sort(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "general sort and sort_by with a key require artifact format 65",
            ));
        }
        if self.format_version < 66 && artifact_uses_function_values(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "function values require artifact format 66",
            ));
        }
        if self.format_version < 75 && artifact_uses_int_map(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "Map[Int, T] requires artifact format 75",
            ));
        }
        if self.format_version < 74 && artifact_uses_closures(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "closures require artifact format 74",
            ));
        }
        if self.format_version < 73 && artifact_uses_static_files(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "ranged file reads and confined paths require artifact format 73",
            ));
        }
        if self.format_version < 72 && artifact_uses_yaml(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the YAML instruction requires artifact format 72",
            ));
        }
        if self.format_version < 71 && artifact_uses_compression(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "compression and tar instructions require artifact format 71",
            ));
        }
        if self.format_version < 70 && artifact_uses_log(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "log instructions require artifact format 70",
            ));
        }
        if self.format_version < 69 && artifact_uses_sqlite_begin_read(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "read transactions require artifact format 69",
            ));
        }
        if self.format_version < 68 && artifact_uses_random_bytes(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "random bytes require artifact format 68",
            ));
        }
        if self.format_version < 78 && artifact_uses_crypto(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "cryptographic instructions require artifact format 78",
            ));
        }
        if self.format_version < 79 && artifact_uses_signature_crypto(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "signature verification and X.509 instructions require artifact format 79",
            ));
        }
        if self.format_version < 80 && artifact_uses_bls_crypto(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "BLS signature verification requires artifact format 80",
            ));
        }
        if self.format_version < 90 && artifact_uses_format_90_text_json(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "text_lower, text_upper, json_keys and json_stringify_pretty require artifact format 90",
            ));
        }
        if self.format_version < 90 && artifact_uses_stop_requested(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "process_stop_requested requires artifact format 90",
            ));
        }
        if self.format_version < 90 && artifact_uses_peer_address(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "tcp_peer requires artifact format 90",
            ));
        }
        if self.format_version < 92 && artifact_uses_list_functions(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                LIST_FUNCTIONS_REQUIRE_92,
            ));
        }
        if self.format_version < 106
            && self
                .records
                .iter()
                .any(|record| record.fields.iter().any(|field| !field.labels.is_empty()))
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "data labels on record fields (`labelled`) require artifact format 106",
            ));
        }
        if self.format_version < HTML_FIRST_FORMAT
            && self.functions.iter().any(|function| {
                function
                    .code
                    .iter()
                    .any(|instruction| matches!(instruction.op, Op::Html(_)))
            })
        {
            return Err(ArtifactError::new("E_ARTIFACT_VERSION", HTML_REQUIRES_118));
        }
        if self.format_version < DOCUMENT_FIRST_FORMAT
            && self.functions.iter().any(|function| {
                function
                    .code
                    .iter()
                    .any(|instruction| matches!(instruction.op, Op::Document(_)))
            })
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                DOCUMENT_REQUIRES_118,
            ));
        }
        if self.format_version < SHOW_FIRST_FORMAT
            && self.functions.iter().any(|function| {
                function.code.iter().any(|instruction| {
                    matches!(
                        instruction.op,
                        Op::Show(_)
                            | Op::Format(_)
                            | Op::AssertFail { .. }
                            | Op::AssertValues
                            | Op::Constant(_)
                    )
                })
            })
        {
            return Err(ArtifactError::new("E_ARTIFACT_VERSION", SHOW_REQUIRES_117));
        }
        if self.format_version < SHOW_FIRST_FORMAT
            && self.functions.iter().any(|function| {
                function.code.iter().any(|instruction| {
                    matches!(
                        instruction.op,
                        Op::Collection(_) | Op::CollectionLocal(_, _)
                    )
                })
            })
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                COLLECTIONS_REQUIRE_117,
            ));
        }
        if self.format_version < SHOW_FIRST_FORMAT
            && self
                .records
                .iter()
                .any(|record| !record.name.variants().is_empty())
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "enum variant names require artifact format 117",
            ));
        }
        if self.format_version < FramesFunction::FIRST_FORMAT && artifact_uses_frames(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                FRAMES_REQUIRES_113,
            ));
        }
        if self.format_version < FramesFunction::ORC_FIRST_FORMAT && artifact_uses_frames_orc(self)
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the frames package's ORC run-length functions require artifact format 116",
            ));
        }
        if self.format_version < FramesFunction::HDF_FIRST_FORMAT && artifact_uses_frames_hdf(self)
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the frames package's LZO, LZF and Blosc kernels require artifact format 116",
            ));
        }
        if self.format_version < FramesFunction::XLSX_FIRST_FORMAT
            && self.functions.iter().any(|function| {
                function.code.iter().any(|instruction| {
                    matches!(
                        instruction.op,
                        Op::Frames(f) if f.min_format() == FramesFunction::XLSX_FIRST_FORMAT
                    )
                })
            })
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the frames package's workbook scans and column kernels require artifact format 118",
            ));
        }
        if self.format_version < FramesFunction::IO_FIRST_FORMAT && artifact_uses_frames_io(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the frames package's JSON, row, SQLite column, text cell and HTML functions require artifact format 115",
            ));
        }
        if self.format_version < FramesFunction::TEXT_FIRST_FORMAT
            && artifact_uses_frames_text(self)
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the frames package's text and strftime kernels require artifact format 114",
            ));
        }
        if self.format_version < ParquetFunction::FIRST_FORMAT && artifact_uses_parquet_keyed(self)
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                PARQUET_KEYED_REQUIRES_112,
            ));
        }
        if self.format_version < 105 && artifact_uses_xml_or_charset(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                XML_CHARSET_REQUIRES_105,
            ));
        }
        if self.format_version < 104 && artifact_uses_regex_complete(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                REGEX_COMPLETE_REQUIRES_104,
            ));
        }
        if self.format_version < BIDI_FIRST_FORMAT
            && self.functions.iter().any(|function| {
                function.code.iter().any(|instruction| {
                    matches!(
                        instruction.op,
                        Op::UnicodeBidiLevels | Op::UnicodeBidiReorder
                    )
                })
            })
        {
            return Err(ArtifactError::new("E_ARTIFACT_VERSION", BIDI_REQUIRES_118));
        }
        if self.format_version < 103 && artifact_uses_unicode_complete(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                UNICODE_COMPLETE_REQUIRES_103,
            ));
        }
        if self.format_version < 102 && artifact_uses_toml_complete(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                TOML_COMPLETE_REQUIRES_102,
            ));
        }
        if self.format_version < 101 && artifact_uses_json_write(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                JSON_WRITE_REQUIRES_101,
            ));
        }
        if self.format_version < 100 && artifact_uses_format_100_bzip2_xz(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                BZIP2_XZ_FUNCTIONS_REQUIRE_100,
            ));
        }
        if self.format_version < 99 && artifact_uses_format_99_deflate(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                DEFLATE_FUNCTIONS_REQUIRE_99,
            ));
        }
        if self.format_version < 98 && artifact_uses_format_98_brotli(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                BROTLI_FUNCTIONS_REQUIRE_98,
            ));
        }
        if self.format_version < 97 && artifact_uses_format_97_zstd(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                ZSTD_EXTENSIONS_REQUIRE_97,
            ));
        }
        if self.format_version < 96 && artifact_uses_format_96_codecs_and_parquet(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                CODECS_AND_PARQUET_REQUIRE_96,
            ));
        }
        if self.format_version < 95 && artifact_uses_host_functions(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                HOST_FUNCTIONS_REQUIRE_95,
            ));
        }
        if self.format_version < 94 && artifact_uses_file_writer(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "file writers require artifact format 94",
            ));
        }
        if self.format_version < 93 && artifact_uses_json_keys_in_order(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "json_keys_in_order requires artifact format 93",
            ));
        }
        if self.format_version < 91 && artifact_uses_make_link(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "fs_make_link requires artifact format 91",
            ));
        }
        if self.format_version < 91 && artifact_uses_disk_usage(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "fs_disk_usage, fs_free_space and fs_is_link require artifact format 91",
            ));
        }
        if self.format_version < 91 && artifact_uses_toml_lists(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "toml_get_text_list and toml_keys require artifact format 91",
            ));
        }
        if self.format_version < 90 && artifact_uses_file_modes(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "fs_set_mode and fs_mode require artifact format 90",
            ));
        }
        if self.format_version < 90 && artifact_uses_radix(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "int_to_text_radix and text_parse_int_radix require artifact format 90",
            ));
        }
        if self.format_version < 88 && artifact_uses_sleep(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the sleep instruction requires artifact format 88",
            ));
        }
        if self.format_version < 107 && artifact_uses_crypto_from(self, 107) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "sealing (crypto_seal, crypto_open) and dagcbor_decode require artifact format 107",
            ));
        }
        if self.format_version < CryptoFunction::SYNC_FIRST_FORMAT
            && artifact_uses_crypto_from(self, CryptoFunction::SYNC_FIRST_FORMAT)
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "X25519, HKDF and Argon2id (crypto_x25519_public_key, crypto_x25519, crypto_hkdf_sha256, crypto_argon2id) require artifact format 110",
            ));
        }
        if self.format_version < 87 && artifact_uses_tsa_crypto(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the RFC 3161 timestamp instructions require artifact format 87",
            ));
        }
        if self.format_version < 86 && artifact_uses_ed25519_crypto(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the Ed25519 instructions require artifact format 86",
            ));
        }
        if self.format_version < 85 && artifact_uses_x509_name_crypto(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the X.509 name and validity instructions require artifact format 85",
            ));
        }
        if self.format_version < 84 && artifact_uses_chain_issuer_crypto(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "the tlock chain hash and the X.509 issuer check require artifact format 84",
            ));
        }
        if self.format_version < CodecFunction::BYTES_SEARCH_FIRST_FORMAT
            && artifact_uses_bytes_search(self)
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "bytes_find, bytes_find_last, bytes_find_any and bytes_count require artifact format 109",
            ));
        }
        if self.format_version < CodecFunction::WIDE_BITS_FIRST_FORMAT
            && artifact_uses_wide_bit_operations(self)
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "int_not, int_bit_length, int_bit_count, int_to_unsigned, int_to_signed, int_shift_right_logical, int_rotate_left and int_rotate_right require artifact format 111",
            ));
        }
        if self.format_version < 89 && artifact_uses_bytes_index(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "bytes indexing requires artifact format 89",
            ));
        }
        if self.format_version < 83 && artifact_uses_int_bit_operations(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "integer bit operations require artifact format 83",
            ));
        }
        if self.format_version < 82 && artifact_uses_dagcbor_crypto(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "DAG-CBOR encoding requires artifact format 82",
            ));
        }
        if self.format_version < 81 && artifact_uses_tlock_crypto(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "timelock encryption requires artifact format 81",
            ));
        }
        if self.format_version < 77 && artifact_uses_stdin(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "standard input reads require artifact format 77",
            ));
        }
        if self.format_version < 76 && artifact_uses_core_count(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "core_count and try_parallel_map require artifact format 76",
            ));
        }
        if self.format_version < 67 && artifact_uses_sha256(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "SHA-256 instructions require artifact format 67",
            ));
        }
        if self.format_version < 61 && artifact_uses_random_bits(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "64-bit random instructions require artifact format 61",
            ));
        }
        if self.format_version < 58 && artifact_uses_tls(self) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "TLS instructions require artifact format 58",
            ));
        }
        validate_sort_comparator_effects(self)
            .map_err(|message| ArtifactError::new("E_SORT_EFFECT", message))?;
        let mut w = Writer(Vec::new());
        w.0.extend_from_slice(b"VRTA");
        w.u32(self.format_version);
        w.string(&self.source_name)?;
        w.string(&self.entry)?;
        w.count(self.sources.len())?;
        for source in &self.sources {
            w.string(source)?;
        }
        w.count(self.records.len())?;
        for record in &self.records {
            w.string(&record.name)?;
            w.count(record.fields.len())?;
            for field in &record.fields {
                w.string(&field.name)?;
                w.ty(&field.ty)?;
                if self.format_version >= 106 {
                    w.count(field.labels.len())?;
                    for label in &field.labels {
                        w.string(label)?;
                    }
                }
            }
            if self.format_version >= SHOW_FIRST_FORMAT {
                w.count(record.name.variants().len())?;
                for (variant, count) in record.name.variants() {
                    w.string(variant)?;
                    w.count(*count)?;
                }
            }
        }
        w.count(self.externals.len())?;
        for external in &self.externals {
            if external.parameter_names.len() != external.parameters.len() {
                return Err(ArtifactError::new(
                    "E_ARTIFACT_SIGNATURE",
                    "external parameter names and types have different lengths",
                ));
            }
            if self.format_version >= 95 {
                w.u8(external.kind.tag());
            }
            w.string(&external.name)?;
            w.string(&external.module)?;
            w.string(&external.callable)?;
            w.count(external.parameters.len())?;
            for (name, ty) in external.parameter_names.iter().zip(&external.parameters) {
                w.string(name)?;
                w.ty(ty)?;
            }
            w.ty(&external.result)?;
        }
        // Each distinct constant is written where it is first used; later uses name it.
        let mut constants: HashMap<Vec<u8>, usize> = HashMap::new();
        w.count(self.functions.len())?;
        for f in &self.functions {
            w.string(&f.name)?;
            w.count(f.parameters.len())?;
            for ty in &f.parameters {
                w.ty(ty)?;
            }
            w.ty(&f.result)?;
            w.count(f.local_count)?;
            w.count(f.code.len())?;
            for instruction in &f.code {
                w.span(instruction.span);
                match &instruction.op {
                    Op::Const(v) => {
                        w.u8(0);
                        w.value(v)?
                    }
                    Op::Load(i) => {
                        w.u8(1);
                        w.count(*i)?
                    }
                    Op::Store(i) => {
                        w.u8(2);
                        w.count(*i)?
                    }
                    Op::Pop => w.u8(3),
                    Op::Add => w.u8(4),
                    Op::Subtract => w.u8(5),
                    Op::Multiply => w.u8(6),
                    Op::Negate => w.u8(7),
                    Op::Not => w.u8(8),
                    Op::Equal => w.u8(9),
                    Op::NotEqual => w.u8(10),
                    Op::Less => w.u8(11),
                    Op::LessEqual => w.u8(12),
                    Op::Greater => w.u8(13),
                    Op::GreaterEqual => w.u8(14),
                    Op::Jump(i) => {
                        w.u8(15);
                        w.count(*i)?
                    }
                    Op::JumpIfFalse(i) => {
                        w.u8(16);
                        w.count(*i)?
                    }
                    Op::Call(i, a) => {
                        w.u8(17);
                        w.count(*i)?;
                        w.count(*a)?
                    }
                    Op::Print => w.u8(18),
                    Op::PrintErr => w.u8(96),
                    Op::Return => w.u8(19),
                    Op::Length => w.u8(20),
                    Op::Index => w.u8(21),
                    Op::MakeList(n) => {
                        w.u8(22);
                        w.count(*n)?;
                    }
                    Op::ParallelMap(function) => {
                        w.u8(23);
                        w.count(*function)?;
                    }
                    Op::ReadText => w.u8(24),
                    Op::WriteText => w.u8(25),
                    Op::WriteTextAtomic => w.u8(85),
                    Op::Args => w.u8(26),
                    Op::Assert => w.u8(27),
                    Op::Collection(function) => {
                        w.u8(254);
                        w.u8(23);
                        w.u8(function.code());
                    }
                    Op::CollectionLocal(function, slot) => {
                        w.u8(254);
                        w.u8(24);
                        w.u8(function.code());
                        w.count(*slot)?;
                    }
                    Op::Show(function) => {
                        w.u8(254);
                        w.u8(18);
                        w.u8(function.code());
                    }
                    Op::Format(spec) => {
                        w.u8(254);
                        w.u8(19);
                        w.u8(0);
                        w.string(spec)?;
                    }
                    Op::AssertFail { operands, message } => {
                        w.u8(254);
                        w.u8(20);
                        w.u8(u8::from(*operands) | (u8::from(*message) << 1));
                    }
                    Op::AssertValues => {
                        w.u8(254);
                        w.u8(21);
                        w.u8(0);
                    }
                    Op::Constant(constant) => {
                        let start = w.0.len();
                        w.u8(254);
                        w.u8(22);
                        w.u8(0);
                        w.ty(&constant.ty)?;
                        w.value(&constant.value)?;
                        let written = w.0[start + 3..].to_vec();
                        let next = constants.len();
                        match constants.entry(written) {
                            std::collections::hash_map::Entry::Occupied(earlier) => {
                                w.0.truncate(start + 2);
                                w.u8(1);
                                w.count(*earlier.get())?;
                            }
                            std::collections::hash_map::Entry::Vacant(slot) => {
                                slot.insert(next);
                            }
                        }
                    }
                    Op::IsOk => w.u8(28),
                    Op::Unwrap => w.u8(29),
                    Op::GetError => w.u8(30),
                    Op::TaskIndex => w.u8(31),
                    Op::TaskCode => w.u8(32),
                    Op::TaskMessage => w.u8(33),
                    Op::PythonCall(target, argc) => {
                        w.u8(34);
                        w.count(*target)?;
                        w.count(*argc)?;
                    }
                    Op::JsonParse => w.u8(35),
                    Op::JsonStringify => w.u8(36),
                    Op::JsonGet => w.u8(37),
                    Op::JsonIndex => w.u8(38),
                    Op::JsonHas => w.u8(39),
                    Op::JsonLength => w.u8(40),
                    Op::JsonAsText => w.u8(41),
                    Op::JsonAsInt => w.u8(42),
                    Op::JsonAsBool => w.u8(43),
                    Op::JsonIsNull => w.u8(44),
                    Op::JsonErrorMessage => w.u8(45),
                    Op::JsonErrorLine => w.u8(46),
                    Op::JsonErrorColumn => w.u8(47),
                    Op::JsonErrorCode => w.u8(48),
                    Op::FileErrorCode => w.u8(49),
                    Op::FileErrorMessage => w.u8(50),
                    Op::MakeOk => w.u8(51),
                    Op::MakeErr => w.u8(52),
                    Op::TryResult => w.u8(53),
                    Op::FileErrorLine => w.u8(54),
                    Op::FileErrorColumn => w.u8(55),
                    Op::MakeNone => w.u8(56),
                    Op::MakeSome => w.u8(57),
                    Op::IsSome => w.u8(58),
                    Op::MakeMap(n) => {
                        w.u8(59);
                        w.count(*n)?;
                    }
                    Op::MapKeys => w.u8(60),
                    Op::MapSet => w.u8(61),
                    Op::MapRecordGet(record, field, nested) => {
                        w.u8(169);
                        w.count(*record)?;
                        w.count(*field)?;
                        w.u8(u8::from(*nested));
                    }
                    Op::MapRecordSet(record, field, nested) => {
                        w.u8(170);
                        w.count(*record)?;
                        w.count(*field)?;
                        w.u8(u8::from(*nested));
                    }
                    Op::MapHas => w.u8(62),
                    Op::Divide => w.u8(63),
                    Op::JsonAsFloat => w.u8(64),
                    Op::IntegerDivide => w.u8(65),
                    Op::FloorDivide => w.u8(66),
                    Op::Remainder => w.u8(67),
                    Op::MakeRecord(record, count) => {
                        w.u8(68);
                        w.count(*record)?;
                        w.count(*count)?;
                    }
                    Op::GetField(record, field) => {
                        w.u8(69);
                        w.count(*record)?;
                        w.count(*field)?;
                    }
                    Op::PythonCallKw(target, positional_count, names) => {
                        w.u8(72);
                        w.count(*target)?;
                        w.count(*positional_count)?;
                        w.count(names.len())?;
                        for name in names {
                            w.string(name)?;
                        }
                    }
                    Op::ReadBytes => w.u8(70),
                    Op::WriteBytes => w.u8(71),
                    Op::HttpGet => w.u8(73),
                    Op::HttpErrorCode => w.u8(74),
                    Op::HttpErrorMessage => w.u8(75),
                    Op::JsonNull => w.u8(76),
                    Op::JsonBool => w.u8(77),
                    Op::JsonInt => w.u8(78),
                    Op::JsonFloat => w.u8(79),
                    Op::JsonText => w.u8(80),
                    Op::JsonArray => w.u8(81),
                    Op::JsonObject => w.u8(82),
                    Op::JsonPush => w.u8(83),
                    Op::JsonSet => w.u8(84),
                    Op::ArgsFrom => w.u8(86),
                    Op::HttpRequest => w.u8(87),
                    Op::Environment => w.u8(88),
                    Op::MakeTypedList(item) => {
                        w.u8(89);
                        w.ty(item)?;
                    }
                    Op::MakeTypedMap(item) => {
                        w.u8(90);
                        w.ty(item)?;
                    }
                    Op::ListPush => w.u8(91),
                    Op::ListSet => w.u8(92),
                    Op::FloatSqrt => w.u8(93),
                    Op::ListSetLocal(slot) => {
                        w.u8(94);
                        w.count(*slot)?;
                    }
                    Op::HttpRequestWithTimeout => w.u8(95),
                    Op::JsonIntColumn => w.u8(97),
                    Op::JsonTextCategories => w.u8(98),
                    Op::JsonAsIntList => w.u8(99),
                    Op::JsonProjectColumns => w.u8(100),
                    Op::JsonTextCategoriesValues => w.u8(101),
                    Op::TextChars => w.u8(102),
                    Op::TextJoin => w.u8(163),
                    Op::JsonStringifyPairs => w.u8(164),
                    Op::HttpResponseText => w.u8(165),
                    Op::TextSlice => w.u8(166),
                    Op::HttpResponseJson => w.u8(167),
                    Op::TimeFormatUtcDate => w.u8(168),
                    Op::JsonTryGetText => w.u8(171),
                    Op::JsonTryGetInt => w.u8(172),
                    Op::TextFind => w.u8(173),
                    Op::TextSplit => w.u8(174),
                    Op::TextReplace => w.u8(175),
                    Op::TextTrim => w.u8(176),
                    Op::Math(function) => {
                        w.u8(177);
                        w.u8(function.code());
                    }
                    Op::List(function) => {
                        w.u8(233);
                        w.u8(function.code());
                    }
                    Op::Array(function, element) => {
                        w.u8(193);
                        w.u8(function.code());
                        w.u8(element.code());
                    }
                    // `set a = array_set(a, index, value)` on a local array: updated in place
                    // when unshared.
                    Op::ArraySetLocal(slot) => {
                        w.u8(194);
                        w.count(*slot)?;
                    }
                    Op::Codec(function) => {
                        w.u8(182);
                        w.u8(function.code());
                    }
                    Op::Fs(function) => {
                        w.u8(183);
                        w.u8(function.code());
                    }
                    Op::Html(function) => {
                        w.u8(254);
                        w.u8(25);
                        w.u8(function.code());
                    }
                    Op::Document(function) => {
                        w.u8(254);
                        w.u8(26);
                        w.u8(function.code());
                    }
                    Op::Xml(function) => {
                        w.u8(254);
                        w.u8(6);
                        w.u8(function.code());
                    }
                    Op::Charset(function) => {
                        w.u8(254);
                        w.u8(7);
                        w.u8(function.code());
                    }
                    Op::Parquet(function) => {
                        w.u8(254);
                        w.u8(16);
                        w.u8(function.code());
                    }
                    Op::Frames(function) => {
                        w.u8(254);
                        w.u8(17);
                        w.u8(function.code());
                    }
                    Op::Regex(function) if function.is_group5() => {
                        w.u8(254);
                        w.u8(5);
                        w.u8(function.code());
                    }
                    Op::Regex(function) => {
                        w.u8(184);
                        w.u8(function.code());
                    }
                    Op::Zstd(function) => {
                        w.u8(250);
                        w.u8(function.code());
                    }
                    Op::Brotli(function) => {
                        w.u8(251);
                        w.u8(function.code());
                    }
                    Op::Deflate(function) => {
                        w.u8(252);
                        w.u8(function.code());
                    }
                    Op::Archive(function) => {
                        w.u8(253);
                        w.u8(function.code());
                    }
                    // One tag for both codecs (the last but one free), a group byte telling them
                    // apart, so tag 255 stays unused as an escape for a later format.
                    Op::Bzip2(function) => {
                        w.u8(254);
                        w.u8(0);
                        w.u8(function.code());
                    }
                    Op::Xz(function) => {
                        w.u8(254);
                        w.u8(1);
                        w.u8(function.code());
                    }
                    Op::JsonStringifyWith => {
                        w.u8(254);
                        w.u8(2);
                        w.u8(0);
                    }
                    Op::JsonReformat => {
                        w.u8(254);
                        w.u8(2);
                        w.u8(1);
                    }
                    Op::JsonKeysOrdered => {
                        w.u8(254);
                        w.u8(2);
                        w.u8(2);
                    }
                    Op::TomlParseWith => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(0);
                    }
                    Op::TomlGetJson => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(1);
                    }
                    Op::TomlPutJson => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(2);
                    }
                    Op::TomlRemove => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(3);
                    }
                    Op::TomlFromJson => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(4);
                    }
                    Op::TomlKind => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(5);
                    }
                    Op::TomlGetFloat => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(6);
                    }
                    Op::TomlGetDatetime => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(7);
                    }
                    Op::TomlPutFloat => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(8);
                    }
                    Op::TomlPutDatetime => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(9);
                    }
                    Op::TomlVersion => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(10);
                    }
                    Op::TomlLen => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(11);
                    }
                    Op::TomlGetInstant => {
                        w.u8(254);
                        w.u8(3);
                        w.u8(12);
                    }
                    Op::UnicodeCase => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(0);
                    }
                    Op::UnicodeIsNormalized => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(1);
                    }
                    Op::UnicodeSegments => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(2);
                    }
                    Op::UnicodeWidth => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(3);
                    }
                    Op::UnicodeProperty => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(4);
                    }
                    Op::UnicodeFlag => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(5);
                    }
                    Op::UnicodeLookup => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(6);
                    }
                    Op::UnicodeCompare => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(7);
                    }
                    Op::UnicodeSortKey => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(8);
                    }
                    Op::UnicodeCaselessEq => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(9);
                    }
                    Op::UnicodeVersion => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(10);
                    }
                    Op::UnicodeBidiLevels => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(12);
                    }
                    Op::UnicodeBidiReorder => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(13);
                    }
                    Op::UnicodeLocales => {
                        w.u8(254);
                        w.u8(4);
                        w.u8(11);
                    }
                    Op::Process(function) => {
                        w.u8(185);
                        w.u8(function.code());
                    }
                    Op::Net(function) => {
                        w.u8(186);
                        w.u8(function.code());
                    }
                    Op::Tls(function) => {
                        w.u8(187);
                        w.u8(function.code());
                    }
                    Op::IntToFloat => w.u8(178),
                    Op::FloatToInt => w.u8(179),
                    Op::NumberToText => w.u8(180),
                    Op::RandomMix => w.u8(181),
                    // Format 61 random instructions hold the 64-bit generator state as a signed
                    // bit pattern, so the machine-code path runs them on plain 64-bit integers.
                    Op::RandomSeed => w.u8(188),
                    Op::RandomAdvance => w.u8(189),
                    Op::RandomBits => w.u8(190),
                    Op::RandomUnitFloat => w.u8(191),
                    Op::RandomBelow => w.u8(192),
                    Op::ListPushLocal(slot) => {
                        w.u8(103);
                        w.count(*slot)?;
                    }
                    Op::JsonPushLocal(slot) => {
                        w.u8(104);
                        w.count(*slot)?;
                    }
                    Op::JsonSetLocal(slot) => {
                        w.u8(160);
                        w.count(*slot)?;
                    }
                    Op::BytesFromInts => w.u8(105),
                    Op::BytesFromText => w.u8(106),
                    Op::BytesJoin => w.u8(107),
                    Op::Float64Bits => w.u8(108),
                    Op::FileOpenLines => w.u8(109),
                    Op::FileNextLine => w.u8(110),
                    Op::FileClose => w.u8(111),
                    Op::CsvOpen => w.u8(112),
                    Op::CsvNext => w.u8(113),
                    Op::CsvEncode => w.u8(114),
                    Op::CsvReadColumns => w.u8(195),
                    Op::SortNatural => w.u8(196),
                    Op::SortByKey(target) => {
                        w.u8(197);
                        w.count(*target)?;
                    }
                    Op::MakeFn(target) => {
                        w.u8(198);
                        w.count(*target)?;
                    }
                    Op::MakeClosure(target, captured) => {
                        w.u8(210);
                        w.count(*target)?;
                        w.count(*captured)?;
                    }
                    Op::TogetherEnter => w.u8(211),
                    Op::TogetherExit => w.u8(212),
                    Op::TaskWait => w.u8(213),
                    Op::TaskWaitWithin => w.u8(214),
                    Op::ChannelNew(item) => {
                        w.u8(215);
                        w.ty(item)?;
                    }
                    Op::ChannelSend => w.u8(216),
                    Op::ChannelReceive => w.u8(217),
                    Op::ChannelClose => w.u8(218),
                    Op::FirstReady(record) => {
                        w.u8(219);
                        w.count(*record)?;
                    }
                    Op::FirstValue(record) => {
                        w.u8(220);
                        w.count(*record)?;
                    }
                    Op::StdinReadLine => w.u8(221),
                    Op::StdinReadAll => w.u8(222),
                    Op::Crypto(function) => {
                        w.u8(223);
                        w.u8(function.code());
                    }
                    Op::Sleep => w.u8(224),
                    Op::TextLower => w.u8(225),
                    Op::TextUpper => w.u8(226),
                    Op::JsonKeys => w.u8(227),
                    Op::JsonStringifyPretty => w.u8(228),
                    Op::IntToTextRadix => w.u8(229),
                    Op::TextParseIntRadix => w.u8(230),
                    Op::TomlGetTextList => w.u8(231),
                    Op::TomlKeys => w.u8(232),
                    Op::JsonKeysInOrder => w.u8(234),
                    Op::FileOpenWriter => w.u8(235),
                    Op::FileWrite => w.u8(236),
                    Op::FileCloseWriter => w.u8(237),
                    Op::ZstdCompress => w.u8(239),
                    Op::ZstdDecompress => w.u8(240),
                    Op::SnappyCompress => w.u8(241),
                    Op::SnappyDecompress => w.u8(242),
                    Op::Lz4Compress => w.u8(243),
                    Op::Lz4Decompress => w.u8(244),
                    Op::ParquetSchema => w.u8(245),
                    Op::ParquetRows => w.u8(246),
                    Op::ParquetReadColumns => w.u8(247),
                    Op::ParquetReadColumnsBytes => w.u8(248),
                    Op::ParquetWriteColumns => w.u8(249),
                    Op::HostCall(target, argc) => {
                        w.u8(238);
                        w.count(*target)?;
                        w.count(*argc)?;
                    }
                    Op::RandomBytes => w.u8(201),
                    Op::SqliteBeginRead => w.u8(202),
                    Op::LogAppend => w.u8(203),
                    Op::LogDefaultLevel => w.u8(204),
                    Op::GzipCompress => w.u8(205),
                    Op::GzipDecompress => w.u8(206),
                    Op::ZlibCompress => w.u8(207),
                    Op::ZlibDecompress => w.u8(208),
                    Op::YamlParse => w.u8(209),
                    Op::CallFn(argc) => {
                        w.u8(199);
                        w.count(*argc)?;
                    }
                    Op::HigherOrder(kind) => {
                        w.u8(200);
                        w.u8(kind.code());
                    }
                    Op::JsonTryGet => w.u8(115),
                    Op::JsonTryIndex => w.u8(116),
                    Op::JsonTryText => w.u8(117),
                    Op::JsonTryInt => w.u8(118),
                    Op::JsonTryBool => w.u8(119),
                    Op::JsonTryFloat => w.u8(120),
                    Op::TimeParseDate => w.u8(121),
                    Op::TimeParseTimestamp => w.u8(122),
                    Op::TimeFormatUtc => w.u8(123),
                    Op::SemVerParse => w.u8(124),
                    Op::SemVerCompare => w.u8(125),
                    Op::CliParse => w.u8(126),
                    Op::FsWalk => w.u8(127),
                    Op::ListGetOption => w.u8(128),
                    Op::MapGetOption => w.u8(129),
                    Op::TextParseInt => w.u8(130),
                    Op::TextParseFloat => w.u8(131),
                    Op::SortBy(target) => {
                        w.u8(132);
                        w.count(*target)?;
                    }
                    Op::TextCaseFold => w.u8(133),
                    Op::TextCollapseWhitespace => w.u8(134),
                    Op::TextNormalize => w.u8(135),
                    Op::CryptoHmacSha256 => w.u8(136),
                    Op::CryptoVerifyHmacSha256 => w.u8(137),
                    Op::SqliteOpen => w.u8(138),
                    Op::SqliteBegin => w.u8(139),
                    Op::SqliteExecute => w.u8(140),
                    Op::SqliteQuery => w.u8(141),
                    Op::SqliteCommit => w.u8(142),
                    Op::SqliteRollback => w.u8(143),
                    Op::SqliteClose => w.u8(144),
                    Op::TomlParse => w.u8(145),
                    Op::TomlHas => w.u8(146),
                    Op::TomlGetText => w.u8(147),
                    Op::TomlGetInt => w.u8(148),
                    Op::TomlGetBool => w.u8(149),
                    Op::TomlPutText => w.u8(150),
                    Op::TomlPutInt => w.u8(151),
                    Op::TomlPutBool => w.u8(152),
                    Op::TomlRender => w.u8(153),
                    Op::CalendarParse => w.u8(154),
                    Op::HttpRequestBytes => w.u8(155),
                    Op::UnixTimeMs => w.u8(156),
                    Op::TimeTodayLocal => w.u8(157),
                    Op::SortByIntKey(target) => {
                        w.u8(158);
                        w.count(*target)?;
                    }
                    Op::MergeSortedByIntKey(target) => {
                        w.u8(159);
                        w.count(*target)?;
                    }
                    Op::TimeResolveLocal => w.u8(if self.format_version == 40 { 158 } else { 161 }),
                    Op::TimeZoneDataVersion => {
                        w.u8(if self.format_version == 40 { 159 } else { 162 })
                    }
                }
            }
        }
        if self.format_version >= 15 {
            match &self.build_metadata {
                Some(metadata) => {
                    w.u8(1);
                    w.string(&metadata.compiler_version)?;
                    w.string(&metadata.target)?;
                    if self.format_version >= 16 {
                        if metadata.metadata_schema_version != 1 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_METADATA_SCHEMA",
                                format!(
                                    "unsupported build metadata schema {}",
                                    metadata.metadata_schema_version
                                ),
                            ));
                        }
                        validate_digest(metadata.source_sha256.as_deref(), "source")?;
                        validate_digest(
                            metadata.dependency_lock_sha256.as_deref(),
                            "dependency lock",
                        )?;
                        if metadata.source_sha256.is_none() {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_METADATA",
                                "provenance build metadata requires a source digest",
                            ));
                        }
                        w.u32(metadata.metadata_schema_version);
                        write_optional_string(&mut w, &metadata.source_sha256)?;
                        write_optional_string(&mut w, &metadata.dependency_lock_sha256)?;
                    }
                    let limits = &metadata.resource_limits;
                    w.u64(limits.instruction_limit);
                    for limit in [
                        limits.allocation_limit_bytes,
                        limits.call_depth_limit,
                        limits.output_limit_bytes,
                        limits.max_integer_digits,
                        limits.max_text_bytes,
                        limits.max_collection_items,
                        limits.max_parallelism,
                        limits.max_file_bytes,
                    ] {
                        w.u64(limit as u64);
                    }
                    if self.format_version >= 60 {
                        w.count(metadata.packages.len())?;
                        for package in &metadata.packages {
                            validate_digest(Some(&package.sha256), "package")?;
                            w.string(&package.name)?;
                            w.string(&package.version)?;
                            w.string(&package.sha256)?;
                        }
                    } else if !metadata.packages.is_empty() {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "package identities require artifact format 60",
                        ));
                    }
                }
                None => w.u8(0),
            }
        }
        if w.0.len() > MAX_ARTIFACT_BYTES {
            return Err(ArtifactError::new(
                "E_ARTIFACT_SIZE",
                "artifact exceeds the 64 MiB format limit",
            ));
        }
        Ok(w.0)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ArtifactError> {
        if bytes.len() > MAX_ARTIFACT_BYTES {
            return Err(ArtifactError::new(
                "E_ARTIFACT_SIZE",
                "artifact exceeds the 64 MiB format limit",
            ));
        }
        let mut r = Reader { bytes, at: 0 };
        if r.take(4)? != b"VRTA" {
            return Err(ArtifactError::new(
                "E_ARTIFACT_MAGIC",
                "not a Guion artifact",
            ));
        }
        let format_version = r.u32()?;
        if !(14..=Self::CURRENT_VERSION).contains(&format_version) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                format!("unsupported artifact format {format_version}"),
            ));
        }
        let source_name = r.string()?;
        let entry = r.string()?;
        let source_count = r.count()?;
        let mut sources = Vec::with_capacity(source_count);
        for _ in 0..source_count {
            sources.push(r.string()?);
        }
        let mut constants: Vec<Constant> = Vec::new();
        let nr = r.count()?;
        let mut records = Vec::with_capacity(nr);
        for _ in 0..nr {
            let name = r.string()?;
            let nf = r.count()?;
            let mut fields = Vec::with_capacity(nf);
            for _ in 0..nf {
                let name = r.string()?;
                let ty = r.ty()?;
                let mut labels = Vec::new();
                if format_version >= 106 {
                    let count = r.count()?;
                    labels.reserve(count.min(64));
                    for _ in 0..count {
                        labels.push(r.string()?);
                    }
                }
                fields.push(RecordField { name, ty, labels });
            }
            let mut variants = Vec::new();
            if format_version >= SHOW_FIRST_FORMAT {
                let count = r.count()?;
                variants.reserve(count.min(64));
                for _ in 0..count {
                    variants.push((r.string()?, r.count()?));
                }
                let described = variants
                    .iter()
                    .try_fold(1usize, |total, (_, count)| total.checked_add(*count));
                if !variants.is_empty()
                    && (described != Some(fields.len())
                        || !matches!(fields.first(), Some(field) if field.name == "tag" && field.ty == Type::Int))
                {
                    return Err(ArtifactError::new(
                        "E_ARTIFACT_ENCODING",
                        format!("the variants of enum `{name}` do not match its fields"),
                    ));
                }
            }
            records.push(RecordDefinition {
                name: RecordName::of_enum(name, variants),
                fields,
            });
        }
        let ne = r.count()?;
        let mut externals = Vec::with_capacity(ne);
        for _ in 0..ne {
            let kind = if format_version >= 95 {
                match r.u8()? {
                    0 => ExternalKind::Python,
                    1 => ExternalKind::Host,
                    tag => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_EXTERNAL_KIND",
                            format!("unknown external kind {tag}"),
                        ));
                    }
                }
            } else {
                ExternalKind::Python
            };
            let name = r.string()?;
            let module = r.string()?;
            let callable = r.string()?;
            let np = r.count()?;
            let mut parameter_names = Vec::with_capacity(np);
            let mut parameters = Vec::with_capacity(np);
            for _ in 0..np {
                parameter_names.push(r.string()?);
                parameters.push(r.ty()?);
            }
            let result = r.ty()?;
            externals.push(ExternalFunction {
                kind,
                name,
                module,
                callable,
                parameter_names,
                parameters,
                result,
            });
        }
        let nf = r.count()?;
        let mut functions = Vec::with_capacity(nf);
        for _ in 0..nf {
            let name = r.string()?;
            let np = r.count()?;
            let mut parameters = Vec::with_capacity(np);
            for _ in 0..np {
                parameters.push(r.ty()?);
            }
            let result = r.ty()?;
            let local_count = r.count()?;
            let ni = r.count()?;
            let mut code = Vec::with_capacity(ni);
            for _ in 0..ni {
                let span = r.span()?;
                let tag = r.u8()?;
                let op = match tag {
                    0 => Op::Const(r.value()?),
                    1 => Op::Load(r.count()?),
                    2 => Op::Store(r.count()?),
                    3 => Op::Pop,
                    4 => Op::Add,
                    5 => Op::Subtract,
                    6 => Op::Multiply,
                    7 => Op::Negate,
                    8 => Op::Not,
                    9 => Op::Equal,
                    10 => Op::NotEqual,
                    11 => Op::Less,
                    12 => Op::LessEqual,
                    13 => Op::Greater,
                    14 => Op::GreaterEqual,
                    15 => Op::Jump(r.count()?),
                    16 => Op::JumpIfFalse(r.count()?),
                    17 => Op::Call(r.count()?, r.count()?),
                    18 => Op::Print,
                    96 => Op::PrintErr,
                    19 => Op::Return,
                    20 => Op::Length,
                    21 => Op::Index,
                    22 => Op::MakeList(r.count()?),
                    23 => Op::ParallelMap(r.count()?),
                    24 => Op::ReadText,
                    25 => Op::WriteText,
                    85 => Op::WriteTextAtomic,
                    26 => Op::Args,
                    27 => Op::Assert,
                    28 => Op::IsOk,
                    29 => Op::Unwrap,
                    30 => Op::GetError,
                    31 => Op::TaskIndex,
                    32 => Op::TaskCode,
                    33 => Op::TaskMessage,
                    34 => Op::PythonCall(r.count()?, r.count()?),
                    35 => Op::JsonParse,
                    36 => Op::JsonStringify,
                    37 => Op::JsonGet,
                    38 => Op::JsonIndex,
                    39 => Op::JsonHas,
                    40 => Op::JsonLength,
                    41 => Op::JsonAsText,
                    42 => Op::JsonAsInt,
                    43 => Op::JsonAsBool,
                    44 => Op::JsonIsNull,
                    45 => Op::JsonErrorMessage,
                    46 => Op::JsonErrorLine,
                    47 => Op::JsonErrorColumn,
                    48 => Op::JsonErrorCode,
                    49 => Op::FileErrorCode,
                    50 => Op::FileErrorMessage,
                    51 => Op::MakeOk,
                    52 => Op::MakeErr,
                    53 => Op::TryResult,
                    54 => Op::FileErrorLine,
                    55 => Op::FileErrorColumn,
                    56 => Op::MakeNone,
                    57 => Op::MakeSome,
                    58 => Op::IsSome,
                    59 => Op::MakeMap(r.count()?),
                    60 => Op::MapKeys,
                    61 => Op::MapSet,
                    62 => Op::MapHas,
                    63 => Op::Divide,
                    64 => Op::JsonAsFloat,
                    65 => Op::IntegerDivide,
                    66 => Op::FloorDivide,
                    67 => Op::Remainder,
                    68 => Op::MakeRecord(r.count()?, r.count()?),
                    69 => Op::GetField(r.count()?, r.count()?),
                    70 => Op::ReadBytes,
                    71 => Op::WriteBytes,
                    72 => {
                        let target = r.count()?;
                        let positional_count = r.count()?;
                        let count = r.count()?;
                        let mut names = Vec::with_capacity(count);
                        for _ in 0..count {
                            names.push(r.string()?);
                        }
                        Op::PythonCallKw(target, positional_count, names)
                    }
                    73 => Op::HttpGet,
                    74 => Op::HttpErrorCode,
                    75 => Op::HttpErrorMessage,
                    76 => Op::JsonNull,
                    77 => Op::JsonBool,
                    78 => Op::JsonInt,
                    79 => Op::JsonFloat,
                    80 => Op::JsonText,
                    81 => Op::JsonArray,
                    82 => Op::JsonObject,
                    83 => Op::JsonPush,
                    84 => Op::JsonSet,
                    86 => Op::ArgsFrom,
                    87 => Op::HttpRequest,
                    88 => Op::Environment,
                    89 => Op::MakeTypedList(r.ty()?),
                    90 => Op::MakeTypedMap(r.ty()?),
                    91 => Op::ListPush,
                    92 => Op::ListSet,
                    93 => Op::FloatSqrt,
                    94 => Op::ListSetLocal(r.count()?),
                    95 => Op::HttpRequestWithTimeout,
                    97 => Op::JsonIntColumn,
                    98 => Op::JsonTextCategories,
                    99 => Op::JsonAsIntList,
                    100 => Op::JsonProjectColumns,
                    101 => Op::JsonTextCategoriesValues,
                    102 => Op::TextChars,
                    163 => Op::TextJoin,
                    164 => Op::JsonStringifyPairs,
                    165 if format_version >= 45 => Op::HttpResponseText,
                    165 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "HTTP response text decoding requires artifact format 45",
                        ));
                    }
                    166 if format_version >= 46 => Op::TextSlice,
                    166 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "Unicode scalar text slicing requires artifact format 46",
                        ));
                    }
                    167 if format_version >= 47 => Op::HttpResponseJson,
                    167 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "direct JSON decoding from HTTP response bytes requires artifact format 47",
                        ));
                    }
                    171 if format_version >= 50 => Op::JsonTryGetText,
                    172 if format_version >= 50 => Op::JsonTryGetInt,
                    171 | 172 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "fused JSON field accessors require artifact format 50",
                        ));
                    }
                    187 if format_version >= 58 => {
                        let code = r.u8()?;
                        let function = TlsFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("TLS instruction has unknown function code {code}"),
                            )
                        })?;
                        if format_version < function.format_version() {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "mutual TLS instructions require artifact format 61",
                            ));
                        }
                        Op::Tls(function)
                    }
                    187 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "TLS instructions require artifact format 58",
                        ));
                    }
                    186 if format_version >= 57 => {
                        let code = r.u8()?;
                        if code >= 10 && format_version < 90 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "tcp_peer requires artifact format 90",
                            ));
                        }
                        Op::Net(NetFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("socket instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    186 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "socket instructions require artifact format 57",
                        ));
                    }
                    185 if format_version >= 56 => {
                        let code = r.u8()?;
                        if code >= 3 && format_version < 76 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "core_count requires artifact format 76",
                            ));
                        }
                        if code >= 9 && format_version < 90 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "process_stop_requested requires artifact format 90",
                            ));
                        }
                        Op::Process(ProcessFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("process instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    185 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "subprocess and signal instructions require artifact format 56",
                        ));
                    }
                    184 if format_version >= 55 => {
                        let code = r.u8()?;
                        Op::Regex(RegexFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("regex instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    184 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "regular-expression instructions require artifact format 55",
                        ));
                    }
                    183 if format_version >= 54 => {
                        let code = r.u8()?;
                        if code >= 12 && format_version < 67 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "SHA-256 instructions require artifact format 67",
                            ));
                        }
                        if code >= 13 && format_version < 71 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "compression and tar instructions require artifact format 71",
                            ));
                        }
                        if code >= 18 && format_version < 73 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "ranged file reads and confined paths require artifact format 73",
                            ));
                        }
                        if code >= 38 && format_version < 100 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                BZIP2_XZ_FUNCTIONS_REQUIRE_100,
                            ));
                        }
                        if code >= 30 && format_version < 99 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                DEFLATE_FUNCTIONS_REQUIRE_99,
                            ));
                        }
                        if code >= 28 && format_version < 98 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                BROTLI_FUNCTIONS_REQUIRE_98,
                            ));
                        }
                        if code >= 26 && format_version < 97 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                ZSTD_EXTENSIONS_REQUIRE_97,
                            ));
                        }
                        if code == 25 && format_version < 91 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "fs_make_link requires artifact format 91",
                            ));
                        }
                        if code >= 22 && format_version < 91 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "fs_disk_usage, fs_free_space and fs_is_link require artifact format 91",
                            ));
                        }
                        if code >= 20 && format_version < 90 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "fs_set_mode and fs_mode require artifact format 90",
                            ));
                        }
                        Op::Fs(FsFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("filesystem instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    183 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "filesystem instructions require artifact format 54",
                        ));
                    }
                    182 if format_version >= 53 => {
                        let code = r.u8()?;
                        if code >= 12 && format_version < 59 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "SHA-1 and byte XOR instructions require artifact format 59",
                            ));
                        }
                        if code == 14 && format_version < 67 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "SHA-256 instructions require artifact format 67",
                            ));
                        }
                        if (15..=19).contains(&code) && format_version < 83 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "integer bit operations require artifact format 83",
                            ));
                        }
                        if code == 20 && format_version < 89 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "bytes indexing requires artifact format 89",
                            ));
                        }
                        if code >= 25 && format_version < CodecFunction::WIDE_BITS_FIRST_FORMAT {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "int_not, int_bit_length, int_bit_count, int_to_unsigned, int_to_signed, int_shift_right_logical, int_rotate_left and int_rotate_right require artifact format 111",
                            ));
                        }
                        if (21..=24).contains(&code)
                            && format_version < CodecFunction::BYTES_SEARCH_FIRST_FORMAT
                        {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "bytes_find, bytes_find_last, bytes_find_any and bytes_count require artifact format 109",
                            ));
                        }
                        Op::Codec(CodecFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("codec instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    182 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "byte, encoding and percent-encoding instructions require artifact format 53",
                        ));
                    }
                    177 if format_version >= 52 => {
                        let code = r.u8()?;
                        Op::Math(MathFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("math instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    178 if format_version >= 52 => Op::IntToFloat,
                    179 if format_version >= 52 => Op::FloatToInt,
                    180 if format_version >= 52 => Op::NumberToText,
                    181 if format_version >= 52 => Op::RandomMix,
                    188 if format_version >= 61 => Op::RandomSeed,
                    189 if format_version >= 61 => Op::RandomAdvance,
                    190 if format_version >= 61 => Op::RandomBits,
                    191 if format_version >= 61 => Op::RandomUnitFloat,
                    192 if format_version >= 61 => Op::RandomBelow,
                    193 if format_version >= 62 => {
                        let code = r.u8()?;
                        let function = ArrayFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("array instruction has unknown function code {code}"),
                            )
                        })?;
                        let code = r.u8()?;
                        let element = ElementType::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("array instruction has unknown element code {code}"),
                            )
                        })?;
                        if function.min_format() > format_version {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                format!(
                                    "{} requires artifact format {}",
                                    function.op_name(),
                                    function.min_format()
                                ),
                            ));
                        }
                        Op::Array(function, element)
                    }
                    194 if format_version >= 62 => Op::ArraySetLocal(r.count()?),
                    195 if format_version >= 64 => Op::CsvReadColumns,
                    195 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "csv_read_columns requires artifact format 64",
                        ));
                    }
                    196 if format_version >= 65 => Op::SortNatural,
                    197 if format_version >= 65 => Op::SortByKey(r.count()?),
                    196 | 197 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "general sort and sort_by with a key require artifact format 65",
                        ));
                    }
                    211..=220 if format_version < 76 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "together blocks require artifact format 76",
                        ));
                    }
                    211 => Op::TogetherEnter,
                    212 => Op::TogetherExit,
                    213 => Op::TaskWait,
                    214 => Op::TaskWaitWithin,
                    215 => Op::ChannelNew(r.ty()?),
                    216 => Op::ChannelSend,
                    217 => Op::ChannelReceive,
                    218 => Op::ChannelClose,
                    219 => Op::FirstReady(r.count()?),
                    220 => Op::FirstValue(r.count()?),
                    221 | 222 if format_version < 77 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "standard input reads require artifact format 77",
                        ));
                    }
                    223 if format_version < 78 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "cryptographic instructions require artifact format 78",
                        ));
                    }
                    223 => {
                        let code = r.u8()?;
                        let function = CryptoFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("crypto instruction has unknown function code {code}"),
                            )
                        })?;
                        if format_version < function.first_format() {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                format!(
                                    "crypto function code {code} requires artifact format {}",
                                    function.first_format()
                                ),
                            ));
                        }
                        Op::Crypto(function)
                    }
                    221 => Op::StdinReadLine,
                    222 => Op::StdinReadAll,
                    224 if format_version >= 88 => Op::Sleep,
                    224 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "the sleep instruction requires artifact format 88",
                        ));
                    }
                    225 if format_version >= 90 => Op::TextLower,
                    226 if format_version >= 90 => Op::TextUpper,
                    227 if format_version >= 90 => Op::JsonKeys,
                    228 if format_version >= 90 => Op::JsonStringifyPretty,
                    225..=228 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "text_lower, text_upper, json_keys and json_stringify_pretty require artifact format 90",
                        ));
                    }
                    229 if format_version >= 90 => Op::IntToTextRadix,
                    230 if format_version >= 90 => Op::TextParseIntRadix,
                    229..=230 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "int_to_text_radix and text_parse_int_radix require artifact format 90",
                        ));
                    }
                    231 if format_version >= 91 => Op::TomlGetTextList,
                    232 if format_version >= 91 => Op::TomlKeys,
                    231..=232 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "toml_get_text_list and toml_keys require artifact format 91",
                        ));
                    }
                    233 if format_version >= 92 => {
                        let code = r.u8()?;
                        Op::List(ListFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("list instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    233 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            LIST_FUNCTIONS_REQUIRE_92,
                        ));
                    }
                    250 if format_version >= 97 => {
                        let code = r.u8()?;
                        Op::Zstd(ZstdFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("zstd instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    250 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            ZSTD_EXTENSIONS_REQUIRE_97,
                        ));
                    }
                    251 if format_version >= 98 => {
                        let code = r.u8()?;
                        Op::Brotli(BrotliFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("Brotli instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    251 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            BROTLI_FUNCTIONS_REQUIRE_98,
                        ));
                    }
                    252 if format_version >= 99 => {
                        let code = r.u8()?;
                        Op::Deflate(DeflateFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("deflate instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    252 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            DEFLATE_FUNCTIONS_REQUIRE_99,
                        ));
                    }
                    254 if format_version >= 100 => {
                        let group = r.u8()?;
                        let code = r.u8()?;
                        match group {
                            0 => Op::Bzip2(Bzip2Function::from_code(code).ok_or_else(|| {
                                ArtifactError::new(
                                    "E_ARTIFACT_ENCODING",
                                    format!("bzip2 instruction has unknown function code {code}"),
                                )
                            })?),
                            1 => Op::Xz(XzFunction::from_code(code).ok_or_else(|| {
                                ArtifactError::new(
                                    "E_ARTIFACT_ENCODING",
                                    format!("xz instruction has unknown function code {code}"),
                                )
                            })?),
                            2 if format_version >= 101 => match code {
                                0 => Op::JsonStringifyWith,
                                1 => Op::JsonReformat,
                                2 => Op::JsonKeysOrdered,
                                _ => {
                                    return Err(ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        format!("JSON writer instruction has unknown function code {code}"),
                                    ));
                                }
                            },
                            2 => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    JSON_WRITE_REQUIRES_101,
                                ));
                            }
                            3 if format_version >= 102 => match code {
                                0 => Op::TomlParseWith,
                                1 => Op::TomlGetJson,
                                2 => Op::TomlPutJson,
                                3 => Op::TomlRemove,
                                4 => Op::TomlFromJson,
                                5 => Op::TomlKind,
                                6 => Op::TomlGetFloat,
                                7 => Op::TomlGetDatetime,
                                8 => Op::TomlPutFloat,
                                9 => Op::TomlPutDatetime,
                                10 => Op::TomlVersion,
                                11 => Op::TomlLen,
                                12 => Op::TomlGetInstant,
                                _ => {
                                    return Err(ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        format!(
                                            "TOML instruction has unknown function code {code}"
                                        ),
                                    ));
                                }
                            },
                            3 => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    TOML_COMPLETE_REQUIRES_102,
                                ));
                            }
                            4 if format_version >= 103 => match code {
                                0 => Op::UnicodeCase,
                                1 => Op::UnicodeIsNormalized,
                                2 => Op::UnicodeSegments,
                                3 => Op::UnicodeWidth,
                                4 => Op::UnicodeProperty,
                                5 => Op::UnicodeFlag,
                                6 => Op::UnicodeLookup,
                                7 => Op::UnicodeCompare,
                                8 => Op::UnicodeSortKey,
                                9 => Op::UnicodeCaselessEq,
                                10 => Op::UnicodeVersion,
                                11 => Op::UnicodeLocales,
                                12 if format_version >= BIDI_FIRST_FORMAT => Op::UnicodeBidiLevels,
                                13 if format_version >= BIDI_FIRST_FORMAT => Op::UnicodeBidiReorder,
                                12 | 13 => {
                                    return Err(ArtifactError::new(
                                        "E_ARTIFACT_VERSION",
                                        BIDI_REQUIRES_118,
                                    ));
                                }
                                _ => {
                                    return Err(ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        format!(
                                            "Unicode instruction has unknown function code {code}"
                                        ),
                                    ));
                                }
                            },
                            4 => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    UNICODE_COMPLETE_REQUIRES_103,
                                ));
                            }
                            5 if format_version >= 104 => match RegexFunction::from_code(code) {
                                Some(function) if function.is_group5() => Op::Regex(function),
                                _ => {
                                    return Err(ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        format!(
                                            "regex instruction has unknown function code {code}"
                                        ),
                                    ));
                                }
                            },
                            5 => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    REGEX_COMPLETE_REQUIRES_104,
                                ));
                            }
                            6 if format_version >= 105 => match XmlFunction::from_code(code) {
                                Some(function) => Op::Xml(function),
                                None => {
                                    return Err(ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        format!("XML instruction has unknown function code {code}"),
                                    ));
                                }
                            },
                            7 if format_version >= 105 => match CharsetFunction::from_code(code) {
                                Some(function) => Op::Charset(function),
                                None => {
                                    return Err(ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        format!(
                                            "charset instruction has unknown function code {code}"
                                        ),
                                    ));
                                }
                            },
                            6 | 7 => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    XML_CHARSET_REQUIRES_105,
                                ));
                            }
                            18 if format_version >= SHOW_FIRST_FORMAT => {
                                Op::Show(ShowFunction::from_code(code).ok_or_else(|| {
                                    ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        format!(
                                            "show instruction has unknown function code {code}"
                                        ),
                                    )
                                })?)
                            }
                            25 if format_version >= HTML_FIRST_FORMAT => {
                                Op::Html(HtmlFunction::from_code(code).ok_or_else(|| {
                                    ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        format!(
                                            "HTML instruction has unknown function code {code}"
                                        ),
                                    )
                                })?)
                            }
                            25 => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    HTML_REQUIRES_118,
                                ));
                            }
                            26 if format_version >= DOCUMENT_FIRST_FORMAT => Op::Document(
                                DocumentFunction::from_code(code).ok_or_else(|| {
                                    ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        format!(
                                            "document instruction has unknown function code {code}"
                                        ),
                                    )
                                })?,
                            ),
                            26 => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    DOCUMENT_REQUIRES_118,
                                ));
                            }
                            19 if format_version >= SHOW_FIRST_FORMAT && code == 0 => {
                                Op::Format(r.string()?)
                            }
                            20 if format_version >= SHOW_FIRST_FORMAT && code < 4 => {
                                Op::AssertFail {
                                    operands: code & 1 != 0,
                                    message: code & 2 != 0,
                                }
                            }
                            21 if format_version >= SHOW_FIRST_FORMAT && code == 0 => {
                                Op::AssertValues
                            }
                            22 if format_version >= SHOW_FIRST_FORMAT && code == 0 => {
                                let ty = r.ty()?;
                                let mut value = r.value()?;
                                adopt_record_names(&mut value, &records);
                                let constant = Constant::new(ty, value);
                                constants.push(constant.clone());
                                Op::Constant(Box::new(constant))
                            }
                            22 if format_version >= SHOW_FIRST_FORMAT && code == 1 => {
                                let index = r.count()?;
                                let constant = constants.get(index).ok_or_else(|| {
                                    ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        "a constant is used before it is written",
                                    )
                                })?;
                                Op::Constant(Box::new(constant.clone()))
                            }
                            18..=22 if format_version < SHOW_FIRST_FORMAT => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    SHOW_REQUIRES_117,
                                ));
                            }
                            23 | 24 if format_version >= SHOW_FIRST_FORMAT => {
                                let function =
                                    CollectionFunction::from_code(code).ok_or_else(|| {
                                        ArtifactError::new(
                                            "E_ARTIFACT_ENCODING",
                                            "collection instruction has unknown function code",
                                        )
                                    })?;
                                if group == 23 {
                                    Op::Collection(function)
                                } else if function.updates_local() {
                                    Op::CollectionLocal(function, r.count()?)
                                } else {
                                    return Err(ArtifactError::new(
                                        "E_ARTIFACT_ENCODING",
                                        "collection instruction cannot update a local",
                                    ));
                                }
                            }
                            23 | 24 => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    COLLECTIONS_REQUIRE_117,
                                ));
                            }
                            16 if format_version >= ParquetFunction::FIRST_FORMAT => {
                                match ParquetFunction::from_code(code) {
                                    Some(function) => Op::Parquet(function),
                                    None => {
                                        return Err(ArtifactError::new(
                                            "E_ARTIFACT_ENCODING",
                                            format!(
                                                "Parquet instruction has unknown function code {code}"
                                            ),
                                        ));
                                    }
                                }
                            }
                            16 => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    PARQUET_KEYED_REQUIRES_112,
                                ));
                            }
                            17 if format_version >= FramesFunction::FIRST_FORMAT => {
                                match FramesFunction::from_code(code) {
                                    Some(function) if function.min_format() > format_version => {
                                        return Err(ArtifactError::new(
                                            "E_ARTIFACT_VERSION",
                                            format!(
                                                "the frames package's kernel `{}` requires artifact format {}",
                                                function.op_name(),
                                                function.min_format()
                                            ),
                                        ));
                                    }
                                    Some(function) => Op::Frames(function),
                                    None => {
                                        return Err(ArtifactError::new(
                                            "E_ARTIFACT_ENCODING",
                                            format!(
                                                "frames instruction has unknown function code {code}"
                                            ),
                                        ));
                                    }
                                }
                            }
                            17 => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_VERSION",
                                    FRAMES_REQUIRES_113,
                                ));
                            }
                            _ => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_ENCODING",
                                    format!("compression instruction has unknown group {group}"),
                                ));
                            }
                        }
                    }
                    254 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            BZIP2_XZ_FUNCTIONS_REQUIRE_100,
                        ));
                    }
                    253 if format_version >= 99 => {
                        let code = r.u8()?;
                        if code >= 4 && format_version < 100 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                BZIP2_XZ_FUNCTIONS_REQUIRE_100,
                            ));
                        }
                        Op::Archive(ArchiveFunction::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_ENCODING",
                                format!("archive instruction has unknown function code {code}"),
                            )
                        })?)
                    }
                    253 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            DEFLATE_FUNCTIONS_REQUIRE_99,
                        ));
                    }
                    239 if format_version >= 96 => Op::ZstdCompress,
                    240 if format_version >= 96 => Op::ZstdDecompress,
                    241 if format_version >= 96 => Op::SnappyCompress,
                    242 if format_version >= 96 => Op::SnappyDecompress,
                    243 if format_version >= 96 => Op::Lz4Compress,
                    244 if format_version >= 96 => Op::Lz4Decompress,
                    245 if format_version >= 96 => Op::ParquetSchema,
                    246 if format_version >= 96 => Op::ParquetRows,
                    247 if format_version >= 96 => Op::ParquetReadColumns,
                    248 if format_version >= 96 => Op::ParquetReadColumnsBytes,
                    249 if format_version >= 96 => Op::ParquetWriteColumns,
                    239..=249 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            CODECS_AND_PARQUET_REQUIRE_96,
                        ));
                    }
                    238 if format_version >= 95 => Op::HostCall(r.count()?, r.count()?),
                    238 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            HOST_FUNCTIONS_REQUIRE_95,
                        ));
                    }
                    235 if format_version >= 94 => Op::FileOpenWriter,
                    236 if format_version >= 94 => Op::FileWrite,
                    237 if format_version >= 94 => Op::FileCloseWriter,
                    235..=237 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "file writers require artifact format 94",
                        ));
                    }
                    234 if format_version >= 93 => Op::JsonKeysInOrder,
                    234 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "json_keys_in_order requires artifact format 93",
                        ));
                    }
                    210 if format_version >= 74 => {
                        let target = r.count()?;
                        Op::MakeClosure(target, r.count()?)
                    }
                    210 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "closures require artifact format 74",
                        ));
                    }
                    198 if format_version >= 66 => Op::MakeFn(r.count()?),
                    199 if format_version >= 66 => Op::CallFn(r.count()?),
                    200 if format_version >= 66 => {
                        let code = r.u8()?;
                        if code >= HigherOrderKind::TryParallelMap.code() && format_version < 76 {
                            return Err(ArtifactError::new(
                                "E_ARTIFACT_VERSION",
                                "try_parallel_map requires artifact format 76",
                            ));
                        }
                        Op::HigherOrder(HigherOrderKind::from_code(code).ok_or_else(|| {
                            ArtifactError::new(
                                "E_ARTIFACT_OP",
                                format!("unknown higher-order operation code {code}"),
                            )
                        })?)
                    }
                    198..=200 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "function values require artifact format 66",
                        ));
                    }
                    201 if format_version >= 68 => Op::RandomBytes,
                    201 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "random bytes require artifact format 68",
                        ));
                    }
                    203 if format_version >= 70 => Op::LogAppend,
                    204 if format_version >= 70 => Op::LogDefaultLevel,
                    203 | 204 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "log instructions require artifact format 70",
                        ));
                    }
                    205 if format_version >= 71 => Op::GzipCompress,
                    206 if format_version >= 71 => Op::GzipDecompress,
                    207 if format_version >= 71 => Op::ZlibCompress,
                    208 if format_version >= 71 => Op::ZlibDecompress,
                    205..=208 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "compression instructions require artifact format 71",
                        ));
                    }
                    209 if format_version >= 72 => Op::YamlParse,
                    209 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "the YAML instruction requires artifact format 72",
                        ));
                    }
                    202 if format_version >= 69 => Op::SqliteBeginRead,
                    202 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "read transactions require artifact format 69",
                        ));
                    }
                    193 | 194 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "array instructions require artifact format 62",
                        ));
                    }
                    188..=192 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "64-bit random instructions require artifact format 61",
                        ));
                    }
                    177..=181 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "math, numeric conversion and random instructions require artifact format 52",
                        ));
                    }
                    173 if format_version >= 51 => Op::TextFind,
                    174 if format_version >= 51 => Op::TextSplit,
                    175 if format_version >= 51 => Op::TextReplace,
                    176 if format_version >= 51 => Op::TextTrim,
                    173..=176 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "native text search, split, replace and trim require artifact format 51",
                        ));
                    }
                    168 if format_version >= 48 => Op::TimeFormatUtcDate,
                    168 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "UTC date formatting requires artifact format 48",
                        ));
                    }
                    169 if format_version >= 49 => {
                        let record = r.count()?;
                        let field = r.count()?;
                        let nested = match r.u8()? {
                            0 => false,
                            1 => true,
                            _ => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_ENCODING",
                                    "typed map-record read has an invalid nesting flag",
                                ));
                            }
                        };
                        Op::MapRecordGet(record, field, nested)
                    }
                    169 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "typed map-record reads require artifact format 49",
                        ));
                    }
                    170 if format_version >= 49 => {
                        let record = r.count()?;
                        let field = r.count()?;
                        let nested = match r.u8()? {
                            0 => false,
                            1 => true,
                            _ => {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_ENCODING",
                                    "typed map-record update has an invalid nesting flag",
                                ));
                            }
                        };
                        Op::MapRecordSet(record, field, nested)
                    }
                    170 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "typed map-record updates require artifact format 49",
                        ));
                    }
                    103 => Op::ListPushLocal(r.count()?),
                    104 => Op::JsonPushLocal(r.count()?),
                    105 => Op::BytesFromInts,
                    106 => Op::BytesFromText,
                    107 => Op::BytesJoin,
                    108 => Op::Float64Bits,
                    109 => Op::FileOpenLines,
                    110 => Op::FileNextLine,
                    111 => Op::FileClose,
                    112 => Op::CsvOpen,
                    113 => Op::CsvNext,
                    114 => Op::CsvEncode,
                    115 => Op::JsonTryGet,
                    116 => Op::JsonTryIndex,
                    117 => Op::JsonTryText,
                    118 => Op::JsonTryInt,
                    119 => Op::JsonTryBool,
                    120 => Op::JsonTryFloat,
                    121 => Op::TimeParseDate,
                    122 => Op::TimeParseTimestamp,
                    123 => Op::TimeFormatUtc,
                    124 => Op::SemVerParse,
                    125 => Op::SemVerCompare,
                    126 => Op::CliParse,
                    127 => Op::FsWalk,
                    128 => Op::ListGetOption,
                    129 => Op::MapGetOption,
                    130 => Op::TextParseInt,
                    131 => Op::TextParseFloat,
                    132 => Op::SortBy(r.count()?),
                    133 => Op::TextCaseFold,
                    134 => Op::TextCollapseWhitespace,
                    135 => Op::TextNormalize,
                    136 => Op::CryptoHmacSha256,
                    137 => Op::CryptoVerifyHmacSha256,
                    138 => Op::SqliteOpen,
                    139 => Op::SqliteBegin,
                    140 => Op::SqliteExecute,
                    141 => Op::SqliteQuery,
                    142 => Op::SqliteCommit,
                    143 => Op::SqliteRollback,
                    144 => Op::SqliteClose,
                    145 => Op::TomlParse,
                    146 => Op::TomlHas,
                    147 => Op::TomlGetText,
                    148 => Op::TomlGetInt,
                    149 => Op::TomlGetBool,
                    150 => Op::TomlPutText,
                    151 => Op::TomlPutInt,
                    152 => Op::TomlPutBool,
                    153 => Op::TomlRender,
                    154 => Op::CalendarParse,
                    155 => Op::HttpRequestBytes,
                    156 => Op::UnixTimeMs,
                    157 => Op::TimeTodayLocal,
                    158 if format_version == 40 => Op::TimeResolveLocal,
                    159 if format_version == 40 => Op::TimeZoneDataVersion,
                    158 if format_version >= 41 => Op::SortByIntKey(r.count()?),
                    159 if format_version >= 41 => Op::MergeSortedByIntKey(r.count()?),
                    158 | 159 => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_VERSION",
                            "artifact uses an instruction newer than its declared format",
                        ));
                    }
                    160 => Op::JsonSetLocal(r.count()?),
                    161 if format_version >= 42 => Op::TimeResolveLocal,
                    162 if format_version >= 42 => Op::TimeZoneDataVersion,
                    _ => {
                        return Err(ArtifactError::new(
                            "E_ARTIFACT_OPCODE",
                            format!("unknown instruction tag {tag}"),
                        ));
                    }
                };
                code.push(Instruction { op, span });
            }
            functions.push(Function {
                name,
                parameters,
                result,
                local_count,
                code,
            });
        }
        let build_metadata = if format_version >= 15 {
            match r.u8()? {
                0 => None,
                1 => {
                    let compiler_version = r.string()?;
                    let target = r.string()?;
                    let (metadata_schema_version, source_sha256, dependency_lock_sha256) =
                        if format_version >= 16 {
                            let schema = r.u32()?;
                            if schema != 1 {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_METADATA_SCHEMA",
                                    format!("unsupported build metadata schema {schema}"),
                                ));
                            }
                            let source_digest = read_optional_string(&mut r)?;
                            let dependency_digest = read_optional_string(&mut r)?;
                            validate_digest(source_digest.as_deref(), "source")?;
                            validate_digest(dependency_digest.as_deref(), "dependency lock")?;
                            if source_digest.is_none() {
                                return Err(ArtifactError::new(
                                    "E_ARTIFACT_METADATA",
                                    "provenance build metadata is missing its source digest",
                                ));
                            }
                            (schema, source_digest, dependency_digest)
                        } else {
                            (0, None, None)
                        };
                    let resource_limits = ResourceLimits {
                        instruction_limit: r.u64()?,
                        allocation_limit_bytes: r.limit()?,
                        call_depth_limit: r.limit()?,
                        output_limit_bytes: r.limit()?,
                        max_integer_digits: r.limit()?,
                        max_text_bytes: r.limit()?,
                        max_collection_items: r.limit()?,
                        max_parallelism: r.limit()?,
                        max_file_bytes: r.limit()?,
                    };
                    let mut packages = Vec::new();
                    if format_version >= 60 {
                        for _ in 0..r.count()? {
                            let name = r.string()?;
                            let version = r.string()?;
                            let sha256 = r.string()?;
                            validate_digest(Some(&sha256), "package")?;
                            packages.push(PackageIdentity {
                                name,
                                version,
                                sha256,
                            });
                        }
                    }
                    Some(BuildMetadata {
                        metadata_schema_version,
                        compiler_version,
                        target,
                        source_sha256,
                        dependency_lock_sha256,
                        resource_limits,
                        packages,
                    })
                }
                tag => {
                    return Err(ArtifactError::new(
                        "E_ARTIFACT_METADATA",
                        format!("unknown build metadata tag {tag}"),
                    ));
                }
            }
        } else {
            None
        };
        if r.at != bytes.len() {
            return Err(ArtifactError::new(
                "E_ARTIFACT_TRAILING",
                "artifact contains trailing bytes",
            ));
        }
        let artifact = Self {
            format_version,
            compiled_source_sha256: build_metadata
                .as_ref()
                .and_then(|metadata| metadata.source_sha256.clone()),
            build_metadata,
            source_name,
            sources,
            entry,
            functions,
            externals,
            records,
        };
        if format_version < 17 && artifact_uses_bytes(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "artifact uses Bytes values or operations before format 17",
            ));
        }
        if format_version < 18 && artifact_uses_python_keywords(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "artifact uses Python keyword calls before format 18",
            ));
        }
        if format_version < 19 && artifact_uses_http(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "HTTP host calls require artifact format 19",
            ));
        }
        if format_version < 20 && artifact_uses_json_construction(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "JSON construction operations require artifact format 20",
            ));
        }
        if format_version < 21 && artifact_uses_atomic_text_write(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "atomic text replacement requires artifact format 21",
            ));
        }
        if format_version < 22 && artifact_uses_args_from(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "args_from requires artifact format 22",
            ));
        }
        if format_version < 23 && artifact_uses_http_request(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "general HTTP requests require artifact format 23",
            ));
        }
        if format_version < 24 && artifact_uses_environment(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "environment access requires artifact format 24",
            ));
        }
        if format_version < 25 && artifact_uses_typed_empty_collections(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "typed empty collection literals require artifact format 25",
            ));
        }
        if format_version < 26 && artifact_uses_list_updates_or_float_sqrt(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "immutable list updates and Float64 square root require artifact format 26",
            ));
        }
        if format_version < 27 && artifact_uses_http_request_timeout(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "per-request HTTP timeouts require artifact format 27",
            ));
        }
        if format_version < 28 && artifact_uses_program_stderr(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "program stderr output requires artifact format 28",
            ));
        }
        if format_version < 29 && artifact_uses_json_columns(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "JSON column operations require artifact format 29",
            ));
        }
        if format_version < 30 && artifact_uses_json_projection(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "streaming JSON column projection requires artifact format 30",
            ));
        }
        if format_version < 31 && artifact_uses_text_chars(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "text_chars requires artifact format 31",
            ));
        }
        if format_version < 32 && artifact_uses_list_push_local(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "in-place list push requires artifact format 32",
            ));
        }
        if format_version < 33 && artifact_uses_json_push_local(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "in-place JSON array push requires artifact format 33",
            ));
        }
        if format_version < 34 && artifact_uses_byte_construction(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "bounded byte construction operations require artifact format 34",
            ));
        }
        if format_version < 35 && artifact_uses_task4_data(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "Task 4 data operations require artifact format 35",
            ));
        }
        if format_version < 36 && artifact_uses_sort_by(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "stable generic sorting requires artifact format 36",
            ));
        }
        if format_version < 37 && artifact_uses_task5_services(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "artifact uses Task 5 services or native resource types before format 37",
            ));
        }
        if format_version < 38 && artifact_uses_http_request_bytes(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "artifact uses byte HTTP requests before format 38",
            ));
        }
        if format_version < 39 && artifact_uses_clock(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "artifact uses clock operations before format 39",
            ));
        }
        if format_version < 41 && artifact_uses_sort_by_int_key(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "stable integer-key sorting requires artifact format 41",
            ));
        }
        if format_version < 41 && artifact_uses_merge_sorted_by_int_key(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "stable integer-key feed merging requires artifact format 41",
            ));
        }
        if format_version < 41 && artifact_uses_json_set_local(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "in-place JSON object field updates require artifact format 41",
            ));
        }
        if (format_version < 40 || format_version == 41)
            && artifact_uses_temporal_resolution(&artifact)
        {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "local time resolution requires artifact format 40 or 42",
            ));
        }
        if format_version < 43 && artifact_uses_text_join(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "native text joining requires artifact format 43",
            ));
        }
        if format_version < 44 && artifact_uses_json_stringify_pairs(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "streaming grouped text-pair JSON serialization requires artifact format 44",
            ));
        }
        if format_version < 45 && artifact_uses_http_response_text(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "HTTP response text decoding requires artifact format 45",
            ));
        }
        if format_version < 46 && artifact_uses_text_slice(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "Unicode scalar text slicing requires artifact format 46",
            ));
        }
        if format_version < 47 && artifact_uses_http_response_json(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "direct JSON decoding from HTTP response bytes requires artifact format 47",
            ));
        }
        if format_version < 62 && artifact_uses_arrays(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "arrays require artifact format 62",
            ));
        }
        if format_version < 66 && artifact_uses_function_values(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "function values require artifact format 66",
            ));
        }
        if format_version < 48 && artifact_uses_time_format_utc_date(&artifact) {
            return Err(ArtifactError::new(
                "E_ARTIFACT_VERSION",
                "UTC date formatting requires artifact format 48",
            ));
        }
        validate_sort_comparator_effects(&artifact)
            .map_err(|message| ArtifactError::new("E_SORT_EFFECT", message))?;
        Ok(artifact)
    }
}

fn artifact_uses_bytes(artifact: &Artifact) -> bool {
    fn ty_has_bytes(ty: &Type) -> bool {
        match ty {
            Type::Bytes => true,
            Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
                ty_has_bytes(item)
            }
            Type::Result(ok, err) => ty_has_bytes(ok) || ty_has_bytes(err),
            _ => false,
        }
    }
    fn value_has_bytes(value: &Value) -> bool {
        match value {
            Value::Bytes(_) => true,
            Value::List(items) | Value::Record(_, items) => items.iter().any(value_has_bytes),
            Value::Map(items) => items.values().any(value_has_bytes),
            Value::SomeOf(value) | Value::OkOf(value) | Value::ErrOf(value) => {
                value_has_bytes(&value.get())
            }
            _ => false,
        }
    }
    artifact
        .records
        .iter()
        .any(|record| record.fields.iter().any(|field| ty_has_bytes(&field.ty)))
        || artifact.externals.iter().any(|external| {
            external.parameters.iter().any(ty_has_bytes) || ty_has_bytes(&external.result)
        })
        || artifact.functions.iter().any(|function| {
            function.parameters.iter().any(ty_has_bytes)
                || ty_has_bytes(&function.result)
                || function
                    .code
                    .iter()
                    .any(|instruction| match &instruction.op {
                        Op::ReadBytes | Op::WriteBytes => true,
                        Op::Const(value) => value_has_bytes(value),
                        _ => false,
                    })
        })
}

fn artifact_uses_python_keywords(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::PythonCallKw(_, _, _)))
    })
}

fn artifact_uses_http(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.parameters.iter().any(type_has_http_error)
            || type_has_http_error(&function.result)
            || function.code.iter().any(|instruction| {
                matches!(
                    instruction.op,
                    Op::HttpGet
                        | Op::HttpErrorCode
                        | Op::HttpErrorMessage
                        | Op::HttpRequestBytes
                        | Op::HttpResponseText
                        | Op::HttpResponseJson
                ) || matches!(&instruction.op, Op::Const(Value::HttpError(_)))
            })
    })
}

fn artifact_uses_http_request(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::HttpRequest | Op::HttpRequestWithTimeout | Op::HttpRequestBytes
            )
        })
    })
}

fn artifact_uses_http_request_timeout(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::HttpRequestWithTimeout))
    })
}

fn artifact_uses_http_request_bytes(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::HttpRequestBytes))
    })
}

fn artifact_uses_http_response_text(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::HttpResponseText))
    })
}

fn artifact_uses_http_response_json(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::HttpResponseJson))
    })
}

fn artifact_uses_time_format_utc_date(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::TimeFormatUtcDate))
    })
}

fn artifact_uses_fused_json_accessors(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::JsonTryGetText | Op::JsonTryGetInt))
    })
}

fn artifact_uses_map_record_update(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                &instruction.op,
                Op::MapRecordGet(_, _, _) | Op::MapRecordSet(_, _, _)
            )
        })
    })
}

fn artifact_uses_math_and_conversions(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Math(_) | Op::IntToFloat | Op::FloatToInt | Op::NumberToText | Op::RandomMix
            )
        })
    })
}

fn type_mentions_array(ty: &Type) -> bool {
    match ty {
        Type::Array(_) => true,
        Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
            type_mentions_array(item)
        }
        Type::Result(ok, err) => type_mentions_array(ok) || type_mentions_array(err),
        _ => false,
    }
}

fn artifact_uses_arrays(artifact: &Artifact) -> bool {
    artifact.records.iter().any(|record| {
        record
            .fields
            .iter()
            .any(|field| type_mentions_array(&field.ty))
    }) || artifact.externals.iter().any(|external| {
        external.parameters.iter().any(type_mentions_array) || type_mentions_array(&external.result)
    }) || artifact.functions.iter().any(|function| {
        function.parameters.iter().any(type_mentions_array)
            || type_mentions_array(&function.result)
            || function
                .code
                .iter()
                .any(|instruction| match &instruction.op {
                    Op::Array(_, _) | Op::ArraySetLocal(_) => true,
                    Op::MakeTypedList(ty) | Op::MakeTypedMap(ty) => type_mentions_array(ty),
                    _ => false,
                })
    })
}

fn artifact_uses_format_63_arrays(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(instruction.op, Op::Array(array_function, _) if array_function.min_format() >= 63)
        })
    })
}

fn artifact_uses_format_114_arrays(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(instruction.op, Op::Array(array_function, _) if array_function.min_format() >= 114)
        })
    })
}

fn artifact_uses_general_sort(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::SortNatural | Op::SortByKey(_)))
    })
}

fn artifact_uses_compression(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::GzipCompress
                    | Op::GzipDecompress
                    | Op::ZlibCompress
                    | Op::ZlibDecompress
                    | Op::Fs(
                        FsFunction::GzipCompressFile
                            | FsFunction::GzipDecompressFile
                            | FsFunction::TarWrite
                            | FsFunction::TarRead
                            | FsFunction::TarList
                            | FsFunction::TarWriteCompressed
                            | FsFunction::TarReadCompressed
                            | FsFunction::TarListCompressed
                            | FsFunction::ZipList
                            | FsFunction::ZipReadEntry
                            | FsFunction::ZipExtract
                            | FsFunction::ZipWrite
                    )
                    | Op::Archive(_)
            )
        })
    })
}

fn artifact_uses_static_files(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Fs(FsFunction::ReadRange | FsFunction::ConfinedPath)
            )
        })
    })
}

fn artifact_uses_yaml(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::YamlParse))
    })
}

fn artifact_uses_log(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::LogAppend | Op::LogDefaultLevel))
    })
}

fn artifact_uses_sqlite_begin_read(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::SqliteBeginRead))
    })
}

fn artifact_uses_random_bytes(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::RandomBytes))
    })
}

fn artifact_uses_crypto(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Crypto(_)))
    })
}

fn artifact_uses_bls_crypto(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Crypto(crypto) if crypto.first_format() == 80)
        })
    })
}

fn artifact_uses_tlock_crypto(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Crypto(crypto) if crypto.first_format() == 81)
        })
    })
}

fn artifact_uses_dagcbor_crypto(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Crypto(crypto) if crypto.first_format() == 82)
        })
    })
}

fn artifact_uses_chain_issuer_crypto(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Crypto(crypto) if crypto.first_format() >= 84)
        })
    })
}

fn artifact_uses_format_90_text_json(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::TextLower | Op::TextUpper | Op::JsonKeys | Op::JsonStringifyPretty
            )
        })
    })
}

const COLLECTIONS_REQUIRE_117: &str =
    "the list, map and Set functions of format 117 require artifact format 117";
const SHOW_REQUIRES_117: &str =
    "to_text, format specs, the text padding functions and assert values require artifact format 117";
const LIST_FUNCTIONS_REQUIRE_92: &str = "list_slice, list_concat, list_reverse, list_contains, list_index_of, list_count, list_range, list_range_step, list_sum, list_min, list_max, list_argsort, list_take and `+` on lists require artifact format 92";

fn artifact_uses_list_functions(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::List(_)))
    })
}

const JSON_WRITE_REQUIRES_101: &str =
    "json_stringify_ascii, json_stringify_with, json_reformat and json_keys_ordered require artifact format 101";

fn artifact_uses_json_write(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::JsonStringifyWith | Op::JsonReformat | Op::JsonKeysOrdered
            )
        })
    })
}

const BZIP2_XZ_FUNCTIONS_REQUIRE_100: &str = "bzip2, xz and LZMA compression and decompression, their file functions and zip entries written with a named method require artifact format 100";

fn artifact_uses_format_100_bzip2_xz(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Bzip2(_)
                    | Op::Xz(_)
                    | Op::Archive(ArchiveFunction::ZipPackMethod)
                    | Op::Fs(
                        FsFunction::Bzip2CompressFile
                            | FsFunction::Bzip2DecompressFile
                            | FsFunction::XzCompressFile
                            | FsFunction::XzDecompressFile
                            | FsFunction::LzmaAloneCompressFile
                            | FsFunction::LzmaAloneDecompressFile
                            | FsFunction::LzmaRawCompressFile
                            | FsFunction::LzmaRawDecompressFile
                            | FsFunction::ZipWriteMethod
                    )
            )
        })
    })
}

const DEFLATE_FUNCTIONS_REQUIRE_99: &str = "deflate levels, raw deflate, the checksums, zip archives and the tar compression functions require artifact format 99";

fn artifact_uses_format_99_deflate(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Deflate(_)
                    | Op::Archive(_)
                    | Op::Fs(
                        FsFunction::GzipCompressFileLevel
                            | FsFunction::TarWriteCompressed
                            | FsFunction::TarReadCompressed
                            | FsFunction::TarListCompressed
                            | FsFunction::ZipList
                            | FsFunction::ZipReadEntry
                            | FsFunction::ZipExtract
                            | FsFunction::ZipWrite
                    )
            )
        })
    })
}

const BROTLI_FUNCTIONS_REQUIRE_98: &str =
    "Brotli compression, decompression and the Brotli file functions require artifact format 98";

fn artifact_uses_format_98_brotli(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Brotli(_)
                    | Op::Fs(FsFunction::BrotliCompressFile | FsFunction::BrotliDecompressFile)
            )
        })
    })
}

const ZSTD_EXTENSIONS_REQUIRE_97: &str = "zstd levels, dictionaries, parallel and long-distance compression, window limits and zstd file functions require artifact format 97";

fn artifact_uses_format_97_zstd(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Zstd(_) | Op::Fs(FsFunction::ZstdCompressFile | FsFunction::ZstdDecompressFile)
            )
        })
    })
}

const CODECS_AND_PARQUET_REQUIRE_96: &str =
    "zstd, Snappy and LZ4 compression and Parquet files require artifact format 96";

fn artifact_uses_format_96_codecs_and_parquet(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::ZstdCompress
                    | Op::ZstdDecompress
                    | Op::SnappyCompress
                    | Op::SnappyDecompress
                    | Op::Lz4Compress
                    | Op::Lz4Decompress
                    | Op::ParquetSchema
                    | Op::ParquetRows
                    | Op::ParquetReadColumns
                    | Op::ParquetReadColumnsBytes
                    | Op::ParquetWriteColumns
            )
        })
    })
}

const HOST_FUNCTIONS_REQUIRE_95: &str = "host functions require artifact format 95";

fn artifact_uses_host_functions(artifact: &Artifact) -> bool {
    artifact
        .externals
        .iter()
        .any(|external| external.kind == ExternalKind::Host)
        || artifact.functions.iter().any(|function| {
            function
                .code
                .iter()
                .any(|instruction| matches!(instruction.op, Op::HostCall(_, _)))
        })
}

fn artifact_uses_file_writer(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::FileOpenWriter | Op::FileWrite | Op::FileCloseWriter
            )
        })
    })
}

fn artifact_uses_json_keys_in_order(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::JsonKeysInOrder))
    })
}

fn artifact_uses_toml_lists(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::TomlGetTextList | Op::TomlKeys))
    })
}

const FRAMES_REQUIRES_113: &str = "time zone lookup, batch timestamp parsing, the LZ4 frame format, CSV reading with options, Parquet row groups and byte writers require artifact format 113";

fn artifact_uses_frames_text(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Frames(f) if f.min_format() == FramesFunction::TEXT_FIRST_FORMAT)
        })
    })
}

fn artifact_uses_frames_orc(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Frames(f) if f.min_format() >= FramesFunction::ORC_FIRST_FORMAT)
        })
    })
}

fn artifact_uses_frames_io(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Frames(f) if f.min_format() == FramesFunction::IO_FIRST_FORMAT)
        })
    })
}

fn artifact_uses_frames_hdf(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Frames(f) if f.min_format() >= FramesFunction::HDF_FIRST_FORMAT)
        })
    })
}

fn artifact_uses_frames(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Frames(_)))
    })
}

const PARQUET_KEYED_REQUIRES_112: &str = "std:parquet with nested columns, bytes columns and encryption keys requires artifact format 112";

fn artifact_uses_parquet_keyed(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Parquet(_)))
    })
}

const HTML_REQUIRES_118: &str = "std:html (html_parse and the rest) requires artifact format 118";

const DOCUMENT_REQUIRES_118: &str = "reading PDF files, documents and images (pdf_read, document_read, image_decode and the rest) requires artifact format 118";

const XML_CHARSET_REQUIRES_105: &str = "std:xml (xml_parse and the rest), encoding_decode, encoding_decode_strict, encoding_name, quoted_printable_decode and quoted_printable_encode require artifact format 105";

fn artifact_uses_xml_or_charset(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Xml(_) | Op::Charset(_)))
    })
}

const REGEX_COMPLETE_REQUIRES_104: &str = "regex_compile, regex_match, regex_fullmatch, regex_search_from, regex_find_match, regex_find_all_matches, regex_group_names, regex_sub, regex_split_limit and regex_replace_count require artifact format 104";
const BIDI_REQUIRES_118: &str =
    "unicode_bidi_levels and unicode_bidi_reorder require artifact format 118";
const UNICODE_COMPLETE_REQUIRES_103: &str = "unicode_case, unicode_is_normalized, unicode_segments, unicode_width, unicode_property, unicode_flag, unicode_lookup, unicode_compare, unicode_sort_key, unicode_caseless_eq, unicode_version, unicode_locales require artifact format 103";

fn artifact_uses_regex_complete(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(
            |instruction| matches!(instruction.op, Op::Regex(function) if function.is_group5()),
        )
    })
}

fn artifact_uses_unicode_complete(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::UnicodeCase
                    | Op::UnicodeIsNormalized
                    | Op::UnicodeSegments
                    | Op::UnicodeWidth
                    | Op::UnicodeProperty
                    | Op::UnicodeFlag
                    | Op::UnicodeLookup
                    | Op::UnicodeCompare
                    | Op::UnicodeSortKey
                    | Op::UnicodeCaselessEq
                    | Op::UnicodeVersion
                    | Op::UnicodeLocales
                    | Op::UnicodeBidiLevels
                    | Op::UnicodeBidiReorder
            )
        })
    })
}

const TOML_COMPLETE_REQUIRES_102: &str = "toml_parse_with, toml_get_json, toml_put_json, toml_remove, toml_from_json, toml_kind, toml_get_float, toml_get_datetime, toml_put_float, toml_put_datetime, toml_version, toml_len and toml_get_instant require artifact format 102";

fn artifact_uses_toml_complete(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::TomlParseWith
                    | Op::TomlGetJson
                    | Op::TomlPutJson
                    | Op::TomlRemove
                    | Op::TomlFromJson
                    | Op::TomlKind
                    | Op::TomlGetFloat
                    | Op::TomlGetDatetime
                    | Op::TomlPutFloat
                    | Op::TomlPutDatetime
                    | Op::TomlVersion
                    | Op::TomlLen
                    | Op::TomlGetInstant
            )
        })
    })
}

fn artifact_uses_stop_requested(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(instruction.op, Op::Process(ProcessFunction::StopRequested))
        })
    })
}

fn artifact_uses_peer_address(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Net(NetFunction::PeerAddress)))
    })
}

fn artifact_uses_radix(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::IntToTextRadix | Op::TextParseIntRadix))
    })
}

fn artifact_uses_disk_usage(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Fs(FsFunction::DiskUsage | FsFunction::FreeSpace | FsFunction::IsLink)
            )
        })
    })
}

fn artifact_uses_make_link(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Fs(FsFunction::MakeLink)))
    })
}

fn artifact_uses_file_modes(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Fs(FsFunction::SetMode | FsFunction::Mode)
            )
        })
    })
}

fn artifact_uses_sleep(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Sleep))
    })
}

fn artifact_uses_crypto_from(artifact: &Artifact, format: u32) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Crypto(crypto) if crypto.first_format() == format)
        })
    })
}

fn artifact_uses_tsa_crypto(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Crypto(crypto) if crypto.first_format() == 87)
        })
    })
}

fn artifact_uses_ed25519_crypto(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Crypto(crypto) if crypto.first_format() == 86)
        })
    })
}

fn artifact_uses_x509_name_crypto(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Crypto(crypto) if crypto.first_format() == 85)
        })
    })
}

fn artifact_uses_signature_crypto(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Crypto(crypto) if crypto.first_format() >= 79)
        })
    })
}

fn artifact_uses_bytes_search(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Codec(
                    CodecFunction::BytesFind
                        | CodecFunction::BytesFindLast
                        | CodecFunction::BytesFindAny
                        | CodecFunction::BytesCount
                )
            )
        })
    })
}

fn artifact_uses_wide_bit_operations(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Codec(
                    CodecFunction::IntNot
                        | CodecFunction::IntBitLength
                        | CodecFunction::IntBitCount
                        | CodecFunction::IntToUnsigned
                        | CodecFunction::IntToSigned
                        | CodecFunction::IntShiftRightLogical
                        | CodecFunction::IntRotateLeft
                        | CodecFunction::IntRotateRight
                )
            )
        })
    })
}

fn artifact_uses_bytes_index(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Codec(CodecFunction::BytesAt)))
    })
}

fn artifact_uses_int_bit_operations(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Codec(
                    CodecFunction::IntAnd
                        | CodecFunction::IntOr
                        | CodecFunction::IntXor
                        | CodecFunction::IntShiftLeft
                        | CodecFunction::IntShiftRight
                )
            )
        })
    })
}

fn artifact_uses_stdin(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::StdinReadLine | Op::StdinReadAll))
    })
}

fn artifact_uses_core_count(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Process(ProcessFunction::CoreCount)
                    | Op::HigherOrder(HigherOrderKind::TryParallelMap | HigherOrderKind::StartTask)
                    | Op::TogetherEnter
                    | Op::TogetherExit
                    | Op::TaskWait
                    | Op::TaskWaitWithin
                    | Op::ChannelNew(_)
                    | Op::ChannelSend
                    | Op::ChannelReceive
                    | Op::ChannelClose
                    | Op::FirstReady(_)
                    | Op::FirstValue(_)
            )
        }) || function.parameters.iter().any(Type::contains_channel)
            || function.result.contains_channel()
    })
}

fn artifact_uses_sha256(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Codec(CodecFunction::Sha256) | Op::Fs(FsFunction::Sha256)
            )
        })
    })
}

fn artifact_uses_int_map(artifact: &Artifact) -> bool {
    artifact.records.iter().any(|record| {
        record
            .fields
            .iter()
            .any(|field| field.ty.contains_int_map())
    }) || artifact.externals.iter().any(|external| {
        external.parameters.iter().any(Type::contains_int_map) || external.result.contains_int_map()
    }) || artifact.functions.iter().any(|function| {
        function.parameters.iter().any(Type::contains_int_map)
            || function.result.contains_int_map()
            || function
                .code
                .iter()
                .any(|instruction| match &instruction.op {
                    Op::MakeTypedMap(ty) | Op::MakeTypedList(ty) => ty.contains_int_map(),
                    Op::Constant(constant) => constant.ty.contains_int_map(),
                    _ => false,
                })
    })
}

fn artifact_uses_closures(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::MakeClosure(..)))
    })
}

fn artifact_uses_function_values(artifact: &Artifact) -> bool {
    artifact
        .records
        .iter()
        .any(|record| record.fields.iter().any(|field| field.ty.contains_fn()))
        || artifact.externals.iter().any(|external| {
            external.parameters.iter().any(Type::contains_fn) || external.result.contains_fn()
        })
        || artifact.functions.iter().any(|function| {
            function.parameters.iter().any(Type::contains_fn)
                || function.result.contains_fn()
                || function
                    .code
                    .iter()
                    .any(|instruction| match &instruction.op {
                        Op::MakeFn(_)
                        | Op::MakeClosure(..)
                        | Op::CallFn(_)
                        | Op::HigherOrder(_) => true,
                        Op::MakeTypedList(ty) | Op::MakeTypedMap(ty) => ty.contains_fn(),
                        _ => false,
                    })
        })
}

fn artifact_uses_csv_read_columns(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::CsvReadColumns))
    })
}

fn artifact_uses_random_bits(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::RandomSeed
                    | Op::RandomAdvance
                    | Op::RandomBits
                    | Op::RandomUnitFloat
                    | Op::RandomBelow
            )
        })
    })
}

fn artifact_uses_sha1_or_xor(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::Codec(CodecFunction::Sha1 | CodecFunction::BytesXor)
            )
        })
    })
}

fn artifact_uses_codecs(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Codec(_)))
    })
}

fn artifact_uses_mutual_tls(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(&instruction.op, Op::Tls(function) if function.format_version() >= 61)
        })
    })
}

fn artifact_uses_tls(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Tls(_)))
    })
}

fn artifact_uses_net(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Net(_)))
    })
}

fn artifact_uses_process(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Process(_)))
    })
}

fn artifact_uses_regex(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Regex(_)))
    })
}

fn artifact_uses_fs(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Fs(_)))
    })
}

fn artifact_uses_native_text_search(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::TextFind | Op::TextSplit | Op::TextReplace | Op::TextTrim
            )
        })
    })
}

fn artifact_uses_text_slice(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::TextSlice))
    })
}

fn artifact_uses_clock(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::UnixTimeMs | Op::TimeTodayLocal))
    })
}

fn artifact_uses_temporal_resolution(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::TimeResolveLocal | Op::TimeZoneDataVersion
            )
        })
    })
}

fn artifact_uses_program_stderr(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::PrintErr))
    })
}

fn artifact_uses_environment(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::Environment))
    })
}

fn artifact_uses_typed_empty_collections(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::MakeTypedList(_) | Op::MakeTypedMap(_)))
    })
}

fn artifact_uses_list_updates_or_float_sqrt(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::ListPush | Op::ListSet | Op::FloatSqrt | Op::ListSetLocal(_)
            )
        })
    })
}

fn artifact_uses_json_construction(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::JsonNull
                    | Op::JsonBool
                    | Op::JsonInt
                    | Op::JsonFloat
                    | Op::JsonText
                    | Op::JsonArray
                    | Op::JsonObject
                    | Op::JsonPush
                    | Op::JsonSet
            )
        })
    })
}

fn artifact_uses_json_columns(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::JsonIntColumn | Op::JsonTextCategories | Op::JsonAsIntList
            )
        })
    })
}

fn artifact_uses_json_projection(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::JsonProjectColumns | Op::JsonTextCategoriesValues
            )
        })
    })
}

fn artifact_uses_text_chars(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::TextChars))
    })
}

fn artifact_uses_text_join(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::TextJoin))
    })
}

fn artifact_uses_json_stringify_pairs(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::JsonStringifyPairs))
    })
}

fn artifact_uses_list_push_local(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::ListPushLocal(_)))
    })
}

fn artifact_uses_json_push_local(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::JsonPushLocal(_)))
    })
}

fn artifact_uses_json_set_local(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::JsonSetLocal(_)))
    })
}

fn artifact_uses_byte_construction(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::BytesFromInts | Op::BytesFromText | Op::BytesJoin | Op::Float64Bits
            )
        })
    })
}

fn artifact_uses_task4_data(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function.code.iter().any(|instruction| {
            matches!(
                instruction.op,
                Op::FileOpenLines
                    | Op::FileNextLine
                    | Op::FileClose
                    | Op::CsvOpen
                    | Op::CsvNext
                    | Op::CsvEncode
                    | Op::JsonTryGet
                    | Op::JsonTryIndex
                    | Op::JsonTryText
                    | Op::JsonTryInt
                    | Op::JsonTryBool
                    | Op::JsonTryFloat
                    | Op::TimeParseDate
                    | Op::TimeParseTimestamp
                    | Op::TimeFormatUtc
                    | Op::SemVerParse
                    | Op::SemVerCompare
                    | Op::CliParse
                    | Op::FsWalk
                    | Op::ListGetOption
                    | Op::MapGetOption
                    | Op::TextParseInt
                    | Op::TextParseFloat
            )
        })
    })
}

fn artifact_uses_sort_by(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::SortBy(_)))
    })
}

fn artifact_uses_sort_by_int_key(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::SortByIntKey(_)))
    })
}

fn artifact_uses_merge_sorted_by_int_key(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::MergeSortedByIntKey(_)))
    })
}

fn artifact_uses_task5_services(artifact: &Artifact) -> bool {
    fn has_resource_type(ty: &Type) -> bool {
        match ty {
            Type::NativeResource(_) => true,
            Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
                has_resource_type(item)
            }
            Type::Result(ok, err) => has_resource_type(ok) || has_resource_type(err),
            _ => false,
        }
    }

    artifact.records.iter().any(|record| {
        record
            .fields
            .iter()
            .any(|field| has_resource_type(&field.ty))
    }) || artifact.externals.iter().any(|external| {
        external.parameters.iter().any(has_resource_type) || has_resource_type(&external.result)
    }) || artifact.functions.iter().any(|function| {
        function.parameters.iter().any(has_resource_type)
            || has_resource_type(&function.result)
            || function.code.iter().any(|instruction| {
                matches!(
                    instruction.op,
                    Op::TextCaseFold
                        | Op::TextCollapseWhitespace
                        | Op::TextNormalize
                        | Op::CryptoHmacSha256
                        | Op::CryptoVerifyHmacSha256
                        | Op::SqliteOpen
                        | Op::SqliteBegin
                        | Op::SqliteBeginRead
                        | Op::LogAppend
                        | Op::LogDefaultLevel
                        | Op::SqliteExecute
                        | Op::SqliteQuery
                        | Op::SqliteCommit
                        | Op::SqliteRollback
                        | Op::SqliteClose
                        | Op::TomlParse
                        | Op::TomlHas
                        | Op::TomlGetText
                        | Op::TomlGetTextList
                        | Op::TomlKeys
                        | Op::TomlGetInt
                        | Op::TomlGetBool
                        | Op::TomlPutText
                        | Op::TomlPutInt
                        | Op::TomlPutBool
                        | Op::TomlRender
                        | Op::TomlParseWith
                        | Op::TomlGetJson
                        | Op::TomlPutJson
                        | Op::TomlRemove
                        | Op::TomlFromJson
                        | Op::TomlKind
                        | Op::TomlGetFloat
                        | Op::TomlGetDatetime
                        | Op::TomlPutFloat
                        | Op::TomlPutDatetime
                        | Op::TomlVersion
                        | Op::TomlLen
                        | Op::TomlGetInstant
                        | Op::UnicodeCase
                        | Op::UnicodeIsNormalized
                        | Op::UnicodeSegments
                        | Op::UnicodeWidth
                        | Op::UnicodeProperty
                        | Op::UnicodeFlag
                        | Op::UnicodeLookup
                        | Op::UnicodeCompare
                        | Op::UnicodeSortKey
                        | Op::UnicodeCaselessEq
                        | Op::UnicodeVersion
                        | Op::UnicodeLocales
                        | Op::UnicodeBidiLevels
                        | Op::UnicodeBidiReorder
                        | Op::CalendarParse
                )
            })
    })
}

/// Validates that each named sort comparator/key function and its transitive call graph are pure.
pub fn validate_sort_comparator_effects(artifact: &Artifact) -> Result<(), String> {
    for caller in &artifact.functions {
        for instruction in &caller.code {
            let root = match instruction.op {
                Op::SortBy(root)
                | Op::SortByKey(root)
                | Op::SortByIntKey(root)
                | Op::MergeSortedByIntKey(root) => root,
                _ => continue,
            };
            // A key function whose own parameter holds a function value would call code this
            // check cannot see, so it is rejected; function values formed inside the call
            // graph are followed through `MakeFn` below.
            if let Some(root_function) = artifact.functions.get(root) {
                if root_function.parameters.iter().any(Type::contains_fn) {
                    return Err(format!(
                        "sort comparator `{}` takes a function value",
                        root_function.name
                    ));
                }
            }
            let mut pending = vec![root];
            let mut seen = HashSet::new();
            while let Some(index) = pending.pop() {
                if !seen.insert(index) {
                    continue;
                }
                let Some(callee) = artifact.functions.get(index) else {
                    return Err(format!(
                        "sort comparator references missing function {index}"
                    ));
                };
                for instruction in &callee.code {
                    match instruction.op {
                        Op::Call(target, _)
                        | Op::MakeFn(target)
                        | Op::MakeClosure(target, _)
                        | Op::SortBy(target)
                        | Op::SortByKey(target)
                        | Op::SortByIntKey(target)
                        | Op::MergeSortedByIntKey(target) => pending.push(target),
                        Op::Print
                        | Op::PrintErr
                        | Op::ReadText
                        | Op::WriteText
                        | Op::WriteTextAtomic
                        | Op::ReadBytes
                        | Op::WriteBytes
                        | Op::Args
                        | Op::ArgsFrom
                        | Op::Environment
                        | Op::PythonCall(_, _)
                        | Op::PythonCallKw(_, _, _)
                        | Op::HostCall(_, _)
                        | Op::HttpGet
                        | Op::HttpRequest
                        | Op::HttpRequestWithTimeout
                        | Op::FileOpenLines
                        | Op::FileNextLine
                        | Op::FileClose
                        | Op::FileOpenWriter
                        | Op::FileWrite
                        | Op::FileCloseWriter
                        | Op::ParquetSchema
                        | Op::ParquetRows
                        | Op::ParquetReadColumns
                        | Op::ParquetWriteColumns
                        | Op::Parquet(_)
                        | Op::Frames(
                            FramesFunction::CsvReadColumnsWith
                            | FramesFunction::CsvOpenColumns
                            | FramesFunction::CsvNextColumns
                            | FramesFunction::ParquetRowGroups
                            | FramesFunction::ParquetReadColumnsGroups
                            | FramesFunction::FileWriteBytes
                            | FramesFunction::FileCreatePiece
                            | FramesFunction::FileFinishPiece
                            | FramesFunction::PickleTextsRange
                            | FramesFunction::SqliteQueryColumns
                            | FramesFunction::SqliteInsertColumns,
                        )
                        | Op::CsvOpen
                        | Op::CsvNext
                        | Op::CsvReadColumns
                        | Op::FsWalk
                        | Op::RandomBytes
                        | Op::Sleep
                        | Op::StdinReadLine
                        | Op::StdinReadAll
                        | Op::HigherOrder(HigherOrderKind::ParallelMap)
                        | Op::HigherOrder(HigherOrderKind::TryParallelMap)
                        | Op::ParallelMap(_) => {
                            return Err(format!(
                                "sort comparator `{}` reaches an effectful operation",
                                callee.name
                            ));
                        }
                        _ => {}
                    }
                }
            }
        }
    }
    Ok(())
}

fn artifact_uses_atomic_text_write(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::WriteTextAtomic))
    })
}

fn artifact_uses_args_from(artifact: &Artifact) -> bool {
    artifact.functions.iter().any(|function| {
        function
            .code
            .iter()
            .any(|instruction| matches!(instruction.op, Op::ArgsFrom))
    })
}

fn type_has_http_error(ty: &Type) -> bool {
    match ty {
        Type::HttpError => true,
        Type::List(item) | Type::Map(item) | Type::IntMap(item) | Type::Option(item) => {
            type_has_http_error(item)
        }
        Type::Result(ok, err) => type_has_http_error(ok) || type_has_http_error(err),
        _ => false,
    }
}

const MAX_ARTIFACT_BYTES: usize = 64 * 1024 * 1024;
const MAX_ITEMS: usize = 1_000_000;

fn write_optional_string(w: &mut Writer, value: &Option<String>) -> Result<(), ArtifactError> {
    match value {
        Some(value) => {
            w.u8(1);
            w.string(value)?;
        }
        None => w.u8(0),
    }
    Ok(())
}

fn read_optional_string(r: &mut Reader<'_>) -> Result<Option<String>, ArtifactError> {
    match r.u8()? {
        0 => Ok(None),
        1 => Ok(Some(r.string()?)),
        tag => Err(ArtifactError::new(
            "E_ARTIFACT_METADATA",
            format!("unknown optional-string tag {tag}"),
        )),
    }
}

fn validate_digest(digest: Option<&str>, label: &str) -> Result<(), ArtifactError> {
    if digest.is_some_and(|value| {
        value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
    }) {
        return Err(ArtifactError::new(
            "E_ARTIFACT_METADATA",
            format!("{label} digest must be 64 hexadecimal characters"),
        ));
    }
    Ok(())
}

/// Gives every enum value inside `value` its definition's name, which carries the variants
/// `print` shows. A value made by the program already has it; one that came from outside (an
/// `invoke` argument, a host function's answer) was named by text alone. Call it only on a value
/// that `value_matches` accepted.
pub fn adopt_record_names(value: &mut Value, records: &[RecordDefinition]) {
    if records
        .iter()
        .any(|record| !record.name.variants().is_empty())
    {
        adopt_within(value, records);
    }
}

fn adopt_within(value: &mut Value, records: &[RecordDefinition]) {
    match value {
        Value::Record(name, fields) => {
            let Some(definition) = records
                .iter()
                .find(|record| record.name.as_str() == name.as_str())
            else {
                return;
            };
            if !RecordName::ptr_eq(name, &definition.name) {
                *name = definition.name.clone();
            }
            if fields.iter().any(may_hold_record) {
                for field in Shared::make_mut(fields) {
                    adopt_within(field, records);
                }
            }
        }
        Value::List(items) if items.iter().any(may_hold_record) => {
            for item in Shared::make_mut(items) {
                adopt_within(item, records);
            }
        }
        Value::Map(items)
            if items
                .iter_unordered()
                .any(|(_, item)| may_hold_record(item)) =>
        {
            let keys: Vec<_> = items.iter_unordered().map(|(key, _)| key.clone()).collect();
            let items = Shared::make_mut(items);
            for key in keys {
                if let Some(item) = items.get_mut(&key) {
                    adopt_within(item, records);
                }
            }
        }
        Value::SomeOf(inner) | Value::OkOf(inner) | Value::ErrOf(inner) => {
            inner.update(|inner| adopt_within(inner, records));
        }
        _ => {}
    }
}

fn may_hold_record(value: &Value) -> bool {
    matches!(
        value,
        Value::Record(..)
            | Value::List(_)
            | Value::Map(_)
            | Value::SomeOf(_)
            | Value::OkOf(_)
            | Value::ErrOf(_)
    )
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArtifactError {
    pub code: String,
    pub message: String,
}
impl ArtifactError {
    fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}
struct Writer(Vec<u8>);
impl Writer {
    fn u8(&mut self, n: u8) {
        self.0.push(n)
    }
    fn u32(&mut self, n: u32) {
        self.0.extend_from_slice(&n.to_le_bytes())
    }
    fn count(&mut self, n: usize) -> Result<(), ArtifactError> {
        if n > MAX_ITEMS {
            return Err(ArtifactError::new(
                "E_ARTIFACT_SIZE",
                "artifact collection exceeds item limit",
            ));
        }
        self.u32(n as u32);
        Ok(())
    }
    fn string(&mut self, s: &str) -> Result<(), ArtifactError> {
        self.count(s.len())?;
        self.0.extend_from_slice(s.as_bytes());
        Ok(())
    }
    fn blob(&mut self, bytes: &[u8]) -> Result<(), ArtifactError> {
        if bytes.len() > MAX_ARTIFACT_BYTES || bytes.len() > u32::MAX as usize {
            return Err(ArtifactError::new(
                "E_ARTIFACT_SIZE",
                "artifact byte value exceeds format limit",
            ));
        }
        self.u32(bytes.len() as u32);
        self.0.extend_from_slice(bytes);
        Ok(())
    }
    fn ty(&mut self, t: &Type) -> Result<(), ArtifactError> {
        match t {
            Type::Int => self.u8(0),
            Type::Bool => self.u8(1),
            Type::Text => self.u8(2),
            Type::Unit => self.u8(3),
            Type::List(item) => {
                self.u8(4);
                self.ty(item)?;
            }
            Type::Option(item) => {
                self.u8(10);
                self.ty(item)?;
            }
            Type::Map(item) => {
                self.u8(11);
                self.ty(item)?;
            }
            Type::IntMap(item) => {
                self.u8(20);
                self.ty(item)?;
            }
            Type::RecordApp(name, _) => {
                return Err(ArtifactError::new(
                    "E_ARTIFACT_TYPE",
                    format!(
                        "generic record `{name}` was not resolved before the artifact was written"
                    ),
                ));
            }
            Type::Float64 => self.u8(12),
            Type::Record(name) => {
                self.u8(13);
                self.string(name)?;
            }
            Type::Bytes => self.u8(14),
            Type::Result(ok, err) => {
                self.u8(5);
                self.ty(ok)?;
                self.ty(err)?;
            }
            Type::TaskError => self.u8(6),
            Type::Task(_) => {
                return Err(ArtifactError::new(
                    "E_ARTIFACT_TYPE",
                    "a task type cannot be written into an artifact; tasks stay inside their together: block",
                ));
            }
            Type::Channel(item) => {
                self.u8(21);
                self.ty(item)?;
            }
            Type::Json => self.u8(7),
            Type::JsonError => self.u8(8),
            Type::FileError => self.u8(9),
            Type::HttpError => self.u8(15),
            Type::NativeResource(name) => {
                self.u8(17);
                self.string(name)?;
            }
            Type::Array(element) => {
                self.u8(18);
                self.u8(element.code());
            }
            Type::Fn(parameters, result) => {
                self.u8(19);
                self.count(parameters.len())?;
                for parameter in parameters {
                    self.ty(parameter)?;
                }
                self.ty(result)?;
            }
        }
        Ok(())
    }
    fn span(&mut self, s: Span) {
        self.u32(s.source_id);
        for v in [s.start, s.end, s.line, s.column] {
            self.u64(v as u64)
        }
    }
    fn u64(&mut self, n: u64) {
        self.0.extend_from_slice(&n.to_le_bytes())
    }
    fn value(&mut self, v: &Value) -> Result<(), ArtifactError> {
        self.value_at(v, 0)
    }
    fn value_at(&mut self, v: &Value, depth: usize) -> Result<(), ArtifactError> {
        if depth > 64 {
            return Err(ArtifactError::new(
                "E_ARTIFACT_NESTING",
                "value nesting exceeds 64 levels",
            ));
        }
        match v {
            Value::Int(i) => {
                self.u8(0);
                self.string(&i.to_string())?
            }
            Value::Bool(b) => {
                self.u8(1);
                self.u8(u8::from(*b))
            }
            Value::Text(s) => {
                self.u8(2);
                self.string(s)?
            }
            Value::Unit => self.u8(3),
            Value::List(items) => {
                self.u8(4);
                self.count(items.len())?;
                for item in items.iter() {
                    self.value_at(item, depth + 1)?;
                }
            }
            Value::Float64List(items) => {
                self.u8(4);
                self.count(items.len())?;
                for item in items.iter() {
                    self.value_at(&Value::Float64(*item), depth + 1)?;
                }
            }
            Value::OkOf(value) => {
                self.u8(5);
                self.value_at(&value.get(), depth + 1)?;
            }
            Value::ErrOf(value) => {
                self.u8(6);
                self.value_at(&value.get(), depth + 1)?;
            }
            Value::TaskError(error) => {
                self.u8(7);
                self.string(&error.index.to_string())?;
                self.string(&error.code)?;
                self.string(&error.message)?;
                self.count(error.trace.len())?;
                for span in &error.trace {
                    self.span(*span);
                }
            }
            Value::Json(value) => {
                self.u8(8);
                let encoded = guion_json::to_string(&value.to_value()).map_err(|error| {
                    ArtifactError::new(
                        "E_ARTIFACT_JSON",
                        format!("cannot encode JSON value: {error}"),
                    )
                })?;
                self.string(&encoded)?;
            }
            Value::JsonError(error) => {
                self.u8(9);
                self.string(&error.code)?;
                self.string(&error.message)?;
                self.count(error.line)?;
                self.count(error.column)?;
            }
            Value::FileError(error) => {
                self.u8(10);
                self.string(&error.code)?;
                self.string(&error.message)?;
                self.count(error.trace.len())?;
                for span in &error.trace {
                    self.span(*span);
                }
            }
            Value::OptionNone => self.u8(11),
            Value::SomeOf(value) => {
                self.u8(12);
                self.value_at(&value.get(), depth + 1)?;
            }
            Value::Map(items) => {
                self.u8(13);
                self.count(items.len())?;
                for (key, value) in items.iter() {
                    self.string(key)?;
                    self.value_at(value, depth + 1)?;
                }
            }
            Value::Float64(value) => {
                self.u8(14);
                self.u64(value.get().to_bits());
            }
            Value::Record(name, fields) => {
                self.u8(15);
                self.string(name)?;
                self.count(fields.len())?;
                for field in fields.iter() {
                    self.value_at(field, depth + 1)?;
                }
            }
            Value::Bytes(bytes) => {
                self.u8(16);
                self.blob(bytes)?;
            }
            Value::HttpError(error) => {
                self.u8(17);
                self.string(&error.code)?;
                self.string(&error.message)?;
                self.count(error.trace.len())?;
                for span in &error.trace {
                    self.span(*span);
                }
            }
            Value::NativeResource(_) => {
                return Err(ArtifactError::new(
                    "E_ARTIFACT_RESOURCE",
                    "native resource handles cannot be serialized as constants",
                ));
            }
            Value::Array(_) => {
                return Err(ArtifactError::new(
                    "E_ARTIFACT_VALUE",
                    "arrays cannot be serialized as constants",
                ));
            }
            Value::Function(_) | Value::Closure(..) => {
                return Err(ArtifactError::new(
                    "E_ARTIFACT_VALUE",
                    "function values cannot be serialized as constants",
                ));
            }
            Value::Task(_) | Value::Channel(_) => {
                return Err(ArtifactError::new(
                    "E_ARTIFACT_VALUE",
                    "tasks and channels cannot be serialized as constants",
                ));
            }
        }
        Ok(())
    }
}
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}
impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], ArtifactError> {
        let end = self
            .at
            .checked_add(n)
            .ok_or_else(|| ArtifactError::new("E_ARTIFACT_SIZE", "artifact length overflow"))?;
        if end > self.bytes.len() {
            return Err(ArtifactError::new(
                "E_ARTIFACT_TRUNCATED",
                "artifact ended unexpectedly",
            ));
        }
        let out = &self.bytes[self.at..end];
        self.at = end;
        Ok(out)
    }
    fn u8(&mut self) -> Result<u8, ArtifactError> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32, ArtifactError> {
        Ok(u32::from_le_bytes(self.take(4)?.try_into().unwrap()))
    }
    fn u64(&mut self) -> Result<u64, ArtifactError> {
        Ok(u64::from_le_bytes(self.take(8)?.try_into().unwrap()))
    }
    fn limit(&mut self) -> Result<usize, ArtifactError> {
        usize::try_from(self.u64()?)
            .map_err(|_| ArtifactError::new("E_ARTIFACT_LIMIT", "resource limit exceeds host size"))
    }
    fn count(&mut self) -> Result<usize, ArtifactError> {
        let n = self.u32()? as usize;
        if n > MAX_ITEMS {
            return Err(ArtifactError::new(
                "E_ARTIFACT_SIZE",
                "artifact collection exceeds item limit",
            ));
        }
        Ok(n)
    }
    fn string(&mut self) -> Result<String, ArtifactError> {
        let n = self.count()?;
        String::from_utf8(self.take(n)?.to_vec())
            .map_err(|_| ArtifactError::new("E_ARTIFACT_UTF8", "artifact contains invalid UTF-8"))
    }
    fn blob(&mut self) -> Result<Vec<u8>, ArtifactError> {
        let n = self.u32()? as usize;
        if n > MAX_ARTIFACT_BYTES {
            return Err(ArtifactError::new(
                "E_ARTIFACT_SIZE",
                "artifact byte value exceeds format limit",
            ));
        }
        Ok(self.take(n)?.to_vec())
    }
    fn ty(&mut self) -> Result<Type, ArtifactError> {
        self.ty_at(0)
    }
    fn ty_at(&mut self, depth: usize) -> Result<Type, ArtifactError> {
        if depth > 64 {
            return Err(ArtifactError::new(
                "E_ARTIFACT_NESTING",
                "type nesting exceeds 64 levels",
            ));
        }
        match self.u8()? {
            0 => Ok(Type::Int),
            1 => Ok(Type::Bool),
            2 => Ok(Type::Text),
            3 => Ok(Type::Unit),
            4 => Ok(Type::List(Box::new(self.ty_at(depth + 1)?))),
            5 => Ok(Type::Result(
                Box::new(self.ty_at(depth + 1)?),
                Box::new(self.ty_at(depth + 1)?),
            )),
            6 => Ok(Type::TaskError),
            7 => Ok(Type::Json),
            8 => Ok(Type::JsonError),
            9 => Ok(Type::FileError),
            10 => Ok(Type::Option(Box::new(self.ty_at(depth + 1)?))),
            11 => Ok(Type::Map(Box::new(self.ty_at(depth + 1)?))),
            12 => Ok(Type::Float64),
            13 => Ok(Type::Record(self.string()?)),
            14 => Ok(Type::Bytes),
            15 => Ok(Type::HttpError),
            17 => Ok(Type::NativeResource(self.string()?)),
            18 => {
                let code = self.u8()?;
                ElementType::from_code(code)
                    .map(Type::Array)
                    .ok_or_else(|| {
                        ArtifactError::new(
                            "E_ARTIFACT_TYPE",
                            format!("unknown array element code {code}"),
                        )
                    })
            }
            20 => Ok(Type::IntMap(Box::new(self.ty_at(depth + 1)?))),
            21 => Ok(Type::Channel(Box::new(self.ty_at(depth + 1)?))),
            19 => {
                let count = self.count()?;
                if count > 255 {
                    return Err(ArtifactError::new(
                        "E_ARTIFACT_TYPE",
                        "function type has more than 255 parameters",
                    ));
                }
                let mut parameters = Vec::with_capacity(count);
                for _ in 0..count {
                    parameters.push(self.ty_at(depth + 1)?);
                }
                Ok(Type::Fn(parameters, Box::new(self.ty_at(depth + 1)?)))
            }
            _ => Err(ArtifactError::new("E_ARTIFACT_TYPE", "unknown type tag")),
        }
    }
    fn span(&mut self) -> Result<Span, ArtifactError> {
        Ok(Span {
            source_id: self.u32()?,
            start: self.u64()? as usize,
            end: self.u64()? as usize,
            line: self.u64()? as usize,
            column: self.u64()? as usize,
        })
    }
    fn value(&mut self) -> Result<Value, ArtifactError> {
        self.value_at(0)
    }
    fn value_at(&mut self, depth: usize) -> Result<Value, ArtifactError> {
        if depth > 64 {
            return Err(ArtifactError::new(
                "E_ARTIFACT_NESTING",
                "value nesting exceeds 64 levels",
            ));
        }
        match self.u8()? {
            0 => BigInt::parse(&self.string()?)
                .map(Value::Int)
                .map_err(|_| ArtifactError::new("E_ARTIFACT_INT", "invalid integer encoding")),
            1 => match self.u8()? {
                0 => Ok(Value::Bool(false)),
                1 => Ok(Value::Bool(true)),
                _ => Err(ArtifactError::new(
                    "E_ARTIFACT_BOOL",
                    "invalid boolean encoding",
                )),
            },
            2 => Ok(Value::Text(self.string()?.into())),
            3 => Ok(Value::Unit),
            4 => {
                let n = self.count()?;
                let mut items = Vec::with_capacity(n);
                for _ in 0..n {
                    items.push(self.value_at(depth + 1)?);
                }
                Ok(Value::from_list_items(items))
            }
            5 => Ok(Value::ResultOk(self.value_at(depth + 1)?)),
            6 => Ok(Value::ResultErr(self.value_at(depth + 1)?)),
            7 => {
                let index = BigInt::parse(&self.string()?)
                    .map_err(|_| ArtifactError::new("E_ARTIFACT_INT", "invalid task index"))?;
                let code = self.string()?;
                let message = self.string()?;
                let n = self.count()?;
                let mut trace = Vec::with_capacity(n);
                for _ in 0..n {
                    trace.push(self.span()?);
                }
                Ok(Value::TaskError(Box::new(TaskErrorValue {
                    index,
                    code,
                    message,
                    trace,
                })))
            }
            8 => guion_json::from_str(&self.string()?)
                .map(SharedJson::from_value)
                .map(Value::Json)
                .map_err(|_| ArtifactError::new("E_ARTIFACT_JSON", "invalid JSON value encoding")),
            9 => Ok(Value::JsonError(Box::new(JsonErrorValue {
                code: self.string()?,
                message: self.string()?,
                line: self.count()?,
                column: self.count()?,
            }))),
            10 => Ok(Value::FileError(Box::new(FileErrorValue {
                code: self.string()?,
                message: self.string()?,
                trace: {
                    let count = self.count()?;
                    let mut trace = Vec::with_capacity(count);
                    for _ in 0..count {
                        trace.push(self.span()?);
                    }
                    trace
                },
            }))),
            11 => Ok(Value::OptionNone),
            12 => Ok(Value::OptionSome(self.value_at(depth + 1)?)),
            13 => {
                let n = self.count()?;
                let mut items = TextMap::new();
                for _ in 0..n {
                    let key = self.string()?;
                    let value = self.value_at(depth + 1)?;
                    if items.insert(key, value).is_some() {
                        return Err(ArtifactError::new("E_ARTIFACT_MAP", "duplicate map key"));
                    }
                }
                Ok(Value::Map(Shared::new(items)))
            }
            14 => {
                let value = f64::from_bits(self.u64()?);
                Float64::new(value).map(Value::Float64).ok_or_else(|| {
                    ArtifactError::new("E_ARTIFACT_FLOAT", "non-finite Float64 encoding")
                })
            }
            15 => {
                let name = self.string()?;
                let count = self.count()?;
                let mut fields = Vec::with_capacity(count);
                for _ in 0..count {
                    fields.push(self.value_at(depth + 1)?);
                }
                Ok(Value::Record(name.into(), Shared::new(fields)))
            }
            16 => Ok(Value::Bytes(Shared::new(self.blob()?))),
            17 => Ok(Value::HttpError(Box::new(HttpErrorValue {
                code: self.string()?,
                message: self.string()?,
                trace: {
                    let count = self.count()?;
                    let mut trace = Vec::with_capacity(count);
                    for _ in 0..count {
                        trace.push(self.span()?);
                    }
                    trace
                },
            }))),
            _ => Err(ArtifactError::new("E_ARTIFACT_VALUE", "unknown value tag")),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RuntimeError {
    pub code: String,
    pub message: String,
    pub trace: Vec<Span>,
    /// `(used, limit)` for an `R_STEP_LIMIT` error; `None` for every other code.
    pub step_usage: Option<(u64, u64)>,
    /// For an access denial, the exact grant that would have allowed the effect.
    /// Boxed so the error stays small on every `Result` that carries it.
    pub grant: Option<Box<GrantHint>>,
}

impl RuntimeError {
    pub fn new(code: impl Into<String>, message: impl Into<String>, span: Span) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            trace: vec![span],
            step_usage: None,
            grant: None,
        }
    }

    pub fn with_grant(mut self, grant: GrantHint) -> Self {
        self.grant = Some(Box::new(grant));
        self
    }
}

/// The exact `guion.toml` entry and command-line flag that would grant one denied effect.
///
/// `table` and `key` name the manifest entry (`None` for a grant that has no manifest entry,
/// such as an extra file folder); `value` is the one array element to add, or `true` for the
/// clock; `flag` is the complete per-run form, ready to paste after `guion run`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GrantHint {
    pub table: Option<String>,
    pub key: Option<String>,
    pub value: String,
    pub flag: String,
}

impl GrantHint {
    pub fn network_host(host: &str) -> Self {
        Self::entry("network", "hosts", host, "--allow-http-host")
    }

    pub fn command(name: &str) -> Self {
        Self::entry("process", "commands", name, "--allow-command")
    }

    /// The entry that allows one host function: `[capabilities] host = ["namespace:function"]`.
    /// There is no command-line flag; an embedding application grants it in its `HostPolicy`.
    pub fn host_function(name: &str) -> Self {
        Self {
            table: Some("capabilities".into()),
            key: Some("host".into()),
            value: name.into(),
            flag: String::new(),
        }
    }

    pub fn clock() -> Self {
        Self {
            table: Some("clock".into()),
            key: Some("enabled".into()),
            value: "true".into(),
            flag: "--allow-clock".into(),
        }
    }

    pub fn environment_variable(name: &str) -> Self {
        Self {
            table: Some("environment".into()),
            key: Some("variables".into()),
            value: name.into(),
            flag: String::new(),
        }
    }

    pub fn socket_connect(target: &str) -> Self {
        Self::entry("sockets", "connect", target, "--allow-connect")
    }

    pub fn socket_bind(target: &str) -> Self {
        Self::entry("sockets", "bind", target, "--allow-bind")
    }

    pub fn file_root(directory: &str) -> Self {
        Self {
            table: None,
            key: None,
            value: directory.into(),
            flag: format!("--file-root {directory}"),
        }
    }

    fn entry(table: &str, key: &str, value: &str, flag: &str) -> Self {
        Self {
            table: Some(table.into()),
            key: Some(key.into()),
            value: value.into(),
            flag: format!("{flag} {value}"),
        }
    }

    /// The manifest line to add, for example `[network] hosts = ["api.github.com"]`.
    pub fn manifest_line(&self) -> Option<String> {
        let (table, key) = (self.table.as_deref()?, self.key.as_deref()?);
        Some(if self.value == "true" && key == "enabled" {
            format!("[{table}] {key} = true")
        } else {
            format!("[{table}] {key} = [{:?}]", self.value)
        })
    }

    /// The two-line "how to fix it" text shown under a denial.
    pub fn fix_it(&self) -> String {
        let mut text = String::new();
        if let Some(line) = self.manifest_line() {
            text.push_str(&format!("  add to guion.toml:   {line}\n"));
        }
        if !self.flag.is_empty() {
            text.push_str(&format!(
                "  or for one run:      guion run {} <file>",
                self.flag
            ));
        } else {
            text = text.trim_end().to_owned();
        }
        text
    }
}

/// Whether an operation changes something outside the program, or consumes something from it: a
/// file written, a request or message sent, a command started, input read, a database or log
/// written, a task started. Buffered output and reads that can be repeated are not.
pub fn is_outside_effect(op: &Op) -> bool {
    match op {
        Op::WriteText
        | Op::WriteTextAtomic
        | Op::WriteBytes
        | Op::ParquetWriteColumns
        | Op::Parquet(ParquetFunction::WriteColumns)
        | Op::Frames(
            FramesFunction::FileWriteBytes
            | FramesFunction::FileCreatePiece
            | FramesFunction::FileFinishPiece,
        )
        | Op::PythonCall(..)
        | Op::PythonCallKw(..)
        | Op::HostCall(..)
        | Op::HttpGet
        | Op::HttpRequest
        | Op::HttpRequestWithTimeout
        | Op::HttpRequestBytes
        | Op::Net(_)
        | Op::Tls(_)
        | Op::TogetherEnter
        | Op::TaskWait
        | Op::TaskWaitWithin
        | Op::ChannelNew(_)
        | Op::ChannelSend
        | Op::ChannelReceive
        | Op::ChannelClose
        | Op::StdinReadLine
        | Op::StdinReadAll
        | Op::FileOpenWriter
        | Op::FileWrite
        | Op::FileCloseWriter
        | Op::LogAppend
        | Op::SqliteOpen
        | Op::SqliteBegin
        | Op::SqliteBeginRead
        | Op::SqliteExecute
        | Op::SqliteQuery
        | Op::SqliteCommit
        | Op::SqliteRollback
        | Op::SqliteClose
        | Op::HigherOrder(HigherOrderKind::StartTask) => true,
        Op::Fs(function) => function.writes(),
        Op::Process(function) => matches!(
            function,
            ProcessFunction::Run
                | ProcessFunction::Start
                | ProcessFunction::Line
                | ProcessFunction::Write
                | ProcessFunction::CloseInput
                | ProcessFunction::Wait
                // Reading the pending signal takes it: a second read would see nothing.
                | ProcessFunction::SignalPoll
        ),
        _ => false,
    }
}

/// Whether any function reachable from `roots` can perform an outside effect.
pub fn reaches_outside_effect(artifact: &Artifact, roots: &[usize]) -> bool {
    reaches_instruction(artifact, roots, is_outside_effect)
}

/// Whether any function reachable from `roots` holds an instruction `wanted` accepts; calls
/// through function values of unknown origin count every function the artifact turns into a value.
pub fn reaches_instruction(
    artifact: &Artifact,
    roots: &[usize],
    wanted: impl Fn(&Op) -> bool,
) -> bool {
    let mut seen = vec![false; artifact.functions.len()];
    let mut pending: Vec<usize> = roots.to_vec();
    // Every function the artifact turns into a value, for calls through a function value whose
    // origin cannot be followed (read out of a container, passed through a parameter).
    let mut address_taken: Option<Vec<usize>> = None;
    while let Some(index) = pending.pop() {
        let Some(function) = artifact.functions.get(index) else {
            continue;
        };
        if std::mem::replace(&mut seen[index], true) {
            continue;
        }
        for instruction in &function.code {
            if wanted(&instruction.op) {
                return true;
            }
            if matches!(instruction.op, Op::CallFn(_) | Op::HigherOrder(_)) {
                let taken = address_taken.get_or_insert_with(|| {
                    artifact
                        .functions
                        .iter()
                        .flat_map(|function| function.code.iter())
                        .filter_map(|instruction| match &instruction.op {
                            Op::MakeFn(target) | Op::MakeClosure(target, _) => Some(*target),
                            _ => None,
                        })
                        .collect()
                });
                pending.extend(taken.iter().copied());
            }
            if let Op::Call(target, _)
            | Op::MakeFn(target)
            | Op::MakeClosure(target, _)
            | Op::ParallelMap(target)
            | Op::SortBy(target)
            | Op::SortByKey(target)
            | Op::SortByIntKey(target)
            | Op::MergeSortedByIntKey(target) = &instruction.op
            {
                pending.push(*target);
            }
        }
    }
    false
}

#[cfg(test)]
mod held_tests {
    use super::{BigInt, Float64, Held, RecordName, Shared, SharedText, TextMap, Value};

    fn samples() -> Vec<Value> {
        let big = BigInt::parse("123456789012345678901234567890").unwrap();
        vec![
            Value::Unit,
            Value::OptionNone,
            Value::Bool(true),
            Value::Int(BigInt::from_i64(i64::MIN)),
            Value::Int(BigInt::from_i64(7)),
            Value::Int(big),
            Value::Float64(Float64::new(-0.5).unwrap()),
            Value::Function(3),
            Value::Text(SharedText::from("held")),
            Value::Bytes(Shared::new(vec![1, 2, 3])),
            Value::List(Shared::new(vec![
                Value::Bool(false),
                Value::Text("x".into()),
            ])),
            Value::Float64List(Shared::new(vec![Float64::new(1.5).unwrap()])),
            Value::Map(Shared::new(TextMap::new())),
            Value::Record(
                RecordName::from("Point"),
                Shared::new(vec![Value::Int(BigInt::from_i64(1))]),
            ),
            Value::OptionSome(Value::ResultErr(Value::Text("deep".into()))),
            Value::ResultOk(Value::OptionSome(Value::Record(
                RecordName::from("Point"),
                Shared::new(vec![Value::Unit]),
            ))),
            nested(4, Value::OptionNone),
            nested(5, Value::Int(BigInt::from_i64(-3))),
            nested(6, Value::Text("six".into())),
            nested(13, Value::List(Shared::new(vec![Value::Bool(true)]))),
        ]
    }

    /// `value` inside `depth` wrappers, of the three kinds in turn.
    fn nested(depth: usize, value: Value) -> Value {
        (0..depth).fold(value, |inner, level| match level % 3 {
            0 => Value::OptionSome(inner),
            1 => Value::ResultOk(inner),
            _ => Value::ResultErr(inner),
        })
    }

    /// Wrappers around a one-word value are written beside it, five at most; the sixth is
    /// in a box. Each is still its own wrapper when read.
    #[test]
    fn wrappers_are_counted_and_read_one_at_a_time() {
        let held = Held::new(nested(3, Value::Int(BigInt::from_i64(8))));
        assert_eq!(held.wrappers(), 3);
        assert_eq!(*held.base(), Value::Int(BigInt::from_i64(8)));
        assert!(held.boxed().is_none());
        // The value held is Err(Ok(Some(8))): the wrapper added last is the outermost.
        let Value::ErrOf(second) = &*held.get() else {
            panic!("the outermost wrapper is Err")
        };
        let Value::OkOf(first) = &*second.get() else {
            panic!("the next wrapper is Ok")
        };
        assert_eq!(
            *first.get(),
            Value::OptionSome(Value::Int(BigInt::from_i64(8)))
        );
        assert_eq!(Held::new(nested(5, Value::Unit)).wrappers(), 5);
        let six = Held::new(nested(6, Value::Unit));
        assert_eq!(six.wrappers(), 0);
        assert!(matches!(six.boxed(), Some(Value::ErrOf(_))));
        let record = Value::Record(RecordName::from("P"), Shared::new(vec![]));
        let wrapped = Held::new(Value::OptionSome(record.clone()));
        assert_eq!(wrapped.wrappers(), 1);
        assert_eq!(*wrapped.base(), record);
        assert!(wrapped.boxed().is_none());
        assert!(wrapped.as_record().is_none());
        assert!(Held::new(record).as_record().is_some());
    }

    #[test]
    fn a_wrapper_is_as_large_as_a_value_was() {
        assert_eq!(size_of::<Held>(), 16);
        assert_eq!(size_of::<Value>(), 24);
    }

    /// Every value comes back out of a wrapper as it went in, by view, by copy and by move, and
    /// is written the same way.
    #[test]
    fn a_held_value_is_the_value_put_in() {
        for value in samples() {
            let held = Held::new(value.clone());
            assert_eq!(*held.get(), value);
            assert_eq!(held.to_value(), value);
            assert_eq!(format!("{:?}", held), format!("{:?}", value));
            assert_eq!(format!("{held}"), format!("{value}"));
            let copy = held.clone();
            assert!(copy == held);
            assert_eq!(copy.into_value(), value);
            assert_eq!(held.into_value(), value);
            assert_eq!(
                format!("{:?}", Value::OptionSome(Box::new(value.clone()))),
                format!("OptionSome({value:?})")
            );
            assert_eq!(
                Value::ResultOk(Box::new(value.clone())),
                Value::ResultOk(value)
            );
        }
    }

    /// Reading a held text or list takes no count and gives none back, and a copy made from
    /// the view is a count like any other.
    #[test]
    fn a_view_leaves_the_count_alone() {
        let text = SharedText::from("counted");
        let items = Shared::new(vec![Value::Unit]);
        let held_text = Held::new(Value::Text(text.clone()));
        let held_list = Held::new(Value::List(items.clone()));
        assert_eq!(SharedText::strong_count(&text), 2);
        {
            let view = held_text.get();
            assert_eq!(SharedText::strong_count(&text), 2);
            let copy = Value::clone(&view);
            assert_eq!(SharedText::strong_count(&text), 3);
            drop(copy);
            let list_view = held_list.get();
            assert_eq!(Shared::strong_count(&items), 2);
            assert!(matches!(&*list_view, Value::List(seen) if Shared::ptr_eq(seen, &items)));
        }
        assert_eq!(SharedText::strong_count(&text), 2);
        assert_eq!(held_text.as_text().map(|held| &**held), Some("counted"));
        drop(held_text);
        drop(held_list);
        assert_eq!(SharedText::strong_count(&text), 1);
        assert_eq!(Shared::strong_count(&items), 1);
    }

    #[test]
    fn a_held_value_is_changed_in_place() {
        let mut held = Held::new(Value::Int(BigInt::from_i64(1)));
        held.update(|value| *value = Value::Text("now text".into()));
        assert_eq!(held.to_value(), Value::Text("now text".into()));
        let mut boxed = Held::new(Value::OptionSome(Value::Unit));
        boxed.update(|value| *value = Value::Bool(true));
        assert_eq!(boxed.to_value(), Value::Bool(true));
        assert_eq!(
            Held::new(Value::Int(BigInt::from_i64(9))).as_small_int(),
            Some(9)
        );
    }
}

#[cfg(test)]
mod key_hash_tests {
    use super::*;

    /// A text remembers its map hash, and forgets it when an append changes its bytes.
    #[test]
    fn an_append_changes_the_remembered_hash() {
        let mut text = SharedText::concat("ab", "c", 16, true);
        assert_eq!(text.key_hash(), TextMap::hash_key("abc"));
        assert_eq!(text.key_hash(), TextMap::hash_key("abc"));
        assert!(SharedText::try_append(&mut text, "d"));
        assert_eq!(text.key_hash(), TextMap::hash_key("abcd"));
    }
}
