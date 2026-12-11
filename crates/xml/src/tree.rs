//! The tree form: read a document, look at it, edit it, render it back.
//!
//! Nodes keep the spans of the source they came from, and values are decoded from those spans
//! when asked for, so a large part costs little more than its text. Rendering copies every node an
//! edit did not touch straight from the source: attribute order, quotes, space, comments,
//! processing instructions, the XML declaration and prefixes come back byte for byte. Only edited
//! and new nodes are written anew.

use crate::chars::{all_chars, is_ncname, XMLNS_NAMESPACE, XML_NAMESPACE};
use crate::detect::detect;
use crate::driver::{Driver, Item, Name, Step};
use crate::error::{limit, Limits, XmlError, EDIT, ENCODING, NODE};
use crate::escape::{escape_attribute_into, escape_text_into};
use crate::lexer::{attribute_value, line_column, text_value, LexError, Lexer, Span};
use guion_encodings::Encoding;
use std::collections::HashMap;

const NONE: u32 = u32::MAX;

const REMOVED: u8 = 1;
const START_DIRTY: u8 = 2;
const SUBTREE_DIRTY: u8 = 4;
const NEW: u8 = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Document,
    Element,
    Text,
    CData,
    Comment,
    Instruction,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Document => "document",
            Kind::Element => "element",
            Kind::Text => "text",
            Kind::CData => "cdata",
            Kind::Comment => "comment",
            Kind::Instruction => "instruction",
        }
    }
}

#[derive(Clone, Debug)]
struct Node {
    kind: Kind,
    flags: u8,
    parent: u32,
    first: u32,
    last: u32,
    next: u32,
    prev: u32,
    /// Element name, or an instruction's target.
    name: u32,
    /// Element: the start tag. Others: the whole construct.
    start: (u32, u32),
    /// Element: the end tag (empty for `<a/>`). Others: the content (text raw, CDATA and comment
    /// content, instruction data).
    end: (u32, u32),
    /// Element: from the end of the last attribute to the end of the start tag.
    tail: (u32, u32),
    attr_start: u32,
    attr_len: u32,
    /// An edited or new value, by index into `owned`.
    owned: u32,
}

#[derive(Clone, Debug)]
struct Attr {
    name: u32,
    whole: (u32, u32),
    value: (u32, u32),
    quote: u8,
    flags: u8,
    owned: u32,
}

/// A parsed (or new) document.
#[derive(Debug)]
pub struct Document {
    source: String,
    bom: Vec<u8>,
    utf8_source: bool,
    encoding_value: Option<Span>,
    nodes: Vec<Node>,
    attrs: Vec<Attr>,
    names: Vec<Name>,
    name_ids: HashMap<Name, u32>,
    owned: Vec<String>,
    root: u32,
    limits: Limits,
    live: usize,
}

fn span32(span: &Span) -> (u32, u32) {
    (span.start as u32, span.end as u32)
}

fn range(span: (u32, u32)) -> std::ops::Range<usize> {
    span.0 as usize..span.1 as usize
}

pub(crate) fn lex_error(text: &str, base_line: usize, error: LexError) -> XmlError {
    let (line, column) = line_column(text, error.offset);
    XmlError::new(error.code, error.message).at(line + base_line, column)
}

/// Decodes `source` as the document's encoding says. Returns the text, the BOM bytes kept for a
/// UTF-8 source, and whether the source was UTF-8.
pub(crate) fn decode_source(source: &[u8]) -> Result<(String, Vec<u8>, bool), XmlError> {
    let detected = detect(source, true)?.expect("complete input always decides");
    let body = &source[detected.bom..];
    match detected.encoding {
        Encoding::Utf8 => match std::str::from_utf8(body) {
            Ok(text) => Ok((text.to_owned(), source[..detected.bom].to_vec(), true)),
            Err(error) => {
                let offset = detected.bom + error.valid_up_to();
                Err(XmlError::new(
                    ENCODING,
                    format!("the document is not valid UTF-8 at byte {offset}"),
                ))
            }
        },
        encoding => match guion_encodings::decode_strict(body, encoding) {
            Ok(text) => Ok((text, Vec::new(), false)),
            Err(error) => Err(XmlError::new(
                ENCODING,
                format!(
                    "the document is not valid {} at byte {}",
                    encoding.name(),
                    detected.bom as u64 + error.offset
                ),
            )),
        },
    }
}

