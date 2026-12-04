//! The encoder: a port of the reference algorithms (RFC 7932 leaves the encoder free).

pub mod backward_references;
pub mod backward_references_hq;
pub mod bit_cost;
pub mod bit_stream;
pub mod block_splitter;
pub mod cluster;
pub mod entropy;
pub mod fragment;
pub mod fragment_two_pass;
pub mod hasher;
pub mod literal_cost;
pub mod metablock;
pub mod static_dict;
pub mod stream;
pub mod util;
