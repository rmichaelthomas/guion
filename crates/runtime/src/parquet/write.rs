//! Writing columns as a Parquet file, in the shape pyarrow writes by default: every column
//! optional with definition levels, data page v1 of about 1 MiB, dictionary-encoded text with a
//! plain fallback, per-chunk statistics and a codec for the pages.

use super::encoding::{self as enc};
use super::metadata::{self as md, LogicalType, SchemaElement, TimeUnit};
use super::{ColumnView as Column, Failure, Kind, Meter};
use guion_vm_core::compress::{gzip_compress, zstd_compress};
use guion_vm_core::{lz4, snappy};
use std::io::Write;
use std::path::Path;

/// The most rows in one row group (pyarrow's default).
pub const ROW_GROUP_ROWS: usize = 1_048_576;
/// The size a data page is cut at, and the dictionary size past which text falls back to PLAIN.
const PAGE_BYTES: usize = 1 << 20;
const DICTIONARY_LIMIT_BYTES: usize = 1 << 20;

/// The Brotli quality and window of pages written with the `"brotli"` codec: quality 4 with the
/// 4 MiB window. (pyarrow's own default is quality 8; quality 4 writes several times faster for a
/// page of a few percent more bytes, and every Brotli reader reads either.)
const BROTLI_QUALITY: u32 = 4;
const BROTLI_WINDOW_LOG: u32 = 22;

pub fn codec_code(name: &str) -> Result<i32, Failure> {
    Ok(match name {
        "none" => md::UNCOMPRESSED,
        "snappy" => md::SNAPPY,
        "gzip" => md::GZIP,
        "zstd" => md::ZSTD,
        "lz4_raw" => md::LZ4_RAW,
        "brotli" => md::BROTLI,
        other => {
            return Err(Failure::Code(
                "E_PARQUET_ARGUMENT",
                format!(
                    "unknown codec `{other}`: use \"none\", \"snappy\", \"gzip\", \"zstd\", \"brotli\" or \"lz4_raw\""
                ),
            ))
        }
    })
}

fn compress(codec: i32, data: &[u8]) -> Vec<u8> {
    match codec {
        md::SNAPPY => snappy::compress(data),
        md::GZIP => gzip_compress(data),
        md::ZSTD => zstd_compress(data),
        md::LZ4_RAW => lz4::compress(data),
        md::BROTLI => guion_vm_core::brotli::compress(data, BROTLI_QUALITY, BROTLI_WINDOW_LOG),
        _ => data.to_vec(),
    }
}

fn shape(message: impl Into<String>) -> Failure {
    Failure::Code("E_PARQUET_SHAPE", message.into())
}

