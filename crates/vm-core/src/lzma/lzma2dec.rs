//! The LZMA2 container: a sequence of chunks, each stored or LZMA-compressed, that may reset
//! the dictionary, the coder state or the properties. This reads one chunk at a time.

use super::decode::{corrupt, LzmaDecoder, Stop, Window};
use super::model::Props;
use super::rangedec::RangeDecoder;
use super::source::Source;
use crate::compress::{limit_failure, CompressFailure};

pub enum Event {
    /// A chunk was decoded.
    Chunk,
    /// The end marker (a zero control byte) was read.
    End,
}

pub struct Lzma2Decoder {
    pub dict_size: usize,
    lz: Option<LzmaDecoder>,
    need_dict_reset: bool,
    need_props: bool,
}

/// The dictionary size an LZMA2 property byte stands for.
pub fn dict_size_from_prop(prop: u8) -> Option<u32> {
    match prop {
        40 => Some(0xffff_ffff),
        0..=39 => Some((2 | u32::from(prop & 1)) << (prop / 2 + 11)),
        _ => None,
    }
}

impl Lzma2Decoder {
    pub fn new(dict_size: usize) -> Lzma2Decoder {
        Lzma2Decoder {
            dict_size,
            lz: None,
            need_dict_reset: true,
            need_props: true,
        }
    }

    /// Reads the next chunk from `src`, appending its output to `vec`. `produced_before` counts
    /// the output already delivered before `vec[0]`, and `limit` bounds all of it. Returns the
    /// event and how many compressed bytes the chunk took.
    pub fn next_chunk<S: Source>(
        &mut self,
        src: &mut S,
        vec: &mut Vec<u8>,
        win: &mut Window,
        produced_before: u64,
        limit: u64,
    ) -> Result<(Event, u64), CompressFailure> {
        let control = src.take(1)?[0];
        if control == 0 {
            return Ok((Event::End, 1));
        }
        let reset_dict = control == 1 || control >= 0xe0;
        if reset_dict {
            self.need_dict_reset = false;
            self.need_props = true;
        } else if self.need_dict_reset {
            return Err(corrupt("the first chunk does not reset the dictionary"));
        }
        let room = limit.saturating_sub(produced_before.min(limit));
        if control >= 0x80 {
            let head = src.take(4)?;
            let unc = (usize::from(control & 0x1f) << 16
                | usize::from(head[0]) << 8
                | usize::from(head[1]))
                + 1;
            let comp = (usize::from(head[2]) << 8 | usize::from(head[3])) + 1;
            let mut consumed = 5u64;
            if control >= 0xe0 {
                *win = Window::reset_at(vec.len(), self.dict_size);
            }
            if control >= 0xc0 {
                let byte = src.take(1)?[0];
                consumed += 1;
                let props = match Props::from_byte(byte) {
                    Some(props) if props.lc + props.lp <= 4 => props,
                    _ => return Err(corrupt("a chunk sets invalid LZMA properties")),
                };
                match &mut self.lz {
                    Some(lz) => lz.set_props(props),
                    None => self.lz = Some(LzmaDecoder::new(props)),
                }
                self.need_props = false;
            } else if self.need_props {
                return Err(corrupt("a chunk needs properties and does not set them"));
            } else if control >= 0xa0 {
                if let Some(lz) = &mut self.lz {
                    lz.reset_state();
                }
            }
            let lz = match &mut self.lz {
                Some(lz) => lz,
                None => return Err(corrupt("a chunk needs properties and does not set them")),
            };
            if unc as u64 > room.saturating_sub(vec.len() as u64) {
                return Err(limit_failure(limit));
            }
            let data = src.take(comp)?;
            consumed += comp as u64;
            let mut rc = match RangeDecoder::new(data) {
                Some(Ok(rc)) => rc,
                _ => return Err(corrupt("a chunk's range coder does not start")),
            };
            let target = vec.len() + unc;
            vec.reserve(unc);
            let stop = lz.decode(&mut rc, vec, win, target, usize::MAX, room, false)?;
            if stop != Stop::Target || !rc.finished() {
                return Err(corrupt("a chunk's compressed size does not match its data"));
            }
            return Ok((Event::Chunk, consumed));
        }
        if control > 2 {
            return Err(corrupt("a chunk has a reserved control byte"));
        }
        let head = src.take(2)?;
        let size = (usize::from(head[0]) << 8 | usize::from(head[1])) + 1;
        if reset_dict {
            *win = Window::reset_at(vec.len(), self.dict_size);
        }
        if size as u64 > room.saturating_sub(vec.len() as u64) {
            return Err(limit_failure(limit));
        }
        let data = src.take(size)?;
        vec.extend_from_slice(data);
        Ok((Event::Chunk, 3 + size as u64))
    }
}
