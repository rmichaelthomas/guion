//! The pure functions of `Op::Frames` (artifact format 113), shared by the native runtime and the
//! browser VM: time zone lookup, batch timestamp parsing, the LZ4 frame format and CSV from bytes.

use crate::csv_table::{self, CsvError, Meter};
use crate::strptime::Format;
use crate::{
    allocation_limit_error, charge_allocation, entropy_error_value, file_error_result, Budget,
    VmLimits,
};
use guion_model::{
    ArrayData, ArrayValue, BigInt, FramesFunction, RuntimeError, Shared, Span, Value,
};
use guion_sort::ColdSort as _;

fn text_of(value: &Value, span: Span) -> Result<String, RuntimeError> {
    match value {
        Value::Text(text) => Ok(text.to_string()),
        _ => Err(RuntimeError::new("R_TYPE_INVALID", "expected Text", span)),
    }
}

fn int_value(value: i64) -> Value {
    Value::Int(BigInt::from_i64(value))
}

fn time_error(code: &str, message: impl Into<String>) -> Value {
    Value::ResultErr(Box::new(Value::Record(
        "TimeError".into(),
        Shared::new(vec![
            Value::Text(code.into()),
            Value::Text(message.into().as_str().into()),
        ]),
    )))
}

/// The offset in seconds east of UTC that `zone` has at `seconds`, for an IANA name or a fixed
/// offset (`Z`, `+HH`, `+HHMM`, `+HH:MM`).
fn zone_offset(zone: &str, seconds: i64) -> Result<i64, (&'static str, String)> {
    if zone.contains('\0') {
        return Err((
            "E_TIMEZONE_UNKNOWN",
            "time zone identifier contains a NUL byte".to_owned(),
        ));
    }
    if let Some(found) = guion_tz::zone_for_tzid(zone) {
        return Ok(i64::from(found.offset_at(seconds)));
    }
    if zone == "Z" {
        return Ok(0);
    }
    let bytes = zone.as_bytes();
    if let [sign @ (b'+' | b'-'), rest @ ..] = bytes {
        let digits: Vec<u8> = rest.iter().copied().filter(|b| *b != b':').collect();
        let colon_ok = rest.len() != 5 || rest[2] == b':';
        if digits.iter().all(u8::is_ascii_digit)
            && matches!(digits.len(), 2 | 4)
            && colon_ok
            && rest.iter().filter(|b| **b == b':').count() <= 1
        {
            let hours = i64::from(digits[0] - b'0') * 10 + i64::from(digits[1] - b'0');
            let minutes = if digits.len() == 4 {
                i64::from(digits[2] - b'0') * 10 + i64::from(digits[3] - b'0')
            } else {
                0
            };
            if hours <= 23 && minutes <= 59 {
                let offset = hours * 3600 + minutes * 60;
                return Ok(if *sign == b'-' { -offset } else { offset });
            }
        }
    }
    Err((
        "E_TIMEZONE_UNKNOWN",
        "time zone identifier is not present in Guion's packaged data".to_owned(),
    ))
}

fn instant_micros(value: &Value, span: Span) -> Result<i64, RuntimeError> {
    match value {
        Value::Record(_, fields) => match fields.first() {
            Some(Value::Int(micros)) => micros.to_i64().ok_or_else(|| {
                RuntimeError::new("R_TYPE_INVALID", "the instant is out of range", span)
            }),
            _ => Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "expected Instant",
                span,
            )),
        },
        _ => Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "expected Instant",
            span,
        )),
    }
}

fn csv_meter<'a>(
    budget: &'a Budget,
    charge: &'a mut dyn FnMut(usize) -> bool,
    release: &'a mut dyn FnMut(usize),
    cancelled: &'a dyn Fn() -> bool,
) -> Meter<'a> {
    let _ = budget;
    Meter {
        charge,
        release,
        cancelled,
    }
}

