//! The writer: a document written element by element, escaped and namespace-declared as it goes.

use crate::chars::{all_chars, is_ncname, XMLNS_NAMESPACE, XML_NAMESPACE};
use crate::driver::{lookup, Name};
use crate::error::{XmlError, WRITE};
use crate::escape::{escape_attribute_into, escape_text_into};

#[derive(Default)]
pub struct Writer {
    out: Vec<u8>,
    open: Vec<(String, usize)>,
    bindings: Vec<(String, String)>,
    start_pending: bool,
    wrote_root: bool,
    wrote_anything: bool,
}

fn fail(message: impl Into<String>) -> XmlError {
    XmlError::new(WRITE, message)
}

fn qname(prefix: &str, local: &str) -> String {
    if prefix.is_empty() {
        local.to_owned()
    } else {
        format!("{prefix}:{local}")
    }
}

impl Writer {
    pub fn new() -> Self {
        Writer::default()
    }

    pub fn declaration(&mut self) -> Result<(), XmlError> {
        if self.wrote_anything {
            return Err(fail("the XML declaration must come first"));
        }
        self.out
            .extend_from_slice(b"<?xml version=\"1.0\" encoding=\"UTF-8\"?>");
        self.wrote_anything = true;
        Ok(())
    }

    fn close_start(&mut self) {
        if self.start_pending {
            self.out.push(b'>');
            self.start_pending = false;
        }
    }

    fn check_name(name: &Name, what: &str) -> Result<(), XmlError> {
        if !is_ncname(&name.local) {
            return Err(fail(format!(
                "`{}` is not a valid XML name for {what}",
                name.local
            )));
        }
        if !name.prefix.is_empty() && !is_ncname(&name.prefix) {
            return Err(fail(format!("`{}` is not a valid prefix", name.prefix)));
        }
        if name.namespace.is_empty() && !name.prefix.is_empty() {
            return Err(fail(format!(
                "the prefix `{}` needs a namespace",
                name.prefix
            )));
        }
        if name.prefix == "xml" && name.namespace != XML_NAMESPACE {
            return Err(fail("the prefix `xml` belongs to the XML namespace"));
        }
        Ok(())
    }

    fn check_text(text: &str) -> Result<(), XmlError> {
        if let Some(c) = all_chars(text) {
            return Err(fail(format!("U+{:04X} cannot be written in XML", c as u32)));
        }
        Ok(())
    }

