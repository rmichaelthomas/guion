//! `std:xml` and the text-encoding functions of `std:encoding` (artifact format 105): the
//! `Op::Xml` and `Op::Charset` instructions, run by `guion-xml` and `guion-encodings`. They need
//! no host capability, so the native runtime and the browser VM run this same code.
//!
//! Documents, readers and writers are instance-owned native resources (`XmlDocument`,
//! `XmlReader`, `XmlWriter`), kept in an [`XmlRegistry`] like TOML documents. Every limit a guest
//! passes is capped by the instance's own ceilings: `max_text_bytes` by `[runtime]
//! max_text_bytes`, `max_bytes` by the decompression ceiling, and the lists a function returns by
//! `max_collection_items`.

use crate::services::ServiceError;
use crate::{charge_allocation, new_value_allocation, Budget, VmLimits};
use guion_model::{
    BigInt, CharsetFunction, NativeResourceValue, RecordName, RuntimeError, Shared, SharedText,
    Span, Value, XmlFunction,
};
use guion_xml::{Document, Limits, Name, Pull, Reader, Writer, XmlError};
use std::collections::HashMap;

pub struct XmlReaderState {
    reader: Reader,
    /// The file a file reader reads, fed by the guest; empty for an in-memory source.
    path: String,
}

/// Instance-owned XML documents, readers and writers.
pub struct XmlRegistry {
    owner: u64,
    next_id: u64,
    documents: HashMap<u64, Document>,
    readers: HashMap<u64, XmlReaderState>,
    writers: HashMap<u64, Writer>,
    /// The names of the records an event is made of, as the program's own definitions hold
    /// them; found on the first event.
    event_names: Option<EventNames>,
}

impl Default for XmlRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for XmlRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "XmlRegistry({} documents, {} readers, {} writers)",
            self.documents.len(),
            self.readers.len(),
            self.writers.len()
        )
    }
}

impl XmlRegistry {
    pub fn new() -> Self {
        XmlRegistry {
            owner: crate::services::next_service_owner(),
            next_id: 1,
            documents: HashMap::new(),
            readers: HashMap::new(),
            writers: HashMap::new(),
            event_names: None,
        }
    }

    pub fn open_count(&self) -> usize {
        self.documents.len() + self.readers.len() + self.writers.len()
    }

    pub fn close_all(&mut self) {
        self.documents.clear();
        self.readers.clear();
        self.writers.clear();
    }

    fn id(&mut self) -> Result<u64, ServiceError> {
        let id = self.next_id;
        self.next_id = self
            .next_id
            .checked_add(1)
            .ok_or_else(|| ServiceError::new("E_RESOURCE_LIMIT", "XML handle space exhausted"))?;
        Ok(id)
    }

    fn handle(&self, kind: &'static str, id: u64) -> Value {
        Value::NativeResource(Shared::new(NativeResourceValue::new(kind, self.owner, id)))
    }
}

fn resource(value: &Value, kind: &str, owner: u64, span: Span) -> Result<u64, RuntimeError> {
    let (resource_owner, id) = crate::runtime_service_resource(value, kind, span)?;
    if resource_owner != owner {
        return Err(RuntimeError::new(
            "E_RESOURCE_OWNER",
            format!("the {kind} belongs to another runtime instance"),
            span,
        ));
    }
    Ok(id)
}

pub(crate) fn xml_error(error: XmlError) -> ServiceError {
    let mut service = ServiceError::new(error.code, error.message);
    service.line = error.line;
    service.column = error.column;
    service
}

fn closed(kind: &str) -> ServiceError {
    ServiceError::new("E_RESOURCE_CLOSED", format!("the {kind} is closed"))
}

fn text(value: &Value, span: Span) -> Result<String, RuntimeError> {
    match value {
        Value::Text(text) => Ok(text.to_string()),
        _ => Err(RuntimeError::new("R_TYPE_INVALID", "expected Text", span)),
    }
}

