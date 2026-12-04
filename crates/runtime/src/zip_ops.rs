//! `std:zip` over files (the `Fs` zip functions) and over bytes (`Op::Archive`).

use super::{host_file_path, HostPolicy, RuntimeError, Span, Value};
use crate::compress::{join_destination, safe_link_target, safe_relative};
use crate::fs_ops::{self, file_error};
use crate::zip::{self, Entry, Kind, ZipError};
use guion_model::{ArchiveFunction, BigInt, FsFunction, Shared};
use guion_vm_core::compress::{effective_limit, failure, limit_failure, CompressFailure, CHUNK};
use std::fs;
use std::io::{self, BufReader, BufWriter, Cursor, Read, Seek, Write};
use std::path::Path;

fn failure_error(failure: CompressFailure, span: Span) -> RuntimeError {
    RuntimeError::new(failure.code, failure.message, span)
}

fn int(value: u64) -> Value {
    Value::Int(BigInt::from_i64(i64::try_from(value).unwrap_or(i64::MAX)))
}

fn text(value: impl AsRef<str>) -> Value {
    Value::Text(value.as_ref().into())
}

fn ok(value: Value) -> Value {
    Value::ResultOk(Box::new(value))
}

/// Turns an engine error into a runtime error; `path` names the archive for host failures.
fn zip_error(error: ZipError, path: &str, span: Span) -> RuntimeError {
    match error {
        ZipError::Failure(found) => failure_error(found, span),
        ZipError::Read(error) => file_error(&error, "R_FILE_READ", "read", path, span),
        ZipError::Write(error) => file_error(&error, "R_FILE_WRITE", "write", path, span),
    }
}

fn password_bytes(password: &str) -> Option<&[u8]> {
    if password.is_empty() {
        None
    } else {
        Some(password.as_bytes())
    }
}

/// The ten fields `zip_list` reports for each entry, in order. The list ends with one more item,
/// the archive comment, which `zip_comment` reads.
fn describe(entry: &Entry, out: &mut Vec<Value>) {
    out.push(text(&entry.name));
    out.push(text(entry.size.to_string()));
    out.push(text(entry.compressed_size.to_string()));
    out.push(text(zip::method_name(entry.method)));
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

fn find<'a>(entries: &'a [Entry], name: &str) -> Result<&'a Entry, CompressFailure> {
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

fn read_into_vec<R: Read + Seek>(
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
    zip::read_entry(reader, entry, password, limit, &mut out)?;
    Ok(out)
}

fn parse_int_operand(value: &str, what: &str, span: Span) -> Result<BigInt, RuntimeError> {
    BigInt::parse(value).map_err(|_| {
        RuntimeError::new("R_TYPE_INVALID", format!("the {what} must be an Int"), span)
    })
}

fn open_archive(
    policy: &HostPolicy,
    path: &str,
    span: Span,
) -> Result<BufReader<fs::File>, RuntimeError> {
    let resolved = host_file_path(policy, path, false, span)?;
    let file = fs::File::open(&resolved)
        .map_err(|error| file_error(&error, "R_FILE_READ", "open", path, span))?;
    if !file
        .metadata()
        .map_err(|error| file_error(&error, "R_FILE_READ", "inspect", path, span))?
        .is_file()
    {
        return Err(RuntimeError::new(
            "R_FILE_READ",
            format!("cannot read `{path}`: it is not a regular file"),
            span,
        ));
    }
    Ok(BufReader::with_capacity(CHUNK, file))
}

fn collection_limit(error: ZipError, path: &str, span: Span) -> RuntimeError {
    match error {
        ZipError::Failure(found) if found.code == "R_COLLECTION_LIMIT" => {
            RuntimeError::new("R_COLLECTION_LIMIT", found.message, span)
        }
        other => zip_error(other, path, span),
    }
}

