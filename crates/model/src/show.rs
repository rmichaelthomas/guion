//! Showing values (artifact format 117): the format spec of an f-text hole and the text a failed
//! `assert` gives for an operand. The compiler checks specs with this and every runtime formats
//! with it.

use std::fmt::Write as _;

use crate::{RecordDefinition, Value};

/// The widest field a format spec may ask for.
pub const FORMAT_WIDTH_LIMIT: usize = 1_000_000;
/// The most decimals: no `Float64` has more after the point.
pub const FORMAT_DECIMALS_LIMIT: usize = 1_100;

/// What a format spec is applied to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FormatOperand {
    Int,
    Float64,
    Text,
    /// Any other printable value: only fill, alignment and width apply.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Align {
    Left,
    Right,
    Center,
    /// Padding goes between the sign and the digits.
    AfterSign,
}

/// `[[fill]align][sign][0][width][,][.decimals f][type]`, as written after the `:` in a hole.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FormatSpec {
    fill: Option<char>,
    align: Option<Align>,
    sign: Option<char>,
    zero: bool,
    width: usize,
    group: bool,
    decimals: Option<usize>,
    kind: Option<char>,
}

impl FormatSpec {
    pub fn parse(text: &str) -> Result<Self, String> {
        let align_of = |c: char| match c {
            '<' => Some(Align::Left),
            '>' => Some(Align::Right),
            '^' => Some(Align::Center),
            '=' => Some(Align::AfterSign),
            _ => None,
        };
        if text.is_empty() {
            return Err("there is no format after the `:`".into());
        }
        let mut spec = Self {
            fill: None,
            align: None,
            sign: None,
            zero: false,
            width: 0,
            group: false,
            decimals: None,
            kind: None,
        };
        let mut rest = text;
        let mut chars = rest.chars();
        let (first, second) = (chars.next(), chars.next());
        if let (Some(fill), Some(align)) = (first, second.and_then(align_of)) {
            spec.fill = Some(fill);
            spec.align = Some(align);
            rest = &rest[fill.len_utf8() + 1..];
        } else if let Some(align) = first.and_then(align_of) {
            spec.align = Some(align);
            rest = &rest[1..];
        }
        if let Some(sign @ ('+' | '-' | ' ')) = rest.chars().next() {
            spec.sign = Some(sign);
            rest = &rest[1..];
        }
        if let Some(after) = rest.strip_prefix('0') {
            spec.zero = true;
            rest = after;
        }
        let number = |rest: &mut &str, most: usize, what: &str| -> Result<Option<usize>, String> {
            let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            if digits == 0 {
                return Ok(None);
            }
            let value = rest[..digits]
                .parse::<usize>()
                .ok()
                .filter(|value| *value <= most)
                .ok_or_else(|| format!("the {what} may be at most {most}"))?;
            *rest = &rest[digits..];
            Ok(Some(value))
        };
        spec.width = number(&mut rest, FORMAT_WIDTH_LIMIT, "width")?.unwrap_or(0);
        if let Some(after) = rest.strip_prefix(',') {
            spec.group = true;
            rest = after;
        }
        if let Some(after) = rest.strip_prefix('.') {
            rest = after;
            spec.decimals = Some(
                number(&mut rest, FORMAT_DECIMALS_LIMIT, "number of decimals")?
                    .ok_or("`.` needs a number of decimals, as in `.2f`")?,
            );
            if !rest.starts_with('f') {
                return Err("a number of decimals is written with `f`, as in `.2f`".into());
            }
        }
        if let Some(kind @ ('f' | 'd' | 's')) = rest.chars().next() {
            spec.kind = Some(kind);
            rest = &rest[1..];
            if kind == 'f' && spec.decimals.is_none() {
                spec.decimals = Some(6);
            }
        }
        if !rest.is_empty() {
            return Err(format!("`{rest}` is not understood here"));
        }
        Ok(spec)
    }

