//! The file operations of `Op::Frames` (artifact format 113): CSV into columns with options (from a
//! path and in chunks), Parquet row groups and a byte-stream file writer. The pure operations of
//! the same instruction run in `guion_vm_core::frames_host`, shared with the browser VM.

use super::*;
use guion_model::FramesFunction;
use guion_vm_core::csv_table::{self, ColumnsReader, CsvError, Meter as CsvMeter};
use guion_vm_core::frames_host::{columns_overhead, csv_error_value, csv_options};
use std::io::BufReader;

/// How the bytes of a CSV file reach the reader.
fn csv_source(
    path: &std::path::Path,
    options: &csv_table::Options,
    max_file_bytes: usize,
) -> Result<stdlib_data::ColumnsSource, Result<std::io::Error, CsvError>> {
    let streaming = csv_table::is_utf8(&options.encoding)
        && options.encoding_errors == csv_table::EncodingErrors::Strict;
    let file = std::fs::File::open(path).map_err(Ok)?;
    if streaming {
        return Ok(Box::new(BufReader::with_capacity(64 * 1024, file)));
    }
    // Another encoding is decoded as a whole, so the file is held; it is held to the file limit.
    let length = file.metadata().map_err(Ok)?.len();
    if length > max_file_bytes as u64 {
        return Err(Err(CsvError::Fault {
            code: "R_FILE_LIMIT",
            message: format!(
                "the file is {length} bytes, past the {max_file_bytes} byte file limit; read it as UTF-8 to stream it"
            ),
            line: 0,
            column: 0,
        }));
    }
    let mut bytes = Vec::with_capacity(length as usize);
    std::io::Read::read_to_end(&mut BufReader::new(file), &mut bytes).map_err(Ok)?;
    let decoded =
        csv_table::decode(&bytes, &options.encoding, options.encoding_errors).map_err(Err)?;
    Ok(Box::new(std::io::Cursor::new(decoded)))
}