impl Document {
    /// Parses a whole document.
    pub fn parse(source: &[u8], limits: Limits) -> Result<Document, XmlError> {
        if source.len() as u64 > limits.max_bytes {
            return Err(limit("max_bytes", limits.max_bytes));
        }
        if source.len() > u32::MAX as usize - 1 {
            return Err(limit("max_bytes", u32::MAX));
        }
        let (text, bom, utf8_source) = decode_source(source)?;
        let mut document = Document {
            source: String::new(),
            bom,
            utf8_source,
            encoding_value: None,
            nodes: Vec::new(),
            attrs: Vec::new(),
            names: Vec::new(),
            name_ids: HashMap::new(),
            owned: Vec::new(),
            root: NONE,
            limits,
            live: 0,
        };
        document.nodes.push(Node::new(Kind::Document, NONE));
        document.build(&text)?;
        document.source = text;
        Ok(document)
    }

    /// A new document holding only an empty root element.
    pub fn new(root: &Name, limits: Limits) -> Result<Document, XmlError> {
        let mut document = Document {
            source: String::new(),
            bom: Vec::new(),
            utf8_source: true,
            encoding_value: None,
            nodes: vec![Node::new(Kind::Document, NONE)],
            attrs: Vec::new(),
            names: Vec::new(),
            name_ids: HashMap::new(),
            owned: Vec::new(),
            root: NONE,
            limits,
            live: 0,
        };
        let (name, declaration) = document.element_name(0, root)?;
        let id = document.push_node(Kind::Element, 0)?;
        document.nodes[id as usize].name = name;
        document.nodes[id as usize].flags = NEW | SUBTREE_DIRTY;
        document.link_last(0, id);
        document.root = id;
        if let Some((prefix, namespace)) = declaration {
            document.add_declaration(id, &prefix, &namespace);
        }
        Ok(document)
    }

    fn build(&mut self, text: &str) -> Result<(), XmlError> {
        let limits = self.limits;
        let lexer = Lexer::new(text, true, &limits);
        let mut driver = Driver::new();
        let mut stack: Vec<u32> = vec![0];
        let mut pos = 0;
        loop {
            let step = driver
                .next(&lexer, pos, pos == 0)
                .map_err(|error| lex_error(text, 0, error))?;
            let Step::Item(item, next) = step else {
                unreachable!("a complete text never needs more");
            };
            pos = next;
            let parent = *stack.last().unwrap();
            match item {
                Item::Start {
                    span,
                    name,
                    attrs,
                    tail,
                    empty,
                } => {
                    let id = self.push_node(Kind::Element, parent)?;
                    let name = self.intern(name);
                    let attr_start = self.attrs.len() as u32;
                    for attr in &attrs {
                        let name = self.intern(attr.name.clone());
                        self.attrs.push(Attr {
                            name,
                            whole: span32(&attr.raw.whole),
                            value: span32(&attr.raw.value),
                            quote: attr.raw.quote,
                            flags: 0,
                            owned: NONE,
                        });
                    }
                    let node = &mut self.nodes[id as usize];
                    node.name = name;
                    node.start = span32(&span);
                    node.end = (span.end as u32, span.end as u32);
                    node.tail = span32(&tail);
                    node.attr_start = attr_start;
                    node.attr_len = attrs.len() as u32;
                    self.link_last(parent, id);
                    if parent == 0 {
                        self.root = id;
                    }
                    if !empty {
                        stack.push(id);
                    }
                }
                Item::End { span } => {
                    let id = stack.pop().unwrap();
                    self.nodes[id as usize].end = span32(&span);
                }
                Item::Text { span } => self.leaf(Kind::Text, parent, &span, &span, NONE)?,
                Item::CData { span, content } => {
                    self.leaf(Kind::CData, parent, &span, &content, NONE)?
                }
                Item::Comment {
                    span,
                    content,
                    in_root,
                } => {
                    if in_root {
                        self.leaf(Kind::Comment, parent, &span, &content, NONE)?;
                    }
                }
                Item::Pi {
                    span,
                    target,
                    data,
                    in_root,
                } => {
                    if in_root {
                        let name = self.intern(Name {
                            namespace: String::new(),
                            local: text[target].to_owned(),
                            prefix: String::new(),
                        });
                        self.leaf(Kind::Instruction, parent, &span, &data, name)?;
                    }
                }
                Item::Outside { encoding, .. } => {
                    if encoding.is_some() {
                        self.encoding_value = encoding;
                    }
                }
                Item::Eof => return Ok(()),
            }
        }
    }

    fn leaf(
        &mut self,
        kind: Kind,
        parent: u32,
        whole: &Span,
        inner: &Span,
        name: u32,
    ) -> Result<(), XmlError> {
        let id = self.push_node(kind, parent)?;
        let node = &mut self.nodes[id as usize];
        node.start = span32(whole);
        node.end = span32(inner);
        node.name = name;
        self.link_last(parent, id);
        Ok(())
    }

