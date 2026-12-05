//! A parsed document that remembers its text: reads by path, and (in `edit.rs`) edits that leave every
//! byte they do not touch as it was.

use crate::datetime::{Datetime, DatetimeKind};
use crate::error::Error;
use crate::parse;
use crate::tree::{Body, Node, Scalar, Table};
use crate::value::{self, Value};
use crate::Version;

/// A document: the text as written, and what it says.
#[derive(Clone, Debug)]
pub struct Document {
    pub(crate) source: String,
    pub(crate) version: Version,
    pub(crate) root: Table,
    pub(crate) first_header: Option<usize>,
    /// Set while an edit writes a table or an array of tables as an inline value.
    pub(crate) inline: bool,
}

/// The kind of a value in a document.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    String,
    Integer,
    Float,
    Boolean,
    OffsetDateTime,
    LocalDateTime,
    LocalDate,
    LocalTime,
    Array,
    /// A table written with a header, with dotted keys or implied by a longer header.
    Table,
    InlineTable,
    ArrayOfTables,
}

impl Kind {
    /// The name `toml-test` and the `std:toml` library give the kind.
    pub fn name(self) -> &'static str {
        match self {
            Kind::String => "string",
            Kind::Integer => "integer",
            Kind::Float => "float",
            Kind::Boolean => "bool",
            Kind::OffsetDateTime => "datetime",
            Kind::LocalDateTime => "datetime-local",
            Kind::LocalDate => "date-local",
            Kind::LocalTime => "time-local",
            Kind::Array => "array",
            Kind::Table => "table",
            Kind::InlineTable => "inline-table",
            Kind::ArrayOfTables => "array-of-tables",
        }
    }
}

/// How a path is read: through tables only, or through arrays as well (a decimal segment is a position).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Paths {
    Tables,
    Indexed,
}

#[derive(Clone, Copy)]
pub(crate) enum Ref<'d> {
    Table(&'d Table),
    Node(&'d Node),
}

/// One value of a document.
#[derive(Clone, Copy)]
pub struct View<'d> {
    pub(crate) found: Ref<'d>,
}

impl Document {
    /// Reads a document as TOML 1.1.
    pub fn parse(source: &str) -> Result<Document, Error> {
        Document::parse_with(source, Version::V1_1)
    }

    pub fn parse_with(source: &str, version: Version) -> Result<Document, Error> {
        let parsed = parse::parse(source, version)?;
        Ok(Document {
            source: source.to_owned(),
            version,
            root: parsed.root,
            first_header: parsed.first_header,
            inline: false,
        })
    }

    /// The text, exactly as it was read or as the edits since have left it.
    pub fn as_str(&self) -> &str {
        &self.source
    }

    pub fn into_string(self) -> String {
        self.source
    }

    pub fn version(&self) -> Version {
        self.version
    }

    /// The value of the whole document.
    pub fn to_value(&self) -> Value {
        Value::Table(table_value(&self.root))
    }

    /// The value at `path`, if there is one.
    pub fn at<S: AsRef<str>>(&self, path: &[S], paths: Paths) -> Option<View<'_>> {
        let mut found = Ref::Table(&self.root);
        for segment in path {
            found = step(found, segment.as_ref(), paths)?;
        }
        Some(View { found })
    }

    pub fn contains<S: AsRef<str>>(&self, path: &[S], paths: Paths) -> bool {
        self.at(path, paths).is_some()
    }
}

fn step<'d>(from: Ref<'d>, segment: &str, paths: Paths) -> Option<Ref<'d>> {
    match from {
        Ref::Table(table) => {
            let position = table.find(segment)?;
            Some(Ref::Node(&table.entries[position].node))
        }
        Ref::Node(node) => match &node.body {
            Body::Table(table) => {
                let position = table.find(segment)?;
                Some(Ref::Node(&table.entries[position].node))
            }
            Body::Array(items) if paths == Paths::Indexed => {
                let index = parse_index(segment)?;
                items.get(index).map(Ref::Node)
            }
            Body::Aot(elements) if paths == Paths::Indexed => {
                let index = parse_index(segment)?;
                elements.get(index).map(Ref::Table)
            }
            _ => None,
        },
    }
}

pub(crate) fn parse_index(segment: &str) -> Option<usize> {
    if segment.is_empty() || !segment.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    segment.parse().ok()
}

