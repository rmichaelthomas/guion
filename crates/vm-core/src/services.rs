//! Pure services shared by the native runtime and the browser VM: the service error, HMAC-SHA-256,
//! Unicode case folding, whitespace collapsing and normalization, and TOML documents.

use std::{
    collections::{HashMap, HashSet},
    sync::atomic::{AtomicU64, Ordering},
};

use guion_toml::{Document, Kind, Paths, Value};
use guion_unicode::normalize::{normalize, Form};
use guion_unicode::props::is_white_space;
use hmac::{Hmac, Mac};
use sha2::Sha256;

pub const UNICODE_DATA_VERSION: &str = "18.0.0";
pub const IANA_TZDB_VERSION: &str = "2026c";

static NEXT_SERVICE_OWNER: AtomicU64 = AtomicU64::new(1);

/// A fresh owner id for a registry of handles; no two registries in a process share one.
pub fn next_service_owner() -> u64 {
    NEXT_SERVICE_OWNER.fetch_add(1, Ordering::Relaxed)
}

type HmacSha256 = Hmac<Sha256>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServiceError {
    pub code: String,
    pub message: String,
    pub path: String,
    pub line: usize,
    pub column: usize,
}

impl ServiceError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            path: String::new(),
            line: 0,
            column: 0,
        }
    }
    pub fn at_path(mut self, path: impl Into<String>) -> Self {
        self.path = path.into();
        self
    }
    pub fn at_position(mut self, source: &str, offset: usize) -> Self {
        let prefix = &source[..offset.min(source.len())];
        self.line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
        self.column = prefix
            .rsplit('\n')
            .next()
            .unwrap_or_default()
            .chars()
            .count()
            + 1;
        self
    }
}

impl std::fmt::Display for ServiceError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for ServiceError {}

pub fn crypto_hmac_sha256(key: &[u8], body: &[u8]) -> Vec<u8> {
    let mut mac = HmacSha256::new_from_slice(key).expect("HMAC accepts keys of every size");
    mac.update(body);
    mac.finalize().into_bytes().to_vec()
}

pub fn crypto_verify_hmac_sha256(key: &[u8], body: &[u8], expected: &[u8]) -> bool {
    if expected.len() != 32 {
        return false;
    }
    let Ok(mut mac) = HmacSha256::new_from_slice(key) else {
        return false;
    };
    mac.update(body);
    mac.verify_slice(expected).is_ok()
}

pub fn text_casefold(text: &str) -> String {
    guion_unicode::case::fold(text)
}

pub fn text_collapse_whitespace(text: &str) -> String {
    let mut output = String::with_capacity(text.len());
    let mut needs_space = false;
    for scalar in text.chars() {
        if is_white_space(scalar) {
            needs_space = !output.is_empty();
        } else {
            if needs_space {
                output.push(' ');
            }
            needs_space = false;
            output.push(scalar);
        }
    }
    output
}

/// Normalize Unicode whitespace only when the input would actually change.
///
/// The common case for machine-readable text is already normalized. Returning
/// `None` lets the VM keep its owned text value without allocating and copying
/// an identical string.
pub fn text_collapse_whitespace_if_changed(text: &str) -> Option<String> {
    // JSON and other machine-readable text are commonly ASCII. Check that
    // case with a byte loop so it does not perform a Unicode-set lookup for
    // every scalar. If any non-ASCII byte appears, use the complete Unicode
    // path below.
    let mut first = true;
    let mut previous_was_whitespace = false;
    let mut all_ascii = true;
    for byte in text.bytes() {
        if !byte.is_ascii() {
            all_ascii = false;
            break;
        }
        let whitespace = matches!(byte, b' ' | b'\t' | b'\n' | b'\r' | 0x0b | 0x0c);
        if whitespace {
            if first || previous_was_whitespace || byte != b' ' {
                return Some(text_collapse_whitespace(text));
            }
            previous_was_whitespace = true;
        } else {
            previous_was_whitespace = false;
        }
        first = false;
    }
    if all_ascii {
        return previous_was_whitespace.then(|| text_collapse_whitespace(text));
    }

    first = true;
    previous_was_whitespace = false;

    for scalar in text.chars() {
        if is_white_space(scalar) {
            if first || previous_was_whitespace || scalar != ' ' {
                return Some(text_collapse_whitespace(text));
            }
            previous_was_whitespace = true;
        } else {
            previous_was_whitespace = false;
        }
        first = false;
    }

    if previous_was_whitespace {
        Some(text_collapse_whitespace(text))
    } else {
        None
    }
}

