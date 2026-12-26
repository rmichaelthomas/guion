//! The HTML fragment serialisation algorithm (section 13.3).

use crate::dom::{Document, Kind, Namespace};

pub fn escape_text(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

pub fn escape_attribute(text: &str, out: &mut String) {
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '\u{a0}' => out.push_str("&nbsp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
}

pub fn is_void(name: &str) -> bool {
    matches!(
        name,
        "area"
            | "base"
            | "basefont"
            | "bgsound"
            | "br"
            | "col"
            | "embed"
            | "frame"
            | "hr"
            | "img"
            | "input"
            | "keygen"
            | "link"
            | "meta"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

fn is_raw(name: &str) -> bool {
    matches!(
        name,
        "style" | "script" | "xmp" | "iframe" | "noembed" | "noframes" | "plaintext"
    )
}

/// Writes `node` with its subtree; a document or fragment root is written as its children.
pub fn serialize(document: &Document, node: usize) -> String {
    let mut out = String::new();
    // (node, whether its end tag is what is left to write).
    let mut work = vec![(node, false)];
    while let Some((id, closing)) = work.pop() {
        let node = &document.nodes[id];
        if closing {
            out.push_str("</");
            out.push_str(&node.name);
            out.push('>');
            continue;
        }
        match node.kind {
            Kind::Document | Kind::Fragment => {
                work.extend(node.children.iter().rev().map(|&c| (c, false)));
            }
            Kind::Element => {
                out.push('<');
                out.push_str(&node.name);
                for attribute in &node.attrs {
                    out.push(' ');
                    out.push_str(&attribute.name);
                    out.push_str("=\"");
                    escape_attribute(&attribute.value, &mut out);
                    out.push('"');
                }
                out.push('>');
                let html = node.namespace == Namespace::Html;
                if html && is_void(&node.name) {
                    continue;
                }
                // The parser drops one line feed after these start tags, so a text that begins with one
                // is written with two.
                if html && matches!(node.name.as_str(), "pre" | "textarea" | "listing") {
                    let starts = node.children.first().is_some_and(|&c| {
                        let child = &document.nodes[c];
                        child.kind == Kind::Text && child.data.starts_with('\n')
                    });
                    if starts {
                        out.push('\n');
                    }
                }
                work.push((id, true));
                work.extend(node.children.iter().rev().map(|&c| (c, false)));
            }
            Kind::Text => {
                let raw = node.parent.is_some_and(|p| {
                    let parent = &document.nodes[p];
                    parent.kind == Kind::Element
                        && parent.namespace == Namespace::Html
                        && is_raw(&parent.name)
                });
                if raw {
                    out.push_str(&node.data);
                } else {
                    escape_text(&node.data, &mut out);
                }
            }
            Kind::Comment => {
                out.push_str("<!--");
                out.push_str(&node.data);
                out.push_str("-->");
            }
            Kind::Doctype => {
                out.push_str("<!DOCTYPE ");
                out.push_str(&node.name);
                out.push('>');
            }
        }
    }
    out
}
