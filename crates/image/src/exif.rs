//! Exif: the TIFF-shaped directory that JPEG, PNG, TIFF and WebP carry.

use crate::probe::exif_block;

const MAX_ENTRIES: usize = 1000;

struct Reader<'a> {
    data: &'a [u8],
    big: bool,
}

impl<'a> Reader<'a> {
    fn new(data: &'a [u8]) -> Option<Reader<'a>> {
        let big = match data.get(..4)? {
            b"II*\0" => false,
            b"MM\0*" => true,
            _ => return None,
        };
        Some(Reader { data, big })
    }

    fn u16(&self, at: usize) -> Option<u16> {
        let b = self.data.get(at..at.checked_add(2)?)?;
        let b = [b[0], b[1]];
        Some(if self.big {
            u16::from_be_bytes(b)
        } else {
            u16::from_le_bytes(b)
        })
    }

    fn u32(&self, at: usize) -> Option<u32> {
        let b = self.data.get(at..at.checked_add(4)?)?;
        let b = [b[0], b[1], b[2], b[3]];
        Some(if self.big {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    }

    /// The entries of the directory at `at`: (tag, type, count, where the value is).
    fn directory(&self, at: usize) -> Vec<(u16, u16, usize, usize)> {
        let count = usize::from(self.u16(at).unwrap_or(0)).min(MAX_ENTRIES);
        (0..count)
            .filter_map(|i| {
                let entry = at + 2 + i * 12;
                let (tag, kind) = (self.u16(entry)?, self.u16(entry + 2)?);
                let count = self.u32(entry + 4)? as usize;
                let size = match kind {
                    1 | 2 | 6 | 7 => 1,
                    3 | 8 => 2,
                    4 | 9 | 11 => 4,
                    5 | 10 | 12 => 8,
                    _ => return None,
                };
                let length = count.checked_mul(size)?;
                let value = if length <= 4 {
                    entry + 8
                } else {
                    self.u32(entry + 8)? as usize
                };
                (value.checked_add(length)? <= self.data.len()).then_some((tag, kind, count, value))
            })
            .collect()
    }

    fn text(&self, kind: u16, count: usize, at: usize) -> Option<String> {
        if kind == 2 {
            let bytes = self.data.get(at..at + count.min(4096))?;
            let text = String::from_utf8_lossy(bytes);
            return Some(text.trim_end_matches(['\0', ' ']).to_owned());
        }
        if matches!(kind, 1 | 7) && count > 16 {
            return None;
        }
        let one = |i: usize| -> Option<String> {
            Some(match kind {
                1 | 7 => self.data.get(at + i)?.to_string(),
                6 => (*self.data.get(at + i)? as i8).to_string(),
                3 => self.u16(at + i * 2)?.to_string(),
                8 => (self.u16(at + i * 2)? as i16).to_string(),
                4 => self.u32(at + i * 4)?.to_string(),
                9 => (self.u32(at + i * 4)? as i32).to_string(),
                5 => format!("{}/{}", self.u32(at + i * 8)?, self.u32(at + i * 8 + 4)?),
                10 => format!(
                    "{}/{}",
                    self.u32(at + i * 8)? as i32,
                    self.u32(at + i * 8 + 4)? as i32
                ),
                _ => return None,
            })
        };
        let found: Option<Vec<String>> = (0..count.min(64)).map(one).collect();
        Some(found?.join(" "))
    }
}

fn name(tag: u16, gps: bool) -> Option<&'static str> {
    if gps {
        return Some(match tag {
            1 => "GPSLatitudeRef",
            2 => "GPSLatitude",
            3 => "GPSLongitudeRef",
            4 => "GPSLongitude",
            5 => "GPSAltitudeRef",
            6 => "GPSAltitude",
            7 => "GPSTimeStamp",
            29 => "GPSDateStamp",
            _ => return None,
        });
    }
    Some(match tag {
        0x010E => "ImageDescription",
        0x010F => "Make",
        0x0110 => "Model",
        0x0112 => "Orientation",
        0x011A => "XResolution",
        0x011B => "YResolution",
        0x0128 => "ResolutionUnit",
        0x0131 => "Software",
        0x0132 => "DateTime",
        0x013B => "Artist",
        0x8298 => "Copyright",
        0x829A => "ExposureTime",
        0x829D => "FNumber",
        0x8822 => "ExposureProgram",
        0x8827 => "ISOSpeedRatings",
        0x9003 => "DateTimeOriginal",
        0x9004 => "DateTimeDigitized",
        0x9010 => "OffsetTime",
        0x9011 => "OffsetTimeOriginal",
        0x9201 => "ShutterSpeedValue",
        0x9202 => "ApertureValue",
        0x9204 => "ExposureBiasValue",
        0x9207 => "MeteringMode",
        0x9209 => "Flash",
        0x920A => "FocalLength",
        0x9291 => "SubSecTimeOriginal",
        0xA002 => "PixelXDimension",
        0xA003 => "PixelYDimension",
        0xA405 => "FocalLengthIn35mmFilm",
        0xA433 => "LensMake",
        0xA434 => "LensModel",
        _ => return None,
    })
}

/// The named tags of the first directory and of the Exif and GPS directories it points to.
pub fn exif_tags(data: &[u8]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let Some(reader) = exif_block(data).and_then(Reader::new) else {
        return out;
    };
    let Some(first) = reader.u32(4) else {
        return out;
    };
    let mut waiting = vec![(first as usize, false)];
    let mut read = 0;
    while let Some((at, gps)) = waiting.pop() {
        read += 1;
        if read > 3 {
            break;
        }
        for (tag, kind, count, value) in reader.directory(at) {
            if !gps && matches!(tag, 0x8769 | 0x8825) {
                if let Some(to) = reader.u32(value) {
                    waiting.push((to as usize, tag == 0x8825));
                }
                continue;
            }
            if let (Some(name), Some(text)) = (name(tag, gps), reader.text(kind, count, value)) {
                if !out.iter().any(|(n, _)| n == name) {
                    out.push((name.to_owned(), text));
                }
            }
        }
    }
    out
}

/// 1 to 8; 1 when the file does not say.
pub fn orientation(data: &[u8]) -> u16 {
    let find = || {
        let reader = Reader::new(exif_block(data)?)?;
        let first = reader.u32(4)? as usize;
        let (_, kind, _, at) = reader
            .directory(first)
            .into_iter()
            .find(|e| e.0 == 0x0112)?;
        match kind {
            3 => reader.u16(at),
            4 => reader.u32(at).map(|v| v as u16),
            _ => None,
        }
    };
    find().filter(|v| (1..=8).contains(v)).unwrap_or(1)
}
