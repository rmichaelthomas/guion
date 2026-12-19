//! The in-memory forms of `std:zip` (`Op::Archive`): they read and write Bytes and touch no host,
//! so the browser VM runs them to the same bytes as the native runtime. The file forms live in
//! the runtime and share the helpers here.

use super::{Entry, Kind, ZipError};
use crate::compress::{effective_limit, failure, safe_relative, CompressFailure};
use guion_model::{ArchiveFunction, Shared, Value};
use std::io::{Cursor, Read, Seek};

fn text(value: impl AsRef<str>) -> Value {
    Value::Text(value.as_ref().into())
}

pub fn password_bytes(password: &str) -> Option<&[u8]> {
    if password.is_empty() {
        None
    } else {
        Some(password.as_bytes())
    }
}

/// The ten fields `zip_list` reports for each entry, in order. The list ends with one more item,
/// the archive comment, which `zip_comment` reads.
pub fn describe(entry: &Entry, out: &mut Vec<Value>) {
    out.push(text(&entry.name));
    out.push(text(entry.size.to_string()));
    out.push(text(entry.compressed_size.to_string()));
    out.push(text(super::method_name(entry.method)));
    out.push(text(entry.crc.to_string()));
    out.push(text(entry.modified.to_string()));
    out.push(text(entry.mode.to_string()));
    out.push(text(match entry.kind {
        Kind::File => "file",
        Kind::Directory => "directory",
        Kind::Symlink => "symlink",
    }));
    out.push(text(if entry.encrypted { "1" } else { "0" }));
    out.push(text(&entry.comment));
}

pub fn find<'a>(entries: &'a [Entry], name: &str) -> Result<&'a Entry, CompressFailure> {
    entries
        .iter()
        .rev()
        .find(|entry| entry.name == name)
        .ok_or_else(|| {
            failure(
                "E_ZIP_NOT_FOUND",
                format!("the archive has no entry named `{name}`"),
            )
        })
}

pub fn read_into_vec<R: Read + Seek>(
    reader: &mut R,
    entry: &Entry,
    password: Option<&[u8]>,
    limit: u64,
) -> Result<Vec<u8>, ZipError> {
    if entry.kind == Kind::Directory {
        return Err(failure(
            "E_ZIP_FORMAT",
            format!("`{}` is a directory, not a file", entry.name),
        )
        .into());
    }
    let mut out = Vec::new();
    super::read_entry(reader, entry, password, limit, &mut out)?;
    Ok(out)
}

