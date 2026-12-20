//! Nested and encrypted columns: the schema tree, reading a column chunk with its repetition and
//! definition levels, and assembling lists, structs and maps from the levels.
//!
//! A leaf is read into its levels (`rep`, `def`, one entry per stored value, null or not) and
//! its present values, packed. A node's rows are the entries where `rep <= r && def >= dr`
//! (`r` the repeated groups above the node, `dr` the definition level of the nearest of them);
//! a list's offsets count the rows of its element among the rows of the list, and a leaf's
//! values are placed by the number of present values before each row.

use super::crypto::{self, FileCrypto, Module};
use super::encoding as enc;
use super::metadata::{self as md, ColumnChunk, ColumnMetaData, FileMetaData, SchemaElement};
use super::read::{
    conversion, page_header_at, transient_bytes, unpack_page, value_error, Builder, ChunkReader,
    Conv, Layout, Leaf, Out, Source, Top,
};
use super::{Column, Failure, Kind, Meter};
use std::borrow::Cow;

const MAX_DEPTH: usize = 64;

// ---- the tree ---------------------------------------------------------------------------

#[derive(Debug)]
pub enum NodeKind {
    Leaf {
        leaf: usize,
    },
    Struct {
        children: Vec<Node>,
    },
    List {
        element: Box<Node>,
        def_rep: u32,
    },
    Map {
        key: Box<Node>,
        value: Option<Box<Node>>,
        def_rep: u32,
    },
}

#[derive(Debug)]
pub struct Node {
    pub name: String,
    pub kind: NodeKind,
    /// The definition level at which this node is not null.
    pub def: u32,
    /// Repeated groups above this node, and the definition level of the nearest of them.
    pub r: u32,
    pub dr: u32,
    pub first_leaf: usize,
}

impl Node {
    /// The kind this node reads as, or `None` when a leaf under it has no frames kind.
    pub fn readable_kind(&self, layout: &Layout, meta: &FileMetaData) -> Option<String> {
        let mut found = Vec::new();
        leaves_of(self, &mut found);
        for leaf in found {
            let leaf = &layout.leaves[leaf];
            conversion(leaf, &meta.schema[leaf.element]).ok()?;
        }
        self.kind_name(layout, meta).ok().map(str::to_owned)
    }

    pub fn kind_name(&self, layout: &Layout, meta: &FileMetaData) -> Result<&'static str, String> {
        Ok(match &self.kind {
            NodeKind::Leaf { leaf } => {
                let leaf = &layout.leaves[*leaf];
                conversion(leaf, &meta.schema[leaf.element])?.kind().name()
            }
            NodeKind::Struct { .. } => Kind::Struct.name(),
            NodeKind::List { .. } => Kind::List.name(),
            NodeKind::Map { .. } => Kind::Map.name(),
        })
    }
}

struct Builder2<'a> {
    schema: &'a [SchemaElement],
    next_leaf: usize,
}

fn is_list(element: &SchemaElement) -> bool {
    matches!(element.logical, Some(md::LogicalType::List))
        || (element.logical.is_none() && element.converted == Some(md::CONVERTED_LIST))
}

fn is_map(element: &SchemaElement) -> bool {
    matches!(element.logical, Some(md::LogicalType::Map))
        || (element.logical.is_none()
            && matches!(
                element.converted,
                Some(md::CONVERTED_MAP | md::CONVERTED_MAP_KEY_VALUE)
            ))
}