fn int(value: &Value, span: Span) -> Result<i64, RuntimeError> {
    match value {
        Value::Int(value) => Ok(value.to_i64().unwrap_or(i64::MAX)),
        _ => Err(RuntimeError::new("R_TYPE_INVALID", "expected Int", span)),
    }
}

fn bytes(value: &Value, span: Span) -> Result<Shared<Vec<u8>>, RuntimeError> {
    match value {
        Value::Bytes(bytes) => Ok(bytes.clone()),
        _ => Err(RuntimeError::new("R_TYPE_INVALID", "expected Bytes", span)),
    }
}

fn text_list(items: Vec<String>) -> Value {
    Value::from_list_items(
        items
            .into_iter()
            .map(|item| Value::Text(SharedText::from(item.as_str())))
            .collect(),
    )
}

fn text_value(text: &str) -> Value {
    Value::Text(SharedText::from(text))
}

fn int_value(value: i64) -> Value {
    Value::Int(BigInt::from_i64(value))
}

fn name_of(namespace: String, local: String, prefix: String) -> Name {
    Name {
        namespace,
        local,
        prefix,
    }
}

/// The guest's `XmlLimits` as a list of six Ints, capped by the instance's ceilings.
pub(crate) fn limits(
    value: &Value,
    vm: &VmLimits,
    ceiling: u64,
    span: Span,
) -> Result<Result<Limits, ServiceError>, RuntimeError> {
    let Value::List(items) = value else {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "XML limits must be List[Int]",
            span,
        ));
    };
    if items.len() != 6 {
        return Err(RuntimeError::new(
            "R_TYPE_INVALID",
            "XML limits hold six values",
            span,
        ));
    }
    let mut numbers = [0i64; 6];
    for (index, item) in items.iter().enumerate() {
        numbers[index] = int(item, span)?;
        if numbers[index] < 0 {
            return Ok(Err(ServiceError::new(
                "E_XML_LIMIT",
                "XML limits must not be negative",
            )));
        }
    }
    let [max_bytes, max_depth, max_attributes, max_name_bytes, max_text_bytes, max_nodes] =
        numbers.map(|n| n as u64);
    Ok(Ok(Limits {
        max_bytes: max_bytes.min(ceiling),
        max_depth: max_depth as usize,
        max_attributes: max_attributes as usize,
        max_name_bytes: (max_name_bytes as usize).min(vm.max_text_bytes),
        max_text_bytes: (max_text_bytes as usize).min(vm.max_text_bytes),
        max_nodes: max_nodes as usize,
    }))
}

fn check_list(len: usize, vm: &VmLimits, span: Span) -> Result<(), RuntimeError> {
    if len > vm.max_collection_items {
        return Err(RuntimeError::new(
            "R_COLLECTION_LIMIT",
            "an XML list exceeds the configured item limit",
            span,
        ));
    }
    Ok(())
}

fn check_text(len: usize, vm: &VmLimits, span: Span) -> Result<(), RuntimeError> {
    if len > vm.max_text_bytes {
        return Err(RuntimeError::new(
            "R_TEXT_LIMIT",
            "XML text exceeds the configured text byte limit",
            span,
        ));
    }
    Ok(())
}

fn ok(value: Value) -> Result<Value, ServiceError> {
    Ok(value)
}

fn fallible(result: Result<Value, ServiceError>) -> Value {
    crate::service_result_value(result)
}

/// The fields of one event, as `XmlFunction::Next` returns them.
fn event_fields(event: guion_xml::Event) -> Vec<String> {
    let mut fields = Vec::with_capacity(6 + event.attributes.len() * 4);
    fields.push(event.kind.name().to_owned());
    fields.push(event.name.namespace);
    fields.push(event.name.local);
    fields.push(event.name.prefix);
    fields.push(event.text);
    fields.push(if event.empty { "1" } else { "0" }.to_owned());
    for (name, value) in event.attributes {
        fields.push(name.namespace);
        fields.push(name.local);
        fields.push(name.prefix);
        fields.push(value);
    }
    fields
}