pub(crate) fn run(
    policy: &HostPolicy,
    function: FsFunction,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    match function {
        FsFunction::ZipList => {
            let archive = operands[0].as_str();
            let mut reader = open_archive(policy, archive, span)?;
            let entries = zip::read_directory(&mut reader, policy.max_collection_items)
                .map_err(|error| collection_limit(error, archive, span))?;
            let comment =
                zip::read_comment(&mut reader).map_err(|error| zip_error(error, archive, span))?;
            let mut out = Vec::with_capacity(entries.len() * 10 + 1);
            for entry in &entries {
                describe(entry, &mut out);
            }
            out.push(text(comment));
            Ok(ok(Value::from_list_items(out)))
        }
        FsFunction::ZipReadEntry => {
            let (archive, name) = (operands[0].as_str(), operands[1].as_str());
            let asked = parse_int_operand(&operands[2], "max_output", span)?;
            let limit = effective_limit(&asked, policy.decompress_limit_bytes as u64)
                .map_err(|found| failure_error(found, span))?;
            let mut reader = open_archive(policy, archive, span)?;
            let entries = zip::read_directory(&mut reader, policy.max_collection_items)
                .map_err(|error| collection_limit(error, archive, span))?;
            let entry = find(&entries, name).map_err(|found| failure_error(found, span))?;
            let data = read_into_vec(&mut reader, entry, password_bytes(&operands[3]), limit)
                .map_err(|error| zip_error(error, archive, span))?;
            Ok(ok(Value::Bytes(Shared::new(data))))
        }
        FsFunction::ZipExtract => extract(policy, operands, span),
        FsFunction::ZipWrite => write_directory(policy, operands, span),
        _ => unreachable!("not a zip function"),
    }
}

fn extract(policy: &HostPolicy, operands: &[String], span: Span) -> Result<Value, RuntimeError> {
    let (archive, destination) = (operands[0].as_str(), operands[1].as_str());
    let password = password_bytes(&operands[2]);
    let mut reader = open_archive(policy, archive, span)?;
    let entries = zip::read_directory(&mut reader, policy.max_collection_items)
        .map_err(|error| collection_limit(error, archive, span))?;
    host_file_path(policy, destination, true, span)?;
    // Every name and link target is checked before anything is written, so a hostile archive
    // leaves nothing behind.
    let mut planned = Vec::with_capacity(entries.len());
    let mut declared = 0u64;
    let mut links: Vec<Vec<String>> = Vec::new();
    for entry in &entries {
        let parts = safe_relative(&entry.name, "entry", "E_ZIP_PATH")
            .map_err(|found| failure_error(found, span))?;
        // An entry below an earlier link entry would be written through that link, wherever
        // it points, so the archive is refused whole.
        if links
            .iter()
            .any(|link| parts.len() > link.len() && parts.starts_with(link))
        {
            return Err(failure_error(
                failure(
                    "E_ZIP_PATH",
                    format!(
                        "entry `{}` lies below a symbolic link in the archive",
                        entry.name
                    ),
                ),
                span,
            ));
        }
        if entry.kind == Kind::Symlink {
            let target = read_into_vec(&mut reader, entry, password, 4096)
                .map_err(|error| zip_error(error, archive, span))?;
            let target = String::from_utf8(target).map_err(|_| {
                failure_error(
                    failure(
                        "E_ZIP_PATH",
                        format!("the target of link `{}` is not valid UTF-8", entry.name),
                    ),
                    span,
                )
            })?;
            safe_link_target(&target, &entry.name, "E_ZIP_PATH")
                .map_err(|found| failure_error(found, span))?;
            links.push(parts.clone());
        }
        declared = declared.saturating_add(entry.size);
        planned.push(parts);
    }
    let ceiling = policy.decompress_limit_bytes as u64;
    if declared > ceiling {
        return Err(failure_error(limit_failure(ceiling), span));
    }
    fs_ops::make_dir_all(policy, destination.trim_end_matches('/'), span)?;
    let mut written_total = 0u64;
    let mut count = 0usize;
    for (entry, parts) in entries.iter().zip(planned) {
        if parts.is_empty() {
            continue;
        }
        count += 1;
        let target_string = join_destination(destination, &parts);
        if parts.len() > 1 {
            let parent = join_destination(destination, &parts[..parts.len() - 1]);
            fs_ops::make_dir_all(policy, &parent, span)?;
        }
        match entry.kind {
            Kind::Directory => {
                fs_ops::make_dir_all(policy, &target_string, span)?;
            }
            Kind::File => {
                let resolved = host_file_path(policy, &target_string, true, span)?;
                let file = fs::File::create(&resolved).map_err(|error| {
                    file_error(&error, "R_FILE_WRITE", "create", &target_string, span)
                })?;
                let mut sink = BufWriter::with_capacity(CHUNK, file);
                let remaining = ceiling - written_total;
                let produced = zip::read_entry(&mut reader, entry, password, remaining, &mut sink)
                    .map_err(|error| match error {
                        ZipError::Write(error) => {
                            file_error(&error, "R_FILE_WRITE", "extract", &target_string, span)
                        }
                        other => zip_error(other, archive, span),
                    })?;
                sink.flush().map_err(|error| {
                    file_error(&error, "R_FILE_WRITE", "extract", &target_string, span)
                })?;
                written_total += produced;
                #[cfg(unix)]
                if entry.mode & 0o111 != 0 {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = fs::set_permissions(&resolved, fs::Permissions::from_mode(0o755));
                }
            }
            Kind::Symlink => {
                let target = read_into_vec(&mut reader, entry, password, 4096)
                    .map_err(|error| zip_error(error, archive, span))?;
                let target = String::from_utf8(target).map_err(|_| {
                    failure_error(
                        failure(
                            "E_ZIP_PATH",
                            format!("the target of link `{}` is not valid UTF-8", entry.name),
                        ),
                        span,
                    )
                })?;
                safe_link_target(&target, &entry.name, "E_ZIP_PATH")
                    .map_err(|found| failure_error(found, span))?;
                let resolved = host_file_path(policy, &target_string, true, span)?;
                if let Ok(existing) = fs::symlink_metadata(&resolved) {
                    if existing.is_dir() {
                        return Err(RuntimeError::new(
                            "R_FILE_WRITE",
                            format!(
                                "cannot create link `{}`: a directory is in the way",
                                entry.name
                            ),
                            span,
                        ));
                    }
                    let _ = fs::remove_file(&resolved);
                }
                #[cfg(unix)]
                std::os::unix::fs::symlink(&target, &resolved).map_err(|error| {
                    file_error(&error, "R_FILE_WRITE", "link", &target_string, span)
                })?;
                #[cfg(not(unix))]
                return Err(failure_error(
                    failure(
                        "E_ZIP_UNSUPPORTED",
                        "symbolic links in archives are only extracted on Unix hosts",
                    ),
                    span,
                ));
            }
        }
    }
    Ok(ok(int(count as u64)))
}