impl Builder2<'_> {
    fn is_group(&self, index: usize) -> bool {
        let element = &self.schema[index];
        element.num_children.unwrap_or(0) > 0 || element.physical.is_none()
    }

    fn skip(&self, mut index: usize) -> usize {
        let children = self.schema[index].num_children.unwrap_or(0);
        index += 1;
        for _ in 0..children {
            index = self.skip(index);
        }
        index
    }

    /// The node for the field at `index`, whose parent is at definition level `def_in`.
    fn node(
        &mut self,
        index: usize,
        def_in: u32,
        r: u32,
        dr: u32,
        depth: usize,
    ) -> Result<(Node, usize), Failure> {
        if depth > MAX_DEPTH {
            return Err(Failure::format("the schema nests too deep"));
        }
        let element = &self.schema[index];
        match element.repetition {
            Some(md::REPEATED) => {
                // A repeated field that no LIST annotation wraps is a list of its own type.
                let def_rep = def_in + 1;
                let first = self.next_leaf;
                let (inner, next) = self.body(index, def_rep, r + 1, def_rep, depth + 1)?;
                Ok((
                    Node {
                        name: element.name.clone(),
                        kind: NodeKind::List {
                            element: Box::new(inner),
                            def_rep,
                        },
                        def: def_in,
                        r,
                        dr,
                        first_leaf: first,
                    },
                    next,
                ))
            }
            other => {
                let def = def_in + u32::from(other == Some(md::OPTIONAL));
                self.body(index, def, r, dr, depth)
            }
        }
    }

    /// The node for the field at `index` with its definition level `def` already counted.
    fn body(
        &mut self,
        index: usize,
        def: u32,
        r: u32,
        dr: u32,
        depth: usize,
    ) -> Result<(Node, usize), Failure> {
        let element = &self.schema[index];
        let first = self.next_leaf;
        let children = element.num_children.unwrap_or(0);
        if !self.is_group(index) {
            let leaf = self.next_leaf;
            self.next_leaf += 1;
            return Ok((
                Node {
                    name: element.name.clone(),
                    kind: NodeKind::Leaf { leaf },
                    def,
                    r,
                    dr,
                    first_leaf: leaf,
                },
                index + 1,
            ));
        }
        let child = index + 1;
        // A LIST: one repeated child holds the elements.
        if is_list(element) && children == 1 && self.schema[child].repetition == Some(md::REPEATED)
        {
            let def_rep = def + 1;
            let repeated = &self.schema[child];
            let list_name = element.name.clone();
            let (inner, _) = if !self.is_group(child) {
                // A repeated primitive is its own element.
                self.body(child, def_rep, r + 1, def_rep, depth + 1)?
            } else {
                let grandchildren = repeated.num_children.unwrap_or(0);
                let tuple = format!("{list_name}_tuple");
                if grandchildren == 1 && repeated.name != "array" && repeated.name != tuple {
                    self.node(child + 1, def_rep, r + 1, def_rep, depth + 1)?
                } else {
                    self.body(child, def_rep, r + 1, def_rep, depth + 1)?
                }
            };
            return Ok((
                Node {
                    name: list_name,
                    kind: NodeKind::List {
                        element: Box::new(inner),
                        def_rep,
                    },
                    def,
                    r,
                    dr,
                    first_leaf: first,
                },
                self.skip(index),
            ));
        }
        // A MAP: one repeated group of a key and (usually) a value.
        if is_map(element)
            && children == 1
            && self.schema[child].repetition == Some(md::REPEATED)
            && self.is_group(child)
            && matches!(self.schema[child].num_children, Some(1 | 2))
        {
            let def_rep = def + 1;
            let pairs = self.schema[child].num_children.unwrap_or(0);
            let (key, after_key) = self.node(child + 1, def_rep, r + 1, def_rep, depth + 1)?;
            let value = if pairs == 2 {
                Some(Box::new(
                    self.node(after_key, def_rep, r + 1, def_rep, depth + 1)?.0,
                ))
            } else {
                None
            };
            return Ok((
                Node {
                    name: element.name.clone(),
                    kind: NodeKind::Map {
                        key: Box::new(key),
                        value,
                        def_rep,
                    },
                    def,
                    r,
                    dr,
                    first_leaf: first,
                },
                self.skip(index),
            ));
        }
        // A struct of its children.
        let mut at = child;
        let mut fields = Vec::new();
        for _ in 0..children {
            let (field, next) = self.node(at, def, r, dr, depth + 1)?;
            fields.push(field);
            at = next;
        }
        if self.next_leaf == first {
            // A group with no field holds no values, so its rows have no levels to read.
            return Err(Failure::unsupported(format!(
                "`{}` is a group with no fields, which holds no values",
                element.name
            )));
        }
        Ok((
            Node {
                name: element.name.clone(),
                kind: NodeKind::Struct { children: fields },
                def,
                r,
                dr,
                first_leaf: first,
            },
            at,
        ))
    }
}

/// The tree of one top-level field.
pub fn tree(schema: &[SchemaElement], layout: &Layout, top: &Top) -> Result<Node, Failure> {
    let mut builder = Builder2 {
        schema,
        next_leaf: top.leaves.start,
    };
    let (node, _) = builder.node(top.element, 0, 0, 0, 0)?;
    if builder.next_leaf != top.leaves.end {
        return Err(Failure::format(format!(
            "column `{}`: the schema tree does not match its leaves",
            top.name
        )));
    }
    let _ = layout;
    Ok(node)
}

