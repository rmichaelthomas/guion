//! Host operations that need no host capability, shared by the native runtime and the browser VM.
//!
//! Each runs the same code in both, so the two cannot drift: the data library (dates, versions,
//! command-line parsing, CSV encoding, numeric text), the `Option` lookups, the error accessors,
//! HTTP response decoding, Unicode case folding and normalization, HMAC-SHA-256, gzip and zlib
//! over bytes, YAML, and TOML documents.

use crate::json_decode::{parse_unique_measured_json, JsonDecodeError};
use crate::services::TomlRegistry;
use crate::{
    charge_allocation, encoded_json_string_len, finish_json_value, finish_measured_json,
    finish_shared_json, json_exact_integer, Budget, HostOpContext, VmLimits,
};
use guion_model::{
    Artifact, BigInt, FileErrorValue, Float64, HttpErrorValue, NativeResourceValue, Op,
    RuntimeError, Shared, SharedJson, SharedText, Span, TextMap, Value,
};
use std::collections::HashMap;
use std::mem::size_of;
use std::time::Instant;

/// What the pure operations need from their host beyond the frame: the artifact (for the `StdError`
/// record), the host's TOML documents, and the ceiling that no `max_output` may raise for an inflate.
pub struct PureServices<'a> {
    pub artifact: &'a Artifact,
    pub toml: &'a mut TomlRegistry,
    pub xml: &'a mut crate::xml_host::XmlRegistry,
    pub decompress_ceiling: u64,
    /// The most workers `zstd_compress_parallel` may ask for, which it runs on threads; `None`
    /// for a host with no threads (the browser), where any positive count is accepted and the
    /// jobs run one after another to the same bytes.
    pub max_workers: Option<usize>,
}

