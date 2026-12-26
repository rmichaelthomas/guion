//! Reading flat Parquet files into typed columns.

use super::crypto::{self, FileCrypto, Module};
use super::encoding::{self as enc, Values};
use super::metadata::{self as md, FileMetaData, LogicalType, SchemaElement, TimeUnit};
use super::{Column, Failure, Field, Keys, Kind, Meter};
use crate::stdlib_data::csv_columns::Dictionary;
use guion_vm_core::compress::{gunzip_into, zstd_decompress};
use guion_vm_core::{lz4, snappy};
use std::borrow::Cow;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

const MAGIC: &[u8; 4] = b"PAR1";
const ENCRYPTED_MAGIC: &[u8; 4] = b"PARE";
/// What a row of a read column costs beyond its value: the validity byte.
const VALID_BYTES: usize = 1;
/// The deepest group nesting the schema walk follows.
const MAX_SCHEMA_DEPTH: usize = 64;

// ---- sources ----------------------------------------------------------------------------

pub enum Source<'a> {
    File {
        file: File,
        len: u64,
    },
    Bytes(&'a [u8]),
    /// A file several threads read at once, each at its own positions.
    Shared {
        file: &'a File,
        len: u64,
    },
}

impl<'a> Source<'a> {
    pub fn open(path: &std::path::Path) -> Result<Source<'static>, Failure> {
        let file = File::open(path).map_err(|error| Failure::Io(error, "open"))?;
        let metadata = file
            .metadata()
            .map_err(|error| Failure::Io(error, "inspect"))?;
        if !metadata.is_file() {
            return Err(Failure::Io(
                std::io::Error::other("it is not a regular file"),
                "read",
            ));
        }
        Ok(Source::File {
            file,
            len: metadata.len(),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn len(&self) -> u64 {
        match self {
            Source::File { len, .. } | Source::Shared { len, .. } => *len,
            Source::Bytes(bytes) => bytes.len() as u64,
        }
    }

    pub(super) fn read(&mut self, offset: u64, length: usize) -> Result<Cow<'_, [u8]>, Failure> {
        let end = offset
            .checked_add(length as u64)
            .filter(|end| *end <= self.len())
            .ok_or_else(|| Failure::format("a read reaches past the end of the file"))?;
        match self {
            Source::Bytes(bytes) => Ok(Cow::Borrowed(&bytes[offset as usize..end as usize])),
            Source::File { file, .. } => {
                let mut buffer = vec![0u8; length];
                file.seek(SeekFrom::Start(offset))?;
                file.read_exact(&mut buffer)?;
                Ok(Cow::Owned(buffer))
            }
            Source::Shared { file, .. } => {
                let mut buffer = vec![0u8; length];
                read_at(file, &mut buffer, offset)?;
                Ok(Cow::Owned(buffer))
            }
        }
    }
}

#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buffer, offset)
}

#[cfg(windows)]
fn read_at(file: &File, mut buffer: &mut [u8], mut offset: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileExt;
    while !buffer.is_empty() {
        match file.seek_read(buffer, offset)? {
            0 => return Err(std::io::ErrorKind::UnexpectedEof.into()),
            read => {
                buffer = &mut buffer[read..];
                offset += read as u64;
            }
        }
    }
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn read_at(mut file: &File, buffer: &mut [u8], offset: u64) -> std::io::Result<()> {
    file.seek(SeekFrom::Start(offset))?;
    file.read_exact(buffer)
}

/// A file's footer, and what is known of its encryption.
pub struct Footer {
    pub meta: FileMetaData,
    pub crypto: Option<FileCrypto>,
}

/// Whether two byte strings are equal, taking the same time wherever they differ.
fn same_bytes(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    std::hint::black_box(difference) == 0
}

/// Reads and checks the footer of a file. An encrypted footer is opened with the footer key; a
/// plaintext footer of a file with encrypted columns is read as it is, and its signature is
/// checked when the footer key is given.
pub fn read_footer(
    source: &mut Source<'_>,
    meter: &mut Meter<'_>,
    keys: &Keys,
) -> Result<Footer, Failure> {
    let length = source.len();
    if length < 12 {
        return Err(Failure::format(format!(
            "the file is {length} bytes, too short to be a Parquet file"
        )));
    }
    let head = source.read(0, 4)?.into_owned();
    if head != MAGIC && head != ENCRYPTED_MAGIC {
        return Err(Failure::format("the file does not begin with PAR1"));
    }
    let tail = source.read(length - 8, 8)?.into_owned();
    if &tail[4..] != MAGIC && &tail[4..] != ENCRYPTED_MAGIC {
        return Err(Failure::format(
            "the file does not end with PAR1: it may be cut short",
        ));
    }
    let encrypted_footer = &tail[4..] == ENCRYPTED_MAGIC;
    if head[..] != tail[4..] {
        return Err(Failure::format(
            "the file begins and ends with different magic numbers",
        ));
    }
    let footer = u64::from(u32::from_le_bytes(
        tail[..4].try_into().expect("four bytes"),
    ));
    if footer > length - 12 {
        return Err(Failure::format(format!(
            "the footer claims {footer} bytes in a file of {length}"
        )));
    }
    // Decoded metadata is several times the size of its encoding.
    let held = (footer as usize).saturating_mul(8);
    meter.take(held)?;
    let result = (|| -> Result<Footer, Failure> {
        let bytes = source.read(length - 8 - footer, footer as usize)?;
        let decode = |bytes: &[u8]| {
            md::read_file_metadata(bytes)
                .map_err(|error| Failure::format(format!("the footer does not decode: {error}")))
        };
        if encrypted_footer {
            let (algorithm, _key_metadata, used) =
                md::read_file_crypto_metadata(&bytes).map_err(|error| {
                    Failure::format(format!(
                        "the footer's crypto metadata does not decode: {error}"
                    ))
                })?;
            let crypto = FileCrypto::new(&algorithm, keys)?;
            let Some(key) = crypto.footer_key.clone() else {
                return Err(Failure::key(
                    "the file's footer is encrypted: give the footer key (`footer_key` in the keys)",
                ));
            };
            crypto.check_prefix()?;
            let (module, _) = crypto::framed(&bytes[used..])?;
            let plain = crypto::gcm_open(
                &key,
                &crypto.aad(Module::Footer, 0, 0, None),
                module,
                "the footer",
            )?;
            return Ok(Footer {
                meta: decode(&plain)?,
                crypto: Some(crypto),
            });
        }
        let meta = decode(&bytes)?;
        let crypto = match &meta.encryption {
            None => {
                // Keys for a file that says nothing about encryption would be ignored; reading it
                // anyway would let anyone who can replace an encrypted file with a plaintext one
                // feed the reader data it never authenticated. parquet-mr and Arrow C++ refuse.
                if !keys.is_empty() {
                    return Err(Failure::key(
                        "keys were given, but this file is not encrypted (it has no encryption metadata); an encrypted file may have been replaced by a plaintext one",
                    ));
                }
                None
            }
            Some(algorithm) => {
                let crypto = FileCrypto::new(algorithm, keys)?;
                if let Some(key) = &crypto.footer_key {
                    // The footer is followed by a 28-byte signature: nonce and GCM tag.
                    crypto.check_prefix()?;
                    if bytes.len() < 28 {
                        return Err(Failure::format(
                            "a signed footer is shorter than its signature",
                        ));
                    }
                    let (body, signature) = bytes.split_at(bytes.len() - 28);
                    let expected = guion_crypto::aes_gcm_encrypt(
                        key,
                        &signature[..12],
                        &crypto.aad(Module::Footer, 0, 0, None),
                        body,
                    )
                    .map_err(|error| Failure::key(error.message))?;
                    if !same_bytes(&expected[expected.len() - 16..], &signature[12..]) {
                        return Err(Failure::key(
                            "the footer's signature does not verify: the footer key, the AAD prefix or the file is wrong",
                        ));
                    }
                }
                Some(crypto)
            }
        };
        Ok(Footer { meta, crypto })
    })();
    meter.give(held);
    result
}

// ---- schema -----------------------------------------------------------------------------

pub struct Leaf {
    pub physical: i32,
    pub type_length: usize,
    pub max_def: u32,
    pub max_rep: u32,
    pub element: usize,
}

pub struct Top {
    pub name: String,
    pub element: usize,
    pub leaves: std::ops::Range<usize>,
    pub nested: bool,
    pub optional: bool,
}

pub struct Layout {
    pub tops: Vec<Top>,
    pub leaves: Vec<Leaf>,
}

fn walk(
    schema: &[SchemaElement],
    index: usize,
    depth: usize,
    mut definition: u32,
    mut repetition: u32,
    leaves: &mut Vec<Leaf>,
) -> Result<usize, Failure> {
    if depth > MAX_SCHEMA_DEPTH {
        return Err(Failure::format(format!(
            "the schema nests more than {MAX_SCHEMA_DEPTH} groups deep"
        )));
    }
    let element = &schema[index];
    match element.repetition {
        Some(md::OPTIONAL) => definition += 1,
        Some(md::REPEATED) => {
            definition += 1;
            repetition += 1;
        }
        _ => {}
    }
    let children = element.num_children.unwrap_or(0);
    if children < 0 {
        return Err(Failure::format(format!(
            "the schema element `{}` has a negative child count",
            element.name
        )));
    }
    if children > 0 {
        let mut next = index + 1;
        for _ in 0..children {
            if next >= schema.len() {
                return Err(Failure::format(
                    "the schema ends before every group has its children",
                ));
            }
            next = walk(schema, next, depth + 1, definition, repetition, leaves)?;
        }
        Ok(next)
    } else if let Some(physical) = element.physical {
        let type_length = element.type_length.unwrap_or(0).max(0) as usize;
        leaves.push(Leaf {
            physical,
            type_length,
            max_def: definition,
            max_rep: repetition,
            element: index,
        });
        Ok(index + 1)
    } else {
        Ok(index + 1)
    }
}

pub fn parse_layout(meta: &FileMetaData) -> Result<Layout, Failure> {
    let schema = &meta.schema;
    let Some(root) = schema.first() else {
        return Err(Failure::format("the schema is empty"));
    };
    let children = root.num_children.unwrap_or(0);
    if children < 0 {
        return Err(Failure::format(
            "the schema root has a negative child count",
        ));
    }
    let mut layout = Layout {
        tops: Vec::new(),
        leaves: Vec::new(),
    };
    let mut index = 1usize;
    for _ in 0..children {
        if index >= schema.len() {
            return Err(Failure::format(
                "the schema ends before the root has its children",
            ));
        }
        let start = layout.leaves.len();
        let element = &schema[index];
        let top_index = index;
        index = walk(schema, index, 0, 0, 0, &mut layout.leaves)?;
        let leaves = start..layout.leaves.len();
        let group = element.num_children.unwrap_or(0) > 0 || element.physical.is_none();
        let repeated = leaves.clone().any(|leaf| layout.leaves[leaf].max_rep > 0);
        layout.tops.push(Top {
            name: element.name.clone(),
            element: top_index,
            nested: group || repeated,
            optional: element.repetition != Some(md::REQUIRED),
            leaves,
        });
    }
    if index != schema.len() {
        return Err(Failure::format("the schema holds elements no group claims"));
    }
    let chunks_per_group = layout.leaves.len();
    for group in &meta.row_groups {
        if group.columns.len() != chunks_per_group {
            return Err(Failure::format(format!(
                "a row group has {} column chunks for {} columns",
                group.columns.len(),
                chunks_per_group
            )));
        }
    }
    Ok(layout)
}

/// How the values of one physical column are turned into a frames column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Conv {
    Bool,
    Signed32,
    Unsigned32,
    Signed64,
    Unsigned64,
    Float32,
    Float64,
    Date,
    Timestamp(TimeUnit),
    Time(TimeUnit),
    Int96,
    Decimal {
        scale: i32,
    },
    Float16,
    Uuid,
    /// Text with an annotation: invalid UTF-8 is an error in the value.
    Text,
    /// Binary with no annotation: text when every value is UTF-8.
    Binary,
}

impl Conv {
    /// The unit a timestamp column is stored in, as the code a column carries in `offsets`: 1 for milliseconds, 3 for
    /// nanoseconds (an INT96 value holds nanoseconds), 0 for microseconds and everything that is not a timestamp. The
    /// column's `ints` stay in microseconds (rounded down), and `codes` hold the nanoseconds below the microsecond.
    pub(super) fn unit_code(self) -> i64 {
        match self {
            Conv::Timestamp(TimeUnit::Millis) => 1,
            Conv::Timestamp(TimeUnit::Nanos) | Conv::Int96 => 3,
            // A time of day is an `i64` column whose `offsets` say so: 12 for microseconds (milliseconds are scaled to them),
            // 13 for nanoseconds, which `codes` complete as for a timestamp.
            Conv::Time(TimeUnit::Nanos) => 13,
            Conv::Time(_) => 12,
            _ => 0,
        }
    }

    pub(super) fn kind(self) -> Kind {
        match self {
            Conv::Bool => Kind::Bool,
            Conv::Signed32
            | Conv::Unsigned32
            | Conv::Signed64
            | Conv::Unsigned64
            | Conv::Time(_) => Kind::I64,
            Conv::Float32 | Conv::Float64 | Conv::Decimal { .. } | Conv::Float16 => Kind::F64,
            Conv::Date | Conv::Timestamp(_) | Conv::Int96 => Kind::Timestamp,
            Conv::Uuid | Conv::Text | Conv::Binary => Kind::Text,
        }
    }
}

