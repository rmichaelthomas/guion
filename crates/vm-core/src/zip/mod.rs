//! Zip archives (PKWARE APPNOTE 6.3.x): reading through the central directory, with ZIP64,
//! stored and deflate entries, UTF-8 and CP437 names, data descriptors, Unix modes and times,
//! and traditional PKWARE decryption; and writing stored and deflate entries with ZIP64, Unix
//! modes and UTF-8 names. Writing never encrypts.
//!
//! The same deflate that serves `std:compress`, HTTP and Parquet reads and writes the entries.

pub mod bytes;
mod crypt;

use crate::compress::{failure, CompressFailure};
use crate::deflate::{crc32_update, Encoder, Format, InflateReader};
use std::io::{self, Read, Seek, SeekFrom, Write};

const LOCAL_SIG: u32 = 0x0403_4b50;
const CENTRAL_SIG: u32 = 0x0201_4b50;
const EOCD_SIG: u32 = 0x0605_4b50;
const ZIP64_EOCD_SIG: u32 = 0x0606_4b50;
const ZIP64_LOCATOR_SIG: u32 = 0x0706_4b50;
const MAX_NAME: usize = 65_535;

#[derive(Debug)]
pub enum ZipError {
    Failure(CompressFailure),
    /// A failure reading the archive that is not a format problem.
    Read(io::Error),
    /// A failure writing the destination (the sink or the archive being written).
    Write(io::Error),
}

impl From<CompressFailure> for ZipError {
    fn from(found: CompressFailure) -> Self {
        ZipError::Failure(found)
    }
}

fn format_error(message: impl Into<String>) -> CompressFailure {
    failure("E_ZIP_FORMAT", message)
}

fn unsupported(message: impl Into<String>) -> CompressFailure {
    failure("E_ZIP_UNSUPPORTED", message)
}

/// Reading past the end of the archive is a damaged archive; any other read failure is the host's.
fn read_error(error: io::Error) -> ZipError {
    if error.kind() == io::ErrorKind::UnexpectedEof {
        ZipError::Failure(format_error("the archive ends early"))
    } else {
        ZipError::Read(error)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    File,
    Directory,
    Symlink,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    pub flags: u16,
    pub crc: u32,
    pub compressed_size: u64,
    pub size: u64,
    pub offset: u64,
    /// Seconds since the Unix epoch (the DOS time read as UTC unless a timestamp extra says more).
    pub modified: i64,
    pub dos_time: u16,
    /// The Unix permission and type bits, or 0 when the archive records none.
    pub mode: u32,
    pub kind: Kind,
    pub encrypted: bool,
    /// The entry's comment (empty when it has none), decoded like its name.
    pub comment: String,
}

pub fn method_name(method: u16) -> String {
    match method {
        0 => "stored".to_owned(),
        8 => "deflate".to_owned(),
        1 => "shrink".to_owned(),
        6 => "implode".to_owned(),
        9 => "deflate64".to_owned(),
        12 => "bzip2".to_owned(),
        14 => "lzma".to_owned(),
        93 => "zstd".to_owned(),
        95 => "xz".to_owned(),
        98 => "ppmd".to_owned(),
        99 => "aes".to_owned(),
        other => format!("method {other}"),
    }
}

const CP437_HIGH: &str = "ÇüéâäàåçêëèïîìÄÅÉæÆôöòûùÿÖÜ¢£¥₧ƒáíóúñÑªº¿⌐¬½¼¡«»░▒▓│┤╡╢╖╕╣║╗╝╜╛┐└┴┬├─┼╞╟╚╔╩╦╠═╬╧╨╤╥╙╘╒╓╫╪┘┌█▄▌▐▀αßΓπΣσµτΦΘΩδ∞φε∩≡±≥≤⌠⌡÷≈°∙·√ⁿ²■\u{a0}";

fn cp437(bytes: &[u8]) -> String {
    let high: Vec<char> = CP437_HIGH.chars().collect();
    bytes
        .iter()
        .map(|byte| {
            if *byte < 0x80 {
                *byte as char
            } else {
                high[usize::from(*byte - 0x80)]
            }
        })
        .collect()
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    (if month <= 2 { year + 1 } else { year }, month, day)
}

fn dos_to_unix(date: u16, time: u16) -> i64 {
    let year = 1980 + i64::from(date >> 9);
    let month = i64::from((date >> 5) & 15).clamp(1, 12);
    let day = i64::from(date & 31).max(1);
    let hour = i64::from(time >> 11).min(23);
    let minute = i64::from((time >> 5) & 63).min(59);
    let second = i64::from(time & 31) * 2;
    days_from_civil(year, month, day) * 86_400 + hour * 3600 + minute * 60 + second.min(59)
}

/// The DOS date and time for a Unix time, clamped to the 1980 to 2107 range DOS can hold.
fn unix_to_dos(seconds: i64) -> (u16, u16) {
    let seconds = seconds.clamp(315_532_800, 4_354_819_198);
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    let date = (((year - 1980) as u16) << 9) | ((month as u16) << 5) | day as u16;
    let time = (((rest / 3600) as u16) << 11)
        | ((((rest % 3600) / 60) as u16) << 5)
        | ((rest % 60 / 2) as u16);
    (date, time)
}

fn u16_at(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([data[at], data[at + 1]])
}
fn u32_at(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(data[at..at + 4].try_into().unwrap())
}
fn u64_at(data: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(data[at..at + 8].try_into().unwrap())
}

fn read_exact_at<R: Read + Seek>(reader: &mut R, at: u64, buf: &mut [u8]) -> Result<(), ZipError> {
    reader.seek(SeekFrom::Start(at)).map_err(ZipError::Read)?;
    reader.read_exact(buf).map_err(read_error)
}

/// Finds the end-of-central-directory record: the file length, where the tail read starts, the
/// tail itself, and the record's offset within it.
fn locate_end<R: Read + Seek>(reader: &mut R) -> Result<(u64, u64, Vec<u8>, usize), ZipError> {
    let length = reader.seek(SeekFrom::End(0)).map_err(ZipError::Read)?;
    if length < 22 {
        return Err(format_error("the file is too short to be a zip archive").into());
    }
    let tail_len = length.min(22 + 65_535);
    let tail_start = length - tail_len;
    let mut tail = vec![0u8; tail_len as usize];
    read_exact_at(reader, tail_start, &mut tail)?;
    // The end record is the last signature whose comment length reaches the end of the file.
    let mut found = None;
    let mut at = tail.len() - 22;
    loop {
        if u32_at(&tail, at) == EOCD_SIG {
            let comment = usize::from(u16_at(&tail, at + 20));
            if at + 22 + comment == tail.len() {
                found = Some(at);
                break;
            }
        }
        if at == 0 {
            break;
        }
        at -= 1;
    }
    let at = found.ok_or_else(|| format_error("no end-of-central-directory record was found"))?;
    Ok((length, tail_start, tail, at))
}

/// The archive comment: UTF-8 when it is valid, CP437 otherwise (the format names no flag for it).
pub fn read_comment<R: Read + Seek>(reader: &mut R) -> Result<String, ZipError> {
    let (_, _, tail, at) = locate_end(reader)?;
    let bytes = &tail[at + 22..];
    Ok(decode_text(bytes))
}

fn decode_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(_) => cp437(bytes),
    }
}