/// Every leaf index under a node.
fn leaves_of(node: &Node, out: &mut Vec<usize>) {
    match &node.kind {
        NodeKind::Leaf { leaf } => out.push(*leaf),
        NodeKind::Struct { children } => children.iter().for_each(|child| leaves_of(child, out)),
        NodeKind::List { element, .. } => leaves_of(element, out),
        NodeKind::Map { key, value, .. } => {
            leaves_of(key, out);
            if let Some(value) = value {
                leaves_of(value, out);
            }
        }
    }
}

// ---- reading a leaf's chunks ------------------------------------------------------------

/// What a leaf reads into: its levels and, in `builder`, its present values packed.
pub(super) struct LeafData {
    pub(super) rep: Vec<u32>,
    pub(super) def: Vec<u32>,
    pub(super) builder: Builder,
    pub(super) max_def: u32,
    pub(super) conv: Conv,
}

/// The key and mode of an encrypted chunk.
pub(super) struct ChunkKey<'a> {
    pub file: &'a FileCrypto,
    pub key: Vec<u8>,
    pub row_group: i16,
    pub column: i16,
}

/// A chunk's column metadata, decrypted when the chunk is encrypted, and its key.
pub(super) fn chunk_meta<'a>(
    chunk: &'a ColumnChunk,
    crypto: Option<&'a FileCrypto>,
    row_group: i16,
    column: i16,
    name: &str,
) -> Result<(Cow<'a, ColumnMetaData>, Option<ChunkKey<'a>>), Failure> {
    let Some(kind) = &chunk.crypto else {
        let meta = chunk.meta.as_ref().ok_or_else(|| {
            Failure::format(format!("column `{name}` has a chunk without metadata"))
        })?;
        return Ok((Cow::Borrowed(meta), None));
    };
    let Some(file) = crypto else {
        return Err(Failure::format(format!(
            "column `{name}` is encrypted and the file names no encryption algorithm"
        )));
    };
    file.check_prefix()?;
    let key = match &kind.path {
        None => file.footer_key.clone().ok_or_else(|| {
            Failure::key(format!(
                "column `{name}` is encrypted with the footer key: give it (`footer_key` in the keys)"
            ))
        })?,
        Some(path) => file.column_key(path, &kind.key_metadata)?,
    };
    let meta = match (&chunk.encrypted_meta, &chunk.meta) {
        (Some(sealed), _) => {
            let (module, _) = crypto::framed(sealed)?;
            let plain = crypto::gcm_open(
                &key,
                &file.aad(Module::ColumnMetaData, row_group, column, None),
                module,
                &format!("the metadata of column `{name}`"),
            )?;
            Cow::Owned(md::read_column_metadata_bytes(&plain).map_err(|error| {
                Failure::format(format!(
                    "column `{name}`: its metadata does not decode: {error}"
                ))
            })?)
        }
        (None, Some(meta)) => Cow::Borrowed(meta),
        (None, None) => {
            return Err(Failure::format(format!(
                "column `{name}` has a chunk without metadata"
            )))
        }
    };
    Ok((
        meta,
        Some(ChunkKey {
            file,
            key,
            row_group,
            column,
        }),
    ))
}

/// Decodes one level array of a version 1 page: returns the levels and the bytes used.
fn v1_levels(
    encoding: i32,
    data: &[u8],
    max: u32,
    count: usize,
    column: &str,
) -> Result<(Vec<u32>, usize), Failure> {
    let bad = |message: String| Failure::format(format!("column `{column}`: {message}"));
    let width = enc::bit_width(max);
    match encoding {
        md::RLE => {
            if data.len() < 4 {
                return Err(bad("a page ends inside its levels".into()));
            }
            let length = u32::from_le_bytes(data[..4].try_into().expect("four bytes")) as usize;
            let body = data
                .get(4..4 + length)
                .ok_or_else(|| bad("levels run past the page".into()))?;
            let (levels, _) = enc::rle_hybrid(body, width, count).map_err(bad)?;
            Ok((levels, 4 + length))
        }
        md::BIT_PACKED => enc::bit_packed_msb(data, width, count).map_err(bad),
        other => Err(Failure::unsupported(format!(
            "column `{column}` has levels in the {} encoding",
            md::encoding_name(other)
        ))),
    }
}

