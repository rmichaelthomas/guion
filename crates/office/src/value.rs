//! A text document as the records of `std:document`, and back. It is here, not in the runtime,
//! so that the browser VM builds it for size with the rest of the office code.

use std::collections::BTreeMap;

use guion_model::{BigInt, Float64, Shared, TextMap, Value};

use crate::text::{
    Block, Cell, Change, Comment, Format, Image, Kept, Level, Link, List, Note, OfficeText, Part,
    Row, Run, Section, Style,
};

/// What was looked for and not found in the records given.
pub type Wrong = &'static str;
/// The [`Wrong`] of blocks inside blocks beyond any page.
pub const TOO_DEEP: Wrong = "blocks nested less deeply";
const DEPTH: usize = 64;

/// The formats met, so that runs that look alike share one map.
#[derive(Default)]
struct Shares(BTreeMap<Format, Value>);

trait Field: Sized {
    fn give(self, shares: &mut Shares) -> Value;
    fn take(value: &Value, depth: usize) -> Result<Self, Wrong>;
    /// What it is in memory, roughly.
    fn weight(&self) -> usize;
}

impl Field for String {
    fn give(self, _: &mut Shares) -> Value {
        Value::Text(self.into())
    }
    fn take(value: &Value, _: usize) -> Result<String, Wrong> {
        match value {
            Value::Text(text) => Ok(text.to_string()),
            _ => Err("Text"),
        }
    }
    fn weight(&self) -> usize {
        24 + self.len()
    }
}

impl Field for bool {
    fn give(self, _: &mut Shares) -> Value {
        Value::Bool(self)
    }
    fn take(value: &Value, _: usize) -> Result<bool, Wrong> {
        match value {
            Value::Bool(b) => Ok(*b),
            _ => Err("Bool"),
        }
    }
    fn weight(&self) -> usize {
        24
    }
}

impl Field for i64 {
    fn give(self, _: &mut Shares) -> Value {
        Value::Int(BigInt::from_i64(self))
    }
    fn take(value: &Value, _: usize) -> Result<i64, Wrong> {
        match value {
            Value::Int(n) => Ok(n.to_i64().unwrap_or(i64::MAX)),
            _ => Err("Int"),
        }
    }
    fn weight(&self) -> usize {
        24
    }
}

impl Field for usize {
    fn give(self, shares: &mut Shares) -> Value {
        i64::try_from(self).unwrap_or(i64::MAX).give(shares)
    }
    fn take(value: &Value, depth: usize) -> Result<usize, Wrong> {
        i64::take(value, depth).map(|n| usize::try_from(n).unwrap_or(0))
    }
    fn weight(&self) -> usize {
        24
    }
}

impl Field for f64 {
    fn give(self, _: &mut Shares) -> Value {
        Value::Float64(Float64::new(self).unwrap_or_else(|| Float64::new(0.0).unwrap()))
    }
    fn take(value: &Value, _: usize) -> Result<f64, Wrong> {
        match value {
            Value::Float64(f) => Ok(f.get()),
            _ => Err("Float64"),
        }
    }
    fn weight(&self) -> usize {
        24
    }
}

impl Field for Vec<u8> {
    fn give(self, _: &mut Shares) -> Value {
        Value::Bytes(self.into())
    }
    fn take(value: &Value, _: usize) -> Result<Vec<u8>, Wrong> {
        match value {
            Value::Bytes(bytes) => Ok(bytes.to_vec()),
            _ => Err("Bytes"),
        }
    }
    fn weight(&self) -> usize {
        24 + self.len()
    }
}

impl Field for Format {
    fn give(self, shares: &mut Shares) -> Value {
        if let Some(found) = shares.0.get(&self) {
            return found.clone();
        }
        let map = self
            .iter()
            .map(|(k, v)| (k.clone(), Value::Text(v.clone().into())))
            .collect::<TextMap>();
        let value = Value::Map(Shared::new(map));
        shares.0.insert(self, value.clone());
        value
    }
    fn take(value: &Value, depth: usize) -> Result<Format, Wrong> {
        let Value::Map(entries) = value else {
            return Err("Map[Text, Text]");
        };
        entries
            .iter()
            .map(|(k, v)| Ok((k.to_string(), String::take(v, depth)?)))
            .collect()
    }
    fn weight(&self) -> usize {
        let each = self.iter().map(|(k, v)| 96 + k.len() + v.len());
        24 + each.sum::<usize>()
    }
}

impl<T: Field> Field for Vec<T> {
    fn give(self, shares: &mut Shares) -> Value {
        Value::from_list_items(self.into_iter().map(|item| item.give(shares)).collect())
    }
    fn take(value: &Value, depth: usize) -> Result<Vec<T>, Wrong> {
        match value {
            Value::List(items) => items.iter().map(|item| T::take(item, depth)).collect(),
            Value::Float64List(items) => items
                .iter()
                .map(|item| T::take(&Value::Float64(*item), depth))
                .collect(),
            _ => Err("a list"),
        }
    }
    fn weight(&self) -> usize {
        24 + self.iter().map(Field::weight).sum::<usize>()
    }
}

macro_rules! records {
    ($($kind:ident $name:literal { $($field:ident)* })*) => {$(
        impl Field for $kind {
            fn give(self, shares: &mut Shares) -> Value {
                Value::Record($name.into(), Shared::new(vec![$(self.$field.give(shares)),*]))
            }
            fn take(value: &Value, depth: usize) -> Result<$kind, Wrong> {
                if depth > DEPTH {
                    return Err(TOO_DEEP);
                }
                let count = [$(stringify!($field)),*].len();
                let Value::Record(_, fields) = value else {
                    return Err("the records of std:document");
                };
                if fields.len() != count {
                    return Err("the records of std:document");
                }
                let mut fields = fields.iter();
                $(let $field = Field::take(fields.next().ok_or("a field")?, depth + 1)?;)*
                Ok($kind { $($field),* })
            }
            fn weight(&self) -> usize {
                32 $(+ self.$field.weight())*
            }
        }
    )*};
}

// The fields in the order `language/stdlib/document.gu` declares them.
records! {
    Run "OfficeRun" {
        kind text format link target bookmarks comments inserted deleted item width height alt
    }
    Cell "OfficeCell" { blocks column_span row_span format }
    Row "OfficeRow" { cells format }
    Block "OfficeBlock" {
        kind level style list list_level restart checked format runs inserted deleted rows columns
        blocks
    }
    Style "OfficeStyle" { id name role kind based_on next format }
    Level "OfficeLevel" { kind format text start indent hanging }
    List "OfficeList" { id levels }
    Section "OfficeSection" {
        start width height orientation margin_top margin_right margin_bottom margin_left
        header_distance footer_distance columns column_gap page_start first_page_different
        even_pages_different header footer first_header first_footer even_header even_footer
    }
    Note "OfficeNote" { id kind blocks }
    Comment "OfficeComment" { id author date parent resolved blocks }
    Change "OfficeChange" { id kind author date }
    Image "OfficePicture" { content_type data }
    Part "OfficePart" { name content_type data }
    Link "OfficeLink" { from id kind target external }
    Kept "OfficeKept" { label text format xml styles parts links }
    OfficeText "OfficeText" {
        properties defaults styles lists blocks sections notes comments changes images kept
    }
}

/// What the records of `text` weigh in memory, roughly.
pub fn weight(text: &OfficeText) -> usize {
    text.weight()
}

pub fn record_of(text: OfficeText) -> Value {
    text.give(&mut Shares::default())
}

pub fn text_of(value: &Value) -> Result<OfficeText, Wrong> {
    OfficeText::take(value, 0)
}
