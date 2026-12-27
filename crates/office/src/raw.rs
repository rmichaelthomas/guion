//! The XML of a package kept whole: names keep the prefix and namespace the file wrote, so a
//! piece the reader has no word for can be written out again as it stood.

use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;

use guion_xml::{escape_attribute, escape_text, EventKind, Limits, Pull, Reader, XMLNS_NAMESPACE};

use crate::xml::named;
use crate::Error;

const MAX_DEPTH: usize = 256;
const MAX_NODES: usize = 4_000_000;

#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Name {
    /// `prefix:local` by namespace, as in [`crate::xml`].
    pub short: String,
    pub namespace: String,
    pub prefix: String,
    pub local: String,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Elem {
    pub name: Rc<Name>,
    pub attributes: Vec<(Rc<Name>, String)>,
    pub children: Vec<Elem>,
    /// Of a text node, whose name is empty.
    pub text: String,
}

/// The prefixes a root element declares.
pub(crate) type Scope = BTreeMap<String, String>;

pub(crate) struct Tree {
    pub root: Elem,
    pub scope: Scope,
}

#[derive(Default)]
struct Names(HashMap<String, Vec<Rc<Name>>>);

impl Names {
    fn of(&mut self, name: guion_xml::Name) -> Rc<Name> {
        let same = self.0.entry(name.local.clone()).or_default();
        if let Some(found) = same
            .iter()
            .find(|n| n.namespace == name.namespace && n.prefix == name.prefix)
        {
            return found.clone();
        }
        let made = Rc::new(Name {
            short: named(&name.namespace, &name.local),
            namespace: name.namespace,
            prefix: name.prefix,
            local: name.local,
        });
        same.push(made.clone());
        made
    }
}

pub(crate) fn parse(source: &[u8]) -> Result<Tree, Error> {
    let limits = Limits {
        max_bytes: source.len() as u64,
        max_depth: MAX_DEPTH,
        max_nodes: MAX_NODES,
        ..Limits::default()
    };
    let bad = |e: guion_xml::XmlError| {
        if e.code == guion_xml::LIMIT {
            Error::limit("levels or nodes of XML")
        } else {
            Error::format(format!("a part is not XML: {}", e.message))
        }
    };
    let mut reader = Reader::from_bytes(source, limits).map_err(bad)?;
    let mut names = Names::default();
    let mut scope = Scope::new();
    let mut stack = vec![Elem::default()];
    let mut nodes = 0usize;
    loop {
        let event = match reader.pull().map_err(bad)? {
            Pull::Event(event) => event,
            Pull::NeedInput => return Err(Error::format("a part ends early")),
        };
        nodes += 1;
        if nodes > MAX_NODES || stack.len() > MAX_DEPTH {
            return Err(Error::limit("levels or nodes of XML"));
        }
        match event.kind {
            EventKind::Start => {
                let mut attributes = Vec::new();
                for (name, value) in event.attributes {
                    if name.namespace == XMLNS_NAMESPACE || name.prefix == "xmlns" {
                        scope.entry(name.local).or_insert(value);
                    } else if name.prefix.is_empty() && name.local == "xmlns" {
                        scope.entry(String::new()).or_insert(value);
                    } else {
                        attributes.push((names.of(name), value));
                    }
                }
                stack.push(Elem {
                    name: names.of(event.name),
                    attributes,
                    ..Elem::default()
                });
            }
            EventKind::End => {
                if let (Some(node), Some(parent)) = (stack.pop(), stack.last_mut()) {
                    parent.children.push(node);
                }
            }
            EventKind::Text | EventKind::CData => {
                if let Some(parent) = stack.last_mut() {
                    match parent.children.last_mut() {
                        Some(last) if last.is_text() => last.text.push_str(&event.text),
                        _ => parent.children.push(Elem {
                            text: event.text,
                            ..Elem::default()
                        }),
                    }
                }
            }
            EventKind::Comment | EventKind::Instruction => {}
            EventKind::Eof => break,
        }
    }
    let root = stack
        .into_iter()
        .next()
        .and_then(|d| d.children.into_iter().find(|n| !n.is_text()))
        .ok_or_else(|| Error::format("a part has no root element"))?;
    Ok(Tree { root, scope })
}

impl Elem {
    pub fn is_text(&self) -> bool {
        self.name.local.is_empty()
    }

    pub fn is(&self, name: &str) -> bool {
        self.name.short == name
    }