fn read_within(
    source: &mut Source<'_>,
    position: u64,
    length: usize,
    end: u64,
) -> Result<Vec<u8>, Failure> {
    if position
        .checked_add(length as u64)
        .is_none_or(|stop| stop > end)
    {
        return Err(Failure::format(
            "an encrypted module runs past its column chunk",
        ));
    }
    Ok(source.read(position, length)?.into_owned())
}

/// The page header at `position` of an encrypted chunk (a 4-byte length, then the module).
fn encrypted_header(
    source: &mut Source<'_>,
    position: u64,
    end: u64,
    key: &ChunkKey<'_>,
    first: bool,
    data_pages: i16,
    column: &str,
) -> Result<(md::PageHeader, usize), Failure> {
    let length_bytes = read_within(source, position, 4, end)?;
    let length = u32::from_le_bytes(length_bytes[..].try_into().expect("four bytes")) as usize;
    let total = 4 + length;
    let framed = read_within(source, position, total, end)?;
    let (module, _) = crypto::framed(&framed)?;
    let what = format!("a page header of column `{column}`");
    let data_aad = key.file.aad(
        Module::DataPageHeader,
        key.row_group,
        key.column,
        Some(data_pages),
    );
    let dictionary_aad = key.file.aad(
        Module::DictionaryPageHeader,
        key.row_group,
        key.column,
        None,
    );
    // A dictionary page can only be the first page of a chunk.
    let order: Vec<&Vec<u8>> = if first {
        vec![&dictionary_aad, &data_aad]
    } else {
        vec![&data_aad]
    };
    let mut last = None;
    for aad in order {
        match crypto::gcm_open(&key.key, aad, module, &what) {
            Ok(plain) => {
                let (header, _) = md::read_page_header(&plain).map_err(|error| {
                    Failure::format(format!(
                        "column `{column}`: a page header does not decode: {error}"
                    ))
                })?;
                return Ok((header, total));
            }
            Err(error) => last = Some(error),
        }
    }
    Err(last.expect("one attempt was made"))
}