impl<'d> View<'d> {
    pub fn kind(&self) -> Kind {
        match self.found {
            Ref::Table(_) => Kind::Table,
            Ref::Node(node) => match &node.body {
                Body::Scalar(Scalar::Str(_)) => Kind::String,
                Body::Scalar(Scalar::Int(_)) => Kind::Integer,
                Body::Scalar(Scalar::Float(_)) => Kind::Float,
                Body::Scalar(Scalar::Bool(_)) => Kind::Boolean,
                Body::Scalar(Scalar::Date(moment)) => match moment.kind() {
                    DatetimeKind::Offset => Kind::OffsetDateTime,
                    DatetimeKind::LocalDateTime => Kind::LocalDateTime,
                    DatetimeKind::LocalDate => Kind::LocalDate,
                    DatetimeKind::LocalTime => Kind::LocalTime,
                },
                Body::Array(_) => Kind::Array,
                Body::Table(table) if table.origin == crate::tree::Origin::Inline => {
                    Kind::InlineTable
                }
                Body::Table(_) => Kind::Table,
                Body::Aot(_) => Kind::ArrayOfTables,
            },
        }
    }

    fn scalar(&self) -> Option<&'d Scalar> {
        match self.found {
            Ref::Node(Node {
                body: Body::Scalar(scalar),
                ..
            }) => Some(scalar),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&'d str> {
        match self.scalar()? {
            Scalar::Str(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_integer(&self) -> Option<i64> {
        match self.scalar()? {
            Scalar::Int(number) => Some(*number),
            _ => None,
        }
    }

    pub fn as_float(&self) -> Option<f64> {
        match self.scalar()? {
            Scalar::Float(number) => Some(*number),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.scalar()? {
            Scalar::Bool(flag) => Some(*flag),
            _ => None,
        }
    }

    pub fn as_datetime(&self) -> Option<Datetime> {
        match self.scalar()? {
            Scalar::Date(moment) => Some(*moment),
            _ => None,
        }
    }

    /// The keys of a table in the order the text first names them.
    pub fn keys(&self) -> Option<Vec<String>> {
        let table = self.table()?;
        Some(
            table
                .entries
                .iter()
                .map(|entry| entry.key.clone())
                .collect(),
        )
    }

    /// The number of items of an array or an array of tables, or of entries of a table.
    pub fn len(&self) -> Option<usize> {
        match self.found {
            Ref::Table(table) => Some(table.entries.len()),
            Ref::Node(node) => match &node.body {
                Body::Array(items) => Some(items.len()),
                Body::Aot(elements) => Some(elements.len()),
                Body::Table(table) => Some(table.entries.len()),
                Body::Scalar(_) => None,
            },
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == Some(0)
    }

    /// Whether the value is an array (written inline) whose items are all strings; the items if so.
    pub fn strings(&self) -> Option<Result<Vec<String>, usize>> {
        match self.found {
            Ref::Node(Node {
                body: Body::Array(items),
                ..
            }) => {
                let mut out = Vec::with_capacity(items.len());
                for (index, item) in items.iter().enumerate() {
                    match &item.body {
                        Body::Scalar(Scalar::Str(text)) => out.push(text.clone()),
                        _ => return Some(Err(index)),
                    }
                }
                Some(Ok(out))
            }
            _ => None,
        }
    }

    fn table(&self) -> Option<&'d Table> {
        match self.found {
            Ref::Table(table) => Some(table),
            Ref::Node(Node {
                body: Body::Table(table),
                ..
            }) => Some(table),
            _ => None,
        }
    }

    /// The value, copied out of the document.
    pub fn to_value(&self) -> Value {
        match self.found {
            Ref::Table(table) => Value::Table(table_value(table)),
            Ref::Node(node) => node_value(node),
        }
    }
}

pub(crate) fn node_value(node: &Node) -> Value {
    match &node.body {
        Body::Scalar(Scalar::Str(text)) => Value::String(text.clone()),
        Body::Scalar(Scalar::Int(number)) => Value::Integer(*number),
        Body::Scalar(Scalar::Float(number)) => Value::Float(*number),
        Body::Scalar(Scalar::Bool(flag)) => Value::Boolean(*flag),
        Body::Scalar(Scalar::Date(moment)) => Value::Datetime(*moment),
        Body::Array(items) => Value::Array(items.iter().map(node_value).collect()),
        Body::Table(table) => Value::Table(table_value(table)),
        Body::Aot(elements) => Value::Array(
            elements
                .iter()
                .map(|table| Value::Table(table_value(table)))
                .collect(),
        ),
    }
}

pub(crate) fn table_value(table: &Table) -> value::Table {
    table
        .entries
        .iter()
        .map(|entry| (entry.key.clone(), node_value(&entry.node)))
        .collect()
}