/// Runs the instruction in `context` if it is one of the pure operations above. `Ok(false)` means it
/// is not one and nothing was touched.
#[inline(never)]
pub fn run_pure_instruction(
    context: &mut HostOpContext<'_>,
    limits: &VmLimits,
    services: PureServices<'_>,
) -> Result<bool, RuntimeError> {
    let PureServices {
        artifact,
        toml,
        xml,
        decompress_ceiling,
        max_workers,
    } = services;
    let instruction = context.instruction;
    let budget = context.budget;
    let stack = &mut *context.stack;
    macro_rules! push_stack {
        ($value:expr) => {{
            let value = $value;
            stack.push(value);
        }};
    }
    macro_rules! pop {
        () => {
            stack.pop().ok_or_else(|| {
                RuntimeError::new(
                    "R_STACK_INVALID",
                    "verified bytecode stack underflow",
                    instruction.span,
                )
            })?
        };
    }
    match instruction.op {
        Op::TimeResolveLocal => {
            let timezone = pop!();
            let local = pop!();
            push_stack!(crate::calendar_host::run_resolve_local(
                local,
                timezone,
                budget.as_ref(),
                instruction.span,
            )?);
        }
        Op::CalendarParse => {
            let source = pop!();
            push_stack!(crate::calendar_host::run_calendar_parse(
                source,
                limits,
                budget.as_ref(),
                instruction.span,
            )?);
        }
        Op::Document(function) => {
            let mut operands = Vec::with_capacity(function.arity());
            for _ in 0..function.arity() {
                operands.push(pop!());
            }
            operands.reverse();
            push_stack!(crate::document_host::run_document(
                function,
                operands,
                limits,
                budget.as_ref(),
                instruction.span,
            )?);
        }
        Op::Html(function) => {
            let mut operands = Vec::with_capacity(function.arity());
            for _ in 0..function.arity() {
                operands.push(pop!());
            }
            operands.reverse();
            push_stack!(crate::html_host::run_html(
                function,
                operands,
                limits,
                budget.as_ref(),
                instruction.span,
            )?);
        }
        Op::Xml(function) => {
            let mut operands = Vec::with_capacity(function.arity());
            for _ in 0..function.arity() {
                operands.push(pop!());
            }
            operands.reverse();
            push_stack!(crate::xml_host::run_xml(
                function,
                operands,
                xml,
                &artifact.records,
                limits,
                decompress_ceiling,
                budget.as_ref(),
                instruction.span,
            )?);
        }
        Op::Charset(function) => {
            let mut operands = Vec::with_capacity(function.arity());
            for _ in 0..function.arity() {
                operands.push(pop!());
            }
            operands.reverse();
            push_stack!(crate::xml_host::run_charset(
                function,
                operands,
                limits,
                budget.as_ref(),
                instruction.span,
            )?);
        }
        Op::Frames(guion_model::FramesFunction::XmlRows) => {
            let mut operands = Vec::with_capacity(6);
            for _ in 0..6 {
                operands.push(pop!());
            }
            operands.reverse();
            push_stack!(crate::xml_host::run_xml_rows(
                &operands,
                xml,
                limits,
                budget.as_ref(),
                instruction.span,
            )?);
        }
        Op::Frames(function) if !function.needs_host() => {
            let mut operands = Vec::with_capacity(function.arity());
            for _ in 0..function.arity() {
                operands.push(pop!());
            }
            operands.reverse();
            push_stack!(crate::frames_host::run_frames(
                function,
                operands,
                limits,
                decompress_ceiling,
                budget.as_ref(),
                instruction.span,
            )?);
        }
        Op::HttpResponseText => {
            let response = pop!();
            push_stack!(http_response_text_value(
                response,
                budget.as_ref(),
                limits.max_text_bytes,
                instruction.span,
            )?);
        }
        Op::HttpResponseJson => {
            let response = pop!();
            push_stack!(http_response_json_value(
                response,
                artifact,
                budget.as_ref(),
                limits.max_text_bytes,
                limits,
                instruction.span,
            )?);
        }
        Op::CsvEncode => {
            let rows = match pop!() {
                Value::List(rows) => rows,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "csv_encode requires List[List[Text]]",
                        instruction.span,
                    ));
                }
            };
            let mut encoded_rows = Vec::with_capacity(rows.len());
            for row in rows.iter() {
                let Value::List(fields) = row else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "csv_encode row requires List[Text]",
                        instruction.span,
                    ));
                };
                let fields = fields
                    .iter()
                    .map(|value| match value {
                        Value::Text(text) => Ok(text.to_string()),
                        _ => Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "csv_encode field requires Text",
                            instruction.span,
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?;
                encoded_rows.push(fields);
            }
            let text = crate::data::csv_encode(&encoded_rows);
            if text.len() > limits.max_file_bytes || text.len() > limits.max_text_bytes {
                return Err(RuntimeError::new(
                    "R_TEXT_LIMIT",
                    "CSV output exceeds the configured text limit",
                    instruction.span,
                ));
            }
            charge_allocation(
                budget.as_ref(),
                size_of::<String>().saturating_add(text.len()),
                instruction.span,
            )?;
            push_stack!(Value::ResultOk(Box::new(Value::Text(text.into()))));
        }
        Op::TimeParseDate | Op::TimeParseTimestamp | Op::SemVerParse => {
            let text = match pop!() {
                Value::Text(text) => text,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "data parser requires Text",
                        instruction.span,
                    ));
                }
            };
            if text.len() > limits.max_text_bytes {
                return Err(RuntimeError::new(
                    "R_TEXT_LIMIT",
                    "data parser input exceeds the configured text limit",
                    instruction.span,
                ));
            }
            let parsed: Result<Value, crate::data::DataError> = match instruction.op {
                Op::TimeParseDate => crate::data::Date::parse(&text).map(|date| {
                    Value::Record(
                        "Date".into(),
                        Shared::new(vec![
                            Value::Int(BigInt::from_i64(date.year as i64)),
                            Value::Int(BigInt::from_u64(date.month as u64)),
                            Value::Int(BigInt::from_u64(date.day as u64)),
                        ]),
                    )
                }),
                Op::TimeParseTimestamp => crate::data::parse_timestamp(&text).map(|micros| {
                    Value::Record(
                        "Instant".into(),
                        Shared::new(vec![Value::Int(BigInt::from_i64(micros))]),
                    )
                }),
                Op::SemVerParse => crate::data::parse_semver(&text).map(|version| {
                    Value::Record(
                        "SemVer".into(),
                        Shared::new(vec![
                            Value::Text(version.major.into()),
                            Value::Text(version.minor.into()),
                            Value::Text(version.patch.into()),
                            Value::from_list_items(
                                version
                                    .prerelease
                                    .into_iter()
                                    .map(|value| Value::Text(value.into()))
                                    .collect(),
                            ),
                            Value::from_list_items(
                                version
                                    .build
                                    .into_iter()
                                    .map(|value| Value::Text(value.into()))
                                    .collect(),
                            ),
                            Value::Text(version.original.into()),
                        ]),
                    )
                }),
                _ => unreachable!(),
            };
            match parsed {
                Ok(value) => push_stack!(Value::ResultOk(Box::new(value))),
                Err(error) => push_stack!(file_error_result(RuntimeError::new(
                    error.code,
                    error.message,
                    instruction.span
                ))),
            }
        }
        Op::TimeZoneDataVersion => {
            let version = Value::Text(crate::services::IANA_TZDB_VERSION.to_owned().into());
            charge_allocation(
                budget.as_ref(),
                crate::services::IANA_TZDB_VERSION.len(),
                instruction.span,
            )?;
            push_stack!(version);
        }
        Op::TimeFormatUtc => {
            let value = pop!();
            let Value::Record(name, fields) = value else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "time_format_utc requires Instant",
                    instruction.span,
                ));
            };
            if name != "Instant" || fields.len() != 1 {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "invalid Instant record",
                    instruction.span,
                ));
            }
            let Value::Int(micros) = &fields[0] else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "invalid Instant value",
                    instruction.span,
                ));
            };
            let micros = micros.to_i64().ok_or_else(|| {
                RuntimeError::new(
                    "R_TIME_RANGE",
                    "instant is outside supported range",
                    instruction.span,
                )
            })?;
            let text = crate::data::format_utc(crate::data::Instant {
                unix_microseconds: micros,
            });
            if text.len() > limits.max_text_bytes {
                return Err(RuntimeError::new(
                    "R_TEXT_LIMIT",
                    "formatted timestamp exceeds configured text limit",
                    instruction.span,
                ));
            }
            charge_allocation(
                budget.as_ref(),
                size_of::<String>().saturating_add(text.len()),
                instruction.span,
            )?;
            push_stack!(Value::Text(text.into()));
        }
        Op::TimeFormatUtcDate => {
            let value = pop!();
            let Value::Record(name, fields) = value else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "time_format_utc_date requires Instant",
                    instruction.span,
                ));
            };
            if name != "Instant" || fields.len() != 1 {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "invalid Instant record",
                    instruction.span,
                ));
            }
            let Value::Int(micros) = &fields[0] else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "invalid Instant value",
                    instruction.span,
                ));
            };
            let micros = micros.to_i64().ok_or_else(|| {
                RuntimeError::new(
                    "R_TIME_RANGE",
                    "instant is outside supported range",
                    instruction.span,
                )
            })?;
            let text = crate::data::format_utc_date(crate::data::Instant {
                unix_microseconds: micros,
            });
            if text.len() > limits.max_text_bytes {
                return Err(RuntimeError::new(
                    "R_TEXT_LIMIT",
                    "formatted UTC date exceeds configured text limit",
                    instruction.span,
                ));
            }
            charge_allocation(
                budget.as_ref(),
                size_of::<String>().saturating_add(text.len()),
                instruction.span,
            )?;
            push_stack!(Value::Text(text.into()));
        }
        Op::SemVerCompare => {
            let right = pop!();
            let left = pop!();
            let parse_record = |value: &Value| -> Result<crate::data::SemVer, RuntimeError> {
                let Value::Record(name, fields) = value else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "semver_compare requires SemVer records",
                        instruction.span,
                    ));
                };
                if name != "SemVer" || fields.len() != 6 {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "invalid SemVer record",
                        instruction.span,
                    ));
                }
                let Value::Text(original) = &fields[5] else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "invalid SemVer source text",
                        instruction.span,
                    ));
                };
                crate::data::parse_semver(original).map_err(|error| {
                    RuntimeError::new("R_TYPE_INVALID", error.message, instruction.span)
                })
            };
            let left = parse_record(&left)?;
            let right = parse_record(&right)?;
            let ordering = crate::data::compare_semver(&left, &right);
            push_stack!(Value::Int(BigInt::from_i64(match ordering {
                std::cmp::Ordering::Less => -1,
                std::cmp::Ordering::Equal => 0,
                std::cmp::Ordering::Greater => 1,
            })));
        }
        Op::CliParse => {
            let options = match pop!() {
                Value::List(values) => values,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "cli_parse options must be a list",
                        instruction.span,
                    ));
                }
            };
            let arguments = match pop!() {
                Value::List(values) => values,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "cli_parse arguments must be a list",
                        instruction.span,
                    ));
                }
            };
            let arguments = arguments
                .iter()
                .map(|value| match value {
                    Value::Text(value) => Ok(value.to_string()),
                    _ => Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "cli_parse argument must be Text",
                        instruction.span,
                    )),
                })
                .collect::<Result<Vec<_>, _>>()?;
            let mut parsed_options = Vec::with_capacity(options.len());
            for option in options.iter() {
                let Value::Record(name, fields) = option else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "cli_parse option must be CliOption",
                        instruction.span,
                    ));
                };
                if name != "CliOption" || fields.len() != 4 {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "invalid CliOption record",
                        instruction.span,
                    ));
                }
                let (
                    Value::Text(name),
                    Value::Bool(takes_value),
                    Value::Bool(repeatable),
                    Value::Bool(required),
                ) = (&fields[0], &fields[1], &fields[2], &fields[3])
                else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "invalid CliOption fields",
                        instruction.span,
                    ));
                };
                parsed_options.push(crate::data::CliOption::new(
                    name.to_string(),
                    *takes_value,
                    *repeatable,
                    *required,
                ));
            }
            match crate::data::CliArguments::parse(&arguments, &parsed_options) {
                Ok(parsed) => {
                    let values = parsed
                        .values
                        .into_iter()
                        .map(|(key, values)| {
                            (
                                key,
                                Value::from_list_items(
                                    values
                                        .into_iter()
                                        .map(|value| Value::Text(value.into()))
                                        .collect(),
                                ),
                            )
                        })
                        .collect::<TextMap>();
                    let result = Value::Record(
                        "CliArgs".into(),
                        Shared::new(vec![
                            Value::Map(Shared::new(values)),
                            Value::from_list_items(
                                parsed
                                    .positionals
                                    .into_iter()
                                    .map(|value| Value::Text(value.into()))
                                    .collect(),
                            ),
                        ]),
                    );
                    push_stack!(Value::ResultOk(Box::new(result)));
                }
                Err(error) => push_stack!(file_error_result(RuntimeError::new(
                    error.code,
                    error.message,
                    instruction.span
                ))),
            }
        }
        Op::ListGetOption => {
            let index = match pop!() {
                Value::Int(index) => index.to_usize(),
                _ => None,
            };
            let list = pop!();
            let Some(index) = index else {
                push_stack!(Value::OptionNone);
                return Ok(true);
            };
            let value = list.list_item(index);
            push_stack!(value
                .map(|value| Value::OptionSome(Box::new(value)))
                .unwrap_or(Value::OptionNone));
        }
        Op::MapGetOption => {
            let key = match pop!() {
                Value::Text(key) => key,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_get key must be Text",
                        instruction.span,
                    ));
                }
            };
            let map = match pop!() {
                Value::Map(map) => map,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "map_get requires Map",
                        instruction.span,
                    ));
                }
            };
            push_stack!(map
                .get(key.as_ref())
                .cloned()
                .map(|value| Value::OptionSome(Box::new(value)))
                .unwrap_or(Value::OptionNone));
        }
        Op::TextParseInt | Op::TextParseFloat => {
            let text = match pop!() {
                Value::Text(text) => text,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "numeric parser requires Text",
                        instruction.span,
                    ));
                }
            };
            let parsed: Result<Value, crate::data::DataError> =
                if instruction.op == Op::TextParseInt {
                    crate::data::text_parse_int(&text).map(Value::Int)
                } else {
                    crate::data::text_parse_float(&text).and_then(|value| {
                        Float64::new(value).map(Value::Float64).ok_or_else(|| {
                            crate::data::DataError {
                                code: "E_FLOAT_PARSE",
                                message: "floating-point value must be finite".into(),
                            }
                        })
                    })
                };
            match parsed {
                Ok(value) => {
                    if let Value::Int(integer) = &value {
                        if integer.digit_count() > limits.max_integer_digits {
                            return Err(RuntimeError::new(
                                "R_INTEGER_LIMIT",
                                "parsed integer exceeds the configured digit limit",
                                instruction.span,
                            ));
                        }
                    }
                    push_stack!(Value::ResultOk(Box::new(value)));
                }
                Err(error) => push_stack!(file_error_result(RuntimeError::new(
                    error.code,
                    error.message,
                    instruction.span
                ))),
            }
        }
        Op::TextCaseFold | Op::TextCollapseWhitespace => {
            let text = match pop!() {
                Value::Text(text) => text,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "Unicode operation requires Text",
                        instruction.span,
                    ));
                }
            };
            if instruction.op == Op::TextCaseFold {
                let output = crate::services::text_casefold(&text);
                if output.len() > limits.max_text_bytes {
                    return Err(RuntimeError::new(
                        "R_TEXT_LIMIT",
                        "Unicode result exceeds the configured text limit",
                        instruction.span,
                    ));
                }
                charge_allocation(budget.as_ref(), output.len(), instruction.span)?;
                push_stack!(Value::Text(output.into()));
            } else if let Some(output) = crate::services::text_collapse_whitespace_if_changed(&text)
            {
                if output.len() > limits.max_text_bytes {
                    return Err(RuntimeError::new(
                        "R_TEXT_LIMIT",
                        "Unicode result exceeds the configured text limit",
                        instruction.span,
                    ));
                }
                charge_allocation(budget.as_ref(), output.len(), instruction.span)?;
                push_stack!(Value::Text(output.into()));
            } else {
                push_stack!(Value::Text(text));
            }
        }
        Op::TextNormalize => {
            let form = match pop!() {
                Value::Text(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "normalization form must be Text",
                        instruction.span,
                    ));
                }
            };
            let text = match pop!() {
                Value::Text(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "normalization input must be Text",
                        instruction.span,
                    ));
                }
            };
            match crate::services::text_normalize(&text, &form) {
                Ok(output) if output.len() <= limits.max_text_bytes => {
                    charge_allocation(budget.as_ref(), output.len(), instruction.span)?;
                    push_stack!(Value::ResultOk(Box::new(Value::Text(output.into()))));
                }
                Ok(_) => {
                    return Err(RuntimeError::new(
                        "R_TEXT_LIMIT",
                        "normalized text exceeds the configured text limit",
                        instruction.span,
                    ));
                }
                Err(error) => {
                    push_stack!(Value::ResultErr(Box::new(service_error_value(error))))
                }
            }
        }
        Op::CryptoHmacSha256 => {
            let body = match pop!() {
                Value::Bytes(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "HMAC body must be Bytes",
                        instruction.span,
                    ));
                }
            };
            let key = match pop!() {
                Value::Bytes(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "HMAC key must be Bytes",
                        instruction.span,
                    ));
                }
            };
            push_stack!(Value::Bytes(Shared::new(
                crate::services::crypto_hmac_sha256(&key, &body)
            )));
        }
        Op::CryptoVerifyHmacSha256 => {
            let expected = match pop!() {
                Value::Bytes(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "HMAC digest must be Bytes",
                        instruction.span,
                    ));
                }
            };
            let body = match pop!() {
                Value::Bytes(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "HMAC body must be Bytes",
                        instruction.span,
                    ));
                }
            };
            let key = match pop!() {
                Value::Bytes(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "HMAC key must be Bytes",
                        instruction.span,
                    ));
                }
            };
            push_stack!(Value::Bool(crate::services::crypto_verify_hmac_sha256(
                &key, &body, &expected
            )));
        }
        Op::GzipCompress | Op::ZlibCompress => {
            let data = match pop!() {
                Value::Bytes(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "compression input must be Bytes",
                        instruction.span,
                    ));
                }
            };
            let packed = if matches!(instruction.op, Op::GzipCompress) {
                crate::compress::gzip_compress(&data)
            } else {
                crate::compress::zlib_compress(&data)
            };
            charge_allocation(budget.as_ref(), packed.len(), instruction.span)?;
            push_stack!(Value::Bytes(Shared::new(packed)));
        }
        Op::Zstd(function) => {
            use guion_model::ZstdFunction as Z;
            let function = function.to_owned();
            let span = instruction.span;
            let type_error =
                |what: &str| RuntimeError::new("R_TYPE_INVALID", what.to_owned(), span);
            // Operands come off the stack last first.
            let mut ints = [BigInt::from_i64(0), BigInt::from_i64(0)];
            let mut int_count = 0usize;
            let mut bytes: Vec<Shared<Vec<u8>>> = Vec::new();
            let mut samples: Option<Vec<Shared<Vec<u8>>>> = None;
            for _ in 0..function.arity() {
                match pop!() {
                    Value::Int(value) if int_count < 2 => {
                        ints[int_count] = value;
                        int_count += 1;
                    }
                    Value::Bytes(value) => bytes.push(value),
                    Value::List(items) if function == Z::TrainDictionary => {
                        let mut each = Vec::with_capacity(items.len());
                        for item in items.iter() {
                            match item {
                                Value::Bytes(value) => each.push(value.clone()),
                                _ => {
                                    return Err(type_error(
                                        "zstd_train_dictionary samples must be Bytes",
                                    ))
                                }
                            }
                        }
                        samples = Some(each);
                    }
                    _ => return Err(type_error("zstd operands have the wrong types")),
                }
            }
            // `ints[0]` is the last Int pushed, `bytes[0]` the last Bytes pushed.
            let outcome = run_zstd_function(
                function,
                &ints,
                &bytes,
                samples.as_deref(),
                decompress_ceiling,
                max_workers,
            );
            match outcome {
                Ok(packed) => {
                    charge_allocation(budget.as_ref(), packed.len(), span)?;
                    push_stack!(Value::ResultOk(Box::new(Value::Bytes(Shared::new(packed)))));
                }
                Err(ZstdOutcome::Failure(found)) => push_stack!(Value::ResultErr(Box::new(
                    entropy_error_value(found.code, found.message)
                ))),
                Err(ZstdOutcome::Runtime(code, message)) => {
                    return Err(RuntimeError::new(code, message, span));
                }
            }
        }
        Op::Brotli(function) => {
            use guion_model::BrotliFunction as B;
            let function = function.to_owned();
            let span = instruction.span;
            let type_error =
                |what: &str| RuntimeError::new("R_TYPE_INVALID", what.to_owned(), span);
            // Operands come off the stack last first.
            let mut ints = [BigInt::from_i64(0), BigInt::from_i64(0)];
            let mut int_count = 0usize;
            let mut data: Option<Shared<Vec<u8>>> = None;
            for _ in 0..function.arity() {
                match pop!() {
                    Value::Int(value) if int_count < 2 => {
                        ints[int_count] = value;
                        int_count += 1;
                    }
                    Value::Bytes(value) => data = Some(value),
                    _ => return Err(type_error("Brotli operands have the wrong types")),
                }
            }
            let data = data.ok_or_else(|| type_error("Brotli needs Bytes"))?;
            let outcome: Result<Vec<u8>, crate::compress::CompressFailure> = match function {
                B::Compress => Ok(crate::brotli::compress(
                    &data,
                    crate::brotli::DEFAULT_QUALITY,
                    crate::brotli::DEFAULT_WINDOW_LOG,
                )),
                B::Decompress => crate::compress::effective_limit(&ints[0], decompress_ceiling)
                    .and_then(|limit| crate::brotli::decompress(&data, limit)),
                B::CompressLevel => {
                    // Pushed: data, quality, window_log.
                    crate::brotli::check_window_log(zstd_int(&ints[0])).and_then(|window| {
                        crate::brotli::check_quality(zstd_int(&ints[1]))
                            .map(|quality| crate::brotli::compress(&data, quality, window))
                    })
                }
                B::DecompressWindow => {
                    // Pushed: data, max_output, max_window_log.
                    crate::brotli::check_window_log(zstd_int(&ints[0])).and_then(|window| {
                        crate::compress::effective_limit(&ints[1], decompress_ceiling).and_then(
                            |limit| crate::brotli::decompress_window(&data, limit, window),
                        )
                    })
                }
            };
            match outcome {
                Ok(bytes) if function == B::Compress => {
                    charge_allocation(budget.as_ref(), bytes.len(), span)?;
                    push_stack!(Value::Bytes(Shared::new(bytes)));
                }
                Ok(bytes) => {
                    charge_allocation(budget.as_ref(), bytes.len(), span)?;
                    push_stack!(Value::ResultOk(Box::new(Value::Bytes(Shared::new(bytes)))));
                }
                Err(found) => push_stack!(Value::ResultErr(Box::new(entropy_error_value(
                    found.code,
                    found.message
                )))),
            }
        }
        Op::Deflate(function) => {
            use guion_model::DeflateFunction as D;
            let function = function.to_owned();
            let span = instruction.span;
            let type_error =
                |what: &str| RuntimeError::new("R_TYPE_INVALID", what.to_owned(), span);
            let mut popped = Vec::with_capacity(function.arity());
            for _ in 0..function.arity() {
                popped.push(pop!());
            }
            popped.reverse();
            let mut int: Option<BigInt> = None;
            let mut blobs: Vec<Shared<Vec<u8>>> = Vec::new();
            for value in popped {
                match value {
                    Value::Int(value) if int.is_none() => int = Some(value),
                    Value::Bytes(value) => blobs.push(value),
                    _ => return Err(type_error("deflate operands have the wrong types")),
                }
            }
            if blobs.is_empty() {
                return Err(type_error("deflate needs Bytes"));
            }
            let data = blobs.remove(0);
            let dictionary = blobs.pop();
            let masked = |value: &BigInt| (zstd_int(value) & 0xffff_ffff) as u32;
            let bytes_outcome: Option<Result<Vec<u8>, crate::compress::CompressFailure>> =
                match function {
                    D::GzipCompressLevel => Some(
                        crate::deflate::check_level(zstd_int(int.as_ref().unwrap()))
                            .map(|level| crate::deflate::gzip_compress(&data, level)),
                    ),
                    D::ZlibCompressLevel => Some(
                        crate::deflate::check_level(zstd_int(int.as_ref().unwrap()))
                            .map(|level| crate::deflate::zlib_compress(&data, level)),
                    ),
                    D::Compress => Some(
                        crate::deflate::check_level(zstd_int(int.as_ref().unwrap()))
                            .map(|level| crate::deflate::deflate_compress(&data, level)),
                    ),
                    D::Decompress => Some(
                        crate::compress::effective_limit(int.as_ref().unwrap(), decompress_ceiling)
                            .and_then(|limit| crate::deflate::inflate_raw(&data, limit)),
                    ),
                    D::ZlibCompressDict | D::CompressDict => {
                        let dictionary = dictionary.as_deref().map(|v| v.as_slice()).unwrap_or(&[]);
                        let format = if matches!(function, D::ZlibCompressDict) {
                            crate::deflate::Format::Zlib
                        } else {
                            crate::deflate::Format::Raw
                        };
                        Some(
                            crate::deflate::check_level(zstd_int(int.as_ref().unwrap())).map(
                                |level| {
                                    crate::deflate::compress_with_dictionary(
                                        &data, level, format, dictionary,
                                    )
                                },
                            ),
                        )
                    }
                    D::ZlibDecompressDict | D::DecompressDict => {
                        let dictionary = dictionary.as_deref().map(|v| v.as_slice()).unwrap_or(&[]);
                        Some(
                            crate::compress::effective_limit(
                                int.as_ref().unwrap(),
                                decompress_ceiling,
                            )
                            .and_then(|limit| {
                                if matches!(function, D::ZlibDecompressDict) {
                                    crate::deflate::inflate_zlib_with_dictionary(
                                        &data, limit, dictionary,
                                    )
                                } else {
                                    crate::deflate::inflate_raw_with_dictionary(
                                        &data, limit, dictionary,
                                    )
                                }
                            }),
                        )
                    }
                    _ => None,
                };
            match bytes_outcome {
                Some(Ok(bytes)) => {
                    charge_allocation(budget.as_ref(), bytes.len(), span)?;
                    push_stack!(Value::ResultOk(Box::new(Value::Bytes(Shared::new(bytes)))));
                }
                Some(Err(found)) => push_stack!(Value::ResultErr(Box::new(entropy_error_value(
                    found.code,
                    found.message
                )))),
                None => {
                    let sum = match function {
                        D::Crc32 => crate::deflate::crc32(&data),
                        D::Adler32 => crate::deflate::adler32(&data),
                        D::Crc32Update => {
                            crate::deflate::crc32_update(masked(int.as_ref().unwrap()), &data)
                        }
                        _ => crate::deflate::adler32_update(masked(int.as_ref().unwrap()), &data),
                    };
                    push_stack!(Value::Int(BigInt::from_i64(i64::from(sum))));
                }
            }
        }
        Op::Bzip2(function) => {
            let function = function.to_owned();
            let span = instruction.span;
            let mut operands = Vec::with_capacity(function.arity());
            for _ in 0..function.arity() {
                operands.push(pop!());
            }
            operands.reverse();
            match crate::compress_ops::run_bzip2(function, operands, decompress_ceiling) {
                Ok(value) => {
                    charge_allocation(
                        budget.as_ref(),
                        crate::cloned_value_allocation(&value),
                        span,
                    )?;
                    if function == guion_model::Bzip2Function::Compress {
                        push_stack!(value);
                    } else {
                        push_stack!(Value::ResultOk(Box::new(value)));
                    }
                }
                Err(found) if found.code == "R_TYPE_INVALID" => {
                    return Err(RuntimeError::new("R_TYPE_INVALID", found.message, span));
                }
                Err(found) => push_stack!(Value::ResultErr(Box::new(entropy_error_value(
                    found.code,
                    found.message
                )))),
            }
        }
        Op::Xz(function) => {
            let function = function.to_owned();
            let span = instruction.span;
            let mut operands = Vec::with_capacity(function.arity());
            for _ in 0..function.arity() {
                operands.push(pop!());
            }
            operands.reverse();
            match crate::compress_ops::run_xz(function, operands, decompress_ceiling) {
                Ok(value) => {
                    charge_allocation(
                        budget.as_ref(),
                        crate::cloned_value_allocation(&value),
                        span,
                    )?;
                    if function == guion_model::XzFunction::Compress {
                        push_stack!(value);
                    } else {
                        push_stack!(Value::ResultOk(Box::new(value)));
                    }
                }
                Err(found) if found.code == "R_TYPE_INVALID" => {
                    return Err(RuntimeError::new("R_TYPE_INVALID", found.message, span));
                }
                Err(found) => push_stack!(Value::ResultErr(Box::new(entropy_error_value(
                    found.code,
                    found.message
                )))),
            }
        }
        Op::Archive(function) => {
            let function = function.to_owned();
            let span = instruction.span;
            let mut operands = Vec::with_capacity(function.arity());
            for _ in 0..function.arity() {
                operands.push(pop!());
            }
            operands.reverse();
            // An entry read into memory is a `Bytes` value, which cannot pass `max_file_bytes`: the inflater
            // stops there with `E_ZIP_LIMIT` (an `Err`) instead of unpacking a bomb first.
            let ceiling = if function == guion_model::ArchiveFunction::ZipReadEntryBytes {
                decompress_ceiling.min(limits.max_file_bytes as u64)
            } else {
                decompress_ceiling
            };
            match crate::zip::bytes::run_archive(
                function,
                operands,
                limits.max_collection_items,
                ceiling,
            ) {
                Ok(value) => {
                    charge_allocation(
                        budget.as_ref(),
                        crate::cloned_value_allocation(&value),
                        span,
                    )?;
                    push_stack!(Value::ResultOk(Box::new(value)));
                }
                Err(found) if found.code == "R_COLLECTION_LIMIT" => {
                    return Err(RuntimeError::new("R_COLLECTION_LIMIT", found.message, span));
                }
                Err(found) => push_stack!(Value::ResultErr(Box::new(entropy_error_value(
                    found.code,
                    found.message
                )))),
            }
        }
        Op::ZstdCompress | Op::SnappyCompress | Op::Lz4Compress => {
            let data = match pop!() {
                Value::Bytes(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "compression input must be Bytes",
                        instruction.span,
                    ));
                }
            };
            let packed = match instruction.op {
                Op::ZstdCompress => crate::compress::zstd_compress(&data),
                Op::SnappyCompress => crate::snappy::compress(&data),
                _ => crate::lz4::compress(&data),
            };
            charge_allocation(budget.as_ref(), packed.len(), instruction.span)?;
            push_stack!(Value::Bytes(Shared::new(packed)));
        }
        Op::ZstdDecompress | Op::SnappyDecompress | Op::Lz4Decompress => {
            let max_output = match pop!() {
                Value::Int(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "max_output must be Int",
                        instruction.span,
                    ));
                }
            };
            let data = match pop!() {
                Value::Bytes(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "compressed input must be Bytes",
                        instruction.span,
                    ));
                }
            };
            let outcome = crate::compress::effective_limit(&max_output, decompress_ceiling)
                .and_then(|limit| match instruction.op {
                    Op::ZstdDecompress => crate::compress::zstd_decompress(&data, limit),
                    Op::SnappyDecompress => crate::snappy::decompress(&data, limit),
                    _ => crate::lz4::decompress(&data, limit),
                });
            match outcome {
                Ok(unpacked) => {
                    charge_allocation(budget.as_ref(), unpacked.len(), instruction.span)?;
                    push_stack!(Value::ResultOk(Box::new(Value::Bytes(Shared::new(
                        unpacked
                    )))));
                }
                Err(found) => push_stack!(Value::ResultErr(Box::new(entropy_error_value(
                    found.code,
                    found.message,
                )))),
            }
        }
        Op::GzipDecompress | Op::ZlibDecompress => {
            let max_output = match pop!() {
                Value::Int(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "max_output must be Int",
                        instruction.span,
                    ));
                }
            };
            let data = match pop!() {
                Value::Bytes(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "compressed input must be Bytes",
                        instruction.span,
                    ));
                }
            };
            let outcome = crate::compress::inflate_bytes(
                matches!(instruction.op, Op::GzipDecompress),
                &data,
                &max_output,
                decompress_ceiling,
            );
            match outcome {
                Ok(unpacked) => {
                    charge_allocation(budget.as_ref(), unpacked.len(), instruction.span)?;
                    push_stack!(Value::ResultOk(Box::new(Value::Bytes(Shared::new(
                        unpacked
                    )))));
                }
                Err(found) => push_stack!(Value::ResultErr(Box::new(entropy_error_value(
                    found.code,
                    found.message,
                )))),
            }
        }
        Op::YamlParse => {
            let source = match pop!() {
                Value::Text(text) => text,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "yaml_parse requires Text",
                        instruction.span,
                    ));
                }
            };
            if source.len() > limits.max_text_bytes {
                return Err(RuntimeError::new(
                    "R_TEXT_LIMIT",
                    "YAML input exceeds the configured byte limit",
                    instruction.span,
                ));
            }
            match crate::yaml::parse(&source) {
                Ok(parsed) => {
                    let shared = SharedJson::from_value(parsed);
                    let value = finish_shared_json(
                        shared.as_ref().clone(),
                        limits,
                        budget.as_ref(),
                        instruction.span,
                    )?;
                    push_stack!(Value::ResultOk(Box::new(value)));
                }
                Err(found) => {
                    push_stack!(Value::ResultErr(Box::new(service_error_value(
                        crate::services::ServiceError {
                            code: found.code.to_owned(),
                            message: found.message,
                            path: String::new(),
                            line: found.line,
                            column: found.column,
                        }
                    ))));
                }
            }
        }
        Op::TomlParse => {
            let source = match pop!() {
                Value::Text(source) => source,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "toml_parse input must be Text",
                        instruction.span,
                    ));
                }
            };
            let result = toml.parse(&source).map(|handle| {
                let (owner, id) = handle.parts();
                Value::NativeResource(Shared::new(NativeResourceValue::new(
                    "TomlDocument",
                    owner,
                    id,
                )))
            });
            push_stack!(service_result_value(result));
        }
        Op::TomlGetTextList | Op::TomlKeys => {
            let path = runtime_text_path(&pop!(), instruction.span)?;
            let (owner, id) = runtime_service_resource(&pop!(), "TomlDocument", instruction.span)?;
            let handle = crate::services::TomlHandle::from_parts(owner, id);
            let found = if instruction.op == Op::TomlKeys {
                toml.keys(handle, &path)
            } else {
                toml.get_text_list(handle, &path)
            };
            let result = match found {
                Ok(items) => {
                    if items.len() > limits.max_collection_items {
                        return Err(RuntimeError::new(
                            "R_COLLECTION_LIMIT",
                            "TOML list exceeds the configured item limit",
                            instruction.span,
                        ));
                    }
                    let text_bytes: usize = items.iter().map(String::len).sum();
                    charge_allocation(
                        budget.as_ref(),
                        crate::text_list_allocation(items.len(), text_bytes),
                        instruction.span,
                    )?;
                    Ok(Value::from_list_items(
                        items
                            .into_iter()
                            .map(|item| Value::Text(item.into()))
                            .collect(),
                    ))
                }
                Err(error) => Err(error),
            };
            push_stack!(service_result_value(result));
        }
        Op::TomlHas | Op::TomlGetText | Op::TomlGetInt | Op::TomlGetBool => {
            let path = runtime_text_path(&pop!(), instruction.span)?;
            let (owner, id) = runtime_service_resource(&pop!(), "TomlDocument", instruction.span)?;
            let handle = crate::services::TomlHandle::from_parts(owner, id);
            let result = match instruction.op {
                Op::TomlHas => toml.has(handle, &path).map(Value::Bool),
                Op::TomlGetText => toml
                    .get_text(handle, &path)
                    .map(|text| Value::Text(text.into())),
                Op::TomlGetInt => toml
                    .get_integer(handle, &path)
                    .map(|value| Value::Int(BigInt::from_i64(value))),
                Op::TomlGetBool => toml.get_bool(handle, &path).map(Value::Bool),
                _ => unreachable!(),
            };
            if instruction.op == Op::TomlHas {
                let value = result.map_err(|error| {
                    RuntimeError::new(error.code, error.message, instruction.span)
                })?;
                push_stack!(value);
            } else {
                push_stack!(service_result_value(result));
            }
        }
        Op::TomlPutText | Op::TomlPutInt | Op::TomlPutBool => {
            let replacement = pop!();
            let path = runtime_text_path(&pop!(), instruction.span)?;
            let (owner, id) = runtime_service_resource(&pop!(), "TomlDocument", instruction.span)?;
            let handle = crate::services::TomlHandle::from_parts(owner, id);
            let result = match (&instruction.op, replacement) {
                (Op::TomlPutText, Value::Text(value)) => toml.put_text(handle, &path, &value),
                (Op::TomlPutInt, Value::Int(value)) => value
                    .to_i64()
                    .ok_or_else(|| {
                        crate::services::ServiceError::new(
                            "E_TOML_INTEGER_RANGE",
                            "TOML integers must fit signed 64-bit range",
                        )
                    })
                    .and_then(|value| toml.put_integer(handle, &path, value)),
                (Op::TomlPutBool, Value::Bool(value)) => toml.put_bool(handle, &path, value),
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "TOML value type does not match the edit operation",
                        instruction.span,
                    ));
                }
            }
            .map(|()| Value::Unit);
            push_stack!(service_result_value(result));
        }
        Op::TomlParseWith => {
            let (Value::Text(version), Value::Text(source)) = (pop!(), pop!()) else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "toml_parse_with takes Text source and Text version",
                    instruction.span,
                ));
            };
            let result = toml.parse_with(&source, &version).map(toml_document_value);
            push_stack!(service_result_value(result));
        }
        Op::TomlFromJson => {
            let (Value::Bool(tagged), Value::Json(json)) = (pop!(), pop!()) else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "toml_from_json takes Json and Bool",
                    instruction.span,
                ));
            };
            let result = crate::toml_json::from_json(&json.to_value(), tagged)
                .map_err(|message| crate::services::ServiceError::new("E_TOML_JSON", message))
                .and_then(|value| toml.from_value(&value))
                .map(toml_document_value);
            push_stack!(service_result_value(result));
        }
        Op::TomlVersion => {
            let (owner, id) = runtime_service_resource(&pop!(), "TomlDocument", instruction.span)?;
            let version = toml
                .version(crate::services::TomlHandle::from_parts(owner, id))
                .map_err(|error| RuntimeError::new(error.code, error.message, instruction.span))?;
            push_stack!(Value::Text(version.into()));
        }
        Op::TomlGetJson => {
            let Value::Bool(tagged) = pop!() else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "toml_get_json takes a Bool",
                    instruction.span,
                ));
            };
            let path = runtime_text_path(&pop!(), instruction.span)?;
            let (owner, id) = runtime_service_resource(&pop!(), "TomlDocument", instruction.span)?;
            let handle = crate::services::TomlHandle::from_parts(owner, id);
            let found = toml.get_value(handle, &path).and_then(|value| {
                crate::toml_json::to_json(&value, tagged)
                    .map_err(|message| crate::services::ServiceError::new("E_TOML_JSON", message))
            });
            let result = match found {
                Ok(json) => Ok(finish_json_value(
                    json,
                    limits,
                    budget.as_ref(),
                    instruction.span,
                )?),
                Err(error) => Err(error),
            };
            push_stack!(service_result_value(result));
        }
        Op::TomlPutJson => {
            let (Value::Bool(inline), Value::Bool(tagged), Value::Json(json)) =
                (pop!(), pop!(), pop!())
            else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "toml_put_json takes Json and two Bool flags",
                    instruction.span,
                ));
            };
            let path = runtime_text_path(&pop!(), instruction.span)?;
            let (owner, id) = runtime_service_resource(&pop!(), "TomlDocument", instruction.span)?;
            let handle = crate::services::TomlHandle::from_parts(owner, id);
            let result = crate::toml_json::from_json(&json.to_value(), tagged)
                .map_err(|message| crate::services::ServiceError::new("E_TOML_JSON", message))
                .and_then(|value| toml.put_value(handle, &path, &value, inline))
                .map(|()| Value::Unit);
            push_stack!(service_result_value(result));
        }
        Op::TomlRemove
        | Op::TomlKind
        | Op::TomlGetFloat
        | Op::TomlGetDatetime
        | Op::TomlGetInstant
        | Op::TomlLen => {
            let path = runtime_text_path(&pop!(), instruction.span)?;
            let (owner, id) = runtime_service_resource(&pop!(), "TomlDocument", instruction.span)?;
            let handle = crate::services::TomlHandle::from_parts(owner, id);
            let result = match instruction.op {
                Op::TomlRemove => toml.remove(handle, &path).map(Value::Bool),
                Op::TomlKind => toml
                    .kind(handle, &path)
                    .map(|kind| Value::Text(kind.into())),
                Op::TomlGetFloat => toml.get_float(handle, &path).and_then(|number| {
                    Float64::new(number).map(Value::Float64).ok_or_else(|| {
                        crate::services::ServiceError::new(
                            "E_TOML_FLOAT",
                            "the float is inf or nan, which Float64 does not hold; read it with toml_get_tagged_json",
                        )
                    })
                }),
                Op::TomlGetDatetime => toml
                    .get_datetime(handle, &path)
                    .map(|text| Value::Text(text.into())),
                Op::TomlGetInstant => toml
                    .get_instant(handle, &path)
                    .map(|micros| Value::Int(BigInt::from_i64(micros))),
                _ => toml
                    .len(handle, &path)
                    .map(|length| Value::Int(BigInt::from_i64(length as i64))),
            };
            push_stack!(service_result_value(result));
        }
        Op::TomlPutFloat | Op::TomlPutDatetime => {
            let replacement = pop!();
            let path = runtime_text_path(&pop!(), instruction.span)?;
            let (owner, id) = runtime_service_resource(&pop!(), "TomlDocument", instruction.span)?;
            let handle = crate::services::TomlHandle::from_parts(owner, id);
            let result = match (&instruction.op, replacement) {
                (Op::TomlPutFloat, Value::Float64(value)) => {
                    toml.put_float(handle, &path, value.get())
                }
                (Op::TomlPutDatetime, Value::Text(value)) => {
                    toml.put_datetime(handle, &path, &value)
                }
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "TOML value type does not match the edit operation",
                        instruction.span,
                    ));
                }
            }
            .map(|()| Value::Unit);
            push_stack!(service_result_value(result));
        }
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
        | Op::UnicodeBidiReorder => {
            let span = instruction.span;
            let invalid = |message: &str| RuntimeError::new("R_TYPE_INVALID", message, span);
            let result = match instruction.op {
                Op::UnicodeVersion => {
                    push_stack!(Value::Text(guion_unicode::UNICODE_VERSION.into()));
                    return Ok(true);
                }
                Op::UnicodeLocales => {
                    let items: Vec<Value> = guion_unicode::collation::locales()
                        .into_iter()
                        .map(|tag| Value::Text(tag.into()))
                        .collect();
                    push_stack!(Value::from_list_items(items));
                    return Ok(true);
                }
                Op::UnicodeWidth => {
                    let Value::Text(text) = pop!() else {
                        return Err(invalid("unicode_width takes Text"));
                    };
                    push_stack!(Value::Int(BigInt::from_i64(
                        guion_unicode::width::str_width(&text) as i64
                    )));
                    return Ok(true);
                }
                Op::UnicodeCaselessEq => {
                    let (Value::Bool(compat), Value::Text(right), Value::Text(left)) =
                        (pop!(), pop!(), pop!())
                    else {
                        return Err(invalid("unicode_caseless_eq takes two Text and a Bool"));
                    };
                    push_stack!(Value::Bool(if compat {
                        guion_unicode::case::compat_caseless_eq(&left, &right)
                    } else {
                        guion_unicode::case::caseless_eq(&left, &right)
                    }));
                    return Ok(true);
                }
                Op::UnicodeCase => {
                    let (Value::Text(language), Value::Text(mode), Value::Text(text)) =
                        (pop!(), pop!(), pop!())
                    else {
                        return Err(invalid("unicode_case takes three Text"));
                    };
                    let output = crate::services::unicode_case(&text, &mode, &language)
                        .map_err(|error| RuntimeError::new(error.code, error.message, span))?;
                    if output.len() > limits.max_text_bytes {
                        return Err(RuntimeError::new(
                            "R_TEXT_LIMIT",
                            "Unicode result exceeds the configured text limit",
                            span,
                        ));
                    }
                    charge_allocation(budget.as_ref(), output.len(), span)?;
                    push_stack!(Value::Text(output.into()));
                    return Ok(true);
                }
                Op::UnicodeIsNormalized => {
                    let (Value::Text(form), Value::Text(text)) = (pop!(), pop!()) else {
                        return Err(invalid("unicode_is_normalized takes two Text"));
                    };
                    crate::services::unicode_is_normalized(&text, &form).map(Value::Bool)
                }
                Op::UnicodeSegments => {
                    let (Value::Text(kind), Value::Text(text)) = (pop!(), pop!()) else {
                        return Err(invalid("unicode_segments takes two Text"));
                    };
                    match crate::services::unicode_segments(&text, &kind) {
                        Ok(pieces) if pieces.len() > limits.max_collection_items => {
                            return Err(RuntimeError::new(
                                "R_COLLECTION_LIMIT",
                                "unicode_segments result exceeds the configured item limit",
                                span,
                            ));
                        }
                        Ok(pieces) => Ok(Value::from_list_items(
                            pieces
                                .into_iter()
                                .map(|piece| Value::Text(piece.into()))
                                .collect(),
                        )),
                        Err(error) => Err(error),
                    }
                }
                Op::UnicodeProperty | Op::UnicodeFlag => {
                    let (Value::Text(name), Value::Int(code_point)) = (pop!(), pop!()) else {
                        return Err(invalid("unicode_property takes an Int and a Text"));
                    };
                    if instruction.op == Op::UnicodeProperty {
                        crate::services::unicode_property(&code_point, &name)
                            .map(|text| Value::Text(text.into()))
                    } else {
                        crate::services::unicode_flag(&code_point, &name).map(Value::Bool)
                    }
                }
                Op::UnicodeBidiLevels | Op::UnicodeBidiReorder => {
                    let (Value::Text(direction), Value::Text(text)) = (pop!(), pop!()) else {
                        return Err(invalid("the bidirectional functions take two Text"));
                    };
                    if instruction.op == Op::UnicodeBidiReorder {
                        crate::services::unicode_bidi_reorder(&text, &direction)
                            .map(|shown| Value::Text(shown.into()))
                    } else {
                        match crate::services::unicode_bidi_levels(&text, &direction) {
                            Ok(levels) if levels.len() > limits.max_collection_items => {
                                return Err(RuntimeError::new(
                                    "R_COLLECTION_LIMIT",
                                    "unicode_bidi_levels result exceeds the configured item limit",
                                    span,
                                ));
                            }
                            Ok(levels) => Ok(Value::from_list_items(
                                levels
                                    .into_iter()
                                    .map(|level| Value::Int(BigInt::from_i64(i64::from(level))))
                                    .collect(),
                            )),
                            Err(error) => Err(error),
                        }
                    }
                }
                Op::UnicodeLookup => {
                    let Value::Text(name) = pop!() else {
                        return Err(invalid("unicode_lookup takes Text"));
                    };
                    crate::services::unicode_lookup(&name).map(|text| Value::Text(text.into()))
                }
                Op::UnicodeCompare => {
                    let (Value::Text(locale), Value::Text(right), Value::Text(left)) =
                        (pop!(), pop!(), pop!())
                    else {
                        return Err(invalid("unicode_compare takes three Text"));
                    };
                    crate::services::unicode_compare(&left, &right, &locale)
                        .map(|order| Value::Int(BigInt::from_i64(order)))
                }
                _ => {
                    let (Value::Text(locale), Value::Text(text)) = (pop!(), pop!()) else {
                        return Err(invalid("unicode_sort_key takes two Text"));
                    };
                    crate::services::unicode_sort_key(&text, &locale)
                        .map(|key| Value::Bytes(Shared::new(key)))
                }
            };
            push_stack!(service_result_value(result));
        }
        Op::TomlRender => {
            let (owner, id) = runtime_service_resource(&pop!(), "TomlDocument", instruction.span)?;
            let text = toml
                .render(crate::services::TomlHandle::from_parts(owner, id))
                .map_err(|error| {
                    RuntimeError::new("R_TOML_RENDER", error.to_string(), instruction.span)
                })?;
            if text.len() > limits.max_text_bytes {
                return Err(RuntimeError::new(
                    "R_TEXT_LIMIT",
                    "rendered TOML exceeds the configured text limit",
                    instruction.span,
                ));
            }
            charge_allocation(
                budget.as_ref(),
                size_of::<String>().saturating_add(text.len()),
                instruction.span,
            )?;
            push_stack!(Value::Text(text.into()));
        }
        Op::FileErrorCode | Op::FileErrorMessage | Op::FileErrorLine | Op::FileErrorColumn => {
            let error = match pop!() {
                Value::FileError(error) => error,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "file error accessor requires FileError",
                        instruction.span,
                    ));
                }
            };
            push_stack!(match instruction.op {
                Op::FileErrorCode => Value::Text(error.code.into()),
                Op::FileErrorMessage => Value::Text(error.message.into()),
                Op::FileErrorLine => Value::Int(BigInt::from_usize(
                    error.trace.first().map(|span| span.line).unwrap_or(0),
                )),
                Op::FileErrorColumn => Value::Int(BigInt::from_usize(
                    error.trace.first().map(|span| span.column).unwrap_or(0),
                )),
                _ => unreachable!(),
            });
        }
        Op::HttpErrorCode | Op::HttpErrorMessage => {
            let error = match pop!() {
                Value::HttpError(error) => error,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "HTTP error accessor requires HttpError",
                        instruction.span,
                    ));
                }
            };
            push_stack!(Value::Text(
                if matches!(instruction.op, Op::HttpErrorCode) {
                    error.code.into()
                } else {
                    error.message.into()
                }
            ));
        }
        Op::JsonStringifyPairs => {
            let value_field = match pop!() {
                Value::Text(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_stringify_pairs value field must be Text",
                        instruction.span,
                    ));
                }
            };
            let key_field = match pop!() {
                Value::Text(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_stringify_pairs key field must be Text",
                        instruction.span,
                    ));
                }
            };
            let groups = match pop!() {
                Value::Map(values) => values,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_stringify_pairs requires Map[Text, List[Text]]",
                        instruction.span,
                    ));
                }
            };
            if key_field == value_field {
                return Err(RuntimeError::new(
                    "R_JSON_ENCODE",
                    "json_stringify_pairs field names must be distinct",
                    instruction.span,
                ));
            }
            if groups.len() > limits.max_collection_items {
                return Err(RuntimeError::new(
                    "R_COLLECTION_LIMIT",
                    "json_stringify_pairs exceeds the configured group limit",
                    instruction.span,
                ));
            }

            let encoded_key_field_len = encoded_json_string_len(&key_field);
            let encoded_value_field_len = encoded_json_string_len(&value_field);
            let mut row_count = 0usize;
            let mut output_length = 2usize;
            for (key, values) in groups.iter() {
                let Value::List(values) = values else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_stringify_pairs requires Map[Text, List[Text]]",
                        instruction.span,
                    ));
                };
                if values.len() > limits.max_collection_items {
                    return Err(RuntimeError::new(
                        "R_COLLECTION_LIMIT",
                        "json_stringify_pairs exceeds the configured group size limit",
                        instruction.span,
                    ));
                }
                let encoded_key_len = encoded_json_string_len(key);
                for value in values.iter() {
                    let Value::Text(value) = value else {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "json_stringify_pairs requires Map[Text, List[Text]]",
                            instruction.span,
                        ));
                    };
                    if row_count >= limits.max_collection_items {
                        return Err(RuntimeError::new(
                            "R_COLLECTION_LIMIT",
                            "json_stringify_pairs exceeds the configured row limit",
                            instruction.span,
                        ));
                    }
                    if row_count > 0 {
                        output_length = output_length.saturating_add(1);
                    }
                    output_length = output_length
                        .saturating_add(5)
                        .saturating_add(encoded_key_field_len)
                        .saturating_add(encoded_key_len)
                        .saturating_add(encoded_value_field_len)
                        .saturating_add(encoded_json_string_len(value));
                    row_count += 1;
                    if output_length > limits.max_text_bytes {
                        return Err(RuntimeError::new(
                            "R_TEXT_LIMIT",
                            "JSON pair output exceeds the configured text limit",
                            instruction.span,
                        ));
                    }
                }
            }
            if output_length > limits.max_text_bytes {
                return Err(RuntimeError::new(
                    "R_TEXT_LIMIT",
                    "JSON pair output exceeds the configured text limit",
                    instruction.span,
                ));
            }
            charge_allocation(
                budget.as_ref(),
                size_of::<String>().saturating_add(output_length),
                instruction.span,
            )?;

            let rows = JsonTextPairRows {
                groups: groups.as_ref(),
                key_field: &key_field,
                value_field: &value_field,
            };
            let output = guion_json::to_vec(&rows).map_err(|error| {
                RuntimeError::new("R_JSON_ENCODE", error.to_string(), instruction.span)
            })?;
            if output.len() != output_length {
                return Err(RuntimeError::new(
                    "R_JSON_ENCODE",
                    "JSON pair output length did not match its checked size",
                    instruction.span,
                ));
            }
            let text = String::from_utf8(output).map_err(|error| {
                RuntimeError::new("R_JSON_ENCODE", error.to_string(), instruction.span)
            })?;
            push_stack!(Value::Text(text.into()));
        }
        Op::JsonIntColumn => {
            let field = match pop!() {
                Value::Text(field) => field,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_int_column requires Text field",
                        instruction.span,
                    ));
                }
            };
            let rows = match pop!() {
                Value::Json(rows) => rows,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_int_column requires Json rows",
                        instruction.span,
                    ));
                }
            };
            let rows = rows.as_array().ok_or_else(|| {
                RuntimeError::new(
                    "R_JSON_TYPE",
                    "json_int_column requires an array of objects",
                    instruction.span,
                )
            })?;
            if rows.len() > limits.max_collection_items {
                return Err(RuntimeError::new(
                    "R_COLLECTION_LIMIT",
                    "JSON column exceeds the configured item limit",
                    instruction.span,
                ));
            }
            let mut values = Vec::with_capacity(rows.len());
            let mut allocation = size_of::<Vec<Value>>()
                .saturating_add(rows.len().saturating_mul(size_of::<Value>()));
            for row in rows {
                let object = row.as_object().ok_or_else(|| {
                    RuntimeError::new(
                        "R_JSON_TYPE",
                        "json_int_column rows must be objects",
                        instruction.span,
                    )
                })?;
                let value = object.get(field.as_ref()).ok_or_else(|| {
                    RuntimeError::new(
                        "R_JSON_FIELD",
                        format!("JSON row has no field {field:?}"),
                        instruction.span,
                    )
                })?;
                let integer = json_exact_integer(value).ok_or_else(|| {
                    RuntimeError::new(
                        "R_JSON_TYPE",
                        format!("JSON field {field:?} must contain an exact integer"),
                        instruction.span,
                    )
                })?;
                if integer.digit_count() > limits.max_integer_digits {
                    return Err(RuntimeError::new(
                        "R_INTEGER_LIMIT",
                        "JSON integer exceeds the configured digit limit",
                        instruction.span,
                    ));
                }
                allocation = allocation
                    .saturating_add(size_of::<Value>())
                    .saturating_add(integer.digit_count());
                values.push(Value::Int(integer));
            }
            charge_allocation(budget.as_ref(), allocation, instruction.span)?;
            push_stack!(Value::List(Shared::new(values)));
        }
        Op::JsonTextCategories => {
            let field = match pop!() {
                Value::Text(field) => field,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_text_categories requires Text field",
                        instruction.span,
                    ));
                }
            };
            let rows = match pop!() {
                Value::Json(rows) => rows,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_text_categories requires Json rows",
                        instruction.span,
                    ));
                }
            };
            let rows = rows.as_array().ok_or_else(|| {
                RuntimeError::new(
                    "R_JSON_TYPE",
                    "json_text_categories requires an array of objects",
                    instruction.span,
                )
            })?;
            if rows.len() > limits.max_collection_items {
                return Err(RuntimeError::new(
                    "R_COLLECTION_LIMIT",
                    "JSON category column exceeds the configured item limit",
                    instruction.span,
                ));
            }
            let mut codes = Vec::with_capacity(rows.len());
            let mut labels = Vec::<String>::new();
            let mut category_codes = HashMap::<String, usize>::new();
            for row in rows {
                let object = row.as_object().ok_or_else(|| {
                    RuntimeError::new(
                        "R_JSON_TYPE",
                        "json_text_categories rows must be objects",
                        instruction.span,
                    )
                })?;
                let value = object.get(field.as_ref()).ok_or_else(|| {
                    RuntimeError::new(
                        "R_JSON_FIELD",
                        format!("JSON row has no field {field:?}"),
                        instruction.span,
                    )
                })?;
                let label = value.as_str().ok_or_else(|| {
                    RuntimeError::new(
                        "R_JSON_TYPE",
                        format!("JSON field {field:?} must contain Text"),
                        instruction.span,
                    )
                })?;
                let code = if let Some(code) = category_codes.get(label) {
                    *code
                } else {
                    let code = labels.len();
                    if code >= limits.max_collection_items {
                        return Err(RuntimeError::new(
                            "R_COLLECTION_LIMIT",
                            "JSON categories exceed the configured item limit",
                            instruction.span,
                        ));
                    }
                    charge_allocation(
                        budget.as_ref(),
                        size_of::<(String, usize)>().saturating_add(label.len().saturating_mul(2)),
                        instruction.span,
                    )?;
                    let label = label.to_owned();
                    category_codes.insert(label.clone(), code);
                    labels.push(label);
                    code
                };
                codes.push(guion_json::Value::Number(guion_json::Number::from(
                    code as u64,
                )));
            }
            let labels = labels
                .into_iter()
                .map(guion_json::Value::String)
                .collect::<Vec<_>>();
            let value = guion_json::json!({ "codes": codes, "labels": labels });
            push_stack!(finish_json_value(
                value,
                limits,
                budget.as_ref(),
                instruction.span
            )?);
        }
        Op::JsonAsIntList => {
            let value = match pop!() {
                Value::Json(value) => value,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_as_int_list requires Json",
                        instruction.span,
                    ));
                }
            };
            let items = value.as_array().ok_or_else(|| {
                RuntimeError::new(
                    "R_JSON_TYPE",
                    "json_as_int_list requires an array",
                    instruction.span,
                )
            })?;
            if items.len() > limits.max_collection_items {
                return Err(RuntimeError::new(
                    "R_COLLECTION_LIMIT",
                    "JSON integer list exceeds the configured item limit",
                    instruction.span,
                ));
            }
            let mut values = Vec::with_capacity(items.len());
            let mut allocation = size_of::<Vec<Value>>()
                .saturating_add(items.len().saturating_mul(size_of::<Value>()));
            for item in items {
                let integer = json_exact_integer(item).ok_or_else(|| {
                    RuntimeError::new(
                        "R_JSON_TYPE",
                        "JSON array values must be exact integers",
                        instruction.span,
                    )
                })?;
                if integer.digit_count() > limits.max_integer_digits {
                    return Err(RuntimeError::new(
                        "R_INTEGER_LIMIT",
                        "JSON integer exceeds the configured digit limit",
                        instruction.span,
                    ));
                }
                allocation = allocation
                    .saturating_add(size_of::<Value>())
                    .saturating_add(integer.digit_count());
                values.push(Value::Int(integer));
            }
            charge_allocation(budget.as_ref(), allocation, instruction.span)?;
            push_stack!(Value::List(Shared::new(values)));
        }
        Op::JsonProjectColumns => {
            let fields = match pop!() {
                Value::List(fields) => fields
                    .iter()
                    .map(|field| match field {
                        Value::Text(field) => Ok(field.clone()),
                        _ => Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "json_project_columns field names must be Text",
                            instruction.span,
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_project_columns requires a List[Text] of fields",
                        instruction.span,
                    ));
                }
            };
            let path = match pop!() {
                Value::List(path) => path
                    .iter()
                    .map(|part| match part {
                        Value::Text(part) => Ok(part.clone()),
                        _ => Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "json_project_columns path segments must be Text",
                            instruction.span,
                        )),
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_project_columns requires a List[Text] path",
                        instruction.span,
                    ));
                }
            };
            let source = match pop!() {
                Value::Text(source) => source,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_project_columns requires JSON Text",
                        instruction.span,
                    ));
                }
            };
            if source.len() > limits.max_text_bytes {
                return Err(RuntimeError::new(
                    "R_TEXT_LIMIT",
                    "JSON input exceeds the configured byte limit",
                    instruction.span,
                ));
            }
            let path = path.iter().map(|part| part.to_string()).collect();
            let fields = fields.iter().map(|field| field.to_string()).collect();
            let result = crate::json_projection::project_columns(
                &source,
                path,
                fields,
                limits.max_collection_items,
                limits.max_integer_digits,
            );
            match result {
                Ok(value) => push_stack!(Value::ResultOk(Box::new(finish_json_value(
                    value,
                    limits,
                    budget.as_ref(),
                    instruction.span,
                )?))),
                Err(error) => {
                    push_stack!(Value::ResultErr(Box::new(Value::JsonError(Box::new(
                        error,
                    )))))
                }
            }
        }
        Op::JsonTextCategoriesValues => {
            let values = match pop!() {
                Value::Json(values) => values,
                _ => {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "json_text_categories_values requires Json values",
                        instruction.span,
                    ));
                }
            };
            let values = values.as_array().ok_or_else(|| {
                RuntimeError::new(
                    "R_JSON_TYPE",
                    "json_text_categories_values requires an array",
                    instruction.span,
                )
            })?;
            if values.len() > limits.max_collection_items {
                return Err(RuntimeError::new(
                    "R_COLLECTION_LIMIT",
                    "JSON category column exceeds the configured item limit",
                    instruction.span,
                ));
            }
            let mut codes = Vec::with_capacity(values.len());
            let mut labels = Vec::<String>::new();
            let mut category_codes = HashMap::<String, usize>::new();
            for value in values {
                let label = value.as_str().ok_or_else(|| {
                    RuntimeError::new(
                        "R_JSON_TYPE",
                        "JSON category values must be Text",
                        instruction.span,
                    )
                })?;
                let code = if let Some(code) = category_codes.get(label) {
                    *code
                } else {
                    let code = labels.len();
                    if code >= limits.max_collection_items {
                        return Err(RuntimeError::new(
                            "R_COLLECTION_LIMIT",
                            "JSON categories exceed the configured item limit",
                            instruction.span,
                        ));
                    }
                    charge_allocation(
                        budget.as_ref(),
                        size_of::<(String, usize)>().saturating_add(label.len().saturating_mul(2)),
                        instruction.span,
                    )?;
                    let label = label.to_owned();
                    category_codes.insert(label.clone(), code);
                    labels.push(label);
                    code
                };
                codes.push(guion_json::Value::Number(guion_json::Number::from(
                    code as u64,
                )));
            }
            let labels = labels
                .into_iter()
                .map(guion_json::Value::String)
                .collect::<Vec<_>>();
            let result = guion_json::json!({ "codes": codes, "labels": labels });
            push_stack!(finish_json_value(
                result,
                limits,
                budget.as_ref(),
                instruction.span
            )?);
        }

        Op::TaskIndex => match pop!() {
            Value::TaskError(error) => push_stack!(Value::Int(error.index)),
            _ => {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "task_index requires TaskError",
                    instruction.span,
                ));
            }
        },
        Op::TaskCode => match pop!() {
            Value::TaskError(error) => push_stack!(Value::Text(error.code.into())),
            _ => {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "task_code requires TaskError",
                    instruction.span,
                ));
            }
        },
        Op::TaskMessage => match pop!() {
            Value::TaskError(error) => push_stack!(Value::Text(error.message.into())),
            _ => {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "task_message requires TaskError",
                    instruction.span,
                ));
            }
        },

        _ => return Ok(false),
    }
    Ok(true)
}