pub fn text_normalize(text: &str, form: &str) -> Result<String, ServiceError> {
    match Form::from_name(form) {
        Some(form) => Ok(normalize(text, form)),
        None => Err(ServiceError::new(
            "E_NORMALIZATION_FORM",
            "normalization form must be NFC, NFD, NFKC, or NFKD",
        )),
    }
}

fn unicode_error(code: &'static str, message: impl Into<String>) -> ServiceError {
    ServiceError::new(code, message.into())
}

/// Case mapping by mode: `lower`, `upper`, `title`, `fold`, `fold_simple` or `fold_turkic`; `language` is a
/// BCP 47 language (`tr`, `az`, `lt` have their own rules) or empty for the root rules.
pub fn unicode_case(text: &str, mode: &str, language: &str) -> Result<String, ServiceError> {
    use guion_unicode::case;
    Ok(match mode {
        "lower" => case::to_lower(text, language),
        "upper" => case::to_upper(text, language),
        "title" => case::to_title(text, language),
        "fold" => case::fold(text),
        "fold_simple" => case::fold_simple(text),
        "fold_turkic" => case::fold_turkic(text),
        _ => {
            return Err(unicode_error(
                "E_UNICODE_MODE",
                "case mode must be lower, upper, title, fold, fold_simple, or fold_turkic",
            ));
        }
    })
}

pub fn unicode_is_normalized(text: &str, form: &str) -> Result<bool, ServiceError> {
    match Form::from_name(form) {
        Some(form) => Ok(guion_unicode::normalize::is_normalized(text, form)),
        None => Err(unicode_error(
            "E_NORMALIZATION_FORM",
            "normalization form must be NFC, NFD, NFKC, or NFKD",
        )),
    }
}

fn bidi_direction(name: &str) -> Result<guion_unicode::bidi::Direction, ServiceError> {
    guion_unicode::bidi::Direction::from_name(name).ok_or_else(|| {
        unicode_error(
            "E_BIDI_DIRECTION",
            "the paragraph direction must be auto, ltr, or rtl",
        )
    })
}

pub fn unicode_bidi_levels(text: &str, direction: &str) -> Result<Vec<u8>, ServiceError> {
    Ok(guion_unicode::bidi::levels(
        text,
        bidi_direction(direction)?,
    ))
}

pub fn unicode_bidi_reorder(text: &str, direction: &str) -> Result<String, ServiceError> {
    Ok(guion_unicode::bidi::display(
        text,
        bidi_direction(direction)?,
    ))
}

pub fn unicode_segments<'a>(text: &'a str, kind: &str) -> Result<Vec<&'a str>, ServiceError> {
    guion_unicode::query::segments(text, kind).ok_or_else(|| {
        unicode_error(
            "E_UNICODE_SEGMENT_KIND",
            "segment kind must be grapheme, word, sentence, or line",
        )
    })
}

fn unicode_scalar(code_point: &guion_model::BigInt) -> Result<char, ServiceError> {
    code_point
        .to_i64()
        .and_then(|value| u32::try_from(value).ok())
        .and_then(char::from_u32)
        .ok_or_else(|| {
            unicode_error(
                "E_UNICODE_CODE_POINT",
                "a code point is an Int from 0 to 0x10FFFF that is not a surrogate",
            )
        })
}

pub fn unicode_property(
    code_point: &guion_model::BigInt,
    name: &str,
) -> Result<String, ServiceError> {
    let scalar = unicode_scalar(code_point)?;
    guion_unicode::query::property(scalar, name).ok_or_else(|| {
        unicode_error(
            "E_UNICODE_PROPERTY",
            format!("unknown character property {name}"),
        )
    })
}

