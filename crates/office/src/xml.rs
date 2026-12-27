//! A small tree of the XML a package holds, built with `guion-xml`'s reader (which refuses
//! document type definitions, so there are no entities to expand).

use guion_xml::{EventKind, Limits, Pull, Reader};

use crate::Error;

/// Elements nested deeper than this are refused.
const MAX_DEPTH: usize = 256;
const MAX_NODES: usize = 4_000_000;

#[derive(Debug, Default)]
pub struct Node {
    /// `prefix:local` for the namespaces the formats use (by namespace, not by the prefix the
    /// file chose), else the local name. A text node has an empty name.
    pub name: String,
    pub attributes: Vec<(String, String)>,
    pub children: Vec<Node>,
    pub text: String,
}

/// The short name of a namespace.
fn prefix(namespace: &str) -> &'static str {
    if namespace.is_empty() {
        return "";
    }
    if let Some(odf) = namespace.strip_prefix("urn:oasis:names:tc:opendocument:xmlns:") {
        return match odf.split(':').next().unwrap_or("") {
            "text" => "text",
            "table" => "table",
            "drawing" => "draw",
            "style" => "style",
            "office" => "office",
            "presentation" => "presentation",
            "meta" => "meta",
            "config" => "config",
            "xsl-fo-compatible" => "fo",
            "svg-compatible" => "svg",
            "datastyle" => "number",
            _ => "",
        };
    }
    let last = namespace
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    match last {
        // Transitional and strict OOXML name their namespaces alike at the end.
        "main" => {
            if namespace.contains("wordprocessingml") || namespace.contains("/w15") {
                "w"
            } else if namespace.contains("presentationml") {
                "p"
            } else if namespace.contains("drawingml") {
                "a"
            } else {
                ""
            }
        }
        "relationships" => "r",
        "math" => "m",
        "wordprocessingDrawing" => "wp",
        "picture" => "pic",
        "table" if namespace.contains("drawingml") => "a",
        "xlink" => "xlink",
        "1.1" if namespace.contains("purl.org/dc") => "dc",
        "terms" => "dcterms",
        "2006" if namespace.contains("markup-compatibility") => "mc",
        "vml" => "v",
        "wordml" => "w14",
        "wordprocessingShape" => "wps",
        _ => "",
    }
}

pub(crate) fn named(namespace: &str, local: &str) -> String {
    match prefix(namespace) {
        "" => local.to_owned(),
        p => format!("{p}:{local}"),
    }
}

pub fn parse(source: &[u8]) -> Result<Node, Error> {
    let limits = Limits {
        max_bytes: source.len() as u64,
        max_depth: MAX_DEPTH,
        max_nodes: MAX_NODES,
        ..Limits::default()
    };
    let bad = |e: guion_xml::XmlError| Error::format(format!("a part is not XML: {}", e.message));
    let mut reader = Reader::from_bytes(source, limits).map_err(bad)?;
    let mut stack = vec![Node::default()];
    let mut nodes = 0usize;
    loop {
        let event = match reader.pull().map_err(bad)? {
            Pull::Event(event) => event,
            Pull::NeedInput => return Err(Error::format("a part ends early")),
        };
        nodes += 1;
        if nodes > MAX_NODES {
            return Err(Error::limit("XML nodes"));
        }
        match event.kind {
            EventKind::Start => {
                if stack.len() > MAX_DEPTH {
                    return Err(Error::limit("levels of XML"));
                }
                stack.push(Node {
                    name: named(&event.name.namespace, &event.name.local),
                    attributes: event
                        .attributes
                        .into_iter()
                        .map(|(n, v)| (named(&n.namespace, &n.local), v))
                        .collect(),
                    ..Node::default()
                });
            }
            EventKind::End => {
                if let (Some(node), Some(parent)) = (stack.pop(), stack.last_mut()) {
                    parent.children.push(node);
                }
            }
            EventKind::Text | EventKind::CData => {
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(Node {
                        text: event.text,
                        ..Node::default()
                    });
                }
            }
            EventKind::Comment | EventKind::Instruction => {}
            EventKind::Eof => break,
        }
    }
    stack
        .into_iter()
        .next()
        .and_then(|document| document.children.into_iter().find(|n| !n.name.is_empty()))
        .ok_or_else(|| Error::format("a part has no root element"))
}

impl Node {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, v)| v.as_str())
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Node> {
        self.children.iter().filter(move |c| c.name == name)
    }

    /// The child along a path of names.
    pub fn path(&self, path: &[&str]) -> Option<&Node> {
        path.iter().try_fold(self, |node, name| node.child(name))
    }

    /// The first element named `name` anywhere below, in document order.
    pub fn find(&self, name: &str) -> Option<&Node> {
        self.children.iter().find_map(|c| {
            if c.name == name {
                Some(c)
            } else {
                c.find(name)
            }
        })
    }

    /// Every element named `name` below, not looking inside one that was found.
    pub fn find_all<'a>(&'a self, name: &str, out: &mut Vec<&'a Node>) {
        for c in &self.children {
            if c.name == name {
                out.push(c);
            } else {
                c.find_all(name, out);
            }
        }
    }

    /// All the text below.
    pub fn text_content(&self) -> String {
        let mut out = self.text.clone();
        for child in &self.children {
            out.push_str(&child.text_content());
        }
        out
    }
}
