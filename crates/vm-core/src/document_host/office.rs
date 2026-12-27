//! `DocumentRead`, `RtfText` and the `OfficeText` functions: `guion-office`, with zip packages
//! read and written by this crate's zip.

use std::io::Cursor;

use super::{failure, int, list, map, record, success, text, too_large, Operands};
use crate::zip::{read_directory, read_entry, Entry, ZipError};
use crate::{Budget, VmLimits};
use guion_model::{Float64, RuntimeError, Value};
use guion_office::text::OfficeText;
use guion_office::{value, Block, Document, Error, Limits, Parts};

/// The most entries a package may have.
const MAX_ENTRIES: usize = 20_000;

pub(super) struct Package<'a> {
    reader: Cursor<&'a [u8]>,
    entries: std::collections::HashMap<String, Entry>,
}

fn zip_failure(error: ZipError) -> Error {
    match error {
        ZipError::Failure(found) if found.code.ends_with("_LIMIT") => {
            Error::limit("decompressed bytes")
        }
        ZipError::Failure(found) => Error::format(found.message),
        ZipError::Read(error) | ZipError::Write(error) => Error::format(error.to_string()),
    }
}

/// The archive without bytes a mailer or an editor left after its end record, which office
/// programs ignore.
fn trimmed(data: &[u8]) -> &[u8] {
    let from = data.len().saturating_sub(65_536 + 22);
    let end = data[from..]
        .windows(4)
        .rposition(|w| w == b"PK\x05\x06")
        .map(|at| from + at);
    match end {
        Some(at) if at + 22 <= data.len() => {
            let comment = usize::from(data[at + 20]) | usize::from(data[at + 21]) << 8;
            &data[..data.len().min(at + 22 + comment)]
        }
        _ => data,
    }
}

impl<'a> Package<'a> {
    pub(super) fn open(data: &'a [u8]) -> Result<Package<'a>, Error> {
        let mut reader = Cursor::new(trimmed(data));
        let entries = read_directory(&mut reader, MAX_ENTRIES).map_err(zip_failure)?;
        Ok(Package {
            reader,
            entries: entries
                .into_iter()
                .map(|entry| (entry.name.clone(), entry))
                .collect(),
        })
    }
}

impl Parts for Package<'_> {
    fn has(&self, name: &str) -> bool {
        self.entries.contains_key(name)
    }

    fn read(&mut self, name: &str, limit: usize) -> Result<Option<Vec<u8>>, Error> {
        let Some(entry) = self.entries.get(name) else {
            return Ok(None);
        };
        if entry.flags & 1 != 0 {
            return Err(Error::encrypted());
        }
        let mut out = Vec::new();
        read_entry(&mut self.reader, entry, None, limit as u64, &mut out).map_err(zip_failure)?;
        Ok(Some(out))
    }

    fn names(&self) -> Vec<String> {
        let mut names: Vec<String> = self.entries.keys().cloned().collect();
        names.sort_unstable();
        names
    }
}

fn read(data: &[u8], format: &str, list_changes: bool, limits: Limits) -> Result<Document, Error> {
    if data.len() > limits.max_bytes {
        return Err(Error::limit("bytes (max_bytes)"));
    }
    let format = match format {
        "" => guion_office::detect(data, None).unwrap_or(""),
        other => other,
    };
    match format {
        "rtf" | "doc" => guion_office::read_flat(data, format, limits),
        _ => {
            if !data.starts_with(b"PK") {
                return Err(Error::unsupported(
                    "the bytes are not an office document of a kind that is read",
                ));
            }
            guion_office::read_package(&mut Package::open(data)?, format, list_changes, limits)
        }
    }
}

/// What the records of a document weigh, roughly, in memory.
fn weight(blocks: &[Block]) -> usize {
    blocks
        .iter()
        .map(|block| {
            256 + block.style.len()
                + block.marker.len()
                + block
                    .runs
                    .iter()
                    .map(|r| 320 + r.text.len() + r.font.len() + r.link.len())
                    .sum::<usize>()
                + block
                    .rows
                    .iter()
                    .flatten()
                    .map(|cell| 128 + weight(&cell.blocks))
                    .sum::<usize>()
        })
        .sum()
}