/// Reads the central directory. `max_entries` bounds how many entries are accepted.
pub fn read_directory<R: Read + Seek>(
    reader: &mut R,
    max_entries: usize,
) -> Result<Vec<Entry>, ZipError> {
    let (length, tail_start, tail, at) = locate_end(reader)?;
    let eocd_pos = tail_start + at as u64;
    let eocd = &tail[at..];
    let mut count = u64::from(u16_at(eocd, 10));
    let mut cd_size = u64::from(u32_at(eocd, 12));
    let mut cd_offset = u64::from(u32_at(eocd, 16));
    let mut zip64_record = None;
    if u16_at(eocd, 4) != 0 && u16_at(eocd, 4) != 0xFFFF
        || u16_at(eocd, 6) != 0 && u16_at(eocd, 6) != 0xFFFF
    {
        return Err(unsupported("multi-disk zip archives are not supported").into());
    }
    if eocd_pos >= 20 {
        let mut locator = [0u8; 20];
        read_exact_at(reader, eocd_pos - 20, &mut locator)?;
        if u32_at(&locator, 0) == ZIP64_LOCATOR_SIG {
            let record_at = u64_at(&locator, 8);
            let mut record = [0u8; 56];
            read_exact_at(reader, record_at, &mut record)?;
            if u32_at(&record, 0) != ZIP64_EOCD_SIG {
                return Err(format_error("the ZIP64 end record is missing").into());
            }
            count = u64_at(&record, 32);
            cd_size = u64_at(&record, 40);
            cd_offset = u64_at(&record, 48);
            zip64_record = Some(record_at);
        }
    }
    let end_of_directory = zip64_record.unwrap_or(eocd_pos);
    // Bytes may precede the archive (a self-extracting stub): the offsets are relative to it.
    let base = end_of_directory
        .checked_sub(cd_size)
        .and_then(|start| start.checked_sub(cd_offset))
        .ok_or_else(|| format_error("the central directory lies outside the file"))?;
    if base > end_of_directory {
        return Err(format_error("the central directory lies outside the file").into());
    }
    if count > max_entries as u64 {
        return Err(failure(
            "R_COLLECTION_LIMIT",
            "zip archive exceeds the configured collection limit",
        )
        .into());
    }
    if cd_size > length || count.saturating_mul(46) > cd_size {
        return Err(format_error("the central directory is larger than the file").into());
    }
    let mut directory = vec![0u8; cd_size as usize];
    read_exact_at(reader, base + cd_offset, &mut directory)?;
    let mut entries = Vec::with_capacity(count as usize);
    let mut pos = 0usize;
    for _ in 0..count {
        if pos + 46 > directory.len() || u32_at(&directory, pos) != CENTRAL_SIG {
            return Err(format_error("a central directory entry is damaged").into());
        }
        let made_by = u16_at(&directory, pos + 4);
        let flags = u16_at(&directory, pos + 8);
        let method = u16_at(&directory, pos + 10);
        let time = u16_at(&directory, pos + 12);
        let date = u16_at(&directory, pos + 14);
        let crc = u32_at(&directory, pos + 16);
        let mut csize = u64::from(u32_at(&directory, pos + 20));
        let mut size = u64::from(u32_at(&directory, pos + 24));
        let name_len = usize::from(u16_at(&directory, pos + 28));
        let extra_len = usize::from(u16_at(&directory, pos + 30));
        let comment_len = usize::from(u16_at(&directory, pos + 32));
        let external = u32_at(&directory, pos + 38);
        let mut offset = u64::from(u32_at(&directory, pos + 42));
        let record_end = pos + 46 + name_len + extra_len + comment_len;
        if record_end > directory.len() {
            return Err(format_error("a central directory entry is damaged").into());
        }
        let name_bytes = &directory[pos + 46..pos + 46 + name_len];
        let extra = &directory[pos + 46 + name_len..pos + 46 + name_len + extra_len];
        let mut modified = dos_to_unix(date, time);
        let mut unicode_name: Option<String> = None;
        let mut unicode_comment: Option<String> = None;
        let comment_bytes = &directory[pos + 46 + name_len + extra_len..record_end];
        let mut at = 0;
        while at + 4 <= extra.len() {
            let id = u16_at(extra, at);
            let len = usize::from(u16_at(extra, at + 2));
            if at + 4 + len > extra.len() {
                break;
            }
            let body = &extra[at + 4..at + 4 + len];
            match id {
                0x0001 => {
                    let mut cursor = 0;
                    let mut take = |value: &mut u64, wanted: bool| -> Result<(), CompressFailure> {
                        if wanted {
                            if cursor + 8 > body.len() {
                                return Err(format_error("a ZIP64 extra field is too short"));
                            }
                            *value = u64_at(body, cursor);
                            cursor += 8;
                        }
                        Ok(())
                    };
                    let (want_size, want_csize, want_offset) = (
                        size == 0xFFFF_FFFF,
                        csize == 0xFFFF_FFFF,
                        offset == 0xFFFF_FFFF,
                    );
                    take(&mut size, want_size)?;
                    take(&mut csize, want_csize)?;
                    take(&mut offset, want_offset)?;
                }
                0x5455 if !body.is_empty() && body[0] & 1 != 0 && body.len() >= 5 => {
                    modified = i64::from(i32::from_le_bytes(body[1..5].try_into().unwrap()));
                }
                0x7075
                    if body.len() >= 5
                        && body[0] == 1
                        && u32_at(body, 1) == crc32_update(0, name_bytes) =>
                {
                    unicode_name = String::from_utf8(body[5..].to_vec()).ok();
                }
                0x6375
                    if body.len() >= 5
                        && body[0] == 1
                        && u32_at(body, 1) == crc32_update(0, comment_bytes) =>
                {
                    unicode_comment = String::from_utf8(body[5..].to_vec()).ok();
                }
                _ => {}
            }
            at += 4 + len;
        }
        let unix = made_by >> 8 == 3;
        // Order: a valid Info-ZIP unicode path field, then the language flag, then (for an
        // archive made on a Unix host, whose tools such as Info-ZIP's `zip` write their UTF-8
        // names without a flag) a name that is valid non-ASCII UTF-8, and only then CP437.
        let name = match unicode_name {
            Some(name) => name,
            None if flags & 0x800 != 0 => String::from_utf8(name_bytes.to_vec())
                .map_err(|_| format_error("an entry name is not valid UTF-8"))?,
            None if unix && !name_bytes.is_ascii() && std::str::from_utf8(name_bytes).is_ok() => {
                String::from_utf8_lossy(name_bytes).into_owned()
            }
            None => cp437(name_bytes),
        };
        let comment = match unicode_comment {
            Some(comment) => comment,
            None if flags & 0x800 != 0 => String::from_utf8(comment_bytes.to_vec())
                .map_err(|_| format_error("an entry comment is not valid UTF-8"))?,
            None if unix
                && !comment_bytes.is_ascii()
                && std::str::from_utf8(comment_bytes).is_ok() =>
            {
                String::from_utf8_lossy(comment_bytes).into_owned()
            }
            None => cp437(comment_bytes),
        };
        let mode = if unix { external >> 16 } else { 0 };
        let kind = if unix && mode & 0o170_000 == 0o120_000 {
            Kind::Symlink
        } else if name.ends_with('/')
            || external & 0x10 != 0
            || (unix && mode & 0o170_000 == 0o040_000)
        {
            Kind::Directory
        } else {
            Kind::File
        };
        entries.push(Entry {
            name,
            method,
            flags,
            crc,
            compressed_size: csize,
            size,
            offset: base + offset,
            modified,
            dos_time: time,
            mode: mode & 0o7777,
            kind,
            encrypted: flags & 1 != 0,
            comment,
        });
        pos = record_end;
    }
    Ok(entries)
}

