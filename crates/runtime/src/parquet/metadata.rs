//! The Parquet metadata structures this reader and writer use, decoded from and encoded to the
//! Thrift compact protocol. Only the fields that are read or written are kept; every other
//! field, of any type, is skipped correctly.
//!
//! Reference only, never vendored: `parquet.thrift` of apache/parquet-format at the release tag
//! `apache-parquet-format-2.14.0`.

use super::thrift::{self, Reader, ThriftError, Writer};

type Result<T> = std::result::Result<T, ThriftError>;

fn missing<T>(what: &str) -> Result<T> {
    Err(ThriftError(format!("a required field is missing: {what}")))
}

// Physical types (`Type`).
pub const BOOLEAN: i32 = 0;
pub const INT32: i32 = 1;
pub const INT64: i32 = 2;
pub const INT96: i32 = 3;
pub const FLOAT: i32 = 4;
pub const DOUBLE: i32 = 5;
pub const BYTE_ARRAY: i32 = 6;
pub const FIXED_LEN_BYTE_ARRAY: i32 = 7;

pub fn physical_name(physical: i32) -> &'static str {
    match physical {
        BOOLEAN => "BOOLEAN",
        INT32 => "INT32",
        INT64 => "INT64",
        INT96 => "INT96",
        FLOAT => "FLOAT",
        DOUBLE => "DOUBLE",
        BYTE_ARRAY => "BYTE_ARRAY",
        FIXED_LEN_BYTE_ARRAY => "FIXED_LEN_BYTE_ARRAY",
        _ => "UNKNOWN",
    }
}

// Repetition types.
pub const REQUIRED: i32 = 0;
pub const OPTIONAL: i32 = 1;
pub const REPEATED: i32 = 2;

// Converted types (`ConvertedType`), the older form of the logical types.
pub const CONVERTED_UTF8: i32 = 0;
pub const CONVERTED_MAP: i32 = 1;
pub const CONVERTED_MAP_KEY_VALUE: i32 = 2;
pub const CONVERTED_LIST: i32 = 3;
pub const CONVERTED_ENUM: i32 = 4;
pub const CONVERTED_DECIMAL: i32 = 5;
pub const CONVERTED_DATE: i32 = 6;
pub const CONVERTED_TIME_MILLIS: i32 = 7;
pub const CONVERTED_TIME_MICROS: i32 = 8;
pub const CONVERTED_TIMESTAMP_MILLIS: i32 = 9;
pub const CONVERTED_TIMESTAMP_MICROS: i32 = 10;
pub const CONVERTED_UINT_8: i32 = 11;
pub const CONVERTED_UINT_16: i32 = 12;
pub const CONVERTED_UINT_32: i32 = 13;
pub const CONVERTED_UINT_64: i32 = 14;
pub const CONVERTED_INT_8: i32 = 15;
pub const CONVERTED_INT_16: i32 = 16;
pub const CONVERTED_INT_32: i32 = 17;
pub const CONVERTED_INT_64: i32 = 18;
pub const CONVERTED_JSON: i32 = 19;
pub const CONVERTED_BSON: i32 = 20;
pub const CONVERTED_INTERVAL: i32 = 21;

// Encodings.
pub const PLAIN: i32 = 0;
pub const PLAIN_DICTIONARY: i32 = 2;
pub const RLE: i32 = 3;
pub const BIT_PACKED: i32 = 4;
pub const DELTA_BINARY_PACKED: i32 = 5;
pub const DELTA_LENGTH_BYTE_ARRAY: i32 = 6;
pub const DELTA_BYTE_ARRAY: i32 = 7;
pub const RLE_DICTIONARY: i32 = 8;
pub const BYTE_STREAM_SPLIT: i32 = 9;

pub fn encoding_name(encoding: i32) -> String {
    match encoding {
        PLAIN => "PLAIN".into(),
        PLAIN_DICTIONARY => "PLAIN_DICTIONARY".into(),
        RLE => "RLE".into(),
        BIT_PACKED => "BIT_PACKED".into(),
        DELTA_BINARY_PACKED => "DELTA_BINARY_PACKED".into(),
        DELTA_LENGTH_BYTE_ARRAY => "DELTA_LENGTH_BYTE_ARRAY".into(),
        DELTA_BYTE_ARRAY => "DELTA_BYTE_ARRAY".into(),
        RLE_DICTIONARY => "RLE_DICTIONARY".into(),
        BYTE_STREAM_SPLIT => "BYTE_STREAM_SPLIT".into(),
        10 => "ALP".into(),
        other => format!("encoding {other}"),
    }
}

// Compression codecs.
pub const UNCOMPRESSED: i32 = 0;
pub const SNAPPY: i32 = 1;
pub const GZIP: i32 = 2;
pub const LZO: i32 = 3;
pub const BROTLI: i32 = 4;
pub const LZ4: i32 = 5;
pub const ZSTD: i32 = 6;
pub const LZ4_RAW: i32 = 7;