/// The names of the three records an event is made of.
#[derive(Clone)]
struct EventNames {
    event: RecordName,
    name: RecordName,
    attribute: RecordName,
}

impl EventNames {
    /// The names as `records` hold them, so a value made here is a record of the program's
    /// by the pointer of its name. A definition that is missing (the program does not import
    /// `std:xml`, which then cannot call this) is named by its text.
    fn of(records: &[guion_model::RecordDefinition]) -> Self {
        let named = |name: &str| {
            records
                .iter()
                .find(|record| record.name.as_str() == name)
                .map(|record| record.name.clone())
                .unwrap_or_else(|| RecordName::from(name))
        };
        EventNames {
            event: named("XmlEvent"),
            name: named("XmlName"),
            attribute: named("XmlAttribute"),
        }
    }
}

/// The texts every event repeats.
struct EventParts {
    /// The kinds in the order of [`kind_index`], then `"more"`.
    kinds: [SharedText; 8],
    empty: SharedText,
}

fn event_parts() -> &'static EventParts {
    static PARTS: std::sync::OnceLock<EventParts> = std::sync::OnceLock::new();
    PARTS.get_or_init(|| EventParts {
        kinds: [
            "start",
            "end",
            "text",
            "cdata",
            "comment",
            "instruction",
            "eof",
            "more",
        ]
        .map(SharedText::immortal),
        empty: SharedText::immortal(""),
    })
}

fn kind_index(kind: guion_xml::EventKind) -> usize {
    use guion_xml::EventKind as K;
    match kind {
        K::Start => 0,
        K::End => 1,
        K::Text => 2,
        K::CData => 3,
        K::Comment => 4,
        K::Instruction => 5,
        K::Eof => 6,
    }
}

/// What a record of `fields` fields named `name` is charged, as `MakeRecord` charges it.
fn record_charge(name: &RecordName, fields: usize) -> usize {
    std::mem::size_of::<Vec<Value>>()
        .saturating_add(fields.saturating_mul(std::mem::size_of::<Value>()))
        .saturating_add(name.len())
}

/// A text of an event. An empty text is one shared text, and a name, which a document
/// repeats, is the text this thread made for it last.
fn event_text(parts: &EventParts, text: &str, repeats: bool) -> Value {
    Value::Text(if text.is_empty() {
        parts.empty.clone()
    } else if repeats {
        crate::json_decode::repeated_key(text)
    } else {
        SharedText::from(text)
    })
}

fn name_record(names: &EventNames, parts: &EventParts, name: &Name) -> Value {
    Value::Record(
        names.name.clone(),
        Shared::new(vec![
            event_text(parts, &name.namespace, true),
            event_text(parts, &name.local, true),
            event_text(parts, &name.prefix, true),
        ]),
    )
}

