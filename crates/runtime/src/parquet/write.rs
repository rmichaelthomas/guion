//! Writing columns as a Parquet file, in the shape pyarrow writes by default: every column
//! optional with definition levels, data page v1 of about 1 MiB, dictionary-encoded text with a
//! plain fallback, per-chunk statistics and a codec for the pages. Lists, structs and maps are
//! written as the Parquet `LIST`, group and `MAP` types with repetition and definition levels, and
//! a file can be encrypted with Parquet Modular Encryption.

use super::crypto::{self, FileCrypto, Module};
use super::encoding::{self as enc};
use super::metadata::{self as md, LogicalType, SchemaElement, TimeUnit};
use super::{ColumnView as Column, Failure, Keys, Kind, Meter};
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

/// What the `codec` text of a write asks for: the codec, `;level=N` (gzip 0 to 9, zstd 1 to 19,
/// brotli 0 to 11) and `;row_group_rows=N` (rows in a row group, 1 to 1,073,741,824), as in
/// `"zstd;level=9;row_group_rows=100000"`. A codec alone is what it always was.
pub struct Settings {
    /// The codec code with the level packed above its low byte (see `packed_level`).
    pub codec: i32,
    pub row_group_rows: usize,
}

const LEVEL_SHIFT: u32 = 8;
/// A level is stored plus this, so the packed value is never zero for an explicit level.
const LEVEL_BIAS: i32 = 64;

fn codec_base(codec: i32) -> i32 {
    codec & 0xff
}

fn packed_level(codec: i32) -> Option<i32> {
    let high = codec >> LEVEL_SHIFT;
    (high != 0).then_some(high - LEVEL_BIAS)
}

pub fn settings(text: &str) -> Result<Settings, Failure> {
    let mut parts = text.split(';');
    let name = parts.next().unwrap_or("");
    let base = codec_code(name)?;
    let mut level: Option<i32> = None;
    let mut row_group_rows = ROW_GROUP_ROWS;
    for part in parts {
        let Some((key, value)) = part.split_once('=') else {
            return Err(Failure::Code(
                "E_PARQUET_ARGUMENT",
                format!("codec option `{part}` is not `name=value`"),
            ));
        };
        let number: i64 = value.trim().parse().map_err(|_| {
            Failure::Code(
                "E_PARQUET_ARGUMENT",
                format!("codec option `{key}` is not a whole number"),
            )
        })?;
        match key.trim() {
            "level" => {
                let (low, high) = match base {
                    md::GZIP => (0, 9),
                    md::ZSTD => (
                        guion_vm_core::zstd::MIN_LEVEL as i64,
                        guion_vm_core::zstd::MAX_LEVEL as i64,
                    ),
                    md::BROTLI => (0, 11),
                    _ => {
                        return Err(Failure::Code(
                            "E_PARQUET_ARGUMENT",
                            format!("the codec `{name}` has no compression level"),
                        ))
                    }
                };
                if number < low || number > high {
                    return Err(Failure::Code(
                        "E_PARQUET_ARGUMENT",
                        format!("the level of `{name}` is {low} to {high}, not {number}"),
                    ));
                }
                level = Some(number as i32);
            }
            "row_group_rows" => {
                if !(1..=1_073_741_824).contains(&number) {
                    return Err(Failure::Code(
                        "E_PARQUET_ARGUMENT",
                        format!("row_group_rows is 1 to 1073741824, not {number}"),
                    ));
                }
                row_group_rows = number as usize;
            }
            other => {
                return Err(Failure::Code(
                    "E_PARQUET_ARGUMENT",
                    format!("unknown codec option `{other}`: use `level` or `row_group_rows`"),
                ))
            }
        }
    }
    let codec = match level {
        Some(level) => base | ((level + LEVEL_BIAS) << LEVEL_SHIFT),
        None => base,
    };
    Ok(Settings {
        codec,
        row_group_rows,
    })
}

fn compress(codec: i32, data: &[u8]) -> Vec<u8> {
    let level = packed_level(codec);
    match codec_base(codec) {
        md::SNAPPY => snappy::compress(data),
        md::GZIP => match level {
            Some(level) => guion_vm_core::deflate::gzip_compress(data, level as u32),
            None => gzip_compress(data),
        },
        md::ZSTD => match level {
            Some(level) => guion_vm_core::zstd::compress(data, level),
            None => zstd_compress(data),
        },
        md::LZ4_RAW => lz4::compress(data),
        md::BROTLI => guion_vm_core::brotli::compress(
            data,
            level.map_or(BROTLI_QUALITY, |level| level as u32),
            BROTLI_WINDOW_LOG,
        ),
        _ => data.to_vec(),
    }
}

fn shape(message: impl Into<String>) -> Failure {
    Failure::Code("E_PARQUET_SHAPE", message.into())
}

/// How a file is encrypted when it is written: the keys, and how the file is laid out.
#[derive(Clone, Debug, Default)]
pub struct Encryption {
    /// `AES_GCM_CTR_V1` (pages in CTR mode) rather than `AES_GCM_V1`.
    pub ctr: bool,
    /// A plaintext footer, signed with the footer key, rather than an encrypted one.
    pub plaintext_footer: bool,
    /// Whether the AAD prefix is stored in the file (a reader then needs no copy of it).
    pub store_aad_prefix: bool,
    pub footer_key: Vec<u8>,
    pub footer_key_metadata: Vec<u8>,
    /// Columns that get a key of their own: the path (`a` or `a.b`), the key, its metadata.
    pub columns: Vec<(String, Vec<u8>, Vec<u8>)>,
    pub aad_prefix: Vec<u8>,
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
        validate_column(column, column.name)?;
    }
    Ok(rows)
}

/// Whether a text column is given as offsets and bytes, with no codes and no dictionary.
fn packed_text(column: &Column<'_>) -> bool {
    column.kind == Kind::Text && column.codes.is_empty() && !column.offsets.is_empty()
}