/// The conversion for a leaf, or the reason it has none.
pub(super) fn conversion(leaf: &Leaf, element: &SchemaElement) -> Result<Conv, String> {
    let physical = leaf.physical;
    let name = md::physical_name(physical);
    let logical = element.logical.as_ref();
    let converted = element.converted;
    let bad = |what: &str| Err(format!("{what} cannot be stored in a {name} column"));
    // The logical type decides; the older converted type fills in when there is none.
    if let Some(logical) = logical {
        return match (logical, physical) {
            (LogicalType::String | LogicalType::Enum | LogicalType::Json, md::BYTE_ARRAY) => {
                Ok(Conv::Text)
            }
            (LogicalType::Integer { bits, signed }, md::INT32) => match (bits, signed) {
                (8 | 16 | 32, true) => Ok(Conv::Signed32),
                (8 | 16 | 32, false) => Ok(Conv::Unsigned32),
                _ => bad("an integer of that width"),
            },
            (LogicalType::Integer { bits, signed }, md::INT64) => match (bits, signed) {
                (64, true) => Ok(Conv::Signed64),
                (64, false) => Ok(Conv::Unsigned64),
                _ => bad("an integer of that width"),
            },
            (LogicalType::Date, md::INT32) => Ok(Conv::Date),
            (LogicalType::Timestamp { unit, .. }, md::INT64) => Ok(Conv::Timestamp(*unit)),
            (LogicalType::Time { unit, .. }, md::INT32 | md::INT64) => Ok(Conv::Time(*unit)),
            (
                LogicalType::Decimal { scale, .. },
                md::INT32 | md::INT64 | md::BYTE_ARRAY | md::FIXED_LEN_BYTE_ARRAY,
            ) => Ok(Conv::Decimal { scale: *scale }),
            (LogicalType::Uuid, md::FIXED_LEN_BYTE_ARRAY) if leaf.type_length == 16 => {
                Ok(Conv::Uuid)
            }
            (LogicalType::Float16, md::FIXED_LEN_BYTE_ARRAY) if leaf.type_length == 2 => {
                Ok(Conv::Float16)
            }
            (LogicalType::Bson, _) => Err("BSON values have no frames kind".into()),
            (LogicalType::Unknown, _) => Err("a column of only nulls (UNKNOWN) has no kind".into()),
            (LogicalType::Other(_), _) | (LogicalType::Map | LogicalType::List, _) => Err(format!(
                "the logical type {} is not supported",
                logical.describe()
            )),
            (other, _) => bad(&other.describe()),
        };
    }
    if let Some(converted) = converted {
        return match (converted, physical) {
            (md::CONVERTED_UTF8 | md::CONVERTED_ENUM | md::CONVERTED_JSON, md::BYTE_ARRAY) => {
                Ok(Conv::Text)
            }
            (md::CONVERTED_INT_8 | md::CONVERTED_INT_16 | md::CONVERTED_INT_32, md::INT32) => {
                Ok(Conv::Signed32)
            }
            (md::CONVERTED_UINT_8 | md::CONVERTED_UINT_16 | md::CONVERTED_UINT_32, md::INT32) => {
                Ok(Conv::Unsigned32)
            }
            (md::CONVERTED_INT_64, md::INT64) => Ok(Conv::Signed64),
            (md::CONVERTED_UINT_64, md::INT64) => Ok(Conv::Unsigned64),
            (md::CONVERTED_DATE, md::INT32) => Ok(Conv::Date),
            (md::CONVERTED_TIMESTAMP_MILLIS, md::INT64) => Ok(Conv::Timestamp(TimeUnit::Millis)),
            (md::CONVERTED_TIMESTAMP_MICROS, md::INT64) => Ok(Conv::Timestamp(TimeUnit::Micros)),
            (md::CONVERTED_TIME_MILLIS, md::INT32) => Ok(Conv::Time(TimeUnit::Millis)),
            (md::CONVERTED_TIME_MICROS, md::INT64) => Ok(Conv::Time(TimeUnit::Micros)),
            (
                md::CONVERTED_DECIMAL,
                md::INT32 | md::INT64 | md::BYTE_ARRAY | md::FIXED_LEN_BYTE_ARRAY,
            ) => Ok(Conv::Decimal {
                scale: element.scale.unwrap_or(0),
            }),
            (md::CONVERTED_BSON, _) => Err("BSON values have no frames kind".into()),
            (md::CONVERTED_INTERVAL, _) => Err("INTERVAL values have no frames kind".into()),
            (md::CONVERTED_MAP | md::CONVERTED_MAP_KEY_VALUE | md::CONVERTED_LIST, _) => {
                Err("maps and lists are nested".into())
            }
            (other, _) => bad(&format!("the converted type {other}")),
        };
    }
    Ok(match physical {
        md::BOOLEAN => Conv::Bool,
        md::INT32 => Conv::Signed32,
        md::INT64 => Conv::Signed64,
        md::INT96 => Conv::Int96,
        md::FLOAT => Conv::Float32,
        md::DOUBLE => Conv::Float64,
        md::BYTE_ARRAY | md::FIXED_LEN_BYTE_ARRAY => Conv::Binary,
        other => return Err(format!("the physical type {other} is not known")),
    })
}

fn describe_logical(element: &SchemaElement) -> String {
    if let Some(logical) = &element.logical {
        return logical.describe();
    }
    match element.converted {
        None => String::new(),
        Some(md::CONVERTED_UTF8) => "STRING".into(),
        Some(md::CONVERTED_MAP | md::CONVERTED_MAP_KEY_VALUE) => "MAP".into(),
        Some(md::CONVERTED_LIST) => "LIST".into(),
        Some(md::CONVERTED_ENUM) => "ENUM".into(),
        Some(md::CONVERTED_DECIMAL) => format!(
            "DECIMAL({},{})",
            element.precision.unwrap_or(0),
            element.scale.unwrap_or(0)
        ),
        Some(md::CONVERTED_DATE) => "DATE".into(),
        Some(md::CONVERTED_TIME_MILLIS) => "TIME(MILLIS,true)".into(),
        Some(md::CONVERTED_TIME_MICROS) => "TIME(MICROS,true)".into(),
        Some(md::CONVERTED_TIMESTAMP_MILLIS) => "TIMESTAMP(MILLIS,true)".into(),
        Some(md::CONVERTED_TIMESTAMP_MICROS) => "TIMESTAMP(MICROS,true)".into(),
        Some(md::CONVERTED_UINT_8) => "INT(8,false)".into(),
        Some(md::CONVERTED_UINT_16) => "INT(16,false)".into(),
        Some(md::CONVERTED_UINT_32) => "INT(32,false)".into(),
        Some(md::CONVERTED_UINT_64) => "INT(64,false)".into(),
        Some(md::CONVERTED_INT_8) => "INT(8,true)".into(),
        Some(md::CONVERTED_INT_16) => "INT(16,true)".into(),
        Some(md::CONVERTED_INT_32) => "INT(32,true)".into(),
        Some(md::CONVERTED_INT_64) => "INT(64,true)".into(),
        Some(md::CONVERTED_JSON) => "JSON".into(),
        Some(md::CONVERTED_BSON) => "BSON".into(),
        Some(md::CONVERTED_INTERVAL) => "INTERVAL".into(),
        Some(other) => format!("CONVERTED({other})"),
    }
}

/// The top-level fields of a file, as `parquet_schema` reports them.
pub fn fields(meta: &FileMetaData, layout: &Layout) -> Vec<Field> {
    layout
        .tops
        .iter()
        .map(|top| {
            let element = &meta.schema[top.element];
            if top.nested {
                let kind = super::nested::tree(&meta.schema, layout, top)
                    .ok()
                    .and_then(|node| node.readable_kind(layout, meta))
                    .unwrap_or_default();
                return Field {
                    name: top.name.clone(),
                    physical: element
                        .physical
                        .map_or("GROUP", md::physical_name)
                        .to_owned(),
                    logical: describe_logical(element),
                    kind,
                    optional: top.optional,
                    nested: true,
                };
            }
            let leaf = &layout.leaves[top.leaves.start];
            let kind = conversion(leaf, element)
                .map(|conv| conv.kind().name().to_owned())
                .unwrap_or_default();
            Field {
                name: top.name.clone(),
                physical: md::physical_name(leaf.physical).to_owned(),
                logical: describe_logical(element),
                kind,
                optional: top.optional,
                nested: false,
            }
        })
        .collect()
}

pub fn schema(
    source: &mut Source<'_>,
    meter: &mut Meter<'_>,
    keys: &Keys,
) -> Result<Vec<Field>, Failure> {
    let footer = read_footer(source, meter, keys)?;
    let layout = parse_layout(&footer.meta)?;
    Ok(fields(&footer.meta, &layout))
}

pub fn rows(source: &mut Source<'_>, meter: &mut Meter<'_>, keys: &Keys) -> Result<i64, Failure> {
    let footer = read_footer(source, meter, keys)?;
    parse_layout(&footer.meta)?;
    check_row_counts(&footer.meta)?;
    Ok(footer.meta.num_rows)
}

fn check_row_counts(meta: &FileMetaData) -> Result<(), Failure> {
    let mut total = 0i64;
    for group in &meta.row_groups {
        if group.num_rows < 0 {
            return Err(Failure::format("a row group has a negative row count"));
        }
        total = total
            .checked_add(group.num_rows)
            .ok_or_else(|| Failure::format("the row counts overflow"))?;
    }
    if meta.num_rows < 0 || total != meta.num_rows {
        return Err(Failure::format(format!(
            "the footer says {} rows and its row groups hold {total}",
            meta.num_rows
        )));
    }
    Ok(())
}

// ---- decoded page values ----------------------------------------------------------------

/// A page's (or dictionary's) values after conversion to the column's kind.
pub(super) enum Out {
    Ints(Vec<i64>),
    /// A timestamp in nanoseconds: whole microseconds (rounded down) and the nanoseconds left over (0 to 999).
    Micros(Vec<i64>, Vec<i64>),
    Floats(Vec<f64>),
    Flags(Vec<bool>),
    /// Codes into the column's dictionary.
    Codes(Vec<i64>),
    /// The texts of a packed column: their bytes and where each ends.
    Texts(Vec<u8>, Vec<usize>),
    /// Text already appended to a packed column's bytes: where each present value ends.
    Appended(Vec<usize>),
    /// Values of an unannotated binary column, as they are in the file: text when they are all
    /// UTF-8, otherwise bytes.
    Blobs(Vec<Vec<u8>>),
}

/// A dictionary page, converted once. Text entries are interned into the column's dictionary
/// the first time a page refers to them, so codes follow first appearance in the rows.
enum DictOut {
    Ints(Vec<i64>),
    Micros(Vec<i64>, Vec<i64>),
    Floats(Vec<f64>),
    Flags(Vec<bool>),
    Texts {
        strings: Vec<String>,
        remap: Vec<i64>,
    },
    Blobs(Vec<Vec<u8>>),
}

pub(super) struct Builder {
    pub(super) name: String,
    kind: Kind,
    /// An unannotated binary column that holds a value that is not UTF-8 is read as bytes:
    /// `offsets` and `data` hold every value so far.
    bytes_mode: bool,
    offsets: Vec<i64>,
    data: Vec<u8>,
    ints: Vec<i64>,
    /// For a timestamp in nanoseconds: the nanoseconds below the microsecond of each row.
    rems: Vec<i64>,
    /// The unit code of a timestamp column (see `Conv::unit_code`).
    pub(super) unit: i64,
    floats: Vec<f64>,
    flags: Vec<bool>,
    codes: Vec<i64>,
    dictionary: Dictionary,
    valid: Vec<bool>,
    /// Set when this text column may be read as offsets and bytes (see [`Keys::pack_text`]).
    pub(super) pack_text: Option<(bool, usize)>,
    /// The column has turned to offsets and bytes: `offsets` and `data` hold every value.
    packed: bool,
    /// What the dictionary has been charged so far.
    dictionary_charged: usize,
    /// A leaf of a nested column does not stop at an infinity: it notes the position (among its present values) of the first
    /// one, and the caller that knows the column's levels names the column and the row.
    pub(super) defer_infinity: bool,
    pub(super) first_infinity: Option<usize>,
}

impl Builder {
    pub(super) fn new(name: &str, kind: Kind, rows: usize) -> Self {
        let mut builder = Builder {
            name: name.to_owned(),
            kind,
            bytes_mode: false,
            offsets: Vec::new(),
            data: Vec::new(),
            ints: Vec::new(),
            rems: Vec::new(),
            unit: 0,
            floats: Vec::new(),
            flags: Vec::new(),
            codes: Vec::new(),
            dictionary: Dictionary::new(),
            valid: Vec::with_capacity(rows),
            pack_text: None,
            packed: false,
            dictionary_charged: 0,
            defer_infinity: false,
            first_infinity: None,
        };
        match kind {
            Kind::I64 | Kind::Timestamp => builder.ints.reserve_exact(rows),
            Kind::F64 => builder.floats.reserve_exact(rows),
            Kind::Bool => builder.flags.reserve_exact(rows),
            Kind::Text => builder.codes.reserve_exact(rows),
            Kind::Bytes | Kind::List | Kind::Struct | Kind::Map => {}
        }
        builder
    }

    fn bytes_per_row(kind: Kind) -> usize {
        match kind {
            Kind::Bool => 1,
            _ => 8,
        }
    }