    /// Whether the spec has a meaning for `operand`.
    pub fn check(&self, operand: FormatOperand) -> Result<(), String> {
        let number = matches!(operand, FormatOperand::Int | FormatOperand::Float64);
        let numbers_only = if self.decimals.is_some() {
            Some(".Nf")
        } else if self.group {
            Some(",")
        } else if self.zero {
            Some("0")
        } else if self.sign.is_some() {
            Some("a sign")
        } else if self.align == Some(Align::AfterSign) {
            Some("=")
        } else {
            None
        };
        if let (false, Some(option)) = (number, numbers_only) {
            return Err(format!("{option} formats an Int or a Float64 only"));
        }
        match self.kind {
            Some('d') if operand != FormatOperand::Int => Err("`d` formats an Int only".into()),
            Some('s') if operand != FormatOperand::Text => Err("`s` formats Text only".into()),
            _ => Ok(()),
        }
    }

    /// The width asked for, which bounds what formatting allocates beyond the value's own text.
    pub fn width(&self) -> usize {
        self.width
    }

    pub fn decimals(&self) -> usize {
        self.decimals.unwrap_or(0)
    }

    /// `value` shown in this format. A number is rounded on its exact binary value, half to even.
    pub fn apply(&self, value: &Value) -> String {
        // The sign and digits of a number, or the text of anything else.
        let (negative, mut digits, number) = match value {
            Value::Int(int) => {
                let mut text = int.to_string();
                let negative = text.starts_with('-');
                if negative {
                    text.remove(0);
                }
                if let Some(decimals) = self.decimals.filter(|decimals| *decimals > 0) {
                    text.push('.');
                    text.extend(std::iter::repeat_n('0', decimals));
                }
                (negative, text, true)
            }
            Value::Float64(float) => {
                let float = float.get();
                let text = match self.decimals {
                    Some(decimals) => format!("{:.decimals$}", float.abs()),
                    None => float.abs().to_string(),
                };
                (float.is_sign_negative(), text, true)
            }
            Value::Text(text) => (false, text.to_string(), false),
            other => (false, other.to_string(), false),
        };
        let sign = match (number, negative, self.sign) {
            (false, ..) => "",
            (true, true, _) => "-",
            (true, false, Some('+')) => "+",
            (true, false, Some(' ')) => " ",
            _ => "",
        };
        let fill = self.fill.unwrap_or(if self.zero { '0' } else { ' ' });
        let align = self.align.unwrap_or(match (self.zero, number) {
            (true, _) => Align::AfterSign,
            (false, true) => Align::Right,
            (false, false) => Align::Left,
        });
        if self.group {
            let whole = digits
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(digits.len());
            let tail = digits.split_off(whole);
            // Zeros padded after the sign are grouped with the digits.
            let grouped_width = |count: usize| count + count.saturating_sub(1) / 3;
            let mut count = digits.len();
            if fill == '0' && align == Align::AfterSign {
                let needed = self.width.saturating_sub(sign.len() + tail.len());
                while grouped_width(count) < needed {
                    count += 1;
                }
            }
            let zeros = count - digits.len();
            let mut grouped = String::with_capacity(grouped_width(count) + tail.len());
            for (index, digit) in std::iter::repeat_n('0', zeros)
                .chain(digits.chars())
                .enumerate()
            {
                if index > 0 && (count - index) % 3 == 0 {
                    grouped.push(',');
                }
                grouped.push(digit);
            }
            grouped.push_str(&tail);
            digits = grouped;
        }
        let pad = self
            .width
            .saturating_sub(sign.len() + digits.chars().count());
        let (before, inside, after) = match align {
            Align::Left => (0, 0, pad),
            Align::Right => (pad, 0, 0),
            Align::Center => (pad / 2, 0, pad - pad / 2),
            Align::AfterSign => (0, pad, 0),
        };
        let mut shown = String::with_capacity(sign.len() + digits.len() + pad);
        shown.extend(std::iter::repeat_n(fill, before));
        shown.push_str(sign);
        shown.extend(std::iter::repeat_n(fill, inside));
        shown.push_str(&digits);
        shown.extend(std::iter::repeat_n(fill, after));
        shown
    }
}