    fn push_node(&mut self, kind: Kind, parent: u32) -> Result<u32, XmlError> {
        if self.live >= self.limits.max_nodes {
            return Err(limit("max_nodes", self.limits.max_nodes));
        }
        self.live += 1;
        self.nodes.push(Node::new(kind, parent));
        Ok((self.nodes.len() - 1) as u32)
    }

    fn intern(&mut self, name: Name) -> u32 {
        if let Some(id) = self.name_ids.get(&name) {
            return *id;
        }
        let id = self.names.len() as u32;
        self.names.push(name.clone());
        self.name_ids.insert(name, id);
        id
    }

    fn link_last(&mut self, parent: u32, id: u32) {
        let last = self.nodes[parent as usize].last;
        self.nodes[id as usize].parent = parent;
        self.nodes[id as usize].prev = last;
        self.nodes[id as usize].next = NONE;
        if last == NONE {
            self.nodes[parent as usize].first = id;
        } else {
            self.nodes[last as usize].next = id;
        }
        self.nodes[parent as usize].last = id;
    }

    fn link_before(&mut self, sibling: u32, id: u32) {
        let parent = self.nodes[sibling as usize].parent;
        let prev = self.nodes[sibling as usize].prev;
        self.nodes[id as usize].parent = parent;
        self.nodes[id as usize].prev = prev;
        self.nodes[id as usize].next = sibling;
        self.nodes[sibling as usize].prev = id;
        if prev == NONE {
            self.nodes[parent as usize].first = id;
        } else {
            self.nodes[prev as usize].next = id;
        }
    }

    fn unlink(&mut self, id: u32) {
        let (parent, prev, next) = {
            let node = &self.nodes[id as usize];
            (node.parent, node.prev, node.next)
        };
        if prev == NONE {
            self.nodes[parent as usize].first = next;
        } else {
            self.nodes[prev as usize].next = next;
        }
        if next == NONE {
            self.nodes[parent as usize].last = prev;
        } else {
            self.nodes[next as usize].prev = prev;
        }
    }

    // ---- looking -------------------------------------------------------------------------------

    /// The root element's id.
    pub fn root(&self) -> u32 {
        self.root
    }

    fn get(&self, id: i64) -> Option<&Node> {
        if id <= 0 || id as usize >= self.nodes.len() {
            return None;
        }
        let node = &self.nodes[id as usize];
        (node.flags & REMOVED == 0).then_some(node)
    }

    fn live_node(&self, id: i64) -> Result<u32, XmlError> {
        match self.get(id) {
            Some(_) => Ok(id as u32),
            None => Err(XmlError::new(
                NODE,
                format!("node {id} is not in this document, or was removed"),
            )),
        }
    }

    pub fn kind(&self, id: i64) -> Option<Kind> {
        self.get(id).map(|node| node.kind)
    }

    pub fn name(&self, id: i64) -> Name {
        match self.get(id) {
            Some(node) if node.name != NONE => self.names[node.name as usize].clone(),
            _ => Name::default(),
        }
    }

    fn attr_value(&self, attr: &Attr) -> String {
        if attr.owned != NONE {
            return self.owned[attr.owned as usize].clone();
        }
        attribute_value(&self.source[range(attr.value)]).into_owned()
    }

    fn live_attrs(&self, node: &Node) -> impl Iterator<Item = &Attr> {
        self.attrs[node.attr_start as usize..(node.attr_start + node.attr_len) as usize]
            .iter()
            .filter(|attr| attr.flags & REMOVED == 0)
    }

    /// Every attribute, in order, namespace declarations included (in the xmlns namespace).
    pub fn attributes(&self, id: i64) -> Vec<(Name, String)> {
        match self.get(id) {
            Some(node) if node.kind == Kind::Element => self
                .live_attrs(node)
                .map(|attr| {
                    (
                        self.names[attr.name as usize].clone(),
                        self.attr_value(attr),
                    )
                })
                .collect(),
            _ => Vec::new(),
        }
    }

    pub fn attribute(&self, id: i64, namespace: &str, local: &str) -> Option<String> {
        let node = self.get(id)?;
        if node.kind != Kind::Element {
            return None;
        }
        self.live_attrs(node)
            .find(|attr| {
                let name = &self.names[attr.name as usize];
                name.namespace == namespace && name.local == local
            })
            .map(|attr| self.attr_value(attr))
    }

    pub fn children(&self, id: i64) -> Vec<u32> {
        let mut out = Vec::new();
        if let Some(node) = self.get(id) {
            let mut child = node.first;
            while child != NONE {
                out.push(child);
                child = self.nodes[child as usize].next;
            }
        }
        out
    }