/// Walks `directory` in sorted order, adding entries named relative to it with fixed metadata
/// (the 1980 DOS epoch, mode 0644 or 0755), so the same tree gives the same archive.
fn add_tree<W: Write + Seek>(
    writer: &mut zip::Writer<W>,
    root: &Path,
    relative: &Path,
    level: u32,
    max_entries: usize,
) -> Result<(), CompressFailure> {
    let directory = root.join(relative);
    let mut names = Vec::new();
    for entry in fs::read_dir(&directory).map_err(|error| {
        failure(
            "R_FILE_READ",
            format!("cannot list `{}`: {error}", directory.display()),
        )
    })? {
        let entry = entry.map_err(|error| failure("R_FILE_READ", error.to_string()))?;
        names.push(entry.file_name());
    }
    names.sort();
    for name in names {
        let child = relative.join(&name);
        let full = root.join(&child);
        let shown = child.to_string_lossy().into_owned();
        let Some(entry_name) = child.to_str() else {
            return Err(failure(
                "E_ZIP_PATH",
                format!("`{shown}` is not a valid UTF-8 name and cannot be archived"),
            ));
        };
        let metadata = fs::symlink_metadata(&full).map_err(|error| {
            failure("R_FILE_READ", format!("cannot inspect `{shown}`: {error}"))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(failure(
                "E_ZIP_PATH",
                format!("`{shown}` is a symbolic link; zip_write does not archive links"),
            ));
        }
        if writer.len() >= max_entries {
            return Err(failure(
                "E_ZIP_LIMIT",
                format!("the directory holds more than {max_entries} entries"),
            ));
        }
        let failed = |error: ZipError| match error {
            ZipError::Failure(found) => found,
            ZipError::Read(error) | ZipError::Write(error) => {
                failure("R_FILE_WRITE", format!("cannot write `{shown}`: {error}"))
            }
        };
        let epoch = 315_532_800;
        if metadata.is_dir() {
            writer
                .add(
                    &format!("{entry_name}/"),
                    Kind::Directory,
                    0o755,
                    epoch,
                    0,
                    &mut io::empty(),
                    level,
                )
                .map_err(failed)?;
            add_tree(writer, root, &child, level, max_entries)?;
        } else if metadata.is_file() {
            #[cfg(unix)]
            let mode = {
                use std::os::unix::fs::PermissionsExt;
                if metadata.permissions().mode() & 0o111 != 0 {
                    0o755
                } else {
                    0o644
                }
            };
            #[cfg(not(unix))]
            let mode = 0o644;
            let file = fs::File::open(&full).map_err(|error| {
                failure("R_FILE_READ", format!("cannot open `{shown}`: {error}"))
            })?;
            writer
                .add(
                    entry_name,
                    Kind::File,
                    mode,
                    epoch,
                    metadata.len(),
                    &mut BufReader::with_capacity(CHUNK, file),
                    level,
                )
                .map_err(failed)?;
        } else {
            return Err(failure(
                "E_ZIP_UNSUPPORTED",
                format!("`{shown}` is neither a regular file nor a directory"),
            ));
        }
    }
    Ok(())
}

fn write_directory(
    policy: &HostPolicy,
    operands: &[String],
    span: Span,
) -> Result<Value, RuntimeError> {
    let (directory, archive) = (operands[0].as_str(), operands[1].as_str());
    let level = parse_int_operand(&operands[2], "zip level", span)?
        .to_i64()
        .unwrap_or(i64::MAX);
    let level =
        guion_vm_core::deflate::check_level(level).map_err(|found| failure_error(found, span))?;
    let archive_comment = operands[3].as_str();
    let root = host_file_path(policy, directory, false, span)?;
    if !root.is_dir() {
        return Err(RuntimeError::new(
            "R_FILE_READ",
            format!("cannot archive `{directory}`: it is not a directory"),
            span,
        ));
    }
    let archive_path = host_file_path(policy, archive, true, span)?;
    if archive_path.starts_with(&root) {
        return Err(failure_error(
            failure(
                "E_ZIP_PATH",
                format!(
                    "`{archive}` would be written inside the directory `{directory}` it archives"
                ),
            ),
            span,
        ));
    }
    let part = crate::compress::PartFile::new(&archive_path);
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(part.path())
        .map_err(|error| {
            file_error(
                &error,
                "R_FILE_WRITE",
                "create a file next to",
                archive,
                span,
            )
        })?;
    let mut writer = zip::Writer::new(file);
    writer.archive_comment = archive_comment.to_owned();
    add_tree(
        &mut writer,
        &root,
        Path::new(""),
        level,
        policy.max_collection_items,
    )
    .map_err(|found| failure_error(found, span))?;
    let count = writer.len();
    let mut file = writer
        .finish()
        .map_err(|error| zip_error(error, archive, span))?;
    file.flush()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", archive, span))?;
    drop(file);
    part.commit()
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "write", archive, span))?;
    Ok(ok(int(count as u64)))
}

