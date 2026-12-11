//! Document structure and namespaces over the lexer's tokens: one root element, only comments,
//! processing instructions and space around it, at most one DOCTYPE before it, matching end
//! tags, the depth limit, and the Namespaces in XML rules. Shared by the tree builder and the
//! stream reader, so the two accept exactly the same documents.

use crate::chars::{is_ncname, XMLNS_NAMESPACE, XML_NAMESPACE};
use crate::error::{LIMIT, NAMESPACE, PARSE};
use crate::lexer::{attribute_value, LexError, Lexed, Lexer, RawAttr, Span, Token};

#[derive(Clone, Debug, PartialEq, Eq, Hash, Default)]
pub struct Name {
    pub namespace: String,
    pub local: String,
    pub prefix: String,
}

#[derive(Debug)]
pub(crate) struct ResolvedAttr {
    pub name: Name,
    pub raw: RawAttr,
}

#[derive(Debug)]
pub(crate) enum Item {
    /// A start tag. `empty` for `<a/>`; no `End` follows it from the driver.
    Start {
        span: Span,
        name: Name,
        attrs: Vec<ResolvedAttr>,
        tail: Span,
        empty: bool,
    },
    End {
        span: Span,
    },
    Text {
        span: Span,
    },
    CData {
        span: Span,
        content: Span,
    },
    Comment {
        span: Span,
        content: Span,
        in_root: bool,
    },
    Pi {
        span: Span,
        target: Span,
        data: Span,
        in_root: bool,
    },
    /// The XML declaration, a DOCTYPE, or space outside the root element.
    Outside {
        span: Span,
        encoding: Option<Span>,
    },
    Eof,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Prolog,
    Content,
    Epilog,
}

struct Open {
    qname: String,
    bindings: usize,
}

pub(crate) struct Driver {
    phase: Phase,
    seen_doctype: bool,
    seen_markup: bool,
    open: Vec<Open>,
    /// (prefix, namespace); "" is the default namespace.
    bindings: Vec<(String, String)>,
}

pub(crate) enum Step {
    Item(Item, usize),
    NeedMore,
}

impl Driver {
    pub fn new() -> Self {
        Driver {
            phase: Phase::Prolog,
            seen_doctype: false,
            seen_markup: false,
            open: Vec::new(),
            bindings: Vec::new(),
        }
    }