    pub fn child_elements(&self, id: i64, namespace: &str, local: &str) -> Vec<u32> {
        self.children(id)
            .into_iter()
            .filter(|child| {
                let node = &self.nodes[*child as usize];
                node.kind == Kind::Element && {
                    let name = &self.names[node.name as usize];
                    name.namespace == namespace && name.local == local
                }
            })
            .collect()
    }

    pub fn parent(&self, id: i64) -> Option<u32> {
        let node = self.get(id)?;
        (node.parent != 0 && node.parent != NONE).then_some(node.parent)
    }

    fn leaf_value(&self, node: &Node) -> String {
        if node.owned != NONE {
            return self.owned[node.owned as usize].clone();
        }
        let raw = &self.source[range(node.end)];
        match node.kind {
            Kind::Text => text_value(raw).into_owned(),
            // CDATA, comments and instructions hold no references; only line ends normalize.
            _ => {
                if raw.contains('\r') {
                    raw.replace("\r\n", "\n").replace('\r', "\n")
                } else {
                    raw.to_owned()
                }
            }
        }
    }

    /// All text beneath the node, in order (a comment's or instruction's own text for those).
    pub fn text(&self, id: i64) -> String {
        let Some(node) = self.get(id) else {
            return String::new();
        };
        if node.kind != Kind::Element {
            return self.leaf_value(node);
        }
        let mut out = String::new();
        let mut stack = vec![id as u32];
        // Depth-first, in document order.
        while let Some(current) = stack.pop() {
            let node = &self.nodes[current as usize];
            match node.kind {
                Kind::Element => {
                    let mut children = Vec::new();
                    let mut child = node.first;
                    while child != NONE {
                        children.push(child);
                        child = self.nodes[child as usize].next;
                    }
                    stack.extend(children.into_iter().rev());
                }
                Kind::Text | Kind::CData => out.push_str(&self.leaf_value(node)),
                _ => {}
            }
        }
        out
    }

    // ---- editing -------------------------------------------------------------------------------

    fn mark_dirty(&mut self, id: u32) {
        let mut current = id;
        while current != NONE {
            let node = &mut self.nodes[current as usize];
            if node.flags & SUBTREE_DIRTY != 0 && current != id {
                break;
            }
            node.flags |= SUBTREE_DIRTY;
            current = node.parent;
        }
    }

    /// The namespace bindings in scope at an element (its own declarations included), nearest first.
    fn scope(&self, id: u32) -> Vec<(String, String)> {
        let mut out = Vec::new();
        let mut current = id;
        while current != NONE && current != 0 {
            let node = &self.nodes[current as usize];
            if node.kind == Kind::Element {
                for attr in self.live_attrs(node) {
                    let name = &self.names[attr.name as usize];
                    if name.namespace == XMLNS_NAMESPACE {
                        let prefix = if name.prefix.is_empty() {
                            String::new()
                        } else {
                            name.local.clone()
                        };
                        out.push((prefix, self.attr_value(attr)));
                    }
                }
            }
            current = node.parent;
        }
        out
    }

    fn bound(scope: &[(String, String)], prefix: &str) -> Option<String> {
        if prefix == "xml" {
            return Some(XML_NAMESPACE.to_owned());
        }
        scope
            .iter()
            .find(|(candidate, _)| candidate == prefix)
            .map(|(_, namespace)| namespace.clone())
    }

    fn check_name(name: &Name) -> Result<(), XmlError> {
        if !is_ncname(&name.local) {
            return Err(XmlError::new(
                EDIT,
                format!("`{}` is not a valid XML name", name.local),
            ));
        }
        if !name.prefix.is_empty() && !is_ncname(&name.prefix) {
            return Err(XmlError::new(
                EDIT,
                format!("`{}` is not a valid prefix", name.prefix),
            ));
        }
        if name.namespace == XMLNS_NAMESPACE || name.prefix == "xmlns" {
            return Err(XmlError::new(
                EDIT,
                "namespace declarations are written by the elements that need them",
            ));
        }
        if name.prefix == "xml" && name.namespace != XML_NAMESPACE {
            return Err(XmlError::new(
                EDIT,
                "the prefix `xml` belongs to the XML namespace",
            ));
        }
        if name.namespace.is_empty() && !name.prefix.is_empty() {
            return Err(XmlError::new(
                EDIT,
                format!("the prefix `{}` needs a namespace", name.prefix),
            ));
        }
        Ok(())
    }

