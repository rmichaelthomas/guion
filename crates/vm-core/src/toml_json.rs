//! TOML values and JSON values, converted exactly.
//!
//! Two forms. The plain form maps a TOML table to a JSON object, an array to an array and a date or time to
//! its text; a float that is `inf` or `nan` has no JSON form and is an error. The tagged form is the one the
//! `toml-test` suite uses: every scalar is `{"type": "...", "value": "..."}` with the value as text, so it
//! holds every TOML value exactly and reads back to the same TOML value.

use guion_json::{Map, Number, Value as Json};
use guion_toml::{Datetime, DatetimeKind, Value};

/// A TOML value as JSON.
pub fn to_json(value: &Value, tagged: bool) -> Result<Json, String> {
    Ok(match value {
        Value::Table(table) => {
            let mut object = Map::new();
            for (key, item) in table {
                object.insert(key.clone(), to_json(item, tagged)?);
            }
            Json::Object(object)
        }
        Value::Array(items) => Json::Array(
            items
                .iter()
                .map(|item| to_json(item, tagged))
                .collect::<Result<_, _>>()?,
        ),
        scalar if tagged => {
            let (kind, text) = tagged_scalar(scalar);
            let mut object = Map::new();
            object.insert("type".to_owned(), Json::String(kind.to_owned()));
            object.insert("value".to_owned(), Json::String(text));
            Json::Object(object)
        }
        Value::String(text) => Json::String(text.clone()),
        Value::Integer(number) => {
            Json::Number(Number::from_i128(i128::from(*number)).expect("an integer is a number"))
        }
        Value::Float(number) => match Number::from_f64(*number) {
            Some(number) => Json::Number(number),
            None => return Err("a float that is inf or nan has no JSON form".to_owned()),
        },
        Value::Boolean(flag) => Json::Bool(*flag),
        Value::Datetime(moment) => Json::String(moment.to_string()),
    })
}

/// The tag and the text of a scalar in the tagged form.
fn tagged_scalar(value: &Value) -> (&'static str, String) {
    match value {
        Value::String(text) => ("string", text.clone()),
        Value::Integer(number) => ("integer", number.to_string()),
        Value::Float(number) => (
            "float",
            if number.is_nan() {
                "nan".to_owned()
            } else if number.is_infinite() {
                if *number < 0.0 { "-inf" } else { "inf" }.to_owned()
            } else {
                format!("{number:?}")
            },
        ),
        Value::Boolean(flag) => ("bool", flag.to_string()),
        Value::Datetime(moment) => {
            let mut complete = *moment;
            if let Some(time) = &mut complete.time {
                time.second.get_or_insert(0);
            }
            (
                match moment.kind() {
                    DatetimeKind::Offset => "datetime",
                    DatetimeKind::LocalDateTime => "datetime-local",
                    DatetimeKind::LocalDate => "date-local",
                    DatetimeKind::LocalTime => "time-local",
                },
                complete.to_string(),
            )
        }
        Value::Array(_) | Value::Table(_) => unreachable!("containers are not scalars"),
    }
}

/// A JSON value as TOML. `null` has no TOML form.
pub fn from_json(json: &Json, tagged: bool) -> Result<Value, String> {
    match json {
        Json::Object(object) => {
            if tagged && object.len() == 2 {
                if let (Some(Json::String(kind)), Some(Json::String(text))) =
                    (object.get("type"), object.get("value"))
                {
                    return tagged_value(kind, text);
                }
            }
            let mut table = guion_toml::Table::new();
            for (key, item) in object.iter() {
                table.insert(key.clone(), from_json(item, tagged)?);
            }
            Ok(Value::Table(table))
        }
        Json::Array(items) => Ok(Value::Array(
            items
                .iter()
                .map(|item| from_json(item, tagged))
                .collect::<Result<_, _>>()?,
        )),
        _ if tagged => {
            Err("in tagged JSON every scalar is an object with `type` and `value`".to_owned())
        }
        Json::String(text) => Ok(Value::String(text.clone())),
        Json::Bool(flag) => Ok(Value::Boolean(*flag)),
        Json::Null => Err("TOML has no null".to_owned()),
        Json::Number(number) => {
            if let Some(integer) = number.as_i64() {
                let text = number.as_str();
                if !text.contains(['.', 'e', 'E']) {
                    return Ok(Value::Integer(integer));
                }
            }
            if !number.as_str().contains(['.', 'e', 'E']) {
                return Err("the integer does not fit in 64 bits".to_owned());
            }
            match number.as_f64() {
                Some(float) => Ok(Value::Float(float)),
                None => Err("the number is out of range".to_owned()),
            }
        }
    }
}

fn tagged_value(kind: &str, text: &str) -> Result<Value, String> {
    match kind {
        "string" => Ok(Value::String(text.to_owned())),
        "integer" => text
            .parse::<i64>()
            .map(Value::Integer)
            .map_err(|_| format!("`{text}` is not an integer")),
        "float" => match text {
            "nan" | "+nan" => Ok(Value::Float(f64::NAN)),
            "-nan" => Ok(Value::Float(-f64::NAN)),
            "inf" | "+inf" => Ok(Value::Float(f64::INFINITY)),
            "-inf" => Ok(Value::Float(f64::NEG_INFINITY)),
            _ => text
                .parse::<f64>()
                .map(Value::Float)
                .map_err(|_| format!("`{text}` is not a float")),
        },
        "bool" => match text {
            "true" => Ok(Value::Boolean(true)),
            "false" => Ok(Value::Boolean(false)),
            _ => Err(format!("`{text}` is not a bool")),
        },
        "datetime" | "datetime-local" | "date-local" | "time-local" => {
            let moment: Datetime = text
                .parse()
                .map_err(|problem| format!("`{text}` is not a date or time: {problem}"))?;
            let wanted = match kind {
                "datetime" => DatetimeKind::Offset,
                "datetime-local" => DatetimeKind::LocalDateTime,
                "date-local" => DatetimeKind::LocalDate,
                _ => DatetimeKind::LocalTime,
            };
            if moment.kind() != wanted {
                return Err(format!("`{text}` is not a {kind}"));
            }
            Ok(Value::Datetime(moment))
        }
        _ => Err(format!("`{kind}` is not a TOML type")),
    }
}
