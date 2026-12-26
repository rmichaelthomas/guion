//! The file operations of `Op::Frames` (artifact format 113): CSV into columns with options (from a
//! path and in chunks), Parquet row groups and a byte-stream file writer. The pure operations of
//! the same instruction run in `guion_vm_core::frames_host`, shared with the browser VM.

use super::*;
use guion_model::FramesFunction;
use guion_vm_core::csv_table::{self, ColumnsReader, CsvError, Meter as CsvMeter};
use guion_vm_core::frames_host::{columns_overhead, csv_error_value, csv_options};
use std::io::BufReader;

/// A file the CSV reader can also read at any offset from several threads: the sequential source
/// reads through it and counts what it has taken.
struct SharedFile {
    file: Arc<std::fs::File>,
    taken: Arc<std::sync::atomic::AtomicU64>,
    size: u64,
}

struct SharedFileReader {
    shared: Arc<SharedFile>,
}

impl std::io::Read for SharedFileReader {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        let at = self.shared.taken.load(std::sync::atomic::Ordering::Relaxed);
        let count = read_file_at(&self.shared.file, at, buffer)?;
        self.shared
            .taken
            .fetch_add(count as u64, std::sync::atomic::Ordering::Relaxed);
        Ok(count)
    }
}

impl csv_table::InputFile for SharedFile {
    fn size(&self) -> u64 {
        self.size
    }
    fn position(&self) -> u64 {
        self.taken.load(std::sync::atomic::Ordering::Relaxed)
    }
    fn read_at(&self, offset: u64, buffer: &mut [u8]) -> std::io::Result<usize> {
        read_file_at(&self.file, offset, buffer)
    }
}

#[cfg(unix)]
fn read_file_at(file: &std::fs::File, offset: u64, buffer: &mut [u8]) -> std::io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buffer, offset)
}

#[cfg(windows)]
fn read_file_at(file: &std::fs::File, offset: u64, buffer: &mut [u8]) -> std::io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buffer, offset)
}

#[cfg(not(any(unix, windows)))]
fn read_file_at(_: &std::fs::File, _: u64, _: &mut [u8]) -> std::io::Result<usize> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// The file a CSV read goes through, when it streams (UTF-8 that must be valid).
type CsvFile = Option<Arc<dyn csv_table::InputFile>>;