    /// The name a new element under `parent` gets, and the declaration it needs, if any.
    fn element_name(
        &mut self,
        parent: u32,
        name: &Name,
    ) -> Result<(u32, Option<(String, String)>), XmlError> {
        Self::check_name(name)?;
        let scope = self.scope(parent);
        let default = Self::bound(&scope, "").unwrap_or_default();
        let (prefix, declaration) = if name.namespace == XML_NAMESPACE {
            ("xml".to_owned(), None)
        } else if name.namespace.is_empty() {
            (
                String::new(),
                (!default.is_empty()).then(|| (String::new(), String::new())),
            )
        } else if !name.prefix.is_empty() {
            let declare =
                Self::bound(&scope, &name.prefix).as_deref() != Some(name.namespace.as_str());
            (
                name.prefix.clone(),
                declare.then(|| (name.prefix.clone(), name.namespace.clone())),
            )
        } else if default == name.namespace {
            (String::new(), None)
        } else if let Some(prefix) = Self::prefix_for(&scope, &name.namespace) {
            (prefix, None)
        } else {
            (String::new(), Some((String::new(), name.namespace.clone())))
        };
        let id = self.intern(Name {
            namespace: name.namespace.clone(),
            local: name.local.clone(),
            prefix,
        });
        Ok((id, declaration))
    }

    /// A non-default prefix bound to `namespace` and not shadowed.
    fn prefix_for(scope: &[(String, String)], namespace: &str) -> Option<String> {
        scope
            .iter()
            .filter(|(prefix, value)| !prefix.is_empty() && value == namespace)
            .find(|(prefix, _)| Self::bound(scope, prefix).as_deref() == Some(namespace))
            .map(|(prefix, _)| prefix.clone())
    }

    fn own(&mut self, text: String) -> u32 {
        self.owned.push(text);
        (self.owned.len() - 1) as u32
    }

    /// Moves an element's attributes to the end of the table so it can grow.
    fn attrs_to_end(&mut self, id: u32) {
        let node = &self.nodes[id as usize];
        let (start, len) = (node.attr_start as usize, node.attr_len as usize);
        if start + len == self.attrs.len() {
            return;
        }
        let moved: Vec<Attr> = self.attrs[start..start + len].to_vec();
        let new_start = self.attrs.len() as u32;
        self.attrs.extend(moved);
        self.nodes[id as usize].attr_start = new_start;
    }

    fn push_attr(&mut self, id: u32, name: u32, value: String) -> Result<(), XmlError> {
        let count = self.live_attrs(&self.nodes[id as usize]).count();
        if count >= self.limits.max_attributes {
            return Err(limit("max_attributes", self.limits.max_attributes));
        }
        self.attrs_to_end(id);
        let owned = self.own(value);
        self.attrs.push(Attr {
            name,
            whole: (0, 0),
            value: (0, 0),
            quote: b'"',
            flags: START_DIRTY,
            owned,
        });
        self.nodes[id as usize].attr_len += 1;
        Ok(())
    }

    fn add_declaration(&mut self, id: u32, prefix: &str, namespace: &str) {
        let name = if prefix.is_empty() {
            Name {
                namespace: XMLNS_NAMESPACE.to_owned(),
                local: "xmlns".to_owned(),
                prefix: String::new(),
            }
        } else {
            Name {
                namespace: XMLNS_NAMESPACE.to_owned(),
                local: prefix.to_owned(),
                prefix: "xmlns".to_owned(),
            }
        };
        let name = self.intern(name);
        // Declarations go first, as writers usually put them.
        self.attrs_to_end(id);
        let owned = self.own(namespace.to_owned());
        // The element's attributes are now the last in the table, so inserting before them
        // moves nothing else.
        let start = self.nodes[id as usize].attr_start as usize;
        let len = self.nodes[id as usize].attr_len as usize;
        let after_declarations = start
            + self.attrs[start..start + len]
                .iter()
                .take_while(|attr| self.names[attr.name as usize].namespace == XMLNS_NAMESPACE)
                .count();
        self.attrs.insert(
            after_declarations,
            Attr {
                name,
                whole: (0, 0),
                value: (0, 0),
                quote: b'"',
                flags: START_DIRTY,
                owned,
            },
        );
        self.nodes[id as usize].attr_len += 1;
        self.nodes[id as usize].flags |= START_DIRTY;
    }

    fn check_text(text: &str) -> Result<(), XmlError> {
        if let Some(c) = all_chars(text) {
            return Err(XmlError::new(
                EDIT,
                format!("U+{:04X} cannot be held in XML text", c as u32),
            ));
        }
        Ok(())
    }

    fn element(&self, id: i64) -> Result<u32, XmlError> {
        let id = self.live_node(id)?;
        if self.nodes[id as usize].kind != Kind::Element {
            return Err(XmlError::new(
                EDIT,
                "only an element has attributes and children",
            ));
        }
        Ok(id)
    }