pub fn http_response_text_value(
    response: Value,
    budget: &Budget,
    max_text_bytes: usize,
    span: Span,
) -> Result<Value, RuntimeError> {
    let fields = match response {
        Value::Record(name, fields) if name == "HttpResponse" && fields.len() == 3 => fields,
        _ => {
            return Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "http_response_text argument must be HttpResponse",
                span,
            ));
        }
    };
    let Value::Bytes(body) = &fields[2] else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "HttpResponse body must be Bytes",
            span,
        ));
    };
    if body.len() > max_text_bytes {
        let mut error = http_error("R_HTTP_LIMIT", HTTP_TEXT_LIMIT);
        error.trace.push(span);
        return Ok(Value::ResultErr(Box::new(Value::HttpError(Box::new(
            error,
        )))));
    }
    match std::str::from_utf8(body.as_ref()) {
        Ok(text) => {
            charge_allocation(budget, text.len(), span)?;
            Ok(Value::ResultOk(Box::new(Value::Text(text.into()))))
        }
        Err(_) => {
            let mut error = http_error("R_HTTP_ENCODING", "HTTP response body is not valid UTF-8");
            error.trace.push(span);
            Ok(Value::ResultErr(Box::new(Value::HttpError(Box::new(
                error,
            )))))
        }
    }
}