/// Reads every page of one column chunk into `data`.
#[allow(clippy::too_many_arguments)]
pub(super) fn read_leaf_chunk(
    source: &mut Source<'_>,
    meta: &ColumnMetaData,
    leaf: &Leaf,
    data: &mut LeafData,
    key: Option<&ChunkKey<'_>>,
    meter: &mut Meter<'_>,
    column: &str,
) -> Result<(), Failure> {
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
    let total = usize::try_from(meta.num_values)
        .map_err(|_| Failure::format(format!("column `{column}` has a negative value count")))?;
    let mut reader = ChunkReader::new(column, leaf, data.conv, meta.codec);
    let mut position = start;
    let mut seen = 0usize;
    let mut data_pages: i16 = 0;
    let max_def = leaf.max_def;
    let max_rep = leaf.max_rep;
    while position < end && seen < total {
        meter.check_cancelled()?;
        let (header, header_len) = match key {
            Some(key) => encrypted_header(
                source,
                position,
                end,
                key,
                position == start,
                data_pages,
                column,
            )?,
            None => page_header_at(source, position, end, column)?,
        };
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
        meter.take(transient)?;
        let step = (|| -> Result<usize, Failure> {
            let raw = source.read(body_start, compressed)?;
            // Decrypt the page body, when the chunk is encrypted.
            let body: Cow<'_, [u8]> = match key {
                None => raw,
                Some(key) => {
                    let (module, _) = crypto::framed(&raw)?;
                    let what = format!("a page of column `{column}`");
                    let plain = if header.kind == md::DICTIONARY_PAGE {
                        let aad =
                            key.file
                                .aad(Module::DictionaryPage, key.row_group, key.column, None);
                        if key.file.ctr {
                            crypto::ctr_open(&key.key, module, &what)?
                        } else {
                            crypto::gcm_open(&key.key, &aad, module, &what)?
                        }
                    } else {
                        let aad = key.file.aad(
                            Module::DataPage,
                            key.row_group,
                            key.column,
                            Some(data_pages),
                        );
                        if key.file.ctr {
                            crypto::ctr_open(&key.key, module, &what)?
                        } else {
                            crypto::gcm_open(&key.key, &aad, module, &what)?
                        }
                    };
                    Cow::Owned(plain)
                }
            };
            match header.kind {
                md::DICTIONARY_PAGE => {
                    let Some(page) = header.dictionary.as_ref() else {
                        return Err(Failure::format(format!(
                            "column `{column}`: a dictionary page has no dictionary header"
                        )));
                    };
                    let plain = unpack_page(reader.codec(), &body, uncompressed, meter, column)?;
                    reader.read_dictionary(&plain, page)?;
                    data.builder.settle(meter)?;
                    Ok(0)
                }
                md::DATA_PAGE | md::DATA_PAGE_V2 => {
                    let (count, rep, def, values, skip, encoding) = if header.kind == md::DATA_PAGE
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
                        if count > total - seen {
                            return Err(Failure::format(format!(
                                "column `{column}`: pages hold more values than the chunk says"
                            )));
                        }
                        let plain =
                            unpack_page(reader.codec(), &body, uncompressed, meter, column)?;
                        let mut used = 0usize;
                        let rep = if max_rep > 0 {
                            let (levels, read) = v1_levels(
                                page.repetition_level_encoding,
                                &plain[used..],
                                max_rep,
                                count,
                                column,
                            )?;
                            used += read;
                            levels
                        } else {
                            Vec::new()
                        };
                        let def = if max_def > 0 {
                            let (levels, read) = v1_levels(
                                page.definition_level_encoding,
                                &plain[used.min(plain.len())..],
                                max_def,
                                count,
                                column,
                            )?;
                            used += read;
                            levels
                        } else {
                            Vec::new()
                        };
                        (count, rep, def, plain, used, page.encoding)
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
                        if count > total - seen {
                            return Err(Failure::format(format!(
                                "column `{column}`: pages hold more values than the chunk says"
                            )));
                        }
                        let rep_len =
                            usize::try_from(page.repetition_levels_byte_length).map_err(|_| {
                                Failure::format(format!("column `{column}`: negative level length"))
                            })?;
                        let def_len =
                            usize::try_from(page.definition_levels_byte_length).map_err(|_| {
                                Failure::format(format!("column `{column}`: negative level length"))
                            })?;
                        let levels_len = rep_len + def_len;
                        if levels_len > body.len() || levels_len > uncompressed {
                            return Err(Failure::format(format!(
                                "column `{column}`: a page's levels are longer than the page"
                            )));
                        }
                        let bad = |message: String| {
                            Failure::format(format!("column `{column}`: {message}"))
                        };
                        let rep = if max_rep > 0 {
                            enc::rle_hybrid(&body[..rep_len], enc::bit_width(max_rep), count)
                                .map_err(bad)?
                                .0
                        } else {
                            Vec::new()
                        };
                        let def = if max_def > 0 {
                            enc::rle_hybrid(
                                &body[rep_len..levels_len],
                                enc::bit_width(max_def),
                                count,
                            )
                            .map_err(bad)?
                            .0
                        } else {
                            Vec::new()
                        };
                        let values = if page.is_compressed && reader.codec() != md::UNCOMPRESSED {
                            unpack_page(
                                reader.codec(),
                                &body[levels_len..],
                                uncompressed - levels_len,
                                meter,
                                column,
                            )?
                        } else {
                            body[levels_len..].to_vec()
                        };
                        (count, rep, def, values, 0, page.encoding)
                    };
                    for level in &def {
                        if *level > max_def {
                            return Err(Failure::format(format!(
                                "column `{column}`: a definition level of {level} is above the maximum {max_def}"
                            )));
                        }
                    }
                    for level in &rep {
                        if *level > max_rep {
                            return Err(Failure::format(format!(
                                "column `{column}`: a repetition level of {level} is above the maximum {max_rep}"
                            )));
                        }
                    }
                    let present = if max_def == 0 {
                        count
                    } else {
                        def.iter().filter(|level| **level == max_def).count()
                    };
                    let out = reader.page_values(
                        encoding,
                        &values[skip.min(values.len())..],
                        present,
                        &mut data.builder,
                    )?;
                    if data.conv == Conv::Unsigned64 {
                        if let Out::Ints(ints) = &out {
                            if let Some(bad) = ints.iter().position(|value| *value < 0) {
                                return Err(value_error(
                                    column,
                                    format!(
                                        "a value of the file holds {}, which is above the largest i64",
                                        ints[bad] as u64
                                    ),
                                ));
                            }
                        }
                    }
                    data.builder.append(out, None, present)?;
                    data.builder.settle(meter)?;
                    if max_rep > 0 {
                        data.rep.extend_from_slice(&rep);
                    }
                    if max_def > 0 {
                        data.def.extend_from_slice(&def);
                    }
                    data_pages = data_pages.wrapping_add(1);
                    Ok(count)
                }
                _ => Ok(0),
            }
        })();
        meter.give(transient);
        seen += step?;
        position = body_start + compressed as u64;
    }
    if seen != total {
        return Err(Failure::format(format!(
            "column `{column}`: its pages hold {seen} values and the chunk says {total}"
        )));
    }
    Ok(())
}

