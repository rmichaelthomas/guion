//! The value model: what a TOML document means, without the formatting it was written in.

use crate::datetime::Datetime;
use std::collections::BTreeMap;
use std::ops::Index;

pub mod map {
    /// A TOML table: keys in ascending order.
    pub type Map<K, V> = std::collections::BTreeMap<K, V>;
}

/// A table's entries, keys in ascending order.
pub type Table = BTreeMap<String, Value>;

#[derive(Clone, Debug)]
pub enum Value {
    String(String),
    Integer(i64),
    Float(f64),
    Boolean(bool),
    Datetime(Datetime),
    Array(Vec<Value>),
    Table(Table),
}

impl PartialEq for Value {
    /// Floats compare by bits, so `nan` equals `nan` and `0.0` differs from `-0.0`.
    fn eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::String(left), Value::String(right)) => left == right,
            (Value::Integer(left), Value::Integer(right)) => left == right,
            (Value::Float(left), Value::Float(right)) => left.to_bits() == right.to_bits(),
            (Value::Boolean(left), Value::Boolean(right)) => left == right,
            (Value::Datetime(left), Value::Datetime(right)) => left == right,
            (Value::Array(left), Value::Array(right)) => left == right,
            (Value::Table(left), Value::Table(right)) => left == right,
            _ => false,
        }
    }
}

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(text) => Some(text),
            _ => None,
        }
    }
    pub fn as_integer(&self) -> Option<i64> {
        match self {
            Value::Integer(number) => Some(*number),
            _ => None,
        }
    }
    pub fn as_float(&self) -> Option<f64> {
        match self {
            Value::Float(number) => Some(*number),
            _ => None,
        }
    }
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Value::Boolean(flag) => Some(*flag),
            _ => None,
        }
    }
    pub fn as_datetime(&self) -> Option<&Datetime> {
        match self {
            Value::Datetime(moment) => Some(moment),
            _ => None,
        }
    }
    pub fn as_array(&self) -> Option<&Vec<Value>> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }
    pub fn as_array_mut(&mut self) -> Option<&mut Vec<Value>> {
        match self {
            Value::Array(items) => Some(items),
            _ => None,
        }
    }
    pub fn as_table(&self) -> Option<&Table> {
        match self {
            Value::Table(table) => Some(table),
            _ => None,
        }
    }
    pub fn as_table_mut(&mut self) -> Option<&mut Table> {
        match self {
            Value::Table(table) => Some(table),
            _ => None,
        }
    }
    pub fn is_str(&self) -> bool {
        matches!(self, Value::String(_))
    }
    pub fn is_table(&self) -> bool {
        matches!(self, Value::Table(_))
    }
    pub fn is_array(&self) -> bool {
        matches!(self, Value::Array(_))
    }

    /// The value at `index`: a key of a table or a position in an array.
    pub fn get<I: ValueIndex>(&self, index: I) -> Option<&Value> {
        index.index(self)
    }

    pub fn get_mut<I: ValueIndex>(&mut self, index: I) -> Option<&mut Value> {
        index.index_mut(self)
    }

    /// The name TOML gives this kind of value.
    pub fn type_str(&self) -> &'static str {
        match self {
            Value::String(_) => "string",
            Value::Integer(_) => "integer",
            Value::Float(_) => "float",
            Value::Boolean(_) => "boolean",
            Value::Datetime(_) => "datetime",
            Value::Array(_) => "array",
            Value::Table(_) => "table",
        }
    }
}

/// What can look a value up in another: a key (`&str`, `String`) or a position (`usize`).
pub trait ValueIndex {
    fn index<'v>(&self, value: &'v Value) -> Option<&'v Value>;
    fn index_mut<'v>(&self, value: &'v mut Value) -> Option<&'v mut Value>;
}

impl ValueIndex for usize {
    fn index<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        value.as_array().and_then(|items| items.get(*self))
    }
    fn index_mut<'v>(&self, value: &'v mut Value) -> Option<&'v mut Value> {
        value.as_array_mut().and_then(|items| items.get_mut(*self))
    }
}

impl ValueIndex for str {
    fn index<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        value.as_table().and_then(|table| table.get(self))
    }
    fn index_mut<'v>(&self, value: &'v mut Value) -> Option<&'v mut Value> {
        value.as_table_mut().and_then(|table| table.get_mut(self))
    }
}

impl ValueIndex for String {
    fn index<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        ValueIndex::index(self.as_str(), value)
    }
    fn index_mut<'v>(&self, value: &'v mut Value) -> Option<&'v mut Value> {
        ValueIndex::index_mut(self.as_str(), value)
    }
}

impl<T: ValueIndex + ?Sized> ValueIndex for &T {
    fn index<'v>(&self, value: &'v Value) -> Option<&'v Value> {
        (**self).index(value)
    }
    fn index_mut<'v>(&self, value: &'v mut Value) -> Option<&'v mut Value> {
        (**self).index_mut(value)
    }
}

impl<I: ValueIndex> Index<I> for Value {
    type Output = Value;
    fn index(&self, index: I) -> &Value {
        index.index(self).expect("no entry at that key or position")
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Value {
        Value::String(text.to_owned())
    }
}
impl From<String> for Value {
    fn from(text: String) -> Value {
        Value::String(text)
    }
}
impl From<i64> for Value {
    fn from(number: i64) -> Value {
        Value::Integer(number)
    }
}
impl From<f64> for Value {
    fn from(number: f64) -> Value {
        Value::Float(number)
    }
}
impl From<bool> for Value {
    fn from(flag: bool) -> Value {
        Value::Boolean(flag)
    }
}
impl From<Datetime> for Value {
    fn from(moment: Datetime) -> Value {
        Value::Datetime(moment)
    }
}
impl From<Vec<Value>> for Value {
    fn from(items: Vec<Value>) -> Value {
        Value::Array(items)
    }
}
impl From<Table> for Value {
    fn from(table: Table) -> Value {
        Value::Table(table)
    }
}