pub fn std_error_record_value(
    artifact: &Artifact,
    budget: &Budget,
    code: &str,
    message: &str,
    span: Span,
) -> Result<Value, RuntimeError> {
    let record = artifact
        .records
        .iter()
        .find(|record| record.name == "StdError")
        .ok_or_else(|| {
            RuntimeError::new(
                "R_ARTIFACT_INVALID",
                "HTTP JSON response requires the StdError record definition",
                span,
            )
        })?;
    if record.fields.len() != 5 {
        return Err(RuntimeError::new(
            "R_ARTIFACT_INVALID",
            "StdError must contain code, message, path, line, and column fields",
            span,
        ));
    }
    let record_bytes = size_of::<Vec<Value>>()
        .saturating_add(record.fields.len().saturating_mul(size_of::<Value>()))
        .saturating_add(record.name.len());
    charge_allocation(budget, record_bytes, span)?;
    budget.record_record_charge(record_bytes);
    Ok(Value::Record(
        record.name.clone(),
        Shared::new(vec![
            Value::Text(SharedText::from(code)),
            Value::Text(SharedText::from(message)),
            Value::Text(SharedText::from("")),
            Value::Int(BigInt::zero()),
            Value::Int(BigInt::zero()),
        ]),
    ))
}

pub fn http_response_json_value(
    response: Value,
    artifact: &Artifact,
    budget: &Budget,
    max_text_bytes: usize,
    limits: &VmLimits,
    span: Span,
) -> Result<Value, RuntimeError> {
    let fields = match response {
        Value::Record(name, fields) if name == "HttpResponse" && fields.len() == 3 => fields,
        _ => {
            return Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "http_response_json_bytes argument must be HttpResponse",
                span,
            ));
        }
    };
    let Value::Bytes(body) = &fields[2] else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "HttpResponse body must be Bytes",
            span,
        ));
    };
    if body.len() > max_text_bytes {
        let value =
            std_error_record_value(artifact, budget, "R_HTTP_LIMIT", HTTP_TEXT_LIMIT, span)?;
        return Ok(Value::ResultErr(Box::new(value)));
    }
    let text = match std::str::from_utf8(body.as_ref()) {
        Ok(text) => text,
        Err(_) => {
            let value = std_error_record_value(
                artifact,
                budget,
                "R_HTTP_ENCODING",
                "HTTP response body is not valid UTF-8",
                span,
            )?;
            return Ok(Value::ResultErr(Box::new(value)));
        }
    };

    // Match the old Text conversion's guest allocation charge while parsing the
    // response's existing bytes in place, without allocating an intermediate Text.
    charge_allocation(budget, body.len(), span)?;
    let parse_started = budget.runtime_profile.as_ref().map(|_| Instant::now());
    let parsed = parse_unique_measured_json(text, limits.max_integer_digits);
    if let (Some(profile), Some(started)) = (&budget.runtime_profile, parse_started) {
        profile.record_json_parse(started.elapsed().as_nanos().min(u64::MAX as u128) as u64);
    }
    match parsed {
        Ok((value, metrics)) => {
            let value = finish_measured_json(value, &metrics, limits, budget, span)?;
            Ok(Value::ResultOk(Box::new(value)))
        }
        Err(JsonDecodeError::Parse(error)) => {
            let value =
                std_error_record_value(artifact, budget, "R_JSON_PARSE", &error.to_string(), span)?;
            Ok(Value::ResultErr(Box::new(value)))
        }
        Err(JsonDecodeError::DuplicateKey { key, .. }) => {
            let message = format!("JSON object contains duplicate key `{key}`");
            let value =
                std_error_record_value(artifact, budget, "R_JSON_DUPLICATE_KEY", &message, span)?;
            Ok(Value::ResultErr(Box::new(value)))
        }
    }
}