pub fn unicode_flag(code_point: &guion_model::BigInt, name: &str) -> Result<bool, ServiceError> {
    let scalar = unicode_scalar(code_point)?;
    guion_unicode::query::flag(scalar, name).ok_or_else(|| {
        unicode_error(
            "E_UNICODE_PROPERTY",
            format!("unknown binary character property {name}"),
        )
    })
}

pub fn unicode_lookup(name: &str) -> Result<String, ServiceError> {
    guion_unicode::names::lookup(name)
        .ok_or_else(|| unicode_error("E_UNICODE_NAME", format!("no character is named {name}")))
}

pub fn unicode_compare(left: &str, right: &str, locale: &str) -> Result<i64, ServiceError> {
    guion_unicode::collation::compare(left, right, locale)
        .map(|order| order as i64)
        .map_err(|message| unicode_error("E_UNICODE_LOCALE", message))
}

pub fn unicode_sort_key(text: &str, locale: &str) -> Result<Vec<u8>, ServiceError> {
    guion_unicode::collation::sort_key(text, locale)
        .map_err(|message| unicode_error("E_UNICODE_LOCALE", message))
}

#[derive(Debug)]
pub struct TomlDocument {
    document: Document,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TomlHandle {
    owner: u64,
    id: u64,
}

impl TomlHandle {
    pub fn from_parts(owner: u64, id: u64) -> Self {
        Self { owner, id }
    }
    pub fn parts(self) -> (u64, u64) {
        (self.owner, self.id)
    }
}

/// Keeps mutable TOML documents instance-owned and bounds their input size.
#[derive(Debug)]
pub struct TomlRegistry {
    owner: u64,
    next_id: u64,
    max_bytes: usize,
    documents: HashMap<u64, TomlDocument>,
    closed: HashSet<u64>,
}

impl TomlRegistry {
    pub fn new(max_bytes: usize) -> Self {
        Self {
            owner: next_service_owner(),
            next_id: 1,
            max_bytes,
            documents: HashMap::new(),
            closed: HashSet::new(),
        }
    }
    pub fn parse(&mut self, source: &str) -> Result<TomlHandle, ServiceError> {
        if source.len() > self.max_bytes {
            return Err(ServiceError::new(
                "E_TOML_LIMIT",
                "TOML input exceeds the configured byte limit",
            ));
        }
        let document = TomlDocument::parse(source)?;
        self.insert(document)
    }
    pub fn has(&self, handle: TomlHandle, path: &[String]) -> Result<bool, ServiceError> {
        let document = self.get(handle)?;
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        Ok(document.has(&keys))
    }
    pub fn get_text(&self, handle: TomlHandle, path: &[String]) -> Result<String, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.get_text(&keys)
    }
    pub fn get_text_list(
        &self,
        handle: TomlHandle,
        path: &[String],
    ) -> Result<Vec<String>, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.get_text_list(&keys)
    }
    pub fn keys(&self, handle: TomlHandle, path: &[String]) -> Result<Vec<String>, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.keys(&keys)
    }
    pub fn get_integer(&self, handle: TomlHandle, path: &[String]) -> Result<i64, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.get_integer(&keys)
    }
    pub fn get_bool(&self, handle: TomlHandle, path: &[String]) -> Result<bool, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.get_bool(&keys)
    }
    pub fn put_text(
        &mut self,
        handle: TomlHandle,
        path: &[String],
        value: &str,
    ) -> Result<(), ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get_mut(handle)?.put_text(&keys, value)
    }
    pub fn put_integer(
        &mut self,
        handle: TomlHandle,
        path: &[String],
        value: i64,
    ) -> Result<(), ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get_mut(handle)?.put_integer(&keys, value)
    }
    pub fn put_bool(
        &mut self,
        handle: TomlHandle,
        path: &[String],
        value: bool,
    ) -> Result<(), ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get_mut(handle)?.put_bool(&keys, value)
    }
    pub fn render(&self, handle: TomlHandle) -> Result<String, ServiceError> {
        Ok(self.get(handle)?.render().to_owned())
    }
    /// Parses `source` as the named TOML version (`1.0` or `1.1`).
    pub fn parse_with(&mut self, source: &str, version: &str) -> Result<TomlHandle, ServiceError> {
        let version = guion_toml::Version::from_name(version).ok_or_else(|| {
            ServiceError::new(
                "E_TOML_VERSION",
                format!("TOML version must be \"1.0\" or \"1.1\", not \"{version}\""),
            )
        })?;
        if source.len() > self.max_bytes {
            return Err(ServiceError::new(
                "E_TOML_LIMIT",
                "TOML input exceeds the configured byte limit",
            ));
        }
        let document = TomlDocument::parse_with(source, version)?;
        self.insert(document)
    }
    /// A new document holding `value`, a table, written as TOML.
    pub fn from_value(&mut self, value: &guion_toml::Value) -> Result<TomlHandle, ServiceError> {
        if !matches!(value, guion_toml::Value::Table(_)) {
            return Err(ServiceError::new(
                "E_TOML_TYPE",
                "a TOML document is a table, so the JSON value must be an object",
            ));
        }
        let text = guion_toml::to_string(value)
            .map_err(|error| ServiceError::new("E_TOML_EDIT", error.to_string()))?;
        if text.len() > self.max_bytes {
            return Err(ServiceError::new(
                "E_TOML_LIMIT",
                "TOML output exceeds the configured byte limit",
            ));
        }
        let document = TomlDocument::parse(&text)?;
        self.insert(document)
    }
    fn insert(&mut self, document: TomlDocument) -> Result<TomlHandle, ServiceError> {
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| ServiceError::new("E_RESOURCE_LIMIT", "TOML handle space exhausted"))?;
        self.documents.insert(id, document);
        self.closed.remove(&id);
        Ok(TomlHandle {
            owner: self.owner,
            id,
        })
    }
    pub fn version(&self, handle: TomlHandle) -> Result<&'static str, ServiceError> {
        Ok(self.get(handle)?.document().version().name())
    }
    pub fn kind(&self, handle: TomlHandle, path: &[String]) -> Result<&'static str, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.kind(&keys)
    }
    pub fn len(&self, handle: TomlHandle, path: &[String]) -> Result<usize, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.len(&keys)
    }
    pub fn get_value(
        &self,
        handle: TomlHandle,
        path: &[String],
    ) -> Result<guion_toml::Value, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.value(&keys)
    }
    pub fn get_float(&self, handle: TomlHandle, path: &[String]) -> Result<f64, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.get_float(&keys)
    }
    pub fn get_datetime(
        &self,
        handle: TomlHandle,
        path: &[String],
    ) -> Result<String, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.get_datetime(&keys)
    }
    pub fn get_instant(&self, handle: TomlHandle, path: &[String]) -> Result<i64, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get(handle)?.get_instant(&keys)
    }
    pub fn put_float(
        &mut self,
        handle: TomlHandle,
        path: &[String],
        value: f64,
    ) -> Result<(), ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get_mut(handle)?.put_float(&keys, value)
    }
    pub fn put_datetime(
        &mut self,
        handle: TomlHandle,
        path: &[String],
        value: &str,
    ) -> Result<(), ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get_mut(handle)?.put_datetime(&keys, value)
    }
    /// Puts any value (tables, arrays, arrays of tables included), replacing what is there.
    pub fn put_value(
        &mut self,
        handle: TomlHandle,
        path: &[String],
        value: &guion_toml::Value,
        inline: bool,
    ) -> Result<(), ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get_mut(handle)?.put_value(&keys, value, inline)
    }
    pub fn remove(&mut self, handle: TomlHandle, path: &[String]) -> Result<bool, ServiceError> {
        let keys = path.iter().map(String::as_str).collect::<Vec<_>>();
        self.get_mut(handle)?.remove(&keys)
    }
    pub fn open_count(&self) -> usize {
        self.documents.len()
    }
    pub fn close_all(&mut self) {
        self.documents.clear();
        self.closed.clear();
    }

    fn get(&self, handle: TomlHandle) -> Result<&TomlDocument, ServiceError> {
        if handle.owner != self.owner {
            return Err(ServiceError::new(
                "E_RESOURCE_OWNER",
                "TOML document belongs to another runtime instance",
            ));
        }
        self.documents.get(&handle.id).ok_or_else(|| {
            ServiceError::new(
                if self.closed.contains(&handle.id) {
                    "E_RESOURCE_CLOSED"
                } else {
                    "E_RESOURCE_STALE"
                },
                "TOML document is closed or stale",
            )
        })
    }
    fn get_mut(&mut self, handle: TomlHandle) -> Result<&mut TomlDocument, ServiceError> {
        if handle.owner != self.owner {
            return Err(ServiceError::new(
                "E_RESOURCE_OWNER",
                "TOML document belongs to another runtime instance",
            ));
        }
        if !self.documents.contains_key(&handle.id) {
            return Err(ServiceError::new(
                if self.closed.contains(&handle.id) {
                    "E_RESOURCE_CLOSED"
                } else {
                    "E_RESOURCE_STALE"
                },
                "TOML document is closed or stale",
            ));
        }
        match self.documents.get_mut(&handle.id) {
            Some(document) => Ok(document),
            None => Err(ServiceError::new(
                "E_RESOURCE_STALE",
                "TOML document is stale",
            )),
        }
    }
}

