//! Strict DAG-CBOR decoding: the inverse of [`crate::dagcbor_encode`].
//!
//! The defining property: for every input, either decoding fails, or encoding the decoded value
//! gives back exactly the input bytes. Every refusal below exists to make that true, so a value
//! never has two accepted encodings. Refused, with `E_DAGCBOR_DECODE` and the offset of the first
//! offending byte:
//!
//! 1. an integer, length or tag argument not in its shortest form;
//! 2. indefinite lengths (additional information 31) and the break byte;
//! 3. map keys that are not text strings, keys out of the encoder's order (encoded length, then
//!    bytes), and duplicate keys;
//! 4. any tag other than 42, and tag 42 around anything but a byte string of `0x00` followed by a
//!    CID the encoder accepts (bignum tags 2 and 3 included);
//! 5. floats other than 64-bit, NaN and the infinities;
//! 6. simple values other than `false`, `true` and `null` (`undefined` included);
//! 7. text strings that are not valid UTF-8;
//! 8. trailing bytes after the first complete item, empty input and truncated input;
//! 9. nesting deeper than the encoder's limit of 128;
//! 10. a map that has a `"/"` key at all. In the JSON form `"/"` marks a CID link or a byte string,
//!     so a plain CBOR map with that key would decode to a value the encoder writes differently.
//!
//! Output shapes mirror the encoder: an integer is a JSON number spelled as an integer, a float is
//! a JSON number with a point or an exponent (the shortest text that reads back as the same bits,
//! `-0.0` included), a byte string is `{"/": {"bytes": "<padded standard base64>"}}` and a CID link
//! is `{"/": "b<base32 lower CID>"}`.

use crate::dagcbor::{check_cid_bytes, MAX_DEPTH};
use crate::CryptoError;
use guion_json::{Map, Number, Value};

fn refuse(at: usize, message: impl Into<String>) -> CryptoError {
    CryptoError::new("E_DAGCBOR_DECODE", format!("byte {at}: {}", message.into()))
}

/// Decodes canonical DAG-CBOR into a JSON value, refusing every non-canonical input.
pub fn dagcbor_decode(data: &[u8]) -> Result<Value, CryptoError> {
    if data.is_empty() {
        return Err(refuse(0, "the input is empty"));
    }
    let mut reader = Reader { data, at: 0 };
    let value = reader.item(0)?;
    if reader.at != data.len() {
        return Err(refuse(
            reader.at,
            "trailing bytes after the first complete item",
        ));
    }
    Ok(value)
}