/// One event as the `XmlEvent` record of `std:xml`, and what it is charged beyond the record
/// itself: the records and the list inside it and the bytes of its texts. `None` is the event
/// that asks for more input.
fn event_record(names: &EventNames, event: Option<guion_xml::Event>) -> (Value, usize) {
    let parts = event_parts();
    let Some(event) = event else {
        let value = Value::Record(
            names.event.clone(),
            Shared::new(vec![
                Value::Text(parts.kinds[7].clone()),
                name_record(names, parts, &Name::default()),
                Value::List(Shared::new(Vec::new())),
                Value::Text(parts.empty.clone()),
                Value::Bool(false),
            ]),
        );
        return (value, record_charge(&names.name, 3));
    };
    let mut charge = record_charge(&names.name, 3)
        .saturating_add(event.name.namespace.len())
        .saturating_add(event.name.local.len())
        .saturating_add(event.name.prefix.len())
        .saturating_add(event.text.len());
    let mut attributes = Vec::with_capacity(event.attributes.len());
    for (name, value) in &event.attributes {
        charge = charge
            .saturating_add(std::mem::size_of::<Value>())
            .saturating_add(record_charge(&names.attribute, 2))
            .saturating_add(record_charge(&names.name, 3))
            .saturating_add(name.namespace.len())
            .saturating_add(name.local.len())
            .saturating_add(name.prefix.len())
            .saturating_add(value.len());
        attributes.push(Value::Record(
            names.attribute.clone(),
            Shared::new(vec![
                name_record(names, parts, name),
                event_text(parts, value, false),
            ]),
        ));
    }
    let value = Value::Record(
        names.event.clone(),
        Shared::new(vec![
            Value::Text(parts.kinds[kind_index(event.kind)].clone()),
            name_record(names, parts, &event.name),
            Value::List(Shared::new(attributes)),
            event_text(parts, &event.text, false),
            Value::Bool(event.empty),
        ]),
    );
    (value, charge)
}

/// `native_xml_rows`: the row walk of `read_xml` over a document of this instance.
pub(crate) fn run_xml_rows(
    operands: &[Value],
    registry: &XmlRegistry,
    vm: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let id = resource(&operands[0], "XmlDocument", registry.owner, span)?;
    let Some(document) = registry.documents.get(&id) else {
        return Err(RuntimeError::new(
            "E_RESOURCE_CLOSED",
            "the XmlDocument is closed",
            span,
        ));
    };
    crate::frames_xml::xml_rows(document, operands, vm, budget, span)
}