    pub fn short(&self) -> &str {
        &self.name.short
    }

    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(n, _)| n.short == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&Elem> {
        self.children.iter().find(|c| c.is(name))
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Elem> {
        self.children.iter().filter(move |c| c.is(name))
    }

    pub fn path(&self, path: &[&str]) -> Option<&Elem> {
        path.iter().try_fold(self, |node, name| node.child(name))
    }

    /// The `w:val` of a child.
    pub fn val(&self, name: &str) -> Option<&str> {
        self.child(name)?.attr("w:val")
    }

    pub fn find(&self, name: &str) -> Option<&Elem> {
        self.children
            .iter()
            .find_map(|c| if c.is(name) { Some(c) } else { c.find(name) })
    }

    pub fn text_content(&self) -> String {
        fn walk(node: &Elem, out: &mut String) {
            out.push_str(&node.text);
            for child in &node.children {
                walk(child, out);
            }
        }
        let mut out = String::new();
        walk(self, &mut out);
        out
    }

    pub fn walk<'a>(&'a self, visit: &mut dyn FnMut(&'a Elem)) {
        visit(self);
        for child in &self.children {
            child.walk(visit);
        }
    }

    /// The element as XML that stands alone: every prefix it uses is declared on it.
    pub fn render(&self, scope: &Scope) -> String {
        let mut used = Scope::new();
        self.walk(&mut |node| {
            if node.is_text() {
                return;
            }
            used.entry(node.name.prefix.clone())
                .or_insert_with(|| node.name.namespace.clone());
            for (name, value) in &node.attributes {
                if !name.prefix.is_empty() && name.prefix != "xml" {
                    used.entry(name.prefix.clone())
                        .or_insert_with(|| name.namespace.clone());
                }
                // Prefixes named in a value.
                if name.local == "Requires" || name.local == "Ignorable" {
                    for token in value.split_whitespace() {
                        if let Some(uri) = scope.get(token) {
                            used.entry(token.to_owned()).or_insert_with(|| uri.clone());
                        }
                    }
                }
            }
        });
        if used.get("").is_some_and(String::is_empty) {
            used.remove("");
        }
        let mut out = String::new();
        self.write(&mut out, &Scope::new(), &used);
        out
    }

    fn write(&self, out: &mut String, scope: &Scope, declare: &Scope) {
        if self.is_text() {
            out.push_str(&escape_text(&self.text));
            return;
        }
        let mut inner = scope.clone();
        let mut added = declare.clone();
        let mut need = |prefix: &str, uri: &str| {
            let now = added.get(prefix).or_else(|| scope.get(prefix));
            if now.map_or("", String::as_str) != uri {
                added.insert(prefix.to_owned(), uri.to_owned());
            }
        };
        need(&self.name.prefix, &self.name.namespace);
        for (name, _) in &self.attributes {
            if !name.prefix.is_empty() && name.prefix != "xml" {
                need(&name.prefix, &name.namespace);
            }
        }
        let tag = qualified(&self.name);
        out.push('<');
        out.push_str(&tag);
        for (prefix, uri) in added {
            out.push_str(if prefix.is_empty() {
                " xmlns"
            } else {
                " xmlns:"
            });
            out.push_str(&prefix);
            out.push_str("=\"");
            out.push_str(&escape_attribute(&uri));
            out.push('"');
            inner.insert(prefix, uri);
        }
        for (name, value) in &self.attributes {
            out.push(' ');
            out.push_str(&qualified(name));
            out.push_str("=\"");
            out.push_str(&escape_attribute(value));
            out.push('"');
        }
        if self.children.is_empty() {
            out.push_str("/>");
            return;
        }
        out.push('>');
        let none = Scope::new();
        for child in &self.children {
            child.write(out, &inner, &none);
        }
        out.push_str("</");
        out.push_str(&tag);
        out.push('>');
    }

    /// Changes attribute values below, itself included.
    pub fn rewrite(&mut self, change: &mut dyn FnMut(&Name, &Name, &str) -> Option<String>) {
        let own = self.name.clone();
        for (name, value) in &mut self.attributes {
            if let Some(new) = change(&own, name, value) {
                *value = new;
            }
        }
        for child in &mut self.children {
            child.rewrite(change);
        }
    }
}

fn qualified(name: &Name) -> String {
    if name.prefix.is_empty() {
        name.local.clone()
    } else {
        format!("{}:{}", name.prefix, name.local)
    }
}
