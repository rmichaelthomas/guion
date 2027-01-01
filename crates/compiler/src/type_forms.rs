//! What to write instead, for a type declared on one line and for a built-in type that is called.

use super::{diagnostic, Diagnostic, Span};

/// One part of a declaration: a field with its type, or a variant with its values.
struct Parts<'a> {
    name: &'a str,
    /// `[T]` of a generic record, or nothing.
    generics: &'a str,
    items: Option<Vec<String>>,
}

/// `record Point(x: Int, y: Int)`, `record Point: x: Int` and `enum Shape: Circle | Dot` put on one
/// line what goes on lines of its own. Called once compiling the text has failed: an error inside
/// such a declaration keeps its place and shows the block, with the names that were written.
pub(super) fn one_line_declaration(source: &str, mut error: Diagnostic) -> Diagnostic {
    if error.code != "E_SYNTAX" {
        return error;
    }
    let at = error.span.start;
    let Some(before) = source.get(..at) else {
        return error;
    };
    // The declaration may go on over several lines inside its bracket.
    let start = before
        .rmatch_indices('\n')
        .map(|(end, _)| end + 1)
        .chain([0])
        .find(|start| !source[*start..].starts_with([' ', '\t', '\r', '\n', '#', ')', '}']))
        .unwrap_or(0);
    let line = &source[start..];
    let line = line.strip_prefix("pub ").unwrap_or(line);
    let (is_record, rest) = match (line.strip_prefix("record "), line.strip_prefix("enum ")) {
        (Some(rest), _) => (true, rest),
        (_, Some(rest)) => (false, rest),
        _ => return error,
    };
    let Some((parts, length)) = one_line_parts(rest, is_record) else {
        return error;
    };
    if at > source.len() - rest.len() + length {
        return error;
    }
    let (name, generics) = (parts.name, parts.generics);
    let what = if is_record { "field" } else { "variant" };
    let word = if is_record { "record" } else { "enum" };
    let items = parts.items.unwrap_or_else(|| {
        let example: &[&str] = if is_record {
            &["first: Int", "second: Text"]
        } else {
            &["First(value: Int)", "Second"]
        };
        example.iter().map(|item| (*item).to_owned()).collect()
    });
    let made = if is_record {
        // `[]` does not say what a type parameter is, so a generic record shows its fields.
        let value = if generics.is_empty() { sample } else { name_of };
        let values = items.iter().map(|item| value(item)).collect::<Vec<_>>();
        format!(
            "{name}({})`, with the {} in order",
            values.join(", "),
            if items.len() == 1 { "field" } else { "fields" }
        )
    } else {
        // A variant that holds values shows more than one that does not.
        let variant = items
            .iter()
            .find(|item| item.contains('('))
            .unwrap_or(&items[0]);
        match variant.split_once('(') {
            Some((variant, values)) => {
                let values = split(values.trim_end_matches(')'), &[','])
                    .iter()
                    .map(|value| sample(value))
                    .collect::<Vec<_>>();
                format!(
                    "{variant}({})`, by the name of a variant",
                    values.join(", ")
                )
            }
            None => format!("{variant}`, by the name of a variant"),
        }
    };
    error.message = format!(
        "{}; each {what} of {} {word} goes on a line of its own\nhelp: write it as a block:\n    {word} {name}{generics}:\n        {}\nhelp: then make a value with `let value = {made}",
        error.message,
        if is_record { "a" } else { "an" },
        items.join("\n        "),
    );
    error
}

/// The name and the items of a declaration whose text after `record ` or `enum ` is `rest`, and
/// how much of the text it takes. `None` when the line holds no more than a block's first line.
fn one_line_parts(rest: &str, is_record: bool) -> Option<(Parts<'_>, usize)> {
    let name_ends = rest
        .find(|c: char| !c.is_ascii_alphanumeric() && c != '_')
        .unwrap_or(rest.len());
    let name = &rest[..name_ends];
    if !is_name(name) {
        return None;
    }
    let mut at = name_ends;
    let mut generics = "";
    if rest[at..].starts_with('[') {
        let length = closing(&rest[at..])? + 1;
        generics = &rest[at..at + length];
        at += length;
    }
    let skip = |at: usize| at + rest[at..].len() - rest[at..].trim_start_matches([' ', '\t']).len();
    at = skip(at);
    if rest[at..].starts_with([':', '=']) {
        at = skip(at + 1);
    }
    let (body, length) = if rest[at..].starts_with(['(', '{']) {
        let length = closing(&rest[at..])?;
        (&rest[at + 1..at + length], at + length + 1)
    } else {
        let line = rest[at..].lines().next().unwrap_or_default();
        let code = line.split('#').next().unwrap_or_default().trim_end();
        if code.is_empty() {
            return None;
        }
        (code, at + line.len())
    };
    let separators: &[char] = if is_record {
        &[',', ';']
    } else {
        &[',', ';', '|']
    };
    let items = split(body, separators)
        .into_iter()
        .map(|item| {
            if is_record {
                field(item)
            } else {
                variant(item)
            }
        })
        .collect::<Option<Vec<_>>>()
        .filter(|items| !items.is_empty());
    Some((
        Parts {
            name,
            generics,
            items,
        },
        length,
    ))
}

fn is_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && text.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Where the bracket that `text` begins with closes.
fn closing(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (at, character) in text.char_indices() {
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return Some(at);
                }
            }
            _ => {}
        }
    }
    None
}