    /// Adds the values of a page; `valid` is `None` when every row has one.
    pub(super) fn append(
        &mut self,
        out: Out,
        valid: Option<&[bool]>,
        rows: usize,
    ) -> Result<(), Failure> {
        let first_row = self.valid.len();
        let first_float = self.floats.len();
        macro_rules! scatter {
            ($target:expr, $values:expr, $zero:expr) => {{
                match valid {
                    None => $target.extend_from_slice(&$values),
                    Some(valid) => {
                        let mut next = $values.iter();
                        for present in valid {
                            if *present {
                                $target.push(*next.next().expect("one value per valid row"));
                            } else {
                                $target.push($zero);
                            }
                        }
                    }
                }
            }};
        }
        match out {
            Out::Ints(values) => scatter!(self.ints, values, 0),
            Out::Micros(values, rems) => {
                scatter!(self.ints, values, 0);
                scatter!(self.rems, rems, 0)
            }
            Out::Floats(values) => scatter!(self.floats, values, 0.0),
            Out::Flags(values) => scatter!(self.flags, values, false),
            Out::Codes(values) => scatter!(self.codes, values, 0),
            Out::Appended(ends) => {
                // The bytes are in `data` already; a missing row ends where the last one did.
                let mut next = ends.iter();
                let mut last = self.offsets.last().map_or(0, |&end| end as usize);
                for row in 0..rows {
                    if valid.is_none_or(|valid| valid[row]) {
                        last = *next.next().expect("one value per valid row");
                    }
                    self.offsets.push(last as i64);
                }
            }
            Out::Texts(data, ends) => {
                let base = self.data.len();
                self.data.extend_from_slice(&data);
                let mut next = ends.iter();
                let mut last = base;
                for row in 0..rows {
                    if valid.is_none_or(|valid| valid[row]) {
                        last = base + *next.next().expect("one value per valid row");
                    }
                    self.offsets.push(last as i64);
                }
            }
            Out::Blobs(values) => {
                if !self.bytes_mode
                    && values
                        .iter()
                        .all(|value| std::str::from_utf8(value).is_ok())
                {
                    self.unpack();
                    let codes: Vec<i64> = values
                        .iter()
                        .map(|value| {
                            self.dictionary
                                .code(std::str::from_utf8(value).expect("checked"))
                                as i64
                        })
                        .collect();
                    scatter!(self.codes, codes, 0)
                } else {
                    self.switch_to_bytes();
                    let mut next = values.iter();
                    let mut push = |this: &mut Self, present: bool| {
                        if present {
                            this.data
                                .extend_from_slice(next.next().expect("one value per valid row"));
                        }
                        this.offsets.push(this.data.len() as i64);
                    };
                    match valid {
                        None => {
                            for _ in 0..rows {
                                push(self, true);
                            }
                        }
                        Some(valid) => {
                            for present in valid {
                                push(self, *present);
                            }
                        }
                    }
                }
            }
        }
        match valid {
            None => self.valid.extend(std::iter::repeat_n(true, rows)),
            Some(valid) => self.valid.extend_from_slice(valid),
        }
        // A NaN is a missing value; an infinity in a present row cannot be held, and the error names the
        // column and the first such row (counting from 0 in the rows read so far).
        for at in first_float..self.floats.len() {
            let value = self.floats[at];
            if value.is_finite() {
                continue;
            }
            let row = first_row + (at - first_float);
            if !self.valid.get(row).copied().unwrap_or(true) {
                self.floats[at] = 0.0;
            } else if value.is_nan() {
                self.floats[at] = 0.0;
                self.valid[row] = false;
            } else if self.defer_infinity {
                if self.first_infinity.is_none() {
                    self.first_infinity = Some(row);
                }
                self.floats[at] = 0.0;
                self.valid[row] = false;
            } else {
                return Err(value_error(
                    &self.name,
                    format!(
                        "row {row} of the file (counting from 0) holds an infinity, which a float column cannot hold (read the other columns by naming them)"
                    ),
                ));
            }
        }
        self.consider_packing();
        Ok(())
    }

    /// Appends the `count` values of a PLAIN page of text to the bytes of a packed column and
    /// gives where each ends; `None`, with nothing appended, for a page that is cut short or
    /// holds a value that is not UTF-8. [`Builder::append`] takes the ends next.
    fn take_plain(&mut self, page: &[u8], count: usize) -> Option<Vec<usize>> {
        // Each value takes at least its four-byte length, which bounds `count` by the data.
        if count > page.len() / 4 {
            return None;
        }
        let base = self.data.len();
        let mut ends = Vec::with_capacity(count);
        self.data.reserve(page.len() - count * 4);
        let mut rest = page;
        for _ in 0..count {
            let value = rest.split_first_chunk::<4>().and_then(|(prefix, after)| {
                after.split_at_checked(u32::from_le_bytes(*prefix) as usize)
            });
            let Some((value, after)) = value else {
                self.data.truncate(base);
                return None;
            };
            self.data.extend_from_slice(value);
            ends.push(self.data.len());
            rest = after;
        }
        let whole = std::str::from_utf8(&self.data[base..]);
        if !whole.is_ok_and(|text| ends.iter().all(|&end| text.is_char_boundary(end - base))) {
            self.data.truncate(base);
            return None;
        }
        Some(ends)
    }

    /// Puts the rows read so far into offsets and bytes and lets the dictionary go.
    fn pack(&mut self) {
        let (rows, expected) = (self.codes.len().max(1), self.codes.capacity());
        self.offsets = Vec::with_capacity(expected + 1);
        self.offsets.push(0);
        for (row, code) in self.codes.iter().enumerate() {
            if self.valid.get(row).copied().unwrap_or(true) {
                self.data
                    .extend_from_slice(self.dictionary.values[*code as usize].as_bytes());
            }
            self.offsets.push(self.data.len() as i64);
        }
        // Room for the rows still to come, if they are as long as these, so the text is not
        // moved again and again as it grows. It is only asked for: none of it is used yet.
        let more = (self.data.len() / rows).saturating_mul(expected.saturating_sub(rows));
        let _ = self.data.try_reserve(more.saturating_add(more / 16));
        self.codes = Vec::new();
        self.dictionary = Dictionary::new();
    }

    /// Numbers a packed column into a dictionary again.
    fn unpack(&mut self) {
        if !self.packed {
            return;
        }
        self.packed = false;
        let offsets = std::mem::take(&mut self.offsets);
        let data = std::mem::take(&mut self.data);
        for (row, ends) in offsets.windows(2).enumerate() {
            let code = if self.valid.get(row).copied().unwrap_or(true) {
                let text = String::from_utf8_lossy(&data[ends[0] as usize..ends[1] as usize]);
                self.dictionary.code(&text) as i64
            } else {
                0
            };
            self.codes.push(code);
        }
    }

    /// Turns a column that is proving mostly distinct into offsets and bytes, so its later
    /// pages are not numbered.
    fn consider_packing(&mut self) {
        let Some((always, _)) = self.pack_text else {
            return;
        };
        if self.packed || self.bytes_mode || self.kind != Kind::Text {
            return;
        }
        let rows = self.valid.len();
        if always || (rows >= 4096 && self.dictionary.values.len() * 2 >= rows) {
            self.pack();
            self.packed = true;
        }
    }

    /// Turns what was read as text into bytes: a value that is not UTF-8 was found.
    fn switch_to_bytes(&mut self) {
        if self.bytes_mode {
            return;
        }
        self.bytes_mode = true;
        if self.packed {
            // `offsets` and `data` hold every row already.
            self.packed = false;
            return;
        }
        self.offsets = Vec::with_capacity(self.codes.len() + 1);
        self.offsets.push(0);
        for (row, code) in self.codes.iter().enumerate() {
            if self.valid.get(row).copied().unwrap_or(true) {
                self.data
                    .extend_from_slice(self.dictionary.values[*code as usize].as_bytes());
            }
            self.offsets.push(self.data.len() as i64);
        }
        self.codes = Vec::new();
        self.dictionary = Dictionary::new();
    }

    /// Charges the dictionary's growth since the last call.
    pub(super) fn settle(&mut self, meter: &mut Meter<'_>) -> Result<(), Failure> {
        let held = self.dictionary.accounted_bytes() + self.data.len() + self.offsets.len() * 8;
        if held > self.dictionary_charged {
            meter.take(held - self.dictionary_charged)?;
            self.dictionary_charged = held;
        }
        Ok(())
    }

    pub(super) fn finish(mut self) -> Column {
        if self.packed {
            let rows = self.valid.len();
            let (always, max) = self.pack_text.unwrap_or((false, 0));
            // The first pages looked distinct; the whole column must be as `frames` asks.
            let keep = self.data.len() <= max
                && (always || (rows >= 65_536 && distinct_half(&self.offsets, &self.data)));
            if !keep {
                self.unpack();
            }
        }
        Column {
            name: self.name,
            kind: if self.bytes_mode {
                Kind::Bytes
            } else {
                self.kind
            },
            ints: self.ints,
            floats: self.floats,
            flags: self.flags,
            codes: if self.rems.is_empty() {
                self.codes
            } else {
                self.rems
            },
            dictionary: self.dictionary.values,
            valid: self.valid,
            offsets: if (self.kind == Kind::Timestamp || self.kind == Kind::I64) && self.unit != 0 {
                vec![self.unit]
            } else {
                self.offsets
            },
            data: self.data,
            children: Vec::new(),
        }
    }
}

/// Whether at least half of the first 65,536 rows of a packed column are distinct.
fn distinct_half(offsets: &[i64], data: &[u8]) -> bool {
    let sampled = (offsets.len() - 1).min(65_536);
    let mut seen = std::collections::HashSet::with_capacity(sampled);
    let mut repeats = 0;
    for ends in offsets[..sampled + 1].windows(2) {
        if !seen.insert(&data[ends[0] as usize..ends[1] as usize]) {
            repeats += 1;
            if repeats > sampled / 2 {
                return false;
            }
        }
    }
    true
}

// ---- conversion -------------------------------------------------------------------------

pub(super) fn value_error(column: &str, message: impl std::fmt::Display) -> Failure {
    Failure::value(format!("column `{column}`: {message}"))
}

fn half_to_f64(bits: u16) -> f64 {
    let sign = if bits >> 15 == 1 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let fraction = f64::from(bits & 0x3ff);
    match exponent {
        0 => sign * fraction * 2f64.powi(-24),
        31 => {
            if fraction == 0.0 {
                sign * f64::INFINITY
            } else {
                f64::NAN
            }
        }
        _ => sign * (1.0 + fraction / 1024.0) * 2f64.powi(exponent - 15),
    }
}

/// A decimal with unscaled value `unscaled` and `scale` digits after the point, as the nearest
/// `f64`. Exact in a single division when the unscaled value fits 53 bits and the power of
/// ten is at most 10^22; otherwise parsed from its decimal text, which rounds correctly.
fn decimal_to_f64(unscaled: i128, scale: i32) -> f64 {
    if scale == 0 && unscaled.unsigned_abs() < (1u128 << 53) {
        return unscaled as f64;
    }
    if (0..=22).contains(&scale) && unscaled.unsigned_abs() < (1u128 << 53) {
        return unscaled as f64 / 10f64.powi(scale);
    }
    format!("{unscaled}e{}", -i64::from(scale))
        .parse()
        .unwrap_or(f64::NAN)
}

fn big_endian_i128(bytes: &[u8], column: &str) -> Result<i128, Failure> {
    if bytes.is_empty() {
        return Ok(0);
    }
    let negative = bytes[0] & 0x80 != 0;
    let fill = if negative { 0xff } else { 0x00 };
    // Leading bytes beyond 16 must only extend the sign.
    let (extension, body) = if bytes.len() > 16 {
        bytes.split_at(bytes.len() - 16)
    } else {
        (&bytes[..0], bytes)
    };
    if extension.iter().any(|byte| *byte != fill) {
        return Err(value_error(column, "a decimal does not fit 128 bits"));
    }
    let mut buffer = [fill; 16];
    buffer[16 - body.len()..].copy_from_slice(body);
    Ok(i128::from_be_bytes(buffer))
}

fn uuid_text(bytes: &[u8]) -> String {
    let hex: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

const MICROS_PER_DAY: i64 = 86_400_000_000;
/// The Julian day number of 1970-01-01.
const UNIX_EPOCH_JULIAN_DAY: i64 = 2_440_588;

struct Converter<'a> {
    column: &'a str,
    conv: Conv,
}