impl Instance {
    /// Runs one file `Op::Frames` function: pops its operands from `stack` and pushes the result.
    pub(super) fn frames_host_op(
        &mut self,
        function: FramesFunction,
        instruction: &guion_model::Instruction,
        stack: &mut Vec<Value>,
        budget: &Arc<Budget>,
    ) -> Result<(), RuntimeError> {
        let span = instruction.span;
        let mut operands = Vec::with_capacity(function.arity());
        for _ in 0..function.arity() {
            operands.push(stack.pop().ok_or_else(|| {
                RuntimeError::new("R_STACK_INVALID", "verified bytecode stack underflow", span)
            })?);
        }
        operands.reverse();
        let result = match function {
            FramesFunction::CsvReadColumnsWith | FramesFunction::CsvOpenColumns => {
                self.csv_from_path(function, &operands, budget, span)?
            }
            FramesFunction::CsvNextColumns => self.csv_next(&operands, budget, span)?,
            FramesFunction::ParquetRowGroups | FramesFunction::ParquetReadColumnsGroups => {
                self.parquet_groups(function, &operands, budget, span)?
            }
            FramesFunction::FileWriteBytes => {
                let (Value::Bytes(data), writer) = (&operands[1], &operands[0]) else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "file_write_bytes requires a FileWriter and Bytes",
                        span,
                    ));
                };
                let handle = runtime_writer_handle(writer, span)?;
                match self
                    .readers
                    .write_bytes(handle, data.as_slice(), self.policy.max_file_bytes)
                {
                    Ok(()) => Some(Value::ResultOk(Box::new(Value::Unit))),
                    Err(error) => {
                        let error =
                            RuntimeError::new(writer_error_code(error.kind), error.message, span);
                        if error.code == "R_FILE_LIMIT" {
                            return Err(error);
                        }
                        Some(file_error_result(error))
                    }
                }
            }
            _ => {
                return Err(RuntimeError::new(
                    "R_HOST_UNSUPPORTED",
                    format!("`{}` is not a file operation", function.op_name()),
                    span,
                ));
            }
        };
        if let Some(value) = result {
            stack.push(value);
        }
        Ok(())
    }

    fn csv_from_path(
        &mut self,
        function: FramesFunction,
        operands: &[Value],
        budget: &Arc<Budget>,
        span: Span,
    ) -> Result<Option<Value>, RuntimeError> {
        let Value::Text(path) = &operands[0] else {
            return Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "the CSV path must be Text",
                span,
            ));
        };
        let options = match csv_options(&operands[1], span)? {
            Ok(options) => options,
            Err(error) => return csv_error_value(error, budget, span).map(Some),
        };
        let resolved = match host_file_path(&self.policy, path, false, span) {
            Ok(path) => path,
            Err(error) => return Ok(Some(file_error_result(error))),
        };
        let effect = self.begin_effect(EffectKind::FileRead, path.as_ref());
        let source = match csv_source(&resolved, &options, self.policy.max_file_bytes) {
            Ok(source) => source,
            Err(Ok(error)) => {
                self.finish_effect(effect, EffectOutcome::ReturnedError);
                return Ok(Some(file_error_result(fs_ops::file_error(
                    &error,
                    "R_FILE_READ",
                    "open",
                    path.as_ref(),
                    span,
                ))));
            }
            Err(Err(error)) => {
                self.finish_effect(effect, EffectOutcome::ReturnedError);
                if let CsvError::Fault {
                    code: "R_FILE_LIMIT",
                    message,
                    ..
                } = &error
                {
                    return Err(RuntimeError::new("R_FILE_LIMIT", message.clone(), span));
                }
                return csv_error_value(error, budget, span).map(Some);
            }
        };
        let options = options.decoded();
        let outcome = {
            let budget = budget.as_ref();
            let mut charge = |bytes: usize| budget.allocate(bytes);
            let mut release = |bytes: usize| budget.refund_allocation(bytes);
            let cancelled = || budget.is_cancelled();
            let mut meter = CsvMeter {
                charge: &mut charge,
                release: &mut release,
                cancelled: &cancelled,
            };
            match ColumnsReader::open(source, options, &mut meter) {
                Err(error) => Err(error),
                Ok(mut reader) => {
                    if function == FramesFunction::CsvOpenColumns {
                        Ok(Err(reader))
                    } else {
                        reader.read_all(&mut meter).map(Ok)
                    }
                }
            }
        };
        match outcome {
            Ok(Ok(columns)) => {
                let value = csv_table::columns_value(columns);
                if let Err(error) =
                    charge_allocation(budget.as_ref(), columns_overhead(&value), span)
                {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    return Err(error);
                }
                let result = Value::ResultOk(Box::new(value));
                if let Some(error) = value_limit_error(&result, &self.policy, span) {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    return Err(error);
                }
                self.finish_effect(effect, EffectOutcome::Returned);
                Ok(Some(result))
            }
            Ok(Err(reader)) => match self.readers.open_columns(reader) {
                Ok(handle) => {
                    self.finish_effect(effect, EffectOutcome::Returned);
                    let (owner, id) = handle.parts();
                    Ok(Some(Value::ResultOk(Box::new(Value::NativeResource(
                        Box::new(NativeResourceValue::new("FileReader", owner, id)),
                    )))))
                }
                Err(error) => {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    Ok(Some(file_error_result(RuntimeError::new(
                        "R_FILE_LIMIT",
                        error.message,
                        span,
                    ))))
                }
            },
            Err(CsvError::Cancelled) => {
                self.finish_effect(effect, EffectOutcome::Interrupted);
                Ok(None)
            }
            Err(error) => {
                self.finish_effect(effect, EffectOutcome::ReturnedError);
                csv_error_value(error, budget, span).map(Some)
            }
        }
    }

    fn csv_next(
        &mut self,
        operands: &[Value],
        budget: &Arc<Budget>,
        span: Span,
    ) -> Result<Option<Value>, RuntimeError> {
        let handle = runtime_reader_handle(&operands[0], span)?;
        let Value::Int(rows) = &operands[1] else {
            return Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "csv_next_columns requires an Int row count",
                span,
            ));
        };
        let rows = match rows.to_i64() {
            Some(rows) if rows >= 1 => rows as usize,
            _ => {
                return Ok(Some(file_error_result(RuntimeError::new(
                    "E_CSV_OPTION",
                    "csv_next_columns reads at least one row at a time",
                    span,
                ))));
            }
        };
        let outcome = {
            let budget = budget.as_ref();
            let mut charge = |bytes: usize| budget.allocate(bytes);
            let mut release = |bytes: usize| budget.refund_allocation(bytes);
            let cancelled = || budget.is_cancelled();
            let mut meter = CsvMeter {
                charge: &mut charge,
                release: &mut release,
                cancelled: &cancelled,
            };
            self.readers.next_columns(handle, rows, &mut meter)
        };
        match outcome {
            Ok(Some(columns)) => {
                let value = csv_table::columns_value(columns);
                charge_allocation(budget.as_ref(), columns_overhead(&value), span)?;
                let result = Value::ResultOk(Box::new(Value::OptionSome(Box::new(value))));
                if let Some(error) = value_limit_error(&result, &self.policy, span) {
                    return Err(error);
                }
                Ok(Some(result))
            }
            Ok(None) => Ok(Some(Value::ResultOk(Box::new(Value::OptionNone)))),
            Err(stdlib_data::NextColumnsError::Reader(error)) => Ok(Some(file_error_result(
                reader_runtime_error(error.kind, error.message, error.line, error.column, span),
            ))),
            Err(stdlib_data::NextColumnsError::Csv(CsvError::Cancelled)) => Ok(None),
            Err(stdlib_data::NextColumnsError::Csv(error)) => {
                csv_error_value(error, budget, span).map(Some)
            }
        }
    }

    fn parquet_groups(
        &mut self,
        function: FramesFunction,
        operands: &[Value],
        budget: &Arc<Budget>,
        span: Span,
    ) -> Result<Option<Value>, RuntimeError> {
        let Value::Text(path) = &operands[0] else {
            return Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "the Parquet path must be Text",
                span,
            ));
        };
        let reading = function == FramesFunction::ParquetReadColumnsGroups;
        let keys = parquet_keys(operands.last().expect("keys are the last operand"), span)?.0;
        let mut wanted: Vec<String> = Vec::new();
        let mut groups: Vec<usize> = Vec::new();
        if reading {
            let (Value::List(names), Value::List(indexes)) = (&operands[1], &operands[2]) else {
                return Err(RuntimeError::new(
                    "R_TYPE_INVALID",
                    "parquet_read_columns_groups requires List[Text] and List[Int]",
                    span,
                ));
            };
            for name in names.iter() {
                let Value::Text(name) = name else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "the Parquet column names must be a List[Text]",
                        span,
                    ));
                };
                wanted.push(name.to_string());
            }
            for index in indexes.iter() {
                let Value::Int(index) = index else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "the row group numbers must be a List[Int]",
                        span,
                    ));
                };
                match index.to_i64().filter(|value| *value >= 0) {
                    Some(index) => groups.push(index as usize),
                    None => {
                        return Ok(Some(file_error_result(RuntimeError::new(
                            "E_PARQUET_ARGUMENT",
                            "a row group number is negative or too large",
                            span,
                        ))));
                    }
                }
            }
        }
        let resolved = match host_file_path(&self.policy, path, false, span) {
            Ok(path) => path,
            Err(error) => return Ok(Some(file_error_result(error))),
        };
        let effect = self.begin_effect(EffectKind::FileRead, path.as_ref());
        let limit = self.policy.decompress_limit_bytes as u64;
        let result = {
            let budget = budget.as_ref();
            let mut charge = |bytes: usize| budget.allocate(bytes);
            let mut release = |bytes: usize| budget.refund_allocation(bytes);
            let mut try_charge = |bytes: usize| budget.try_allocate(bytes);
            let cancelled = || budget.is_cancelled();
            let mut meter = parquet::Meter {
                charge: &mut charge,
                release: &mut release,
                try_charge: &mut try_charge,
                workers: self.policy.max_parallelism,
                cancelled: &cancelled,
                decompress_limit: limit,
            };
            parquet::read::Source::open(&resolved).and_then(|mut source| {
                if reading {
                    parquet::read::read_columns_groups(
                        &mut source,
                        &wanted,
                        &groups,
                        &mut meter,
                        &keys,
                    )
                    .map(Ok)
                } else {
                    parquet::read::row_groups(&mut source, &mut meter, &keys).map(Err)
                }
            })
        };
        match result {
            Ok(Ok(columns)) => {
                let produced = parquet::result_overhead(&columns);
                if let Err(error) = charge_allocation(budget.as_ref(), produced, span) {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    return Err(error);
                }
                let value = Value::ResultOk(Box::new(Value::from_list_items(
                    columns
                        .into_iter()
                        .map(|column| parquet_column_value(column, true))
                        .collect(),
                )));
                if let Some(error) = value_limit_error(&value, &self.policy, span) {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    return Err(error);
                }
                self.finish_effect(effect, EffectOutcome::Returned);
                Ok(Some(value))
            }
            Ok(Err(groups)) => {
                let value = Value::ResultOk(Box::new(Value::from_list_items(
                    groups.into_iter().map(parquet_group_value).collect(),
                )));
                if let Some(error) = value_limit_error(&value, &self.policy, span) {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    return Err(error);
                }
                self.finish_effect(effect, EffectOutcome::Returned);
                Ok(Some(value))
            }
            Err(failure) => match parquet_outcome(failure, path.as_ref(), budget.as_ref(), span) {
                ParquetOutcome::Returned(value) => {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    Ok(Some(value))
                }
                ParquetOutcome::Fault(error) => {
                    self.finish_effect(effect, EffectOutcome::ReturnedError);
                    Err(error)
                }
                ParquetOutcome::Cancelled => {
                    self.finish_effect(effect, EffectOutcome::Interrupted);
                    Ok(None)
                }
            },
        }
    }
}

