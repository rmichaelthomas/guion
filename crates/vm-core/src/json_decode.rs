//! Duplicate-key-aware JSON decoding, shared by the native host and the browser host so both
//! parse `json_parse` input identically.

use guion_json::{Code, Duplicates, Parser, ValueBuilder};
use guion_model::{SharedJson, SharedJsonBuilder, SharedText};

use crate::{encoded_json_string_len, JsonMetrics};

/// The line and column (both 1-based) of byte `offset` in `source`.
pub fn source_position(source: &str, offset: usize) -> (usize, usize) {
    let prefix = &source[..offset.min(source.len())];
    let line = prefix.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = prefix.rsplit('\n').next().unwrap_or("").len() + 1;
    (line, column)
}

#[derive(Debug)]
pub enum JsonDecodeError {
    Parse(guion_json::Error),
    DuplicateKey {
        key: String,
        line: usize,
        column: usize,
    },
}

impl From<guion_json::Error> for JsonDecodeError {
    fn from(error: guion_json::Error) -> Self {
        match error.code() {
            Code::DuplicateKey(key) => JsonDecodeError::DuplicateKey {
                key: key.to_string(),
                line: error.line(),
                column: error.column(),
            },
            _ => JsonDecodeError::Parse(error),
        }
    }
}

/// Parses `source` as one JSON document, failing when an object repeats a key.
pub fn parse_unique_json(source: &str) -> Result<guion_json::Value, JsonDecodeError> {
    Parser::from_str(source)
        .duplicates(Duplicates::Reject)
        .parse_document(&mut ValueBuilder)
        .map_err(JsonDecodeError::from)
}

/// Parses `source` straight into the language's shared JSON tree, failing when an object repeats
/// a key.
pub fn parse_unique_shared_json(source: &str) -> Result<SharedJson, JsonDecodeError> {
    Parser::from_str(source)
        .duplicates(Duplicates::Reject)
        .parse_document(&mut SharedJsonBuilder)
        .map_err(JsonDecodeError::from)
}

/// Parses `source` as [`parse_unique_shared_json`] does and measures the value as it is built, so
/// the limits can be checked and the allocation charged without walking the finished value. The
/// metrics equal those [`crate::shared_json_metrics`] gives for the result.
pub fn parse_unique_measured_json(
    source: &str,
    max_integer_digits: usize,
) -> Result<(SharedJson, JsonMetrics), JsonDecodeError> {
    let mut builder = MeasuringBuilder {
        inner: SharedJsonBuilder,
        max_integer_digits,
        open: 0,
        metrics: JsonMetrics {
            depth: 0,
            item_count: 0,
            oversized_integer: false,
            allocation_bytes: 0,
            encoded_len: 0,
        },
    };
    let value = Parser::from_str(source)
        .duplicates(Duplicates::Reject)
        .parse_document(&mut builder)
        .map_err(JsonDecodeError::from)?;
    Ok((value, builder.metrics))
}

/// The longest key [`repeated_key`] remembers.
const REPEATED_KEY_BYTES: usize = 32;

/// How many keys a thread remembers.
const REPEATED_KEYS: usize = 64;

thread_local! {
    /// The keys this thread parsed last, one per slot.
    static RECENT_KEYS: std::cell::RefCell<[Option<SharedText>; REPEATED_KEYS]> =
        const { std::cell::RefCell::new([const { None }; REPEATED_KEYS]) };
}

/// The text for a member's key. The lines of a stream repeat their keys, so a short key that
/// this thread parsed recently is that same text again and no new text is made for it. The
/// texts are the parsing thread's own values, as the texts of its locals are.
pub(crate) fn repeated_key(text: &str) -> SharedText {
    if text.len() > REPEATED_KEY_BYTES {
        return SharedText::from(text);
    }
    let mut slot = text.len();
    for byte in text.bytes() {
        slot = slot.wrapping_mul(31).wrapping_add(usize::from(byte));
    }
    RECENT_KEYS.with(|keys| {
        let Ok(mut keys) = keys.try_borrow_mut() else {
            return SharedText::from(text);
        };
        let known = &mut keys[slot % REPEATED_KEYS];
        match known {
            Some(key) if key.as_ref() as &str == text => SharedText::clone(key),
            _ => {
                let key = SharedText::from(text);
                *known = Some(SharedText::clone(&key));
                key
            }
        }
    })
}