impl Converter<'_> {
    fn overflow(&self, what: &str) -> Failure {
        value_error(
            self.column,
            format!("{what} is outside the range of microseconds in 64 bits"),
        )
    }

    /// Converts non-text values. `index` is what an error reports as the offending value.
    fn scalars(&self, values: &Values) -> Result<Out, Failure> {
        // A NaN or an infinity is dealt with where the page's values are added to the column (`Builder::append`).
        self.scalars_unchecked(values)
    }

    fn scalars_unchecked(&self, values: &Values) -> Result<Out, Failure> {
        let column = self.column;
        Ok(match (self.conv, values) {
            (Conv::Bool, Values::Bool(values)) => Out::Flags(values.clone()),
            (Conv::Signed32, Values::I32(values)) => {
                Out::Ints(values.iter().map(|value| i64::from(*value)).collect())
            }
            (Conv::Unsigned32, Values::I32(values)) => Out::Ints(
                values
                    .iter()
                    .map(|value| i64::from(*value as u32))
                    .collect(),
            ),
            (Conv::Signed64, Values::I64(values)) => Out::Ints(values.clone()),
            // Values above the largest i64 stay as their wrapped bits here; `read_chunk` finds
            // them once the page's place in the file is known, so the error can name the row.
            (Conv::Unsigned64, Values::I64(values)) => Out::Ints(values.clone()),
            (Conv::Float32, Values::F32(values)) => {
                Out::Floats(values.iter().map(|value| f64::from(*value)).collect())
            }
            (Conv::Float64, Values::F64(values)) => Out::Floats(values.clone()),
            (Conv::Date, Values::I32(values)) => {
                let mut out = Vec::with_capacity(values.len());
                for value in values {
                    out.push(
                        i64::from(*value)
                            .checked_mul(MICROS_PER_DAY)
                            .ok_or_else(|| self.overflow("a date"))?,
                    );
                }
                Out::Ints(out)
            }
            (Conv::Timestamp(unit), Values::I64(values)) => {
                let mut out = Vec::with_capacity(values.len());
                for value in values {
                    out.push(match unit {
                        TimeUnit::Micros => *value,
                        TimeUnit::Millis => value
                            .checked_mul(1000)
                            .ok_or_else(|| self.overflow("a timestamp"))?,
                        TimeUnit::Nanos => value.div_euclid(1000),
                    });
                }
                if unit == TimeUnit::Nanos {
                    let rems = values.iter().map(|value| value.rem_euclid(1000)).collect();
                    return Ok(Out::Micros(out, rems));
                }
                Out::Ints(out)
            }
            (Conv::Time(unit), Values::I32(values)) => {
                // Only TIME(MILLIS) is stored in an INT32.
                let _ = unit;
                Out::Ints(
                    values
                        .iter()
                        .map(|value| i64::from(*value) * 1000)
                        .collect(),
                )
            }
            (Conv::Time(unit), Values::I64(values)) => {
                let mut out = Vec::with_capacity(values.len());
                for value in values {
                    out.push(match unit {
                        TimeUnit::Micros => *value,
                        TimeUnit::Millis => value
                            .checked_mul(1000)
                            .ok_or_else(|| self.overflow("a time"))?,
                        TimeUnit::Nanos => value.div_euclid(1000),
                    });
                }
                if unit == TimeUnit::Nanos {
                    let rems = values.iter().map(|value| value.rem_euclid(1000)).collect();
                    return Ok(Out::Micros(out, rems));
                }
                Out::Ints(out)
            }
            (Conv::Int96, Values::Bytes(values)) => {
                let mut out = Vec::with_capacity(values.len());
                let mut rems = Vec::with_capacity(values.len());
                for index in 0..values.len() {
                    let bytes = values.get(index);
                    if bytes.len() != 12 {
                        return Err(Failure::format(format!(
                            "column `{column}`: an INT96 value is {} bytes",
                            bytes.len()
                        )));
                    }
                    let nanos = u64::from_le_bytes(bytes[..8].try_into().expect("eight bytes"));
                    let day = i64::from(u32::from_le_bytes(
                        bytes[8..12].try_into().expect("four bytes"),
                    ));
                    let micros = (day - UNIX_EPOCH_JULIAN_DAY)
                        .checked_mul(MICROS_PER_DAY)
                        .and_then(|days| days.checked_add((nanos / 1000) as i64))
                        .ok_or_else(|| self.overflow("an INT96 timestamp"))?;
                    out.push(micros);
                    rems.push((nanos % 1000) as i64);
                }
                Out::Micros(out, rems)
            }
            (Conv::Decimal { scale }, Values::I32(values)) => Out::Floats(
                values
                    .iter()
                    .map(|value| decimal_to_f64(i128::from(*value), scale))
                    .collect(),
            ),
            (Conv::Decimal { scale }, Values::I64(values)) => Out::Floats(
                values
                    .iter()
                    .map(|value| decimal_to_f64(i128::from(*value), scale))
                    .collect(),
            ),
            (Conv::Decimal { scale }, Values::Bytes(values)) => {
                let mut out = Vec::with_capacity(values.len());
                for index in 0..values.len() {
                    out.push(decimal_to_f64(
                        big_endian_i128(values.get(index), column)?,
                        scale,
                    ));
                }
                Out::Floats(out)
            }
            (Conv::Float16, Values::Bytes(values)) => {
                let mut out = Vec::with_capacity(values.len());
                for index in 0..values.len() {
                    let bytes = values.get(index);
                    out.push(half_to_f64(u16::from_le_bytes([bytes[0], bytes[1]])));
                }
                Out::Floats(out)
            }
            _ => {
                return Err(Failure::format(format!(
                    "column `{column}`: the page values do not match the column's type"
                )))
            }
        })
    }

    /// The text of each value of a text column.
    fn texts(&self, values: &Values) -> Result<Vec<String>, Failure> {
        let Values::Bytes(values) = values else {
            return Err(Failure::format(format!(
                "column `{}`: the page values do not match the column's type",
                self.column
            )));
        };
        let mut out = Vec::with_capacity(values.len());
        for index in 0..values.len() {
            out.push(self.text(values.get(index), index)?.into_owned());
        }
        Ok(out)
    }

    fn text<'v>(&self, bytes: &'v [u8], index: usize) -> Result<Cow<'v, str>, Failure> {
        if self.conv == Conv::Uuid {
            if bytes.len() != 16 {
                return Err(Failure::format(format!(
                    "column `{}`: a UUID value is {} bytes",
                    self.column,
                    bytes.len()
                )));
            }
            return Ok(Cow::Owned(uuid_text(bytes)));
        }
        match std::str::from_utf8(bytes) {
            Ok(text) => Ok(Cow::Borrowed(text)),
            Err(_) if self.conv == Conv::Binary => Err(Failure::unsupported(format!(
                "column `{}` has no STRING annotation and holds bytes that are not UTF-8, and \
                 frames has no bytes kind",
                self.column
            ))),
            Err(_) => Err(value_error(
                self.column,
                format!("value {index} of the page is not valid UTF-8"),
            )),
        }
    }
}

// ---- page decoding ----------------------------------------------------------------------

fn decompress(
    codec: i32,
    data: &[u8],
    expected: usize,
    meter: &Meter<'_>,
    column: &str,
) -> Result<Vec<u8>, Failure> {
    decompress_limited(codec, data, expected, meter.decompress_limit, column)
}

/// [`decompress`] with the ceiling given, so threads that hold no meter can call it.
fn decompress_limited(
    codec: i32,
    data: &[u8],
    expected: usize,
    decompress_limit: u64,
    column: &str,
) -> Result<Vec<u8>, Failure> {
    if expected as u64 > decompress_limit {
        return Err(Failure::Code(
            "E_COMPRESS_LIMIT",
            format!(
                "column `{column}`: a page decompresses to {expected} bytes, over the \
                 `decompress_limit_bytes` ceiling of {decompress_limit}"
            ),
        ));
    }
    let failed = |error: guion_vm_core::compress::CompressFailure| {
        Failure::format(format!(
            "column `{column}`: a page does not decompress ({}): {}",
            md::codec_name(codec),
            error.message
        ))
    };
    let out = match codec {
        md::SNAPPY => snappy::decompress(data, expected as u64).map_err(failed)?,
        md::GZIP => {
            let mut out = Vec::with_capacity(expected.min(1 << 24));
            let mut input = data;
            let mut sink = |chunk: &[u8]| {
                out.extend_from_slice(chunk);
                Ok(())
            };
            gunzip_into(&mut input, &mut sink, expected as u64).map_err(failed)?;
            out
        }
        md::ZSTD => zstd_decompress(data, expected as u64).map_err(failed)?,
        md::BROTLI => brotli_page(data, expected).map_err(|message| {
            Failure::format(format!(
                "column `{column}`: a page does not decompress (BROTLI): {message}"
            ))
        })?,
        md::LZ4_RAW => lz4::decompress(data, expected as u64).map_err(failed)?,
        md::LZO => super::lzo::decompress_page(data, expected).map_err(|message| {
            Failure::format(format!(
                "column `{column}`: a page does not decompress (LZO): {message}"
            ))
        })?,
        md::LZ4 => match hadoop_lz4(data, expected) {
            Some(out) => out,
            None => lz4::decompress(data, expected as u64).map_err(failed)?,
        },
        other => {
            return Err(Failure::unsupported(format!(
                "column `{column}` uses the {} codec",
                md::codec_name(other)
            )))
        }
    };
    if out.len() != expected {
        return Err(Failure::format(format!(
            "column `{column}`: a page decompresses to {} bytes and its header says {expected}",
            out.len()
        )));
    }
    Ok(out)
}

/// One Brotli stream (RFC 7932) that must hold exactly `expected` bytes: output past it stops the
/// read, and input left over after the stream ends is refused.
fn brotli_page(data: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    guion_vm_core::brotli::decompress(data, expected as u64).map_err(|found| match found.code {
        "E_COMPRESS_LIMIT" => {
            format!("the data holds more than the {expected} bytes the page header says")
        }
        "E_COMPRESS_TRUNCATED" => "the stream ends early".into(),
        "E_COMPRESS_TRAILING_DATA" => "data follows the end of the stream".into(),
        _ => "the stream is not valid".into(),
    })
}

/// The Hadoop framing of LZ4 pages: big-endian decompressed and compressed sizes before each
/// block. `None` when the data is not framed that way, so the caller reads it as a raw block.
fn hadoop_lz4(data: &[u8], expected: usize) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(expected.min(1 << 24));
    let mut rest = data;
    while !rest.is_empty() {
        if rest.len() < 8 {
            return None;
        }
        let decompressed = u32::from_be_bytes(rest[..4].try_into().ok()?) as usize;
        let compressed = u32::from_be_bytes(rest[4..8].try_into().ok()?) as usize;
        rest = &rest[8..];
        if compressed > rest.len() || out.len().checked_add(decompressed)? > expected {
            return None;
        }
        let block = lz4::decompress(&rest[..compressed], decompressed as u64).ok()?;
        if block.len() != decompressed {
            return None;
        }
        out.extend_from_slice(&block);
        rest = &rest[compressed..];
    }
    (out.len() == expected).then_some(out)
}

/// Definition levels of a page: which rows have a value.
fn levels_to_valid(levels: &[u32], max: u32, column: &str) -> Result<Vec<bool>, Failure> {
    let mut valid = Vec::with_capacity(levels.len());
    for level in levels {
        if *level > max {
            return Err(Failure::format(format!(
                "column `{column}`: a definition level of {level} is above the maximum {max}"
            )));
        }
        valid.push(*level == max);
    }
    Ok(valid)
}

fn physical_values(
    physical: i32,
    type_length: usize,
    encoding: i32,
    data: &[u8],
    count: usize,
    column: &str,
) -> Result<Values, Failure> {
    let format = |message: String| Failure::format(format!("column `{column}`: {message}"));
    let unsupported = || {
        Failure::unsupported(format!(
            "column `{column}` uses the {} encoding for {} values",
            md::encoding_name(encoding),
            md::physical_name(physical)
        ))
    };
    let fixed_width = match physical {
        md::INT32 | md::FLOAT => 4,
        md::INT64 | md::DOUBLE => 8,
        md::INT96 => 12,
        md::FIXED_LEN_BYTE_ARRAY => type_length,
        _ => 0,
    };
    if physical == md::FIXED_LEN_BYTE_ARRAY && type_length == 0 {
        return Err(format("a FIXED_LEN_BYTE_ARRAY column has no length".into()));
    }
    Ok(match (encoding, physical) {
        (md::PLAIN, md::BOOLEAN) => Values::Bool(enc::plain_bool(data, count).map_err(format)?),
        (md::PLAIN, md::INT32) => Values::I32(enc::plain_i32(data, count).map_err(format)?),
        (md::PLAIN, md::INT64) => Values::I64(enc::plain_i64(data, count).map_err(format)?),
        (md::PLAIN, md::FLOAT) => Values::F32(enc::plain_f32(data, count).map_err(format)?),
        (md::PLAIN, md::DOUBLE) => Values::F64(enc::plain_f64(data, count).map_err(format)?),
        (md::PLAIN, md::BYTE_ARRAY) => {
            Values::Bytes(enc::plain_byte_array(data, count).map_err(format)?)
        }
        (md::PLAIN, md::INT96 | md::FIXED_LEN_BYTE_ARRAY) => {
            Values::Bytes(enc::plain_fixed(data, count, fixed_width).map_err(format)?)
        }
        (md::RLE, md::BOOLEAN) => {
            if data.len() < 4 {
                return Err(format("an RLE boolean page ends early".into()));
            }
            let length = u32::from_le_bytes(data[..4].try_into().expect("four bytes")) as usize;
            let body = data
                .get(4..4 + length)
                .ok_or_else(|| format("an RLE boolean run is longer than the page".into()))?;
            let (levels, _) = enc::rle_hybrid(body, 1, count).map_err(format)?;
            Values::Bool(levels.into_iter().map(|bit| bit == 1).collect())
        }
        (md::DELTA_BINARY_PACKED, md::INT32) => {
            let (values, _) = enc::delta_binary_packed(data, count).map_err(format)?;
            Values::I32(values.into_iter().map(|value| value as i32).collect())
        }
        (md::DELTA_BINARY_PACKED, md::INT64) => {
            Values::I64(enc::delta_binary_packed(data, count).map_err(format)?.0)
        }
        (md::DELTA_LENGTH_BYTE_ARRAY, md::BYTE_ARRAY) => {
            Values::Bytes(enc::delta_length_byte_array(data, count).map_err(format)?.0)
        }
        (md::DELTA_BYTE_ARRAY, md::BYTE_ARRAY | md::FIXED_LEN_BYTE_ARRAY) => {
            Values::Bytes(enc::delta_byte_array(data, count).map_err(format)?)
        }
        (md::BYTE_STREAM_SPLIT, md::FLOAT | md::DOUBLE | md::INT32 | md::INT64) => {
            let joined = enc::byte_stream_split(data, count, fixed_width).map_err(format)?;
            match physical {
                md::FLOAT => Values::F32(enc::plain_f32(&joined, count).map_err(format)?),
                md::DOUBLE => Values::F64(enc::plain_f64(&joined, count).map_err(format)?),
                md::INT32 => Values::I32(enc::plain_i32(&joined, count).map_err(format)?),
                _ => Values::I64(enc::plain_i64(&joined, count).map_err(format)?),
            }
        }
        (md::BYTE_STREAM_SPLIT, md::FIXED_LEN_BYTE_ARRAY) => {
            let joined = enc::byte_stream_split(data, count, fixed_width).map_err(format)?;
            Values::Bytes(enc::plain_fixed(&joined, count, fixed_width).map_err(format)?)
        }
        _ => return Err(unsupported()),
    })
}