/// Reads one entry's data into `sink`, checking its CRC-32 and declared size. `limit` bounds the
/// output; an entry that declares more than `limit` is refused before any of it is read.
pub fn read_entry<R: Read + Seek>(
    reader: &mut R,
    entry: &Entry,
    password: Option<&[u8]>,
    limit: u64,
    sink: &mut dyn Write,
) -> Result<u64, ZipError> {
    if entry.method == 99 {
        return Err(unsupported(format!(
            "`{}` is AES-encrypted; only traditional zip encryption is read",
            entry.name
        ))
        .into());
    }
    if !matches!(entry.method, 0 | 8 | 12 | 14) {
        return Err(unsupported(format!(
            "`{}` uses the {} method, which is not supported",
            entry.name,
            method_name(entry.method)
        ))
        .into());
    }
    if entry.flags & 0x40 != 0 || entry.flags & 0x2000 != 0 {
        return Err(unsupported(format!(
            "`{}` uses strong or masked encryption, which is not supported",
            entry.name
        ))
        .into());
    }
    if entry.size > limit {
        return Err(crate::compress::limit_failure(limit).into());
    }
    let mut local = [0u8; 30];
    read_exact_at(reader, entry.offset, &mut local)?;
    if u32_at(&local, 0) != LOCAL_SIG {
        return Err(
            format_error(format!("the local header of `{}` is damaged", entry.name)).into(),
        );
    }
    let data_start =
        entry.offset + 30 + u64::from(u16_at(&local, 26)) + u64::from(u16_at(&local, 28));
    let end = reader.seek(SeekFrom::End(0)).map_err(ZipError::Read)?;
    if data_start
        .checked_add(entry.compressed_size)
        .is_none_or(|stop| stop > end)
    {
        return Err(
            format_error(format!("`{}` extends past the end of the file", entry.name)).into(),
        );
    }
    reader
        .seek(SeekFrom::Start(data_start))
        .map_err(ZipError::Read)?;
    let mut packed: Box<dyn Read + '_> = Box::new(reader.take(entry.compressed_size));
    let mut data_size = entry.compressed_size;
    if entry.encrypted {
        let Some(password) = password else {
            return Err(failure(
                "E_ZIP_PASSWORD",
                format!("`{}` is encrypted and needs a password", entry.name),
            )
            .into());
        };
        if data_size < 12 {
            return Err(
                format_error(format!("`{}` is too short to be encrypted", entry.name)).into(),
            );
        }
        let mut keys = crypt::Keys::new(password);
        let mut header = [0u8; 12];
        packed.read_exact(&mut header).map_err(read_error)?;
        for byte in &mut header {
            *byte = keys.decrypt(*byte);
        }
        let check = if entry.flags & 8 != 0 {
            (entry.dos_time >> 8) as u8
        } else {
            (entry.crc >> 24) as u8
        };
        if header[11] != check {
            return Err(failure(
                "E_ZIP_PASSWORD",
                format!("the password does not open `{}`", entry.name),
            )
            .into());
        }
        data_size -= 12;
        packed = Box::new(crypt::Decrypt::new(packed, keys));
    }
    let wrong_password = |found: CompressFailure| {
        if entry.encrypted {
            failure(
                "E_ZIP_PASSWORD",
                format!("the password does not open `{}`", entry.name),
            )
        } else {
            found
        }
    };
    let mut crc = 0u32;
    let mut produced = 0u64;
    let mut check = |chunk: &[u8], crc: &mut u32, produced: &mut u64| -> Result<(), ZipError> {
        *produced += chunk.len() as u64;
        if *produced > entry.size {
            return Err(format_error(format!(
                "`{}` holds more data than its declared size",
                entry.name
            ))
            .into());
        }
        *crc = crc32_update(*crc, chunk);
        sink.write_all(chunk).map_err(ZipError::Write)
    };
    if entry.method == 0 {
        if data_size != entry.size {
            return Err(wrong_password(format_error(format!(
                "the stored entry `{}` has a size that differs from its declared size",
                entry.name
            )))
            .into());
        }
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let got = packed.read(&mut buffer).map_err(read_error)?;
            if got == 0 {
                break;
            }
            check(&buffer[..got], &mut crc, &mut produced)?;
        }
    } else if entry.method == 8 {
        // One more than the declared size, so a stream that runs long is seen as running long.
        let mut inflater = InflateReader::new(
            packed,
            Format::Raw,
            entry.size.saturating_add(1).min(limit.saturating_add(1)),
        );
        loop {
            match inflater.next_chunk() {
                Ok(Some(chunk)) => check(chunk, &mut crc, &mut produced)?,
                Ok(None) => break,
                Err(found) => {
                    let found = match found.code {
                        "E_COMPRESS_TRAILING_DATA" | "E_COMPRESS_LIMIT" => format_error(format!(
                            "`{}` holds more data than its declared size",
                            entry.name
                        )),
                        "E_COMPRESS_CORRUPT" | "E_COMPRESS_TRUNCATED" => format_error(format!(
                            "the deflate data of `{}` is damaged: {}",
                            entry.name, found.message
                        )),
                        _ => found,
                    };
                    return Err(wrong_password(found).into());
                }
            }
        }
    } else {
        // bzip2 (12) and LZMA (14): the decoders deliver pieces to the same check.
        let bound = entry.size.saturating_add(1).min(limit.saturating_add(1));
        let mut failed: Option<ZipError> = None;
        let mut deliver = |chunk: &[u8]| -> Result<(), CompressFailure> {
            match check(chunk, &mut crc, &mut produced) {
                Ok(()) => Ok(()),
                Err(error) => {
                    let message = format!("`{}` could not be written", entry.name);
                    failed = Some(error);
                    Err(failure("E_ZIP_FORMAT", message))
                }
            }
        };
        let outcome: Result<u64, CompressFailure> = if entry.method == 12 {
            let (result, read_failure) =
                crate::bzip2::decompress_stream(packed, bound, &mut deliver);
            if let Some(error) = read_failure {
                return Err(ZipError::Read(error));
            }
            result
        } else {
            let size = if entry.flags & 2 != 0 {
                None
            } else {
                Some(entry.size)
            };
            let (result, read_failure) = crate::lzma::zip_lzma_decode_stream(
                packed.by_ref().take(data_size),
                size,
                bound,
                &mut deliver,
            );
            if let Some(error) = read_failure {
                return Err(ZipError::Read(error));
            }
            result
        };
        if let Some(error) = failed {
            return Err(error);
        }
        if let Err(found) = outcome {
            let found = match found.code {
                "E_COMPRESS_TRAILING_DATA" | "E_COMPRESS_LIMIT" => format_error(format!(
                    "`{}` holds more data than its declared size",
                    entry.name
                )),
                "E_COMPRESS_CORRUPT" | "E_COMPRESS_TRUNCATED" => format_error(format!(
                    "the {} data of `{}` is damaged: {}",
                    method_name(entry.method),
                    entry.name,
                    found.message
                )),
                _ => found,
            };
            return Err(wrong_password(found).into());
        }
    }
    if produced != entry.size {
        return Err(wrong_password(format_error(format!(
            "`{}` holds fewer bytes than its declared size",
            entry.name
        )))
        .into());
    }
    if crc != entry.crc {
        return Err(wrong_password(failure(
            "E_ZIP_CRC",
            format!("the CRC-32 of `{}` does not match", entry.name),
        ))
        .into());
    }
    Ok(produced)
}

