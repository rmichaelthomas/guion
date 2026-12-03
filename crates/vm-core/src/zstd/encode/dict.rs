//! A dictionary as the encoder uses it: its content, and for the formatted kind the entropy
//! tables and repeat offsets it starts the first block from.

use std::sync::Arc;

use super::block::{Entropy, FseState, HufState, Repeat};
use crate::compress::CompressFailure;
use crate::zstd::decode::Dictionary;
use crate::zstd::entropy::{highbit32, HufCTable};
use crate::zstd::fse::FseEncoder;

pub struct EncDict {
    pub id: u32,
    pub content: Vec<u8>,
    /// Tables the first block may repeat; `None` for a raw-content dictionary.
    pub entropy: Option<Entropy>,
    pub reps: [u32; 3],
}

/// `Valid` only when the table gives every symbol up to `max_symbol` a nonzero count: a table
/// with a zero-probability symbol must be checked against each block before it is repeated.
fn norm_repeat(norm: &[i16], dict_max: usize, max_symbol: usize) -> Repeat {
    if dict_max < max_symbol || norm.iter().take(max_symbol + 1).any(|&count| count == 0) {
        Repeat::Check
    } else {
        Repeat::Valid
    }
}

impl EncDict {
    pub fn from_dictionary(dict: &Dictionary) -> Result<EncDict, CompressFailure> {
        let invalid = || {
            crate::compress::failure(
                "E_COMPRESS_ARGUMENT",
                "the zstd dictionary's entropy tables cannot be used for encoding",
            )
        };
        let entropy = match &dict.entropy {
            None => None,
            Some(tables) => {
                let weights = &tables.huf.weights;
                let (last, listed) = weights.split_last().ok_or_else(invalid)?;
                let _ = last;
                let table = HufCTable::from_weights(listed).ok_or_else(invalid)?;
                let all_symbols = weights.len() == 256 && weights.iter().all(|&w| w != 0);
                let huf = HufState {
                    table,
                    repeat: if all_symbols {
                        Repeat::Valid
                    } else {
                        Repeat::Check
                    },
                };
                let offcode_max = if dict.content.len() as u64 <= u64::from(u32::MAX) - (128 << 10)
                {
                    highbit32(dict.content.len() as u32 + (128 << 10)) as usize
                } else {
                    31
                };
                let fse = |norm: &[i16], log: u32, max_symbol: usize| FseState {
                    encoder: Some(Arc::new(FseEncoder::new(norm, log))),
                    repeat: norm_repeat(norm, norm.len() - 1, max_symbol),
                };
                Some(Entropy {
                    huf,
                    ll: fse(&tables.ll_norm, tables.ll_log, 35),
                    of: fse(&tables.of_norm, tables.of_log, offcode_max.min(31)),
                    ml: fse(&tables.ml_norm, tables.ml_log, 52),
                })
            }
        };
        Ok(EncDict {
            id: dict.id,
            content: dict.content.clone(),
            entropy,
            reps: dict.reps,
        })
    }

    pub fn parse(bytes: &[u8]) -> Result<EncDict, CompressFailure> {
        Self::from_dictionary(&Dictionary::parse(bytes)?)
    }
}