/// Everything one column chunk needs while its pages are read.
pub(super) struct ChunkReader<'a> {
    column: &'a str,
    leaf: &'a Leaf,
    conv: Conv,
    codec: i32,
    dictionary: Option<DictOut>,
}

impl<'a> ChunkReader<'a> {
    pub(super) fn new(column: &'a str, leaf: &'a Leaf, conv: Conv, codec: i32) -> Self {
        ChunkReader {
            column,
            leaf,
            conv,
            codec,
            dictionary: None,
        }
    }

    pub(super) fn codec(&self) -> i32 {
        self.codec
    }
}

impl ChunkReader<'_> {
    fn converter(&self) -> Converter<'_> {
        Converter {
            column: self.column,
            conv: self.conv,
        }
    }

    /// Puts every text entry of the dictionary page into the column's dictionary, in page order,
    /// so the unused ones are kept and the codes follow the file's own order.
    fn preload_categories(&mut self, builder: &mut Builder) {
        if let Some(DictOut::Texts { strings, remap }) = self.dictionary.as_mut() {
            for (index, text) in strings.iter().enumerate() {
                remap[index] = builder.dictionary.code(text) as i64;
            }
        }
    }

    pub(super) fn read_dictionary(
        &mut self,
        data: &[u8],
        header: &md::DictionaryPageHeader,
    ) -> Result<(), Failure> {
        if self.dictionary.is_some() {
            return Err(Failure::format(format!(
                "column `{}` has more than one dictionary page",
                self.column
            )));
        }
        if !matches!(header.encoding, md::PLAIN | md::PLAIN_DICTIONARY) {
            return Err(Failure::unsupported(format!(
                "column `{}` has a dictionary page in the {} encoding",
                self.column,
                md::encoding_name(header.encoding)
            )));
        }
        let count = usize::try_from(header.num_values).map_err(|_| {
            Failure::format(format!(
                "column `{}` has a dictionary page with a negative count",
                self.column
            ))
        })?;
        let values = physical_values(
            self.leaf.physical,
            self.leaf.type_length,
            md::PLAIN,
            data,
            count,
            self.column,
        )?;
        let converter = self.converter();
        self.dictionary = Some(if self.conv == Conv::Binary {
            let Values::Bytes(bytes) = &values else {
                return Err(Failure::format(format!(
                    "column `{}`: the page values do not match the column's type",
                    self.column
                )));
            };
            DictOut::Blobs((0..bytes.len()).map(|at| bytes.get(at).to_vec()).collect())
        } else if self.conv.kind() == Kind::Text {
            let strings = converter.texts(&values)?;
            let remap = vec![-1; strings.len()];
            DictOut::Texts { strings, remap }
        } else {
            match converter.scalars(&values)? {
                Out::Ints(values) => DictOut::Ints(values),
                Out::Micros(values, rems) => DictOut::Micros(values, rems),
                Out::Floats(values) => DictOut::Floats(values),
                Out::Flags(values) => DictOut::Flags(values),
                Out::Codes(_) | Out::Texts(..) | Out::Appended(_) | Out::Blobs(_) => {
                    unreachable!("scalars never give codes")
                }
            }
        });
        Ok(())
    }

    /// Decodes `count` values from `data` into the page's output.
    pub(super) fn page_values(
        &mut self,
        encoding: i32,
        data: &[u8],
        count: usize,
        builder: &mut Builder,
    ) -> Result<Out, Failure> {
        let column = self.column;
        if encoding == md::PLAIN_DICTIONARY || encoding == md::RLE_DICTIONARY {
            let Some(dictionary) = self.dictionary.as_mut() else {
                return Err(Failure::format(format!(
                    "column `{column}` has a dictionary-encoded page and no dictionary page"
                )));
            };
            let Some((&width, body)) = data.split_first() else {
                return Err(Failure::format(format!(
                    "column `{column}`: a dictionary index page is empty"
                )));
            };
            let (indices, _) = enc::rle_hybrid(body, u32::from(width), count)
                .map_err(|message| Failure::format(format!("column `{column}`: {message}")))?;
            let outside = || {
                Failure::format(format!(
                    "column `{column}`: a dictionary index is outside the dictionary"
                ))
            };
            fn gather<T: Copy>(values: &[T], indices: &[u32]) -> Option<Vec<T>> {
                let mut out = Vec::with_capacity(indices.len());
                for index in indices {
                    out.push(*values.get(*index as usize)?);
                }
                Some(out)
            }
            return Ok(match dictionary {
                DictOut::Ints(values) => Out::Ints(gather(values, &indices).ok_or_else(outside)?),
                DictOut::Micros(values, rems) => Out::Micros(
                    gather(values, &indices).ok_or_else(outside)?,
                    gather(rems, &indices).ok_or_else(outside)?,
                ),
                DictOut::Floats(values) => {
                    Out::Floats(gather(values, &indices).ok_or_else(outside)?)
                }
                DictOut::Flags(values) => Out::Flags(gather(values, &indices).ok_or_else(outside)?),
                DictOut::Blobs(values) => {
                    let mut out = Vec::with_capacity(indices.len());
                    for index in &indices {
                        out.push(values.get(*index as usize).ok_or_else(outside)?.clone());
                    }
                    Out::Blobs(out)
                }
                DictOut::Texts { strings, .. } if builder.packed => {
                    let mut data = Vec::new();
                    let mut ends = Vec::with_capacity(indices.len());
                    for index in &indices {
                        let text = strings.get(*index as usize).ok_or_else(outside)?;
                        data.extend_from_slice(text.as_bytes());
                        ends.push(data.len());
                    }
                    Out::Texts(data, ends)
                }
                DictOut::Texts { strings, remap } => {
                    let mut codes = Vec::with_capacity(indices.len());
                    for index in &indices {
                        let index = *index as usize;
                        let Some(code) = remap.get_mut(index) else {
                            return Err(outside());
                        };
                        if *code < 0 {
                            *code = builder.dictionary.code(&strings[index]) as i64;
                        }
                        codes.push(*code);
                    }
                    Out::Codes(codes)
                }
            });
        }
        if builder.packed
            && encoding == md::PLAIN
            && self.leaf.physical == md::BYTE_ARRAY
            && self.conv != Conv::Uuid
            && self.conv != Conv::Binary
            && self.conv.kind() == Kind::Text
        {
            // Straight into the column's buffer. A page that is short or not UTF-8 is left to
            // the general reading below, which words the error.
            if let Some(ends) = builder.take_plain(data, count) {
                return Ok(Out::Appended(ends));
            }
        }
        let values = physical_values(
            self.leaf.physical,
            self.leaf.type_length,
            encoding,
            data,
            count,
            column,
        )?;
        let converter = self.converter();
        if self.conv == Conv::Binary {
            let Values::Bytes(bytes) = &values else {
                return Err(Failure::format(format!(
                    "column `{column}`: the page values do not match the column's type"
                )));
            };
            return Ok(Out::Blobs(
                (0..bytes.len()).map(|at| bytes.get(at).to_vec()).collect(),
            ));
        }
        if self.conv.kind() == Kind::Text {
            let Values::Bytes(bytes) = &values else {
                return Err(Failure::format(format!(
                    "column `{column}`: the page values do not match the column's type"
                )));
            };
            if builder.packed {
                // Text that is UTF-8 as a whole, cut only between characters, is UTF-8 value by
                // value: the page's bytes are taken as they are.
                let whole = self.conv != Conv::Uuid
                    && bytes.offsets.first() == Some(&0)
                    && bytes.offsets.last() == Some(&bytes.data.len())
                    && std::str::from_utf8(&bytes.data).is_ok_and(|text| {
                        bytes.offsets.iter().all(|&at| text.is_char_boundary(at))
                    });
                if whole {
                    let Values::Bytes(mut bytes) = values else {
                        unreachable!("the values were bytes above")
                    };
                    bytes.offsets.remove(0);
                    return Ok(Out::Texts(bytes.data, bytes.offsets));
                }
                let mut data = Vec::new();
                let mut ends = Vec::with_capacity(bytes.len());
                for index in 0..bytes.len() {
                    let text = converter.text(bytes.get(index), index)?;
                    data.extend_from_slice(text.as_bytes());
                    ends.push(data.len());
                }
                return Ok(Out::Texts(data, ends));
            }
            let mut codes = Vec::with_capacity(bytes.len());
            for index in 0..bytes.len() {
                let text = converter.text(bytes.get(index), index)?;
                codes.push(builder.dictionary.code(&text) as i64);
            }
            return Ok(Out::Codes(codes));
        }
        converter.scalars(&values)
    }
}

struct Chunk<'a> {
    leaf: &'a Leaf,
    conv: Conv,
    meta: &'a md::ColumnMetaData,
    rows: usize,
    /// A column the file's `pandas` metadata calls categorical: its dictionary page is the
    /// categories, in order, the unused ones too, so they all go into the column's dictionary.
    categories: bool,
}

/// Reads every page of one column chunk into `builder`.
/// Threads that decompress pages for one read, started when the first compressed page needs
/// them and stopped (and joined) when the read ends.
struct Pool {
    tasks: Option<std::sync::mpsc::Sender<Task>>,
    threads: Vec<std::thread::JoinHandle<()>>,
}

struct Task {
    index: usize,
    codec: i32,
    body: Vec<u8>,
    expected: usize,
    limit: u64,
    column: String,
    reply: std::sync::mpsc::Sender<(usize, Result<Vec<u8>, Failure>)>,
}

