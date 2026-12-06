//! Literal prefilters.

use crate::parse::Node;

#[derive(Debug, Default)]
pub struct Prefilter;

impl Prefilter {
    pub fn new(_node: &Node, _irregular: bool) -> Self {
        Prefilter
    }
}