    /// Writes a start tag. Attributes in the xmlns namespace are namespace declarations and are
    /// written first; a namespace the element or an attribute needs that has no prefix in scope
    /// is declared on the element.
    pub fn start(&mut self, name: &Name, attributes: &[(Name, String)]) -> Result<(), XmlError> {
        if self.open.is_empty() && self.wrote_root {
            return Err(fail("a document has one root element"));
        }
        Self::check_name(name, "an element")?;
        if name.namespace == XMLNS_NAMESPACE || name.prefix == "xmlns" {
            return Err(fail("an element cannot be in the xmlns namespace"));
        }
        self.close_start();
        let mark = self.bindings.len();
        let mut declarations: Vec<(String, String)> = Vec::new();
        let mut plain: Vec<&(Name, String)> = Vec::new();
        for attr in attributes {
            Self::check_text(&attr.1)?;
            if attr.0.namespace == XMLNS_NAMESPACE {
                let prefix = if attr.0.prefix.is_empty() && attr.0.local == "xmlns" {
                    String::new()
                } else {
                    attr.0.local.clone()
                };
                if !prefix.is_empty() && !is_ncname(&prefix) {
                    return Err(fail(format!("`{prefix}` is not a valid prefix")));
                }
                if prefix == "xmlns"
                    || (prefix == "xml") != (attr.1 == XML_NAMESPACE)
                    || attr.1 == XMLNS_NAMESPACE
                    || (!prefix.is_empty() && attr.1.is_empty())
                {
                    return Err(fail(format!("`{}` cannot be bound to `{prefix}`", attr.1)));
                }
                declarations.push((prefix, attr.1.clone()));
            } else {
                Self::check_name(&attr.0, "an attribute")?;
                plain.push(attr);
            }
        }
        self.bindings.extend(declarations.iter().cloned());
        // The element's own name.
        let element_prefix = if name.namespace == XML_NAMESPACE {
            "xml".to_owned()
        } else if name.namespace.is_empty() {
            if lookup(&self.bindings, "").is_some() {
                declarations.push((String::new(), String::new()));
                self.bindings.push((String::new(), String::new()));
            }
            String::new()
        } else if !name.prefix.is_empty() {
            if lookup(&self.bindings, &name.prefix) != Some(name.namespace.as_str()) {
                declarations.push((name.prefix.clone(), name.namespace.clone()));
                self.bindings
                    .push((name.prefix.clone(), name.namespace.clone()));
            }
            name.prefix.clone()
        } else if lookup(&self.bindings, "") == Some(name.namespace.as_str()) {
            String::new()
        } else {
            declarations.push((String::new(), name.namespace.clone()));
            self.bindings.push((String::new(), name.namespace.clone()));
            String::new()
        };
        // Attributes: a namespaced attribute needs a prefix.
        let mut written: Vec<(String, &str)> = Vec::new();
        for attr in plain {
            let prefix = if attr.0.namespace.is_empty() {
                String::new()
            } else if attr.0.namespace == XML_NAMESPACE {
                "xml".to_owned()
            } else if !attr.0.prefix.is_empty()
                && lookup(&self.bindings, &attr.0.prefix) == Some(attr.0.namespace.as_str())
            {
                attr.0.prefix.clone()
            } else if !attr.0.prefix.is_empty()
                && !declarations.iter().any(|(p, _)| p == &attr.0.prefix)
            {
                declarations.push((attr.0.prefix.clone(), attr.0.namespace.clone()));
                self.bindings
                    .push((attr.0.prefix.clone(), attr.0.namespace.clone()));
                attr.0.prefix.clone()
            } else if let Some((prefix, _)) = self.bindings.iter().rev().find(|(p, ns)| {
                !p.is_empty()
                    && ns == &attr.0.namespace
                    && lookup(&self.bindings, p) == Some(ns.as_str())
            }) {
                prefix.clone()
            } else {
                let mut counter = 0;
                let prefix = loop {
                    let candidate = format!("ns{counter}");
                    if lookup(&self.bindings, &candidate).is_none() {
                        break candidate;
                    }
                    counter += 1;
                };
                declarations.push((prefix.clone(), attr.0.namespace.clone()));
                self.bindings
                    .push((prefix.clone(), attr.0.namespace.clone()));
                prefix
            };
            let full = qname(&prefix, &attr.0.local);
            if written.iter().any(|(existing, _)| existing == &full) {
                return Err(fail(format!("the attribute `{full}` is written twice")));
            }
            written.push((full, &attr.1));
        }
        let element = qname(&element_prefix, &name.local);
        self.out.push(b'<');
        self.out.extend_from_slice(element.as_bytes());
        for (prefix, namespace) in &declarations {
            self.out.extend_from_slice(if prefix.is_empty() {
                b" xmlns=\"".as_slice()
            } else {
                b" xmlns:".as_slice()
            });
            if !prefix.is_empty() {
                self.out.extend_from_slice(prefix.as_bytes());
                self.out.extend_from_slice(b"=\"");
            }
            escape_attribute_into(namespace, b'"', &mut self.out);
            self.out.push(b'"');
        }
        for (full, value) in written {
            self.out.push(b' ');
            self.out.extend_from_slice(full.as_bytes());
            self.out.extend_from_slice(b"=\"");
            escape_attribute_into(value, b'"', &mut self.out);
            self.out.push(b'"');
        }
        self.start_pending = true;
        self.open.push((element, mark));
        self.wrote_root = true;
        self.wrote_anything = true;
        Ok(())
    }

    pub fn text(&mut self, text: &str) -> Result<(), XmlError> {
        Self::check_text(text)?;
        if self.open.is_empty() && !text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r')) {
            return Err(fail("text outside the root element"));
        }
        self.close_start();
        escape_text_into(text, &mut self.out);
        self.wrote_anything = true;
        Ok(())
    }

    pub fn end(&mut self) -> Result<(), XmlError> {
        let Some((element, mark)) = self.open.pop() else {
            return Err(fail("no element is open"));
        };
        if self.start_pending {
            self.out.extend_from_slice(b"/>");
            self.start_pending = false;
        } else {
            self.out.extend_from_slice(b"</");
            self.out.extend_from_slice(element.as_bytes());
            self.out.push(b'>');
        }
        self.bindings.truncate(mark);
        Ok(())
    }

    pub fn finish(&mut self) -> Result<Vec<u8>, XmlError> {
        if let Some((element, _)) = self.open.last() {
            return Err(fail(format!("the element `{element}` is still open")));
        }
        if !self.wrote_root {
            return Err(fail("nothing was written: a document needs a root element"));
        }
        Ok(std::mem::take(&mut self.out))
    }
}