    /// Reads the next item at `pos`; `document_start` is true only at offset 0 of the document.
    pub fn next(
        &mut self,
        lexer: &Lexer<'_>,
        pos: usize,
        document_start: bool,
    ) -> Result<Step, LexError> {
        let lexed = lexer.next(pos, document_start && !self.seen_markup)?;
        let token = match lexed {
            Lexed::NeedMore => return Ok(Step::NeedMore),
            Lexed::End => {
                return match self.phase {
                    Phase::Epilog => Ok(Step::Item(Item::Eof, pos)),
                    Phase::Prolog => Err(err(PARSE, "the document has no root element", pos)),
                    Phase::Content => Err(err(
                        PARSE,
                        format!(
                            "the element `{}` is not closed",
                            self.open.last().map(|o| o.qname.as_str()).unwrap_or("")
                        ),
                        pos,
                    )),
                };
            }
            Lexed::Token(token) => token,
        };
        let in_root = self.phase == Phase::Content;
        let item = match token {
            Token::XmlDecl { span, encoding } => {
                self.seen_markup = true;
                Item::Outside { span, encoding }
            }
            Token::Text { span, all_space } => {
                if in_root {
                    Item::Text { span }
                } else if all_space {
                    Item::Outside {
                        span,
                        encoding: None,
                    }
                } else {
                    return Err(err(
                        PARSE,
                        "text is not allowed outside the root element",
                        span.start,
                    ));
                }
            }
            Token::CData { span, content } => {
                if !in_root {
                    return Err(err(
                        PARSE,
                        "a CDATA section is not allowed outside the root element",
                        span.start,
                    ));
                }
                Item::CData { span, content }
            }
            Token::Comment { span, content } => Item::Comment {
                span,
                content,
                in_root,
            },
            Token::Pi { span, target, data } => {
                if lexer.text[target.clone()].contains(':') {
                    return Err(err(
                        NAMESPACE,
                        "a processing instruction's target may not contain `:`",
                        target.start,
                    ));
                }
                Item::Pi {
                    span,
                    target,
                    data,
                    in_root,
                }
            }
            Token::Doctype { span } => {
                if self.phase != Phase::Prolog || self.seen_doctype {
                    return Err(err(
                        PARSE,
                        "a DOCTYPE may only come once, before the root element",
                        span.start,
                    ));
                }
                self.seen_doctype = true;
                Item::Outside {
                    span,
                    encoding: None,
                }
            }
            Token::StartTag {
                span,
                name,
                attrs,
                tail,
                empty,
            } => {
                if self.phase == Phase::Epilog {
                    return Err(err(
                        PARSE,
                        "a document has only one root element",
                        span.start,
                    ));
                }
                if self.open.len() >= lexer.limits.max_depth {
                    return Err(err(
                        LIMIT,
                        format!("max_depth ({}) exceeded", lexer.limits.max_depth),
                        span.start,
                    ));
                }
                self.start(lexer, span, name, attrs, tail, empty)?
            }
            Token::EndTag { span, name } => {
                let Some(open) = self.open.pop() else {
                    return Err(err(
                        PARSE,
                        "an end tag with no element to close",
                        span.start,
                    ));
                };
                let qname = &lexer.text[name.clone()];
                if qname != open.qname {
                    return Err(err(
                        PARSE,
                        format!(
                            "the end tag `{qname}` does not match the start tag `{}`",
                            open.qname
                        ),
                        span.start,
                    ));
                }
                self.bindings.truncate(open.bindings);
                if self.open.is_empty() {
                    self.phase = Phase::Epilog;
                }
                Item::End { span }
            }
        };
        self.seen_markup = true;
        let next = match &item {
            Item::Start { span, .. }
            | Item::End { span }
            | Item::Text { span }
            | Item::CData { span, .. }
            | Item::Comment { span, .. }
            | Item::Pi { span, .. }
            | Item::Outside { span, .. } => span.end,
            Item::Eof => pos,
        };
        Ok(Step::Item(item, next))
    }

