//! `std:html` (artifact format 118): the `Op::Html` instructions, run by `guion-html`. They need no
//! host capability, so the native runtime and the browser VM run this same code.
//!
//! Every limit a guest passes is capped by the instance's own ceilings (`max_nodes` by
//! `max_collection_items`), and a tree is charged to the allocation limit as it is built.

use crate::{Budget, VmLimits};
use guion_html::{builder, dom, entity, lxml, sanitize, sniff, text, tokenizer};
use guion_model::{BigInt, HtmlFunction, RuntimeError, Shared, Span, Value};

fn invalid(what: &str, span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_TYPE_INVALID",
        format!("an HTML instruction requires {what}"),
        span,
    )
}

fn text_of(value: &Value, span: Span) -> Result<&str, RuntimeError> {
    match value {
        Value::Text(text) => Ok(text),
        _ => Err(invalid("Text", span)),
    }
}

fn bool_of(value: &Value, span: Span) -> Result<bool, RuntimeError> {
    match value {
        Value::Bool(value) => Ok(*value),
        _ => Err(invalid("Bool", span)),
    }
}

fn texts_of(value: &Value, span: Span) -> Result<Vec<String>, RuntimeError> {
    let Value::List(items) = value else {
        return Err(invalid("List[Text]", span));
    };
    items
        .iter()
        .map(|item| text_of(item, span).map(str::to_owned))
        .collect()
}

fn texts(items: Vec<String>) -> Value {
    Value::from_list_items(items.into_iter().map(|t| Value::Text(t.into())).collect())
}

fn ints(items: Vec<i64>) -> Value {
    Value::from_list_items(
        items
            .into_iter()
            .map(|n| Value::Int(BigInt::from_i64(n)))
            .collect(),
    )
}

fn failure(code: &str, message: String) -> Value {
    Value::ResultErr(Box::new(crate::pure_host::entropy_error_value(
        code, message,
    )))
}

fn success(value: Value) -> Value {
    Value::ResultOk(Box::new(value))
}

fn too_large() -> Value {
    failure(
        "E_HTML_LIMIT",
        "the page needs more memory than the allocation limit allows".to_owned(),
    )
}

/// The bounds of a parse: the guest's, capped by the instance's.
fn capped(mut limits: builder::Limits, vm: &VmLimits) -> builder::Limits {
    limits.max_nodes = limits.max_nodes.min(vm.max_collection_items);
    limits.max_bytes = limits.max_bytes.min(vm.max_text_bytes.saturating_mul(4));
    limits
}

fn link(document: &dom::Document) -> Value {
    let count = document.nodes.len();
    // Nodes are numbered in document order, leaving out those the parser removed.
    let mut order = Vec::with_capacity(count);
    let mut work = vec![0usize];
    while let Some(id) = work.pop() {
        order.push(id);
        work.extend(document.nodes[id].children.iter().rev().copied());
    }
    let mut number = vec![-1i64; count];
    for (at, &id) in order.iter().enumerate() {
        number[id] = at as i64;
    }
    let size = order.len();
    let (mut kind, mut namespace, mut name, mut data) = (
        Vec::with_capacity(size),
        Vec::with_capacity(size),
        Vec::with_capacity(size),
        Vec::with_capacity(size),
    );
    let (mut parent, mut first, mut last, mut next) = (
        vec![-1i64; size],
        vec![-1i64; size],
        vec![-1i64; size],
        vec![-1i64; size],
    );
    let (mut attr_start, mut attr_count) = (Vec::with_capacity(size), Vec::with_capacity(size));
    let (mut attr_name, mut attr_value) = (Vec::new(), Vec::new());
    for (at, &id) in order.iter().enumerate() {
        let node = &document.nodes[id];
        kind.push(node.kind.name().to_owned());
        namespace.push(if node.kind == dom::Kind::Element {
            node.namespace.name().to_owned()
        } else {
            String::new()
        });
        name.push(node.name.clone());
        data.push(node.data.clone());
        attr_start.push(attr_name.len() as i64);
        attr_count.push(node.attrs.len() as i64);
        for attribute in &node.attrs {
            attr_name.push(attribute.name.clone());
            attr_value.push(attribute.value.clone());
        }
        let mut before: Option<usize> = None;
        for &child in &node.children {
            let child = number[child] as usize;
            parent[child] = at as i64;
            match before {
                Some(before) => next[before] = child as i64,
                None => first[at] = child as i64,
            }
            last[at] = child as i64;
            before = Some(child);
        }
    }
    Value::Record(
        "HtmlDocument".into(),
        Shared::new(vec![
            Value::Text(document.quirks.into()),
            texts(kind),
            texts(namespace),
            texts(name),
            texts(data),
            ints(parent),
            ints(first),
            ints(last),
            ints(next),
            ints(attr_start),
            ints(attr_count),
            texts(attr_name),
            texts(attr_value),
        ]),
    )
}

