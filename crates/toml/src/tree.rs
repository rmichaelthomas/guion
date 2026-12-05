//! The parsed form of a document: every table, key and value with where it sits in the text.

use crate::datetime::Datetime;
use std::collections::HashMap;

/// A half-open byte range of the source text.
pub(crate) type Span = (usize, usize);

#[derive(Clone, Debug)]
pub(crate) enum Scalar {
    Str(String),
    Int(i64),
    Float(f64),
    Bool(bool),
    Date(Datetime),
}

/// How a table came to exist, which decides what may be added to it later.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Origin {
    Root,
    /// Written as `[a.b]` or `[[a.b]]`.
    Header,
    /// Made only because a longer header passes through it.
    Implicit,
    /// Made by a dotted key such as `a.b = 1`.
    Dotted,
    /// Written as `{ ... }`.
    Inline,
}

#[derive(Clone, Debug)]
pub(crate) struct Node {
    /// Scalars, arrays and inline tables: the text of the value.
    pub span: Span,
    pub body: Body,
}

#[derive(Clone, Debug)]
pub(crate) enum Body {
    Scalar(Scalar),
    Array(Vec<Node>),
    Table(Table),
    /// An array of tables written with `[[name]]` headers.
    Aot(Vec<Table>),
}

#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub key: String,
    /// The line or lines of the statement that wrote this key (for a key in an inline table: `key = value`).
    pub line: Span,
    pub node: Node,
}

const INDEX_FROM: usize = 8;

#[derive(Clone, Debug)]
pub(crate) struct Table {
    pub origin: Origin,
    pub entries: Vec<Entry>,
    index: Option<HashMap<String, usize>>,
    /// The `[a.b]` or `[[a.b]]` text, brackets included.
    pub header: Span,
    /// Where a new key-value line goes: the end of the last key-value line of this table in the text.
    pub body_end: usize,
    /// For a table made by dotted keys: the key text as written, up to this table's own key.
    pub prefix: String,
    /// The text of this table's own key as written in the header (or dotted key) that made it.
    pub key_text: String,
}

impl Table {
    pub fn new(origin: Origin) -> Table {
        Table {
            origin,
            entries: Vec::new(),
            index: None,
            header: (0, 0),
            body_end: 0,
            prefix: String::new(),
            key_text: String::new(),
        }
    }

    pub fn find(&self, key: &str) -> Option<usize> {
        match &self.index {
            Some(index) => index.get(key).copied(),
            None => self.entries.iter().position(|entry| entry.key == key),
        }
    }

    pub fn push(&mut self, entry: Entry) -> usize {
        let position = self.entries.len();
        if let Some(index) = &mut self.index {
            index.insert(entry.key.clone(), position);
        }
        self.entries.push(entry);
        if self.index.is_none() && self.entries.len() > INDEX_FROM {
            self.index = Some(
                self.entries
                    .iter()
                    .enumerate()
                    .map(|(position, entry)| (entry.key.clone(), position))
                    .collect(),
            );
        }
        position
    }
}