    pub fn set_attribute(&mut self, id: i64, name: &Name, value: &str) -> Result<(), XmlError> {
        let id = self.element(id)?;
        Self::check_name(name)?;
        Self::check_text(value)?;
        if value.len() > self.limits.max_text_bytes {
            return Err(limit("max_text_bytes", self.limits.max_text_bytes));
        }
        // An existing attribute with this expanded name keeps its place, prefix and quotes.
        let (start, len) = {
            let node = &self.nodes[id as usize];
            (node.attr_start as usize, node.attr_len as usize)
        };
        for index in start..start + len {
            let attr = &self.attrs[index];
            if attr.flags & REMOVED != 0 {
                continue;
            }
            let existing = &self.names[attr.name as usize];
            if existing.namespace == name.namespace && existing.local == name.local {
                let owned = self.own(value.to_owned());
                let attr = &mut self.attrs[index];
                attr.owned = owned;
                attr.flags |= START_DIRTY;
                self.nodes[id as usize].flags |= START_DIRTY;
                self.mark_dirty(id);
                return Ok(());
            }
        }
        let prefix = if name.namespace.is_empty() {
            String::new()
        } else if name.namespace == XML_NAMESPACE {
            "xml".to_owned()
        } else {
            let scope = self.scope(id);
            if !name.prefix.is_empty() {
                match Self::bound(&scope, &name.prefix) {
                    Some(bound) if bound == name.namespace => {}
                    Some(_) if self.declares(id, &name.prefix) => {
                        return Err(XmlError::new(EDIT, format!("the prefix `{}` is already declared on this element for another namespace", name.prefix)));
                    }
                    _ => self.add_declaration(id, &name.prefix, &name.namespace),
                }
                name.prefix.clone()
            } else if let Some(prefix) = Self::prefix_for(&scope, &name.namespace) {
                prefix
            } else {
                let mut counter = 0;
                let prefix = loop {
                    let candidate = format!("ns{counter}");
                    if Self::bound(&scope, &candidate).is_none() {
                        break candidate;
                    }
                    counter += 1;
                };
                self.add_declaration(id, &prefix, &name.namespace);
                prefix
            }
        };
        let interned = self.intern(Name {
            namespace: name.namespace.clone(),
            local: name.local.clone(),
            prefix,
        });
        self.push_attr(id, interned, value.to_owned())?;
        self.nodes[id as usize].flags |= START_DIRTY;
        self.mark_dirty(id);
        Ok(())
    }

    fn declares(&self, id: u32, prefix: &str) -> bool {
        let node = &self.nodes[id as usize];
        self.live_attrs(node).any(|attr| {
            let name = &self.names[attr.name as usize];
            name.namespace == XMLNS_NAMESPACE && name.prefix == "xmlns" && name.local == prefix
        })
    }

    pub fn remove_attribute(
        &mut self,
        id: i64,
        namespace: &str,
        local: &str,
    ) -> Result<bool, XmlError> {
        let id = self.element(id)?;
        if namespace == XMLNS_NAMESPACE {
            return Err(XmlError::new(
                EDIT,
                "namespace declarations are kept: the names beneath depend on them",
            ));
        }
        let (start, len) = {
            let node = &self.nodes[id as usize];
            (node.attr_start as usize, node.attr_len as usize)
        };
        for index in start..start + len {
            if self.attrs[index].flags & REMOVED != 0 {
                continue;
            }
            let name = &self.names[self.attrs[index].name as usize];
            if name.namespace == namespace && name.local == local {
                self.attrs[index].flags |= REMOVED;
                self.nodes[id as usize].flags |= START_DIRTY;
                self.mark_dirty(id);
                return Ok(true);
            }
        }
        Ok(false)
    }

    pub fn set_text(&mut self, id: i64, text: &str) -> Result<(), XmlError> {
        let id = self.live_node(id)?;
        Self::check_text(text)?;
        if text.len() > self.limits.max_text_bytes {
            return Err(limit("max_text_bytes", self.limits.max_text_bytes));
        }
        let kind = self.nodes[id as usize].kind;
        match kind {
            Kind::Element => {
                for child in self.children(id as i64) {
                    self.remove_subtree(child);
                }
                if !text.is_empty() {
                    let child = self.push_node(Kind::Text, id)?;
                    let owned = self.own(text.to_owned());
                    self.nodes[child as usize].owned = owned;
                    self.nodes[child as usize].flags = NEW;
                    self.link_last(id, child);
                }
                self.mark_dirty(id);
                return Ok(());
            }
            Kind::CData if text.contains("]]>") => {
                return Err(XmlError::new(EDIT, "a CDATA section cannot hold `]]>`"));
            }
            Kind::Comment if text.contains("--") || text.ends_with('-') => {
                return Err(XmlError::new(
                    EDIT,
                    "a comment cannot hold `--` or end with `-`",
                ));
            }
            Kind::Instruction if text.contains("?>") => {
                return Err(XmlError::new(
                    EDIT,
                    "a processing instruction cannot hold `?>`",
                ));
            }
            _ => {}
        }
        let owned = self.own(text.to_owned());
        let node = &mut self.nodes[id as usize];
        node.owned = owned;
        node.flags |= START_DIRTY;
        self.mark_dirty(id);
        Ok(())
    }

