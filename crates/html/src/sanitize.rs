//! A page cut down to an allow-list, for showing HTML that came from someone else (a mail body).
//!
//! The page is read as a browser reads it, copied node by node keeping only what the policy names, written
//! again, and read and cut again until that changes nothing, so that what a browser makes of the result holds
//! nothing outside the list. Some elements are never kept, whatever a policy says: those that run code,
//! load other pages or change how text after them is read.

use std::collections::HashSet;

use crate::builder::{self, Limits};
use crate::dom::{Attribute, Document, Kind, Namespace};
use crate::serialize::serialize;
use crate::tokenizer::normalize_newlines;

#[derive(Clone, Debug, Default)]
pub struct Policy {
    pub elements: HashSet<String>,
    /// `name` for any element, `element.name` for one.
    pub attributes: HashSet<String>,
    /// The URL schemes a link may have; a relative URL has none and is kept.
    pub schemes: HashSet<String>,
    /// Keeps `data:` URLs of raster images in `img src`.
    pub data_images: bool,
    /// Keeps images loaded from a server; otherwise their `src` is removed and listed.
    pub remote_images: bool,
    /// Keeps `style` attributes, cut to the properties that only set how text and boxes look.
    pub styles: bool,
}

#[derive(Clone, Debug, Default)]
pub struct Cleaned {
    pub html: String,
    /// What was taken out, each kind once, in the order first met.
    pub removed: Vec<String>,
    /// The addresses of the images that were not loaded.
    pub remote_images: Vec<String>,
}

/// Elements no policy can keep.
const NEVER: &[&str] = &[
    "applet",
    "base",
    "basefont",
    "bgsound",
    "body",
    "embed",
    "frame",
    "frameset",
    "head",
    "html",
    "iframe",
    "link",
    "math",
    "meta",
    "noembed",
    "noframes",
    "noscript",
    "object",
    "param",
    "plaintext",
    "portal",
    "script",
    "style",
    "svg",
    "template",
    "title",
    "xmp",
];

/// Elements whose content goes with them.
const DROPPED_WHOLE: &[&str] = &[
    "applet",
    "audio",
    "canvas",
    "datalist",
    "embed",
    "frame",
    "frameset",
    "iframe",
    "noembed",
    "noframes",
    "noscript",
    "object",
    "plaintext",
    "portal",
    "script",
    "select",
    "style",
    "template",
    "textarea",
    "title",
    "video",
    "xmp",
];

const URL_ATTRIBUTES: &[&str] = &[
    "action",
    "background",
    "cite",
    "data",
    "formaction",
    "href",
    "longdesc",
    "ping",
    "poster",
    "src",
    "srcset",
    "usemap",
];

const STYLE_PROPERTIES: &[&str] = &[
    "background-color",
    "border",
    "border-bottom",
    "border-collapse",
    "border-color",
    "border-left",
    "border-radius",
    "border-right",
    "border-spacing",
    "border-style",
    "border-top",
    "border-width",
    "color",
    "direction",
    "display",
    "font",
    "font-family",
    "font-size",
    "font-style",
    "font-variant",
    "font-weight",
    "height",
    "letter-spacing",
    "line-height",
    "list-style-type",
    "margin",
    "margin-bottom",
    "margin-left",
    "margin-right",
    "margin-top",
    "max-height",
    "max-width",
    "min-height",
    "min-width",
    "padding",
    "padding-bottom",
    "padding-left",
    "padding-right",
    "padding-top",
    "table-layout",
    "text-align",
    "text-decoration",
    "text-indent",
    "text-transform",
    "vertical-align",
    "white-space",
    "width",
    "word-break",
    "word-spacing",
    "word-wrap",
];

