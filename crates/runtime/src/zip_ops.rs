//! `std:zip` over files (the `Fs` zip functions) and over bytes (`Op::Archive`).

use super::{host_file_path, HostPolicy, RuntimeError, Span, Value};
use crate::compress::{join_destination, safe_link_target, safe_relative};
use crate::fs_ops::{self, file_error};
use crate::platform;
use crate::zip::{self, Kind, ZipError};
use guion_model::{BigInt, FsFunction, Shared};
use guion_vm_core::compress::{effective_limit, failure, limit_failure, CompressFailure, CHUNK};
use guion_vm_core::zip::bytes::{describe, find, password_bytes, read_into_vec};
use std::fs;
use std::io::{self, BufReader, BufWriter, Seek, Write};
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
        FsFunction::ZipWriteMethod => write_directory(policy, operands, span),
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
        if let Some(problem) = platform::unusable_entry_name(&parts) {
            return Err(failure_error(
                failure("E_ZIP_PATH", format!("entry `{}` {problem}", entry.name)),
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
    let mut made_links = Vec::new();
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
                    let _ = platform::remove_file_or_link(&resolved);
                }
                platform::create_symlink(&target, &resolved).map_err(|error| {
                    file_error(&error, "R_FILE_WRITE", "link", &target_string, span)
                })?;
                made_links.push((resolved, target));
            }
        }
    }
    platform::settle_links(&made_links)
        .map_err(|error| file_error(&error, "R_FILE_WRITE", "link in", destination, span))?;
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
        let Some(entry_name) = platform::archive_name(&child) else {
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
                    &entry_name,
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
    // `zip_write` has (level, comment); `zip_write_method` has (method, level, comment).
    let named = operands.len() == 5;
    let method = if named {
        zip::Method::from_name(operands[2].as_str()).ok_or_else(|| {
            failure_error(
                failure(
                    "E_COMPRESS_ARGUMENT",
                    format!(
                        "the zip method must be \"deflate\", \"bzip2\" or \"lzma\", not `{}`",
                        operands[2]
                    ),
                ),
                span,
            )
        })?
    } else {
        zip::Method::Deflate
    };
    let first = if named { 3 } else { 2 };
    let level = parse_int_operand(&operands[first], "zip level", span)?
        .to_i64()
        .unwrap_or(i64::MAX);
    let level =
        zip::check_method_level(method, level).map_err(|found| failure_error(found, span))?;
    let archive_comment = operands[first + 1].as_str();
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
    writer.method = method;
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