    fn new_element(&mut self, parent: u32, name: &Name) -> Result<u32, XmlError> {
        let depth = {
            let mut depth = 1;
            let mut current = parent;
            while current != 0 && current != NONE {
                depth += 1;
                current = self.nodes[current as usize].parent;
            }
            depth
        };
        if depth > self.limits.max_depth {
            return Err(limit("max_depth", self.limits.max_depth));
        }
        let (interned, declaration) = self.element_name(parent, name)?;
        let id = self.push_node(Kind::Element, parent)?;
        self.nodes[id as usize].name = interned;
        self.nodes[id as usize].flags = NEW | SUBTREE_DIRTY;
        self.nodes[id as usize].attr_start = self.attrs.len() as u32;
        if let Some((prefix, namespace)) = declaration {
            self.add_declaration(id, &prefix, &namespace);
        }
        Ok(id)
    }

    pub fn append_element(&mut self, parent: i64, name: &Name) -> Result<u32, XmlError> {
        let parent = self.element(parent)?;
        let id = self.new_element(parent, name)?;
        self.link_last(parent, id);
        self.mark_dirty(parent);
        Ok(id)
    }

    pub fn insert_element_before(&mut self, sibling: i64, name: &Name) -> Result<u32, XmlError> {
        let sibling = self.live_node(sibling)?;
        let parent = self.nodes[sibling as usize].parent;
        if parent == 0 {
            return Err(XmlError::new(
                EDIT,
                "a document has one root element: nothing can be inserted beside it",
            ));
        }
        let id = self.new_element(parent, name)?;
        self.link_before(sibling, id);
        self.mark_dirty(parent);
        Ok(id)
    }

    pub fn append_text(&mut self, parent: i64, text: &str) -> Result<u32, XmlError> {
        let parent = self.element(parent)?;
        Self::check_text(text)?;
        if text.len() > self.limits.max_text_bytes {
            return Err(limit("max_text_bytes", self.limits.max_text_bytes));
        }
        let id = self.push_node(Kind::Text, parent)?;
        let owned = self.own(text.to_owned());
        self.nodes[id as usize].owned = owned;
        self.nodes[id as usize].flags = NEW;
        self.link_last(parent, id);
        self.mark_dirty(parent);
        Ok(id)
    }

    pub fn remove(&mut self, id: i64) -> Result<(), XmlError> {
        let id = self.live_node(id)?;
        if id == self.root {
            return Err(XmlError::new(EDIT, "the root element cannot be removed"));
        }
        let parent = self.nodes[id as usize].parent;
        self.remove_subtree(id);
        self.mark_dirty(parent);
        Ok(())
    }

    fn remove_subtree(&mut self, id: u32) {
        self.unlink(id);
        let mut stack = vec![id];
        while let Some(current) = stack.pop() {
            let node = &mut self.nodes[current as usize];
            if node.flags & REMOVED != 0 {
                continue;
            }
            node.flags |= REMOVED;
            self.live -= 1;
            let mut child = node.first;
            while child != NONE {
                stack.push(child);
                child = self.nodes[child as usize].next;
            }
        }
    }

    // ---- rendering -----------------------------------------------------------------------------