pub fn codec_name(codec: i32) -> String {
    match codec {
        UNCOMPRESSED => "UNCOMPRESSED".into(),
        SNAPPY => "SNAPPY".into(),
        GZIP => "GZIP".into(),
        LZO => "LZO".into(),
        BROTLI => "BROTLI".into(),
        LZ4 => "LZ4".into(),
        ZSTD => "ZSTD".into(),
        LZ4_RAW => "LZ4_RAW".into(),
        other => format!("codec {other}"),
    }
}

// Page types.
pub const DATA_PAGE: i32 = 0;
pub const INDEX_PAGE: i32 = 1;
pub const DICTIONARY_PAGE: i32 = 2;
pub const DATA_PAGE_V2: i32 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TimeUnit {
    Millis,
    Micros,
    Nanos,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LogicalType {
    String,
    Map,
    List,
    Enum,
    Decimal {
        scale: i32,
        precision: i32,
    },
    Date,
    Time {
        utc: bool,
        unit: TimeUnit,
    },
    Timestamp {
        utc: bool,
        unit: TimeUnit,
    },
    Integer {
        bits: i8,
        signed: bool,
    },
    Unknown,
    Json,
    Bson,
    Uuid,
    Float16,
    /// A logical type this reader does not interpret (variant, geometry, geography, file).
    Other(i16),
}

impl LogicalType {
    /// The name `parquet_schema` reports, as pyarrow writes it for the common cases.
    pub fn describe(&self) -> String {
        let unit = |unit: &TimeUnit| match unit {
            TimeUnit::Millis => "MILLIS",
            TimeUnit::Micros => "MICROS",
            TimeUnit::Nanos => "NANOS",
        };
        match self {
            LogicalType::String => "STRING".into(),
            LogicalType::Map => "MAP".into(),
            LogicalType::List => "LIST".into(),
            LogicalType::Enum => "ENUM".into(),
            LogicalType::Decimal { scale, precision } => format!("DECIMAL({precision},{scale})"),
            LogicalType::Date => "DATE".into(),
            LogicalType::Time { utc, unit: u } => format!("TIME({},{utc})", unit(u)),
            LogicalType::Timestamp { utc, unit: u } => format!("TIMESTAMP({},{utc})", unit(u)),
            LogicalType::Integer { bits, signed } => {
                format!("INT({bits},{})", if *signed { "true" } else { "false" })
            }
            LogicalType::Unknown => "UNKNOWN".into(),
            LogicalType::Json => "JSON".into(),
            LogicalType::Bson => "BSON".into(),
            LogicalType::Uuid => "UUID".into(),
            LogicalType::Float16 => "FLOAT16".into(),
            LogicalType::Other(id) => format!("LOGICAL({id})"),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct SchemaElement {
    pub physical: Option<i32>,
    pub type_length: Option<i32>,
    pub repetition: Option<i32>,
    pub name: String,
    pub num_children: Option<i32>,
    pub converted: Option<i32>,
    pub scale: Option<i32>,
    pub precision: Option<i32>,
    pub logical: Option<LogicalType>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Statistics {
    pub null_count: Option<i64>,
    pub min_value: Option<Vec<u8>>,
    pub max_value: Option<Vec<u8>>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnMetaData {
    pub physical: i32,
    pub encodings: Vec<i32>,
    pub path: Vec<String>,
    pub codec: i32,
    pub num_values: i64,
    pub total_uncompressed_size: i64,
    pub total_compressed_size: i64,
    pub data_page_offset: i64,
    pub dictionary_page_offset: Option<i64>,
    pub statistics: Option<Statistics>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ColumnChunk {
    pub file_path: Option<String>,
    pub file_offset: i64,
    pub meta: Option<ColumnMetaData>,
    /// How the chunk is encrypted, when it is.
    pub crypto: Option<ColumnCrypto>,
    /// The column metadata, encrypted with the column's key, in place of `meta`.
    pub encrypted_meta: Option<Vec<u8>>,
}

/// The encryption of one column chunk: with the footer key (`path` is `None`) or with a key of its
/// own, named by the column's path and an opaque `key_metadata`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ColumnCrypto {
    pub path: Option<Vec<String>>,
    pub key_metadata: Vec<u8>,
}

/// The algorithm a file is encrypted with (`EncryptionAlgorithm`): `AES_GCM_V1`, or
/// `AES_GCM_CTR_V1` when `ctr` is set (data pages in CTR mode, every other module in GCM).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EncryptionAlgorithm {
    pub ctr: bool,
    pub aad_prefix: Option<Vec<u8>>,
    pub aad_file_unique: Vec<u8>,
    pub supply_aad_prefix: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RowGroup {
    pub columns: Vec<ColumnChunk>,
    pub total_byte_size: i64,
    pub num_rows: i64,
    pub ordinal: Option<i16>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileMetaData {
    pub version: i32,
    pub schema: Vec<SchemaElement>,
    pub num_rows: i64,
    pub row_groups: Vec<RowGroup>,
    /// The file's key-value metadata (`pandas` and `ARROW:schema` are the ones writers add).
    pub key_value: Vec<(String, String)>,
    pub created_by: Option<String>,
    /// The algorithm the footer names (a file with a plaintext footer that has encrypted columns).
    pub encryption: Option<EncryptionAlgorithm>,
    /// What a reader needs to find the footer key of a file with a plaintext footer.
    pub footer_key_metadata: Vec<u8>,
}

/// Reads a struct's fields, handing each to `each` with the reader; `each` returns whether it
/// consumed the field, and an unconsumed field is skipped.
fn read_struct<'a>(
    reader: &mut Reader<'a>,
    mut each: impl FnMut(&mut Reader<'a>, i16, u8) -> Result<bool>,
) -> Result<()> {
    reader.enter()?;
    let mut last = 0;
    while let Some(header) = reader.field(last)? {
        if !each(reader, header.id, header.kind)? {
            reader.skip(header.kind)?;
        }
        last = header.id;
    }
    reader.leave();
    Ok(())
}

fn expect(kind: u8, wanted: &[u8], what: &str) -> Result<()> {
    if wanted.contains(&kind) {
        Ok(())
    } else {
        Err(ThriftError(format!(
            "the field {what} has the wrong Thrift type {kind}"
        )))
    }
}

fn read_list<'a, T>(
    reader: &mut Reader<'a>,
    kind: u8,
    what: &str,
    mut element: impl FnMut(&mut Reader<'a>) -> Result<T>,
) -> Result<Vec<T>> {
    expect(kind, &[thrift::T_LIST], what)?;
    let (_, size) = reader.list_header()?;
    let mut items = Vec::with_capacity(size.min(1024));
    for _ in 0..size {
        items.push(element(reader)?);
    }
    Ok(items)
}

fn read_key_value(reader: &mut Reader<'_>) -> Result<(String, String)> {
    let mut key = String::new();
    let mut value = String::new();
    read_struct(reader, |reader, id, _| {
        match id {
            1 => key = reader.string()?,
            2 => value = reader.string()?,
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    Ok((key, value))
}

fn read_time_unit(reader: &mut Reader<'_>) -> Result<TimeUnit> {
    let mut unit = None;
    read_struct(reader, |reader, id, _| {
        unit = Some(match id {
            1 => TimeUnit::Millis,
            2 => TimeUnit::Micros,
            3 => TimeUnit::Nanos,
            _ => return Ok(false),
        });
        reader.skip(thrift::T_STRUCT)?;
        Ok(true)
    })?;
    unit.map_or_else(|| missing("TimeUnit"), Ok)
}

fn read_logical_type(reader: &mut Reader<'_>) -> Result<Option<LogicalType>> {
    let mut found = None;
    read_struct(reader, |reader, id, kind| {
        let value = match id {
            1 => LogicalType::String,
            2 => LogicalType::Map,
            3 => LogicalType::List,
            4 => LogicalType::Enum,
            5 => {
                let (mut scale, mut precision) = (0, 0);
                read_struct(reader, |reader, id, _| {
                    match id {
                        1 => scale = reader.i32()?,
                        2 => precision = reader.i32()?,
                        _ => return Ok(false),
                    }
                    Ok(true)
                })?;
                found = Some(LogicalType::Decimal { scale, precision });
                return Ok(true);
            }
            6 => LogicalType::Date,
            7 | 8 => {
                let (mut utc, mut unit) = (false, None);
                read_struct(reader, |reader, id, kind| {
                    match id {
                        1 => utc = kind == thrift::T_TRUE,
                        2 => unit = Some(read_time_unit(reader)?),
                        _ => return Ok(false),
                    }
                    Ok(true)
                })?;
                let Some(unit) = unit else {
                    return missing("TimeType.unit");
                };
                found = Some(if id == 7 {
                    LogicalType::Time { utc, unit }
                } else {
                    LogicalType::Timestamp { utc, unit }
                });
                return Ok(true);
            }
            10 => {
                let (mut bits, mut signed) = (0i8, true);
                read_struct(reader, |reader, id, kind| {
                    match id {
                        1 => bits = reader.byte()? as i8,
                        2 => signed = kind == thrift::T_TRUE,
                        _ => return Ok(false),
                    }
                    Ok(true)
                })?;
                found = Some(LogicalType::Integer { bits, signed });
                return Ok(true);
            }
            11 => LogicalType::Unknown,
            12 => LogicalType::Json,
            13 => LogicalType::Bson,
            14 => LogicalType::Uuid,
            15 => LogicalType::Float16,
            other => LogicalType::Other(other),
        };
        reader.skip(kind)?;
        found = Some(value);
        Ok(true)
    })?;
    Ok(found)
}

fn read_schema_element(reader: &mut Reader<'_>) -> Result<SchemaElement> {
    let mut element = SchemaElement::default();
    let mut named = false;
    read_struct(reader, |reader, id, kind| {
        match id {
            1 => element.physical = Some(reader.i32()?),
            2 => element.type_length = Some(reader.i32()?),
            3 => element.repetition = Some(reader.i32()?),
            4 => {
                element.name = reader.string()?;
                named = true;
            }
            5 => element.num_children = Some(reader.i32()?),
            6 => element.converted = Some(reader.i32()?),
            7 => element.scale = Some(reader.i32()?),
            8 => element.precision = Some(reader.i32()?),
            10 => {
                expect(kind, &[thrift::T_STRUCT], "logicalType")?;
                element.logical = read_logical_type(reader)?;
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    if !named {
        return missing("SchemaElement.name");
    }
    Ok(element)
}

fn read_statistics(reader: &mut Reader<'_>) -> Result<Statistics> {
    let mut statistics = Statistics::default();
    read_struct(reader, |reader, id, _| {
        match id {
            3 => statistics.null_count = Some(reader.i64()?),
            5 => statistics.max_value = Some(reader.binary()?.to_vec()),
            6 => statistics.min_value = Some(reader.binary()?.to_vec()),
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    Ok(statistics)
}

fn read_column_metadata(reader: &mut Reader<'_>) -> Result<ColumnMetaData> {
    let mut meta = ColumnMetaData::default();
    let mut seen = [false; 6];
    read_struct(reader, |reader, id, kind| {
        match id {
            1 => {
                meta.physical = reader.i32()?;
                seen[0] = true;
            }
            2 => {
                meta.encodings = read_list(reader, kind, "encodings", |reader| reader.i32())?;
                seen[1] = true;
            }
            3 => {
                meta.path = read_list(reader, kind, "path_in_schema", |reader| reader.string())?;
                seen[2] = true;
            }
            4 => {
                meta.codec = reader.i32()?;
                seen[3] = true;
            }
            5 => {
                meta.num_values = reader.i64()?;
                seen[4] = true;
            }
            6 => meta.total_uncompressed_size = reader.i64()?,
            7 => meta.total_compressed_size = reader.i64()?,
            9 => {
                meta.data_page_offset = reader.i64()?;
                seen[5] = true;
            }
            11 => meta.dictionary_page_offset = Some(reader.i64()?),
            12 => {
                expect(kind, &[thrift::T_STRUCT], "statistics")?;
                meta.statistics = Some(read_statistics(reader)?);
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    if seen.iter().any(|present| !present) {
        return missing("a ColumnMetaData field");
    }
    Ok(meta)
}

fn read_column_chunk(reader: &mut Reader<'_>) -> Result<ColumnChunk> {
    let mut chunk = ColumnChunk::default();
    read_struct(reader, |reader, id, kind| {
        match id {
            1 => chunk.file_path = Some(reader.string()?),
            2 => chunk.file_offset = reader.i64()?,
            3 => {
                expect(kind, &[thrift::T_STRUCT], "meta_data")?;
                chunk.meta = Some(read_column_metadata(reader)?);
            }
            8 => {
                expect(kind, &[thrift::T_STRUCT], "crypto_metadata")?;
                let mut crypto = ColumnCrypto::default();
                read_struct(reader, |reader, id, kind| {
                    match id {
                        // ENCRYPTION_WITH_FOOTER_KEY
                        1 => reader.skip(kind)?,
                        2 => {
                            let mut path = Vec::new();
                            read_struct(reader, |reader, id, kind| {
                                match id {
                                    1 => {
                                        path = read_list(reader, kind, "path_in_schema", |r| {
                                            r.string()
                                        })?
                                    }
                                    2 => crypto.key_metadata = reader.binary()?.to_vec(),
                                    _ => return Ok(false),
                                }
                                Ok(true)
                            })?;
                            crypto.path = Some(path);
                        }
                        _ => return Ok(false),
                    }
                    Ok(true)
                })?;
                chunk.crypto = Some(crypto);
            }
            9 => chunk.encrypted_meta = Some(reader.binary()?.to_vec()),
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    Ok(chunk)
}

fn read_row_group(reader: &mut Reader<'_>) -> Result<RowGroup> {
    let mut group = RowGroup::default();
    let mut seen = [false; 3];
    read_struct(reader, |reader, id, kind| {
        match id {
            1 => {
                group.columns = read_list(reader, kind, "columns", read_column_chunk)?;
                seen[0] = true;
            }
            2 => {
                group.total_byte_size = reader.i64()?;
                seen[1] = true;
            }
            3 => {
                group.num_rows = reader.i64()?;
                seen[2] = true;
            }
            7 => group.ordinal = Some(reader.i16()?),
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    if seen.iter().any(|present| !present) {
        return missing("a RowGroup field");
    }
    Ok(group)
}

fn read_encryption_algorithm(reader: &mut Reader<'_>) -> Result<EncryptionAlgorithm> {
    let mut algorithm = EncryptionAlgorithm::default();
    let mut named = false;
    read_struct(reader, |reader, id, kind| {
        if id != 1 && id != 2 {
            return Ok(false);
        }
        expect(kind, &[thrift::T_STRUCT], "AesGcm")?;
        algorithm.ctr = id == 2;
        named = true;
        read_struct(reader, |reader, id, kind| {
            match id {
                1 => algorithm.aad_prefix = Some(reader.binary()?.to_vec()),
                2 => algorithm.aad_file_unique = reader.binary()?.to_vec(),
                3 => algorithm.supply_aad_prefix = kind == thrift::T_TRUE,
                _ => return Ok(false),
            }
            Ok(true)
        })?;
        Ok(true)
    })?;
    if !named {
        return missing("EncryptionAlgorithm");
    }
    Ok(algorithm)
}

/// Decodes a `FileCryptoMetaData` (the plaintext part of an encrypted footer). Returns the
/// algorithm, the footer's key metadata and the bytes it took.
pub fn read_file_crypto_metadata(data: &[u8]) -> Result<(EncryptionAlgorithm, Vec<u8>, usize)> {
    let mut reader = Reader::new(data);
    let mut algorithm = None;
    let mut key_metadata = Vec::new();
    read_struct(&mut reader, |reader, id, kind| {
        match id {
            1 => {
                expect(kind, &[thrift::T_STRUCT], "encryption_algorithm")?;
                algorithm = Some(read_encryption_algorithm(reader)?);
            }
            2 => key_metadata = reader.binary()?.to_vec(),
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    let Some(algorithm) = algorithm else {
        return missing("FileCryptoMetaData.encryption_algorithm");
    };
    Ok((algorithm, key_metadata, reader.position()))
}

/// Decodes a `ColumnMetaData` from decrypted bytes.
pub fn read_column_metadata_bytes(data: &[u8]) -> Result<ColumnMetaData> {
    read_column_metadata(&mut Reader::new(data))
}

/// Decodes a `FileMetaData` from the footer bytes.
pub fn read_file_metadata(data: &[u8]) -> Result<FileMetaData> {
    let mut reader = Reader::new(data);
    let mut meta = FileMetaData::default();
    let mut seen = [false; 4];
    read_struct(&mut reader, |reader, id, kind| {
        match id {
            1 => {
                meta.version = reader.i32()?;
                seen[0] = true;
            }
            2 => {
                meta.schema = read_list(reader, kind, "schema", read_schema_element)?;
                seen[1] = true;
            }
            3 => {
                meta.num_rows = reader.i64()?;
                seen[2] = true;
            }
            4 => {
                meta.row_groups = read_list(reader, kind, "row_groups", read_row_group)?;
                seen[3] = true;
            }
            5 => meta.key_value = read_list(reader, kind, "key_value_metadata", read_key_value)?,
            6 => meta.created_by = Some(reader.string()?),
            9 => meta.footer_key_metadata = reader.binary()?.to_vec(),
            8 => {
                expect(kind, &[thrift::T_STRUCT], "encryption_algorithm")?;
                meta.encryption = Some(read_encryption_algorithm(reader)?);
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    if seen.iter().any(|present| !present) {
        return missing("a FileMetaData field");
    }
    Ok(meta)
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DataPageHeader {
    pub num_values: i32,
    pub encoding: i32,
    pub definition_level_encoding: i32,
    pub repetition_level_encoding: i32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DictionaryPageHeader {
    pub num_values: i32,
    pub encoding: i32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DataPageHeaderV2 {
    pub num_values: i32,
    pub num_nulls: i32,
    pub num_rows: i32,
    pub encoding: i32,
    pub definition_levels_byte_length: i32,
    pub repetition_levels_byte_length: i32,
    pub is_compressed: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct PageHeader {
    pub kind: i32,
    pub uncompressed_page_size: i32,
    pub compressed_page_size: i32,
    pub data: Option<DataPageHeader>,
    pub dictionary: Option<DictionaryPageHeader>,
    pub data_v2: Option<DataPageHeaderV2>,
}

/// Decodes a `PageHeader` from the start of `data`. Returns the header and the bytes it took.
pub fn read_page_header(data: &[u8]) -> Result<(PageHeader, usize)> {
    let mut reader = Reader::new(data);
    let mut header = PageHeader::default();
    let mut seen = [false; 3];
    read_struct(&mut reader, |reader, id, kind| {
        match id {
            1 => {
                header.kind = reader.i32()?;
                seen[0] = true;
            }
            2 => {
                header.uncompressed_page_size = reader.i32()?;
                seen[1] = true;
            }
            3 => {
                header.compressed_page_size = reader.i32()?;
                seen[2] = true;
            }
            5 => {
                expect(kind, &[thrift::T_STRUCT], "data_page_header")?;
                let mut page = DataPageHeader::default();
                read_struct(reader, |reader, id, _| {
                    match id {
                        1 => page.num_values = reader.i32()?,
                        2 => page.encoding = reader.i32()?,
                        3 => page.definition_level_encoding = reader.i32()?,
                        4 => page.repetition_level_encoding = reader.i32()?,
                        _ => return Ok(false),
                    }
                    Ok(true)
                })?;
                header.data = Some(page);
            }
            7 => {
                expect(kind, &[thrift::T_STRUCT], "dictionary_page_header")?;
                let mut page = DictionaryPageHeader::default();
                read_struct(reader, |reader, id, _| {
                    match id {
                        1 => page.num_values = reader.i32()?,
                        2 => page.encoding = reader.i32()?,
                        _ => return Ok(false),
                    }
                    Ok(true)
                })?;
                header.dictionary = Some(page);
            }
            8 => {
                expect(kind, &[thrift::T_STRUCT], "data_page_header_v2")?;
                let mut page = DataPageHeaderV2 {
                    num_values: 0,
                    num_nulls: 0,
                    num_rows: 0,
                    encoding: 0,
                    definition_levels_byte_length: 0,
                    repetition_levels_byte_length: 0,
                    is_compressed: true,
                };
                read_struct(reader, |reader, id, kind| {
                    match id {
                        1 => page.num_values = reader.i32()?,
                        2 => page.num_nulls = reader.i32()?,
                        3 => page.num_rows = reader.i32()?,
                        4 => page.encoding = reader.i32()?,
                        5 => page.definition_levels_byte_length = reader.i32()?,
                        6 => page.repetition_levels_byte_length = reader.i32()?,
                        7 => page.is_compressed = kind != thrift::T_FALSE,
                        _ => return Ok(false),
                    }
                    Ok(true)
                })?;
                header.data_v2 = Some(page);
            }
            _ => return Ok(false),
        }
        Ok(true)
    })?;
    if seen.iter().any(|present| !present) {
        return missing("a PageHeader field");
    }
    Ok((header, reader.position()))
}

// ---- writing ----------------------------------------------------------------------------

fn write_statistics(writer: &mut Writer, id: i16, statistics: &Statistics) {
    writer.field_struct(id);
    // Fields 1 and 2 are the deprecated signed-order `max` and `min`; only the new-style 5
    // and 6 are written.
    if let Some(count) = statistics.null_count {
        writer.field_i64(3, count);
    }
    if let Some(max) = &statistics.max_value {
        writer.field_binary(5, max);
    }
    if let Some(min) = &statistics.min_value {
        writer.field_binary(6, min);
    }
    writer.end_struct();
}

pub fn write_schema_element(writer: &mut Writer, element: &SchemaElement) {
    writer.begin_struct();
    if let Some(physical) = element.physical {
        writer.field_i32(1, physical);
    }
    if let Some(length) = element.type_length {
        writer.field_i32(2, length);
    }
    if let Some(repetition) = element.repetition {
        writer.field_i32(3, repetition);
    }
    writer.field_binary(4, element.name.as_bytes());
    if let Some(children) = element.num_children {
        writer.field_i32(5, children);
    }
    if let Some(converted) = element.converted {
        writer.field_i32(6, converted);
    }
    if let Some(logical) = &element.logical {
        writer.field_struct(10);
        match logical {
            LogicalType::String => {
                writer.field_struct(1);
                writer.end_struct();
            }
            LogicalType::Timestamp { utc, unit } | LogicalType::Time { utc, unit } => {
                writer.field_struct(if matches!(logical, LogicalType::Time { .. }) {
                    7
                } else {
                    8
                });
                writer.field_bool(1, *utc);
                writer.field_struct(2);
                writer.field_struct(match unit {
                    TimeUnit::Millis => 1,
                    TimeUnit::Micros => 2,
                    TimeUnit::Nanos => 3,
                });
                writer.end_struct();
                writer.end_struct();
                writer.end_struct();
            }
            LogicalType::List => {
                writer.field_struct(3);
                writer.end_struct();
            }
            LogicalType::Map => {
                writer.field_struct(2);
                writer.end_struct();
            }
            // The writer produces only the five above; every other value is for completeness.
            _ => {}
        }
        writer.end_struct();
    }
    writer.end_struct();
}

fn write_column_metadata(writer: &mut Writer, meta: &ColumnMetaData) {
    writer.field_struct(3);
    write_column_metadata_fields(writer, meta);
    writer.end_struct();
}

/// A `ColumnMetaData` as a struct of its own (the plaintext of an encrypted column's metadata).
pub fn write_column_metadata_bytes(meta: &ColumnMetaData) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.begin_struct();
    write_column_metadata_fields(&mut writer, meta);
    writer.end_struct();
    writer.buffer
}

fn write_column_metadata_fields(writer: &mut Writer, meta: &ColumnMetaData) {
    writer.field_i32(1, meta.physical);
    writer.field_list(2, thrift::T_I32, meta.encodings.len());
    for encoding in &meta.encodings {
        writer.element_i32(*encoding);
    }
    writer.field_list(3, thrift::T_BINARY, meta.path.len());
    for part in &meta.path {
        writer.element_binary(part.as_bytes());
    }
    writer.field_i32(4, meta.codec);
    writer.field_i64(5, meta.num_values);
    writer.field_i64(6, meta.total_uncompressed_size);
    writer.field_i64(7, meta.total_compressed_size);
    writer.field_i64(9, meta.data_page_offset);
    if let Some(offset) = meta.dictionary_page_offset {
        writer.field_i64(11, offset);
    }
    if let Some(statistics) = &meta.statistics {
        write_statistics(writer, 12, statistics);
    }
}

fn write_encryption_algorithm(writer: &mut Writer, id: i16, algorithm: &EncryptionAlgorithm) {
    writer.field_struct(id);
    writer.field_struct(if algorithm.ctr { 2 } else { 1 });
    if let Some(prefix) = &algorithm.aad_prefix {
        writer.field_binary(1, prefix);
    }
    writer.field_binary(2, &algorithm.aad_file_unique);
    if algorithm.supply_aad_prefix {
        writer.field_bool(3, true);
    }
    writer.end_struct();
    writer.end_struct();
}

/// Encodes a `FileCryptoMetaData`, the plaintext part of an encrypted footer.
pub fn write_file_crypto_metadata(algorithm: &EncryptionAlgorithm, key_metadata: &[u8]) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.begin_struct();
    // The algorithm is field 1 of this struct, written as a nested struct field.
    write_encryption_algorithm(&mut writer, 1, algorithm);
    if !key_metadata.is_empty() {
        writer.field_binary(2, key_metadata);
    }
    writer.end_struct();
    writer.buffer
}

/// Encodes a `FileMetaData` with the fields the writer produces, and a `TypeDefinedOrder`
/// column order for each leaf column.
pub fn write_file_metadata(meta: &FileMetaData, leaf_columns: usize) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.begin_struct();
    writer.field_i32(1, meta.version);
    writer.field_list(2, thrift::T_STRUCT, meta.schema.len());
    for element in &meta.schema {
        write_schema_element(&mut writer, element);
    }
    writer.field_i64(3, meta.num_rows);
    writer.field_list(4, thrift::T_STRUCT, meta.row_groups.len());
    for group in &meta.row_groups {
        writer.begin_struct();
        writer.field_list(1, thrift::T_STRUCT, group.columns.len());
        for chunk in &group.columns {
            writer.begin_struct();
            writer.field_i64(2, chunk.file_offset);
            if let Some(chunk_meta) = &chunk.meta {
                write_column_metadata(&mut writer, chunk_meta);
            }
            if let Some(crypto) = &chunk.crypto {
                writer.field_struct(8);
                match &crypto.path {
                    None => {
                        writer.field_struct(1);
                        writer.end_struct();
                    }
                    Some(path) => {
                        writer.field_struct(2);
                        writer.field_list(1, thrift::T_BINARY, path.len());
                        for part in path {
                            writer.element_binary(part.as_bytes());
                        }
                        if !crypto.key_metadata.is_empty() {
                            writer.field_binary(2, &crypto.key_metadata);
                        }
                        writer.end_struct();
                    }
                }
                writer.end_struct();
            }
            if let Some(sealed) = &chunk.encrypted_meta {
                writer.field_binary(9, sealed);
            }
            writer.end_struct();
        }
        writer.field_i64(2, group.total_byte_size);
        writer.field_i64(3, group.num_rows);
        if let Some(ordinal) = group.ordinal {
            writer.field_i16(7, ordinal);
        }
        writer.end_struct();
    }
    if !meta.key_value.is_empty() {
        writer.field_list(5, thrift::T_STRUCT, meta.key_value.len());
        for (key, value) in &meta.key_value {
            writer.begin_struct();
            writer.field_binary(1, key.as_bytes());
            writer.field_binary(2, value.as_bytes());
            writer.end_struct();
        }
    }
    if let Some(created_by) = &meta.created_by {
        writer.field_binary(6, created_by.as_bytes());
    }
    writer.field_list(7, thrift::T_STRUCT, leaf_columns);
    for _ in 0..leaf_columns {
        // ColumnOrder union: field 1, TypeDefinedOrder, an empty struct.
        writer.begin_struct();
        writer.field_struct(1);
        writer.end_struct();
        writer.end_struct();
    }
    if let Some(algorithm) = &meta.encryption {
        write_encryption_algorithm(&mut writer, 8, algorithm);
        if !meta.footer_key_metadata.is_empty() {
            writer.field_binary(9, &meta.footer_key_metadata);
        }
    }
    writer.end_struct();
    writer.buffer
}

/// Encodes a data page header (version 1).
pub fn write_data_page_header(
    uncompressed: usize,
    compressed: usize,
    num_values: usize,
    encoding: i32,
) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.begin_struct();
    writer.field_i32(1, DATA_PAGE);
    writer.field_i32(2, uncompressed as i32);
    writer.field_i32(3, compressed as i32);
    writer.field_struct(5);
    writer.field_i32(1, num_values as i32);
    writer.field_i32(2, encoding);
    writer.field_i32(3, RLE);
    writer.field_i32(4, RLE);
    writer.end_struct();
    writer.end_struct();
    writer.buffer
}

/// Encodes a dictionary page header.
pub fn write_dictionary_page_header(
    uncompressed: usize,
    compressed: usize,
    num_values: usize,
) -> Vec<u8> {
    let mut writer = Writer::new();
    writer.begin_struct();
    writer.field_i32(1, DICTIONARY_PAGE);
    writer.field_i32(2, uncompressed as i32);
    writer.field_i32(3, compressed as i32);
    writer.field_struct(7);
    writer.field_i32(1, num_values as i32);
    writer.field_i32(2, PLAIN);
    writer.end_struct();
    writer.end_struct();
    writer.buffer
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_footer_the_writer_makes_is_read_back() {
        let meta = FileMetaData {
            version: 1,
            schema: vec![
                SchemaElement {
                    name: "schema".into(),
                    num_children: Some(1),
                    ..SchemaElement::default()
                },
                SchemaElement {
                    physical: Some(INT64),
                    repetition: Some(OPTIONAL),
                    name: "t".into(),
                    converted: Some(CONVERTED_TIMESTAMP_MICROS),
                    logical: Some(LogicalType::Timestamp {
                        utc: true,
                        unit: TimeUnit::Micros,
                    }),
                    ..SchemaElement::default()
                },
            ],
            num_rows: 3,
            row_groups: vec![RowGroup {
                columns: vec![ColumnChunk {
                    file_offset: 4,
                    meta: Some(ColumnMetaData {
                        physical: INT64,
                        encodings: vec![PLAIN, RLE],
                        path: vec!["t".into()],
                        codec: SNAPPY,
                        num_values: 3,
                        total_uncompressed_size: 40,
                        total_compressed_size: 30,
                        data_page_offset: 4,
                        dictionary_page_offset: None,
                        statistics: Some(Statistics {
                            null_count: Some(1),
                            min_value: Some(vec![1]),
                            max_value: Some(vec![2, 3]),
                        }),
                    }),
                    ..ColumnChunk::default()
                }],
                total_byte_size: 40,
                num_rows: 3,
                ordinal: None,
            }],
            key_value: vec![("pandas".into(), "{\"columns\": []}".into())],
            created_by: Some("guion".into()),
            ..FileMetaData::default()
        };
        let bytes = write_file_metadata(&meta, 1);
        let read = read_file_metadata(&bytes).unwrap();
        assert_eq!(read.version, 1);
        assert_eq!(read.num_rows, 3);
        assert_eq!(read.schema, meta.schema);
        assert_eq!(read.row_groups, meta.row_groups);
        assert_eq!(read.created_by.as_deref(), Some("guion"));
        assert_eq!(read.key_value, meta.key_value);
    }

    #[test]
    fn page_headers_round_trip() {
        let bytes = write_data_page_header(100, 60, 10, PLAIN);
        let (header, used) = read_page_header(&bytes).unwrap();
        assert_eq!(used, bytes.len());
        assert_eq!(header.kind, DATA_PAGE);
        assert_eq!(header.uncompressed_page_size, 100);
        assert_eq!(header.compressed_page_size, 60);
        assert_eq!(header.data.unwrap().num_values, 10);
        let bytes = write_dictionary_page_header(8, 8, 2);
        let (header, _) = read_page_header(&bytes).unwrap();
        assert_eq!(header.dictionary.unwrap().num_values, 2);
    }
}