fn blocks(found: Vec<Block>) -> Value {
    list(found.into_iter().map(block).collect())
}

fn block(block: Block) -> Value {
    let runs = block
        .runs
        .into_iter()
        .map(|run| {
            record(
                "DocumentRun",
                vec![
                    text(run.text),
                    Value::Bool(run.bold),
                    Value::Bool(run.italic),
                    Value::Bool(run.underline),
                    Value::Bool(run.strike),
                    Value::Float64(Float64::new(run.size).unwrap_or_else(zero)),
                    text(run.font),
                    text(run.color),
                    text(run.link),
                    text(run.note),
                    super::signed(run.image),
                ],
            )
        })
        .collect();
    let rows = block
        .rows
        .into_iter()
        .map(|row| {
            list(
                row.into_iter()
                    .map(|cell| {
                        record(
                            "DocumentCell",
                            vec![
                                blocks(cell.blocks),
                                int(cell.column_span),
                                int(cell.row_span),
                            ],
                        )
                    })
                    .collect(),
            )
        })
        .collect();
    record(
        "DocumentBlock",
        vec![
            text(block.kind),
            int(block.level),
            text(block.marker),
            text(block.style),
            list(runs),
            list(rows),
        ],
    )
}

fn zero() -> Float64 {
    Float64::new(0.0).expect("zero is a number")
}

fn limits(given: [usize; 5], vm: &VmLimits) -> Limits {
    let [max_bytes, max_parts, max_items, max_text, max_images] = given;
    Limits {
        max_bytes,
        max_part_bytes: max_parts.min(vm.allocation_limit_bytes),
        max_items: max_items.min(vm.allocation_limit_bytes / 128),
        max_text_bytes: max_text.min(vm.max_text_bytes),
        max_image_bytes: max_images.min(vm.allocation_limit_bytes),
    }
}

fn refused(error: Error) -> Value {
    failure(error.code, error.message)
}

pub(super) fn document_read(
    operands: &Operands,
    vm: &VmLimits,
    budget: &Budget,
) -> Result<Value, RuntimeError> {
    let data = operands.bytes(0)?;
    let limits = limits(operands.sizes(3)?, vm);
    let found = match read(data, operands.text(1)?, operands.int(2)? & 1 != 0, limits) {
        Ok(found) => found,
        Err(error) => return Ok(failure(error.code, error.message)),
    };
    let size = weight(&found.blocks)
        + weight(&found.headers)
        + weight(&found.footers)
        + found
            .slides
            .iter()
            .map(|s| 128 + weight(&s.blocks) + weight(&s.notes))
            .sum::<usize>()
        + found
            .notes
            .iter()
            .map(|n| 128 + weight(&n.blocks))
            .sum::<usize>()
        + found
            .comments
            .iter()
            .map(|c| 128 + weight(&c.blocks))
            .sum::<usize>()
        + found
            .images
            .iter()
            .map(|i| 160 + i.data.len())
            .sum::<usize>()
        + found
            .changes
            .iter()
            .map(|c| 160 + c.text.len())
            .sum::<usize>();
    if !budget.allocate(size) {
        return Ok(too_large("E_DOCUMENT_LIMIT"));
    }
    let slides = found
        .slides
        .into_iter()
        .map(|s| {
            record(
                "DocumentSlide",
                vec![text(s.title), blocks(s.blocks), blocks(s.notes)],
            )
        })
        .collect();
    let notes = found
        .notes
        .into_iter()
        .map(|n| {
            record(
                "DocumentNote",
                vec![text(n.id), text(n.kind), blocks(n.blocks)],
            )
        })
        .collect();
    let comments = found
        .comments
        .into_iter()
        .map(|c| {
            record(
                "DocumentComment",
                vec![text(c.id), text(c.author), text(c.date), blocks(c.blocks)],
            )
        })
        .collect();
    let images = found
        .images
        .into_iter()
        .map(|i| {
            record(
                "DocumentImage",
                vec![
                    text(i.name),
                    text(i.content_type),
                    Value::Bytes(i.data.into()),
                    text(i.alt),
                ],
            )
        })
        .collect();
    let changes = found
        .changes
        .into_iter()
        .map(|c| {
            record(
                "DocumentChange",
                vec![text(c.kind), text(c.author), text(c.date), text(c.text)],
            )
        })
        .collect();
    Ok(success(record(
        "Document",
        vec![
            text(found.format),
            blocks(found.blocks),
            list(slides),
            list(notes),
            list(comments),
            blocks(found.headers),
            blocks(found.footers),
            list(images),
            list(changes),
            map(found.properties),
        ],
    )))
}