pub fn file_error_result(error: RuntimeError) -> Value {
    Value::ResultErr(Box::new(Value::FileError(Box::new(FileErrorValue {
        code: error.code,
        message: error.message,
        trace: error.trace,
    }))))
}

pub fn runtime_service_resource(
    value: &Value,
    expected_kind: &str,
    span: Span,
) -> Result<(u64, u64), RuntimeError> {
    let Value::NativeResource(resource) = value else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            format!("operation requires {expected_kind}"),
            span,
        ));
    };
    let (kind, owner, id) = resource.parts();
    if kind != expected_kind {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            format!("operation requires {expected_kind}"),
            span,
        ));
    }
    Ok((owner, id))
}

pub fn runtime_text_path(value: &Value, span: Span) -> Result<Vec<String>, RuntimeError> {
    let Value::List(items) = value else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "TOML path must be List[Text]",
            span,
        ));
    };
    items
        .iter()
        .map(|item| match item {
            Value::Text(text) => Ok(text.to_string()),
            _ => Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "TOML path must contain only Text",
                span,
            )),
        })
        .collect()
}

pub fn entropy_error_value(code: &str, message: String) -> Value {
    service_error_value(crate::services::ServiceError {
        code: code.to_owned(),
        message,
        path: String::new(),
        line: 0,
        column: 0,
    })
}