/// [`SharedJsonBuilder`] with running totals. The items and encoded bytes are sums over the nodes
/// of the value and the depth is the most containers open at once. The allocation charge is that of
/// the outermost node alone, which is the node finished last. A repeated key fails the parse, so no
/// node counted here is dropped from the result.
struct MeasuringBuilder {
    inner: SharedJsonBuilder,
    max_integer_digits: usize,
    open: usize,
    metrics: JsonMetrics,
}

impl MeasuringBuilder {
    #[inline]
    fn node(&mut self, extra_bytes: usize, encoded_len: usize) {
        self.metrics.allocation_bytes =
            std::mem::size_of::<SharedJson>().saturating_add(extra_bytes);
        self.metrics.encoded_len = self.metrics.encoded_len.saturating_add(encoded_len);
    }

    #[inline]
    fn enter(&mut self) {
        self.open += 1;
        self.metrics.depth = self.metrics.depth.max(self.open);
    }

    /// Counts a member that is about to be added to `object`.
    #[inline]
    fn count_member(
        &mut self,
        object: &mut <Self as guion_json::Builder>::Object,
        key: &SharedText,
    ) {
        object.1 = object.1.saturating_add(crate::json_member_bytes(key));
        self.metrics.encoded_len = self
            .metrics
            .encoded_len
            .saturating_add(encoded_json_string_len(key))
            .saturating_add(1);
    }

    #[inline]
    fn leave(&mut self, items: usize, extra_bytes: usize) {
        self.open -= 1;
        self.metrics.item_count = self.metrics.item_count.saturating_add(items);
        self.node(extra_bytes, 2usize.saturating_add(items.saturating_sub(1)));
    }
}

impl guion_json::Builder for MeasuringBuilder {
    type Value = SharedJson;
    type Array = <SharedJsonBuilder as guion_json::Builder>::Array;
    /// The object and what its members are charged.
    type Object = (<SharedJsonBuilder as guion_json::Builder>::Object, usize);
    type Key = SharedText;

    fn null(&mut self) -> SharedJson {
        self.node(0, 4);
        self.inner.null()
    }

    fn boolean(&mut self, value: bool) -> SharedJson {
        self.node(0, if value { 4 } else { 5 });
        self.inner.boolean(value)
    }

    fn number(&mut self, number: guion_json::Number) -> SharedJson {
        let text = number.as_str();
        let digits = text.strip_prefix('-').unwrap_or(text);
        if digits.len() > self.max_integer_digits
            && digits.bytes().all(|byte| byte.is_ascii_digit())
        {
            self.metrics.oversized_integer = true;
        }
        let len = text.len();
        self.node(len, len);
        self.inner.number(number)
    }

    fn string(&mut self, text: &str) -> SharedJson {
        self.node(text.len(), encoded_json_string_len(text));
        self.inner.string(text)
    }

    fn new_array(&mut self) -> Self::Array {
        self.enter();
        self.inner.new_array()
    }

    fn push(&mut self, array: &mut Self::Array, value: SharedJson) {
        self.inner.push(array, value);
    }

    fn finish_array(&mut self, array: Self::Array) -> SharedJson {
        let extra = crate::json_array_bytes(array.capacity());
        self.leave(array.len(), extra);
        self.inner.finish_array(array)
    }

    fn new_object(&mut self) -> Self::Object {
        self.enter();
        (self.inner.new_object(), 0)
    }

    fn contains(&self, object: &Self::Object, key: &str) -> bool {
        self.inner.contains(&object.0, key)
    }

    fn key(&mut self, text: &str) -> SharedText {
        repeated_key(text)
    }

    fn insert(&mut self, object: &mut Self::Object, key: SharedText, value: SharedJson) {
        self.count_member(object, &key);
        self.inner.insert(&mut object.0, key, value);
    }

    fn vacancy(&self, object: &Self::Object, key: &str) -> Option<usize> {
        self.inner.vacancy(&object.0, key)
    }

