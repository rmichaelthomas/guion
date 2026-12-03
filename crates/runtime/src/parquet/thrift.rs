//! The Thrift compact protocol, as much of it as Parquet's footer and page headers use: field
//! headers with delta ids, zigzag varints, binary and string, lists and sets in the short and
//! long size forms, maps, nested structs and booleans carried in the field type.
//!
//! The reader is bounded. Structs nest at most [`MAX_DEPTH`] deep, and every list or binary
//! length is checked against the bytes that remain before anything is allocated. Every
//! violation is a [`ThriftError`], never a panic.

use std::fmt;

/// Struct, list and map nesting the reader will follow.
pub const MAX_DEPTH: u32 = 64;

pub const T_STOP: u8 = 0;
pub const T_TRUE: u8 = 1;
pub const T_FALSE: u8 = 2;
pub const T_BYTE: u8 = 3;
pub const T_I16: u8 = 4;
pub const T_I32: u8 = 5;
pub const T_I64: u8 = 6;
pub const T_DOUBLE: u8 = 7;
pub const T_BINARY: u8 = 8;
pub const T_LIST: u8 = 9;
pub const T_SET: u8 = 10;
pub const T_MAP: u8 = 11;
pub const T_STRUCT: u8 = 12;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ThriftError(pub String);

impl fmt::Display for ThriftError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ThriftError {}

pub type Result<T> = std::result::Result<T, ThriftError>;

fn error<T>(message: impl Into<String>) -> Result<T> {
    Err(ThriftError(message.into()))
}

pub struct Reader<'a> {
    data: &'a [u8],
    position: usize,
    depth: u32,
}

/// A field header: the field id and its compact type (1 and 2 are the two booleans).
#[derive(Clone, Copy, Debug)]
pub struct FieldHeader {
    pub id: i16,
    pub kind: u8,
}