pub fn service_error_value(error: crate::services::ServiceError) -> Value {
    Value::Record(
        "StdError".into(),
        Shared::new(vec![
            Value::Text(error.code.into()),
            Value::Text(error.message.into()),
            Value::Text(error.path.into()),
            Value::Int(BigInt::from_usize(error.line)),
            Value::Int(BigInt::from_usize(error.column)),
        ]),
    )
}

fn toml_document_value(handle: crate::services::TomlHandle) -> Value {
    let (owner, id) = handle.parts();
    Value::NativeResource(Shared::new(NativeResourceValue::new(
        "TomlDocument",
        owner,
        id,
    )))
}

pub fn service_result_value(result: Result<Value, crate::services::ServiceError>) -> Value {
    match result {
        Ok(value) => Value::ResultOk(Box::new(value)),
        Err(error) => Value::ResultErr(Box::new(service_error_value(error))),
    }
}

/// Says that an HTTP response is longer than a text may be.
pub const HTTP_TEXT_LIMIT: &str =
    "HTTP response exceeds the text byte limit, `[runtime].max_text_bytes`";

pub fn http_error(code: &str, message: impl Into<String>) -> HttpErrorValue {
    HttpErrorValue {
        code: code.into(),
        message: message.into(),
        trace: Vec::new(),
    }
}