// ---------------------------------------------------------------------------------------------
// in-memory forms

/// Runs one `Op::Archive` function. Failures come back as `Err((code, message))` for the caller
/// to wrap in a `StdError`.
pub(crate) fn run_archive(
    function: ArchiveFunction,
    operands: Vec<Value>,
    policy: &HostPolicy,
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
            let entries = zip::read_directory(&mut reader, policy.max_collection_items)
                .map_err(engine_failure)?;
            let comment = zip::read_comment(&mut reader).map_err(engine_failure)?;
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
            let limit = effective_limit(&asked, policy.decompress_limit_bytes as u64)?;
            let mut reader = Cursor::new(data.as_slice());
            let entries = zip::read_directory(&mut reader, policy.max_collection_items)
                .map_err(engine_failure)?;
            let entry = find(&entries, name.as_ref())?;
            let bytes = read_into_vec(&mut reader, entry, password_bytes(password.as_ref()), limit)
                .map_err(engine_failure)?;
            Ok(Value::Bytes(Shared::new(bytes)))
        }
        ArchiveFunction::ZipPack => {
            let (
                Some(Value::List(names)),
                Some(Value::List(datas)),
                Some(Value::List(modes)),
                Some(Value::List(times)),
                Some(Value::List(comments)),
                Some(Value::Int(level)),
                Some(Value::Text(archive_comment)),
            ) = (
                operands.next(),
                operands.next(),
                operands.next(),
                operands.next(),
                operands.next(),
                operands.next(),
                operands.next(),
            )
            else {
                return Err(bad("zip_pack"));
            };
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
            let level = guion_vm_core::deflate::check_level(level.to_i64().unwrap_or(i64::MAX))?;
            let mut writer = zip::Writer::new(Cursor::new(Vec::new()));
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
                let mode = match mode.to_i64().unwrap_or(0) {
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
                writer
                    .add(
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
                        level,
                    )
                    .map_err(engine_failure)?;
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

fn engine_failure(error: ZipError) -> CompressFailure {
    match error {
        ZipError::Failure(found) => found,
        ZipError::Read(error) | ZipError::Write(error) => failure(
            "E_ZIP_FORMAT",
            format!("the archive could not be handled: {error}"),
        ),
    }
}