impl Pool {
    fn start(threads: usize) -> Self {
        let (tasks, queue) = std::sync::mpsc::channel::<Task>();
        let queue = std::sync::Arc::new(std::sync::Mutex::new(queue));
        let threads = (0..threads)
            .filter_map(|_| {
                let queue = std::sync::Arc::clone(&queue);
                std::thread::Builder::new()
                    .name("parquet-pages".into())
                    .spawn(move || loop {
                        let next = queue
                            .lock()
                            .unwrap_or_else(std::sync::PoisonError::into_inner)
                            .recv();
                        let Ok(task) = next else { break };
                        let page = decompress_limited(
                            task.codec,
                            &task.body,
                            task.expected,
                            task.limit,
                            &task.column,
                        );
                        let _ = task.reply.send((task.index, page));
                    })
                    .ok()
            })
            .collect();
        Pool {
            tasks: Some(tasks),
            threads,
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.tasks = None;
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
    }
}

/// Pages decompressed ahead of the one being read (see [`fill_lookahead`]).
struct Ready {
    body_start: u64,
    /// What was charged to the allocation budget for the page, given back when it is read.
    charged: usize,
    page: Result<Vec<u8>, Failure>,
}

/// Most pages decompressed at once, and most bytes held ahead of the page being read.
const LOOKAHEAD_PAGES: usize = 8;
const LOOKAHEAD_BYTES: usize = 64 << 20;

/// What a page holds in memory while it is read: its body and what it decompresses to.
pub(super) fn transient_bytes(compressed: usize, uncompressed: usize) -> usize {
    compressed
        .saturating_add(uncompressed)
        .saturating_add(uncompressed / 2)
}

/// The header of the page that starts at `position`, and how many bytes it takes.
pub(super) fn page_header_at(
    source: &mut Source<'_>,
    position: u64,
    end: u64,
    column: &str,
) -> Result<(md::PageHeader, usize), Failure> {
    // The header is a few dozen bytes; read generously and grow if it does not fit.
    let mut window = 256usize;
    loop {
        let available = (end - position).min(window as u64) as usize;
        let bytes = source.read(position, available)?;
        match md::read_page_header(&bytes) {
            Ok(found) => return Ok(found),
            Err(_) if available < (end - position) as usize && window < 1 << 20 => {
                window *= 8;
            }
            Err(error) => {
                return Err(Failure::format(format!(
                    "column `{column}`: a page header does not decode: {error}"
                )))
            }
        }
    }
}

/// Decompresses the page that starts at `first` together with the pages after it, on several
/// threads, and queues the results in `ahead`. Pages are charged to the allocation budget as
/// the serial path charges them; the ones after the first only when they fit, and only up to a
/// bounded number and size. Work stops at the first page that is not a plain compressed one.
#[allow(clippy::too_many_arguments)]
fn fill_lookahead(
    source: &mut Source<'_>,
    meter: &mut Meter<'_>,
    ahead: &mut std::collections::VecDeque<Ready>,
    pool: &mut Option<Pool>,
    codec: i32,
    column: &str,
    end: u64,
    first: (u64, usize, usize),
) -> Result<(), Failure> {
    struct Job {
        body_start: u64,
        uncompressed: usize,
        charged: usize,
        body: Vec<u8>,
    }
    let (body_start, compressed, uncompressed) = first;
    let charged = transient_bytes(compressed, uncompressed);
    meter.take(charged)?;
    let mut jobs = vec![Job {
        body_start,
        uncompressed,
        charged,
        body: match source.read(body_start, compressed) {
            Ok(body) => body.into_owned(),
            Err(error) => {
                meter.give(charged);
                return Err(error);
            }
        },
    }];
    let pages = meter.workers.min(LOOKAHEAD_PAGES);
    let mut held = uncompressed;
    let mut position = body_start + compressed as u64;
    while jobs.len() < pages && position < end && !(meter.cancelled)() {
        let Ok((header, header_len)) = page_header_at(source, position, end, column) else {
            break;
        };
        if !matches!(header.kind, md::DICTIONARY_PAGE | md::DATA_PAGE) {
            break;
        }
        let (Ok(compressed), Ok(uncompressed)) = (
            usize::try_from(header.compressed_page_size),
            usize::try_from(header.uncompressed_page_size),
        ) else {
            break;
        };
        let body_start = position + header_len as u64;
        if body_start
            .checked_add(compressed as u64)
            .is_none_or(|body_end| body_end > end)
            || held.saturating_add(uncompressed) > LOOKAHEAD_BYTES
        {
            break;
        }
        let charged = transient_bytes(compressed, uncompressed);
        if !meter.try_take(charged) {
            break;
        }
        let Ok(body) = source.read(body_start, compressed).map(Cow::into_owned) else {
            meter.give(charged);
            break;
        };
        held += uncompressed;
        position = body_start + compressed as u64;
        jobs.push(Job {
            body_start,
            uncompressed,
            charged,
            body,
        });
    }
    let limit = meter.decompress_limit;
    let pages: Vec<Result<Vec<u8>, Failure>> = if jobs.len() == 1 {
        vec![decompress_limited(
            codec,
            &jobs[0].body,
            jobs[0].uncompressed,
            limit,
            column,
        )]
    } else {
        let pool = pool.get_or_insert_with(|| Pool::start(meter.workers.min(LOOKAHEAD_PAGES)));
        let (reply, replies) = std::sync::mpsc::channel();
        for (index, job) in jobs.iter_mut().enumerate() {
            let task = Task {
                index,
                codec,
                body: std::mem::take(&mut job.body),
                expected: job.uncompressed,
                limit,
                column: column.to_string(),
                reply: reply.clone(),
            };
            if let Some(tasks) = &pool.tasks {
                let _ = tasks.send(task);
            }
        }
        drop(reply);
        let mut pages: Vec<Option<Result<Vec<u8>, Failure>>> = jobs.iter().map(|_| None).collect();
        while let Ok((index, page)) = replies.recv() {
            pages[index] = Some(page);
        }
        pages
            .into_iter()
            .map(|page| {
                page.unwrap_or_else(|| {
                    Err(Failure::format(format!(
                        "column `{column}`: decompressing a page stopped unexpectedly"
                    )))
                })
            })
            .collect()
    };
    for (job, page) in jobs.into_iter().zip(pages) {
        ahead.push_back(Ready {
            body_start: job.body_start,
            charged: job.charged,
            page,
        });
    }
    Ok(())
}

/// Gives back what pages decompressed ahead were charged and drops them.
fn drain_lookahead(ahead: &mut std::collections::VecDeque<Ready>, meter: &mut Meter<'_>) {
    for ready in ahead.drain(..) {
        meter.give(ready.charged);
    }
}

fn read_chunk(
    source: &mut Source<'_>,
    chunk: &Chunk<'_>,
    builder: &mut Builder,
    meter: &mut Meter<'_>,
    pool: &mut Option<Pool>,
) -> Result<(), Failure> {
    let mut ahead = std::collections::VecDeque::new();
    let result = read_chunk_pages(source, chunk, builder, meter, pool, &mut ahead);
    drain_lookahead(&mut ahead, meter);
    result
}

fn read_chunk_pages(
    source: &mut Source<'_>,
    chunk: &Chunk<'_>,
    builder: &mut Builder,
    meter: &mut Meter<'_>,
    pool: &mut Option<Pool>,
    ahead: &mut std::collections::VecDeque<Ready>,
) -> Result<(), Failure> {
    let column = builder.name.clone();
    let meta = chunk.meta;
    if chunk.rows == 0 && meta.num_values == 0 {
        return Ok(());
    }
    let file_length = source.len();
    let data_start = u64::try_from(meta.data_page_offset).unwrap_or(u64::MAX);
    let start = match meta.dictionary_page_offset {
        Some(offset) if offset > 0 && (offset as u64) < data_start => offset as u64,
        _ => data_start,
    };
    let size = u64::try_from(meta.total_compressed_size)
        .map_err(|_| Failure::format(format!("column `{column}` has a negative size")))?;
    let end = start
        .checked_add(size)
        .filter(|end| *end <= file_length.saturating_sub(8) && start >= 4)
        .ok_or_else(|| {
            Failure::format(format!(
                "column `{column}`: its pages (offset {start}, {size} bytes) are outside the file"
            ))
        })?;
    if meta.num_values < 0 || meta.num_values as usize != chunk.rows {
        return Err(Failure::format(format!(
            "column `{column}` holds {} values in a row group of {} rows",
            meta.num_values, chunk.rows
        )));
    }
    let mut reader = ChunkReader {
        column: &column,
        leaf: chunk.leaf,
        conv: chunk.conv,
        codec: meta.codec,
        dictionary: None,
    };
    let mut position = start;
    let mut values_read = 0usize;
    let max_def = chunk.leaf.max_def;
    while position < end && values_read < chunk.rows {
        meter.check_cancelled()?;
        let (header, header_len) = page_header_at(source, position, end, &column)?;
        let compressed = usize::try_from(header.compressed_page_size).map_err(|_| {
            Failure::format(format!("column `{column}`: a page has a negative size"))
        })?;
        let uncompressed = usize::try_from(header.uncompressed_page_size).map_err(|_| {
            Failure::format(format!("column `{column}`: a page has a negative size"))
        })?;
        let body_start = position + header_len as u64;
        if body_start
            .checked_add(compressed as u64)
            .is_none_or(|body_end| body_end > end)
        {
            return Err(Failure::format(format!(
                "column `{column}`: a page of {compressed} bytes runs past its column chunk"
            )));
        }
        let transient = transient_bytes(compressed, uncompressed);
        // A compressed page of a kind that is only decompressed is decompressed together with
        // the pages after it, on several threads; the page then arrives charged and ready.
        let mut prepared: Option<Result<Vec<u8>, Failure>> = None;
        if meter.workers > 1
            && reader.codec != md::UNCOMPRESSED
            && matches!(header.kind, md::DICTIONARY_PAGE | md::DATA_PAGE)
        {
            if ahead
                .front()
                .is_some_and(|ready| ready.body_start != body_start)
            {
                drain_lookahead(ahead, meter);
            }
            if ahead.is_empty() {
                fill_lookahead(
                    source,
                    meter,
                    ahead,
                    pool,
                    reader.codec,
                    &column,
                    end,
                    (body_start, compressed, uncompressed),
                )?;
            }
            if let Some(ready) = ahead.pop_front() {
                prepared = Some(ready.page);
            }
        }
        if prepared.is_none() {
            meter.take(transient)?;
        }
        let outcome = (|| -> Result<usize, Failure> {
            // A page decompressed ahead has been read already.
            let body = if prepared.is_some() {
                Cow::Borrowed(&[][..])
            } else {
                source.read(body_start, compressed)?
            };
            match header.kind {
                md::DICTIONARY_PAGE => {
                    let Some(page) = header.dictionary.as_ref() else {
                        return Err(Failure::format(format!(
                            "column `{column}`: a dictionary page has no dictionary header"
                        )));
                    };
                    let data = match prepared.take() {
                        Some(page) => page?,
                        None => unpack_page(reader.codec, &body, uncompressed, meter, &column)?,
                    };
                    reader.read_dictionary(&data, page)?;
                    if chunk.categories {
                        reader.preload_categories(builder);
                    }
                    builder.settle(meter)?;
                    Ok(0)
                }
                md::DATA_PAGE | md::DATA_PAGE_V2 => {
                    let (count, nulls, present, encoding, values, skip) = if header.kind
                        == md::DATA_PAGE
                    {
                        let Some(page) = header.data.as_ref() else {
                            return Err(Failure::format(format!(
                                "column `{column}`: a data page has no data page header"
                            )));
                        };
                        let count = usize::try_from(page.num_values).map_err(|_| {
                            Failure::format(format!(
                                "column `{column}`: a page has a negative count"
                            ))
                        })?;
                        if count > chunk.rows - values_read {
                            return Err(Failure::format(format!(
                                "column `{column}`: pages hold more values than the row group has rows"
                            )));
                        }
                        let data = match prepared.take() {
                            Some(page) => page?,
                            None => unpack_page(reader.codec, &body, uncompressed, meter, &column)?,
                        };
                        let mut offset = 0usize;
                        let mut present = count;
                        let valid = if max_def > 0 {
                            let width = enc::bit_width(max_def);
                            let flags = match page.definition_level_encoding {
                                md::RLE => {
                                    if data.len() < 4 {
                                        return Err(Failure::format(format!(
                                            "column `{column}`: a page ends inside its levels"
                                        )));
                                    }
                                    let length = u32::from_le_bytes(
                                        data[..4].try_into().expect("four bytes"),
                                    ) as usize;
                                    let body = data.get(4..4 + length).ok_or_else(|| {
                                        Failure::format(format!(
                                            "column `{column}`: definition levels run past the page"
                                        ))
                                    })?;
                                    let (flags, found, _) = enc::rle_hybrid_valid(
                                        body, max_def, count,
                                    )
                                    .map_err(|message| {
                                        Failure::format(format!("column `{column}`: {message}"))
                                    })?;
                                    offset = 4 + length;
                                    present = found;
                                    flags
                                }
                                md::BIT_PACKED => {
                                    let (levels, used) = enc::bit_packed_msb(&data, width, count)
                                        .map_err(|message| {
                                        Failure::format(format!("column `{column}`: {message}"))
                                    })?;
                                    offset = used;
                                    let flags = levels_to_valid(&levels, max_def, &column)?;
                                    present = flags.iter().filter(|has| **has).count();
                                    flags
                                }
                                other => {
                                    return Err(Failure::unsupported(format!(
                                        "column `{column}` has levels in the {} encoding",
                                        md::encoding_name(other)
                                    )))
                                }
                            };
                            (present < count).then_some(flags)
                        } else {
                            None
                        };
                        let skip = offset.min(data.len());
                        (
                            count,
                            valid,
                            present,
                            page.encoding,
                            Cow::<[u8]>::Owned(data),
                            skip,
                        )
                    } else {
                        let Some(page) = header.data_v2.as_ref() else {
                            return Err(Failure::format(format!(
                                "column `{column}`: a version 2 data page has no header"
                            )));
                        };
                        let count = usize::try_from(page.num_values).map_err(|_| {
                            Failure::format(format!(
                                "column `{column}`: a page has a negative count"
                            ))
                        })?;
                        if count > chunk.rows - values_read {
                            return Err(Failure::format(format!(
                                "column `{column}`: pages hold more values than the row group has rows"
                            )));
                        }
                        let repetition = usize::try_from(page.repetition_levels_byte_length)
                            .map_err(|_| {
                                Failure::format(format!("column `{column}`: negative level length"))
                            })?;
                        let definition = usize::try_from(page.definition_levels_byte_length)
                            .map_err(|_| {
                                Failure::format(format!("column `{column}`: negative level length"))
                            })?;
                        let levels_len = repetition + definition;
                        if levels_len > compressed || levels_len > uncompressed {
                            return Err(Failure::format(format!(
                                "column `{column}`: a page's levels are longer than the page"
                            )));
                        }
                        let mut present = count;
                        let valid = if max_def > 0 {
                            let (flags, found, _) = enc::rle_hybrid_valid(
                                &body[repetition..levels_len],
                                max_def,
                                count,
                            )
                            .map_err(|message| {
                                Failure::format(format!("column `{column}`: {message}"))
                            })?;
                            present = found;
                            (present < count).then_some(flags)
                        } else {
                            None
                        };
                        let values = if page.is_compressed && reader.codec != md::UNCOMPRESSED {
                            unpack_page(
                                reader.codec,
                                &body[levels_len..],
                                uncompressed - levels_len,
                                meter,
                                &column,
                            )?
                        } else {
                            if compressed != uncompressed {
                                return Err(Failure::format(format!(
                                    "column `{column}`: an uncompressed page's sizes differ"
                                )));
                            }
                            body[levels_len..].to_vec()
                        };
                        (count, valid, present, page.encoding, Cow::Owned(values), 0)
                    };
                    let valid = nulls;
                    let out = reader.page_values(encoding, &values[skip..], present, builder)?;
                    if reader.conv == Conv::Unsigned64 {
                        if let Out::Ints(ints) = &out {
                            if let Some(bad) = ints.iter().position(|value| *value < 0) {
                                // The page's values skip its null rows; the error names the row.
                                let in_page = match valid.as_deref() {
                                    None => bad,
                                    Some(flags) => flags
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, present)| **present)
                                        .nth(bad)
                                        .map_or(bad, |(row, _)| row),
                                };
                                return Err(value_error(
                                    &column,
                                    format!(
                                        "row {} of the file (counting from 0) holds {}, which is above the largest i64",
                                        builder.valid.len() + in_page,
                                        ints[bad] as u64
                                    ),
                                ));
                            }
                        }
                    }
                    builder.append(out, valid.as_deref(), count)?;
                    builder.settle(meter)?;
                    Ok(count)
                }
                _ => Ok(0),
            }
        })();
        meter.give(transient);
        values_read += outcome?;
        position = body_start + compressed as u64;
    }
    if values_read != chunk.rows {
        return Err(Failure::format(format!(
            "column `{column}`: its pages hold {values_read} values and the row group has {} rows",
            chunk.rows
        )));
    }
    Ok(())
}