impl<'a> Reader<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            position: 0,
            depth: 0,
        }
    }

    pub fn position(&self) -> usize {
        self.position
    }

    pub fn remaining(&self) -> usize {
        self.data.len() - self.position
    }

    pub fn byte(&mut self) -> Result<u8> {
        match self.data.get(self.position) {
            Some(&byte) => {
                self.position += 1;
                Ok(byte)
            }
            None => error("the Thrift data ends early"),
        }
    }

    pub fn varint(&mut self) -> Result<u64> {
        let mut value = 0u64;
        for shift in (0..70).step_by(7) {
            let byte = self.byte()?;
            if shift == 63 && byte > 1 {
                return error("a Thrift varint is longer than 64 bits");
            }
            value |= u64::from(byte & 0x7f) << shift;
            if byte & 0x80 == 0 {
                return Ok(value);
            }
        }
        error("a Thrift varint is longer than ten bytes")
    }

    pub fn zigzag(&mut self) -> Result<i64> {
        let raw = self.varint()?;
        Ok(((raw >> 1) as i64) ^ -((raw & 1) as i64))
    }

    pub fn i16(&mut self) -> Result<i16> {
        i16::try_from(self.zigzag()?).or_else(|_| error("a Thrift i16 is out of range"))
    }

    pub fn i32(&mut self) -> Result<i32> {
        i32::try_from(self.zigzag()?).or_else(|_| error("a Thrift i32 is out of range"))
    }

    pub fn i64(&mut self) -> Result<i64> {
        self.zigzag()
    }

    pub fn double(&mut self) -> Result<f64> {
        let bytes = self.take(8)?;
        Ok(f64::from_le_bytes(bytes.try_into().expect("eight bytes")))
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8]> {
        if count > self.remaining() {
            return error("a Thrift length runs past the end of the data");
        }
        let slice = &self.data[self.position..self.position + count];
        self.position += count;
        Ok(slice)
    }

    /// A binary or string value. The length is checked against what remains first.
    pub fn binary(&mut self) -> Result<&'a [u8]> {
        let length = self.varint()?;
        let length =
            usize::try_from(length).or_else(|_| error("a Thrift binary length does not fit"))?;
        self.take(length)
    }

    pub fn string(&mut self) -> Result<String> {
        let bytes = self.binary()?;
        String::from_utf8(bytes.to_vec()).or_else(|_| error("a Thrift string is not UTF-8"))
    }

    /// Reads the header of the next field of the struct whose last field id was `last`. `None`
    /// is the struct's stop byte.
    pub fn field(&mut self, last: i16) -> Result<Option<FieldHeader>> {
        let byte = self.byte()?;
        if byte == 0 {
            return Ok(None);
        }
        let kind = byte & 0x0f;
        if kind > T_STRUCT {
            return error(format!("an unknown Thrift field type {kind}"));
        }
        let delta = i16::from(byte >> 4);
        let id = if delta == 0 {
            self.i16()?
        } else {
            last.checked_add(delta)
                .ok_or_else(|| ThriftError("a Thrift field id overflows".into()))?
        };
        Ok(Some(FieldHeader { id, kind }))
    }

    /// The element type and length of a list or set. The length is checked against the bytes
    /// that remain, since every element takes at least one.
    pub fn list_header(&mut self) -> Result<(u8, usize)> {
        let byte = self.byte()?;
        let kind = byte & 0x0f;
        if kind == 0 || kind > T_STRUCT {
            return error(format!("an unknown Thrift list element type {kind}"));
        }
        let mut size = usize::from(byte >> 4);
        if size == 15 {
            size = usize::try_from(self.varint()?)
                .or_else(|_| error("a Thrift list length does not fit"))?;
        }
        if size > self.remaining() {
            return error("a Thrift list is longer than the data that remains");
        }
        Ok((kind, size))
    }

    /// Opens a struct nested in the current one; every call must be paired with `leave`.
    pub fn enter(&mut self) -> Result<()> {
        if self.depth >= MAX_DEPTH {
            return error(format!("Thrift structs nest more than {MAX_DEPTH} deep"));
        }
        self.depth += 1;
        Ok(())
    }

    pub fn leave(&mut self) {
        self.depth = self.depth.saturating_sub(1);
    }

    /// Reads a boolean list element or other standalone boolean (one byte).
    pub fn bool_element(&mut self) -> Result<bool> {
        match self.byte()? {
            1 => Ok(true),
            0 | 2 => Ok(false),
            other => error(format!("a Thrift boolean has the value {other}")),
        }
    }

    /// Skips a value of compact type `kind`.
    pub fn skip(&mut self, kind: u8) -> Result<()> {
        match kind {
            T_TRUE | T_FALSE => Ok(()),
            T_BYTE => self.byte().map(|_| ()),
            T_I16 | T_I32 | T_I64 => self.varint().map(|_| ()),
            T_DOUBLE => self.take(8).map(|_| ()),
            T_BINARY => self.binary().map(|_| ()),
            T_LIST | T_SET => {
                let (element, size) = self.list_header()?;
                self.enter()?;
                for _ in 0..size {
                    if element == T_TRUE || element == T_FALSE {
                        self.byte()?;
                    } else {
                        self.skip(element)?;
                    }
                }
                self.leave();
                Ok(())
            }
            T_MAP => {
                let size = usize::try_from(self.varint()?)
                    .or_else(|_| error("a Thrift map length does not fit"))?;
                if size == 0 {
                    return Ok(());
                }
                let types = self.byte()?;
                let (key, value) = (types >> 4, types & 0x0f);
                if key == 0 || key > T_STRUCT || value == 0 || value > T_STRUCT {
                    return error("a Thrift map has an unknown key or value type");
                }
                // Each entry takes at least two bytes unless both are booleans or empty structs.
                if size > self.remaining() {
                    return error("a Thrift map is longer than the data that remains");
                }
                self.enter()?;
                for _ in 0..size {
                    for element in [key, value] {
                        if element == T_TRUE || element == T_FALSE {
                            self.byte()?;
                        } else {
                            self.skip(element)?;
                        }
                    }
                }
                self.leave();
                Ok(())
            }
            T_STRUCT => {
                self.enter()?;
                let mut last = 0;
                while let Some(header) = self.field(last)? {
                    self.skip(header.kind)?;
                    last = header.id;
                }
                self.leave();
                Ok(())
            }
            other => error(format!("an unknown Thrift type {other}")),
        }
    }
}

/// Writes compact-protocol structs. Field ids within a struct must rise.
#[derive(Default)]
pub struct Writer {
    pub buffer: Vec<u8>,
    last_ids: Vec<i16>,
    last: i16,
}

impl Writer {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn varint(&mut self, mut value: u64) {
        while value >= 0x80 {
            self.buffer.push((value & 0x7f) as u8 | 0x80);
            value >>= 7;
        }
        self.buffer.push(value as u8);
    }