/// Runs one `Op::Archive` function. Failures come back as `Err((code, message))` for the caller
/// to wrap in a `StdError`.
pub fn run_archive(
    function: ArchiveFunction,
    operands: Vec<Value>,
    max_collection_items: usize,
    decompress_ceiling: u64,
) -> Result<Value, CompressFailure> {
    let bad = |what: &str| {
        failure(
            "R_TYPE_INVALID",
            format!("{what} has the wrong operand types"),
        )
    };
    let mut operands = operands.into_iter();
    match function {
        ArchiveFunction::ZipListBytes => {
            let (Some(Value::Bytes(data)), Some(Value::Text(password))) =
                (operands.next(), operands.next())
            else {
                return Err(bad("zip_list_bytes"));
            };
            let _ = password;
            let mut reader = Cursor::new(data.as_slice());
            let entries =
                super::read_directory(&mut reader, max_collection_items).map_err(engine_failure)?;
            let comment = super::read_comment(&mut reader).map_err(engine_failure)?;
            let mut out = Vec::with_capacity(entries.len() * 10 + 1);
            for entry in &entries {
                describe(entry, &mut out);
            }
            out.push(text(comment));
            Ok(Value::from_list_items(out))
        }
        ArchiveFunction::ZipReadEntryBytes => {
            let (
                Some(Value::Bytes(data)),
                Some(Value::Text(name)),
                Some(Value::Int(asked)),
                Some(Value::Text(password)),
            ) = (
                operands.next(),
                operands.next(),
                operands.next(),
                operands.next(),
            )
            else {
                return Err(bad("zip_read_entry_bytes"));
            };
            let limit = effective_limit(&asked, decompress_ceiling)?;
            let mut reader = Cursor::new(data.as_slice());
            let entries =
                super::read_directory(&mut reader, max_collection_items).map_err(engine_failure)?;
            let entry = find(&entries, name.as_ref())?;
            let bytes = read_into_vec(&mut reader, entry, password_bytes(password.as_ref()), limit)
                .map_err(engine_failure)?;
            Ok(Value::Bytes(Shared::new(bytes)))
        }
        ArchiveFunction::ZipPack | ArchiveFunction::ZipPackMethod => {
            let named = function == ArchiveFunction::ZipPackMethod;
            let (
                Some(Value::List(names)),
                Some(Value::List(datas)),
                Some(Value::List(modes)),
                Some(Value::List(times)),
                Some(Value::List(comments)),
            ) = (
                operands.next(),
                operands.next(),
                operands.next(),
                operands.next(),
                operands.next(),
            )
            else {
                return Err(bad("zip_pack"));
            };
            let method_name = if named {
                match operands.next() {
                    Some(Value::Text(method)) => method.as_ref().to_owned(),
                    _ => return Err(bad("zip_pack_method")),
                }
            } else {
                "deflate".to_owned()
            };
            let (Some(Value::Int(level)), Some(Value::Text(archive_comment))) =
                (operands.next(), operands.next())
            else {
                return Err(bad("zip_pack"));
            };
            let method = super::Method::from_name(&method_name).ok_or_else(|| {
                failure(
                    "E_COMPRESS_ARGUMENT",
                    format!("the zip method must be \"deflate\", \"bzip2\" or \"lzma\", not `{method_name}`"),
                )
            })?;
            if names.len() != datas.len()
                || names.len() != modes.len()
                || names.len() != times.len()
                || names.len() != comments.len()
            {
                return Err(failure(
                    "E_ZIP_FORMAT",
                    "the entry lists must all have the same length",
                ));
            }
            let level = super::check_method_level(method, level.to_i64().unwrap_or(i64::MAX))?;
            let mut writer = super::Writer::new(Cursor::new(Vec::new()));
            writer.method = method;
            writer.archive_comment = archive_comment.as_ref().to_owned();
            for index in 0..names.len() {
                let (
                    Value::Text(name),
                    Value::Bytes(data),
                    Value::Int(mode),
                    Value::Int(time),
                    Value::Text(comment),
                ) = (
                    &names[index],
                    &datas[index],
                    &modes[index],
                    &times[index],
                    &comments[index],
                )
                else {
                    return Err(bad("zip_pack"));
                };
                writer.comment_next(comment.as_ref());
                let parts = safe_relative(name.as_ref(), "entry", "E_ZIP_PATH")?;
                if parts.is_empty() {
                    return Err(failure("E_ZIP_PATH", "an entry name is empty"));
                }
                let directory = name.as_ref().ends_with('/');
                let mut entry_name = parts.join("/");
                if directory {
                    entry_name.push('/');
                }
                // Bit 16 of the mode asks for this entry to be stored, not compressed.
                let stored_entry = mode.to_i64().unwrap_or(0) & STORED_FLAG != 0;
                let mode = match mode.to_i64().unwrap_or(0) & !STORED_FLAG {
                    0 => {
                        if directory {
                            0o755
                        } else {
                            0o644
                        }
                    }
                    other => (other & 0o7777) as u32,
                };
                let modified = match time.to_i64().unwrap_or(0) {
                    0 => 315_532_800,
                    other => other,
                };
                let (entry_method, entry_level) = if stored_entry {
                    (super::Method::Deflate, 0)
                } else {
                    (method, level)
                };
                let archive_method = writer.method;
                writer.method = entry_method;
                writer.plain_next = stored_entry;
                let added = writer.add(
                    &entry_name,
                    if directory {
                        Kind::Directory
                    } else {
                        Kind::File
                    },
                    mode,
                    modified,
                    data.len() as u64,
                    &mut data.as_slice(),
                    entry_level,
                );
                writer.method = archive_method;
                added.map_err(engine_failure)?;
            }
            let bytes = writer.finish().map_err(engine_failure)?.into_inner();
            Ok(Value::Bytes(Shared::new(bytes)))
        }
        ArchiveFunction::ZipSafePath => {
            let Some(Value::Text(name)) = operands.next() else {
                return Err(bad("zip_safe_path"));
            };
            let parts = safe_relative(name.as_ref(), "entry", "E_ZIP_PATH")?;
            Ok(text(parts.join("/")))
        }
    }
}

/// The bit of an entry's mode that `zip_pack_stored` sets to store the entry uncompressed.
const STORED_FLAG: i64 = 1 << 16;

pub fn engine_failure(error: ZipError) -> CompressFailure {
    match error {
        ZipError::Failure(found) => found,
        ZipError::Read(error) | ZipError::Write(error) => failure(
            "E_ZIP_FORMAT",
            format!("the archive could not be handled: {error}"),
        ),
    }
}