/// The most bytes of one value a failed `assert` shows.
const SHOWN_BYTES: usize = 500;

struct Short(String);

impl std::fmt::Write for Short {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        let room = SHOWN_BYTES - self.0.len();
        if text.len() <= room {
            self.0.push_str(text);
            return Ok(());
        }
        let cut = (0..=room)
            .rev()
            .find(|&at| text.is_char_boundary(at))
            .unwrap_or(0);
        self.0.push_str(&text[..cut]);
        Err(std::fmt::Error)
    }
}

/// `value` as a failed `assert` shows it: written the way the source writes it, with Text quoted,
/// a Float64 with its point and a record with its field names, cut after 500 bytes.
pub fn inspect_value(value: &Value, records: &[RecordDefinition]) -> String {
    let mut short = Short(String::new());
    if inspect(&mut short, value, records).is_err() {
        short.0.push_str("...");
    }
    short.0
}

fn inspect(out: &mut Short, value: &Value, records: &[RecordDefinition]) -> std::fmt::Result {
    match value {
        Value::Text(text) => write!(out, "{:?}", &**text),
        Value::Float64(float) => write!(out, "{:?}", float.get()),
        Value::Float64List(items) => {
            out.write_str("[")?;
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    out.write_str(", ")?;
                }
                write!(out, "{:?}", item.get())?;
            }
            out.write_str("]")
        }
        Value::List(items) => {
            out.write_str("[")?;
            for (index, item) in items.iter().enumerate() {
                if index != 0 {
                    out.write_str(", ")?;
                }
                inspect(out, item, records)?;
            }
            out.write_str("]")
        }
        Value::Map(items) => {
            out.write_str("{")?;
            for (index, (key, item)) in items.iter().enumerate() {
                if index != 0 {
                    out.write_str(", ")?;
                }
                write!(out, "{:?}: ", &**key)?;
                inspect(out, item, records)?;
            }
            out.write_str("}")
        }
        Value::OptionSome(inner) | Value::ResultOk(inner) | Value::ResultErr(inner) => {
            out.write_str(match value {
                Value::OptionSome(_) => "Some(",
                Value::ResultOk(_) => "Ok(",
                _ => "Err(",
            })?;
            inspect(out, inner, records)?;
            out.write_str(")")
        }
        Value::Record(name, fields) if crate::is_set_name(name) => {
            out.write_str("{")?;
            for (index, item) in crate::set_items(name, fields).iter().enumerate() {
                if index != 0 {
                    out.write_str(", ")?;
                }
                if &**name == "Set[Int]" {
                    out.write_str(item)?;
                } else {
                    write!(out, "{item:?}")?;
                }
            }
            out.write_str("}")
        }
        Value::Record(name, fields) if crate::is_tuple_name(name) => {
            inspect_fields(out, fields, &[], records)
        }
        Value::Record(name, fields) => {
            let definition = if let Some((variant, values)) = name.variant_of(fields) {
                out.write_str(variant)?;
                if values.is_empty() {
                    return Ok(());
                }
                return inspect_fields(out, values, &[], records);
            } else {
                records.iter().find(|record| record.name == *name)
            };
            out.write_str(name)?;
            let names = definition.map_or(&[][..], |definition| &definition.fields[..]);
            inspect_fields(out, fields, names, records)
        }
        other => write!(out, "{other}"),
    }
}

/// `(a, b)`, or `(x: a, y: b)` when the field names are given.
fn inspect_fields(
    out: &mut Short,
    values: &[Value],
    names: &[crate::RecordField],
    records: &[RecordDefinition],
) -> std::fmt::Result {
    out.write_str("(")?;
    for (index, value) in values.iter().enumerate() {
        if index != 0 {
            out.write_str(", ")?;
        }
        if let Some(field) = names.get(index) {
            write!(out, "{}: ", field.name)?;
        }
        inspect(out, value, records)?;
    }
    out.write_str(")")
}