// ---------------------------------------------------------------------------------------------
// writing

struct Central {
    name: Vec<u8>,
    flags: u16,
    method: u16,
    time: u16,
    date: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    offset: u64,
    mode: u32,
    directory: bool,
    zip64: bool,
    modified: i64,
    comment: Vec<u8>,
}

/// The method a writer compresses its entries with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    Deflate,
    Bzip2,
    Lzma,
}

impl Method {
    pub fn from_name(name: &str) -> Option<Method> {
        match name {
            "deflate" => Some(Method::Deflate),
            "bzip2" => Some(Method::Bzip2),
            "lzma" => Some(Method::Lzma),
            _ => None,
        }
    }

    fn code(self) -> u16 {
        match self {
            Method::Deflate => 8,
            Method::Bzip2 => 12,
            Method::Lzma => 14,
        }
    }
}

/// The encoder one entry's data goes through.
#[allow(clippy::large_enum_variant)]
enum EntryEncoder {
    Deflate(Encoder),
    Bzip2(crate::bzip2::Encoder),
    Lzma(Box<crate::lzma::ZipLzma>),
}

pub struct Writer<W: Write + Seek> {
    inner: W,
    /// The method of entries that are compressed (deflate unless set).
    pub method: Method,
    entries: Vec<Central>,
    /// Write ZIP64 structures even when nothing needs them (for testing readers).
    pub force_zip64: bool,
    /// The archive comment, written with the end record (UTF-8, at most 65,535 bytes).
    pub archive_comment: String,
    next_comment: String,
    /// The next entry has no extra field in its local header.
    pub(crate) plain_next: bool,
}