// ---- assembling -------------------------------------------------------------------------

/// The levels of a leaf in a form assembly can use: `rep` and `def` filled out to one entry per
/// stored value, and the number of present values before each entry.
struct Levels<'a> {
    rep: Cow<'a, [u32]>,
    def: Cow<'a, [u32]>,
    ranks: Vec<u32>,
    max_def: u32,
    values: Column,
}

fn prepare(data: LeafData) -> Levels<'static> {
    let values = data.builder.finish();
    let entries = if data.def.is_empty() && data.rep.is_empty() {
        // A required, non-repeated leaf: one entry per value.
        match values.kind {
            Kind::I64 | Kind::Timestamp => values.ints.len(),
            Kind::F64 => values.floats.len(),
            Kind::Bool => values.flags.len(),
            Kind::Text => values.codes.len(),
            _ => values.offsets.len().saturating_sub(1),
        }
    } else {
        data.def.len().max(data.rep.len())
    };
    let rep: Vec<u32> = if data.rep.is_empty() {
        vec![0; entries]
    } else {
        data.rep
    };
    let def: Vec<u32> = if data.def.is_empty() {
        vec![data.max_def; entries]
    } else {
        data.def
    };
    let mut ranks = Vec::with_capacity(def.len());
    let mut present = 0u32;
    for level in &def {
        ranks.push(present);
        if *level == data.max_def {
            present += 1;
        }
    }
    Levels {
        rep: Cow::Owned(rep),
        def: Cow::Owned(def),
        ranks,
        max_def: data.max_def,
        values,
    }
}

/// The row of the top-level column that holds the `position`-th present value of a leaf: the rows start at the entries whose
/// repetition level is 0, and the present values are the entries at the leaf's maximum definition level.
fn top_row_of_value(leaf: &LeafData, position: usize) -> usize {
    if leaf.def.is_empty() && leaf.rep.is_empty() {
        return position;
    }
    let entries = leaf.def.len().max(leaf.rep.len());
    let mut present = 0usize;
    let mut row = 0usize;
    for entry in 0..entries {
        if leaf.rep.get(entry).copied().unwrap_or(0) == 0 && entry > 0 {
            row += 1;
        }
        if leaf.def.get(entry).copied().unwrap_or(leaf.max_def) == leaf.max_def {
            if present == position {
                return row;
            }
            present += 1;
        }
    }
    row
}

fn slots(levels: &Levels<'_>, r: u32, dr: u32) -> Vec<usize> {
    levels
        .rep
        .iter()
        .zip(levels.def.iter())
        .enumerate()
        .filter(|(_, (rep, def))| **rep <= r && **def >= dr)
        .map(|(entry, _)| entry)
        .collect()
}

/// How many of `inner` (ascending entries) fall in each `[outer[i], outer[i + 1])`, as offsets.
fn offsets(outer: &[usize], inner: &[usize]) -> Vec<i64> {
    let mut out = Vec::with_capacity(outer.len() + 1);
    out.push(0i64);
    let mut at = 0usize;
    for (row, start) in outer.iter().enumerate() {
        let stop = outer.get(row + 1).copied().unwrap_or(usize::MAX);
        let _ = start;
        while at < inner.len() && inner[at] < stop {
            at += 1;
        }
        out.push(at as i64);
    }
    out
}

fn malformed(name: &str) -> Failure {
    Failure::format(format!(
        "column `{name}`: the levels of its leaves do not agree on its structure"
    ))
}