    /// The document as UTF-8. A UTF-8 source comes back byte for byte where no edit touched it; a
    /// source in another encoding comes back as UTF-8 with its declaration saying so.
    pub fn render(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.source.len() + self.bom.len() + 64);
        out.extend_from_slice(&self.bom);
        let root = &self.nodes[self.root as usize];
        let (before, after) = if root.flags & NEW != 0 {
            (0..0, 0..0)
        } else {
            (
                0..root.start.0 as usize,
                root.end.1 as usize..self.source.len(),
            )
        };
        match (&self.encoding_value, self.utf8_source) {
            (Some(value), false) => {
                out.extend_from_slice(&self.source.as_bytes()[before.start..value.start]);
                out.extend_from_slice(b"UTF-8");
                out.extend_from_slice(&self.source.as_bytes()[value.end..before.end]);
            }
            _ => out.extend_from_slice(self.source[before].as_bytes()),
        }
        self.render_node(self.root, &mut out);
        out.extend_from_slice(self.source[after].as_bytes());
        out
    }

    fn qname(&self, name: u32) -> String {
        let name = &self.names[name as usize];
        if name.prefix.is_empty() {
            name.local.clone()
        } else {
            format!("{}:{}", name.prefix, name.local)
        }
    }

    fn render_node(&self, id: u32, out: &mut Vec<u8>) {
        let node = &self.nodes[id as usize];
        let source = self.source.as_bytes();
        match node.kind {
            Kind::Element => {
                if node.flags & (SUBTREE_DIRTY | NEW | START_DIRTY) == 0 {
                    out.extend_from_slice(&source[node.start.0 as usize..node.end.1 as usize]);
                    return;
                }
                let new = node.flags & NEW != 0;
                let originally_empty = !new && node.end.0 == node.end.1;
                let has_children = node.first != NONE;
                let empty_now = !has_children && (new || originally_empty);
                // `<a/>` that gained children needs a new tail; `<a>` emptied keeps `<a></a>`.
                let start_clean =
                    !new && node.flags & START_DIRTY == 0 && (!originally_empty || !has_children);
                if start_clean {
                    out.extend_from_slice(&source[range(node.start)]);
                } else {
                    out.push(b'<');
                    out.extend_from_slice(self.qname(node.name).as_bytes());
                    for attr in self.live_attrs(node) {
                        if attr.flags & START_DIRTY == 0 && attr.whole.1 > attr.whole.0 {
                            out.extend_from_slice(&source[range(attr.whole)]);
                            continue;
                        }
                        // Keep an edited attribute's own space and quotes where it had them.
                        if attr.whole.1 > attr.whole.0 {
                            let name_start = attr.whole.0 as usize
                                + source[range(attr.whole)]
                                    .iter()
                                    .take_while(|b| b.is_ascii_whitespace())
                                    .count();
                            out.extend_from_slice(&source[attr.whole.0 as usize..name_start]);
                            let quote_at = attr.value.0 as usize - 1;
                            out.extend_from_slice(&source[name_start..quote_at]);
                        } else {
                            out.push(b' ');
                            out.extend_from_slice(self.qname(attr.name).as_bytes());
                            out.push(b'=');
                        }
                        out.push(attr.quote);
                        escape_attribute_into(&self.attr_value(attr), attr.quote, out);
                        out.push(attr.quote);
                    }
                    if new {
                        out.extend_from_slice(if empty_now { b"/>" } else { b">" });
                    } else {
                        let tail = &source[range(node.tail)];
                        let space = if tail.ends_with(b"/>") {
                            &tail[..tail.len() - 2]
                        } else {
                            &tail[..tail.len() - 1]
                        };
                        out.extend_from_slice(space);
                        out.extend_from_slice(if empty_now { b"/>" } else { b">" });
                    }
                }
                if empty_now {
                    return;
                }
                let mut child = node.first;
                while child != NONE {
                    self.render_node(child, out);
                    child = self.nodes[child as usize].next;
                }
                if new || originally_empty {
                    out.extend_from_slice(b"</");
                    out.extend_from_slice(self.qname(node.name).as_bytes());
                    out.push(b'>');
                } else {
                    out.extend_from_slice(&source[range(node.end)]);
                }
            }
            _ if node.owned == NONE => out.extend_from_slice(&source[range(node.start)]),
            Kind::Text => escape_text_into(&self.owned[node.owned as usize], out),
            Kind::CData => {
                out.extend_from_slice(b"<![CDATA[");
                out.extend_from_slice(self.owned[node.owned as usize].as_bytes());
                out.extend_from_slice(b"]]>");
            }
            Kind::Comment => {
                out.extend_from_slice(b"<!--");
                out.extend_from_slice(self.owned[node.owned as usize].as_bytes());
                out.extend_from_slice(b"-->");
            }
            Kind::Instruction => {
                out.extend_from_slice(b"<?");
                out.extend_from_slice(self.names[node.name as usize].local.as_bytes());
                let data = &self.owned[node.owned as usize];
                if !data.is_empty() {
                    out.push(b' ');
                    out.extend_from_slice(data.as_bytes());
                }
                out.extend_from_slice(b"?>");
            }
            Kind::Document => {}
        }
    }

    /// Nodes in the document, removed ones not counted.
    pub fn node_count(&self) -> usize {
        self.live
    }

    pub fn limits(&self) -> &Limits {
        &self.limits
    }
}

impl Node {
    fn new(kind: Kind, parent: u32) -> Self {
        Node {
            kind,
            flags: 0,
            parent,
            first: NONE,
            last: NONE,
            next: NONE,
            prev: NONE,
            name: NONE,
            start: (0, 0),
            end: (0, 0),
            tail: (0, 0),
            attr_start: 0,
            attr_len: 0,
            owned: NONE,
        }
    }
}