    fn insert_new(
        &mut self,
        object: &mut Self::Object,
        place: usize,
        key: SharedText,
        value: SharedJson,
    ) {
        self.count_member(object, &key);
        self.inner.insert_new(&mut object.0, place, key, value);
    }

    fn finish_object(&mut self, object: Self::Object) -> SharedJson {
        let (object, members) = object;
        self.leave(
            object.len(),
            crate::json_object_bytes().saturating_add(members),
        );
        self.inner.finish_object(object)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A short key parsed twice is one text, a long key is a text of its own each time, and the
    /// value is the one a parse that remembers nothing gives, for small and large objects.
    #[test]
    fn repeated_keys_are_one_text_and_the_value_is_unchanged() {
        let first = repeated_key("status");
        let again = repeated_key("status");
        assert!(SharedText::ptr_eq(&first, &again));
        assert_eq!(&*again, "status");
        let long = "k".repeat(REPEATED_KEY_BYTES + 1);
        assert!(!SharedText::ptr_eq(
            &repeated_key(&long),
            &repeated_key(&long)
        ));
        // Keys that land in one slot replace each other and stay right.
        for round in 0..3 {
            for n in 0..(REPEATED_KEYS * 4) {
                let key = format!("key{n}");
                assert_eq!(&*repeated_key(&key), key.as_str(), "round {round}");
            }
        }
        let wide = format!(
            "{{{}}}",
            (0..40)
                .map(|n| format!("\"k{}\":{n}", (n * 7) % 40))
                .collect::<Vec<_>>()
                .join(",")
        );
        for source in [
            "{\"status\":200,\"path\":\"/a\",\"status2\":{\"status\":1}}",
            "{\"\":1,\"é\":2,\"a\\nb\":3}",
            wide.as_str(),
        ] {
            for _ in 0..2 {
                let (measured, _) = parse_unique_measured_json(source, 100).unwrap();
                let plain = parse_unique_shared_json(source).unwrap();
                assert!(measured == plain, "{source}");
                assert_eq!(
                    guion_json::to_string(&measured).unwrap(),
                    guion_json::to_string(&plain).unwrap()
                );
                assert_eq!(
                    guion_json::to_string(&guion_model::SharedJsonInOrder(&measured)).unwrap(),
                    guion_json::to_string(&guion_model::SharedJsonInOrder(&plain)).unwrap()
                );
            }
        }
        assert!(matches!(
            parse_unique_measured_json("{\"status\":1,\"status\":2}", 100),
            Err(JsonDecodeError::DuplicateKey { .. })
        ));
    }

    /// The totals kept while parsing are the ones a walk of the finished value gives.
    #[test]
    fn a_value_measured_while_built_measures_as_walking_it_does() {
        let deep = format!("{}1{}", "[".repeat(70), "]".repeat(70));
        let mut documents: Vec<String> = [
            "null",
            "true",
            "false",
            "0",
            "-0",
            "1.10",
            "1e400",
            "123456789012345678901234567890",
            "-123456",
            "\"\"",
            "\"a\\\"b\\\\c\\n\\u0001é\"",
            "[]",
            "{}",
            "[1,2,3,[],[[{}]]]",
            "{\"a\":{\"b\":[1,{\"c\":null}]},\"d\\n\":\"e\",\"f\":[true,false]}",
        ]
        .map(String::from)
        .into();
        documents.push(deep);
        documents.push(format!("[{}]", vec!["[1]"; 100].join(",")));
        for source in &documents {
            for digits in [3, 10_000] {
                let (value, built) = parse_unique_measured_json(source, digits).unwrap();
                let walked = crate::shared_json_metrics(&value, digits);
                assert_eq!(
                    (
                        built.depth,
                        built.item_count,
                        built.oversized_integer,
                        built.allocation_bytes,
                        built.encoded_len
                    ),
                    (
                        walked.depth,
                        walked.item_count,
                        walked.oversized_integer,
                        walked.allocation_bytes,
                        walked.encoded_len
                    ),
                    "{source} with {digits} digits"
                );
            }
        }
    }
}