fn leaf_column(node: &Node, levels: &Levels<'_>) -> Column {
    let rows = slots(levels, node.r, node.dr);
    let values = &levels.values;
    let mut out = Column::empty(&node.name, values.kind);
    let pick = |entry: &usize| levels.ranks[*entry] as usize;
    // A value the reader made missing (a NaN) is missing here too.
    out.valid = rows
        .iter()
        .map(|entry| {
            levels.def[*entry] == levels.max_def
                && values.valid.get(pick(entry)).copied().unwrap_or(true)
        })
        .collect();
    match values.kind {
        Kind::I64 | Kind::Timestamp => {
            out.ints = rows
                .iter()
                .zip(&out.valid)
                .map(|(entry, ok)| if *ok { values.ints[pick(entry)] } else { 0 })
                .collect();
            if matches!(values.kind, Kind::Timestamp | Kind::I64) {
                out.offsets = values.offsets.clone();
                if !values.codes.is_empty() {
                    out.codes = rows
                        .iter()
                        .zip(&out.valid)
                        .map(|(entry, ok)| if *ok { values.codes[pick(entry)] } else { 0 })
                        .collect();
                }
            }
        }
        Kind::F64 => {
            out.floats = rows
                .iter()
                .zip(&out.valid)
                .map(|(entry, ok)| if *ok { values.floats[pick(entry)] } else { 0.0 })
                .collect();
        }
        Kind::Bool => {
            out.flags = rows
                .iter()
                .zip(&out.valid)
                .map(|(entry, ok)| *ok && values.flags[pick(entry)])
                .collect();
        }
        Kind::Text => {
            out.codes = rows
                .iter()
                .zip(&out.valid)
                .map(|(entry, ok)| if *ok { values.codes[pick(entry)] } else { 0 })
                .collect();
            out.dictionary = values.dictionary.clone();
        }
        _ => {
            out.offsets.push(0);
            for (entry, ok) in rows.iter().zip(&out.valid) {
                if *ok {
                    let at = pick(entry);
                    let (from, to) = (values.offsets[at] as usize, values.offsets[at + 1] as usize);
                    out.data.extend_from_slice(&values.data[from..to]);
                }
                out.offsets.push(out.data.len() as i64);
            }
        }
    }
    out
}

fn assemble(node: &Node, leaves: &[Option<Levels<'_>>], base: usize) -> Result<Column, Failure> {
    let levels_of = |leaf: usize| -> &Levels<'_> {
        leaves[leaf - base]
            .as_ref()
            .expect("every leaf of a selected column is read")
    };
    match &node.kind {
        NodeKind::Leaf { leaf } => Ok(leaf_column(node, levels_of(*leaf))),
        NodeKind::Struct { children } => {
            let levels = levels_of(node.first_leaf);
            let rows = slots(levels, node.r, node.dr);
            let mut out = Column::empty(&node.name, Kind::Struct);
            out.valid = rows
                .iter()
                .map(|entry| levels.def[*entry] >= node.def)
                .collect();
            for child in children {
                let column = assemble(child, leaves, base)?;
                if column_len(&column) != rows.len() {
                    return Err(malformed(&node.name));
                }
                out.children.push(column);
            }
            Ok(out)
        }
        NodeKind::List { element, def_rep } => {
            let levels = levels_of(node.first_leaf);
            let outer = slots(levels, node.r, node.dr);
            let inner = slots(levels, node.r + 1, *def_rep);
            let mut out = Column::empty(&node.name, Kind::List);
            out.valid = outer
                .iter()
                .map(|entry| levels.def[*entry] >= node.def)
                .collect();
            out.offsets = offsets(&outer, &inner);
            let child = assemble(element, leaves, base)?;
            if column_len(&child) != inner.len() {
                return Err(malformed(&node.name));
            }
            out.children.push(child);
            Ok(out)
        }
        NodeKind::Map {
            key,
            value,
            def_rep,
        } => {
            let levels = levels_of(node.first_leaf);
            let outer = slots(levels, node.r, node.dr);
            let inner = slots(levels, node.r + 1, *def_rep);
            let mut out = Column::empty(&node.name, Kind::Map);
            out.valid = outer
                .iter()
                .map(|entry| levels.def[*entry] >= node.def)
                .collect();
            out.offsets = offsets(&outer, &inner);
            let keys = assemble(key, leaves, base)?;
            if column_len(&keys) != inner.len() {
                return Err(malformed(&node.name));
            }
            out.children.push(keys);
            let values = match value {
                Some(value) => {
                    let column = assemble(value, leaves, base)?;
                    if column_len(&column) != inner.len() {
                        return Err(malformed(&node.name));
                    }
                    column
                }
                None => {
                    // A map with keys and no values: every value is missing.
                    let mut column = Column::empty("value", Kind::Bool);
                    column.flags = vec![false; inner.len()];
                    column.valid = vec![false; inner.len()];
                    column
                }
            };
            out.children.push(values);
            Ok(out)
        }
    }
}