struct Reader<'a> {
    data: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn take(&mut self, count: usize) -> Result<&[u8], CryptoError> {
        let end = self
            .at
            .checked_add(count)
            .filter(|end| *end <= self.data.len())
            .ok_or_else(|| refuse(self.data.len(), "the input ends inside an item"))?;
        let slice = &self.data[self.at..end];
        self.at = end;
        Ok(slice)
    }

    fn byte(&mut self) -> Result<u8, CryptoError> {
        Ok(self.take(1)?[0])
    }

    /// Reads an item head, returning (major type, argument). Refuses non-shortest arguments,
    /// reserved additional information and indefinite lengths. Major type 7 is left to the caller.
    fn head(&mut self) -> Result<(u8, u8, u64, usize), CryptoError> {
        let start = self.at;
        let initial = self.byte()?;
        let major = initial >> 5;
        let info = initial & 0x1f;
        let argument = match info {
            0..=23 => u64::from(info),
            24 => {
                let value = u64::from(self.byte()?);
                if value < 24 && major != 7 {
                    return Err(refuse(start, "an argument is not in its shortest form"));
                }
                value
            }
            25 => {
                let bytes = self.take(2)?;
                let value = u64::from(u16::from_be_bytes([bytes[0], bytes[1]]));
                if value <= 0xff && major != 7 {
                    return Err(refuse(start, "an argument is not in its shortest form"));
                }
                value
            }
            26 => {
                let bytes = self.take(4)?;
                let value = u64::from(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]));
                if value <= 0xffff && major != 7 {
                    return Err(refuse(start, "an argument is not in its shortest form"));
                }
                value
            }
            27 => {
                let bytes = self.take(8)?;
                let mut word = [0u8; 8];
                word.copy_from_slice(bytes);
                let value = u64::from_be_bytes(word);
                if value <= 0xffff_ffff && major != 7 {
                    return Err(refuse(start, "an argument is not in its shortest form"));
                }
                value
            }
            31 => {
                return Err(refuse(
                    start,
                    if initial == 0xff {
                        "a break byte outside an indefinite-length item"
                    } else {
                        "indefinite lengths are not DAG-CBOR"
                    },
                ))
            }
            _ => return Err(refuse(start, "additional information 28 to 30 is reserved")),
        };
        Ok((major, info, argument, start))
    }

    /// A length argument as a count of items or bytes that can still fit in the input.
    fn length(&self, argument: u64, start: usize) -> Result<usize, CryptoError> {
        usize::try_from(argument)
            .ok()
            .filter(|count| *count <= self.data.len() - self.at)
            .ok_or_else(|| refuse(start, "a length runs past the end of the input"))
    }

    fn item(&mut self, depth: usize) -> Result<Value, CryptoError> {
        let (major, info, argument, start) = self.head()?;
        if depth > MAX_DEPTH {
            return Err(refuse(
                start,
                format!("the value is nested deeper than {MAX_DEPTH} levels"),
            ));
        }
        match major {
            0 => Ok(Value::Number(
                Number::from_u128(u128::from(argument)).expect("an integer is a number"),
            )),
            1 => Ok(Value::Number(
                Number::from_i128(-1 - i128::from(argument)).expect("an integer is a number"),
            )),
            2 => {
                let count = self.length(argument, start)?;
                let bytes = self.take(count)?;
                Ok(bytes_value(bytes))
            }
            3 => {
                let count = self.length(argument, start)?;
                let text_at = self.at;
                let bytes = self.take(count)?;
                let text = std::str::from_utf8(bytes).map_err(|error| {
                    refuse(
                        text_at + error.valid_up_to(),
                        "a text string is not valid UTF-8",
                    )
                })?;
                Ok(Value::String(text.to_owned()))
            }
            4 => {
                let count = self.length(argument, start)?;
                let mut items = Vec::with_capacity(count);
                for _ in 0..count {
                    items.push(self.item(depth + 1)?);
                }
                Ok(Value::Array(items))
            }
            5 => {
                let count = self.length(argument, start)?;
                let mut map = Map::new();
                let mut previous: Option<(usize, usize)> = None;
                for _ in 0..count {
                    let key_start = self.at;
                    let (key_major, _, key_len, _) = self.head()?;
                    if key_major != 3 {
                        return Err(refuse(key_start, "a map key is not a text string"));
                    }
                    let key_len = self.length(key_len, key_start)?;
                    let key_bytes_at = self.at;
                    let key_bytes = self.take(key_len)?;
                    let key = std::str::from_utf8(key_bytes)
                        .map_err(|error| {
                            refuse(
                                key_bytes_at + error.valid_up_to(),
                                "a map key is not valid UTF-8",
                            )
                        })?
                        .to_owned();
                    let encoded = (key_start, self.at);
                    if let Some(before) = previous {
                        let a = &self.data[before.0..before.1];
                        let b = &self.data[encoded.0..encoded.1];
                        let order = a.len().cmp(&b.len()).then_with(|| a.cmp(b));
                        match order {
                            std::cmp::Ordering::Less => {}
                            std::cmp::Ordering::Equal => {
                                return Err(refuse(key_start, "a map key is repeated"))
                            }
                            std::cmp::Ordering::Greater => return Err(refuse(
                                key_start,
                                "map keys are not in canonical order (encoded length, then bytes)",
                            )),
                        }
                    }
                    if key == "/" {
                        return Err(refuse(
                            key_start,
                            "a map with a \"/\" key cannot be told apart from a link in JSON",
                        ));
                    }
                    previous = Some(encoded);
                    let value = self.item(depth + 1)?;
                    map.insert(key, value);
                }
                Ok(Value::Object(map))
            }
            6 => {
                if argument != 42 {
                    return Err(refuse(
                        start,
                        format!("tag {argument} is not DAG-CBOR (only tag 42)"),
                    ));
                }
                let content_start = self.at;
                let (content_major, _, content_len, _) = self.head()?;
                if content_major != 2 {
                    return Err(refuse(content_start, "tag 42 must hold a byte string"));
                }
                let count = self.length(content_len, content_start)?;
                let bytes = self.take(count)?;
                if bytes.first() != Some(&0x00) {
                    return Err(refuse(
                        content_start,
                        "a CID link must start with the byte 0x00",
                    ));
                }
                check_cid_bytes(&bytes[1..]).map_err(|_| {
                    refuse(content_start, "tag 42 does not hold a well-formed CIDv1")
                })?;
                let mut link = Map::new();
                link.insert(
                    "/".to_owned(),
                    Value::String(format!("b{}", base32_lower_encode(&bytes[1..]))),
                );
                Ok(Value::Object(link))
            }
            _ => match (info, argument) {
                (20, _) => Ok(Value::Bool(false)),
                (21, _) => Ok(Value::Bool(true)),
                (22, _) => Ok(Value::Null),
                (23, _) => Err(refuse(start, "undefined is not DAG-CBOR")),
                (27, bits) => {
                    let float = f64::from_bits(bits);
                    if !float.is_finite() {
                        return Err(refuse(start, "NaN and the infinities are not DAG-CBOR"));
                    }
                    Ok(Value::Number(
                        Number::from_f64(float).expect("a finite float is a number"),
                    ))
                }
                (25, _) | (26, _) => Err(refuse(start, "only 64-bit floats are DAG-CBOR")),
                _ => Err(refuse(
                    start,
                    "a simple value other than false, true and null",
                )),
            },
        }
    }
}

fn bytes_value(bytes: &[u8]) -> Value {
    let mut inner = Map::new();
    inner.insert(
        "bytes".to_owned(),
        Value::String(crate::age::base64_encode(bytes, true)),
    );
    let mut outer = Map::new();
    outer.insert("/".to_owned(), Value::Object(inner));
    Value::Object(outer)
}

fn base32_lower_encode(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut out = String::with_capacity(bytes.len().div_ceil(5) * 8);
    let (mut buffer, mut bits) = (0u32, 0u32);
    for byte in bytes {
        buffer = (buffer << 8) | u32::from(*byte);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(ALPHABET[((buffer >> bits) & 31) as usize] as char);
        }
        buffer &= (1 << bits) - 1;
    }
    if bits > 0 {
        out.push(ALPHABET[((buffer << (5 - bits)) & 31) as usize] as char);
    }
    out
}