struct JsonTextPairRows<'a> {
    groups: &'a TextMap,
    key_field: &'a str,
    value_field: &'a str,
}

impl guion_json::ToJson for JsonTextPairRows<'_> {
    fn to_json<E: guion_json::Emitter>(&self, out: &mut E) -> guion_json::Result<()> {
        out.begin_array();
        for (key, values) in self.groups {
            let Value::List(values) = values else {
                return Err(guion_json::Error::custom(
                    "json_stringify_pairs requires Map[Text, List[Text]]",
                ));
            };
            for value in values.iter() {
                let Value::Text(value) = value else {
                    return Err(guion_json::Error::custom(
                        "json_stringify_pairs requires Map[Text, List[Text]]",
                    ));
                };
                out.array_item();
                JsonTextPair {
                    key_field: self.key_field,
                    key,
                    value_field: self.value_field,
                    value: value.as_ref(),
                }
                .to_json(out)?;
            }
        }
        out.end_array();
        Ok(())
    }
}

struct JsonTextPair<'a> {
    key_field: &'a str,
    key: &'a str,
    value_field: &'a str,
    value: &'a str,
}

impl guion_json::ToJson for JsonTextPair<'_> {
    fn to_json<E: guion_json::Emitter>(&self, out: &mut E) -> guion_json::Result<()> {
        out.begin_object();
        out.object_key(self.key_field);
        out.string(self.key);
        out.object_key(self.value_field);
        out.string(self.value);
        out.end_object();
        Ok(())
    }
}