/// The decompressed bytes of a page body.
pub(super) fn unpack_page(
    codec: i32,
    body: &[u8],
    uncompressed: usize,
    meter: &Meter<'_>,
    column: &str,
) -> Result<Vec<u8>, Failure> {
    if codec == md::UNCOMPRESSED {
        if body.len() != uncompressed {
            return Err(Failure::format(format!(
                "column `{column}`: an uncompressed page is {} bytes and its header says {uncompressed}",
                body.len()
            )));
        }
        return Ok(body.to_vec());
    }
    decompress(codec, body, uncompressed, meter, column)
}

/// Reads the named columns (all of them when `names` is empty), in the order given.
pub fn read_columns(
    source: &mut Source<'_>,
    names: &[String],
    meter: &mut Meter<'_>,
    keys: &Keys,
) -> Result<Vec<Column>, Failure> {
    read_columns_in(source, names, None, meter, keys)
}

/// Reads the named columns of only the row groups listed (by position in the file, in the order
/// given, repeats allowed): the rows of those groups, one after the other.
pub fn read_columns_groups(
    source: &mut Source<'_>,
    names: &[String],
    groups: &[usize],
    meter: &mut Meter<'_>,
    keys: &Keys,
) -> Result<Vec<Column>, Failure> {
    read_columns_in(source, names, Some(groups), meter, keys)
}

/// Rows below which the columns are decoded one after another.
const PARALLEL_DECODE_MIN_ROWS: usize = 1 << 16;

/// What a decoding thread asks of the thread that holds the run's meter.
enum Asked {
    Charge(usize, std::sync::mpsc::Sender<bool>),
    Release(usize),
    /// The thread has nothing more to ask.
    Done,
}

/// Says `Done` when a decoding thread ends, however it ends.
struct Finished(std::sync::mpsc::Sender<Asked>);

impl Drop for Finished {
    fn drop(&mut self) {
        let _ = self.0.send(Asked::Done);
    }
}

/// Decodes `jobs` (a builder and the chunks of its column, one for each row group) on up to
/// `threads` threads of the pool, sharing the open file; `false` when any of them failed, with
/// what they had charged given back, or when the pool had no thread to give. The calling thread
/// makes every charge for them.
fn decode_in_parallel(
    file: &File,
    len: u64,
    jobs: Vec<(&mut Builder, Vec<Chunk<'_>>)>,
    threads: usize,
    meter: &mut Meter<'_>,
) -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Mutex, PoisonError};
    let failed = AtomicBool::new(false);
    let decompress_limit = meter.decompress_limit;
    let queue = Mutex::new(jobs.into_iter());
    let (asks, asked) = mpsc::channel::<Asked>();
    let mut charged = 0usize;
    let asks = Mutex::new(asks);
    let decode = || {
        let asks = asks.lock().unwrap_or_else(PoisonError::into_inner).clone();
        let _finished = Finished(asks.clone());
        let (reply, answer) = mpsc::channel();
        let mut charge = |bytes: usize| {
            asks.send(Asked::Charge(bytes, reply.clone())).is_ok() && answer.recv().unwrap_or(false)
        };
        let mut release = |bytes: usize| {
            let _ = asks.send(Asked::Release(bytes));
        };
        // No read-ahead: the threads are already busy, one with each column.
        let mut try_charge = |_: usize| false;
        let cancelled = || failed.load(Ordering::Relaxed);
        let mut meter = Meter {
            charge: &mut charge,
            release: &mut release,
            try_charge: &mut try_charge,
            workers: 1,
            cancelled: &cancelled,
            decompress_limit,
        };
        loop {
            let next = queue.lock().unwrap_or_else(PoisonError::into_inner).next();
            let Some((builder, chunks)) = next else {
                return;
            };
            for chunk in &chunks {
                // Positioned reads, so that the threads can share one open file.
                let mut source = Source::Shared { file, len };
                if failed.load(Ordering::Relaxed)
                    || read_chunk(&mut source, chunk, builder, &mut meter, &mut None).is_err()
                {
                    failed.store(true, Ordering::Relaxed);
                    return;
                }
            }
        }
    };
    let ran = guion_vm_core::run_beside_pool(threads, &decode, |mut working| {
        for ask in &asked {
            match ask {
                Asked::Charge(bytes, reply) => {
                    let taken = !(meter.cancelled)() && (meter.charge)(bytes);
                    if taken {
                        charged = charged.saturating_add(bytes);
                    }
                    let _ = reply.send(taken);
                }
                Asked::Release(bytes) => {
                    charged = charged.saturating_sub(bytes);
                    meter.give(bytes);
                }
                Asked::Done => {
                    working -= 1;
                    if working == 0 {
                        return;
                    }
                }
            }
        }
    });
    let failed = failed.into_inner() || !ran;
    if failed {
        meter.give(charged);
    }
    !failed
}

fn read_columns_in(
    source: &mut Source<'_>,
    names: &[String],
    groups: Option<&[usize]>,
    meter: &mut Meter<'_>,
    keys: &Keys,
) -> Result<Vec<Column>, Failure> {
    let Footer { mut meta, crypto } = read_footer(source, meter, keys)?;
    let layout = parse_layout(&meta)?;
    check_row_counts(&meta)?;
    if let Some(groups) = groups {
        let count = meta.row_groups.len();
        let mut chosen = Vec::with_capacity(groups.len());
        for &index in groups {
            let Some(group) = meta.row_groups.get(index) else {
                return Err(Failure::Code(
                    "E_PARQUET_ARGUMENT",
                    format!("row group {index} is out of range: the file has {count}"),
                ));
            };
            let mut group = group.clone();
            if group.ordinal.is_none() {
                // An encrypted module is bound to the group's place in the file.
                group.ordinal = Some(i16::try_from(index).map_err(|_| {
                    Failure::unsupported(
                        "a file with more than 32767 row groups cannot be read by group",
                    )
                })?);
            }
            chosen.push(group);
        }
        meta.num_rows = chosen.iter().map(|group| group.num_rows).sum();
        meta.row_groups = chosen;
    }
    let selected: Vec<usize> = if names.is_empty() {
        (0..layout.tops.len()).collect()
    } else {
        let mut selected = Vec::with_capacity(names.len());
        for name in names {
            let Some(index) = layout.tops.iter().position(|top| &top.name == name) else {
                return Err(Failure::Code(
                    "E_PARQUET_COLUMN",
                    format!("the file has no column named `{name}`"),
                ));
            };
            selected.push(index);
        }
        selected
    };
    // A column that is nested or encrypted is read through its levels; the rest (nearly every
    // column) is read page by page into typed storage directly.
    let mut conversions: Vec<Option<Conv>> = Vec::with_capacity(selected.len());
    for &index in &selected {
        let top = &layout.tops[index];
        let encrypted = meta
            .row_groups
            .iter()
            .any(|group| group.columns[top.leaves.start].crypto.is_some());
        if top.nested || encrypted {
            conversions.push(None);
            continue;
        }
        let leaf = &layout.leaves[top.leaves.start];
        let element = &meta.schema[leaf.element];
        let conv = conversion(leaf, element)
            .map_err(|reason| Failure::unsupported(format!("column `{}`: {reason}", top.name)))?;
        for group in &meta.row_groups {
            let chunk = &group.columns[top.leaves.start];
            if chunk
                .file_path
                .as_deref()
                .is_some_and(|path| !path.is_empty())
            {
                return Err(Failure::unsupported(format!(
                    "column `{}` is stored in another file",
                    top.name
                )));
            }
            let Some(chunk_meta) = &chunk.meta else {
                return Err(Failure::format(format!(
                    "column `{}` has a chunk without metadata",
                    top.name
                )));
            };
            if chunk_meta.physical != leaf.physical {
                return Err(Failure::format(format!(
                    "column `{}` has a chunk of type {} in a {} column",
                    top.name,
                    md::physical_name(chunk_meta.physical),
                    md::physical_name(leaf.physical)
                )));
            }
            if !matches!(
                chunk_meta.codec,
                md::UNCOMPRESSED
                    | md::SNAPPY
                    | md::GZIP
                    | md::ZSTD
                    | md::LZ4_RAW
                    | md::LZ4
                    | md::BROTLI
                    | md::LZO
            ) {
                return Err(Failure::unsupported(format!(
                    "column `{}` is compressed with {}, which this reader does not decode",
                    top.name,
                    md::codec_name(chunk_meta.codec)
                )));
            }
        }
        conversions.push(Some(conv));
    }
    let total_rows = usize::try_from(meta.num_rows)
        .map_err(|_| Failure::format("the footer has a negative row count"))?;
    let pandas = pandas_info(&meta);
    let new_builders = |meter: &mut Meter<'_>| -> Result<Vec<Option<Builder>>, Failure> {
        let mut builders: Vec<Option<Builder>> = Vec::with_capacity(selected.len());
        for (position, &index) in selected.iter().enumerate() {
            let Some(conv) = conversions[position] else {
                builders.push(None);
                continue;
            };
            let kind = conv.kind();
            let bytes = total_rows.saturating_mul(Builder::bytes_per_row(kind) + VALID_BYTES);
            meter.take(bytes)?;
            let mut builder = Builder::new(&layout.tops[index].name, kind, total_rows);
            builder.unit = conv.unit_code();
            if conv == Conv::Signed64 {
                if let Some(unit) = arrow_duration(
                    &pandas,
                    &layout.tops[index].name,
                    0,
                    layout.tops[index].leaves.len(),
                ) {
                    builder.unit = unit;
                }
            }
            if !pandas
                .categorical
                .contains(layout.tops[index].name.as_str())
            {
                builder.pack_text = keys.pack_text;
            }
            builders.push(Some(builder));
        }
        Ok(builders)
    };
    let mut builders = new_builders(meter)?;
    // Threads for decompressing pages, started on first use and ended with the read.
    let mut pool: Option<Pool> = None;
    let categorical: Vec<bool> = selected
        .iter()
        .map(|&index| {
            pandas
                .categorical
                .contains(layout.tops[index].name.as_str())
        })
        .collect();
    let flat = conversions.iter().filter(|conv| conv.is_some()).count();
    let mut done = false;
    if let Source::File { file, len } = source {
        if meter.workers > 1 && flat > 1 && total_rows >= PARALLEL_DECODE_MIN_ROWS {
            let jobs = builders
                .iter_mut()
                .enumerate()
                .filter_map(|(position, builder)| {
                    let conv = conversions[position]?;
                    let chunks = meta
                        .row_groups
                        .iter()
                        .map(|group| {
                            let index = selected[position];
                            chunk_of(&layout, index, &categorical, position, group, conv)
                        })
                        .collect();
                    Some((builder.as_mut()?, chunks))
                })
                .collect();
            done = decode_in_parallel(file, *len, jobs, meter.workers.min(flat), meter);
            if !done {
                // What the builders held goes back with them, and the read starts over on
                // one thread, which words the error.
                meter.check_cancelled()?;
                meter.give(builder_bytes(&builders, total_rows));
                builders = new_builders(meter)?;
            }
        }
    }
    if !done {
        for group in &meta.row_groups {
            for (position, builder) in builders.iter_mut().enumerate() {
                let (Some(conv), Some(builder)) = (conversions[position], builder.as_mut()) else {
                    continue;
                };
                let chunk = chunk_of(
                    &layout,
                    selected[position],
                    &categorical,
                    position,
                    group,
                    conv,
                );
                read_chunk(source, &chunk, builder, meter, &mut pool)?;
            }
        }
    }
    drop(pool);
    let mut columns = Vec::with_capacity(selected.len());
    for (position, &index) in selected.iter().enumerate() {
        match builders[position].take() {
            Some(builder) => {
                let mut column = builder.finish();
                if column.kind == Kind::Timestamp {
                    if let Some(zone) = timestamp_zone(&meta, &pandas, &layout, &layout.tops[index])
                    {
                        column.dictionary = vec![zone];
                    }
                }
                columns.push(column);
            }
            None => columns.push(super::nested::read_top(
                source,
                &meta,
                &layout,
                crypto.as_ref(),
                &layout.tops[index],
                &pandas.arrow,
                meter,
            )?),
        }
    }
    Ok(columns)
}