impl Drop for TomlRegistry {
    fn drop(&mut self) {
        self.close_all();
    }
}

impl TomlDocument {
    pub fn parse(source: &str) -> Result<Self, ServiceError> {
        Self::parse_with(source, guion_toml::Version::default())
    }

    pub fn parse_with(source: &str, version: guion_toml::Version) -> Result<Self, ServiceError> {
        let document = Document::parse_with(source, version).map_err(|error| {
            let mut result = ServiceError::new("E_TOML_PARSE", error.to_string());
            result.line = error.line();
            result.column = error.column();
            result
        })?;
        Ok(Self { document })
    }

    pub fn render(&self) -> &str {
        self.document.as_str()
    }

    pub fn document(&self) -> &Document {
        &self.document
    }

    pub fn has(&self, path: &[&str]) -> bool {
        self.document.contains(path, Paths::Indexed)
    }

    pub fn get_text(&self, path: &[&str]) -> Result<String, ServiceError> {
        self.older_view(path)?
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| wrong_toml_type("text", path))
    }
    /// The strings of the array at `path`, in order. Every element must be a string.
    pub fn get_text_list(&self, path: &[&str]) -> Result<Vec<String>, ServiceError> {
        let strings = self
            .older_view(path)?
            .strings()
            .ok_or_else(|| wrong_toml_type("an array of text", path))?;
        strings.map_err(|index| {
            ServiceError::new(
                "E_TOML_TYPE",
                format!("{}[{index}] must be text", path.join(".")),
            )
        })
    }
    /// The keys of the table at `path` (the root when empty), in document order.
    pub fn keys(&self, path: &[&str]) -> Result<Vec<String>, ServiceError> {
        self.older_view(path)?
            .keys()
            .ok_or_else(|| wrong_toml_type("a table", path))
    }
    pub fn get_integer(&self, path: &[&str]) -> Result<i64, ServiceError> {
        self.older_view(path)?
            .as_integer()
            .ok_or_else(|| wrong_toml_type("integer", path))
    }
    pub fn get_bool(&self, path: &[&str]) -> Result<bool, ServiceError> {
        self.older_view(path)?
            .as_bool()
            .ok_or_else(|| wrong_toml_type("boolean", path))
    }
    pub fn put_text(&mut self, path: &[&str], value: &str) -> Result<(), ServiceError> {
        self.put(path, Value::from(value), Kind::String)
    }
    pub fn put_integer(&mut self, path: &[&str], value: i64) -> Result<(), ServiceError> {
        self.put(path, Value::from(value), Kind::Integer)
    }
    pub fn put_bool(&mut self, path: &[&str], value: bool) -> Result<(), ServiceError> {
        self.put(path, Value::from(value), Kind::Boolean)
    }

    /// Sets a scalar of the given kind: an existing value must be of the same kind, and a missing path
    /// is made (tables on the way as needed).
    fn put(&mut self, path: &[&str], value: Value, kind: Kind) -> Result<(), ServiceError> {
        check_key_path(path)?;
        match self.document.at(path, Paths::Indexed) {
            Some(existing) => {
                if matches!(existing.kind(), Kind::Table | Kind::ArrayOfTables) {
                    return Err(wrong_toml_type("scalar", path));
                }
                if existing.kind() != kind {
                    return Err(wrong_toml_type(
                        match kind {
                            Kind::String => "string",
                            Kind::Integer => "integer",
                            _ => "boolean",
                        },
                        path,
                    ));
                }
                if existing.to_value() == value {
                    return Ok(());
                }
            }
            None => self.check_parents(path)?,
        }
        self.document
            .set(path, &value)
            .map_err(|error| ServiceError::new("E_TOML_EDIT", error.to_string()))
    }

    /// `view` for the getters of formats before 102 (text, text lists, keys, integers, booleans),
    /// whose documented code for a path with no value is `E_TOML_TYPE`.
    fn older_view(&self, path: &[&str]) -> Result<guion_toml::View<'_>, ServiceError> {
        self.view(path).map_err(|mut problem| {
            problem.code = "E_TOML_TYPE".into();
            problem
        })
    }
    /// What the path names: in an array, a decimal segment is a position.
    fn view(&self, path: &[&str]) -> Result<guion_toml::View<'_>, ServiceError> {
        self.document
            .at(path, Paths::Indexed)
            .ok_or_else(|| self.missing(path))
    }
    /// Says which segment of a path leads nowhere, and why.
    fn missing(&self, path: &[&str]) -> ServiceError {
        let mut depth = 0;
        while depth < path.len()
            && self
                .document
                .contains(&path[..=depth], Paths::Indexed)
        {
            depth += 1;
        }
        let (Some(segment), Some(parent)) = (
            path.get(depth),
            self.document.at(&path[..depth], Paths::Indexed),
        ) else {
            return ServiceError::new(
                "E_TOML_MISSING",
                format!("there is no value at {}", path_text(path)),
            );
        };
        let parent_name = path_text(&path[..depth]);
        let position = !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_digit());
        let why = match parent.kind() {
            Kind::Table | Kind::InlineTable => format!("{parent_name} has no key `{segment}`"),
            Kind::Array | Kind::ArrayOfTables if position => {
                let count = parent.len().unwrap_or(0);
                let noun = if count == 1 { "item" } else { "items" };
                format!("{parent_name} has {count} {noun}, counted from 0")
            }
            Kind::Array | Kind::ArrayOfTables => format!(
                "{parent_name} is an array, so `{segment}` must be a position such as `0`"
            ),
            other => format!(
                "{parent_name} is a {}, which holds no other values",
                other.name()
            ),
        };
        ServiceError::new(
            "E_TOML_MISSING",
            format!("there is no value at {}: {why}", path_text(path)),
        )
    }
    pub fn kind(&self, path: &[&str]) -> Result<&'static str, ServiceError> {
        Ok(self.view(path)?.kind().name())
    }
    pub fn len(&self, path: &[&str]) -> Result<usize, ServiceError> {
        self.view(path)?
            .len()
            .ok_or_else(|| wrong_toml_type("an array or a table", path))
    }
    pub fn value(&self, path: &[&str]) -> Result<Value, ServiceError> {
        Ok(self.view(path)?.to_value())
    }
    pub fn get_float(&self, path: &[&str]) -> Result<f64, ServiceError> {
        self.view(path)?
            .as_float()
            .ok_or_else(|| wrong_toml_type("float", path))
    }
    pub fn get_datetime(&self, path: &[&str]) -> Result<String, ServiceError> {
        self.view(path)?
            .as_datetime()
            .map(|moment| moment.to_string())
            .ok_or_else(|| wrong_toml_type("a date or time", path))
    }
    pub fn get_instant(&self, path: &[&str]) -> Result<i64, ServiceError> {
        self.view(path)?
            .as_datetime()
            .and_then(|moment| moment.unix_microseconds())
            .ok_or_else(|| wrong_toml_type("an offset date-time", path))
    }
    pub fn put_float(&mut self, path: &[&str], value: f64) -> Result<(), ServiceError> {
        self.put(path, Value::Float(value), Kind::Float)
    }
    pub fn put_datetime(&mut self, path: &[&str], value: &str) -> Result<(), ServiceError> {
        let moment = guion_toml::Datetime::parse(
            value,
            self.document.version() == guion_toml::Version::V1_1,
        )
        .map_err(|error| ServiceError::new("E_TOML_DATETIME", error.to_string()))?;
        let kind = match moment.kind() {
            guion_toml::DatetimeKind::Offset => Kind::OffsetDateTime,
            guion_toml::DatetimeKind::LocalDateTime => Kind::LocalDateTime,
            guion_toml::DatetimeKind::LocalDate => Kind::LocalDate,
            guion_toml::DatetimeKind::LocalTime => Kind::LocalTime,
        };
        self.put(path, Value::Datetime(moment), kind)
    }
    pub fn put_value(
        &mut self,
        path: &[&str],
        value: &Value,
        inline: bool,
    ) -> Result<(), ServiceError> {
        check_key_path(path)?;
        if self
            .document
            .at(path, Paths::Indexed)
            .is_none_or(|existing| existing.to_value() != *value)
        {
            for end in 1..path.len() {
                if let Some(view) = self.document.at(&path[..end], Paths::Indexed) {
                    if !matches!(
                        view.kind(),
                        Kind::Table | Kind::InlineTable | Kind::Array | Kind::ArrayOfTables
                    ) {
                        return Err(ServiceError::new(
                            "E_TOML_TYPE",
                            format!("{} is not a table", path[end - 1]),
                        ));
                    }
                }
            }
            let edited = if inline {
                self.document.set_inline(path, value)
            } else {
                self.document.set(path, value)
            };
            edited.map_err(|error| ServiceError::new("E_TOML_EDIT", error.to_string()))?;
        }
        Ok(())
    }
    pub fn remove(&mut self, path: &[&str]) -> Result<bool, ServiceError> {
        check_key_path(path)?;
        self.document
            .remove(path)
            .map_err(|error| ServiceError::new("E_TOML_EDIT", error.to_string()))
    }

    /// Every value on the way to a new key must be a table (written with a header or inline), an
    /// array entered by a position, or not there yet.
    pub fn check_parents(&self, path: &[&str]) -> Result<(), ServiceError> {
        for end in 1..path.len() {
            if let Some(view) = self.document.at(&path[..end], Paths::Indexed) {
                let entered = match view.kind() {
                    Kind::Table | Kind::InlineTable => true,
                    Kind::Array | Kind::ArrayOfTables => {
                        path[end].bytes().all(|byte| byte.is_ascii_digit())
                    }
                    _ => false,
                };
                if !entered {
                    return Err(ServiceError::new(
                        "E_TOML_TYPE",
                        format!("{} is not a table", path[end - 1]),
                    ));
                }
            }
        }
        Ok(())
    }
}

fn path_text(path: &[&str]) -> String {
    if path.is_empty() {
        "the document".to_owned()
    } else {
        path.join(".")
    }
}

pub fn check_key_path(path: &[&str]) -> Result<(), ServiceError> {
    if path.is_empty() || path.iter().any(|key| key.is_empty()) {
        return Err(ServiceError::new(
            "E_TOML_KEY",
            "TOML key path must contain non-empty segments",
        ));
    }
    Ok(())
}

fn wrong_toml_type(expected: &str, path: &[&str]) -> ServiceError {
    ServiceError::new(
        "E_TOML_TYPE",
        format!("{} must be {expected}", path.join(".")),
    )
}