/// Runs one `Op::Xml` function over its operands (in push order).
#[allow(clippy::too_many_arguments)]
pub fn run_xml(
    function: XmlFunction,
    operands: Vec<Value>,
    registry: &mut XmlRegistry,
    records: &[guion_model::RecordDefinition],
    vm: &VmLimits,
    decompress_ceiling: u64,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    use XmlFunction as X;
    let owner = registry.owner;
    let document_id = |registry: &XmlRegistry| -> Result<u64, RuntimeError> {
        resource(&operands[0], "XmlDocument", registry.owner, span)
    };
    let value = match function {
        X::Parse | X::Reader => {
            let source = bytes(&operands[0], span)?;
            let limits = match limits(&operands[1], vm, decompress_ceiling, span)? {
                Ok(limits) => limits,
                Err(error) => return Ok(fallible(Err(error))),
            };
            if source.len() as u64 > limits.max_bytes {
                return Ok(fallible(Err(ServiceError::new(
                    "E_XML_LIMIT",
                    format!("max_bytes ({}) exceeded", limits.max_bytes),
                ))));
            }
            // Holding the document costs about its text again.
            charge_allocation(budget, source.len(), span)?;
            let result = if function == X::Parse {
                match Document::parse(&source, limits) {
                    Ok(document) => registry.id().map(|id| {
                        registry.documents.insert(id, document);
                        registry.handle("XmlDocument", id)
                    }),
                    Err(error) => Err(xml_error(error)),
                }
            } else {
                match Reader::from_bytes(&source, limits) {
                    Ok(reader) => registry.id().map(|id| {
                        registry.readers.insert(
                            id,
                            XmlReaderState {
                                reader,
                                path: String::new(),
                            },
                        );
                        registry.handle("XmlReader", id)
                    }),
                    Err(error) => Err(xml_error(error)),
                }
            };
            fallible(result)
        }
        X::New => {
            let name = name_of(
                text(&operands[0], span)?,
                text(&operands[1], span)?,
                text(&operands[2], span)?,
            );
            let limits = Limits {
                max_text_bytes: Limits::default().max_text_bytes.min(vm.max_text_bytes),
                ..Limits::default()
            };
            fallible(match Document::new(&name, limits) {
                Ok(document) => registry.id().map(|id| {
                    registry.documents.insert(id, document);
                    registry.handle("XmlDocument", id)
                }),
                Err(error) => Err(xml_error(error)),
            })
        }
        X::Root
        | X::Kind
        | X::Name
        | X::Attributes
        | X::Attribute
        | X::Children
        | X::ChildElements
        | X::Parent
        | X::Text
        | X::Render => {
            let id = document_id(registry)?;
            let Some(document) = registry.documents.get(&id) else {
                return Err(RuntimeError::new(
                    "E_RESOURCE_CLOSED",
                    "the XmlDocument is closed",
                    span,
                ));
            };
            let node = if operands.len() > 1 {
                int(&operands[1], span)?
            } else {
                0
            };
            match function {
                X::Root => int_value(document.root() as i64),
                X::Kind => text_value(document.kind(node).map(|kind| kind.name()).unwrap_or("")),
                X::Name => {
                    let name = document.name(node);
                    text_list(vec![name.namespace, name.local, name.prefix])
                }
                X::Attributes => {
                    let attributes = document.attributes(node);
                    check_list(attributes.len() * 4, vm, span)?;
                    let mut fields = Vec::with_capacity(attributes.len() * 4);
                    for (name, value) in attributes {
                        fields.push(name.namespace);
                        fields.push(name.local);
                        fields.push(name.prefix);
                        fields.push(value);
                    }
                    text_list(fields)
                }
                X::Attribute => {
                    let namespace = text(&operands[2], span)?;
                    let local = text(&operands[3], span)?;
                    match document.attribute(node, &namespace, &local) {
                        Some(value) => Value::OptionSome(Box::new(text_value(&value))),
                        None => Value::OptionNone,
                    }
                }
                X::Children | X::ChildElements => {
                    let ids = if function == X::Children {
                        document.children(node)
                    } else {
                        document.child_elements(
                            node,
                            &text(&operands[2], span)?,
                            &text(&operands[3], span)?,
                        )
                    };
                    check_list(ids.len(), vm, span)?;
                    Value::from_list_items(ids.into_iter().map(|id| int_value(id as i64)).collect())
                }
                X::Parent => int_value(document.parent(node).map(|id| id as i64).unwrap_or(-1)),
                X::Text => {
                    let value = document.text(node);
                    check_text(value.len(), vm, span)?;
                    text_value(&value)
                }
                X::Render => Value::Bytes(Shared::new(document.render())),
                _ => unreachable!(),
            }
        }
        X::SetAttribute
        | X::RemoveAttribute
        | X::SetText
        | X::AppendElement
        | X::InsertElementBefore
        | X::AppendText
        | X::Remove => {
            let id = document_id(registry)?;
            let node = int(&operands[1], span)?;
            let Some(document) = registry.documents.get_mut(&id) else {
                return Ok(fallible(Err(closed("XmlDocument"))));
            };
            let result = match function {
                X::SetAttribute => document
                    .set_attribute(
                        node,
                        &name_of(
                            text(&operands[2], span)?,
                            text(&operands[3], span)?,
                            text(&operands[4], span)?,
                        ),
                        &text(&operands[5], span)?,
                    )
                    .map(|_| Value::Unit),
                X::RemoveAttribute => document
                    .remove_attribute(node, &text(&operands[2], span)?, &text(&operands[3], span)?)
                    .map(Value::Bool),
                X::SetText => document
                    .set_text(node, &text(&operands[2], span)?)
                    .map(|_| Value::Unit),
                X::AppendElement | X::InsertElementBefore => {
                    let name = name_of(
                        text(&operands[2], span)?,
                        text(&operands[3], span)?,
                        text(&operands[4], span)?,
                    );
                    if function == X::AppendElement {
                        document.append_element(node, &name)
                    } else {
                        document.insert_element_before(node, &name)
                    }
                    .map(|id| int_value(id as i64))
                }
                X::AppendText => document
                    .append_text(node, &text(&operands[2], span)?)
                    .map(|id| int_value(id as i64)),
                X::Remove => document.remove(node).map(|_| Value::Unit),
                _ => unreachable!(),
            };
            fallible(result.map_err(xml_error))
        }
        X::ReaderFile => {
            let path = text(&operands[0], span)?;
            let limits = match limits(&operands[1], vm, decompress_ceiling, span)? {
                Ok(limits) => limits,
                Err(error) => return Ok(fallible(Err(error))),
            };
            fallible(registry.id().map(|id| {
                registry.readers.insert(
                    id,
                    XmlReaderState {
                        reader: Reader::new(limits),
                        path,
                    },
                );
                registry.handle("XmlReader", id)
            }))
        }
        X::Next | X::NextEvent | X::Feed | X::ReaderSource | X::Skip => {
            let id = resource(&operands[0], "XmlReader", owner, span)?;
            let Some(state) = registry.readers.get_mut(&id) else {
                return Ok(fallible(Err(closed("XmlReader"))));
            };
            match function {
                X::Next => fallible(match state.reader.pull() {
                    Ok(Pull::NeedInput) => ok(text_list(vec!["more".to_owned()])),
                    Ok(Pull::Event(event)) => {
                        check_text(event.text.len(), vm, span)?;
                        let fields = event_fields(event);
                        check_list(fields.len(), vm, span)?;
                        ok(text_list(fields))
                    }
                    Err(error) => Err(xml_error(error)),
                }),
                X::NextEvent => {
                    let event = match state.reader.pull() {
                        Ok(Pull::NeedInput) => None,
                        Ok(Pull::Event(event)) => {
                            check_text(event.text.len(), vm, span)?;
                            // The count `Next` checks: six fields and four for each
                            // attribute.
                            let fields = event.attributes.len().saturating_mul(4);
                            check_list(fields.saturating_add(6), vm, span)?;
                            Some(event)
                        }
                        Err(error) => return Ok(fallible(Err(xml_error(error)))),
                    };
                    let names = registry
                        .event_names
                        .get_or_insert_with(|| EventNames::of(records));
                    let (record, inside) = event_record(names, event);
                    charge_allocation(budget, inside, span)?;
                    fallible(Ok(record))
                }
                X::Feed => {
                    if state.path.is_empty() {
                        return Ok(fallible(Err(ServiceError::new(
                            "E_XML_PARSE",
                            "this reader reads bytes held in memory and takes no more input",
                        ))));
                    }
                    let data = bytes(&operands[1], span)?;
                    let last = matches!(operands[2], Value::Bool(true));
                    fallible(
                        state
                            .reader
                            .feed(&data, last)
                            .map(|_| Value::Unit)
                            .map_err(xml_error),
                    )
                }
                X::ReaderSource => {
                    text_list(vec![state.path.clone(), state.reader.offset().to_string()])
                }
                X::Skip => fallible(state.reader.skip().map(Value::Bool).map_err(xml_error)),
                _ => unreachable!(),
            }
        }
        X::Writer => {
            let id = registry
                .id()
                .map_err(|error| RuntimeError::new(&error.code, error.message, span))?;
            registry.writers.insert(id, Writer::new());
            registry.handle("XmlWriter", id)
        }
        X::WriteDeclaration | X::WriteStart | X::WriteText | X::WriteEnd | X::WriterFinish => {
            let id = resource(&operands[0], "XmlWriter", owner, span)?;
            let Some(writer) = registry.writers.get_mut(&id) else {
                return Ok(fallible(Err(closed("XmlWriter"))));
            };
            let result = match function {
                X::WriteDeclaration => writer.declaration().map(|_| Value::Unit),
                X::WriteStart => {
                    let name = name_of(
                        text(&operands[1], span)?,
                        text(&operands[2], span)?,
                        text(&operands[3], span)?,
                    );
                    let Value::List(fields) = &operands[4] else {
                        return Err(RuntimeError::new(
                            "R_TYPE_INVALID",
                            "attributes must be List[Text]",
                            span,
                        ));
                    };
                    let fields = fields
                        .iter()
                        .map(|field| text(field, span))
                        .collect::<Result<Vec<_>, _>>()?;
                    let attributes: Vec<(Name, String)> = fields
                        .chunks(4)
                        .filter(|chunk| chunk.len() == 4)
                        .map(|chunk| {
                            (
                                name_of(chunk[0].clone(), chunk[1].clone(), chunk[2].clone()),
                                chunk[3].clone(),
                            )
                        })
                        .collect();
                    writer.start(&name, &attributes).map(|_| Value::Unit)
                }
                X::WriteText => writer.text(&text(&operands[1], span)?).map(|_| Value::Unit),
                X::WriteEnd => writer.end().map(|_| Value::Unit),
                X::WriterFinish => writer
                    .finish()
                    .map(|bytes| Value::Bytes(Shared::new(bytes))),
                _ => unreachable!(),
            };
            fallible(result.map_err(xml_error))
        }
        X::EscapeText | X::EscapeAttribute => {
            let input = text(&operands[0], span)?;
            let escaped = if function == X::EscapeText {
                guion_xml::escape_text(&input)
            } else {
                guion_xml::escape_attribute(&input)
            };
            check_text(escaped.len(), vm, span)?;
            text_value(&escaped)
        }
    };
    charge_allocation(budget, new_value_allocation(&value), span)?;
    Ok(value)
}