/// Checks that the columns are of one length and that each holds exactly what its kind needs.
fn validate(columns: &[Column<'_>]) -> Result<usize, Failure> {
    // pyarrow writes a table with no column as a file with no column and no rows; so does this.
    let Some(first) = columns.first() else {
        return Ok(0);
    };
    let rows = first.valid.len();
    let mut seen = std::collections::HashSet::new();
    for column in columns {
        if !seen.insert(column.name) {
            return Err(shape(format!("two columns are named `{}`", column.name)));
        }
        if column.valid.len() != rows {
            return Err(shape(format!(
                "column `{}` has {} rows and column `{}` has {rows}",
                column.name,
                column.valid.len(),
                first.name
            )));
        }
        let held = match column.kind {
            Kind::I64 | Kind::Timestamp => column.ints.len(),
            Kind::F64 => column.floats.len(),
            Kind::Bool => column.flags.len(),
            Kind::Text => column.codes.len(),
        };
        if held != rows {
            return Err(shape(format!(
                "column `{}` of kind {} holds {held} values for {rows} rows",
                column.name,
                column.kind.name()
            )));
        }
        if column.kind == Kind::Text {
            for (row, code) in column.codes.iter().enumerate() {
                if column.valid[row] && (*code < 0 || *code as usize >= column.dictionary.len()) {
                    return Err(shape(format!(
                        "column `{}` row {row} has code {code} and the dictionary has {} entries",
                        column.name,
                        column.dictionary.len()
                    )));
                }
            }
        }
    }
    Ok(rows)
}

fn schema_element(column: &Column<'_>) -> SchemaElement {
    let mut element = SchemaElement {
        repetition: Some(md::OPTIONAL),
        name: column.name.to_owned(),
        ..SchemaElement::default()
    };
    match column.kind {
        Kind::I64 => element.physical = Some(md::INT64),
        Kind::F64 => element.physical = Some(md::DOUBLE),
        Kind::Bool => element.physical = Some(md::BOOLEAN),
        Kind::Text => {
            element.physical = Some(md::BYTE_ARRAY);
            element.converted = Some(md::CONVERTED_UTF8);
            element.logical = Some(LogicalType::String);
        }
        Kind::Timestamp => {
            element.physical = Some(md::INT64);
            element.converted = Some(md::CONVERTED_TIMESTAMP_MICROS);
            element.logical = Some(LogicalType::Timestamp {
                utc: true,
                unit: TimeUnit::Micros,
            });
        }
    }
    element
}

/// The writer's output so far, with the position within the file.
struct Output<W: Write> {
    inner: W,
    position: u64,
}

impl<W: Write> Output<W> {
    fn put(&mut self, bytes: &[u8]) -> Result<(), Failure> {
        self.inner
            .write_all(bytes)
            .map_err(|error| Failure::Io(error, "write"))?;
        self.position += bytes.len() as u64;
        Ok(())
    }
}

struct Page {
    header: Vec<u8>,
    body: Vec<u8>,
}

fn data_page(codec: i32, levels: &[u8], values: &[u8], rows: usize, encoding: i32) -> Page {
    let mut raw = Vec::with_capacity(4 + levels.len() + values.len());
    raw.extend_from_slice(&(levels.len() as u32).to_le_bytes());
    raw.extend_from_slice(levels);
    raw.extend_from_slice(values);
    let body = compress(codec, &raw);
    Page {
        header: md::write_data_page_header(raw.len(), body.len(), rows, encoding),
        body,
    }
}

fn plain_text_values(strings: impl Iterator<Item = impl AsRef<[u8]>>, out: &mut Vec<u8>) {
    for value in strings {
        let value = value.as_ref();
        out.extend_from_slice(&(value.len() as u32).to_le_bytes());
        out.extend_from_slice(value);
    }
}

#[derive(Default)]
struct Extremes {
    min: Option<Vec<u8>>,
    max: Option<Vec<u8>>,
}

struct Chunk {
    pages: Vec<Page>,
    dictionary: Option<Page>,
    encodings: Vec<i32>,
    null_count: i64,
    extremes: Extremes,
}

fn definition_levels(valid: &[bool]) -> Vec<u8> {
    let levels: Vec<u32> = valid.iter().map(|present| u32::from(*present)).collect();
    enc::rle_hybrid_encode(&levels, 1)
}

/// Rows per data page for a column whose present values are `width` bytes each.
fn page_rows(width: usize) -> usize {
    (PAGE_BYTES / width.max(1)).max(1)
}

fn build_chunk(column: &Column<'_>, lo: usize, hi: usize, codec: i32) -> Chunk {
    let valid = &column.valid[lo..hi];
    let null_count = valid.iter().filter(|present| !**present).count() as i64;
    let mut chunk = Chunk {
        pages: Vec::new(),
        dictionary: None,
        encodings: Vec::new(),
        null_count,
        extremes: Extremes::default(),
    };
    match column.kind {
        Kind::I64 | Kind::Timestamp => {
            let values = &column.ints[lo..hi];
            chunk.encodings = vec![md::PLAIN, md::RLE];
            let mut min: Option<i64> = None;
            let mut max: Option<i64> = None;
            for (value, present) in values.iter().zip(valid) {
                if *present {
                    min = Some(min.map_or(*value, |current| current.min(*value)));
                    max = Some(max.map_or(*value, |current| current.max(*value)));
                }
            }
            if let (Some(min), Some(max)) = (min, max) {
                chunk.extremes = Extremes {
                    min: Some(min.to_le_bytes().to_vec()),
                    max: Some(max.to_le_bytes().to_vec()),
                };
            }
            fixed_pages(&mut chunk, valid, codec, 8, |range, out| {
                for index in range {
                    if valid[index] {
                        out.extend_from_slice(&values[index].to_le_bytes());
                    }
                }
            });
        }
        Kind::F64 => {
            let values = &column.floats[lo..hi];
            chunk.encodings = vec![md::PLAIN, md::RLE];
            let mut min: Option<f64> = None;
            let mut max: Option<f64> = None;
            for (value, present) in values.iter().zip(valid) {
                if *present && !value.is_nan() {
                    min = Some(min.map_or(*value, |current| current.min(*value)));
                    max = Some(max.map_or(*value, |current| current.max(*value)));
                }
            }
            if let (Some(mut min), Some(mut max)) = (min, max) {
                // A zero in the bounds is written so that -0.0 and 0.0 both fall inside them.
                if min == 0.0 {
                    min = -0.0;
                }
                if max == 0.0 {
                    max = 0.0;
                }
                chunk.extremes = Extremes {
                    min: Some(min.to_le_bytes().to_vec()),
                    max: Some(max.to_le_bytes().to_vec()),
                };
            }
            fixed_pages(&mut chunk, valid, codec, 8, |range, out| {
                for index in range {
                    if valid[index] {
                        out.extend_from_slice(&values[index].to_le_bytes());
                    }
                }
            });
        }
        Kind::Bool => {
            let values = &column.flags[lo..hi];
            chunk.encodings = vec![md::PLAIN, md::RLE];
            let present: Vec<bool> = values
                .iter()
                .zip(valid)
                .filter(|(_, present)| **present)
                .map(|(value, _)| *value)
                .collect();
            if !present.is_empty() {
                let any_false = present.iter().any(|value| !*value);
                let any_true = present.iter().any(|value| *value);
                chunk.extremes = Extremes {
                    min: Some(vec![u8::from(!any_false)]),
                    max: Some(vec![u8::from(any_true)]),
                };
            }
            // Eight rows per byte of values, so a page is cut on a multiple of eight rows.
            let rows_per_page = PAGE_BYTES * 8;
            let mut start = 0usize;
            while start < valid.len() || (start == 0 && valid.is_empty()) {
                let end = (start + rows_per_page).min(valid.len());
                let mut bytes = vec![0u8; 0];
                let mut count = 0usize;
                for index in start..end {
                    if valid[index] {
                        if count.is_multiple_of(8) {
                            bytes.push(0);
                        }
                        if values[index] {
                            *bytes.last_mut().expect("a byte was pushed") |= 1 << (count % 8);
                        }
                        count += 1;
                    }
                }
                let levels = definition_levels(&valid[start..end]);
                chunk
                    .pages
                    .push(data_page(codec, &levels, &bytes, end - start, md::PLAIN));
                start = end;
                if valid.is_empty() {
                    break;
                }
            }
        }
        Kind::Text => {
            let codes = &column.codes[lo..hi];
            // The chunk's dictionary: global codes in order of first appearance.
            let mut local: Vec<i32> = vec![-1; column.dictionary.len()];
            let mut order: Vec<usize> = Vec::new();
            let mut dictionary_bytes = 0usize;
            for (code, present) in codes.iter().zip(valid) {
                if *present {
                    let global = *code as usize;
                    if local[global] < 0 {
                        local[global] = order.len() as i32;
                        order.push(global);
                        dictionary_bytes += 4 + column.dictionary[global].len();
                    }
                }
            }
            // Min and max over the entries in use, by unsigned bytes as Parquet orders them.
            if !order.is_empty() {
                let mut min: &str = column.dictionary[order[0]];
                let mut max = min;
                for &global in &order {
                    let text: &str = column.dictionary[global];
                    if text.as_bytes() < min.as_bytes() {
                        min = text;
                    }
                    if text.as_bytes() > max.as_bytes() {
                        max = text;
                    }
                }
                chunk.extremes = Extremes {
                    min: Some(min.as_bytes().to_vec()),
                    max: Some(max.as_bytes().to_vec()),
                };
            }
            if dictionary_bytes <= DICTIONARY_LIMIT_BYTES && !order.is_empty() {
                chunk.encodings = vec![md::PLAIN, md::RLE, md::RLE_DICTIONARY];
                let mut dictionary = Vec::with_capacity(dictionary_bytes);
                plain_text_values(
                    order
                        .iter()
                        .map(|global| column.dictionary[*global].as_bytes()),
                    &mut dictionary,
                );
                let body = compress(codec, &dictionary);
                chunk.dictionary = Some(Page {
                    header: md::write_dictionary_page_header(
                        dictionary.len(),
                        body.len(),
                        order.len(),
                    ),
                    body,
                });
                let width = enc::bit_width((order.len() as u32).saturating_sub(1)).max(1);
                let rows_per_page = (PAGE_BYTES * 8 / width as usize).max(8);
                let mut start = 0usize;
                loop {
                    let end = (start + rows_per_page).min(valid.len());
                    let indices: Vec<u32> = (start..end)
                        .filter(|index| valid[*index])
                        .map(|index| local[codes[index] as usize] as u32)
                        .collect();
                    let mut values = vec![width as u8];
                    values.extend_from_slice(&enc::rle_hybrid_encode(&indices, width));
                    let levels = definition_levels(&valid[start..end]);
                    chunk.pages.push(data_page(
                        codec,
                        &levels,
                        &values,
                        end - start,
                        md::RLE_DICTIONARY,
                    ));
                    start = end;
                    if start >= valid.len() {
                        break;
                    }
                }
            } else {
                chunk.encodings = vec![md::PLAIN, md::RLE];
                let mut start = 0usize;
                loop {
                    let mut end = start;
                    let mut bytes = 0usize;
                    while end < valid.len() && bytes < PAGE_BYTES {
                        if valid[end] {
                            bytes += 4 + column.dictionary[codes[end] as usize].len();
                        }
                        end += 1;
                    }
                    let mut values = Vec::with_capacity(bytes);
                    plain_text_values(
                        (start..end)
                            .filter(|index| valid[*index])
                            .map(|index| column.dictionary[codes[index] as usize].as_bytes()),
                        &mut values,
                    );
                    let levels = definition_levels(&valid[start..end]);
                    chunk
                        .pages
                        .push(data_page(codec, &levels, &values, end - start, md::PLAIN));
                    start = end;
                    if start >= valid.len() {
                        break;
                    }
                }
            }
        }
    }
    chunk
}

/// Cuts a fixed-width column into pages of about 1 MiB and appends them to the chunk.
fn fixed_pages(
    chunk: &mut Chunk,
    valid: &[bool],
    codec: i32,
    width: usize,
    mut values: impl FnMut(std::ops::Range<usize>, &mut Vec<u8>),
) {
    let rows_per_page = page_rows(width);
    let mut start = 0usize;
    loop {
        let end = (start + rows_per_page).min(valid.len());
        let mut bytes = Vec::with_capacity((end - start) * width);
        values(start..end, &mut bytes);
        let levels = definition_levels(&valid[start..end]);
        chunk
            .pages
            .push(data_page(codec, &levels, &bytes, end - start, md::PLAIN));
        start = end;
        if start >= valid.len() {
            break;
        }
    }
}

/// Writes `columns` to `destination` through a sibling temporary file that is renamed into
/// place on success; a failed write leaves nothing behind. Returns the number of rows.
pub fn write_columns(
    destination: &Path,
    columns: &[Column<'_>],
    codec_name: &str,
    created_by: &str,
    meter: &mut Meter<'_>,
) -> Result<usize, Failure> {
    let codec = codec_code(codec_name)?;
    let rows = validate(columns)?;
    let part = crate::compress::PartFile::new(destination);
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(part.path())
        .map_err(|error| Failure::Io(error, "create"))?;
    let mut output = Output {
        inner: std::io::BufWriter::with_capacity(1 << 16, file),
        position: 0,
    };
    output.put(b"PAR1")?;
    let mut row_groups = Vec::new();
    let mut lo = 0usize;
    while lo < rows {
        let hi = (lo + ROW_GROUP_ROWS).min(rows);
        let mut group = md::RowGroup {
            num_rows: (hi - lo) as i64,
            ..md::RowGroup::default()
        };
        for column in columns {
            meter.check_cancelled()?;
            let transient = (hi - lo).saturating_mul(24).saturating_add(PAGE_BYTES);
            meter.take(transient)?;
            let chunk = build_chunk(column, lo, hi, codec);
            let written = write_chunk(&mut output, column, chunk, codec, hi - lo);
            meter.give(transient);
            let chunk_meta = written?;
            group.total_byte_size += chunk_meta.total_uncompressed_size;
            group.columns.push(md::ColumnChunk {
                file_offset: chunk_meta
                    .dictionary_page_offset
                    .unwrap_or(chunk_meta.data_page_offset),
                meta: Some(chunk_meta),
                ..md::ColumnChunk::default()
            });
        }
        row_groups.push(group);
        lo = hi;
    }
    let mut schema = vec![SchemaElement {
        name: "schema".into(),
        num_children: Some(columns.len() as i32),
        ..SchemaElement::default()
    }];
    schema.extend(columns.iter().map(schema_element));
    let meta = md::FileMetaData {
        version: 1,
        schema,
        num_rows: rows as i64,
        row_groups,
        created_by: Some(created_by.to_owned()),
        encrypted: false,
    };
    let footer = md::write_file_metadata(&meta, columns.len());
    output.put(&footer)?;
    output.put(&(footer.len() as u32).to_le_bytes())?;
    output.put(b"PAR1")?;
    output
        .inner
        .flush()
        .map_err(|error| Failure::Io(error, "write"))?;
    drop(output);
    part.commit().map_err(|error| Failure::Io(error, "write"))?;
    Ok(rows)
}

fn write_chunk<W: Write>(
    output: &mut Output<W>,
    column: &Column<'_>,
    chunk: Chunk,
    codec: i32,
    rows: usize,
) -> Result<md::ColumnMetaData, Failure> {
    let start = output.position;
    let mut uncompressed = 0i64;
    let mut dictionary_offset = None;
    if let Some(page) = &chunk.dictionary {
        dictionary_offset = Some(output.position as i64);
        output.put(&page.header)?;
        output.put(&page.body)?;
        uncompressed += (page.header.len() + dictionary_uncompressed(page)) as i64;
    }
    let data_offset = output.position as i64;
    for page in &chunk.pages {
        output.put(&page.header)?;
        output.put(&page.body)?;
        uncompressed += (page.header.len() + page_uncompressed(page)) as i64;
    }
    let compressed = (output.position - start) as i64;
    let statistics = md::Statistics {
        null_count: Some(chunk.null_count),
        min_value: chunk.extremes.min,
        max_value: chunk.extremes.max,
    };
    let physical = match column.kind {
        Kind::I64 | Kind::Timestamp => md::INT64,
        Kind::F64 => md::DOUBLE,
        Kind::Bool => md::BOOLEAN,
        Kind::Text => md::BYTE_ARRAY,
    };
    Ok(md::ColumnMetaData {
        physical,
        encodings: chunk.encodings,
        path: vec![column.name.to_owned()],
        codec,
        num_values: rows as i64,
        total_uncompressed_size: uncompressed,
        total_compressed_size: compressed,
        data_page_offset: data_offset,
        dictionary_page_offset: dictionary_offset,
        statistics: Some(statistics),
    })
}

/// The uncompressed size a page header records.
fn page_uncompressed(page: &Page) -> usize {
    md::read_page_header(&page.header)
        .map(|(header, _)| header.uncompressed_page_size as usize)
        .unwrap_or(0)
}

fn dictionary_uncompressed(page: &Page) -> usize {
    page_uncompressed(page)
}