/// What a CSV error is as a result value or a fault: `Err` for a fault of the run, `Ok` for the
/// `FileError` value the program sees.
pub fn csv_error_value(
    error: CsvError,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    match error {
        CsvError::Allocation(bytes) => Err(allocation_limit_error(budget, bytes, span)),
        CsvError::Cancelled => Err(RuntimeError::new(
            "R_CANCELLED",
            "the invocation was stopped while it read the CSV data",
            span,
        )),
        CsvError::Io(message) => Ok(file_error_result(RuntimeError::new(
            "R_FILE_READ",
            message,
            span,
        ))),
        CsvError::Fault {
            code,
            message,
            line,
            column,
        } => {
            let mut error = RuntimeError::new(code, message, span);
            if line > 0 {
                error.trace = vec![Span {
                    line,
                    column,
                    ..span
                }];
            }
            Ok(file_error_result(error))
        }
    }
}

/// The options of a CSV read, from the program's `Map[Text, Text]`.
pub fn csv_options(
    map: &Value,
    span: Span,
) -> Result<Result<csv_table::Options, CsvError>, RuntimeError> {
    let Value::Map(map) = map else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "CSV options must be Map[Text, Text]",
            span,
        ));
    };
    let mut pairs: Vec<(String, String)> = Vec::new();
    for (key, value) in map.iter() {
        let Value::Text(value) = value else {
            return Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "CSV options must be Map[Text, Text]",
                span,
            ));
        };
        pairs.push((key.to_string(), value.to_string()));
    }
    // Options that depend on each other are applied in a fixed order.
    pairs.cold_sort();
    Ok(csv_table::Options::from_pairs(
        pairs.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    ))
}

/// The bytes the result of a CSV read holds beyond the arrays the reader already charged.
pub fn columns_overhead(value: &Value) -> usize {
    match value {
        Value::List(items) => items.iter().map(|_| 256).sum::<usize>() + items.len() * 8,
        _ => 0,
    }
}