/// The number of rows of a column.
pub fn column_len(column: &Column) -> usize {
    column.valid.len()
}

/// Reads the column of one top-level field through its levels, across every row group.
#[allow(clippy::too_many_arguments)]
pub fn read_top(
    source: &mut Source<'_>,
    meta: &FileMetaData,
    layout: &Layout,
    crypto: Option<&FileCrypto>,
    top: &Top,
    arrow: &std::collections::HashMap<String, Vec<super::arrow_schema::Hint>>,
    meter: &mut Meter<'_>,
) -> Result<Column, Failure> {
    let node = tree(&meta.schema, layout, top)?;
    let mut wanted = Vec::new();
    leaves_of(&node, &mut wanted);
    let base = top.leaves.start;
    let mut data: Vec<Option<LeafData>> = (base..top.leaves.end).map(|_| None).collect();
    let mut convs = Vec::new();
    for &leaf_index in &wanted {
        let leaf = &layout.leaves[leaf_index];
        let element = &meta.schema[leaf.element];
        let conv = conversion(leaf, element)
            .map_err(|reason| Failure::unsupported(format!("column `{}`: {reason}", top.name)))?;
        convs.push((leaf_index, conv));
    }
    let total_rows = usize::try_from(meta.num_rows).unwrap_or(0);
    for (leaf_index, conv) in &convs {
        let name = meta.schema[layout.leaves[*leaf_index].element].name.clone();
        let _ = total_rows;
        data[*leaf_index - base] = Some(LeafData {
            rep: Vec::new(),
            def: Vec::new(),
            builder: {
                let mut builder = Builder::new(&name, conv.kind(), 0);
                builder.unit = conv.unit_code();
                if *conv == Conv::Signed64 {
                    if let Some(unit) = arrow
                        .get(top.name.as_str())
                        .filter(|hints| hints.len() == top.leaves.len())
                        .and_then(|hints| hints[*leaf_index - base].duration)
                    {
                        builder.unit = super::arrow_schema::DURATION_BASE + unit;
                    }
                }
                builder.defer_infinity = true;
                builder
            },
            max_def: layout.leaves[*leaf_index].max_def,
            conv: *conv,
        });
    }
    let mut charged = 0usize;
    for (group_index, group) in meta.row_groups.iter().enumerate() {
        if group.num_rows == 0 {
            continue;
        }
        for (leaf_index, _) in &convs {
            let chunk = &group.columns[*leaf_index];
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
            let row_group = group.ordinal.unwrap_or(group_index as i16);
            let (chunk_meta, key) =
                chunk_meta(chunk, crypto, row_group, *leaf_index as i16, &top.name)?;
            let leaf = &layout.leaves[*leaf_index];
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
            let entries = usize::try_from(chunk_meta.num_values).unwrap_or(0);
            let held = entries.saturating_mul(8);
            meter.take(held)?;
            charged += held;
            let slot = data[*leaf_index - base].as_mut().expect("set above");
            read_leaf_chunk(
                source,
                &chunk_meta,
                leaf,
                slot,
                key.as_ref(),
                meter,
                &top.name,
            )?;
        }
    }
    let mut prepared: Vec<Option<Levels<'static>>> = Vec::new();
    for slot in data {
        if let Some(leaf) = &slot {
            if let Some(position) = leaf.builder.first_infinity {
                return Err(value_error(
                    &top.name,
                    format!(
                        "row {} of the file (counting from 0) holds an infinity, which a float column cannot hold (read the other columns by naming them)",
                        top_row_of_value(leaf, position)
                    ),
                ));
            }
        }
        prepared.push(slot.map(prepare));
    }
    let column = assemble(&node, &prepared, base);
    meter.give(charged);
    let mut column = column?;
    column.name = top.name.clone();
    if column_len(&column) != total_rows {
        return Err(Failure::format(format!(
            "column `{}` has {} rows and the file has {total_rows}",
            top.name,
            column_len(&column)
        )));
    }
    meter.take(estimate(&column))?;
    Ok(column)
}

/// What an assembled column roughly holds, for the allocation budget.
fn estimate(column: &Column) -> usize {
    column.valid.len()
        + column.ints.len() * 8
        + column.floats.len() * 8
        + column.codes.len() * 8
        + column.flags.len()
        + column.offsets.len() * 8
        + column.data.len()
        + column.children.iter().map(estimate).sum::<usize>()
}