fn parquet_group_value(group: parquet::read::GroupStats) -> Value {
    use parquet::read::Stat;
    let text = |value: &str| Value::Text(value.into());
    let int = |value: i64| Value::Int(BigInt::from_i64(value));
    let float = |value: f64| {
        Value::Float64(guion_model::Float64::new(value).expect("a statistic is finite"))
    };
    let columns = group
        .columns
        .into_iter()
        .map(|column| {
            let (mut min_int, mut max_int, mut min_float, mut max_float) =
                (0i64, 0i64, 0.0f64, 0.0f64);
            let (mut min_text, mut max_text) = (String::new(), String::new());
            let has_range = column.min.is_some() && column.max.is_some();
            for (bound, is_min) in [(&column.min, true), (&column.max, false)] {
                match bound {
                    Some(Stat::Int(v)) | Some(Stat::Timestamp(v)) => {
                        if is_min {
                            min_int = *v
                        } else {
                            max_int = *v
                        }
                    }
                    Some(Stat::Bool(v)) => {
                        if is_min {
                            min_int = i64::from(*v)
                        } else {
                            max_int = i64::from(*v)
                        }
                    }
                    Some(Stat::Float(v)) => {
                        if is_min {
                            min_float = *v
                        } else {
                            max_float = *v
                        }
                    }
                    Some(Stat::Text(v)) => {
                        if is_min {
                            min_text = v.clone()
                        } else {
                            max_text = v.clone()
                        }
                    }
                    None => {}
                }
            }
            Value::Record(
                "ParquetColumnStats".into(),
                Shared::new(vec![
                    text(&column.name),
                    text(&column.kind),
                    int(column.nulls),
                    Value::Bool(has_range),
                    int(min_int),
                    int(max_int),
                    float(min_float),
                    float(max_float),
                    text(&min_text),
                    text(&max_text),
                ]),
            )
        })
        .collect();
    Value::Record(
        "ParquetRowGroup".into(),
        Shared::new(vec![
            int(group.index as i64),
            int(group.rows),
            int(group.bytes),
            Value::from_list_items(columns),
        ]),
    )
}
