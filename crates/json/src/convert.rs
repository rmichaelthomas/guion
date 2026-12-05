//! Reading typed values out of a [`Value`]: the [`FromJson`] trait and a helper for structs.

use crate::error::{Error, Result};
use crate::map::Map;
use crate::value::Value;
use std::collections::BTreeMap;

/// A type that can be read from a [`Value`].
pub trait FromJson: Sized {
    fn from_json(value: Value) -> Result<Self>;
}

/// What a value is, in the words used by "invalid type" messages.
pub fn describe(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(value) => format!("boolean `{value}`"),
        Value::Number(number) => {
            if number.is_u64() || number.is_i64() {
                format!("integer `{number}`")
            } else {
                format!("floating point `{number}`")
            }
        }
        Value::String(text) => format!("string {text:?}"),
        Value::Array(_) => "sequence".to_owned(),
        Value::Object(_) => "map".to_owned(),
    }
}

/// The error for a value of the wrong kind: `invalid type: string "x", expected u32`.
pub fn invalid_type(value: &Value, expected: &str) -> Error {
    Error::custom(format!(
        "invalid type: {}, expected {expected}",
        describe(value)
    ))
}

impl FromJson for Value {
    fn from_json(value: Value) -> Result<Self> {
        Ok(value)
    }
}

impl FromJson for crate::Number {
    fn from_json(value: Value) -> Result<Self> {
        match value {
            Value::Number(number) => Ok(number),
            other => Err(invalid_type(&other, "a JSON number")),
        }
    }
}

impl FromJson for bool {
    fn from_json(value: Value) -> Result<Self> {
        match value {
            Value::Bool(value) => Ok(value),
            other => Err(invalid_type(&other, "a boolean")),
        }
    }
}

impl FromJson for String {
    fn from_json(value: Value) -> Result<Self> {
        match value {
            Value::String(text) => Ok(text),
            other => Err(invalid_type(&other, "a string")),
        }
    }
}

macro_rules! from_json_integer {
    ($($ty:ty => $name:literal),*) => {
        $(impl FromJson for $ty {
            fn from_json(value: Value) -> Result<Self> {
                if let Value::Number(number) = &value {
                    if let Ok(integer) = number.as_str().parse::<$ty>() {
                        return Ok(integer);
                    }
                    if number.is_i64() || number.is_u64() {
                        return Err(Error::custom(format!(
                            "invalid value: integer `{number}`, expected {}", $name
                        )));
                    }
                }
                Err(invalid_type(&value, $name))
            }
        })*
    };
}

from_json_integer!(
    u8 => "u8", u16 => "u16", u32 => "u32", u64 => "u64", usize => "usize",
    i8 => "i8", i16 => "i16", i32 => "i32", i64 => "i64", isize => "isize"
);

impl FromJson for f64 {
    fn from_json(value: Value) -> Result<Self> {
        match &value {
            Value::Number(number) => number
                .as_f64()
                .ok_or_else(|| Error::custom("invalid number")),
            other => Err(invalid_type(other, "f64")),
        }
    }
}

impl<T: FromJson> FromJson for Option<T> {
    fn from_json(value: Value) -> Result<Self> {
        match value {
            Value::Null => Ok(None),
            other => T::from_json(other).map(Some),
        }
    }
}

impl<T: FromJson> FromJson for Vec<T> {
    fn from_json(value: Value) -> Result<Self> {
        match value {
            Value::Array(items) => items.into_iter().map(T::from_json).collect(),
            other => Err(invalid_type(&other, "a sequence")),
        }
    }
}

impl<T: FromJson> FromJson for BTreeMap<String, T> {
    fn from_json(value: Value) -> Result<Self> {
        match value {
            Value::Object(members) => members
                .into_iter()
                .map(|(key, value)| T::from_json(value).map(|value| (key, value)))
                .collect(),
            other => Err(invalid_type(&other, "a map")),
        }
    }
}

/// The members of a JSON object being read into a struct. Fields are taken one at a time and
/// [`Fields::finish`] reports any member that was not taken.
pub struct Fields {
    members: Map<String, Value>,
    expected: &'static [&'static str],
}

impl Fields {
    /// Starts reading a struct called `name` whose fields are `expected`.
    pub fn new(value: Value, name: &str, expected: &'static [&'static str]) -> Result<Self> {
        match value {
            Value::Object(members) => Ok(Fields { members, expected }),
            other => Err(invalid_type(&other, &format!("struct {name}"))),
        }
    }

    /// A field that must be present.
    pub fn required<T: FromJson>(&mut self, name: &str) -> Result<T> {
        match self.members.remove(name) {
            Some(value) => T::from_json(value),
            None => Err(Error::custom(format!("missing field `{name}`"))),
        }
    }

    /// A field that may be missing; a missing field is `None`.
    pub fn optional<T: FromJson>(&mut self, name: &str) -> Result<Option<T>> {
        match self.members.remove(name) {
            Some(Value::Null) | None => Ok(None),
            Some(value) => T::from_json(value).map(Some),
        }
    }

    /// A field that may be missing; a missing field is `T::default()`.
    pub fn defaulted<T: FromJson + Default>(&mut self, name: &str) -> Result<T> {
        match self.members.remove(name) {
            Some(value) => T::from_json(value),
            None => Ok(T::default()),
        }
    }

    /// Fails if a member was not read, naming the fields that were expected.
    pub fn finish(self) -> Result<()> {
        let Some(unknown) = self.members.keys().next() else {
            return Ok(());
        };
        let quoted: Vec<String> = self
            .expected
            .iter()
            .map(|name| format!("`{name}`"))
            .collect();
        let expected = match quoted.len() {
            0 => "there are no fields".to_owned(),
            1 => format!("expected {}", quoted[0]),
            2 => format!("expected {} or {}", quoted[0], quoted[1]),
            _ => format!("expected one of {}", quoted.join(", ")),
        };
        Err(Error::custom(format!(
            "unknown field `{unknown}`, {expected}"
        )))
    }
}