/// The scheme of a URL as a browser reads it: controls and spaces at the ends and every tab and line
/// break are not part of it. `None` for a relative URL.
pub fn scheme_of(url: &str) -> Option<String> {
    let clean: String = url
        .trim_matches(|c| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let (scheme, _) = clean.split_once(':')?;
    let mut chars = scheme.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    valid.then(|| scheme.to_ascii_lowercase())
}

fn is_remote(url: &str) -> bool {
    let trimmed: String = url
        .trim_matches(|c| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    match scheme_of(&trimmed) {
        Some(scheme) => !matches!(scheme.as_str(), "data" | "cid"),
        // `//host/path` takes the page's scheme; a browser reads `\` as `/` there.
        None => trimmed.replace('\\', "/").starts_with("//"),
    }
}

fn data_image(url: &str) -> bool {
    let lower = url.trim_matches(|c| c <= ' ').to_ascii_lowercase();
    ["png", "gif", "jpeg", "jpg", "webp", "bmp"]
        .iter()
        .any(|kind| {
            lower
                .strip_prefix("data:image/")
                .and_then(|rest| rest.strip_prefix(kind))
                .is_some_and(|rest| rest.starts_with(';') || rest.starts_with(','))
        })
}

/// The declarations of a `style` value that only change looks.
fn filtered_style(style: &str) -> String {
    let mut kept = Vec::new();
    // A comment or an escape can hide a name or a function from a reader that does not undo it.
    if style.contains('\\') || style.contains("/*") {
        return String::new();
    }
    for declaration in style.split(';') {
        let Some((name, value)) = declaration.split_once(':') else {
            continue;
        };
        let name = name.trim().to_ascii_lowercase();
        let value = value.trim();
        if !STYLE_PROPERTIES.contains(&name.as_str()) || value.is_empty() {
            continue;
        }
        let lower = value.to_ascii_lowercase();
        let functions_allowed = lower.split('(').enumerate().all(|(index, _)| {
            if index == 0 {
                return true;
            }
            let before = lower.split('(').take(index).collect::<Vec<_>>().join("(");
            let word: String = before
                .chars()
                .rev()
                .take_while(|c| c.is_ascii_alphabetic() || *c == '-')
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            matches!(word.as_str(), "rgb" | "rgba" | "hsl" | "hsla" | "calc")
        });
        if !functions_allowed || value.contains(['<', '>', '@', '{', '}']) {
            continue;
        }
        kept.push(format!("{name}: {value}"));
    }
    kept.join("; ")
}

struct Cleaner<'a> {
    policy: &'a Policy,
    removed: Vec<String>,
    seen: HashSet<String>,
    images: Vec<String>,
    seen_images: HashSet<String>,
}

impl Cleaner<'_> {
    fn note(&mut self, what: String) {
        if self.seen.len() < 1000 && self.seen.insert(what.clone()) {
            self.removed.push(what);
        }
    }

    fn image(&mut self, url: &str) {
        if self.seen_images.len() < 10_000 && self.seen_images.insert(url.to_owned()) {
            self.images.push(url.to_owned());
        }
    }

    fn url_allowed(&mut self, element: &str, name: &str, value: &str) -> bool {
        let scheme = scheme_of(value);
        let image = element == "img" && name == "src" || name == "background";
        if name == "srcset" {
            let candidates: Vec<&str> = value
                .split(',')
                .filter_map(|c| c.split_ascii_whitespace().next())
                .collect();
            if candidates.iter().any(|c| is_remote(c)) && !self.policy.remote_images {
                for url in candidates.iter().filter(|c| is_remote(c)) {
                    self.image(url);
                }
                return false;
            }
            return candidates.iter().all(|c| {
                scheme_of(c).is_none_or(|s| self.policy.schemes.contains(&s) && s != "data")
            }) && !value.to_ascii_lowercase().contains("data:");
        }
        if image {
            if scheme.as_deref() == Some("data") {
                return self.policy.data_images && data_image(value);
            }
            if is_remote(value) && !self.policy.remote_images {
                self.image(value.trim());
                return false;
            }
        }
        match scheme {
            None => true,
            Some(scheme) => {
                // These run or show a document whatever the policy says.
                !matches!(
                    scheme.as_str(),
                    "javascript" | "vbscript" | "data" | "file" | "blob"
                ) && self.policy.schemes.contains(&scheme)
            }
        }
    }

    fn attributes(&mut self, element: &str, attrs: &[Attribute]) -> Vec<Attribute> {
        let mut out = Vec::new();
        for attribute in attrs {
            let name = attribute.name.as_str();
            let listed = self.policy.attributes.contains(name)
                || self
                    .policy
                    .attributes
                    .contains(&format!("{element}.{name}"));
            if name == "style" {
                if self.policy.styles {
                    let style = filtered_style(&attribute.value);
                    if style != attribute.value {
                        self.note("part of a style".to_owned());
                    }
                    if !style.is_empty() {
                        out.push(Attribute {
                            name: name.to_owned(),
                            value: style,
                        });
                    }
                } else {
                    self.note("attribute style".to_owned());
                }
                continue;
            }
            let safe_name = name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
            if !listed || !safe_name || name.starts_with("on") || name == "srcdoc" {
                self.note(format!("attribute {name} on {element}"));
                continue;
            }
            if URL_ATTRIBUTES.contains(&name) && !self.url_allowed(element, name, &attribute.value)
            {
                match scheme_of(&attribute.value) {
                    Some(scheme) => self.note(format!("URL {scheme}: in {name} of {element}")),
                    None => self.note(format!("URL in {name} of {element}")),
                }
                continue;
            }
            out.push(attribute.clone());
        }
        if element == "a" && out.iter().any(|a| a.name == "href") {
            out.retain(|a| a.name != "rel");
            out.push(Attribute {
                name: "rel".to_owned(),
                value: "noopener noreferrer nofollow".to_owned(),
            });
        }
        out
    }

    fn keeps(&self, name: &str) -> bool {
        self.policy.elements.contains(name) && !NEVER.contains(&name)
    }

    /// Copies what is under `from` into `to`; an element that is not kept gives its content to its parent.
    fn copy(&mut self, source: &Document, from: usize, out: &mut Document, to: usize) {
        let mut work: Vec<(usize, usize)> = source.nodes[from]
            .children
            .iter()
            .rev()
            .map(|&c| (c, to))
            .collect();
        while let Some((id, parent)) = work.pop() {
            let node = &source.nodes[id];
            match node.kind {
                Kind::Text => {
                    let text = out.create(
                        Kind::Text,
                        Namespace::Html,
                        String::new(),
                        node.data.clone(),
                        Vec::new(),
                    );
                    out.append(parent, text);
                }
                Kind::Element => {
                    let name = node.name.as_str();
                    if node.namespace != Namespace::Html {
                        self.note(format!("element {}", node.namespace.name()));
                        continue;
                    }
                    let mut target = parent;
                    if self.keeps(name) {
                        let attrs = self.attributes(name, &node.attrs);
                        let copy = out.create(
                            Kind::Element,
                            Namespace::Html,
                            name.to_owned(),
                            String::new(),
                            attrs,
                        );
                        out.append(parent, copy);
                        target = copy;
                    } else {
                        self.note(format!("element {name}"));
                        if DROPPED_WHOLE.contains(&name) {
                            continue;
                        }
                    }
                    work.extend(node.children.iter().rev().map(|&c| (c, target)));
                }
                _ => {}
            }
        }
    }
}