/// The stored chunk of the selected flat column `position` (top-level column `index`) in `group`.
fn chunk_of<'a>(
    layout: &'a Layout,
    index: usize,
    categorical: &[bool],
    position: usize,
    group: &'a md::RowGroup,
    conv: Conv,
) -> Chunk<'a> {
    let top = &layout.tops[index];
    Chunk {
        leaf: &layout.leaves[top.leaves.start],
        conv,
        meta: group.columns[top.leaves.start]
            .meta
            .as_ref()
            .expect("checked above"),
        rows: group.num_rows as usize,
        categories: categorical[position],
    }
}

/// What [`Builder`]s were charged when they were made.
fn builder_bytes(builders: &[Option<Builder>], rows: usize) -> usize {
    builders
        .iter()
        .flatten()
        .map(|builder| rows.saturating_mul(Builder::bytes_per_row(builder.kind) + VALID_BYTES))
        .sum()
}

/// What the file's `pandas` metadata says about its columns, read once for the whole file (a wide file asks about
/// every column, so a parse for each would be quadratic).
#[derive(Default)]
pub(super) struct PandasInfo {
    categorical: std::collections::HashSet<String>,
    zones: std::collections::HashMap<String, String>,
    /// What the `ARROW:schema` entry says about each column's stored columns.
    pub(super) arrow: std::collections::HashMap<String, Vec<super::arrow_schema::Hint>>,
}

fn pandas_info(meta: &FileMetaData) -> PandasInfo {
    let mut info = PandasInfo {
        arrow: super::arrow_schema::read_hints(meta),
        ..PandasInfo::default()
    };
    for (key, value) in &meta.key_value {
        if key != "pandas" {
            continue;
        }
        let Ok(document) = guion_json::from_str::<guion_json::Value>(value) else {
            continue;
        };
        if let Some(entries) = document["columns"].as_array() {
            for entry in entries {
                let Some(name) = entry["name"].as_str() else {
                    continue;
                };
                if entry["pandas_type"].as_str() == Some("categorical") {
                    info.categorical.insert(name.to_owned());
                }
                if let Some(zone) = entry["metadata"]["timezone"].as_str() {
                    if !zone.is_empty() {
                        info.zones
                            .entry(name.to_owned())
                            .or_insert_with(|| zone.to_owned());
                    }
                }
            }
        }
    }
    info
}

/// The unit code of a duration the file's Arrow schema gives the stored column `leaf` of the top-level column `name`
/// (which has `leaves` stored columns), or `None`.
pub(super) fn arrow_duration(
    pandas: &PandasInfo,
    name: &str,
    leaf: usize,
    leaves: usize,
) -> Option<i64> {
    let hints = pandas.arrow.get(name)?;
    if hints.len() != leaves {
        return None;
    }
    hints
        .get(leaf)?
        .duration
        .map(|unit| super::arrow_schema::DURATION_BASE + unit)
}

/// The time zone a flat timestamp column reads in: the zone the `pandas` metadata gives it, or UTC
/// when the file says the values are adjusted to UTC (the file's own statement about an instant);
/// `None` for a wall-clock reading (no zone), an INT96 or a date.
fn timestamp_zone(
    meta: &FileMetaData,
    pandas: &PandasInfo,
    layout: &Layout,
    top: &Top,
) -> Option<String> {
    let leaf = &layout.leaves[top.leaves.start];
    let element = &meta.schema[leaf.element];
    let adjusted = match (&element.logical, element.converted) {
        (Some(LogicalType::Timestamp { utc, .. }), _) => *utc,
        (None, Some(md::CONVERTED_TIMESTAMP_MILLIS | md::CONVERTED_TIMESTAMP_MICROS)) => true,
        _ => false,
    };
    if !adjusted {
        return None;
    }
    if let Some(zone) = pandas.zones.get(top.name.as_str()) {
        return Some(zone.clone());
    }
    // the Arrow schema a writer such as pyarrow stores names the zone
    if let Some(zone) = pandas
        .arrow
        .get(top.name.as_str())
        .filter(|hints| hints.len() == 1)
        .and_then(|hints| hints[0].zone.clone())
    {
        return Some(zone);
    }
    Some("UTC".to_owned())
}

// ---- row-group statistics -----------------------------------------------------------------

/// A bound the file's statistics give for a column's values in one row group, read as the column's
/// frames kind: `Int` for `i64`, `Timestamp` in microseconds since the epoch (a date is midnight).
#[derive(Clone, Debug, PartialEq)]
pub enum Stat {
    Int(i64),
    Float(f64),
    Bool(bool),
    Timestamp(i64),
    Text(String),
}

/// One top-level column in one row group. `kind` is the frames kind (empty when the column is
/// nested, encrypted or has no kind); `nulls` is -1 when the file does not say.
#[derive(Clone, Debug, PartialEq)]
pub struct ColumnStats {
    pub name: String,
    pub kind: String,
    pub nulls: i64,
    pub min: Option<Stat>,
    pub max: Option<Stat>,
}

/// One row group of the footer.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupStats {
    pub index: usize,
    pub rows: i64,
    pub bytes: i64,
    pub columns: Vec<ColumnStats>,
}

fn scaled(unit: TimeUnit, value: i64) -> Option<i64> {
    match unit {
        TimeUnit::Millis => value.checked_mul(1000),
        TimeUnit::Micros => Some(value),
        TimeUnit::Nanos => Some(value.div_euclid(1000)),
    }
}

/// `upper` is true for a maximum: a nanosecond timestamp's bound is rounded up to the microsecond, so a row group that
/// holds 12:00:00.0000005 is never cut by a filter at 12:00:00.000000 (both bounds are in microseconds).
fn decode_stat(conv: Conv, physical: i32, bytes: &[u8], upper: bool) -> Option<Stat> {
    let le_i64 = || Some(i64::from_le_bytes(bytes.try_into().ok()?));
    let le_i32 = || Some(i32::from_le_bytes(bytes.try_into().ok()?));
    match conv {
        Conv::Bool => (bytes.len() == 1).then(|| Stat::Bool(bytes[0] != 0)),
        Conv::Signed32 => le_i32().map(|v| Stat::Int(i64::from(v))),
        Conv::Unsigned32 => Some(Stat::Int(i64::from(u32::from_le_bytes(
            bytes.try_into().ok()?,
        )))),
        Conv::Signed64 => le_i64().map(Stat::Int),
        Conv::Unsigned64 => i64::try_from(u64::from_le_bytes(bytes.try_into().ok()?))
            .ok()
            .map(Stat::Int),
        Conv::Float32 => {
            let value = f64::from(f32::from_le_bytes(bytes.try_into().ok()?));
            value.is_finite().then_some(Stat::Float(value))
        }
        Conv::Float64 => {
            let value = f64::from_le_bytes(bytes.try_into().ok()?);
            value.is_finite().then_some(Stat::Float(value))
        }
        Conv::Float16 => {
            let value = half_to_f64(u16::from_le_bytes(bytes.try_into().ok()?));
            value.is_finite().then_some(Stat::Float(value))
        }
        Conv::Date => le_i32()
            .and_then(|days| i64::from(days).checked_mul(MICROS_PER_DAY))
            .map(Stat::Timestamp),
        Conv::Timestamp(TimeUnit::Nanos) if upper => le_i64()
            .and_then(|v| v.checked_add(999).map(|up| up.div_euclid(1000)))
            .map(Stat::Timestamp),
        Conv::Timestamp(unit) => le_i64().and_then(|v| scaled(unit, v)).map(Stat::Timestamp),
        Conv::Time(unit) => {
            let value = if physical == md::INT32 {
                i64::from(le_i32()?)
            } else {
                le_i64()?
            };
            scaled(unit, value).map(Stat::Int)
        }
        Conv::Decimal { scale } => {
            let unscaled = match physical {
                md::INT32 => i128::from(le_i32()?),
                md::INT64 => i128::from(le_i64()?),
                _ => big_endian_i128(bytes, "").ok()?,
            };
            let value = decimal_to_f64(unscaled, scale);
            value.is_finite().then_some(Stat::Float(value))
        }
        Conv::Text | Conv::Binary => String::from_utf8(bytes.to_vec()).ok().map(Stat::Text),
        Conv::Int96 | Conv::Uuid => None,
    }
}

/// The footer's row groups with the statistics of each top-level column that has them, without
/// reading any data page.
pub fn row_groups(
    source: &mut Source<'_>,
    meter: &mut Meter<'_>,
    keys: &Keys,
) -> Result<Vec<GroupStats>, Failure> {
    let Footer { meta, .. } = read_footer(source, meter, keys)?;
    let layout = parse_layout(&meta)?;
    check_row_counts(&meta)?;
    let mut out = Vec::with_capacity(meta.row_groups.len());
    for (index, group) in meta.row_groups.iter().enumerate() {
        let mut columns = Vec::with_capacity(layout.tops.len());
        for top in &layout.tops {
            let mut stats = ColumnStats {
                name: top.name.clone(),
                kind: String::new(),
                nulls: -1,
                min: None,
                max: None,
            };
            if !top.nested {
                let leaf = &layout.leaves[top.leaves.start];
                let chunk = &group.columns[top.leaves.start];
                if let (Some(chunk_meta), Ok(conv)) =
                    (&chunk.meta, conversion(leaf, &meta.schema[leaf.element]))
                {
                    stats.kind = conv.kind().name().to_owned();
                    if let Some(found) = &chunk_meta.statistics {
                        stats.nulls = found.null_count.unwrap_or(-1);
                        // Both bounds or neither: one alone cannot rule a group in or out.
                        if let (Some(low), Some(high)) = (&found.min_value, &found.max_value) {
                            if let (Some(low), Some(high)) = (
                                decode_stat(conv, leaf.physical, low, false),
                                decode_stat(conv, leaf.physical, high, true),
                            ) {
                                // A float range that is not ordered (a writer that let a NaN into the
                                // comparisons) rules nothing out.
                                let ordered = match (&low, &high) {
                                    (Stat::Float(low), Stat::Float(high)) => low <= high,
                                    _ => true,
                                };
                                if ordered {
                                    stats.min = Some(low);
                                    stats.max = Some(high);
                                }
                            }
                        }
                    }
                }
            }
            columns.push(stats);
        }
        out.push(GroupStats {
            index,
            rows: group.num_rows,
            bytes: group.total_byte_size,
            columns,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with_ceiling<T>(work: impl FnOnce(&Meter<'_>) -> T) -> T {
        let mut charge = |_: usize| true;
        let mut release = |_: usize| {};
        let mut try_charge = |_: usize| true;
        let cancelled = || false;
        let meter = Meter {
            charge: &mut charge,
            release: &mut release,
            try_charge: &mut try_charge,
            workers: 1,
            cancelled: &cancelled,
            decompress_limit: 1 << 20,
        };
        work(&meter)
    }

    /// Brotli pages (`brotli.compress(b"hello")` from Python brotli 1.2.0) read through the
    /// codec dispatch, and a page whose size is not the header's, a stream that stops short and
    /// bytes after the stream are each refused.
    #[test]
    fn brotli_pages_read_and_a_wrong_size_or_a_broken_stream_is_refused() {
        let hello = [0x0B, 0x02, 0x80, 0x68, 0x65, 0x6C, 0x6C, 0x6F, 0x03];
        with_ceiling(|meter| {
            let page = decompress(md::BROTLI, &hello, 5, meter, "c").unwrap();
            assert_eq!(page, b"hello");
            for (data, expected) in [(&hello[..], 4usize), (&hello[..], 6), (&hello[..8], 5)] {
                assert!(decompress(md::BROTLI, data, expected, meter, "c").is_err());
            }
            let mut trailing = hello.to_vec();
            trailing.push(0);
            assert!(decompress(md::BROTLI, &trailing, 5, meter, "c").is_err());
        });
    }

    /// The legacy `LZ4` codec frames each block with big-endian sizes (Hadoop's), and some
    /// writers put a raw block under the same code; both read.
    #[test]
    fn hadoop_framed_and_raw_lz4_both_read_under_the_lz4_codec() {
        let text: Vec<u8> = (0..5000u32).flat_map(|n| (n % 97).to_le_bytes()).collect();
        let block = lz4::compress(&text);
        let mut framed = Vec::new();
        framed.extend_from_slice(&(text.len() as u32).to_be_bytes());
        framed.extend_from_slice(&(block.len() as u32).to_be_bytes());
        framed.extend_from_slice(&block);
        with_ceiling(|meter| {
            assert_eq!(
                decompress(md::LZ4, &framed, text.len(), meter, "c").unwrap(),
                text
            );
            assert_eq!(
                decompress(md::LZ4, &block, text.len(), meter, "c").unwrap(),
                text
            );
            // Two framed blocks are one page.
            let half = text.len() / 2;
            let first = lz4::compress(&text[..half]);
            let second = lz4::compress(&text[half..]);
            let mut two = Vec::new();
            for (part, bytes) in [(&text[..half], &first), (&text[half..], &second)] {
                two.extend_from_slice(&(part.len() as u32).to_be_bytes());
                two.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                two.extend_from_slice(bytes);
            }
            assert_eq!(
                decompress(md::LZ4, &two, text.len(), meter, "c").unwrap(),
                text
            );
            // A frame that lies about its size is an error, not garbage.
            let mut lying = framed.clone();
            lying[3] ^= 1;
            assert!(decompress(md::LZ4, &lying, text.len(), meter, "c").is_err());
        });
    }
}