/// Checks a level for a writer's method and maps -1 to that method's default: deflate 0 to 9
/// (6 by default), bzip2 1 to 9 (9), lzma 0 to 9, or 10 to 19 for the extreme presets (6).
pub fn check_method_level(method: Method, level: i64) -> Result<u32, CompressFailure> {
    match method {
        Method::Deflate => crate::deflate::check_level(level),
        Method::Bzip2 => crate::bzip2::check_level(level),
        Method::Lzma => {
            crate::lzma::check_level(level).map(
                |(preset, extreme)| {
                    if extreme {
                        preset + 10
                    } else {
                        preset
                    }
                },
            )
        }
    }
}

/// The version of the format an entry's method needs, for the headers.
fn version_needed(method: u16) -> u16 {
    match method {
        8 => 20,
        12 => 46,
        14 => 63,
        _ => 10,
    }
}

fn write_error(error: io::Error) -> ZipError {
    ZipError::Write(error)
}

fn timestamp_extra(modified: i64) -> [u8; 9] {
    let mut extra = [0u8; 9];
    extra[..2].copy_from_slice(&0x5455u16.to_le_bytes());
    extra[2..4].copy_from_slice(&5u16.to_le_bytes());
    extra[4] = 1;
    extra[5..9].copy_from_slice(&(modified.clamp(0, i64::from(i32::MAX)) as i32).to_le_bytes());
    extra
}

impl<W: Write + Seek> Writer<W> {
    pub fn new(inner: W) -> Self {
        Writer {
            inner,
            method: Method::Deflate,
            entries: Vec::new(),
            force_zip64: false,
            archive_comment: String::new(),
            next_comment: String::new(),
            plain_next: false,
        }
    }