    fn start(
        &mut self,
        lexer: &Lexer<'_>,
        span: Span,
        name: Span,
        attrs: Vec<RawAttr>,
        tail: Span,
        empty: bool,
    ) -> Result<Item, LexError> {
        let text = lexer.text;
        let mark = self.bindings.len();
        // Declarations first: they apply to the element's own name and attributes.
        for attr in &attrs {
            let qname = &text[attr.name.clone()];
            let (prefix, declared) = if qname == "xmlns" {
                ("", true)
            } else if let Some(prefix) = qname.strip_prefix("xmlns:") {
                (prefix, true)
            } else {
                ("", false)
            };
            if !declared {
                continue;
            }
            let value = attribute_value(&text[attr.value.clone()]).into_owned();
            if !prefix.is_empty() && !is_ncname(prefix) {
                return Err(err(
                    NAMESPACE,
                    format!("`{qname}` does not declare a valid prefix"),
                    attr.name.start,
                ));
            }
            if prefix == "xmlns" {
                return Err(err(
                    NAMESPACE,
                    "the prefix `xmlns` may not be declared",
                    attr.name.start,
                ));
            }
            if prefix == "xml" && value != XML_NAMESPACE {
                return Err(err(
                    NAMESPACE,
                    "the prefix `xml` may only be bound to its own namespace",
                    attr.name.start,
                ));
            }
            if prefix != "xml" && value == XML_NAMESPACE {
                return Err(err(
                    NAMESPACE,
                    "the XML namespace may only be bound to the prefix `xml`",
                    attr.name.start,
                ));
            }
            if value == XMLNS_NAMESPACE {
                return Err(err(
                    NAMESPACE,
                    "the xmlns namespace may not be declared",
                    attr.name.start,
                ));
            }
            if !prefix.is_empty() && value.is_empty() {
                return Err(err(
                    NAMESPACE,
                    format!("the prefix `{prefix}` may not be undeclared in XML 1.0"),
                    attr.name.start,
                ));
            }
            self.bindings.push((prefix.to_owned(), value));
        }
        let qname = &text[name.clone()];
        let element = self
            .resolve(qname, true)
            .map_err(|message| err(NAMESPACE, message, name.start))?;
        let mut resolved: Vec<ResolvedAttr> = Vec::with_capacity(attrs.len());
        for attr in attrs {
            let attr_qname = &text[attr.name.clone()];
            let name = if attr_qname == "xmlns" {
                Name {
                    namespace: XMLNS_NAMESPACE.to_owned(),
                    local: "xmlns".to_owned(),
                    prefix: String::new(),
                }
            } else {
                self.resolve(attr_qname, false)
                    .map_err(|message| err(NAMESPACE, message, attr.name.start))?
            };
            for earlier in &resolved {
                if &text[earlier.raw.name.clone()] == attr_qname {
                    return Err(err(
                        PARSE,
                        format!("the attribute `{attr_qname}` appears twice"),
                        attr.name.start,
                    ));
                }
                if earlier.name.namespace == name.namespace && earlier.name.local == name.local {
                    return Err(err(
                        NAMESPACE,
                        format!(
                            "two attributes have the expanded name {{{}}}{}",
                            name.namespace, name.local
                        ),
                        attr.name.start,
                    ));
                }
            }
            resolved.push(ResolvedAttr { name, raw: attr });
        }
        if empty {
            self.bindings.truncate(mark);
            if self.open.is_empty() {
                self.phase = Phase::Epilog;
            } else {
                self.phase = Phase::Content;
            }
        } else {
            self.open.push(Open {
                qname: qname.to_owned(),
                bindings: mark,
            });
            self.phase = Phase::Content;
        }
        Ok(Item::Start {
            span,
            name: element,
            attrs: resolved,
            tail,
            empty,
        })
    }

    fn resolve(&self, qname: &str, element: bool) -> Result<Name, String> {
        let (prefix, local) = match qname.split_once(':') {
            Some((prefix, local)) => (prefix, local),
            None => ("", qname),
        };
        if !is_ncname(local)
            || (!prefix.is_empty() && !is_ncname(prefix))
            || (qname.contains(':') && prefix.is_empty())
        {
            return Err(format!("`{qname}` is not a qualified name"));
        }
        if prefix.is_empty() {
            let namespace = if element {
                lookup(&self.bindings, "").unwrap_or("").to_owned()
            } else {
                String::new()
            };
            return Ok(Name {
                namespace,
                local: local.to_owned(),
                prefix: String::new(),
            });
        }
        if prefix == "xmlns" {
            if element {
                return Err("an element may not have the prefix `xmlns`".to_owned());
            }
            return Ok(Name {
                namespace: XMLNS_NAMESPACE.to_owned(),
                local: local.to_owned(),
                prefix: prefix.to_owned(),
            });
        }
        let namespace = match lookup(&self.bindings, prefix) {
            Some(namespace) => namespace.to_owned(),
            None if prefix == "xml" => XML_NAMESPACE.to_owned(),
            None => return Err(format!("the prefix `{prefix}` is not declared")),
        };
        Ok(Name {
            namespace,
            local: local.to_owned(),
            prefix: prefix.to_owned(),
        })
    }
}

pub(crate) fn lookup<'a>(bindings: &'a [(String, String)], prefix: &str) -> Option<&'a str> {
    bindings
        .iter()
        .rev()
        .find(|(candidate, _)| candidate == prefix)
        .map(|(_, namespace)| namespace.as_str())
        .filter(|namespace| !(prefix.is_empty() && namespace.is_empty()))
}

fn err(code: &'static str, message: impl Into<String>, offset: usize) -> LexError {
    LexError {
        code,
        message: message.into(),
        offset,
    }
}
