//! Bounded, owner-checked streaming file readers shared by the standard library.
use guion_model::SharedText;
use guion_vm_core::csv_table::{
    ColumnData, ColumnsReader, CsvError as TableError, Meter as CsvMeter,
};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    fs::File,
    io::{self, BufRead, BufReader, BufWriter, Write},
    path::Path,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
const CLOSED_HANDLE_HISTORY: usize = 64;
/// Bytes a file writer holds before it writes them out; charged to the allocation budget when the
/// writer opens.
pub const FILE_WRITER_BUFFER_BYTES: usize = 64 * 1024;

/// Where a column reader's bytes come from: a file, or a file read whole and decoded.
pub type ColumnsSource = Box<dyn BufRead + Send>;

/// What `next_columns` can fail with.
pub enum NextColumnsError {
    Reader(ReaderError),
    Csv(TableError),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ReaderMode {
    Lines,
    Csv,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReaderErrorKind {
    Closed,
    Stale,
    ForeignOwner,
    Mode,
    InvalidUtf8,
    Limit,
    Io,
    /// A file the caller meant to create is already there.
    Exists,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReaderError {
    pub kind: ReaderErrorKind,
    pub message: String,
    pub line: usize,
    pub column: usize,
}

impl ReaderError {
    pub(super) fn new(
        kind: ReaderErrorKind,
        message: impl Into<String>,
        line: usize,
        column: usize,
    ) -> Self {
        Self {
            kind,
            message: message.into(),
            line,
            column,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct FileReaderHandle {
    owner: u64,
    id: u64,
}

impl FileReaderHandle {
    pub fn from_parts(owner: u64, id: u64) -> Self {
        Self { owner, id }
    }
    pub fn parts(self) -> (u64, u64) {
        (self.owner, self.id)
    }
}

/// A file open for streaming writes. Bytes are buffered and written out when the buffer fills and
/// when the writer closes.
#[derive(Debug)]
struct WriterResource {
    writer: BufWriter<File>,
    bytes_written: usize,
    failed: bool,
    /// Set for a piece file (`create_piece`): where it is, the file it will replace, and the
    /// device and inode of the descriptor so that the name can be checked before the rename.
    piece: Option<PieceFile>,
}

#[derive(Debug)]
struct PieceFile {
    path: std::path::PathBuf,
    destination: std::path::PathBuf,
    identity: Option<(u64, u64)>,
}

/// The device and inode of an open file, where the platform has them.
fn file_identity(metadata: &std::fs::Metadata) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some((metadata.dev(), metadata.ino()))
    }
    #[cfg(not(unix))]
    {
        let _ = metadata;
        None
    }
}

/// A 64-bit number no other piece is likely to share: the standard library's per-process random
/// keys, the clock and the process id, mixed. (A name is only a name: the file is made with
/// `O_EXCL`, so a clash is retried, never followed.)
fn piece_number() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    if let Ok(elapsed) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        hasher.write_u128(elapsed.as_nanos());
    }
    hasher.finish() & 0x0000_ffff_ffff_ffff
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SourceLine {
    pub number: usize,
    pub text: SharedText,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CsvRow {
    pub start_line: usize,
    pub fields: Vec<SharedText>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CsvError {
    Reader(ReaderError),
    Mode,
    Malformed {
        line: usize,
        column: usize,
        message: String,
    },
}

impl CsvError {
    pub fn line(&self) -> usize {
        match self {
            Self::Reader(error) => error.line,
            Self::Mode => 0,
            Self::Malformed { line, .. } => *line,
        }
    }
}

#[derive(Debug)]
pub(super) struct ReaderResource {
    mode: ReaderMode,
    pub(super) reader: BufReader<File>,
    pub(super) bytes_read: usize,
    pub(super) max_file_bytes: usize,
    pub(super) max_record_bytes: usize,
    pub(super) physical_line: usize,
    pub(super) eof: bool,
    failed: bool,
    /// Holds the record being read, kept between reads so each one needs no new buffer.
    record: Vec<u8>,
    /// Fields in the last CSV record, which is nearly always how many the next one has.
    last_field_count: usize,
}

impl ReaderResource {
    /// A reader that belongs to no registry, for one whole-file read. It checks each record
    /// against `max_record_bytes` and the file as a whole against nothing.
    pub(super) fn standalone(file: File, buffer_bytes: usize, max_record_bytes: usize) -> Self {
        Self {
            mode: ReaderMode::Csv,
            reader: BufReader::with_capacity(buffer_bytes.max(1), file),
            bytes_read: 0,
            max_file_bytes: usize::MAX,
            max_record_bytes,
            physical_line: 1,
            eof: false,
            failed: false,
            record: Vec::new(),
            last_field_count: 0,
        }
    }
}

/// Owns native readers. Handles are scoped to this registry and become stale when it closes.
#[derive(Debug)]
pub struct FileReaderRegistry {
    owner: u64,
    next_id: u64,
    /// Sorted by handle: a program has a few readers and asks for one on every line it reads.
    resources: BTreeMap<u64, ReaderResource>,
    writers: HashMap<u64, WriterResource>,
    columns: HashMap<u64, ColumnsReader<ColumnsSource>>,
    closed: VecDeque<u64>,
    max_file_bytes: usize,
    max_record_bytes: usize,
    buffer_bytes: usize,
    /// The names of the records a line and a CSV row are handed back as, once looked up.
    line_record: Option<guion_model::RecordName>,
    row_record: Option<guion_model::RecordName>,
}

/// The name `records` declares the record `name` with, so a value made with it is a record of
/// the program's by the pointer of its name and reading a field of it compares no text. A
/// program that declares none gets the name by its text.
fn declared_name(
    records: &[guion_model::RecordDefinition],
    name: &'static str,
) -> guion_model::RecordName {
    records
        .iter()
        .find(|record| record.name.as_str() == name)
        .map(|record| record.name.clone())
        .unwrap_or_else(|| guion_model::RecordName::immortal(name))
}

impl FileReaderRegistry {
    /// The name of the record a line is: the one `records` declares `SourceLine` with.
    pub fn line_record_name(
        &mut self,
        records: &[guion_model::RecordDefinition],
    ) -> guion_model::RecordName {
        self.line_record
            .get_or_insert_with(|| declared_name(records, "SourceLine"))
            .clone()
    }

    /// The name of the record a CSV row is: the one `records` declares `CsvRow` with.
    pub fn row_record_name(
        &mut self,
        records: &[guion_model::RecordDefinition],
    ) -> guion_model::RecordName {
        self.row_record
            .get_or_insert_with(|| declared_name(records, "CsvRow"))
            .clone()
    }

    pub fn new(max_file_bytes: usize, max_record_bytes: usize) -> Self {
        Self::with_buffer(max_file_bytes, max_record_bytes, 8192)
    }

    pub fn with_buffer(
        max_file_bytes: usize,
        max_record_bytes: usize,
        buffer_bytes: usize,
    ) -> Self {
        Self {
            owner: NEXT_OWNER.fetch_add(1, Ordering::Relaxed),
            next_id: 1,
            resources: BTreeMap::new(),
            writers: HashMap::new(),
            columns: HashMap::new(),
            closed: VecDeque::new(),
            max_file_bytes,
            max_record_bytes,
            buffer_bytes: buffer_bytes.max(1),
            line_record: None,
            row_record: None,
        }
    }

    fn open(&mut self, path: &Path, mode: ReaderMode) -> Result<FileReaderHandle, ReaderError> {
        let file = File::open(path).map_err(|error| {
            ReaderError::new(
                ReaderErrorKind::Io,
                format!("cannot open file: {error}"),
                0,
                0,
            )
        })?;
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or_else(|| {
            ReaderError::new(
                ReaderErrorKind::Limit,
                "reader handle space exhausted",
                0,
                0,
            )
        })?;
        self.resources.insert(
            id,
            ReaderResource {
                mode,
                reader: BufReader::with_capacity(self.buffer_bytes, file),
                bytes_read: 0,
                max_file_bytes: self.max_file_bytes,
                max_record_bytes: self.max_record_bytes,
                physical_line: 1,
                eof: false,
                failed: false,
                record: Vec::new(),
                last_field_count: 0,
            },
        );
        Ok(FileReaderHandle {
            owner: self.owner,
            id,
        })
    }

    pub fn open_lines(&mut self, path: impl AsRef<Path>) -> Result<FileReaderHandle, ReaderError> {
        self.open(path.as_ref(), ReaderMode::Lines)
    }

    pub fn open_csv(&mut self, path: impl AsRef<Path>) -> Result<FileReaderHandle, ReaderError> {
        self.open(path.as_ref(), ReaderMode::Csv)
    }

    fn get_mut(
        &mut self,
        handle: FileReaderHandle,
        mode: ReaderMode,
    ) -> Result<&mut ReaderResource, ReaderError> {
        if handle.owner != self.owner {
            return Err(ReaderError::new(
                ReaderErrorKind::ForeignOwner,
                "reader belongs to another runtime instance",
                0,
                0,
            ));
        }
        if let Some(resource) = self.resources.get_mut(&handle.id) {
            if resource.mode != mode {
                return Err(ReaderError::new(
                    ReaderErrorKind::Mode,
                    "reader operation does not match its open mode",
                    resource.physical_line,
                    0,
                ));
            }
            if resource.failed {
                return Err(ReaderError::new(
                    ReaderErrorKind::Stale,
                    "reader is unusable after a prior read error",
                    resource.physical_line,
                    0,
                ));
            }
            return Ok(resource);
        }
        let kind = if self.closed.contains(&handle.id) {
            ReaderErrorKind::Closed
        } else {
            ReaderErrorKind::Stale
        };
        Err(ReaderError::new(kind, "reader is closed or stale", 0, 0))
    }

    pub fn next_line(
        &mut self,
        handle: FileReaderHandle,
    ) -> Result<Option<SourceLine>, ReaderError> {
        let resource = self.get_mut(handle, ReaderMode::Lines)?;
        if resource.eof {
            return Ok(None);
        }
        let start_line = resource.physical_line;
        if let Some(line) = whole_buffered_line(resource) {
            return line.map(|text| {
                Some(SourceLine {
                    number: start_line,
                    text,
                })
            });
        }
        let mut bytes = std::mem::take(&mut resource.record);
        bytes.clear();
        read_bounded_record(resource, b'\n', &mut bytes)?;
        if bytes.is_empty() && resource.eof {
            return Ok(None);
        }
        resource.physical_line = resource
            .physical_line
            .saturating_add(bytes.iter().filter(|byte| **byte == b'\n').count());
        let mut content = bytes.as_slice();
        if let Some(rest) = content.strip_suffix(b"\n") {
            content = rest;
        }
        if let Some(rest) = content.strip_suffix(b"\r") {
            content = rest;
        }
        let text = std::str::from_utf8(content).map_err(|error| {
            resource.failed = true;
            ReaderError::new(
                ReaderErrorKind::InvalidUtf8,
                "line is not valid UTF-8",
                start_line,
                error.valid_up_to() + 1,
            )
        })?;
        let text = SharedText::from(text);
        resource.record = bytes;
        Ok(Some(SourceLine {
            number: start_line,
            text,
        }))
    }

    pub fn next_csv(&mut self, handle: FileReaderHandle) -> Result<Option<CsvRow>, CsvError> {
        let resource = self.get_mut(handle, ReaderMode::Csv).map_err(|error| {
            if error.kind == ReaderErrorKind::Mode {
                CsvError::Mode
            } else {
                CsvError::Reader(error)
            }
        })?;
        if resource.eof {
            return Ok(None);
        }
        let start_line = resource.physical_line;
        if let Some(fields) = read_plain_csv_record(resource) {
            return Ok(Some(CsvRow { start_line, fields }));
        }
        let record = read_csv_record(resource).map_err(CsvError::Reader)?;
        let Some(record) = record else {
            return Ok(None);
        };
        let mut record = record;
        if record.last() == Some(&b'\n') {
            record.pop();
            if record.last() == Some(&b'\r') {
                record.pop();
            }
        }
        let parsed = parse_csv_record(&record, start_line).map_err(|error| {
            resource.failed = true;
            CsvError::Malformed {
                line: error.0,
                column: error.1,
                message: error.2,
            }
        })?;
        Ok(Some(CsvRow {
            start_line,
            fields: parsed.into_iter().map(SharedText::from).collect(),
        }))
    }

    /// Registers a reader of columns that has read its header.
    pub fn open_columns(
        &mut self,
        reader: ColumnsReader<ColumnsSource>,
    ) -> Result<FileReaderHandle, ReaderError> {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or_else(|| {
            ReaderError::new(
                ReaderErrorKind::Limit,
                "reader handle space exhausted",
                0,
                0,
            )
        })?;
        self.columns.insert(id, reader);
        Ok(FileReaderHandle {
            owner: self.owner,
            id,
        })
    }

    /// The next `rows` rows of a column reader as columns, or `None` at the end.
    pub fn next_columns(
        &mut self,
        handle: FileReaderHandle,
        rows: usize,
        meter: &mut CsvMeter<'_>,
    ) -> Result<Option<Vec<ColumnData>>, NextColumnsError> {
        if handle.owner != self.owner {
            return Err(NextColumnsError::Reader(ReaderError::new(
                ReaderErrorKind::ForeignOwner,
                "reader belongs to another runtime instance",
                0,
                0,
            )));
        }
        if let Some(reader) = self.columns.get_mut(&handle.id) {
            return match reader.next_chunk(rows, meter) {
                Ok(chunk) => Ok(chunk),
                Err(error) => {
                    // A reader that failed reads nothing more.
                    self.columns.remove(&handle.id);
                    self.mark_closed(handle.id);
                    Err(NextColumnsError::Csv(error))
                }
            };
        }
        let kind = if self.closed.contains(&handle.id) {
            ReaderErrorKind::Closed
        } else if self.resources.contains_key(&handle.id) {
            ReaderErrorKind::Mode
        } else {
            ReaderErrorKind::Stale
        };
        Err(NextColumnsError::Reader(ReaderError::new(
            kind,
            "reader is closed, stale or not a column reader",
            0,
            0,
        )))
    }

    pub fn close(&mut self, handle: FileReaderHandle) -> Result<(), ReaderError> {
        if handle.owner != self.owner {
            return Err(ReaderError::new(
                ReaderErrorKind::ForeignOwner,
                "reader belongs to another runtime instance",
                0,
                0,
            ));
        }
        if let Some(resource) = self.resources.remove(&handle.id) {
            let _ = resource.mode;
            self.mark_closed(handle.id);
            return Ok(());
        }
        if self.columns.remove(&handle.id).is_some() {
            self.mark_closed(handle.id);
            return Ok(());
        }
        let kind = if self.closed.contains(&handle.id) {
            ReaderErrorKind::Closed
        } else {
            ReaderErrorKind::Stale
        };
        Err(ReaderError::new(kind, "reader is closed or stale", 0, 0))
    }

    /// Opens `path` for writing, creating it or truncating it.
    pub fn open_writer(&mut self, path: impl AsRef<Path>) -> Result<FileReaderHandle, ReaderError> {
        let file = File::create(path.as_ref()).map_err(|error| {
            ReaderError::new(
                ReaderErrorKind::Io,
                format!("cannot open file for writing: {error}"),
                0,
                0,
            )
        })?;
        self.register_writer(file)
    }

    /// Creates a piece file beside `destination` (the real file a write will replace: links are
    /// resolved by the caller): `NAME.part` and a random number, made with `O_CREAT | O_EXCL`
    /// (a taken name is retried, a link at it is never followed) and with the mode of the file
    /// that is there, or `0666` less the umask when there is none, so that it is never wider than
    /// the file it will become. The descriptor's device and inode are kept for `finish_piece`.
    pub fn create_piece(&mut self, destination: &Path) -> Result<FileReaderHandle, ReaderError> {
        let io_error = |message: String| ReaderError::new(ReaderErrorKind::Io, message, 0, 0);
        let Some(name) = destination.file_name() else {
            return Err(io_error("the path names no file".to_owned()));
        };
        let folder = destination.parent().unwrap_or_else(|| Path::new("."));
        let existing = match std::fs::metadata(destination) {
            Ok(metadata) if metadata.is_dir() => {
                return Err(io_error("cannot create file: it is a directory".to_owned()));
            }
            Ok(metadata) => Some(metadata),
            Err(_) => None,
        };
        // Windows has no Unix mode: the existing file only matters for the check above.
        #[cfg(not(unix))]
        let _ = &existing;
        let mut attempt = 0;
        let (file, path) = loop {
            let mut piece_name = name.to_os_string();
            piece_name.push(format!(".part{}", piece_number()));
            let path = folder.join(piece_name);
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
                // Created no wider than the file it becomes (the umask only narrows it).
                options.mode(existing.as_ref().map_or(0o666, |old| old.mode() & 0o7777));
            }
            match options.open(&path) {
                Ok(file) => break (file, path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists && attempt < 64 => {
                    attempt += 1;
                }
                Err(error) => {
                    return Err(ReaderError::new(
                        if error.kind() == std::io::ErrorKind::AlreadyExists {
                            ReaderErrorKind::Exists
                        } else {
                            ReaderErrorKind::Io
                        },
                        format!("cannot create file: {error}"),
                        0,
                        0,
                    ));
                }
            }
        };
        #[cfg(unix)]
        if let Some(old) = &existing {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};
            // The umask may have narrowed the mode: the file that is there keeps exactly its own.
            if let Err(error) =
                file.set_permissions(std::fs::Permissions::from_mode(old.mode() & 0o7777))
            {
                let _ = std::fs::remove_file(&path);
                return Err(io_error(format!(
                    "cannot set the mode of the piece: {error}"
                )));
            }
        }
        let identity = file.metadata().ok().and_then(|m| file_identity(&m));
        match self.register_writer(file) {
            Ok(handle) => {
                if let Some(resource) = self.writers.get_mut(&handle.id) {
                    resource.piece = Some(PieceFile {
                        path,
                        destination: destination.to_path_buf(),
                        identity,
                    });
                }
                Ok(handle)
            }
            Err(error) => {
                let _ = std::fs::remove_file(&path);
                Err(error)
            }
        }
    }

    /// Ends a piece file. With `keep` the writer is flushed and closed, the piece's name is
    /// checked to be the file that was made (the same device and inode, and not a link), and the
    /// piece is renamed over the destination; a name that is not ours is left alone and is an
    /// error. Without `keep` the writer is closed and the piece removed (when it is still ours).
    pub fn finish_piece(
        &mut self,
        handle: FileReaderHandle,
        keep: bool,
    ) -> Result<(), ReaderError> {
        if handle.owner != self.owner {
            return Err(ReaderError::new(
                ReaderErrorKind::ForeignOwner,
                "writer belongs to another runtime instance",
                0,
                0,
            ));
        }
        let Some(mut resource) = self.writers.remove(&handle.id) else {
            let kind = if self.closed.contains(&handle.id) {
                ReaderErrorKind::Closed
            } else {
                ReaderErrorKind::Stale
            };
            return Err(ReaderError::new(kind, "writer is closed or stale", 0, 0));
        };
        self.mark_closed(handle.id);
        let Some(piece) = resource.piece.take() else {
            return Err(ReaderError::new(
                ReaderErrorKind::Mode,
                "the writer is not a piece file",
                0,
                0,
            ));
        };
        let io_error = |message: String| ReaderError::new(ReaderErrorKind::Io, message, 0, 0);
        let still_ours = || match std::fs::symlink_metadata(&piece.path) {
            Ok(metadata) => {
                metadata.file_type().is_file()
                    && piece
                        .identity
                        .is_none_or(|identity| file_identity(&metadata) == Some(identity))
            }
            Err(_) => false,
        };
        let remove_if_ours = || {
            if still_ours() {
                let _ = std::fs::remove_file(&piece.path);
            }
        };
        let flushed = if resource.failed {
            Err(io_error(
                "an earlier write failed, so the file may be incomplete".to_owned(),
            ))
        } else {
            resource
                .writer
                .flush()
                .map_err(|error| io_error(format!("cannot write: {error}")))
        };
        drop(resource);
        if !keep {
            remove_if_ours();
            return Ok(());
        }
        if let Err(error) = flushed {
            remove_if_ours();
            return Err(error);
        }
        if !still_ours() {
            return Err(io_error(format!(
                "the piece file `{}` is no longer the file that was written; it was left alone",
                piece.path.display()
            )));
        }
        if let Err(error) = std::fs::rename(&piece.path, &piece.destination) {
            remove_if_ours();
            return Err(io_error(format!("cannot replace the file: {error}")));
        }
        Ok(())
    }

    fn register_writer(&mut self, file: File) -> Result<FileReaderHandle, ReaderError> {
        let id = self.next_id;
        self.next_id = self.next_id.checked_add(1).ok_or_else(|| {
            ReaderError::new(
                ReaderErrorKind::Limit,
                "writer handle space exhausted",
                0,
                0,
            )
        })?;
        self.writers.insert(
            id,
            WriterResource {
                writer: BufWriter::with_capacity(FILE_WRITER_BUFFER_BYTES, file),
                bytes_written: 0,
                failed: false,
                piece: None,
            },
        );
        Ok(FileReaderHandle {
            owner: self.owner,
            id,
        })
    }

    fn writer_mut(&mut self, handle: FileReaderHandle) -> Result<&mut WriterResource, ReaderError> {
        if handle.owner != self.owner {
            return Err(ReaderError::new(
                ReaderErrorKind::ForeignOwner,
                "writer belongs to another runtime instance",
                0,
                0,
            ));
        }
        if self.writers.contains_key(&handle.id) {
            let resource = self.writers.get_mut(&handle.id).expect("checked above");
            if resource.failed {
                return Err(ReaderError::new(
                    ReaderErrorKind::Stale,
                    "writer is unusable after a prior write error",
                    0,
                    0,
                ));
            }
            return Ok(resource);
        }
        let kind = if self.closed.contains(&handle.id) {
            ReaderErrorKind::Closed
        } else {
            ReaderErrorKind::Stale
        };
        Err(ReaderError::new(kind, "writer is closed or stale", 0, 0))
    }

    /// Appends `text` to the writer's file. One call may write at most `max_bytes`, as one
    /// whole-file write may; text over it is not written and the error is `Limit`. The file as a
    /// whole has no limit, as a reader's file has none.
    pub fn write(
        &mut self,
        handle: FileReaderHandle,
        text: &str,
        max_bytes: usize,
    ) -> Result<(), ReaderError> {
        self.write_bytes(handle, text.as_bytes(), max_bytes)
    }

    /// Appends `data` to the writer's file, with the limit `write` has.
    pub fn write_bytes(
        &mut self,
        handle: FileReaderHandle,
        text: &[u8],
        max_bytes: usize,
    ) -> Result<(), ReaderError> {
        let resource = self.writer_mut(handle)?;
        if text.len() > max_bytes {
            return Err(ReaderError::new(
                ReaderErrorKind::Limit,
                "file content exceeds the configured byte limit",
                0,
                0,
            ));
        }
        let next_total = resource.bytes_written.saturating_add(text.len());
        if let Err(error) = resource.writer.write_all(text) {
            resource.failed = true;
            return Err(ReaderError::new(
                ReaderErrorKind::Io,
                format!("cannot write: {error}"),
                0,
                0,
            ));
        }
        resource.bytes_written = next_total;
        Ok(())
    }

    /// Flushes and closes the writer. The writer is closed even when the flush fails.
    pub fn close_writer(&mut self, handle: FileReaderHandle) -> Result<(), ReaderError> {
        if handle.owner != self.owner {
            return Err(ReaderError::new(
                ReaderErrorKind::ForeignOwner,
                "writer belongs to another runtime instance",
                0,
                0,
            ));
        }
        if let Some(mut resource) = self.writers.remove(&handle.id) {
            self.mark_closed(handle.id);
            if resource.failed {
                return Err(ReaderError::new(
                    ReaderErrorKind::Io,
                    "an earlier write failed, so the file may be incomplete",
                    0,
                    0,
                ));
            }
            return resource.writer.flush().map_err(|error| {
                ReaderError::new(ReaderErrorKind::Io, format!("cannot write: {error}"), 0, 0)
            });
        }
        let kind = if self.closed.contains(&handle.id) {
            ReaderErrorKind::Closed
        } else {
            ReaderErrorKind::Stale
        };
        Err(ReaderError::new(kind, "writer is closed or stale", 0, 0))
    }

    pub fn close_all(&mut self) {
        let handles = std::mem::take(&mut self.resources)
            .into_keys()
            .collect::<Vec<_>>();
        for id in handles {
            self.mark_closed(id);
        }
        let columns = self.columns.drain().map(|(id, _)| id).collect::<Vec<_>>();
        for id in columns {
            self.mark_closed(id);
        }
        let writers = self.writers.drain().collect::<Vec<_>>();
        for (id, mut resource) in writers {
            // Best effort: a program that never closed its writer has no way to see this error.
            let _ = resource.writer.flush();
            self.mark_closed(id);
        }
    }

    fn mark_closed(&mut self, id: u64) {
        self.closed.push_back(id);
        while self.closed.len() > CLOSED_HANDLE_HISTORY {
            self.closed.pop_front();
        }
    }

    pub fn open_count(&self) -> usize {
        self.resources.len() + self.writers.len() + self.columns.len()
    }
}

/// The common line: all of it, with its newline, already in the read buffer and within the
/// limits. Its text is made straight from the buffer. `None` consumes nothing, and the general
/// reader takes the line from there with the same result.
fn whole_buffered_line(resource: &mut ReaderResource) -> Option<Result<SharedText, ReaderError>> {
    let available = resource.reader.fill_buf().ok()?;
    let newline = guion_bytes_search::find_byte(b'\n', available)?;
    let take = newline + 1;
    let next_total = resource.bytes_read.saturating_add(take);
    if next_total > resource.max_file_bytes || take > resource.max_record_bytes {
        return None;
    }
    let content = &available[..newline];
    let content = content.strip_suffix(b"\r").unwrap_or(content);
    let text = match SharedText::from_ascii(content) {
        Some(text) => Ok(text),
        None => std::str::from_utf8(content)
            .map(SharedText::from)
            .map_err(|error| error.valid_up_to() + 1),
    };
    resource.reader.consume(take);
    resource.bytes_read = next_total;
    let start_line = resource.physical_line;
    resource.physical_line = start_line.saturating_add(1);
    Some(text.map_err(|column| {
        resource.failed = true;
        ReaderError::new(
            ReaderErrorKind::InvalidUtf8,
            "line is not valid UTF-8",
            start_line,
            column,
        )
    }))
}

fn read_bounded_record(
    resource: &mut ReaderResource,
    delimiter: u8,
    output: &mut Vec<u8>,
) -> Result<(), ReaderError> {
    loop {
        let available = resource
            .reader
            .fill_buf()
            .map_err(|error| io_error(error, resource.physical_line))?;
        if available.is_empty() {
            resource.eof = true;
            break;
        }
        let take = guion_bytes_search::find_byte(delimiter, available)
            .map_or(available.len(), |position| position + 1);
        let next_total = resource.bytes_read.saturating_add(take);
        let next_record = output.len().saturating_add(take);
        if next_total > resource.max_file_bytes || next_record > resource.max_record_bytes {
            resource.failed = true;
            return Err(ReaderError::new(
                ReaderErrorKind::Limit,
                "reader byte or record limit exceeded",
                resource.physical_line,
                0,
            ));
        }
        output.extend_from_slice(&available[..take]);
        let found_delimiter = available[take - 1] == delimiter;
        resource.reader.consume(take);
        resource.bytes_read = next_total;
        if found_delimiter {
            break;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CsvState {
    Start,
    Unquoted,
    Quoted,
    AfterQuote,
    AfterQuoteCr,
}

/// The common record: complete in the read buffer, valid UTF-8, within the limits, with no
/// quote or inner carriage return. Its fields are exactly the comma-separated pieces. Returns
/// None without consuming anything otherwise, and the general reader takes it from there.
fn read_plain_csv_record(resource: &mut ReaderResource) -> Option<Vec<SharedText>> {
    let available = resource.reader.fill_buf().ok()?;
    let newline = guion_bytes_search::find_byte(b'\n', available)?;
    let consumed = newline + 1;
    if resource.bytes_read.saturating_add(consumed) > resource.max_file_bytes
        || consumed > resource.max_record_bytes
    {
        return None;
    }
    let line = &available[..newline];
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if guion_bytes_search::find_byte2(b'"', b'\r', line).is_some() {
        return None;
    }
    let line = std::str::from_utf8(line).ok()?;
    let mut fields = Vec::with_capacity(resource.last_field_count);
    let mut field_start = 0;
    for comma in guion_bytes_search::find_byte_iter(b',', line.as_bytes()) {
        fields.push(SharedText::from(&line[field_start..comma]));
        field_start = comma + 1;
    }
    fields.push(SharedText::from(&line[field_start..]));
    resource.last_field_count = fields.len();
    resource.reader.consume(consumed);
    resource.bytes_read += consumed;
    resource.physical_line = resource.physical_line.saturating_add(1);
    Some(fields)
}

pub(super) fn read_csv_record(
    resource: &mut ReaderResource,
) -> Result<Option<Vec<u8>>, ReaderError> {
    let mut output = Vec::new();
    let mut state = CsvState::Start;
    let mut newlines = 0usize;
    loop {
        let available = resource
            .reader
            .fill_buf()
            .map_err(|error| io_error(error, resource.physical_line))?;
        if available.is_empty() {
            resource.eof = true;
            if output.is_empty() {
                return Ok(None);
            }
            resource.physical_line = resource.physical_line.saturating_add(newlines);
            return Ok(Some(output));
        }
        let mut consumed = 0usize;
        let mut end_record = false;
        for byte in available.iter().copied() {
            consumed += 1;
            match state {
                CsvState::Start => match byte {
                    b'"' => state = CsvState::Quoted,
                    b',' => {}
                    b'\n' => {
                        end_record = true;
                        newlines += 1;
                    }
                    _ => state = CsvState::Unquoted,
                },
                CsvState::Unquoted => match byte {
                    b',' => state = CsvState::Start,
                    b'\n' => {
                        end_record = true;
                        newlines += 1;
                    }
                    _ => {}
                },
                CsvState::Quoted => {
                    if byte == b'"' {
                        state = CsvState::AfterQuote
                    } else if byte == b'\n' {
                        newlines += 1;
                    }
                }
                CsvState::AfterQuote => match byte {
                    b'"' => state = CsvState::Quoted,
                    b',' => state = CsvState::Start,
                    b'\r' => state = CsvState::AfterQuoteCr,
                    b'\n' => {
                        end_record = true;
                        newlines += 1;
                    }
                    _ => state = CsvState::Unquoted,
                },
                CsvState::AfterQuoteCr => {
                    if byte == b'\n' {
                        end_record = true;
                        newlines += 1;
                    } else {
                        state = CsvState::Unquoted
                    }
                }
            }
            if end_record {
                break;
            }
        }
        if resource.bytes_read.saturating_add(consumed) > resource.max_file_bytes
            || output.len().saturating_add(consumed) > resource.max_record_bytes
        {
            resource.failed = true;
            return Err(ReaderError::new(
                ReaderErrorKind::Limit,
                "CSV file or record limit exceeded",
                resource.physical_line + newlines,
                0,
            ));
        }
        output.extend_from_slice(&available[..consumed]);
        resource.reader.consume(consumed);
        resource.bytes_read += consumed;
        if end_record {
            resource.physical_line = resource.physical_line.saturating_add(newlines);
            return Ok(Some(output));
        }
    }
}

fn parse_csv_record(
    bytes: &[u8],
    start_line: usize,
) -> Result<Vec<String>, (usize, usize, String)> {
    let text = std::str::from_utf8(bytes).map_err(|error| {
        (
            start_line,
            error.valid_up_to() + 1,
            "CSV data is not valid UTF-8".to_owned(),
        )
    })?;
    let mut fields = Vec::new();
    let mut field = String::new();
    let mut chars = text.char_indices().peekable();
    let mut state = CsvState::Start;
    while let Some((index, character)) = chars.next() {
        match state {
            CsvState::Start => match character {
                '"' => state = CsvState::Quoted,
                ',' => fields.push(String::new()),
                '\n' => break,
                '\r' if chars.peek().is_none() => break,
                _ => {
                    field.push(character);
                    state = CsvState::Unquoted;
                }
            },
            CsvState::Unquoted => match character {
                '"' => {
                    return Err((
                        start_line,
                        index + 1,
                        "quote inside unquoted CSV field".into(),
                    ));
                }
                ',' => {
                    fields.push(std::mem::take(&mut field));
                    state = CsvState::Start;
                }
                '\n' => break,
                _ => field.push(character),
            },
            CsvState::Quoted => match character {
                '"' if chars.peek().is_some_and(|(_, next)| *next == '"') => {
                    chars.next();
                    field.push('"');
                }
                '"' => state = CsvState::AfterQuote,
                _ => field.push(character),
            },
            CsvState::AfterQuote => match character {
                ',' => {
                    fields.push(std::mem::take(&mut field));
                    state = CsvState::Start;
                }
                '\n' => break,
                '\r' if chars.peek().is_none() => break,
                _ => {
                    return Err((
                        start_line,
                        index + 1,
                        "unexpected character after closing CSV quote".into(),
                    ));
                }
            },
            CsvState::AfterQuoteCr => unreachable!(),
        }
    }
    if state == CsvState::Quoted {
        return Err((
            start_line,
            text.len() + 1,
            "unterminated quoted CSV field".into(),
        ));
    }
    fields.push(field);
    Ok(fields)
}

pub(super) fn io_error(error: io::Error, line: usize) -> ReaderError {
    ReaderError::new(
        ReaderErrorKind::Io,
        format!("file read failed: {error}"),
        line,
        0,
    )
}