/// Runs one `Op::Html` function over its operands (in push order).
pub fn run_html(
    function: HtmlFunction,
    operands: Vec<Value>,
    vm: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let value = match function {
        HtmlFunction::Read => {
            let Value::Bytes(source) = &operands[0] else {
                return Err(invalid("Bytes", span));
            };
            let context = text_of(&operands[1], span)?;
            let sniffing = bool_of(&operands[2], span)?;
            let Value::List(given) = &operands[3] else {
                return Err(invalid("List[Int]", span));
            };
            let given: Vec<usize> = given
                .iter()
                .map(|v| match v {
                    Value::Int(n) => usize::try_from(n.to_i64().unwrap_or(i64::MAX)).unwrap_or(0),
                    _ => 0,
                })
                .collect();
            if given.len() != 4 {
                return Err(invalid("four limits", span));
            }
            let limits = capped(
                builder::Limits {
                    max_bytes: given[0],
                    max_depth: given[1],
                    max_nodes: given[2],
                    max_attributes: given[3],
                },
                vm,
            );
            if source.len() > limits.max_bytes {
                return Ok(failure(
                    "E_HTML_LIMIT",
                    format!(
                        "the page is longer than {} bytes (max_bytes)",
                        limits.max_bytes
                    ),
                ));
            }
            if !budget.allocate(source.len().saturating_mul(3)) {
                return Ok(too_large());
            }
            let page = if sniffing {
                sniff::decode(source)
            } else {
                String::from_utf8_lossy(source).into_owned()
            };
            let page = tokenizer::normalize_newlines(&page);
            let context = (!context.is_empty()).then_some(context);
            match builder::parse(&page, context, false, limits) {
                Ok(document) => {
                    if !budget.allocate(document.nodes.len().saturating_mul(lxml::NODE_BYTES)) {
                        return Ok(too_large());
                    }
                    success(link(&document))
                }
                Err(message) => failure("E_HTML_LIMIT", message),
            }
        }
        HtmlFunction::InnerText => {
            let source = text_of(&operands[0], span)?;
            let context = text_of(&operands[1], span)?;
            let options = text::Options {
                links: bool_of(&operands[2], span)?,
                images: bool_of(&operands[3], span)?,
                bullet: text_of(&operands[4], span)?.to_owned(),
                quote: text_of(&operands[5], span)?.to_owned(),
            };
            if options.bullet.len() > 64 || options.quote.len() > 64 {
                return Ok(failure(
                    "E_HTML_LIMIT",
                    "a list bullet or quote mark is longer than 64 bytes".to_owned(),
                ));
            }
            if !budget.allocate(source.len().saturating_mul(4)) {
                return Ok(too_large());
            }
            let page = tokenizer::normalize_newlines(source);
            let limits = capped(builder::Limits::default(), vm);
            let context = (!context.is_empty()).then_some(context);
            // Read as a browser with scripts reads it: what `noscript` holds is not shown.
            match builder::parse(&page, context, true, limits) {
                Ok(document) => {
                    let shown = text::to_text(&document, 0, &options);
                    if !budget.allocate(shown.len()) {
                        return Ok(too_large());
                    }
                    success(Value::Text(shown.into()))
                }
                Err(message) => failure("E_HTML_LIMIT", message),
            }
        }
        HtmlFunction::Sanitize => {
            let source = text_of(&operands[0], span)?;
            let set = |at: usize| -> Result<std::collections::HashSet<String>, RuntimeError> {
                Ok(texts_of(&operands[at], span)?
                    .into_iter()
                    .map(|item| item.to_ascii_lowercase())
                    .collect())
            };
            let policy = sanitize::Policy {
                elements: set(1)?,
                attributes: set(2)?,
                schemes: set(3)?,
                data_images: bool_of(&operands[4], span)?,
                remote_images: bool_of(&operands[5], span)?,
                styles: bool_of(&operands[6], span)?,
            };
            if !budget.allocate(source.len().saturating_mul(8)) {
                return Ok(too_large());
            }
            let limits = capped(builder::Limits::default(), vm);
            match sanitize::sanitize(source, &policy, limits) {
                Ok(cleaned) => success(Value::Record(
                    "HtmlSanitized".into(),
                    Shared::new(vec![
                        Value::Text(cleaned.html.into()),
                        texts(cleaned.removed),
                        texts(cleaned.remote_images),
                    ]),
                )),
                Err(message) => failure("E_HTML_LIMIT", message),
            }
        }
        HtmlFunction::Decode => {
            let source = text_of(&operands[0], span)?;
            let attribute = bool_of(&operands[1], span)?;
            crate::charge_allocation(budget, source.len(), span)?;
            Value::Text(entity::decode(source, attribute).into())
        }
        HtmlFunction::Encode => {
            let source = text_of(&operands[0], span)?;
            crate::charge_allocation(budget, source.len().saturating_mul(10), span)?;
            Value::Text(entity::encode(source).into())
        }
    };
    Ok(value)
}