enum ZstdOutcome {
    Failure(crate::compress::CompressFailure),
    Runtime(&'static str, String),
}

impl From<crate::compress::CompressFailure> for ZstdOutcome {
    fn from(found: crate::compress::CompressFailure) -> Self {
        ZstdOutcome::Failure(found)
    }
}

/// The integer a zstd operand holds, clamped into `i64` (anything larger is out of every range).
fn zstd_int(value: &BigInt) -> i64 {
    match value.to_i64() {
        Some(value) => value,
        None if value.is_negative() => i64::MIN,
        None => i64::MAX,
    }
}

/// Runs one zstd function on its operands: `ints` holds the Ints last pushed first, `bytes` the
/// byte strings last pushed first.
fn run_zstd_function(
    function: guion_model::ZstdFunction,
    ints: &[BigInt; 2],
    bytes: &[Shared<Vec<u8>>],
    samples: Option<&[Shared<Vec<u8>>]>,
    ceiling: u64,
    max_workers: Option<usize>,
) -> Result<Vec<u8>, ZstdOutcome> {
    use guion_model::ZstdFunction as Z;
    match function {
        Z::CompressLevel => {
            let level = crate::zstd::check_level(zstd_int(&ints[0]))?;
            Ok(crate::zstd::compress(&bytes[0], level))
        }
        Z::TrainDictionary => {
            let size = ints[0].to_usize().ok_or_else(|| {
                crate::compress::failure(
                    "E_COMPRESS_ARGUMENT",
                    "the dictionary size must be a positive machine-sized integer",
                )
            })?;
            let samples = samples.unwrap_or(&[]);
            let views: Vec<&[u8]> = samples.iter().map(|sample| sample.as_slice()).collect();
            Ok(crate::zstd::train_dictionary(&views, size)?)
        }
        Z::CompressWithDictionary => {
            // Pushed: data, dictionary, level.
            let level = crate::zstd::check_level(zstd_int(&ints[0]))?;
            Ok(crate::zstd::compress_with_dictionary(
                &bytes[1], &bytes[0], level,
            )?)
        }
        Z::DecompressWithDictionary => {
            let limit = crate::compress::effective_limit(&ints[0], ceiling)?;
            Ok(crate::zstd::decompress_with_dictionary(
                &bytes[1], &bytes[0], limit,
            )?)
        }
        Z::CompressParallel => {
            // Pushed: data, level, workers.
            let workers = zstd_int(&ints[0]);
            let level = crate::zstd::check_level(zstd_int(&ints[1]))?;
            let workers = usize::try_from(workers)
                .ok()
                .filter(|count| *count > 0)
                .ok_or_else(|| {
                    ZstdOutcome::Runtime(
                        "R_PARALLEL_LIMIT",
                        "zstd_compress_parallel worker count must be a positive machine-sized integer"
                            .into(),
                    )
                })?;
            if let Some(most) = max_workers {
                if workers > most {
                    return Err(ZstdOutcome::Runtime(
                        "R_PARALLEL_LIMIT",
                        format!(
                            "worker limit {workers} is above this project's limit of {most}\n  raise it in guion.toml:   [runtime] max_parallelism = {workers}"
                        ),
                    ));
                }
            }
            let data: &[u8] = &bytes[0];
            let run = |count: usize, job: crate::zstd::encode::JobFn<'_>| match max_workers {
                Some(_) => crate::zstd::run_threaded(workers, count, job),
                None => crate::zstd::run_sequential(count, job),
            };
            Ok(crate::zstd::compress_parallel(data, level, &run))
        }
        Z::CompressLong => {
            let window_log = crate::zstd::check_window_log(zstd_int(&ints[0]))?;
            let level = crate::zstd::check_level(zstd_int(&ints[1]))?;
            Ok(crate::zstd::compress_long(&bytes[0], level, window_log))
        }
        Z::DecompressWindow => {
            // Pushed: data, max_output, max_window_log.
            let window_log = crate::zstd::check_window_log(zstd_int(&ints[0]))?;
            let limit = crate::compress::effective_limit(&ints[1], ceiling)?;
            Ok(crate::zstd::decompress_window(
                &bytes[0], limit, window_log,
            )?)
        }
    }
}