/// Runs one pure `Op::Frames` function over its operands (in push order).
pub fn run_frames(
    function: FramesFunction,
    operands: Vec<Value>,
    limits: &VmLimits,
    decompress_ceiling: u64,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let value = match function {
        FramesFunction::TimeLocalDatetime | FramesFunction::TimeZoneOffset => {
            let micros = instant_micros(&operands[0], span)?;
            let zone = text_of(&operands[1], span)?;
            let seconds = micros.div_euclid(1_000_000);
            match zone_offset(&zone, seconds) {
                Err((code, message)) => time_error(code, message),
                Ok(offset) if function == FramesFunction::TimeZoneOffset => {
                    Value::ResultOk(Box::new(int_value(offset)))
                }
                Ok(offset) => match micros.checked_add(offset * 1_000_000) {
                    None => time_error(
                        "E_TIME_RANGE",
                        "the local time is outside the supported microsecond range",
                    ),
                    Some(local) => {
                        let days = local.div_euclid(86_400_000_000);
                        let into_day = local.rem_euclid(86_400_000_000);
                        let (year, month, day) = guion_tz::civil_from_days(days);
                        let whole = into_day / 1_000_000;
                        Value::ResultOk(Box::new(Value::Record(
                            "LocalDateTime".into(),
                            Shared::new(vec![
                                int_value(year),
                                int_value(i64::from(month)),
                                int_value(i64::from(day)),
                                int_value(whole / 3600),
                                int_value(whole % 3600 / 60),
                                int_value(whole % 60),
                                int_value(into_day - whole * 1_000_000),
                            ]),
                        )))
                    }
                },
            }
        }
        FramesFunction::TimeParseTimestamps => {
            let Value::List(texts) = &operands[0] else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "time_parse_timestamps requires List[Text]",
                    span,
                ));
            };
            let format = text_of(&operands[1], span)?;
            let compiled = match Format::compile(&format) {
                Ok(compiled) => compiled,
                Err(fault) => {
                    return charge_and(budget, span, time_error(fault.code, fault.message));
                }
            };
            let count = texts.len();
            charge_allocation(budget, count * 9, span)?;
            let mut micros: Vec<i64> = Vec::with_capacity(count);
            let mut ok: Vec<bool> = Vec::with_capacity(count);
            let mut first_error: i64 = -1;
            let mut error_code = String::new();
            let mut error_message = String::new();
            for (index, item) in texts.iter().enumerate() {
                let Value::Text(text) = item else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "time_parse_timestamps requires List[Text]",
                        span,
                    ));
                };
                match compiled.parse(text.as_ref()) {
                    Ok(value) => {
                        micros.push(value);
                        ok.push(true);
                    }
                    Err(fault) => {
                        micros.push(0);
                        ok.push(false);
                        if first_error < 0 {
                            first_error = index as i64;
                            error_code = fault.code.to_owned();
                            error_message = fault.message;
                        }
                    }
                }
            }
            Value::ResultOk(Box::new(Value::Record(
                "TimestampBatch".into(),
                Shared::new(vec![
                    Value::Array(Shared::new(ArrayValue::vector(ArrayData::I64(micros)))),
                    Value::Array(Shared::new(ArrayValue::vector(ArrayData::Bool(ok)))),
                    int_value(first_error),
                    Value::Text(error_code.as_str().into()),
                    Value::Text(error_message.as_str().into()),
                ]),
            )))
        }
        FramesFunction::TextEntryInts
        | FramesFunction::TextEntryMap
        | FramesFunction::TextEntryMask
        | FramesFunction::TextDictionary
        | FramesFunction::FormatInstants => {
            crate::frames_text::run_text(function, &operands, budget, span)?
        }
        FramesFunction::ArrowText => crate::frames_text::arrow_text(&operands, budget, span)?,
        FramesFunction::PackedText => crate::frames_packed::packed_text(&operands, budget, span)?,
        FramesFunction::HtmlTable => {
            crate::frames_html_table::html_table(&operands, limits, budget, span)?
        }
        FramesFunction::HtmlParse => {
            let Value::Bytes(data) = &operands[0] else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "html_parse requires Bytes",
                    span,
                ));
            };
            // What the tree takes is charged as it grows, 4,096 nodes at a time, and the page's text twice at the
            // start. A page that needs more is an `Err`, not a fault.
            let node_cap = limits.max_collection_items.min(guion_html::lxml::MAX_NODES);
            if !budget.allocate(data.len().saturating_mul(2)) {
                return Ok(Value::ResultErr(Box::new(entropy_error_value(
                    "E_HTML_LIMIT",
                    "the page needs more memory than the allocation limit allows".to_owned(),
                ))));
            }
            match guion_html::lxml::parse(data, node_cap, &mut |bytes| budget.allocate(bytes)) {
                Ok(tree) => {
                    let ints = |items: Vec<i64>| {
                        Value::from_list_items(items.into_iter().map(int_value).collect())
                    };
                    let texts = |items: Vec<String>| {
                        Value::from_list_items(
                            items.into_iter().map(|t| Value::Text(t.into())).collect(),
                        )
                    };
                    Value::ResultOk(Box::new(Value::Record(
                        "HtmlNodes".into(),
                        Shared::new(vec![
                            texts(tree.tag),
                            texts(tree.text),
                            ints(tree.parent),
                            ints(tree.first),
                            ints(tree.last),
                            ints(tree.next),
                            ints(tree.attr_start),
                            ints(tree.attr_count),
                            texts(tree.attr_name),
                            texts(tree.attr_value),
                        ]),
                    )))
                }
                Err(message) => {
                    Value::ResultErr(Box::new(entropy_error_value("E_HTML_LIMIT", message)))
                }
            }
        }
        FramesFunction::XlsxSheet => {
            crate::frames_xlsx::xlsx_sheet(&operands, limits, decompress_ceiling, budget, span)?
        }
        FramesFunction::XlsxSharedStrings => crate::frames_xlsx::xlsx_shared_strings(
            &operands,
            limits,
            decompress_ceiling,
            budget,
            span,
        )?,
        FramesFunction::Moments => crate::frames_kernels::moments(&operands, budget, span)?,
        FramesFunction::RoundEven => crate::frames_kernels::round_even(&operands, budget, span)?,
        FramesFunction::RunningExtreme => {
            crate::frames_kernels::running_extreme(&operands, budget, span)?
        }
        FramesFunction::ArrowColumn => crate::frames_arrow::arrow_column(&operands, budget, span)?,
        FramesFunction::BytesGather => crate::frames_text::bytes_gather(&operands, budget, span)?,
        FramesFunction::BytesTextColumn => {
            crate::frames_text::bytes_text_column(&operands, budget, span)?
        }
        FramesFunction::SasExpand => crate::frames_sas::sas_expand(&operands, budget, span)?,
        FramesFunction::SasPages => crate::frames_sas::sas_pages(&operands, budget, span)?,
        FramesFunction::BytesExpand => crate::frames_text::bytes_expand(&operands, budget, span)?,
        FramesFunction::BitsUnpack => crate::frames_text::bits_unpack(&operands, budget, span)?,
        FramesFunction::BitsPack => crate::frames_text::bits_pack(&operands, budget, span)?,
        FramesFunction::NonfiniteRows => crate::frames_text::nonfinite_rows(&operands, span)?,
        FramesFunction::InfiniteRows => crate::frames_text::infinite_rows(&operands, span)?,
        FramesFunction::FiniteFlags => crate::frames_text::finite_flags(&operands, budget, span)?,
        FramesFunction::F64Blank => crate::frames_text::f64_blank(&operands, budget, span)?,
        FramesFunction::OrcRleDecode => crate::frames_orc::rle_decode(&operands, budget, span)?,
        FramesFunction::OrcByteRleDecode => {
            crate::frames_orc::byte_rle_decode(&operands, budget, span)?
        }
        FramesFunction::OrcRleEncode => crate::frames_orc::rle_encode(&operands, budget, span)?,
        FramesFunction::OrcByteRleEncode => {
            crate::frames_orc::byte_rle_encode(&operands, budget, span)?
        }
        FramesFunction::OrcBoolEncode => crate::frames_orc::bool_encode(&operands, budget, span)?,
        FramesFunction::OrcDecimalsDecode => {
            crate::frames_orc::decimals_decode(&operands, budget, span)?
        }
        FramesFunction::OrcDecimalsRange => {
            crate::frames_orc::decimals_range(&operands, budget, span)?
        }
        FramesFunction::OrcBloomBuild => crate::frames_orc::bloom_build(&operands, budget, span)?,
        FramesFunction::OrcSpreadI64 => crate::frames_orc::spread_i64(&operands, budget, span)?,
        FramesFunction::OrcSpreadF64 => crate::frames_orc::spread_f64(&operands, budget, span)?,
        FramesFunction::OrcDecimalsEncode => {
            crate::frames_orc::decimals_encode(&operands, budget, span)?
        }
        FramesFunction::LzoDecompress => {
            crate::frames_hdf::lzo_decompress(&operands, budget, span)?
        }
        FramesFunction::BloscDecompress => {
            crate::frames_hdf::blosc_decompress(&operands, budget, span)?
        }
        FramesFunction::PickleTexts => crate::frames_text::pickle_texts(&operands, budget, span)?,
        FramesFunction::LzoCompress => {
            crate::frames_hdf_pack::lzo_compress(&operands, budget, span)?
        }
        FramesFunction::BloscCompress => {
            crate::frames_hdf_pack::blosc_compress(&operands, budget, span)?
        }
        FramesFunction::LzfDecompress => {
            crate::frames_hdf::lzf_decompress(&operands, budget, span)?
        }
        FramesFunction::RuntimeLimit => {
            let name = text_of(&operands[0], span)?;
            let found = match name.as_str() {
                "collection_items" => limits.max_collection_items,
                "file_bytes" => limits.max_file_bytes,
                "text_bytes" => limits.max_text_bytes,
                "allocation_bytes" => budget.allocation.limit(),
                _ => usize::MAX,
            };
            int_value(if found == usize::MAX {
                -1
            } else {
                i64::try_from(found).unwrap_or(i64::MAX)
            })
        }
        FramesFunction::TextParseColumn => {
            let name = text_of(&operands[0], span)?;
            let views = crate::frames_text::entries_of(&operands[1], span)?;
            let options = match csv_options(&operands[2], span)? {
                Ok(options) => options,
                Err(error) => return csv_error_value(error, budget, span),
            };
            // The cells are copied once and the column built once.
            charge_allocation(
                budget,
                views.iter().map(|v| v.len() + 24).sum::<usize>(),
                span,
            )?;
            match csv_table::text_column(&name, &views, &options) {
                Ok(column) => {
                    let value = csv_table::columns_value(vec![column]);
                    charge_allocation(budget, columns_overhead(&value), span)?;
                    Value::ResultOk(Box::new(value))
                }
                Err(error) => return csv_error_value(error, budget, span),
            }
        }
        FramesFunction::RenderRows => {
            crate::frames_json::run_json(function, &operands, budget, span)?
        }
        FramesFunction::JsonReadColumns => {
            let Value::Bytes(data) = &operands[0] else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "json_read_columns requires Bytes",
                    span,
                ));
            };
            let (lines, nrows, pack) = crate::frames_json::read_options(&operands[1], span)?;
            let mut charge = |bytes: usize| budget.allocate(bytes);
            let mut release = |bytes: usize| budget.refund_allocation(bytes);
            let cancelled = || budget.is_cancelled();
            let mut meter = csv_meter(budget, &mut charge, &mut release, &cancelled);
            match crate::frames_json::read_columns(data, lines, nrows, pack, &mut meter) {
                Ok(columns) => {
                    let value = crate::frames_json::columns_value(columns);
                    charge_allocation(budget, columns_overhead(&value), span)?;
                    return Ok(Value::ResultOk(Box::new(value)));
                }
                Err(error) => return csv_error_value(error, budget, span),
            }
        }
        FramesFunction::TimeParseTimestampWith => {
            let text = text_of(&operands[0], span)?;
            let format = text_of(&operands[1], span)?;
            let outcome =
                Format::compile(&format).and_then(|compiled| compiled.parse(text.as_ref()));
            match outcome {
                Ok(value) => {
                    charge_allocation(budget, 64, span)?;
                    Value::ResultOk(Box::new(Value::Record(
                        "Instant".into(),
                        Shared::new(vec![int_value(value)]),
                    )))
                }
                Err(fault) => charge_and(budget, span, time_error(fault.code, fault.message))?,
            }
        }
        FramesFunction::Lz4FrameCompress => {
            let Value::Bytes(data) = &operands[0] else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "compression input must be Bytes",
                    span,
                ));
            };
            let packed = crate::lz4_frame::compress(data);
            charge_allocation(budget, packed.len(), span)?;
            Value::Bytes(Shared::new(packed))
        }
        FramesFunction::Lz4FrameDecompress => {
            let (Value::Bytes(data), Value::Int(max_output)) = (&operands[0], &operands[1]) else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "lz4_frame_decompress requires Bytes and an Int ceiling",
                    span,
                ));
            };
            let outcome = crate::compress::effective_limit(
                max_output,
                budget.decompress_ceiling(decompress_ceiling),
            )
            .and_then(|limit| crate::lz4_frame::decompress(data, limit));
            match outcome {
                Ok(unpacked) => {
                    charge_allocation(budget, unpacked.len(), span)?;
                    Value::ResultOk(Box::new(Value::Bytes(Shared::new(unpacked))))
                }
                Err(found) => {
                    Value::ResultErr(Box::new(entropy_error_value(found.code, found.message)))
                }
            }
        }
        FramesFunction::CsvReadColumnsBytes => {
            let Value::Bytes(data) = &operands[0] else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "csv_read_columns_bytes requires Bytes",
                    span,
                ));
            };
            let options = match csv_options(&operands[1], span)? {
                Ok(options) => options,
                Err(error) => return csv_error_value(error, budget, span),
            };
            let mut charge = |bytes: usize| budget.allocate(bytes);
            let mut release = |bytes: usize| budget.refund_allocation(bytes);
            let cancelled = || budget.is_cancelled();
            let mut meter = csv_meter(budget, &mut charge, &mut release, &cancelled);
            match csv_table::read_bytes(data, options, &mut meter) {
                Ok(columns) => {
                    let value = csv_table::columns_value(columns);
                    charge_allocation(budget, columns_overhead(&value), span)?;
                    return Ok(Value::ResultOk(Box::new(value)));
                }
                Err(error) => return csv_error_value(error, budget, span),
            }
        }
        _ => {
            return Err(RuntimeError::new(
                "R_HOST_UNSUPPORTED",
                format!("`{}` needs files", function.op_name()),
                span,
            ));
        }
    };
    Ok(value)
}

fn charge_and(budget: &Budget, span: Span, value: Value) -> Result<Value, RuntimeError> {
    charge_allocation(budget, 64, span)?;
    Ok(value)
}