/// The parts of `text` between separators that stand outside every bracket, empty ones left out.
fn split<'a>(text: &'a str, separators: &[char]) -> Vec<&'a str> {
    let mut depth = 0usize;
    text.split(|character: char| {
        match character {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth = depth.saturating_sub(1),
            _ => {}
        }
        depth == 0 && separators.contains(&character)
    })
    .map(str::trim)
    .filter(|part| !part.is_empty())
    .collect()
}

/// A field as a block has it: `name: Type`, without the default value a field cannot have.
fn field(text: &str) -> Option<String> {
    let (name, ty) = text.split_once(':')?;
    let ty = ty.split('=').next()?.trim();
    let (private, bare) = match name.trim().strip_prefix("priv ") {
        Some(bare) => ("priv ", bare.trim()),
        None => ("", name.trim()),
    };
    let of_a_type = |c: char| {
        c.is_ascii_alphanumeric()
            || matches!(c, '_' | '[' | ']' | '(' | ')' | ',' | ' ' | '-' | '>')
    };
    (is_name(bare)
        && ty.starts_with(|c: char| c.is_ascii_alphabetic() || c == '(')
        && ty.chars().all(of_a_type))
    .then(|| format!("{private}{bare}: {ty}"))
}

/// A variant as a block has it: `Name` or `Name(value: Type)`.
fn variant(text: &str) -> Option<String> {
    let Some((name, values)) = text.split_once('(') else {
        return is_name(text).then(|| text.to_owned());
    };
    let values = split(values.strip_suffix(')')?, &[','])
        .into_iter()
        .map(field)
        .collect::<Option<Vec<_>>>()?;
    (is_name(name.trim()) && !values.is_empty())
        .then(|| format!("{}({})", name.trim(), values.join(", ")))
}

fn name_of(field: &str) -> &str {
    let name = field.split(':').next().unwrap_or_default().trim();
    name.strip_prefix("priv ").unwrap_or(name)
}

/// A value for a field in an example, or the field's name where its type has no short one.
fn sample(field: &str) -> &str {
    let ty = field.split_once(':').map_or("", |(_, ty)| ty);
    match ty.split('[').next().unwrap_or_default().trim() {
        "Int" => "0",
        "Float64" => "0.0",
        "Bool" => "false",
        "Text" => "\"\"",
        "List" => "[]",
        "Map" => "{}",
        "Option" => "None",
        _ => name_of(field),
    }
}

/// `FileError("code", "message")` and `Int("5")`: a built-in type is not a function. `None` for a
/// name that is no built-in type.
pub(super) fn type_called(name: &str, span: Span) -> Option<Diagnostic> {
    let help = match name {
        "FileError" | "JsonError" | "HttpError" | "TaskError" => {
            return Some(diagnostic(
                "E_NAME_UNKNOWN",
                format!(
                    "unknown function `{name}`; it is a built-in error type, and a program cannot make one\nhelp: return an error of your own: `return Err(std_error(\"MY_CODE\", \"what went wrong\"))`, in a function that returns `Result[T, StdError]`; `std_error` and `StdError` need `import \"std:types\"`\nhelp: to pass on {} `{name}` that a call gave you, return it as it is: `return Err(problem)`",
                    if name == "HttpError" { "an" } else { "a" }
                ),
                span,
            ));
        }
        "Int" => "`text_parse_int(text)` reads one from a Text and gives a Result; `float_to_int(number)` converts a Float64",
        "Float64" => "`int_to_float(number)` converts an Int; `text_parse_float(text)` reads one from a Text and gives a Result",
        "Bool" => "write `true`, `false` or a comparison, such as `len(xs) > 0`",
        "Text" => "`to_text(value)` gives the text of any value, and so does `f\"{value}\"`",
        "Bytes" => "`bytes_from_text(text)` makes one from a Text",
        "Unit" => "its one value is `()`",
        "Json" => "`json_parse(text)` reads one and gives a Result; `json_text`, `json_int` and `json_object()` make one",
        "List" => "write the values, `[1, 2]`, or an empty list with its type: `let xs: List[Int] = []`",
        "Map" => "write the entries, `{\"a\": 1}`, or an empty map with its type: `let m: Map[Text, Int] = {}`",
        "Set" => "`set_of(list)` makes one from a List; an empty one is `let s: Set[Int] = set_new()`",
        "Array" => "`array_i64(list)`, `array_f64(list)` and `array_bool(list)` make one from a List",
        "Option" => "write `Some(value)` or `None`",
        "Result" => "write `Ok(value)` or `Err(error)`",
        "Channel" => "inside a `together:` block, `let c: Channel[Int] = channel(8)` makes one",
        "FileReader" | "FileWriter" | "Db" | "Transaction" | "TomlDocument" | "XmlDocument"
        | "XmlReader" | "XmlWriter" => {
            return Some(diagnostic(
                "E_NAME_UNKNOWN",
                format!("unknown function `{name}`; it is a type, and a type is not called\nhelp: a call of its module opens one: `guion doc {name}` names it"),
                span,
            ));
        }
        _ => return None,
    };
    Some(diagnostic(
        "E_NAME_UNKNOWN",
        format!("unknown function `{name}`; it is a type, and a type is not called\nhelp: {help}"),
        span,
    ))
}