    /// The comment of the next entry added (UTF-8; the language-encoding flag marks it).
    pub fn comment_next(&mut self, comment: &str) {
        self.next_comment = comment.to_owned();
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Adds one entry. `size_hint` is the data's expected length (it decides whether ZIP64 is
    /// needed); `level` 0 stores, anything else deflates (empty entries and directories are stored).
    /// A symbolic link's data is its target.
    #[allow(clippy::too_many_arguments)]
    pub fn add(
        &mut self,
        name: &str,
        kind: Kind,
        mode: u32,
        modified: i64,
        size_hint: u64,
        data: &mut dyn Read,
        level: u32,
    ) -> Result<(), ZipError> {
        if name.len() > MAX_NAME {
            return Err(format_error(format!("the entry name `{name}` is too long")).into());
        }
        let directory = kind == Kind::Directory;
        let stored = directory || size_hint == 0 || (self.method == Method::Deflate && level == 0);
        let method: u16 = if stored { 0 } else { self.method.code() };
        let zip64 = self.force_zip64 || size_hint >= 0xFFFF_0000;
        let comment = std::mem::take(&mut self.next_comment).into_bytes();
        if comment.len() > 0xFFFF {
            return Err(format_error("an entry comment is longer than 65,535 bytes").into());
        }
        let mut flags: u16 = if name.is_ascii() && comment.is_ascii() {
            0
        } else {
            0x800
        };
        if method == 14 {
            // The LZMA data ends with an end marker.
            flags |= 2;
        }
        let (date, time) = unix_to_dos(modified);
        let offset = self.inner.stream_position().map_err(write_error)?;
        // An entry written plain has no extra field in its local header (an OpenDocument `mimetype`).
        let plain = std::mem::take(&mut self.plain_next);
        let stamp: Vec<u8> = if plain {
            Vec::new()
        } else {
            timestamp_extra(modified).to_vec()
        };
        let extra_len = stamp.len() + if zip64 { 20 } else { 0 };
        let mut header = Vec::with_capacity(30 + name.len() + extra_len);
        header.extend_from_slice(&LOCAL_SIG.to_le_bytes());
        header
            .extend_from_slice(&(if zip64 { 45u16 } else { version_needed(method) }).to_le_bytes());
        header.extend_from_slice(&flags.to_le_bytes());
        header.extend_from_slice(&method.to_le_bytes());
        header.extend_from_slice(&time.to_le_bytes());
        header.extend_from_slice(&date.to_le_bytes());
        header.extend_from_slice(&0u32.to_le_bytes());
        let sentinel = if zip64 { 0xFFFF_FFFFu32 } else { 0 };
        header.extend_from_slice(&sentinel.to_le_bytes());
        header.extend_from_slice(&sentinel.to_le_bytes());
        header.extend_from_slice(&(name.len() as u16).to_le_bytes());
        header.extend_from_slice(&(extra_len as u16).to_le_bytes());
        header.extend_from_slice(name.as_bytes());
        if zip64 {
            header.extend_from_slice(&1u16.to_le_bytes());
            header.extend_from_slice(&16u16.to_le_bytes());
            header.extend_from_slice(&[0u8; 16]);
        }
        header.extend_from_slice(&stamp);
        self.inner.write_all(&header).map_err(write_error)?;
        let mut crc = 0u32;
        let mut size = 0u64;
        let data_start = offset + header.len() as u64;
        let mut buffer = vec![0u8; 64 * 1024];
        let level_check = |found: CompressFailure| ZipError::Failure(found);
        let mut encoder = match method {
            8 => Some(EntryEncoder::Deflate(Encoder::new(level, Format::Raw))),
            12 => Some(EntryEncoder::Bzip2(crate::bzip2::Encoder::new(
                crate::bzip2::check_level(i64::from(level)).map_err(level_check)?,
            ))),
            14 => Some(EntryEncoder::Lzma(Box::new(
                crate::lzma::ZipLzma::new(i64::from(level), size_hint).map_err(level_check)?,
            ))),
            _ => None,
        };
        let mut packed_out: Vec<u8> = Vec::new();
        loop {
            let got = data.read(&mut buffer).map_err(ZipError::Read)?;
            if got == 0 {
                break;
            }
            crc = crc32_update(crc, &buffer[..got]);
            size += got as u64;
            if !zip64 && size >= 0xFFFF_FFFF {
                return Err(
                    format_error(format!("`{name}` grew past 4 GiB while being written")).into(),
                );
            }
            match &mut encoder {
                Some(EntryEncoder::Deflate(encoder)) => {
                    encoder.write(&buffer[..got]);
                    let out = encoder.out();
                    self.inner.write_all(out).map_err(write_error)?;
                    out.clear();
                }
                Some(EntryEncoder::Bzip2(encoder)) => {
                    packed_out.clear();
                    encoder.write(&buffer[..got], &mut packed_out);
                    self.inner.write_all(&packed_out).map_err(write_error)?;
                }
                Some(EntryEncoder::Lzma(encoder)) => {
                    packed_out.clear();
                    encoder.write(&buffer[..got], &mut packed_out);
                    self.inner.write_all(&packed_out).map_err(write_error)?;
                }
                None => self.inner.write_all(&buffer[..got]).map_err(write_error)?,
            }
        }
        match &mut encoder {
            Some(EntryEncoder::Deflate(encoder)) => {
                encoder.finish();
                let out = encoder.out();
                self.inner.write_all(out).map_err(write_error)?;
                out.clear();
            }
            Some(EntryEncoder::Bzip2(encoder)) => {
                packed_out.clear();
                encoder.finish(&mut packed_out);
                self.inner.write_all(&packed_out).map_err(write_error)?;
            }
            Some(EntryEncoder::Lzma(encoder)) => {
                packed_out.clear();
                encoder.finish(&mut packed_out);
                self.inner.write_all(&packed_out).map_err(write_error)?;
            }
            None => {}
        }
        let end = self.inner.stream_position().map_err(write_error)?;
        let compressed = end - data_start;
        self.inner
            .seek(SeekFrom::Start(offset + 14))
            .map_err(write_error)?;
        self.inner
            .write_all(&crc.to_le_bytes())
            .map_err(write_error)?;
        if zip64 {
            self.inner
                .seek(SeekFrom::Start(offset + 30 + name.len() as u64 + 4))
                .map_err(write_error)?;
            self.inner
                .write_all(&size.to_le_bytes())
                .map_err(write_error)?;
            self.inner
                .write_all(&compressed.to_le_bytes())
                .map_err(write_error)?;
        } else {
            self.inner
                .write_all(&(compressed as u32).to_le_bytes())
                .map_err(write_error)?;
            self.inner
                .write_all(&(size as u32).to_le_bytes())
                .map_err(write_error)?;
        }
        self.inner.seek(SeekFrom::Start(end)).map_err(write_error)?;
        self.entries.push(Central {
            name: name.as_bytes().to_vec(),
            flags,
            method,
            time,
            date,
            crc,
            compressed,
            size,
            offset,
            mode: match kind {
                Kind::Symlink => 0o120_000 | (mode & 0o7777),
                Kind::Directory => 0o040_000 | (mode & 0o7777),
                Kind::File => 0o100_000 | (mode & 0o7777),
            },
            directory,
            zip64,
            modified,
            comment,
        });
        Ok(())
    }

    /// Writes the central directory and the end record, and returns the writer.
    pub fn finish(mut self) -> Result<W, ZipError> {
        let cd_start = self.inner.stream_position().map_err(write_error)?;
        let mut directory = Vec::new();
        for entry in &self.entries {
            let big_offset = entry.offset >= 0xFFFF_FFFF;
            let mut zip64_extra = Vec::new();
            if entry.zip64 {
                zip64_extra.extend_from_slice(&entry.size.to_le_bytes());
                zip64_extra.extend_from_slice(&entry.compressed.to_le_bytes());
            }
            if big_offset {
                zip64_extra.extend_from_slice(&entry.offset.to_le_bytes());
            }
            let stamp = timestamp_extra(entry.modified);
            let extra_len = stamp.len()
                + if zip64_extra.is_empty() {
                    0
                } else {
                    4 + zip64_extra.len()
                };
            let needs64 = !zip64_extra.is_empty();
            directory.extend_from_slice(&CENTRAL_SIG.to_le_bytes());
            let version: u16 = if needs64 {
                45
            } else {
                version_needed(entry.method)
            };
            directory.extend_from_slice(&((3u16 << 8) | version).to_le_bytes());
            directory.extend_from_slice(&version.to_le_bytes());
            directory.extend_from_slice(&entry.flags.to_le_bytes());
            directory.extend_from_slice(&entry.method.to_le_bytes());
            directory.extend_from_slice(&entry.time.to_le_bytes());
            directory.extend_from_slice(&entry.date.to_le_bytes());
            directory.extend_from_slice(&entry.crc.to_le_bytes());
            let (csize, size) = if entry.zip64 {
                (0xFFFF_FFFFu32, 0xFFFF_FFFFu32)
            } else {
                (entry.compressed as u32, entry.size as u32)
            };
            directory.extend_from_slice(&csize.to_le_bytes());
            directory.extend_from_slice(&size.to_le_bytes());
            directory.extend_from_slice(&(entry.name.len() as u16).to_le_bytes());
            directory.extend_from_slice(&(extra_len as u16).to_le_bytes());
            directory.extend_from_slice(&(entry.comment.len() as u16).to_le_bytes());
            directory.extend_from_slice(&0u16.to_le_bytes());
            directory.extend_from_slice(&0u16.to_le_bytes());
            let external = (entry.mode << 16) | if entry.directory { 0x10 } else { 0 };
            directory.extend_from_slice(&external.to_le_bytes());
            let offset32 = if big_offset {
                0xFFFF_FFFF
            } else {
                entry.offset as u32
            };
            directory.extend_from_slice(&offset32.to_le_bytes());
            directory.extend_from_slice(&entry.name);
            if needs64 {
                directory.extend_from_slice(&1u16.to_le_bytes());
                directory.extend_from_slice(&(zip64_extra.len() as u16).to_le_bytes());
                directory.extend_from_slice(&zip64_extra);
            }
            directory.extend_from_slice(&stamp);
            directory.extend_from_slice(&entry.comment);
        }
        let count = self.entries.len() as u64;
        let end_zip64 = self.force_zip64
            || count >= 0xFFFF
            || directory.len() as u64 >= 0xFFFF_FFFF
            || cd_start >= 0xFFFF_FFFF;
        self.inner.write_all(&directory).map_err(write_error)?;
        if end_zip64 {
            let record_at = cd_start + directory.len() as u64;
            let mut record = Vec::new();
            record.extend_from_slice(&ZIP64_EOCD_SIG.to_le_bytes());
            record.extend_from_slice(&44u64.to_le_bytes());
            record.extend_from_slice(&((3u16 << 8) | 45).to_le_bytes());
            record.extend_from_slice(&45u16.to_le_bytes());
            record.extend_from_slice(&0u32.to_le_bytes());
            record.extend_from_slice(&0u32.to_le_bytes());
            record.extend_from_slice(&count.to_le_bytes());
            record.extend_from_slice(&count.to_le_bytes());
            record.extend_from_slice(&(directory.len() as u64).to_le_bytes());
            record.extend_from_slice(&cd_start.to_le_bytes());
            record.extend_from_slice(&ZIP64_LOCATOR_SIG.to_le_bytes());
            record.extend_from_slice(&0u32.to_le_bytes());
            record.extend_from_slice(&record_at.to_le_bytes());
            record.extend_from_slice(&1u32.to_le_bytes());
            self.inner.write_all(&record).map_err(write_error)?;
        }
        let mut end = Vec::new();
        end.extend_from_slice(&EOCD_SIG.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes());
        end.extend_from_slice(&0u16.to_le_bytes());
        let count16 = if end_zip64 { 0xFFFF } else { count as u16 };
        end.extend_from_slice(&count16.to_le_bytes());
        end.extend_from_slice(&count16.to_le_bytes());
        end.extend_from_slice(
            &(if end_zip64 {
                0xFFFF_FFFF
            } else {
                directory.len() as u32
            })
            .to_le_bytes(),
        );
        end.extend_from_slice(
            &(if end_zip64 {
                0xFFFF_FFFF
            } else {
                cd_start as u32
            })
            .to_le_bytes(),
        );
        let archive_comment = self.archive_comment.as_bytes();
        if archive_comment.len() > 0xFFFF {
            return Err(format_error("the archive comment is longer than 65,535 bytes").into());
        }
        end.extend_from_slice(&(archive_comment.len() as u16).to_le_bytes());
        end.extend_from_slice(archive_comment);
        self.inner.write_all(&end).map_err(write_error)?;
        Ok(self.inner)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn sample(len: usize) -> Vec<u8> {
        (0..len).map(|i| ((i * 7) % 13 + i / 1000) as u8).collect()
    }

    fn build(force_zip64: bool, level: u32) -> Vec<u8> {
        build_with(force_zip64, level, Method::Deflate)
    }

    fn build_with(force_zip64: bool, level: u32, method: Method) -> Vec<u8> {
        let mut writer = Writer::new(Cursor::new(Vec::new()));
        writer.force_zip64 = force_zip64;
        writer.method = method;
        writer
            .add(
                "dir/",
                Kind::Directory,
                0o755,
                0,
                0,
                &mut io::empty(),
                level,
            )
            .unwrap();
        writer
            .add(
                "dir/a.txt",
                Kind::File,
                0o644,
                1_700_000_000,
                5,
                &mut &b"hello"[..],
                level,
            )
            .unwrap();
        writer
            .add(
                "é.bin",
                Kind::File,
                0o755,
                1_700_000_001,
                70_000,
                &mut &sample(70_000)[..],
                level,
            )
            .unwrap();
        writer
            .add("empty", Kind::File, 0o644, 0, 0, &mut io::empty(), level)
            .unwrap();
        writer.finish().unwrap().into_inner()
    }

    fn check(bytes: Vec<u8>) {
        let mut cursor = Cursor::new(bytes);
        let entries = read_directory(&mut cursor, 100).unwrap();
        assert_eq!(entries.len(), 4);
        assert_eq!(entries[0].kind, Kind::Directory);
        assert_eq!(entries[2].name, "é.bin");
        assert_eq!(entries[2].mode, 0o755);
        assert_eq!(entries[1].modified, 1_700_000_000);
        for (index, expected) in [
            (1usize, b"hello".to_vec()),
            (2, sample(70_000)),
            (3, vec![]),
        ] {
            let mut out = Vec::new();
            read_entry(&mut cursor, &entries[index], None, 1 << 20, &mut out).unwrap();
            assert_eq!(out, expected);
        }
        let mut out = Vec::new();
        assert!(matches!(
            read_entry(&mut cursor, &entries[2], None, 10, &mut out),
            Err(ZipError::Failure(found)) if found.code == "E_COMPRESS_LIMIT"
        ));
    }

    #[test]
    fn archives_round_trip_stored_deflated_and_zip64() {
        for level in [0, 1, 6, 9] {
            check(build(false, level));
            check(build(true, level));
        }
    }

    #[test]
    fn archives_round_trip_with_bzip2_and_lzma_entries() {
        for (method, levels) in [
            (Method::Bzip2, vec![1u32, 9]),
            (Method::Lzma, vec![0, 6, 9, 16]),
        ] {
            for level in levels {
                check(build_with(false, level, method));
                check(build_with(true, level, method));
            }
        }
        let bytes = build_with(false, 9, Method::Bzip2);
        let entries = read_directory(&mut Cursor::new(bytes), 100).unwrap();
        assert_eq!(entries[2].method, 12);
        let bytes = build_with(false, 6, Method::Lzma);
        let entries = read_directory(&mut Cursor::new(bytes), 100).unwrap();
        assert_eq!(entries[2].method, 14);
    }

    /// One empty stored entry whose central header carries `name`, `flags`, the made-by host and
    /// `extra`, so the name rules can be tried without a tool that writes each case.
    fn one_entry(name: &[u8], flags: u16, host: u8, extra: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&[20, 0]);
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&[0; 2 + 4 + 4 + 4 + 4]);
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(name);
        let directory = out.len();
        out.extend_from_slice(b"PK\x01\x02");
        out.extend_from_slice(&[30, host, 20, 0]);
        out.extend_from_slice(&flags.to_le_bytes());
        out.extend_from_slice(&[0; 2 + 4 + 4 + 4 + 4]);
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&(extra.len() as u16).to_le_bytes());
        out.extend_from_slice(&[0; 2 + 2 + 2 + 4]);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(extra);
        let size = out.len() - directory;
        out.extend_from_slice(b"PK\x05\x06");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&(size as u32).to_le_bytes());
        out.extend_from_slice(&(directory as u32).to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out
    }

    fn name_of(bytes: Vec<u8>) -> String {
        read_directory(&mut Cursor::new(bytes), 100).unwrap()[0]
            .name
            .clone()
    }

    #[test]
    fn names_follow_the_unicode_field_the_flag_the_host_and_cp437() {
        let utf8 = "caf\u{e9}.txt".as_bytes();
        // no flag, made on Unix: Info-ZIP's `zip` writes UTF-8 like this
        assert_eq!(name_of(one_entry(utf8, 0, 3, &[])), "caf\u{e9}.txt");
        // no flag, made on DOS or Windows: CP437
        assert_eq!(
            name_of(one_entry(utf8, 0, 0, &[])),
            "caf\u{251c}\u{2310}.txt"
        );
        // the language flag
        assert_eq!(name_of(one_entry(utf8, 0x800, 0, &[])), "caf\u{e9}.txt");
        // a valid 0x7075 field wins over CP437 bytes
        let header = b"cafe.txt";
        let mut field = vec![0x75, 0x70];
        let body = "caf\u{e9}.txt".as_bytes();
        field.extend_from_slice(&((5 + body.len()) as u16).to_le_bytes());
        field.push(1);
        field.extend_from_slice(&crc32_update(0, header).to_le_bytes());
        field.extend_from_slice(body);
        assert_eq!(name_of(one_entry(header, 0, 0, &field)), "caf\u{e9}.txt");
        // a field whose CRC does not match the header name is ignored
        let mut stale = field.clone();
        stale[5] ^= 0xFF;
        assert_eq!(name_of(one_entry(header, 0, 0, &stale)), "cafe.txt");
        // bytes that are not UTF-8 are CP437 even on Unix
        assert_eq!(
            name_of(one_entry(b"\x80\x81.txt", 0, 3, &[])),
            "\u{c7}\u{fc}.txt"
        );
    }

    #[test]
    fn an_archive_of_more_than_65535_entries_round_trips() {
        let mut writer = Writer::new(Cursor::new(Vec::new()));
        let count = 70_000usize;
        for n in 0..count {
            writer
                .add(
                    &format!("d/{n}"),
                    Kind::File,
                    0o644,
                    0,
                    0,
                    &mut io::empty(),
                    0,
                )
                .unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        let entries = read_directory(&mut Cursor::new(bytes), 1_000_000).unwrap();
        assert_eq!(entries.len(), count);
        assert_eq!(entries[count - 1].name, format!("d/{}", count - 1));
    }

    /// An entry of 4.5 GiB of zeros deflates to a few megabytes, so this needs no disk: it is
    /// written to memory and read back through the CRC and size checks without being stored.
    /// Set `GUION_ZIP64_OUT` to also keep the archive, for outside tools to check.
    #[test]
    #[ignore = "inflates 4.5 GiB; run with --ignored"]
    fn an_entry_over_4_gib_is_written_and_read_as_zip64() {
        let size: u64 = 4_500_000_000;
        let mut writer = Writer::new(Cursor::new(Vec::new()));
        writer
            .add(
                "zeros.bin",
                Kind::File,
                0o644,
                0,
                size,
                &mut io::repeat(0).take(size),
                1,
            )
            .unwrap();
        writer
            .add("after.txt", Kind::File, 0o644, 0, 5, &mut &b"after"[..], 6)
            .unwrap();
        let bytes = writer.finish().unwrap().into_inner();
        assert!(bytes.len() < 20_000_000, "{}", bytes.len());
        if let Ok(path) = std::env::var("GUION_ZIP64_OUT") {
            std::fs::write(path, &bytes).unwrap();
        }
        let mut cursor = Cursor::new(bytes);
        let entries = read_directory(&mut cursor, 100).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].size, size);
        let produced =
            read_entry(&mut cursor, &entries[0], None, u64::MAX, &mut io::sink()).unwrap();
        assert_eq!(produced, size);
        let mut small = Vec::new();
        read_entry(&mut cursor, &entries[1], None, 100, &mut small).unwrap();
        assert_eq!(small, b"after");
    }

    #[test]
    fn cp437_table_is_complete_and_dates_round_trip() {
        assert_eq!(CP437_HIGH.chars().count(), 128);
        let (date, time) = unix_to_dos(1_700_000_000);
        assert_eq!(dos_to_unix(date, time), 1_700_000_000);
    }

    #[test]
    fn damage_is_a_typed_error() {
        let mut bytes = build(false, 6);
        let mut cursor = Cursor::new(bytes.clone());
        let entries = read_directory(&mut cursor, 100).unwrap();
        // Flip a byte inside the stored-size entry's data: a CRC or deflate failure.
        let at = entries[1].offset as usize + 30 + 9 + 9 + 2;
        bytes[at] ^= 0xFF;
        let mut cursor = Cursor::new(bytes);
        let mut out = Vec::new();
        let outcome = read_entry(&mut cursor, &entries[1], None, 1 << 20, &mut out);
        assert!(matches!(outcome, Err(ZipError::Failure(_))));
        assert!(read_directory(&mut Cursor::new(vec![1u8; 100]), 10).is_err());
        assert!(read_directory(&mut Cursor::new(vec![]), 10).is_err());
    }
}