fn child_named(document: &Document, parent: usize, name: &str) -> Option<usize> {
    document.nodes[parent]
        .children
        .iter()
        .copied()
        .find(|&c| document.nodes[c].is_html(name))
}

fn once(cleaner: &mut Cleaner<'_>, html: &str, limits: Limits) -> Result<String, String> {
    let source = builder::parse(&normalize_newlines(html), None, false, limits)?;
    let mut out = Document::new(Kind::Fragment);
    if let Some(root) = child_named(&source, 0, "html") {
        if let Some(head) = child_named(&source, root, "head") {
            for &child in &source.nodes[head].children {
                let node = &source.nodes[child];
                if node.kind == Kind::Element {
                    cleaner.note(format!("element {}", node.name));
                }
            }
        }
        if let Some(body) = child_named(&source, root, "body") {
            for attribute in &source.nodes[body].attrs {
                cleaner.note(format!("attribute {} on body", attribute.name));
            }
            cleaner.copy(&source, body, &mut out, 0);
        }
    }
    Ok(serialize(&out, 0))
}

/// `html` cut to `policy`. The result is a fragment: what stood in the body.
pub fn sanitize(html: &str, policy: &Policy, limits: Limits) -> Result<Cleaned, String> {
    let mut cleaner = Cleaner {
        policy,
        removed: Vec::new(),
        seen: HashSet::new(),
        images: Vec::new(),
        seen_images: HashSet::new(),
    };
    let mut text = once(&mut cleaner, html, limits)?;
    let removed = cleaner.removed.clone();
    let images = cleaner.images.clone();
    let again = Limits {
        max_bytes: usize::MAX,
        max_depth: limits.max_depth.saturating_add(8),
        max_nodes: limits.max_nodes.saturating_mul(2),
        ..limits
    };
    for _ in 0..4 {
        let next = once(&mut cleaner, &text, again)?;
        if next == text {
            return Ok(Cleaned {
                html: text,
                removed,
                remote_images: images,
            });
        }
        text = next;
    }
    Err("the page does not settle when it is cleaned again".to_owned())
}