/// How the bytes of a CSV file reach the reader.
fn csv_source(
    path: &std::path::Path,
    options: &csv_table::Options,
    max_file_bytes: usize,
) -> Result<(stdlib_data::ColumnsSource, CsvFile), Result<std::io::Error, CsvError>> {
    let streaming = csv_table::is_utf8(&options.encoding)
        && options.encoding_errors == csv_table::EncodingErrors::Strict;
    let file = std::fs::File::open(path).map_err(Ok)?;
    if streaming {
        let size = file.metadata().map_err(Ok)?.len();
        let shared = Arc::new(SharedFile {
            file: Arc::new(file),
            taken: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            size,
        });
        let source = BufReader::with_capacity(
            64 * 1024,
            SharedFileReader {
                shared: Arc::clone(&shared),
            },
        );
        return Ok((Box::new(source), Some(shared)));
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
    Ok((Box::new(std::io::Cursor::new(decoded)), None))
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
            FramesFunction::SqliteQueryColumns | FramesFunction::SqliteInsertColumns => {
                Some(self.sqlite_columns(function, &operands, budget, span)?)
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
            FramesFunction::FileCreatePiece => {
                let Value::Text(path) = &operands[0] else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "the path must be Text",
                        span,
                    ));
                };
                match host_piece_destination(&self.policy, path, span) {
                    Err(error) => Some(file_error_result(error)),
                    Ok(destination) => {
                        charge_allocation(
                            budget.as_ref(),
                            stdlib_data::FILE_WRITER_BUFFER_BYTES,
                            span,
                        )?;
                        let effect = self.begin_effect(EffectKind::FileWrite, path.as_ref());
                        match self.readers.create_piece(&destination) {
                            Ok(handle) => {
                                self.finish_effect(effect, EffectOutcome::Returned);
                                let (owner, id) = handle.parts();
                                Some(Value::ResultOk(Box::new(Value::NativeResource(
                                    Shared::new(NativeResourceValue::new("FileWriter", owner, id)),
                                ))))
                            }
                            Err(error) => {
                                self.finish_effect(effect, EffectOutcome::ReturnedError);
                                Some(file_error_result(RuntimeError::new(
                                    writer_error_code(error.kind),
                                    format!("cannot create `{path}`: {}", error.message),
                                    span,
                                )))
                            }
                        }
                    }
                }
            }
            FramesFunction::FileFinishPiece => {
                let (writer, Value::Bool(keep)) = (&operands[0], &operands[1]) else {
                    return Err(RuntimeError::new(
                        "R_TYPE_INVALID",
                        "file_finish_piece requires a FileWriter and a Bool",
                        span,
                    ));
                };
                let handle = runtime_writer_handle(writer, span)?;
                let effect = self.begin_effect(EffectKind::FileWrite, "piece file");
                match self.readers.finish_piece(handle, *keep) {
                    Ok(()) => {
                        self.finish_effect(effect, EffectOutcome::Returned);
                        Some(Value::ResultOk(Box::new(Value::Unit)))
                    }
                    Err(error) => {
                        self.finish_effect(effect, EffectOutcome::ReturnedError);
                        Some(file_error_result(RuntimeError::new(
                            writer_error_code(error.kind),
                            error.message,
                            span,
                        )))
                    }
                }
            }
            FramesFunction::PickleTextsRange => self.pickle_range(&operands, budget, span)?,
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

    /// `pickle_texts_range`: the texts of the pickled object array that is the `length` bytes at `start` of a file. The path, the
    /// grant and the file checks are those of a ranged read; the bytes are held here (not as a `Bytes` value, whose limit is 64
    /// MiB) and charged to the allocation limit, with what the pickle machine and the texts then hold.
    fn pickle_range(
        &mut self,
        operands: &[Value],
        budget: &Arc<Budget>,
        span: Span,
    ) -> Result<Option<Value>, RuntimeError> {
        use std::io::{Read, Seek, SeekFrom};
        let (Value::Text(path), Value::Int(start), Value::Int(length)) =
            (&operands[0], &operands[1], &operands[2])
        else {
            return Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "pickle_texts_range requires a path, a start and a length",
                span,
            ));
        };
        let refuse = |code: &str, message: String| {
            Ok(Some(Value::ResultErr(Box::new(
                guion_vm_core::entropy_error_value(code, message),
            ))))
        };
        let (Some(start), Some(length)) = (
            start.to_i64().and_then(|value| u64::try_from(value).ok()),
            length
                .to_i64()
                .and_then(|value| usize::try_from(value).ok()),
        ) else {
            return refuse(
                "E_PICKLE_SHAPE",
                "the range is not whole non-negative numbers".to_owned(),
            );
        };
        let resolved = match host_file_path(&self.policy, path, false, span) {
            Ok(path) => path,
            Err(error) => return Ok(Some(file_error_result(error))),
        };
        let effect = self.begin_effect(EffectKind::FileRead, path.as_ref());
        let read = (|| -> Result<Vec<u8>, RuntimeError> {
            let mut file = std::fs::File::open(&resolved)
                .map_err(|error| fs_ops::file_error(&error, "R_FILE_READ", "open", path, span))?;
            let size = file.metadata().map_err(|error| {
                fs_ops::file_error(&error, "R_FILE_READ", "inspect", path, span)
            })?;
            if !size.is_file() {
                return Err(RuntimeError::new(
                    "R_FILE_READ",
                    format!("cannot read `{path}`: it is not a regular file"),
                    span,
                ));
            }
            if start > size.len() || (length as u64) > size.len() - start {
                return Err(RuntimeError::new(
                    "R_FILE_READ",
                    format!("the range of {length} bytes at {start} lies outside `{path}`"),
                    span,
                ));
            }
            // The whole range is held (and charged) before it is read, so a claim past the budget never allocates.
            if !budget.allocate(length) {
                return Err(guion_vm_core::allocation_limit_error(budget, length, span));
            }
            file.seek(SeekFrom::Start(start)).map_err(|error| {
                fs_ops::file_error(&error, "R_FILE_READ", "seek in", path, span)
            })?;
            let mut data = Vec::with_capacity(length);
            let got = file.take(length as u64).read_to_end(&mut data);
            match got {
                Ok(count) if count == length => Ok(data),
                Ok(_) => {
                    budget.refund_allocation(length);
                    Err(RuntimeError::new(
                        "R_FILE_READ",
                        format!("`{path}` ends inside the range"),
                        span,
                    ))
                }
                Err(error) => {
                    budget.refund_allocation(length);
                    Err(fs_ops::file_error(
                        &error,
                        "R_FILE_READ",
                        "read",
                        path,
                        span,
                    ))
                }
            }
        })();
        match read {
            Err(error) if error.code == "R_FILE_READ" => {
                self.finish_effect(effect, EffectOutcome::ReturnedError);
                Ok(Some(file_error_result(error)))
            }
            Err(error) => {
                self.finish_effect(effect, EffectOutcome::ReturnedError);
                Err(error)
            }
            Ok(data) => {
                let made = guion_vm_core::pickle_texts_in(&data, budget, span);
                budget.refund_allocation(data.len());
                self.finish_effect(effect, EffectOutcome::Returned);
                made.map(Some)
            }
        }
    }

    /// `sqlite_query_columns` and `sqlite_insert_columns`: a query as typed arrays, and rows
    /// inserted from typed arrays, through the same transactions and limits as `sqlite_query`
    /// and `sqlite_execute`.
    fn sqlite_columns(
        &mut self,
        function: FramesFunction,
        operands: &[Value],
        budget: &Arc<Budget>,
        span: Span,
    ) -> Result<Value, RuntimeError> {
        let (owner, id) = runtime_service_resource(&operands[0], "Transaction", span)?;
        let transaction = stdlib_services::TransactionHandle::from_parts(owner, id);
        let Value::Text(text) = &operands[1] else {
            return Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "the SQL must be Text",
                span,
            ));
        };
        if function == FramesFunction::SqliteQueryColumns {
            let values = runtime_sql_values(&operands[2], span)?;
            let result = self
                .databases
                .query_columns(transaction, text, &values, self.policy.max_collection_items)
                .and_then(|columns| {
                    let values = columns
                        .into_iter()
                        .map(sql_column_value)
                        .collect::<Vec<_>>();
                    let bytes = values
                        .iter()
                        .map(cloned_value_allocation)
                        .fold(0usize, usize::saturating_add);
                    charge_allocation(budget.as_ref(), bytes, span).map_err(|error| {
                        stdlib_services::ServiceError::new(error.code.as_str(), error.message)
                    })?;
                    Ok(Value::from_list_items(values))
                });
            return Ok(service_result_value(result));
        }
        let (Value::Int(per_statement), Value::List(entries)) = (&operands[3], &operands[2]) else {
            return Err(RuntimeError::new(
                "R_TYPE_INVALID",
                "sqlite_insert_columns requires a List[SqlColumn] and an Int",
                span,
            ));
        };
        let invalid = || {
            RuntimeError::new(
                "R_TYPE_INVALID",
                "sqlite_insert_columns requires a List[SqlColumn]",
                span,
            )
        };
        let mut args = Vec::with_capacity(entries.len());
        for entry in entries.iter() {
            args.push(parquet_column_args(entry, 0).ok_or_else(invalid)?);
        }
        let mut columns = Vec::with_capacity(args.len());
        let mut rows = 0usize;
        for (position, column) in args.iter().enumerate() {
            let (
                guion_model::ArrayData::I64(ints),
                guion_model::ArrayData::F64(floats),
                guion_model::ArrayData::Bool(flags),
                guion_model::ArrayData::I64(codes),
                guion_model::ArrayData::Bool(valid),
            ) = (
                &column.ints.data,
                &column.floats.data,
                &column.flags.data,
                &column.codes.data,
                &column.valid.data,
            )
            else {
                return Err(invalid());
            };
            if position == 0 {
                rows = valid.len();
            }
            let kind = column.kind.as_ref();
            let length_ok = valid.len() == rows
                && match kind {
                    "i64" => ints.len() == rows,
                    "f64" => floats.len() == rows,
                    "bool" => flags.len() == rows,
                    "text" => {
                        codes.len() == rows
                            && codes.iter().zip(valid.iter()).all(|(code, present)| {
                                !*present
                                    || (*code >= 0 && (*code as usize) < column.dictionary.len())
                            })
                    }
                    _ => false,
                };
            if !length_ok {
                return Ok(service_result_value(Err(
                    stdlib_services::ServiceError::new(
                        "E_SQLITE_COLUMNS",
                        format!(
                            "column `{}` is not an `i64`, `f64`, `bool` or `text` column of {rows} rows",
                            column.name
                        ),
                    ),
                )));
            }
            columns.push(stdlib_services::SqlInsertColumn {
                kind,
                ints,
                floats,
                flags,
                codes,
                dictionary: column.dictionary.iter().map(|text| text.as_ref()).collect(),
                valid,
            });
        }
        let per_statement = per_statement.to_usize().unwrap_or(1).max(1);
        let result = self
            .databases
            .insert_columns(transaction, text, &columns, rows, per_statement)
            .map(|inserted| Value::Int(BigInt::from_i64(inserted)));
        Ok(service_result_value(result))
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
        let file_length = std::fs::metadata(&resolved).map_or(0, |metadata| metadata.len());
        let (source, input_file) = match csv_source(&resolved, &options, self.policy.max_file_bytes)
        {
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
                    match input_file {
                        Some(file) => reader.use_input_file(file),
                        None => reader.expect_input(file_length),
                    }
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
                        guion_model::Shared::new(NativeResourceValue::new("FileReader", owner, id)),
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
            Err(failure) => {
                match parquet_outcome(failure, path.as_ref(), budget.as_ref(), span, true) {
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
                }
            }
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

/// One `SqlColumn` record: the eight fields of a `CsvColumn`, from a query's column.
fn sql_column_value(column: stdlib_services::SqlColumnData) -> Value {
    use guion_model::{ArrayData, ArrayValue};
    static NAME: std::sync::OnceLock<guion_model::RecordName> = std::sync::OnceLock::new();
    let name = NAME
        .get_or_init(|| guion_model::RecordName::immortal("SqlColumn"))
        .clone();
    let array = |data: ArrayData| Value::Array(Shared::new(ArrayValue::vector(data)));
    Value::Record(
        name,
        Shared::new(vec![
            Value::Text(column.name.into()),
            Value::Text(column.kind.into()),
            array(ArrayData::I64(column.ints)),
            array(ArrayData::F64(column.floats)),
            array(ArrayData::Bool(Vec::new())),
            array(ArrayData::I64(column.codes)),
            Value::from_list_items(
                column
                    .dictionary
                    .into_iter()
                    .map(|text| Value::Text(text.into()))
                    .collect(),
            ),
            array(ArrayData::Bool(column.valid)),
        ]),
    )
}