fn validate_column(column: &Column<'_>, path: &str) -> Result<(), Failure> {
    let rows = column.valid.len();
    let held = match column.kind {
        Kind::I64 | Kind::Timestamp => column.ints.len(),
        Kind::F64 => column.floats.len(),
        Kind::Bool => column.flags.len(),
        Kind::Text if !packed_text(column) => column.codes.len(),
        Kind::Text | Kind::Bytes | Kind::List | Kind::Map => {
            column.offsets.len().saturating_sub(1)
        }
        Kind::Struct => rows,
    };
    if held != rows {
        return Err(shape(format!(
            "column `{path}` of kind {} holds {held} values for {rows} rows",
            column.kind.name()
        )));
    }
    match column.kind {
        Kind::Text if packed_text(column) => {
            offsets_ok(column, path)?;
            let text = std::str::from_utf8(column.data).ok();
            let whole = text.is_some_and(|text| {
                text.len() as i64 == *column.offsets.last().unwrap_or(&0)
                    && column
                        .offsets
                        .iter()
                        .all(|offset| text.is_char_boundary(*offset as usize))
            });
            if !whole {
                return Err(shape(format!(
                    "column `{path}` has offsets and bytes that do not hold its texts"
                )));
            }
        }
        Kind::Text => {
            for (row, code) in column.codes.iter().enumerate() {
                if column.valid[row] && (*code < 0 || *code as usize >= column.dictionary.len()) {
                    return Err(shape(format!(
                        "column `{path}` row {row} has code {code} and the dictionary has {} entries",
                        column.dictionary.len()
                    )));
                }
            }
        }
        Kind::Bytes | Kind::List | Kind::Map => {
            offsets_ok(column, path)?;
            let last = *column.offsets.last().unwrap_or(&0) as usize;
            let (what, expected) = match column.kind {
                Kind::Bytes => ("bytes", column.data.len()),
                _ => ("entries", last),
            };
            if column.kind == Kind::Bytes && last != expected {
                return Err(shape(format!(
                    "column `{path}` has offsets that end at {last} and {expected} {what}"
                )));
            }
            let wanted = match column.kind {
                Kind::List => 1,
                Kind::Map => 2,
                _ => 0,
            };
            if column.children.len() != wanted {
                return Err(shape(format!(
                    "column `{path}` of kind {} has {} child columns, expected {wanted}",
                    column.kind.name(),
                    column.children.len()
                )));
            }
            for child in &column.children {
                if child.valid.len() != last {
                    return Err(shape(format!(
                        "column `{path}` has offsets that end at {last} and a child of {} rows",
                        child.valid.len()
                    )));
                }
                validate_column(child, &format!("{path}.{}", child.name))?;
            }
            if column.kind == Kind::Map && column.children[0].valid.iter().any(|ok| !*ok) {
                return Err(shape(format!("column `{path}` has a missing map key")));
            }
        }
        Kind::Struct => {
            if column.children.is_empty() {
                return Err(shape(format!("column `{path}` is a struct with no fields")));
            }
            let mut names = std::collections::HashSet::new();
            for child in &column.children {
                if !names.insert(child.name) {
                    return Err(shape(format!(
                        "column `{path}` has two fields named `{}`",
                        child.name
                    )));
                }
                if child.valid.len() != rows {
                    return Err(shape(format!(
                        "column `{path}` has {rows} rows and its field `{}` has {}",
                        child.name,
                        child.valid.len()
                    )));
                }
                validate_column(child, &format!("{path}.{}", child.name))?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn offsets_ok(column: &Column<'_>, path: &str) -> Result<(), Failure> {
    let offsets = column.offsets;
    if offsets.first() != Some(&0) {
        return Err(shape(format!(
            "column `{path}` has offsets that do not start at 0"
        )));
    }
    if offsets.windows(2).any(|pair| pair[1] < pair[0]) {
        return Err(shape(format!("column `{path}` has offsets that go down")));
    }
    Ok(())
}

// ---- schema and the leaves ---------------------------------------------------------------

/// One stored column: where it is in the schema and how deep its levels go.
struct LeafInfo {
    path: Vec<String>,
    max_def: u32,
    max_rep: u32,
}

/// A node of the column tree with the schema levels it sits at, and the leaves under it.
struct Plan<'v, 'a> {
    view: &'v Column<'a>,
    children: Vec<Plan<'v, 'a>>,
    leaf_start: usize,
    leaf_count: usize,
    /// The definition level of the parent chain, and of this node when it has a value.
    def_in: u32,
    def_node: u32,
    rep_in: u32,
    required: bool,
}

fn leaf_element(view: &Column<'_>, name: &str, repetition: i32) -> SchemaElement {
    let mut element = SchemaElement {
        repetition: Some(repetition),
        name: name.to_owned(),
        ..SchemaElement::default()
    };
    match view.kind {
        Kind::I64 => {
            element.physical = Some(md::INT64);
            // `offsets` 12 or 13 make the column a time of day (microseconds or nanoseconds), as the reader gives it.
            match view.offsets.first() {
                Some(12) => {
                    element.converted = Some(md::CONVERTED_TIME_MICROS);
                    element.logical = Some(LogicalType::Time {
                        utc: false,
                        unit: TimeUnit::Micros,
                    });
                }
                Some(13) => {
                    element.logical = Some(LogicalType::Time {
                        utc: false,
                        unit: TimeUnit::Nanos,
                    });
                }
                _ => {}
            }
        }
        Kind::F64 => element.physical = Some(md::DOUBLE),
        Kind::Bool => element.physical = Some(md::BOOLEAN),
        Kind::Text => {
            element.physical = Some(md::BYTE_ARRAY);
            element.converted = Some(md::CONVERTED_UTF8);
            element.logical = Some(LogicalType::String);
        }
        Kind::Timestamp => {
            // `offsets` of a timestamp column hold its unit: 1 milliseconds, 3 nanoseconds (microseconds when empty).
            let unit = match view.offsets.first() {
                Some(1) => TimeUnit::Millis,
                Some(3) => TimeUnit::Nanos,
                _ => TimeUnit::Micros,
            };
            element.physical = Some(md::INT64);
            element.converted = match unit {
                TimeUnit::Millis => Some(md::CONVERTED_TIMESTAMP_MILLIS),
                TimeUnit::Micros => Some(md::CONVERTED_TIMESTAMP_MICROS),
                // The older converted types stop at microseconds: a nanosecond column has the logical type alone.
                TimeUnit::Nanos => None,
            };
            // A column with a zone (its name is the one dictionary entry) is an instant, adjusted to
            // UTC; one without is a wall-clock reading, as pandas writes a naive column.
            element.logical = Some(LogicalType::Timestamp {
                utc: !view.dictionary.is_empty(),
                unit,
            });
        }
        // Bytes that need not be UTF-8: a BYTE_ARRAY with no annotation.
        Kind::Bytes => element.physical = Some(md::BYTE_ARRAY),
        Kind::List | Kind::Struct | Kind::Map => unreachable!("a group has no leaf element"),
    }
    element
}

fn group_element(name: &str, repetition: i32, children: usize) -> SchemaElement {
    SchemaElement {
        repetition: Some(repetition),
        name: name.to_owned(),
        num_children: Some(children as i32),
        ..SchemaElement::default()
    }
}

/// Builds the plan and the schema (depth first) of one column.
#[allow(clippy::too_many_arguments)]
fn plan<'v, 'a>(
    view: &'v Column<'a>,
    name: &str,
    required: bool,
    def_in: u32,
    rep_in: u32,
    path: &mut Vec<String>,
    schema: &mut Vec<SchemaElement>,
    leaves: &mut Vec<LeafInfo>,
) -> Plan<'v, 'a> {
    let repetition = if required { md::REQUIRED } else { md::OPTIONAL };
    let def_node = def_in + u32::from(!required);
    path.push(name.to_owned());
    let leaf_start = leaves.len();
    let mut children = Vec::new();
    match view.kind {
        Kind::List => {
            let mut top = group_element(name, repetition, 1);
            top.converted = Some(md::CONVERTED_LIST);
            top.logical = Some(LogicalType::List);
            schema.push(top);
            schema.push(group_element("list", md::REPEATED, 1));
            path.push("list".to_owned());
            children.push(plan(
                &view.children[0],
                "element",
                false,
                def_node + 1,
                rep_in + 1,
                path,
                schema,
                leaves,
            ));
            path.pop();
        }
        Kind::Map => {
            let mut top = group_element(name, repetition, 1);
            top.converted = Some(md::CONVERTED_MAP);
            top.logical = Some(LogicalType::Map);
            schema.push(top);
            schema.push(group_element("key_value", md::REPEATED, 2));
            path.push("key_value".to_owned());
            children.push(plan(
                &view.children[0],
                "key",
                true,
                def_node + 1,
                rep_in + 1,
                path,
                schema,
                leaves,
            ));
            children.push(plan(
                &view.children[1],
                "value",
                false,
                def_node + 1,
                rep_in + 1,
                path,
                schema,
                leaves,
            ));
            path.pop();
        }
        Kind::Struct => {
            schema.push(group_element(name, repetition, view.children.len()));
            for child in &view.children {
                children.push(plan(
                    child, child.name, false, def_node, rep_in, path, schema, leaves,
                ));
            }
        }
        _ => {
            schema.push(leaf_element(view, name, repetition));
            leaves.push(LeafInfo {
                path: path.clone(),
                max_def: def_node,
                max_rep: rep_in,
            });
        }
    }
    path.pop();
    Plan {
        view,
        children,
        leaf_start,
        leaf_count: leaves.len() - leaf_start,
        def_in,
        def_node,
        rep_in,
        required,
    }
}

/// What shredding a nested column gives for one leaf: the levels of each stored value (null or
/// not) and which row of the leaf's column holds the value.
#[derive(Default)]
struct Shred {
    rep: Vec<u32>,
    def: Vec<u32>,
    pick: Vec<u32>,
    /// Where each top-level row starts in the entries, then the total.
    starts: Vec<usize>,
}

const NO_ROW: u32 = u32::MAX;

fn null_fill(plan: &Plan<'_, '_>, shreds: &mut [Shred], rep: u32, def: u32) {
    for shred in &mut shreds[plan.leaf_start..plan.leaf_start + plan.leaf_count] {
        shred.rep.push(rep);
        shred.def.push(def);
        shred.pick.push(NO_ROW);
    }
}

fn emit(plan: &Plan<'_, '_>, row: usize, rep: u32, shreds: &mut [Shred]) -> Result<(), Failure> {
    let view = plan.view;
    let present = view.valid[row];
    if !present && plan.required {
        return Err(shape(format!(
            "column `{}` has a missing value where the file needs one (a map key)",
            view.name
        )));
    }
    match view.kind {
        Kind::List | Kind::Map => {
            if !present {
                null_fill(plan, shreds, rep, plan.def_in);
                return Ok(());
            }
            let from = view.offsets[row] as usize;
            let to = view.offsets[row + 1] as usize;
            if from == to {
                null_fill(plan, shreds, rep, plan.def_node);
                return Ok(());
            }
            for (at, entry) in (from..to).enumerate() {
                let inner = if at == 0 { rep } else { plan.rep_in + 1 };
                for child in &plan.children {
                    emit(child, entry, inner, shreds)?;
                }
            }
            Ok(())
        }
        Kind::Struct => {
            if !present {
                null_fill(plan, shreds, rep, plan.def_in);
                return Ok(());
            }
            for child in &plan.children {
                emit(child, row, rep, shreds)?;
            }
            Ok(())
        }
        _ => {
            let shred = &mut shreds[plan.leaf_start];
            shred.rep.push(rep);
            if present {
                shred.def.push(plan.def_node);
                shred.pick.push(row as u32);
            } else {
                shred.def.push(plan.def_in);
                shred.pick.push(NO_ROW);
            }
            Ok(())
        }
    }
}

/// The values of a leaf gathered into entry order, in storage of its own.
#[derive(Default)]
struct Owned {
    ints: Vec<i64>,
    floats: Vec<f64>,
    flags: Vec<bool>,
    codes: Vec<i64>,
    valid: Vec<bool>,
    offsets: Vec<i64>,
    data: Vec<u8>,
}

fn gather(source: &Column<'_>, shred: &Shred) -> Owned {
    let mut owned = Owned {
        valid: shred.pick.iter().map(|pick| *pick != NO_ROW).collect(),
        ..Owned::default()
    };
    let at = |pick: u32| pick as usize;
    match source.kind {
        Kind::I64 | Kind::Timestamp => {
            owned.ints = shred
                .pick
                .iter()
                .map(|pick| {
                    if *pick == NO_ROW {
                        0
                    } else {
                        source.ints[at(*pick)]
                    }
                })
                .collect();
            if matches!(source.kind, Kind::Timestamp | Kind::I64) && !source.codes.is_empty() {
                owned.codes = shred
                    .pick
                    .iter()
                    .map(|pick| {
                        if *pick == NO_ROW {
                            0
                        } else {
                            source.codes[at(*pick)]
                        }
                    })
                    .collect();
            }
        }
        Kind::F64 => {
            owned.floats = shred
                .pick
                .iter()
                .map(|pick| {
                    if *pick == NO_ROW {
                        0.0
                    } else {
                        source.floats[at(*pick)]
                    }
                })
                .collect();
        }
        Kind::Bool => {
            owned.flags = shred
                .pick
                .iter()
                .map(|pick| *pick != NO_ROW && source.flags[at(*pick)])
                .collect();
        }
        Kind::Text if !packed_text(source) => {
            owned.codes = shred
                .pick
                .iter()
                .map(|pick| {
                    if *pick == NO_ROW {
                        0
                    } else {
                        source.codes[at(*pick)]
                    }
                })
                .collect();
        }
        _ => {
            owned.offsets.push(0);
            for pick in &shred.pick {
                if *pick != NO_ROW {
                    let row = at(*pick);
                    let (from, to) = (
                        source.offsets[row] as usize,
                        source.offsets[row + 1] as usize,
                    );
                    owned.data.extend_from_slice(&source.data[from..to]);
                }
                owned.offsets.push(owned.data.len() as i64);
            }
        }
    }
    owned
}

/// One column chunk's source: the values of a leaf by entry, and its levels.
struct LeafSpec<'a> {
    view: Column<'a>,
    rep: Option<&'a [u32]>,
    def: Option<&'a [u32]>,
    max_rep: u32,
    max_def: u32,
    path: Vec<String>,
    /// Entry index where each row starts (and the end); `None` when entries are rows.
    starts: Option<&'a [usize]>,
}

/// The levels of the slice of a chunk that a page is cut from.
struct Lv<'a> {
    rep: Option<&'a [u32]>,
    def: Option<&'a [u32]>,
    max_rep: u32,
    max_def: u32,
}

impl Lv<'_> {
    /// Pages of a nested column start where a row does.
    fn snap(&self, mut end: usize, len: usize) -> usize {
        if let Some(rep) = self.rep {
            while end < len && rep[end] != 0 {
                end += 1;
            }
        }
        end
    }
}

/// The level bytes of a page over `start..end`: each present level array, length first.
fn level_blob(lv: &Lv<'_>, valid: &[bool], start: usize, end: usize) -> Vec<u8> {
    let mut out = Vec::new();
    if let Some(rep) = lv.rep {
        let body = enc::rle_hybrid_encode(&rep[start..end], enc::bit_width(lv.max_rep));
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
    }
    let body = match lv.def {
        Some(def) => enc::rle_hybrid_encode(&def[start..end], enc::bit_width(lv.max_def)),
        None => {
            let levels: Vec<u32> = valid[start..end]
                .iter()
                .map(|present| u32::from(*present))
                .collect();
            enc::rle_hybrid_encode(&levels, 1)
        }
    };
    out.extend_from_slice(&(body.len() as u32).to_le_bytes());
    out.extend_from_slice(&body);
    out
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

enum PageKind {
    Data { entries: usize, encoding: i32 },
    Dictionary { entries: usize },
}

/// A page whose body is compressed; the header is made when the page is written, since
/// encrypting it changes the sizes the header holds.
struct Page {
    kind: PageKind,
    uncompressed: usize,
    body: Vec<u8>,
}

fn data_page(codec: i32, levels: &[u8], values: &[u8], entries: usize, encoding: i32) -> Page {
    let mut raw = Vec::with_capacity(levels.len() + values.len());
    raw.extend_from_slice(levels);
    raw.extend_from_slice(values);
    let body = compress(codec, &raw);
    Page {
        kind: PageKind::Data { entries, encoding },
        uncompressed: raw.len(),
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

/// Entries per data page for a column whose present values are `width` bytes each.
fn page_rows(width: usize) -> usize {
    (PAGE_BYTES / width.max(1)).max(1)
}

/// The chunk of a text column held as offsets and bytes: the same pages as for the dictionary
/// form, its texts numbered only as far as a dictionary may still be written.
fn packed_chunk(
    column: &Column<'_>,
    lo: usize,
    valid: &[bool],
    lv: &Lv<'_>,
    codec: i32,
    chunk: &mut Chunk,
) {
    let cell = |index: usize| -> &[u8] {
        let row = lo + index;
        &column.data[column.offsets[row] as usize..column.offsets[row + 1] as usize]
    };
    let mut seen: std::collections::HashMap<&[u8], u32> = std::collections::HashMap::new();
    let mut order: Vec<&[u8]> = Vec::new();
    let mut indices: Vec<u32> = Vec::new();
    let mut dictionary_bytes = 0usize;
    let mut extremes: Option<(&[u8], &[u8])> = None;
    for index in (0..valid.len()).filter(|index| valid[*index]) {
        let value = cell(index);
        extremes = Some(extremes.map_or((value, value), |(min, max)| {
            (min.min(value), max.max(value))
        }));
        if dictionary_bytes <= DICTIONARY_LIMIT_BYTES {
            let next = order.len() as u32;
            let code = *seen.entry(value).or_insert(next);
            if code == next {
                order.push(value);
                dictionary_bytes += 4 + value.len();
            }
            indices.push(code);
        }
    }
    if let Some((min, max)) = extremes {
        chunk.extremes = Extremes {
            min: Some(min.to_vec()),
            max: Some(max.to_vec()),
        };
    }
    if dictionary_bytes <= DICTIONARY_LIMIT_BYTES && !order.is_empty() {
        chunk.encodings = vec![md::PLAIN, md::RLE, md::RLE_DICTIONARY];
        let mut dictionary = Vec::with_capacity(dictionary_bytes);
        plain_text_values(order.iter().copied(), &mut dictionary);
        let body = compress(codec, &dictionary);
        chunk.dictionary = Some(Page {
            kind: PageKind::Dictionary {
                entries: order.len(),
            },
            uncompressed: dictionary.len(),
            body,
        });
        let width = enc::bit_width((order.len() as u32).saturating_sub(1)).max(1);
        let rows_per_page = (PAGE_BYTES * 8 / width as usize).max(8);
        let mut start = 0usize;
        let mut taken = 0usize;
        loop {
            let end = lv.snap((start + rows_per_page).min(valid.len()), valid.len());
            let present = valid[start..end].iter().filter(|held| **held).count();
            let mut values = vec![width as u8];
            values.extend_from_slice(&enc::rle_hybrid_encode(
                &indices[taken..taken + present],
                width,
            ));
            taken += present;
            let levels = level_blob(lv, valid, start, end);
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
                    bytes += 4 + cell(end).len();
                }
                end += 1;
            }
            let end = lv.snap(end, valid.len());
            let mut values = Vec::with_capacity(bytes);
            plain_text_values(
                (start..end).filter(|index| valid[*index]).map(cell),
                &mut values,
            );
            let levels = level_blob(lv, valid, start, end);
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

fn build_chunk(spec: &LeafSpec<'_>, lo: usize, hi: usize, codec: i32) -> Chunk {
    let column = &spec.view;
    let valid = &column.valid[lo..hi];
    let lv = Lv {
        rep: spec.rep.map(|rep| &rep[lo..hi]),
        def: spec.def.map(|def| &def[lo..hi]),
        max_rep: spec.max_rep,
        max_def: spec.max_def,
    };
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
            fixed_pages(&mut chunk, &lv, valid, codec, 8, |range, out| {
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
            fixed_pages(&mut chunk, &lv, valid, codec, 8, |range, out| {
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
            // Eight values per byte, so a page is cut on a multiple of eight entries (or a row).
            let rows_per_page = PAGE_BYTES * 8;
            let mut start = 0usize;
            while start < valid.len() || (start == 0 && valid.is_empty()) {
                let end = lv.snap((start + rows_per_page).min(valid.len()), valid.len());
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
                let levels = level_blob(&lv, valid, start, end);
                chunk
                    .pages
                    .push(data_page(codec, &levels, &bytes, end - start, md::PLAIN));
                start = end;
                if valid.is_empty() {
                    break;
                }
            }
        }
        Kind::Text if packed_text(column) => {
            packed_chunk(column, lo, valid, &lv, codec, &mut chunk);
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
                    kind: PageKind::Dictionary {
                        entries: order.len(),
                    },
                    uncompressed: dictionary.len(),
                    body,
                });
                let width = enc::bit_width((order.len() as u32).saturating_sub(1)).max(1);
                let rows_per_page = (PAGE_BYTES * 8 / width as usize).max(8);
                let mut start = 0usize;
                loop {
                    let end = lv.snap((start + rows_per_page).min(valid.len()), valid.len());
                    let indices: Vec<u32> = (start..end)
                        .filter(|index| valid[*index])
                        .map(|index| local[codes[index] as usize] as u32)
                        .collect();
                    let mut values = vec![width as u8];
                    values.extend_from_slice(&enc::rle_hybrid_encode(&indices, width));
                    let levels = level_blob(&lv, valid, start, end);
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
                    let end = lv.snap(end, valid.len());
                    let mut values = Vec::with_capacity(bytes);
                    plain_text_values(
                        (start..end)
                            .filter(|index| valid[*index])
                            .map(|index| column.dictionary[codes[index] as usize].as_bytes()),
                        &mut values,
                    );
                    let levels = level_blob(&lv, valid, start, end);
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
        Kind::Bytes => {
            chunk.encodings = vec![md::PLAIN, md::RLE];
            let offsets = &column.offsets[lo..=hi];
            let mut start = 0usize;
            loop {
                let mut end = start;
                let mut bytes = 0usize;
                while end < valid.len() && bytes < PAGE_BYTES {
                    if valid[end] {
                        bytes += 4 + (offsets[end + 1] - offsets[end]) as usize;
                    }
                    end += 1;
                }
                let end = lv.snap(end, valid.len());
                let mut values = Vec::with_capacity(bytes);
                plain_text_values(
                    (start..end).filter(|index| valid[*index]).map(|index| {
                        &column.data[offsets[index] as usize..offsets[index + 1] as usize]
                    }),
                    &mut values,
                );
                let levels = level_blob(&lv, valid, start, end);
                chunk
                    .pages
                    .push(data_page(codec, &levels, &values, end - start, md::PLAIN));
                start = end;
                if start >= valid.len() {
                    break;
                }
            }
        }
        Kind::List | Kind::Struct | Kind::Map => unreachable!("groups have no chunks"),
    }
    chunk
}

/// Cuts a fixed-width column into pages of about 1 MiB and appends them to the chunk.
fn fixed_pages(
    chunk: &mut Chunk,
    lv: &Lv<'_>,
    valid: &[bool],
    codec: i32,
    width: usize,
    mut values: impl FnMut(std::ops::Range<usize>, &mut Vec<u8>),
) {
    let rows_per_page = page_rows(width);
    let mut start = 0usize;
    loop {
        let end = lv.snap((start + rows_per_page).min(valid.len()), valid.len());
        let mut bytes = Vec::with_capacity((end - start) * width);
        values(start..end, &mut bytes);
        let levels = level_blob(lv, valid, start, end);
        chunk
            .pages
            .push(data_page(codec, &levels, &bytes, end - start, md::PLAIN));
        start = end;
        if start >= valid.len() {
            break;
        }
    }
}

// ---- encryption -------------------------------------------------------------------------

/// What encrypting the file needs while it is written.
struct Sealer<'a> {
    file: FileCrypto,
    footer_key: &'a [u8],
    entropy: &'a mut dyn FnMut(&mut [u8]) -> Result<(), String>,
}

impl Sealer<'_> {
    fn nonce(&mut self) -> Result<[u8; crypto::NONCE], Failure> {
        let mut nonce = [0u8; crypto::NONCE];
        (self.entropy)(&mut nonce).map_err(|message| {
            Failure::Code(
                "E_ENTROPY_UNAVAILABLE",
                format!("no random bytes for encryption: {message}"),
            )
        })?;
        Ok(nonce)
    }
}

/// The key one chunk is written with, and where it sits in the file.
struct ChunkSeal<'k> {
    key: &'k [u8],
    row_group: i16,
    column: i16,
}

fn page_bytes(
    page: &Page,
    seal: Option<(&mut Sealer<'_>, &ChunkSeal<'_>)>,
    page_ordinal: Option<i16>,
) -> Result<(Vec<u8>, Vec<u8>), Failure> {
    let build_header = |compressed: usize| match page.kind {
        PageKind::Data { entries, encoding } => {
            md::write_data_page_header(page.uncompressed, compressed, entries, encoding)
        }
        PageKind::Dictionary { entries } => {
            md::write_dictionary_page_header(page.uncompressed, compressed, entries)
        }
    };
    let Some((sealer, chunk)) = seal else {
        return Ok((build_header(page.body.len()), page.body.clone()));
    };
    let (body_module, header_module) = match page.kind {
        PageKind::Data { .. } => (Module::DataPage, Module::DataPageHeader),
        PageKind::Dictionary { .. } => (Module::DictionaryPage, Module::DictionaryPageHeader),
    };
    let ordinal = match page.kind {
        PageKind::Data { .. } => page_ordinal,
        PageKind::Dictionary { .. } => None,
    };
    let nonce = sealer.nonce()?;
    let body = if sealer.file.ctr {
        crypto::ctr_seal(chunk.key, &nonce, &page.body)?
    } else {
        crypto::gcm_seal(
            chunk.key,
            &nonce,
            &sealer
                .file
                .aad(body_module, chunk.row_group, chunk.column, ordinal),
            &page.body,
        )?
    };
    let header = build_header(body.len());
    let nonce = sealer.nonce()?;
    let sealed_header = crypto::gcm_seal(
        chunk.key,
        &nonce,
        &sealer
            .file
            .aad(header_module, chunk.row_group, chunk.column, ordinal),
        &header,
    )?;
    Ok((sealed_header, body))
}

fn write_chunk<W: Write>(
    output: &mut Output<W>,
    spec: &LeafSpec<'_>,
    chunk: Chunk,
    codec: i32,
    entries: usize,
    mut seal: Option<(&mut Sealer<'_>, &ChunkSeal<'_>)>,
) -> Result<md::ColumnMetaData, Failure> {
    let start = output.position;
    let mut uncompressed = 0i64;
    let mut dictionary_offset = None;
    if let Some(page) = &chunk.dictionary {
        dictionary_offset = Some(output.position as i64);
        let (header, body) = page_bytes(page, seal.as_mut().map(|(s, c)| (&mut **s, *c)), None)?;
        output.put(&header)?;
        output.put(&body)?;
        uncompressed += (header.len() + page.uncompressed) as i64;
    }
    let data_offset = output.position as i64;
    for (index, page) in chunk.pages.iter().enumerate() {
        let (header, body) = page_bytes(
            page,
            seal.as_mut().map(|(s, c)| (&mut **s, *c)),
            Some(index as i16),
        )?;
        output.put(&header)?;
        output.put(&body)?;
        uncompressed += (header.len() + page.uncompressed) as i64;
    }
    let compressed = (output.position - start) as i64;
    let statistics = md::Statistics {
        null_count: Some(chunk.null_count),
        min_value: chunk.extremes.min,
        max_value: chunk.extremes.max,
    };
    let physical = match spec.view.kind {
        Kind::I64 | Kind::Timestamp => md::INT64,
        Kind::F64 => md::DOUBLE,
        Kind::Bool => md::BOOLEAN,
        Kind::Text | Kind::Bytes => md::BYTE_ARRAY,
        Kind::List | Kind::Struct | Kind::Map => unreachable!("groups have no chunks"),
    };
    Ok(md::ColumnMetaData {
        physical,
        encodings: chunk.encodings,
        path: spec.path.clone(),
        codec: codec_base(codec),
        num_values: entries as i64,
        total_uncompressed_size: uncompressed,
        total_compressed_size: compressed,
        data_page_offset: data_offset,
        dictionary_page_offset: dictionary_offset,
        statistics: Some(statistics),
    })
}

/// A leaf's column key (none when the footer key covers it), its key, and its key metadata.
type LeafKey<'e> = (Option<&'e [u8]>, &'e [u8], &'e [u8]);

/// The key of a leaf given `encryption`: with no column keys every leaf uses the footer key; with
/// some, a leaf is encrypted when a key names its dotted path or any group above it.
fn leaf_key<'e>(encryption: &'e Encryption, path: &[String]) -> Option<LeafKey<'e>> {
    if encryption.columns.is_empty() {
        return Some((None, &encryption.footer_key, &[]));
    }
    // Group names in `path` that are the schema's own ("list", "key_value") are skipped when
    // matching, so `scores` names every leaf of a list column `scores`.
    for (name, key, metadata) in &encryption.columns {
        let wanted: Vec<&str> = name.split('.').collect();
        if path.len() >= wanted.len() && path.iter().zip(&wanted).all(|(have, want)| have == want) {
            return Some((Some(key.as_slice()), key.as_slice(), metadata.as_slice()));
        }
    }
    None
}

/// The `pandas` key-value entry that names the time zone of each top-level timestamp column that has
/// one, as pandas and pyarrow write it, so a reader gives back a column in that zone. Empty when no
/// column has a zone.
fn pandas_metadata(columns: &[Column<'_>]) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    for column in columns {
        if column.kind == Kind::Timestamp {
            if let Some(zone) = column.dictionary.first() {
                entries.push(guion_json::json!({
                    "name": column.name,
                    "field_name": column.name,
                    "pandas_type": "datetimetz",
                    "numpy_type": "datetime64[ns]",
                    "metadata": { "timezone": *zone },
                }));
            }
        }
    }
    if entries.is_empty() {
        return Vec::new();
    }
    let document = guion_json::json!({
        "index_columns": [],
        "column_indexes": [],
        "columns": entries,
        "creator": { "library": "guion", "version": "1" },
        "pandas_version": "3.0.0",
    });
    match guion_json::to_string(&document) {
        Ok(text) => vec![("pandas".to_owned(), text)],
        Err(_) => Vec::new(),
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
    encryption: Option<&Encryption>,
    entropy: &mut dyn FnMut(&mut [u8]) -> Result<(), String>,
) -> Result<usize, Failure> {
    let Settings {
        codec,
        row_group_rows,
    } = settings(codec_name)?;
    let rows = validate(columns)?;
    // The schema, the leaves and how each column's values reach them.
    let mut schema = vec![SchemaElement {
        name: "schema".into(),
        num_children: Some(columns.len() as i32),
        ..SchemaElement::default()
    }];
    let mut leaves: Vec<LeafInfo> = Vec::new();
    let mut plans = Vec::with_capacity(columns.len());
    let mut path = Vec::new();
    for column in columns {
        plans.push(plan(
            column,
            column.name,
            false,
            0,
            0,
            &mut path,
            &mut schema,
            &mut leaves,
        ));
    }
    // Shred every column that has a group in it; a flat column's leaf is the column itself.
    let mut shreds: Vec<Shred> = (0..leaves.len()).map(|_| Shred::default()).collect();
    let mut held = 0usize;
    for top in &plans {
        let flat = top.children.is_empty() && top.leaf_count == 1 && top.view.kind != Kind::Struct;
        if flat {
            continue;
        }
        let estimate = rows.saturating_mul(24 * top.leaf_count.max(1));
        meter.take(estimate)?;
        held += estimate;
        for row in 0..rows {
            if row % 4096 == 0 {
                meter.check_cancelled()?;
            }
            for shred in &mut shreds[top.leaf_start..top.leaf_start + top.leaf_count] {
                shred.starts.push(shred.rep.len());
            }
            emit(top, row, 0, &mut shreds)?;
        }
        for shred in &mut shreds[top.leaf_start..top.leaf_start + top.leaf_count] {
            shred.starts.push(shred.rep.len());
        }
        held += shreds[top.leaf_start..top.leaf_start + top.leaf_count]
            .iter()
            .map(|shred| shred.rep.len() * 16)
            .sum::<usize>();
        meter.take(
            shreds[top.leaf_start..top.leaf_start + top.leaf_count]
                .iter()
                .map(|shred| shred.rep.len() * 16)
                .sum::<usize>(),
        )?;
    }
    let mut owned: Vec<Option<Owned>> = Vec::new();
    // Each leaf's source column: the leaf view of its plan.
    let mut sources: Vec<&Column<'_>> = Vec::new();
    fn collect<'p, 'v, 'a>(plan: &'p Plan<'v, 'a>, out: &mut Vec<&'p Column<'a>>) {
        if plan.children.is_empty()
            && !matches!(plan.view.kind, Kind::List | Kind::Struct | Kind::Map)
        {
            out.push(plan.view);
        }
        for child in &plan.children {
            collect(child, out);
        }
    }
    for top in &plans {
        collect(top, &mut sources);
    }
    let mut nested_leaf = vec![false; leaves.len()];
    for top in &plans {
        let flat = top.children.is_empty() && top.leaf_count == 1 && top.view.kind != Kind::Struct;
        for held in &mut nested_leaf[top.leaf_start..top.leaf_start + top.leaf_count] {
            *held = !flat;
        }
    }
    for (index, shred) in shreds.iter().enumerate() {
        owned.push(nested_leaf[index].then(|| gather(sources[index], shred)));
    }
    // A timestamp in milliseconds or nanoseconds is written in that unit: its values come as whole microseconds and,
    // for nanoseconds, the nanoseconds below them in `codes`.
    let mut converted: Vec<Option<Vec<i64>>> = Vec::with_capacity(leaves.len());
    for index in 0..leaves.len() {
        let source = sources[index];
        let (ints, codes, valid): (&[i64], &[i64], &[bool]) = match &owned[index] {
            None => (source.ints, source.codes, source.valid),
            Some(values) => (&values.ints, &values.codes, &values.valid),
        };
        let unit = source.offsets.first().copied().unwrap_or(0);
        // 1 and 3 are a timestamp in milliseconds and nanoseconds, 13 a time of day in nanoseconds.
        let wanted = match source.kind {
            Kind::Timestamp => unit == 1 || unit == 3,
            Kind::I64 => unit == 13,
            _ => false,
        };
        if !wanted {
            converted.push(None);
            continue;
        }
        let mut out = Vec::with_capacity(ints.len());
        for (at, value) in ints.iter().enumerate() {
            if !valid.get(at).copied().unwrap_or(true) {
                out.push(0);
            } else if unit == 1 && source.kind == Kind::Timestamp {
                out.push(value.div_euclid(1000));
            } else {
                let rem = codes.get(at).copied().unwrap_or(0);
                // the whole-microsecond count of the smallest nanosecond count is below it, so the sum is taken wide
                match i64::try_from(i128::from(*value) * 1000 + i128::from(rem)) {
                    Ok(nanos) if (0..1000).contains(&rem) => out.push(nanos),
                    _ => {
                        return Err(Failure::value(format!(
                        "column `{}`: a timestamp is outside the range of nanoseconds in 64 bits",
                        source.name
                    )))
                    }
                }
            }
        }
        converted.push(Some(out));
    }
    let mut specs: Vec<LeafSpec<'_>> = Vec::with_capacity(leaves.len());
    for (index, info) in leaves.iter().enumerate() {
        match &owned[index] {
            None => specs.push(LeafSpec {
                view: Column {
                    name: sources[index].name,
                    kind: sources[index].kind,
                    ints: converted[index].as_deref().unwrap_or(sources[index].ints),
                    floats: sources[index].floats,
                    flags: sources[index].flags,
                    codes: sources[index].codes,
                    dictionary: sources[index].dictionary.clone(),
                    valid: sources[index].valid,
                    offsets: sources[index].offsets,
                    data: sources[index].data,
                    children: Vec::new(),
                },
                rep: None,
                def: None,
                max_rep: 0,
                max_def: 1,
                path: info.path.clone(),
                starts: None,
            }),
            Some(values) => specs.push(LeafSpec {
                view: Column {
                    name: sources[index].name,
                    kind: sources[index].kind,
                    ints: converted[index].as_deref().unwrap_or(&values.ints),
                    floats: &values.floats,
                    flags: &values.flags,
                    codes: &values.codes,
                    dictionary: sources[index].dictionary.clone(),
                    valid: &values.valid,
                    offsets: &values.offsets,
                    data: &values.data,
                    children: Vec::new(),
                },
                rep: (info.max_rep > 0).then_some(shreds[index].rep.as_slice()),
                def: Some(shreds[index].def.as_slice()),
                max_rep: info.max_rep,
                max_def: info.max_def,
                path: info.path.clone(),
                starts: Some(shreds[index].starts.as_slice()),
            }),
        }
    }
    // What encrypting needs.
    let mut sealer: Option<Sealer<'_>> = None;
    let mut algorithm = None;
    if let Some(encryption) = encryption {
        if encryption.footer_key.is_empty() {
            return Err(Failure::key(
                "an encrypted file needs a footer key (`footer_key` in the keys)",
            ));
        }
        let mut unique = [0u8; 8];
        entropy(&mut unique).map_err(|message| {
            Failure::Code(
                "E_ENTROPY_UNAVAILABLE",
                format!("no random bytes for encryption: {message}"),
            )
        })?;
        let store = encryption.store_aad_prefix && !encryption.aad_prefix.is_empty();
        let described = md::EncryptionAlgorithm {
            ctr: encryption.ctr,
            aad_prefix: store.then(|| encryption.aad_prefix.clone()),
            aad_file_unique: unique.to_vec(),
            supply_aad_prefix: !encryption.aad_prefix.is_empty() && !store,
        };
        let keys = Keys {
            footer: encryption.footer_key.clone(),
            columns: encryption
                .columns
                .iter()
                .map(|(name, key, _)| (name.clone(), key.clone()))
                .collect(),
            aad_prefix: encryption.aad_prefix.clone(),
            pack_text: None,
        };
        let file = FileCrypto::new(&described, &keys)?;
        sealer = Some(Sealer {
            file,
            footer_key: &encryption.footer_key,
            entropy,
        });
        algorithm = Some(described);
    }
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
    let encrypted_footer = encryption.is_some_and(|e| !e.plaintext_footer);
    output.put(if encrypted_footer { b"PARE" } else { b"PAR1" })?;
    let mut row_groups = Vec::new();
    let mut lo = 0usize;
    while lo < rows {
        let hi = (lo + row_group_rows).min(rows);
        let ordinal = row_groups.len() as i16;
        let mut group = md::RowGroup {
            num_rows: (hi - lo) as i64,
            ordinal: encryption.map(|_| ordinal),
            ..md::RowGroup::default()
        };
        for (index, spec) in specs.iter().enumerate() {
            meter.check_cancelled()?;
            let (entry_lo, entry_hi) = match spec.starts {
                Some(starts) => (starts[lo], starts[hi]),
                None => (lo, hi),
            };
            let transient = (entry_hi - entry_lo)
                .saturating_mul(24)
                .saturating_add(PAGE_BYTES);
            meter.take(transient)?;
            let chunk = build_chunk(spec, entry_lo, entry_hi, codec);
            let key = encryption.and_then(|e| leaf_key(e, &spec.path));
            let chunk_seal = key.map(|(_, key, _)| ChunkSeal {
                key,
                row_group: ordinal,
                column: index as i16,
            });
            let seal = match (&mut sealer, &chunk_seal) {
                (Some(sealer), Some(chunk_seal)) => Some((sealer, chunk_seal)),
                _ => None,
            };
            let written = write_chunk(&mut output, spec, chunk, codec, entry_hi - entry_lo, seal);
            meter.give(transient);
            let chunk_meta = written?;
            group.total_byte_size += chunk_meta.total_uncompressed_size;
            let file_offset = chunk_meta
                .dictionary_page_offset
                .unwrap_or(chunk_meta.data_page_offset);
            let mut written = md::ColumnChunk {
                file_offset,
                meta: Some(chunk_meta),
                ..md::ColumnChunk::default()
            };
            if let (Some((own, _, metadata)), Some(sealer)) = (key, sealer.as_mut()) {
                match own {
                    None => written.crypto = Some(md::ColumnCrypto::default()),
                    Some(key) => {
                        written.crypto = Some(md::ColumnCrypto {
                            path: Some(spec.path.clone()),
                            key_metadata: metadata.to_vec(),
                        });
                        let full = written.meta.take().expect("set above");
                        let nonce = sealer.nonce()?;
                        let sealed = crypto::gcm_seal(
                            key,
                            &nonce,
                            &sealer
                                .file
                                .aad(Module::ColumnMetaData, ordinal, index as i16, None),
                            &md::write_column_metadata_bytes(&full),
                        )?;
                        written.encrypted_meta = Some(sealed);
                        // A plaintext footer keeps the metadata, without the statistics.
                        if encryption.is_some_and(|e| e.plaintext_footer) {
                            written.meta = Some(md::ColumnMetaData {
                                statistics: None,
                                ..full
                            });
                        }
                    }
                }
            }
            group.columns.push(written);
        }
        row_groups.push(group);
        lo = hi;
    }
    let meta = md::FileMetaData {
        version: 1,
        schema,
        num_rows: rows as i64,
        row_groups,
        key_value: {
            let mut entries = pandas_metadata(columns);
            entries.extend(super::arrow_schema::schema_entry(columns));
            entries
        },
        created_by: Some(created_by.to_owned()),
        encryption: if encryption.is_some_and(|e| e.plaintext_footer) {
            algorithm.clone()
        } else {
            None
        },
        footer_key_metadata: encryption
            .filter(|e| e.plaintext_footer)
            .map(|e| e.footer_key_metadata.clone())
            .unwrap_or_default(),
    };
    let footer = md::write_file_metadata(&meta, leaves.len());
    let mut tail = Vec::new();
    match (&mut sealer, &algorithm, encryption) {
        (Some(sealer), Some(algorithm), Some(encryption)) if encrypted_footer => {
            tail.extend_from_slice(&md::write_file_crypto_metadata(
                algorithm,
                &encryption.footer_key_metadata,
            ));
            let nonce = sealer.nonce()?;
            tail.extend_from_slice(&crypto::gcm_seal(
                sealer.footer_key,
                &nonce,
                &sealer.file.aad(Module::Footer, 0, 0, None),
                &footer,
            )?);
        }
        (Some(sealer), Some(_), Some(_)) => {
            // A plaintext footer is followed by its signature: the nonce and tag of encrypting
            // the footer with the footer key.
            let nonce = sealer.nonce()?;
            let sealed = guion_crypto::aes_gcm_encrypt(
                sealer.footer_key,
                &nonce,
                &sealer.file.aad(Module::Footer, 0, 0, None),
                &footer,
            )
            .map_err(|error| Failure::key(error.message))?;
            tail.extend_from_slice(&footer);
            tail.extend_from_slice(&nonce);
            tail.extend_from_slice(&sealed[sealed.len() - crypto::TAG..]);
        }
        _ => tail.extend_from_slice(&footer),
    }
    output.put(&tail)?;
    output.put(&(tail.len() as u32).to_le_bytes())?;
    output.put(if encrypted_footer { b"PARE" } else { b"PAR1" })?;
    output
        .inner
        .flush()
        .map_err(|error| Failure::Io(error, "write"))?;
    drop(output);
    part.commit().map_err(|error| Failure::Io(error, "write"))?;
    meter.give(held);
    Ok(rows)
}