    pub fn zigzag(&mut self, value: i64) {
        self.varint(((value << 1) ^ (value >> 63)) as u64);
    }

    fn header(&mut self, id: i16, kind: u8) {
        let delta = id - self.last;
        if (1..=15).contains(&delta) {
            self.buffer.push(((delta as u8) << 4) | kind);
        } else {
            self.buffer.push(kind);
            self.zigzag(i64::from(id));
        }
        self.last = id;
    }

    pub fn begin_struct(&mut self) {
        self.last_ids.push(self.last);
        self.last = 0;
    }

    pub fn end_struct(&mut self) {
        self.buffer.push(0);
        self.last = self.last_ids.pop().unwrap_or(0);
    }

    pub fn field_struct(&mut self, id: i16) {
        self.header(id, T_STRUCT);
        self.begin_struct();
    }

    pub fn field_bool(&mut self, id: i16, value: bool) {
        self.header(id, if value { T_TRUE } else { T_FALSE });
    }

    pub fn field_i16(&mut self, id: i16, value: i16) {
        self.header(id, T_I16);
        self.zigzag(i64::from(value));
    }

    pub fn field_i32(&mut self, id: i16, value: i32) {
        self.header(id, T_I32);
        self.zigzag(i64::from(value));
    }

    pub fn field_i64(&mut self, id: i16, value: i64) {
        self.header(id, T_I64);
        self.zigzag(value);
    }

    pub fn field_binary(&mut self, id: i16, value: &[u8]) {
        self.header(id, T_BINARY);
        self.varint(value.len() as u64);
        self.buffer.extend_from_slice(value);
    }

    /// Starts a list field of `size` elements of compact type `kind`; the caller writes the
    /// elements (a struct element with `begin_struct` and `end_struct`).
    pub fn field_list(&mut self, id: i16, kind: u8, size: usize) {
        self.header(id, T_LIST);
        if size < 15 {
            self.buffer.push(((size as u8) << 4) | kind);
        } else {
            self.buffer.push(0xf0 | kind);
            self.varint(size as u64);
        }
    }

    pub fn element_i32(&mut self, value: i32) {
        self.zigzag(i64::from(value));
    }

    pub fn element_binary(&mut self, value: &[u8]) {
        self.varint(value.len() as u64);
        self.buffer.extend_from_slice(value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zigzag_varints_round_trip() {
        for value in [0i64, 1, -1, 63, -64, 64, 300, -300, i64::MAX, i64::MIN] {
            let mut writer = Writer::new();
            writer.zigzag(value);
            assert_eq!(Reader::new(&writer.buffer).zigzag().unwrap(), value);
        }
    }

    #[test]
    fn a_struct_round_trips_with_long_and_short_field_headers() {
        let mut writer = Writer::new();
        writer.begin_struct();
        writer.field_i32(1, 7);
        writer.field_bool(2, true);
        writer.field_binary(40, b"abc");
        writer.field_list(41, T_I32, 20);
        for value in 0..20 {
            writer.element_i32(value);
        }
        writer.end_struct();
        let mut reader = Reader::new(&writer.buffer);
        let first = reader.field(0).unwrap().unwrap();
        assert_eq!((first.id, first.kind), (1, T_I32));
        assert_eq!(reader.i32().unwrap(), 7);
        let second = reader.field(1).unwrap().unwrap();
        assert_eq!((second.id, second.kind), (2, T_TRUE));
        let third = reader.field(2).unwrap().unwrap();
        assert_eq!(third.id, 40);
        assert_eq!(reader.binary().unwrap(), b"abc");
        let fourth = reader.field(40).unwrap().unwrap();
        reader.skip(fourth.kind).unwrap();
        assert!(reader.field(41).unwrap().is_none());
        assert_eq!(reader.remaining(), 0);
    }

    #[test]
    fn hostile_lengths_and_depth_are_errors() {
        // A binary that claims a gigabyte.
        assert!(Reader::new(&[0x80, 0x80, 0x80, 0x80, 0x04])
            .binary()
            .is_err());
        // A list that claims more elements than there are bytes.
        assert!(Reader::new(&[0xf5, 0xff, 0xff, 0x7f])
            .list_header()
            .is_err());
        // Deeply nested structs.
        let nested = vec![0x1c; 200];
        assert!(Reader::new(&nested).skip(T_STRUCT).is_err());
    }
}