/// Runs one `Op::Charset` function.
pub fn run_charset(
    function: CharsetFunction,
    operands: Vec<Value>,
    vm: &VmLimits,
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    use guion_encodings::Encoding;
    let value = match function {
        CharsetFunction::Decode => {
            let data = bytes(&operands[0], span)?;
            let label = text(&operands[1], span)?;
            let strict = matches!(operands[2], Value::Bool(true));
            let result = match Encoding::for_label(&label) {
                None => Err(ServiceError::new(
                    "E_ENCODING_LABEL",
                    format!("`{label}` is not a label of the Encoding Standard"),
                )),
                Some(Encoding::Replacement) => Err(ServiceError::new(
                    "E_ENCODING_UNAVAILABLE",
                    format!("`{label}` names the replacement encoding: the standard never decodes text in it"),
                )),
                Some(encoding) => {
                    // Decoded text is at most three bytes for each byte read, so the work is
                    // bounded by the Bytes value already held; its size is checked after.
                    if strict {
                        guion_encodings::decode_strict(&data, encoding).map_err(|error| {
                            ServiceError::new(
                                "E_ENCODING_INVALID",
                                format!("the bytes are not valid {} at offset {}", encoding.name(), error.offset),
                            )
                        })
                    } else {
                        Ok(guion_encodings::decode(&data, encoding))
                    }
                    .map(|text| text_value(&text))
                }
            };
            if let Ok(Value::Text(text)) = &result {
                check_text(text.len(), vm, span)?;
            }
            fallible(result)
        }
        CharsetFunction::Name => {
            let label = text(&operands[0], span)?;
            fallible(match Encoding::for_label(&label) {
                Some(encoding) => Ok(text_value(encoding.name())),
                None => Err(ServiceError::new(
                    "E_ENCODING_LABEL",
                    format!("`{label}` is not a label of the Encoding Standard"),
                )),
            })
        }
        CharsetFunction::QuotedPrintableDecode => Value::Bytes(Shared::new(
            guion_encodings::qp::decode(&bytes(&operands[0], span)?),
        )),
        CharsetFunction::QuotedPrintableEncode => Value::Bytes(Shared::new(
            guion_encodings::qp::encode(&bytes(&operands[0], span)?),
        )),
    };
    charge_allocation(budget, new_value_allocation(&value), span)?;
    Ok(value)
}