pub(super) fn rtf_text(operands: &Operands, budget: &Budget) -> Result<Value, RuntimeError> {
    let data = operands.bytes(0)?;
    if !budget.allocate(data.len().saturating_mul(2)) {
        return Err(RuntimeError::new(
            "R_ALLOCATION_LIMIT",
            "the text needs more memory than the allocation limit allows",
            operands.span,
        ));
    }
    let (plain, html) = guion_office::rtf::text(data);
    Ok(record("RtfText", vec![text(plain), text(html)]))
}

/// The records of a document, or `None` when blocks are nested past any that is written.
fn text_of(operands: &Operands) -> Result<Option<OfficeText>, RuntimeError> {
    match value::text_of(&operands.values[0]) {
        Ok(found) => Ok(Some(found)),
        Err(value::TOO_DEEP) => Ok(None),
        Err(what) => Err(operands.invalid(what)),
    }
}

pub(super) fn text_read(
    operands: &Operands,
    vm: &VmLimits,
    budget: &Budget,
) -> Result<Value, RuntimeError> {
    let data = operands.bytes(0)?;
    let limits = limits(operands.sizes(2)?, vm);
    if data.len() > limits.max_bytes {
        return Ok(refused(Error::limit("bytes (max_bytes)")));
    }
    if !data.starts_with(b"PK") {
        return Ok(refused(Error::unsupported(
            "the bytes are not a .docx or .odt file",
        )));
    }
    let format = operands.text(1)?;
    let found = Package::open(data)
        .and_then(|mut package| guion_office::read_text(&mut package, format, limits));
    let found = match found {
        Ok(found) => found,
        Err(error) => return Ok(refused(error)),
    };
    if !budget.allocate(value::weight(&found)) {
        return Ok(too_large("E_DOCUMENT_LIMIT"));
    }
    Ok(success(value::record_of(found)))
}

pub(super) fn text_write(
    operands: &Operands,
    vm: &VmLimits,
    budget: &Budget,
) -> Result<Value, RuntimeError> {
    let Some(found) = text_of(operands)? else {
        return Ok(refused(Error::limit("levels of nesting")));
    };
    let parts = match guion_office::write_text(&found, operands.text(1)?) {
        Ok(parts) => parts,
        Err(error) => return Ok(refused(error)),
    };
    let size: usize = parts.iter().map(|(_, data)| data.len()).sum();
    if size > vm.allocation_limit_bytes || !budget.allocate(size) {
        return Ok(too_large("E_DOCUMENT_LIMIT"));
    }
    Ok(match super::workbook::pack(parts) {
        Ok(data) => success(Value::Bytes(data.into())),
        Err(_) => refused(Error::limit("bytes than a zip file of this kind holds")),
    })
}

pub(super) fn text_losses(operands: &Operands, budget: &Budget) -> Result<Value, RuntimeError> {
    let losses = match text_of(operands)? {
        Some(found) => guion_office::text_losses(&found, operands.text(1)?),
        None => Vec::new(),
    };
    if !budget.allocate(losses.len() * 48) {
        return Err(RuntimeError::new(
            "R_ALLOCATION_LIMIT",
            "the losses need more memory than the allocation limit allows",
            operands.span,
        ));
    }
    Ok(list(losses.into_iter().map(text).collect()))
}
