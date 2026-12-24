//! The HTML Standard's tree construction (section 13.2.6), with the customizable `select` rules.

use crate::dom::{Attribute, Document, Kind, Namespace};
use crate::foreign;
use crate::tokenizer::{State, Tag, Token, Tokenizer};

/// The bounds of one parse. Over one is an `Err`, never a fault.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_bytes: usize,
    pub max_depth: usize,
    pub max_nodes: usize,
    pub max_attributes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_bytes: 64 * 1024 * 1024,
            max_depth: 512,
            max_nodes: 2_000_000,
            max_attributes: 1024,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Initial,
    BeforeHtml,
    BeforeHead,
    InHead,
    InHeadNoscript,
    AfterHead,
    InBody,
    Text,
    InTable,
    InTableText,
    InCaption,
    InColumnGroup,
    InTableBody,
    InRow,
    InCell,
    InTemplate,
    AfterBody,
    InFrameset,
    AfterFrameset,
    AfterAfterBody,
    AfterAfterFrameset,
}

/// An entry of the list of active formatting elements.
#[derive(Clone, Debug)]
enum Format {
    Marker,
    Element(usize, Tag),
}

struct Place {
    parent: usize,
    before: Option<usize>,
}

struct Builder<'a> {
    tokens: Tokenizer<'a>,
    doc: Document,
    mode: Mode,
    original: Mode,
    templates: Vec<Mode>,
    open: Vec<usize>,
    formatting: Vec<Format>,
    head: Option<usize>,
    form: Option<usize>,
    context: Option<usize>,
    frameset_ok: bool,
    foster: bool,
    table_text: String,
    scripting: bool,
    skip_newline: bool,
    limits: Limits,
    stopped: bool,
    failure: Option<String>,
    steps: u64,
    /// The bytes of attributes the tree holds: a formatting element is copied with its attributes each
    /// time it is opened again, so a long one could make a tree far larger than the page.
    attribute_bytes: usize,
}

fn is_space_char(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{c}' | '\r' | ' ')
}

fn all_space(text: &str) -> bool {
    text.chars().all(is_space_char)
}

fn is_heading(name: &str) -> bool {
    matches!(name, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn is_special(namespace: Namespace, name: &str) -> bool {
    match namespace {
        Namespace::Html => matches!(
            name,
            "address"
                | "applet"
                | "area"
                | "article"
                | "aside"
                | "base"
                | "basefont"
                | "bgsound"
                | "blockquote"
                | "body"
                | "br"
                | "button"
                | "caption"
                | "center"
                | "col"
                | "colgroup"
                | "dd"
                | "details"
                | "dir"
                | "div"
                | "dl"
                | "dt"
                | "embed"
                | "fieldset"
                | "figcaption"
                | "figure"
                | "footer"
                | "form"
                | "frame"
                | "frameset"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "head"
                | "header"
                | "hgroup"
                | "hr"
                | "html"
                | "iframe"
                | "img"
                | "input"
                | "keygen"
                | "li"
                | "link"
                | "listing"
                | "main"
                | "marquee"
                | "menu"
                | "meta"
                | "nav"
                | "noembed"
                | "noframes"
                | "noscript"
                | "object"
                | "ol"
                | "p"
                | "param"
                | "plaintext"
                | "pre"
                | "script"
                | "search"
                | "section"
                | "select"
                | "source"
                | "style"
                | "summary"
                | "table"
                | "tbody"
                | "td"
                | "template"
                | "textarea"
                | "tfoot"
                | "th"
                | "thead"
                | "title"
                | "tr"
                | "track"
                | "ul"
                | "wbr"
                | "xmp"
        ),
        Namespace::MathMl => matches!(name, "mi" | "mo" | "mn" | "ms" | "mtext" | "annotation-xml"),
        Namespace::Svg => matches!(name, "foreignObject" | "desc" | "title"),
    }
}

#[derive(Clone, Copy)]
enum Scope {
    Default,
    ListItem,
    Button,
    Table,
}

fn is_boundary(scope: Scope, namespace: Namespace, name: &str) -> bool {
    if let Scope::Table = scope {
        return namespace == Namespace::Html && matches!(name, "html" | "table" | "template");
    }
    let base = match namespace {
        Namespace::Html => matches!(
            name,
            "applet"
                | "caption"
                | "html"
                | "table"
                | "td"
                | "th"
                | "marquee"
                | "object"
                | "select"
                | "template"
        ),
        Namespace::MathMl => matches!(name, "mi" | "mo" | "mn" | "ms" | "mtext" | "annotation-xml"),
        Namespace::Svg => matches!(name, "foreignObject" | "desc" | "title"),
    };
    base || match scope {
        Scope::ListItem => namespace == Namespace::Html && matches!(name, "ol" | "ul"),
        Scope::Button => namespace == Namespace::Html && name == "button",
        _ => false,
    }
}

fn start(name: &str) -> Tag {
    Tag {
        name: name.to_owned(),
        ..Tag::default()
    }
}

fn plain_attributes(tag: &Tag) -> Vec<Attribute> {
    tag.attrs
        .iter()
        .map(|(name, value)| Attribute {
            name: name.clone(),
            value: value.clone(),
        })
        .collect()
}

impl Builder<'_> {
    fn name(&self, node: usize) -> &str {
        &self.doc.nodes[node].name
    }

    fn ns(&self, node: usize) -> Namespace {
        self.doc.nodes[node].namespace
    }

    fn is(&self, node: usize, name: &str) -> bool {
        self.doc.nodes[node].is_html(name)
    }

    fn one_of(&self, node: usize, names: &[&str]) -> bool {
        self.ns(node) == Namespace::Html && names.contains(&self.name(node))
    }

    fn current(&self) -> usize {
        *self.open.last().unwrap_or(&0)
    }

    fn current_is(&self, name: &str) -> bool {
        self.open.last().is_some_and(|n| self.is(*n, name))
    }

    fn current_one_of(&self, names: &[&str]) -> bool {
        self.open.last().is_some_and(|n| self.one_of(*n, names))
    }

    fn adjusted_current(&self) -> Option<usize> {
        if self.context.is_some() && self.open.len() == 1 {
            self.context
        } else {
            self.open.last().copied()
        }
    }

    fn has_template(&self) -> bool {
        self.open.iter().any(|n| self.is(*n, "template"))
    }

    fn fail(&mut self, message: String) {
        if self.failure.is_none() {
            self.failure = Some(message);
        }
        self.stopped = true;
    }

    // ---- the stack of open elements ----

    fn pop(&mut self) -> Option<usize> {
        self.open.pop()
    }

    fn push(&mut self, node: usize) {
        self.open.push(node);
        if self.open.len() > self.limits.max_depth {
            self.fail(format!(
                "elements are nested more than {} deep (max_depth)",
                self.limits.max_depth
            ));
        }
    }

    fn pop_until(&mut self, names: &[&str]) {
        while let Some(node) = self.open.pop() {
            if self.one_of(node, names) {
                break;
            }
        }
    }

    fn pop_until_node(&mut self, target: usize) {
        while let Some(node) = self.open.pop() {
            if node == target {
                break;
            }
        }
    }

    fn remove_from_open(&mut self, target: usize) {
        if let Some(at) = self.open.iter().rposition(|n| *n == target) {
            self.open.remove(at);
        }
    }

    fn in_scope_where(&self, scope: Scope, found: impl Fn(&Self, usize) -> bool) -> bool {
        for &node in self.open.iter().rev() {
            if found(self, node) {
                return true;
            }
            if is_boundary(scope, self.ns(node), self.name(node)) {
                return false;
            }
        }
        false
    }

    fn in_scope(&self, scope: Scope, name: &str) -> bool {
        self.in_scope_where(scope, |b, n| b.is(n, name))
    }

    fn generate_implied(&mut self, except: &str) {
        while let Some(&node) = self.open.last() {
            if self.one_of(
                node,
                &[
                    "dd", "dt", "li", "optgroup", "option", "p", "rb", "rp", "rt", "rtc",
                ],
            ) && self.name(node) != except
            {
                self.open.pop();
            } else {
                break;
            }
        }
    }

    fn generate_all_implied(&mut self) {
        while self.current_one_of(&[
            "caption", "colgroup", "dd", "dt", "li", "optgroup", "option", "p", "rb", "rp", "rt",
            "rtc", "tbody", "td", "tfoot", "th", "thead", "tr",
        ]) {
            self.open.pop();
        }
    }

    fn close_p(&mut self) {
        self.generate_implied("p");
        self.pop_until(&["p"]);
    }

    fn close_p_in_button_scope(&mut self) {
        if self.in_scope(Scope::Button, "p") {
            self.close_p();
        }
    }

    // ---- insertion ----

    fn place(&self, over: Option<usize>) -> Place {
        let target = over.unwrap_or_else(|| self.current());
        if self.foster && self.one_of(target, &["table", "tbody", "tfoot", "thead", "tr"]) {
            let template = self.open.iter().rposition(|n| self.is(*n, "template"));
            let table = self.open.iter().rposition(|n| self.is(*n, "table"));
            match (template, table) {
                (Some(t), table) if table.is_none_or(|table| t > table) => {
                    return Place {
                        parent: self.open[t],
                        before: None,
                    }
                }
                (_, None) => {
                    return Place {
                        parent: self.open.first().copied().unwrap_or(0),
                        before: None,
                    }
                }
                (_, Some(at)) => {
                    let table = self.open[at];
                    return match self.doc.nodes[table].parent {
                        Some(parent) => Place {
                            parent,
                            before: Some(table),
                        },
                        None => Place {
                            parent: self.open[at.saturating_sub(1)],
                            before: None,
                        },
                    };
                }
            }
        }
        Place {
            parent: target,
            before: None,
        }
    }

    fn create(&mut self, kind: Kind, ns: Namespace, name: &str, data: &str) -> usize {
        if self.doc.nodes.len() >= self.limits.max_nodes {
            self.fail(format!(
                "more than {} nodes (max_nodes)",
                self.limits.max_nodes
            ));
        }
        self.doc
            .create(kind, ns, name.to_owned(), data.to_owned(), Vec::new())
    }

    fn element(&mut self, ns: Namespace, tag: &Tag) -> usize {
        if tag.attrs.len() > self.limits.max_attributes {
            self.fail(format!(
                "an element has more than {} attributes (max_attributes)",
                self.limits.max_attributes
            ));
        }
        self.attribute_bytes = self.attribute_bytes.saturating_add(
            tag.attrs
                .iter()
                .map(|(name, value)| name.len() + value.len() + 48)
                .sum(),
        );
        let copied = self
            .tokens
            .length()
            .saturating_mul(4)
            .saturating_add(16 << 20);
        if self.attribute_bytes > copied {
            self.fail("reopened formatting elements copy too much (max_bytes)".to_owned());
            return self.create(Kind::Element, ns, &tag.name, "");
        }
        let node = self.create(Kind::Element, ns, &tag.name, "");
        self.doc.nodes[node].attrs = plain_attributes(tag);
        node
    }

    fn put(&mut self, place: Place, node: usize) {
        // A document takes no text, and the parser never gives it a second element.
        self.doc.insert_before(place.parent, node, place.before);
    }

    fn insert_element(&mut self, ns: Namespace, tag: &Tag) -> usize {
        let node = self.element(ns, tag);
        let place = self.place(None);
        self.put(place, node);
        self.push(node);
        node
    }

    fn insert(&mut self, tag: &Tag) -> usize {
        self.insert_element(Namespace::Html, tag)
    }

    fn insert_void(&mut self, tag: &Tag) {
        self.insert(tag);
        self.pop();
    }

    fn insert_text(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let place = self.place(None);
        if self.doc.nodes[place.parent].kind == Kind::Document {
            return;
        }
        let children = &self.doc.nodes[place.parent].children;
        let previous = match place.before {
            Some(before) => self
                .doc
                .index_of(place.parent, before)
                .and_then(|at| at.checked_sub(1))
                .map(|at| children[at]),
            None => children.last().copied(),
        };
        if let Some(previous) = previous {
            if self.doc.nodes[previous].kind == Kind::Text {
                self.doc.nodes[previous].data.push_str(text);
                return;
            }
        }
        let node = self.create(Kind::Text, Namespace::Html, "", text);
        self.put(place, node);
    }

    fn comment(&mut self, data: &str) {
        let node = self.create(Kind::Comment, Namespace::Html, "", data);
        let place = self.place(None);
        self.put(place, node);
    }

    fn comment_in(&mut self, parent: usize, data: &str) {
        let node = self.create(Kind::Comment, Namespace::Html, "", data);
        self.doc.append(parent, node);
    }

    fn raw_text(&mut self, tag: &Tag, state: State) {
        self.insert(tag);
        self.tokens.state = state;
        self.original = self.mode;
        self.mode = Mode::Text;
    }

    // ---- the list of active formatting elements ----

    fn push_formatting(&mut self, node: usize, tag: &Tag) {
        let mut same = 0;
        let mut earliest = None;
        for (at, entry) in self.formatting.iter().enumerate().rev() {
            let Format::Element(other, other_tag) = entry else {
                break;
            };
            if self.ns(*other) == self.ns(node)
                && other_tag.name == tag.name
                && other_tag.attrs.len() == tag.attrs.len()
                && tag
                    .attrs
                    .iter()
                    .all(|(name, value)| other_tag.attr(name) == Some(value))
            {
                same += 1;
                earliest = Some(at);
            }
        }
        if same >= 3 {
            if let Some(at) = earliest {
                self.formatting.remove(at);
            }
        }
        self.formatting.push(Format::Element(node, tag.clone()));
        if self.formatting.len() > self.limits.max_depth.saturating_mul(4) {
            self.fail("too many formatting elements are open (max_depth)".to_owned());
        }
    }

    fn formatting_index(&self, node: usize) -> Option<usize> {
        self.formatting
            .iter()
            .rposition(|f| matches!(f, Format::Element(n, _) if *n == node))
    }

    fn clear_to_marker(&mut self) {
        while let Some(entry) = self.formatting.pop() {
            if let Format::Marker = entry {
                break;
            }
        }
    }

    fn reconstruct(&mut self) {
        let open_or_marker = |b: &Self, f: &Format| match f {
            Format::Marker => true,
            Format::Element(node, _) => b.open.contains(node),
        };
        let Some(last) = self.formatting.last() else {
            return;
        };
        if open_or_marker(self, last) {
            return;
        }
        let mut at = self.formatting.len() - 1;
        while at > 0 && !open_or_marker(self, &self.formatting[at - 1]) {
            at -= 1;
        }
        while at < self.formatting.len() && !self.stopped {
            let Format::Element(_, tag) = self.formatting[at].clone() else {
                break;
            };
            let node = self.insert(&tag);
            self.formatting[at] = Format::Element(node, tag);
            at += 1;
        }
    }

    /// The adoption agency algorithm; `false` when the tag must be read as any other end tag.
    fn adoption(&mut self, subject: &str) -> bool {
        let current = self.current();
        if self.is(current, subject) && self.formatting_index(current).is_none() {
            self.pop();
            return true;
        }
        for _ in 0..8 {
            let mut found = None;
            for (at, entry) in self.formatting.iter().enumerate().rev() {
                match entry {
                    Format::Marker => break,
                    Format::Element(node, tag) if tag.name == subject => {
                        found = Some((at, *node, tag.clone()));
                        break;
                    }
                    _ => {}
                }
            }
            let Some((list_at, element, element_tag)) = found else {
                return false;
            };
            let Some(stack_at) = self.open.iter().rposition(|n| *n == element) else {
                self.formatting.remove(list_at);
                return true;
            };
            if !self.in_scope_where(Scope::Default, |_, n| n == element) {
                return true;
            }
            let furthest = self.open[stack_at + 1..]
                .iter()
                .position(|n| is_special(self.ns(*n), self.name(*n)))
                .map(|at| stack_at + 1 + at);
            let Some(furthest_at) = furthest else {
                self.open.truncate(stack_at);
                self.formatting.remove(list_at);
                return true;
            };
            let furthest = self.open[furthest_at];
            let ancestor = self.open[stack_at - 1];
            let mut bookmark = list_at;
            let mut node_at = furthest_at;
            let mut last = furthest;
            let mut inner = 0;
            loop {
                inner += 1;
                node_at -= 1;
                let node = self.open[node_at];
                if node == element {
                    break;
                }
                let mut index = self.formatting_index(node);
                if inner > 3 {
                    if let Some(at) = index {
                        self.formatting.remove(at);
                        if at < bookmark {
                            bookmark -= 1;
                        }
                        index = None;
                    }
                }
                let Some(index) = index else {
                    self.open.remove(node_at);
                    continue;
                };
                let Format::Element(_, tag) = self.formatting[index].clone() else {
                    break;
                };
                let copy = self.element(self.ns(node), &tag);
                self.formatting[index] = Format::Element(copy, tag);
                self.open[node_at] = copy;
                if last == furthest {
                    bookmark = index + 1;
                }
                self.doc.append(copy, last);
                last = copy;
            }
            let place = self.place(Some(ancestor));
            self.put(place, last);
            let copy = self.element(Namespace::Html, &element_tag);
            let children = std::mem::take(&mut self.doc.nodes[furthest].children);
            for &child in &children {
                self.doc.nodes[child].parent = Some(copy);
            }
            self.doc.nodes[copy].children = children;
            self.doc.append(furthest, copy);
            if let Some(at) = self.formatting_index(element) {
                self.formatting.remove(at);
                if at < bookmark {
                    bookmark -= 1;
                }
            }
            let bookmark = bookmark.min(self.formatting.len());
            self.formatting
                .insert(bookmark, Format::Element(copy, element_tag));
            self.remove_from_open(element);
            if let Some(at) = self.open.iter().rposition(|n| *n == furthest) {
                self.open.insert(at + 1, copy);
            }
            if self.stopped {
                break;
            }
        }
        true
    }

    fn reset_mode(&mut self) {
        for at in (0..self.open.len()).rev() {
            let last = at == 0;
            let node = match (last, self.context) {
                (true, Some(context)) => context,
                _ => self.open[at],
            };
            let name = if self.ns(node) == Namespace::Html {
                self.name(node)
            } else {
                ""
            };
            self.mode = match name {
                "td" | "th" if !last => Mode::InCell,
                "tr" => Mode::InRow,
                "tbody" | "thead" | "tfoot" => Mode::InTableBody,
                "caption" => Mode::InCaption,
                "colgroup" => Mode::InColumnGroup,
                "table" => Mode::InTable,
                "template" => *self.templates.last().unwrap_or(&Mode::InBody),
                "head" if !last => Mode::InHead,
                "body" => Mode::InBody,
                "frameset" => Mode::InFrameset,
                "html" => {
                    if self.head.is_none() {
                        Mode::BeforeHead
                    } else {
                        Mode::AfterHead
                    }
                }
                _ if last => Mode::InBody,
                _ => continue,
            };
            return;
        }
        self.mode = Mode::InBody;
    }

    // ---- dispatch ----

    fn is_mathml_text_point(&self, node: usize) -> bool {
        self.ns(node) == Namespace::MathMl
            && matches!(self.name(node), "mi" | "mo" | "mn" | "ms" | "mtext")
    }

    fn is_html_point(&self, node: usize) -> bool {
        match self.ns(node) {
            Namespace::Svg => matches!(self.name(node), "foreignObject" | "desc" | "title"),
            Namespace::MathMl => {
                self.name(node) == "annotation-xml"
                    && self.doc.nodes[node].attr("encoding").is_some_and(|e| {
                        e.eq_ignore_ascii_case("text/html")
                            || e.eq_ignore_ascii_case("application/xhtml+xml")
                    })
            }
            Namespace::Html => false,
        }
    }

    fn uses_html_rules(&self, token: &Token) -> bool {
        let Some(node) = self.adjusted_current() else {
            return true;
        };
        if self.ns(node) == Namespace::Html || matches!(token, Token::Eof) {
            return true;
        }
        if self.is_mathml_text_point(node) {
            match token {
                Token::Start(tag) if tag.name != "mglyph" && tag.name != "malignmark" => {
                    return true
                }
                Token::Chars(_) => return true,
                _ => {}
            }
        }
        if self.ns(node) == Namespace::MathMl
            && self.name(node) == "annotation-xml"
            && matches!(token, Token::Start(tag) if tag.name == "svg")
        {
            return true;
        }
        self.is_html_point(node) && matches!(token, Token::Start(_) | Token::Chars(_))
    }

    fn dispatch(&mut self, token: Token) {
        if self.uses_html_rules(&token) {
            self.process(token);
        } else {
            self.foreign(token);
        }
    }

    /// Processes `token` by the rules of the current insertion mode; a mode that hands the token on calls
    /// this again.
    fn process(&mut self, token: Token) {
        self.steps += 1;
        // Every hand-on moves toward `in body`; the bound stops a fault in the rules from looping.
        if self.stopped || self.steps > (self.limits.max_bytes as u64).saturating_mul(16) {
            self.stopped = true;
            return;
        }
        match self.mode {
            Mode::Initial => self.initial(token),
            Mode::BeforeHtml => self.before_html(token),
            Mode::BeforeHead => self.before_head(token),
            Mode::InHead => self.in_head(token),
            Mode::InHeadNoscript => self.in_head_noscript(token),
            Mode::AfterHead => self.after_head(token),
            Mode::InBody => self.in_body(token),
            Mode::Text => self.text(token),
            Mode::InTable => self.in_table(token),
            Mode::InTableText => self.in_table_text(token),
            Mode::InCaption => self.in_caption(token),
            Mode::InColumnGroup => self.in_column_group(token),
            Mode::InTableBody => self.in_table_body(token),
            Mode::InRow => self.in_row(token),
            Mode::InCell => self.in_cell(token),
            Mode::InTemplate => self.in_template(token),
            Mode::AfterBody => self.after_body(token),
            Mode::InFrameset => self.in_frameset(token),
            Mode::AfterFrameset => self.after_frameset(token),
            Mode::AfterAfterBody => self.after_after_body(token),
            Mode::AfterAfterFrameset => self.after_after_frameset(token),
        }
    }

    /// Splits off the leading white space of a run of characters.
    fn leading_space(text: &str) -> (&str, &str) {
        let at = text.find(|c: char| !is_space_char(c)).unwrap_or(text.len());
        text.split_at(at)
    }

    // ---- insertion modes ----

    fn initial(&mut self, token: Token) {
        match token {
            Token::Chars(text) => {
                let (_, rest) = Self::leading_space(&text);
                if !rest.is_empty() {
                    let rest = rest.to_owned();
                    self.no_doctype(Token::Chars(rest));
                }
            }
            Token::Comment(data) => self.comment_in(0, &data),
            Token::Doctype {
                name,
                public,
                system,
                force_quirks,
            } => {
                let node = self.create(
                    Kind::Doctype,
                    Namespace::Html,
                    name.as_deref().unwrap_or(""),
                    &format!(
                        "{}\t{}",
                        public.as_deref().unwrap_or(""),
                        system.as_deref().unwrap_or("")
                    ),
                );
                self.doc.append(0, node);
                self.doc.quirks = foreign::quirks_mode(
                    name.as_deref(),
                    public.as_deref(),
                    system.as_deref(),
                    force_quirks,
                );
                self.mode = Mode::BeforeHtml;
            }
            other => self.no_doctype(other),
        }
    }

    fn no_doctype(&mut self, token: Token) {
        self.doc.quirks = "quirks";
        self.mode = Mode::BeforeHtml;
        self.process(token);
    }

    fn root_element(&mut self, tag: &Tag) {
        let node = self.element(Namespace::Html, tag);
        self.doc.append(0, node);
        self.push(node);
        self.mode = Mode::BeforeHead;
    }

    fn before_html(&mut self, token: Token) {
        match token {
            Token::Doctype { .. } => {}
            Token::Comment(data) => self.comment_in(0, &data),
            Token::Chars(text) => {
                let (_, rest) = Self::leading_space(&text);
                if !rest.is_empty() {
                    let rest = rest.to_owned();
                    self.root_element(&start("html"));
                    self.process(Token::Chars(rest));
                }
            }
            Token::Start(tag) if tag.name == "html" => self.root_element(&tag),
            Token::End(tag) if !matches!(tag.name.as_str(), "head" | "body" | "html" | "br") => {}
            other => {
                self.root_element(&start("html"));
                self.process(other);
            }
        }
    }

    fn head_element(&mut self, tag: &Tag) {
        self.head = Some(self.insert(tag));
        self.mode = Mode::InHead;
    }

    fn before_head(&mut self, token: Token) {
        match token {
            Token::Chars(text) => {
                let (_, rest) = Self::leading_space(&text);
                if !rest.is_empty() {
                    let rest = rest.to_owned();
                    self.head_element(&start("head"));
                    self.process(Token::Chars(rest));
                }
            }
            Token::Comment(data) => self.comment(&data),
            Token::Doctype { .. } => {}
            Token::Start(tag) if tag.name == "html" => self.in_body(Token::Start(tag)),
            Token::Start(tag) if tag.name == "head" => self.head_element(&tag),
            Token::End(tag) if !matches!(tag.name.as_str(), "head" | "body" | "html" | "br") => {}
            other => {
                self.head_element(&start("head"));
                self.process(other);
            }
        }
    }

    fn in_head(&mut self, token: Token) {
        match token {
            Token::Chars(text) => {
                let (space, rest) = Self::leading_space(&text);
                self.insert_text(space);
                if !rest.is_empty() {
                    let rest = rest.to_owned();
                    self.leave_head(Token::Chars(rest));
                }
            }
            Token::Comment(data) => self.comment(&data),
            Token::Doctype { .. } => {}
            Token::Start(tag) => match tag.name.as_str() {
                "html" => self.in_body(Token::Start(tag)),
                "base" | "basefont" | "bgsound" | "link" | "meta" => self.insert_void(&tag),
                "title" => self.raw_text(&tag, State::Rcdata),
                "noscript" if self.scripting => self.raw_text(&tag, State::Rawtext),
                "noframes" | "style" => self.raw_text(&tag, State::Rawtext),
                "noscript" => {
                    self.insert(&tag);
                    self.mode = Mode::InHeadNoscript;
                }
                "script" => self.raw_text(&tag, State::ScriptData),
                "template" => {
                    self.insert(&tag);
                    self.formatting.push(Format::Marker);
                    self.frameset_ok = false;
                    self.mode = Mode::InTemplate;
                    self.templates.push(Mode::InTemplate);
                }
                "head" => {}
                _ => self.leave_head(Token::Start(tag)),
            },
            Token::End(tag) => match tag.name.as_str() {
                "head" => {
                    self.pop();
                    self.mode = Mode::AfterHead;
                }
                "body" | "html" | "br" => self.leave_head(Token::End(tag)),
                "template" if self.has_template() => {
                    self.generate_all_implied();
                    self.pop_until(&["template"]);
                    self.clear_to_marker();
                    self.templates.pop();
                    self.reset_mode();
                }
                _ => {}
            },
            other => self.leave_head(other),
        }
    }

    fn leave_head(&mut self, token: Token) {
        self.pop();
        self.mode = Mode::AfterHead;
        self.process(token);
    }

    fn in_head_noscript(&mut self, token: Token) {
        let leave = |b: &mut Self, token: Token| {
            b.pop();
            b.mode = Mode::InHead;
            b.process(token);
        };
        match token {
            Token::Doctype { .. } => {}
            Token::Start(tag) if tag.name == "html" => self.in_body(Token::Start(tag)),
            Token::End(tag) if tag.name == "noscript" => {
                self.pop();
                self.mode = Mode::InHead;
            }
            Token::Chars(text) => {
                let (space, rest) = Self::leading_space(&text);
                self.insert_text(space);
                if !rest.is_empty() {
                    let rest = rest.to_owned();
                    leave(self, Token::Chars(rest));
                }
            }
            Token::Comment(data) => self.comment(&data),
            Token::Start(tag)
                if matches!(
                    tag.name.as_str(),
                    "basefont" | "bgsound" | "link" | "meta" | "noframes" | "style"
                ) =>
            {
                self.in_head(Token::Start(tag))
            }
            Token::Start(tag) if tag.name == "head" || tag.name == "noscript" => {}
            Token::End(tag) if tag.name != "br" => {}
            other => leave(self, other),
        }
    }

    fn after_head(&mut self, token: Token) {
        match token {
            Token::Chars(text) => {
                let (space, rest) = Self::leading_space(&text);
                self.insert_text(space);
                if !rest.is_empty() {
                    let rest = rest.to_owned();
                    self.implied_body(Token::Chars(rest));
                }
            }
            Token::Comment(data) => self.comment(&data),
            Token::Doctype { .. } => {}
            Token::Start(tag) => match tag.name.as_str() {
                "html" => self.in_body(Token::Start(tag)),
                "body" => {
                    self.insert(&tag);
                    self.frameset_ok = false;
                    self.mode = Mode::InBody;
                }
                "frameset" => {
                    self.insert(&tag);
                    self.mode = Mode::InFrameset;
                }
                "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script"
                | "style" | "template" | "title" => {
                    if let Some(head) = self.head {
                        self.push(head);
                        self.in_head(Token::Start(tag));
                        self.remove_from_open(head);
                    }
                }
                "head" => {}
                _ => self.implied_body(Token::Start(tag)),
            },
            Token::End(tag) => match tag.name.as_str() {
                "template" => self.in_head(Token::End(tag)),
                "body" | "html" | "br" => self.implied_body(Token::End(tag)),
                _ => {}
            },
            other => self.implied_body(other),
        }
    }

    fn implied_body(&mut self, token: Token) {
        self.insert(&start("body"));
        self.mode = Mode::InBody;
        self.process(token);
    }

    fn merge_attributes(&mut self, node: usize, tag: &Tag) {
        for (name, value) in &tag.attrs {
            if self.doc.nodes[node].attr(name).is_none() {
                if self.doc.nodes[node].attrs.len() >= self.limits.max_attributes {
                    self.fail(format!(
                        "an element has more than {} attributes (max_attributes)",
                        self.limits.max_attributes
                    ));
                    return;
                }
                self.doc.nodes[node].attrs.push(Attribute {
                    name: name.clone(),
                    value: value.clone(),
                });
            }
        }
    }

    fn body_chars(&mut self, text: &str) {
        let text = if text.contains('\0') {
            std::borrow::Cow::Owned(text.replace('\0', ""))
        } else {
            std::borrow::Cow::Borrowed(text)
        };
        if text.is_empty() {
            return;
        }
        self.reconstruct();
        self.insert_text(&text);
        if !all_space(&text) {
            self.frameset_ok = false;
        }
    }

    fn in_body(&mut self, token: Token) {
        match token {
            Token::Chars(text) => self.body_chars(&text),
            Token::Comment(data) => self.comment(&data),
            Token::Doctype { .. } => {}
            Token::Start(tag) => self.body_start(tag),
            Token::End(tag) => self.body_end(tag),
            Token::Eof => {
                if !self.templates.is_empty() {
                    self.in_template(Token::Eof);
                } else {
                    self.stopped = true;
                }
            }
        }
    }

    fn body_start(&mut self, mut tag: Tag) {
        let name = tag.name.clone();
        match name.as_str() {
            "html" => {
                if !self.has_template() {
                    if let Some(&root) = self.open.first() {
                        self.merge_attributes(root, &tag);
                    }
                }
            }
            "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script" | "style"
            | "template" | "title" => self.in_head(Token::Start(tag)),
            "body" => {
                if self.open.len() > 1 && self.is(self.open[1], "body") && !self.has_template() {
                    self.frameset_ok = false;
                    let body = self.open[1];
                    self.merge_attributes(body, &tag);
                }
            }
            "frameset" => {
                if self.open.len() > 1 && self.is(self.open[1], "body") && self.frameset_ok {
                    let body = self.open[1];
                    self.doc.detach(body);
                    self.open.truncate(1);
                    self.insert(&tag);
                    self.mode = Mode::InFrameset;
                }
            }
            "address" | "article" | "aside" | "blockquote" | "center" | "details" | "dialog"
            | "dir" | "div" | "dl" | "fieldset" | "figcaption" | "figure" | "footer" | "header"
            | "hgroup" | "main" | "menu" | "nav" | "ol" | "p" | "search" | "section"
            | "summary" | "ul" => {
                self.close_p_in_button_scope();
                self.insert(&tag);
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                self.close_p_in_button_scope();
                if self.current_one_of(&["h1", "h2", "h3", "h4", "h5", "h6"]) {
                    self.pop();
                }
                self.insert(&tag);
            }
            "pre" | "listing" => {
                self.close_p_in_button_scope();
                self.insert(&tag);
                self.skip_newline = true;
                self.frameset_ok = false;
            }
            "form" => {
                if self.form.is_some() && !self.has_template() {
                    return;
                }
                self.close_p_in_button_scope();
                let node = self.insert(&tag);
                if !self.has_template() {
                    self.form = Some(node);
                }
            }
            "li" | "dd" | "dt" => {
                self.frameset_ok = false;
                let wanted: &[&str] = if name == "li" { &["li"] } else { &["dd", "dt"] };
                for at in (0..self.open.len()).rev() {
                    let node = self.open[at];
                    if self.one_of(node, wanted) {
                        let found = self.name(node).to_owned();
                        self.generate_implied(&found);
                        self.pop_until(&[found.as_str()]);
                        break;
                    }
                    if is_special(self.ns(node), self.name(node))
                        && !self.one_of(node, &["address", "div", "p"])
                    {
                        break;
                    }
                }
                self.close_p_in_button_scope();
                self.insert(&tag);
            }
            "plaintext" => {
                self.close_p_in_button_scope();
                self.insert(&tag);
                self.tokens.state = State::Plaintext;
            }
            "button" => {
                if self.in_scope(Scope::Default, "button") {
                    self.generate_implied("");
                    self.pop_until(&["button"]);
                }
                self.reconstruct();
                self.insert(&tag);
                self.frameset_ok = false;
            }
            "a" => {
                let open_a = self
                    .formatting
                    .iter()
                    .rev()
                    .take_while(|f| !matches!(f, Format::Marker))
                    .find_map(|f| match f {
                        Format::Element(node, t) if t.name == "a" => Some(*node),
                        _ => None,
                    });
                if let Some(node) = open_a {
                    if !self.adoption("a") {
                        self.any_other_end("a");
                    }
                    if let Some(at) = self.formatting_index(node) {
                        self.formatting.remove(at);
                    }
                    self.remove_from_open(node);
                }
                self.reconstruct();
                let node = self.insert(&tag);
                self.push_formatting(node, &tag);
            }
            "b" | "big" | "code" | "em" | "font" | "i" | "s" | "small" | "strike" | "strong"
            | "tt" | "u" => {
                self.reconstruct();
                let node = self.insert(&tag);
                self.push_formatting(node, &tag);
            }
            "nobr" => {
                self.reconstruct();
                if self.in_scope(Scope::Default, "nobr") {
                    if !self.adoption("nobr") {
                        self.any_other_end("nobr");
                    }
                    self.reconstruct();
                }
                let node = self.insert(&tag);
                self.push_formatting(node, &tag);
            }
            "applet" | "marquee" | "object" => {
                self.reconstruct();
                self.insert(&tag);
                self.formatting.push(Format::Marker);
                self.frameset_ok = false;
            }
            "table" => {
                if self.doc.quirks != "quirks" {
                    self.close_p_in_button_scope();
                }
                self.insert(&tag);
                self.frameset_ok = false;
                self.mode = Mode::InTable;
            }
            "area" | "br" | "embed" | "img" | "keygen" | "wbr" => {
                self.reconstruct();
                self.insert_void(&tag);
                self.frameset_ok = false;
            }
            "input" => {
                if self.context.is_some_and(|c| self.is(c, "select")) {
                    return;
                }
                if self.in_scope(Scope::Default, "select") {
                    self.pop_until(&["select"]);
                }
                self.reconstruct();
                let hidden = tag
                    .attr("type")
                    .is_some_and(|t| t.eq_ignore_ascii_case("hidden"));
                self.insert_void(&tag);
                if !hidden {
                    self.frameset_ok = false;
                }
            }
            "param" | "source" | "track" => self.insert_void(&tag),
            "hr" => {
                self.close_p_in_button_scope();
                if self.in_scope(Scope::Default, "select") {
                    self.generate_implied("");
                }
                self.insert_void(&tag);
                self.frameset_ok = false;
            }
            "image" => {
                tag.name = "img".to_owned();
                self.body_start(tag);
            }
            "textarea" => {
                self.insert(&tag);
                self.skip_newline = true;
                self.tokens.state = State::Rcdata;
                self.original = self.mode;
                self.frameset_ok = false;
                self.mode = Mode::Text;
            }
            "xmp" => {
                self.close_p_in_button_scope();
                self.reconstruct();
                self.frameset_ok = false;
                self.raw_text(&tag, State::Rawtext);
            }
            "iframe" => {
                self.frameset_ok = false;
                self.raw_text(&tag, State::Rawtext);
            }
            "noembed" => self.raw_text(&tag, State::Rawtext),
            "noscript" if self.scripting => self.raw_text(&tag, State::Rawtext),
            "select" => {
                if self.context.is_some_and(|c| self.is(c, "select")) {
                    return;
                }
                if self.in_scope(Scope::Default, "select") {
                    self.pop_until(&["select"]);
                    return;
                }
                self.reconstruct();
                self.insert(&tag);
                self.frameset_ok = false;
            }
            "option" => {
                if self.in_scope(Scope::Default, "select") {
                    self.generate_implied("optgroup");
                } else if self.current_is("option") {
                    self.pop();
                }
                self.reconstruct();
                self.insert(&tag);
            }
            "optgroup" => {
                if self.in_scope(Scope::Default, "select") {
                    self.generate_implied("");
                } else if self.current_is("option") {
                    self.pop();
                }
                self.reconstruct();
                self.insert(&tag);
            }
            "rb" | "rtc" => {
                if self.in_scope(Scope::Default, "ruby") {
                    self.generate_implied("");
                }
                self.insert(&tag);
            }
            "rp" | "rt" => {
                if self.in_scope(Scope::Default, "ruby") {
                    self.generate_implied("rtc");
                }
                self.insert(&tag);
            }
            "math" | "svg" => {
                self.reconstruct();
                let ns = if name == "svg" {
                    Namespace::Svg
                } else {
                    Namespace::MathMl
                };
                self.foreign_element(ns, tag);
            }
            "caption" | "col" | "colgroup" | "frame" | "head" | "tbody" | "td" | "tfoot" | "th"
            | "thead" | "tr" => {}
            _ => {
                self.reconstruct();
                self.insert(&tag);
            }
        }
    }

    fn any_other_end(&mut self, name: &str) {
        for at in (0..self.open.len()).rev() {
            let node = self.open[at];
            if self.is(node, name) {
                self.generate_implied(name);
                self.pop_until_node(node);
                return;
            }
            if is_special(self.ns(node), self.name(node)) {
                return;
            }
        }
    }

    fn body_end(&mut self, tag: Tag) {
        let name = tag.name.as_str();
        match name {
            "template" => self.in_head(Token::End(tag)),
            "body" => {
                if self.in_scope(Scope::Default, "body") {
                    self.mode = Mode::AfterBody;
                }
            }
            "html" => {
                if self.in_scope(Scope::Default, "body") {
                    self.mode = Mode::AfterBody;
                    self.process(Token::End(tag));
                }
            }
            "address" | "article" | "aside" | "blockquote" | "button" | "center" | "details"
            | "dialog" | "dir" | "div" | "dl" | "fieldset" | "figcaption" | "figure" | "footer"
            | "header" | "hgroup" | "listing" | "main" | "menu" | "nav" | "ol" | "pre"
            | "search" | "section" | "select" | "summary" | "ul" => {
                if self.in_scope(Scope::Default, name) {
                    self.generate_implied("");
                    self.pop_until(&[name]);
                }
            }
            "form" => {
                if !self.has_template() {
                    let form = self.form.take();
                    let Some(form) = form else { return };
                    if !self.in_scope_where(Scope::Default, |_, n| n == form) {
                        return;
                    }
                    self.generate_implied("");
                    self.remove_from_open(form);
                } else if self.in_scope(Scope::Default, "form") {
                    self.generate_implied("");
                    self.pop_until(&["form"]);
                }
            }
            "p" => {
                if !self.in_scope(Scope::Button, "p") {
                    self.insert(&start("p"));
                }
                self.close_p();
            }
            "li" => {
                if self.in_scope(Scope::ListItem, "li") {
                    self.generate_implied("li");
                    self.pop_until(&["li"]);
                }
            }
            "dd" | "dt" => {
                if self.in_scope(Scope::Default, name) {
                    self.generate_implied(name);
                    self.pop_until(&[name]);
                }
            }
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                if self.in_scope_where(Scope::Default, |b, n| {
                    b.ns(n) == Namespace::Html && is_heading(b.name(n))
                }) {
                    self.generate_implied("");
                    self.pop_until(&["h1", "h2", "h3", "h4", "h5", "h6"]);
                }
            }
            "a" | "b" | "big" | "code" | "em" | "font" | "i" | "nobr" | "s" | "small"
            | "strike" | "strong" | "tt" | "u" => {
                if !self.adoption(name) {
                    self.any_other_end(name);
                }
            }
            "applet" | "marquee" | "object" => {
                if self.in_scope(Scope::Default, name) {
                    self.generate_implied("");
                    self.pop_until(&[name]);
                    self.clear_to_marker();
                }
            }
            "br" => self.body_start(start("br")),
            _ => self.any_other_end(name),
        }
    }

    fn text(&mut self, token: Token) {
        match token {
            Token::Chars(text) => self.insert_text(&text),
            Token::Eof => {
                self.pop();
                self.mode = self.original;
                self.process(Token::Eof);
            }
            Token::End(_) => {
                self.pop();
                self.mode = self.original;
            }
            _ => {}
        }
    }

    fn clear_to(&mut self, names: &[&str]) {
        while !self.open.is_empty() && !self.current_one_of(names) {
            self.open.pop();
        }
    }

    fn in_table(&mut self, token: Token) {
        match token {
            Token::Chars(text)
                if self.current_one_of(&["table", "tbody", "template", "tfoot", "thead", "tr"]) =>
            {
                self.table_text.clear();
                self.original = self.mode;
                self.mode = Mode::InTableText;
                self.process(Token::Chars(text));
            }
            Token::Comment(data) => self.comment(&data),
            Token::Doctype { .. } => {}
            Token::Start(tag) => match tag.name.as_str() {
                "caption" => {
                    self.clear_to(&["table", "template", "html"]);
                    self.formatting.push(Format::Marker);
                    self.insert(&tag);
                    self.mode = Mode::InCaption;
                }
                "colgroup" => {
                    self.clear_to(&["table", "template", "html"]);
                    self.insert(&tag);
                    self.mode = Mode::InColumnGroup;
                }
                "col" => {
                    self.clear_to(&["table", "template", "html"]);
                    self.insert(&start("colgroup"));
                    self.mode = Mode::InColumnGroup;
                    self.process(Token::Start(tag));
                }
                "tbody" | "tfoot" | "thead" => {
                    self.clear_to(&["table", "template", "html"]);
                    self.insert(&tag);
                    self.mode = Mode::InTableBody;
                }
                "td" | "th" | "tr" => {
                    self.clear_to(&["table", "template", "html"]);
                    self.insert(&start("tbody"));
                    self.mode = Mode::InTableBody;
                    self.process(Token::Start(tag));
                }
                "table" => {
                    if self.in_scope(Scope::Table, "table") {
                        self.pop_until(&["table"]);
                        self.reset_mode();
                        self.process(Token::Start(tag));
                    }
                }
                "style" | "script" | "template" => self.in_head(Token::Start(tag)),
                "input"
                    if tag
                        .attr("type")
                        .is_some_and(|t| t.eq_ignore_ascii_case("hidden")) =>
                {
                    self.insert_void(&tag)
                }
                "form" => {
                    if !self.has_template() && self.form.is_none() {
                        self.form = Some(self.insert(&tag));
                        self.pop();
                    }
                }
                _ => self.foster_body(Token::Start(tag)),
            },
            Token::End(tag) => match tag.name.as_str() {
                "table" => {
                    if self.in_scope(Scope::Table, "table") {
                        self.pop_until(&["table"]);
                        self.reset_mode();
                    }
                }
                "body" | "caption" | "col" | "colgroup" | "html" | "tbody" | "td" | "tfoot"
                | "th" | "thead" | "tr" => {}
                "template" => self.in_head(Token::End(tag)),
                _ => self.foster_body(Token::End(tag)),
            },
            Token::Eof => self.in_body(Token::Eof),
            other => self.foster_body(other),
        }
    }

    fn foster_body(&mut self, token: Token) {
        self.foster = true;
        self.in_body(token);
        self.foster = false;
    }

    fn in_table_text(&mut self, token: Token) {
        match token {
            Token::Chars(text) => {
                self.table_text.extend(text.chars().filter(|c| *c != '\0'));
            }
            other => {
                let text = std::mem::take(&mut self.table_text);
                if all_space(&text) {
                    self.insert_text(&text);
                } else {
                    self.foster_body(Token::Chars(text));
                }
                self.mode = self.original;
                self.process(other);
            }
        }
    }

    fn close_caption(&mut self) -> bool {
        if !self.in_scope(Scope::Table, "caption") {
            return false;
        }
        self.generate_implied("");
        self.pop_until(&["caption"]);
        self.clear_to_marker();
        self.mode = Mode::InTable;
        true
    }

    fn in_caption(&mut self, token: Token) {
        match token {
            Token::End(tag) if tag.name == "caption" => {
                self.close_caption();
            }
            Token::Start(tag)
                if matches!(
                    tag.name.as_str(),
                    "caption"
                        | "col"
                        | "colgroup"
                        | "tbody"
                        | "td"
                        | "tfoot"
                        | "th"
                        | "thead"
                        | "tr"
                ) =>
            {
                if self.close_caption() {
                    self.process(Token::Start(tag));
                }
            }
            Token::End(tag) if tag.name == "table" => {
                if self.close_caption() {
                    self.process(Token::End(tag));
                }
            }
            Token::End(tag)
                if matches!(
                    tag.name.as_str(),
                    "body"
                        | "col"
                        | "colgroup"
                        | "html"
                        | "tbody"
                        | "td"
                        | "tfoot"
                        | "th"
                        | "thead"
                        | "tr"
                ) => {}
            other => self.in_body(other),
        }
    }

    fn in_column_group(&mut self, token: Token) {
        let leave = |b: &mut Self, token: Token| {
            if b.current_is("colgroup") {
                b.pop();
                b.mode = Mode::InTable;
                b.process(token);
            }
        };
        match token {
            Token::Chars(text) => {
                let (space, rest) = Self::leading_space(&text);
                self.insert_text(space);
                if !rest.is_empty() {
                    let rest = rest.to_owned();
                    if self.current_is("colgroup") {
                        leave(self, Token::Chars(rest));
                    } else {
                        // In a template, what is not white space is dropped one character at a time.
                        let kept: String = rest.chars().filter(|c| is_space_char(*c)).collect();
                        self.insert_text(&kept);
                    }
                }
            }
            Token::Comment(data) => self.comment(&data),
            Token::Doctype { .. } => {}
            Token::Start(tag) if tag.name == "html" => self.in_body(Token::Start(tag)),
            Token::Start(tag) if tag.name == "col" => self.insert_void(&tag),
            Token::End(tag) if tag.name == "colgroup" => {
                if self.current_is("colgroup") {
                    self.pop();
                    self.mode = Mode::InTable;
                }
            }
            Token::End(tag) if tag.name == "col" => {}
            Token::Start(tag) if tag.name == "template" => self.in_head(Token::Start(tag)),
            Token::End(tag) if tag.name == "template" => self.in_head(Token::End(tag)),
            Token::Eof => self.in_body(Token::Eof),
            other => leave(self, other),
        }
    }

    fn clear_to_table_body(&mut self) {
        self.clear_to(&["tbody", "tfoot", "thead", "template", "html"]);
    }

    fn in_table_body(&mut self, token: Token) {
        let has_section = |b: &Self| {
            b.in_scope(Scope::Table, "tbody")
                || b.in_scope(Scope::Table, "thead")
                || b.in_scope(Scope::Table, "tfoot")
        };
        match token {
            Token::Start(tag) if tag.name == "tr" => {
                self.clear_to_table_body();
                self.insert(&tag);
                self.mode = Mode::InRow;
            }
            Token::Start(tag) if tag.name == "th" || tag.name == "td" => {
                self.clear_to_table_body();
                self.insert(&start("tr"));
                self.mode = Mode::InRow;
                self.process(Token::Start(tag));
            }
            Token::End(tag) if matches!(tag.name.as_str(), "tbody" | "tfoot" | "thead") => {
                if self.in_scope(Scope::Table, &tag.name) {
                    self.clear_to_table_body();
                    self.pop();
                    self.mode = Mode::InTable;
                }
            }
            Token::Start(tag)
                if matches!(
                    tag.name.as_str(),
                    "caption" | "col" | "colgroup" | "tbody" | "tfoot" | "thead"
                ) =>
            {
                if has_section(self) {
                    self.clear_to_table_body();
                    self.pop();
                    self.mode = Mode::InTable;
                    self.process(Token::Start(tag));
                }
            }
            Token::End(tag) if tag.name == "table" => {
                if has_section(self) {
                    self.clear_to_table_body();
                    self.pop();
                    self.mode = Mode::InTable;
                    self.process(Token::End(tag));
                }
            }
            Token::End(tag)
                if matches!(
                    tag.name.as_str(),
                    "body" | "caption" | "col" | "colgroup" | "html" | "td" | "th" | "tr"
                ) => {}
            other => self.in_table(other),
        }
    }

    fn close_row(&mut self) -> bool {
        if !self.in_scope(Scope::Table, "tr") {
            return false;
        }
        self.clear_to(&["tr", "template", "html"]);
        self.pop();
        self.mode = Mode::InTableBody;
        true
    }

    fn in_row(&mut self, token: Token) {
        match token {
            Token::Start(tag) if tag.name == "th" || tag.name == "td" => {
                self.clear_to(&["tr", "template", "html"]);
                self.insert(&tag);
                self.mode = Mode::InCell;
                self.formatting.push(Format::Marker);
            }
            Token::End(tag) if tag.name == "tr" => {
                self.close_row();
            }
            Token::Start(tag)
                if matches!(
                    tag.name.as_str(),
                    "caption" | "col" | "colgroup" | "tbody" | "tfoot" | "thead" | "tr"
                ) =>
            {
                if self.close_row() {
                    self.process(Token::Start(tag));
                }
            }
            Token::End(tag) if tag.name == "table" => {
                if self.close_row() {
                    self.process(Token::End(tag));
                }
            }
            Token::End(tag) if matches!(tag.name.as_str(), "tbody" | "tfoot" | "thead") => {
                if self.in_scope(Scope::Table, &tag.name) && self.close_row() {
                    self.process(Token::End(tag));
                }
            }
            Token::End(tag)
                if matches!(
                    tag.name.as_str(),
                    "body" | "caption" | "col" | "colgroup" | "html" | "td" | "th"
                ) => {}
            other => self.in_table(other),
        }
    }

    fn close_cell(&mut self) {
        self.generate_implied("");
        self.pop_until(&["td", "th"]);
        self.clear_to_marker();
        self.mode = Mode::InRow;
    }

    fn in_cell(&mut self, token: Token) {
        match token {
            Token::End(tag) if tag.name == "td" || tag.name == "th" => {
                if self.in_scope(Scope::Table, &tag.name) {
                    self.generate_implied("");
                    self.pop_until(&[tag.name.as_str()]);
                    self.clear_to_marker();
                    self.mode = Mode::InRow;
                }
            }
            Token::Start(tag)
                if matches!(
                    tag.name.as_str(),
                    "caption"
                        | "col"
                        | "colgroup"
                        | "tbody"
                        | "td"
                        | "tfoot"
                        | "th"
                        | "thead"
                        | "tr"
                ) =>
            {
                if self.in_scope(Scope::Table, "td") || self.in_scope(Scope::Table, "th") {
                    self.close_cell();
                    self.process(Token::Start(tag));
                }
            }
            Token::End(tag)
                if matches!(
                    tag.name.as_str(),
                    "body" | "caption" | "col" | "colgroup" | "html"
                ) => {}
            Token::End(tag)
                if matches!(
                    tag.name.as_str(),
                    "table" | "tbody" | "tfoot" | "thead" | "tr"
                ) =>
            {
                if self.in_scope(Scope::Table, &tag.name) {
                    self.close_cell();
                    self.process(Token::End(tag));
                }
            }
            other => self.in_body(other),
        }
    }

    fn template_mode(&mut self, mode: Mode, token: Token) {
        self.templates.pop();
        self.templates.push(mode);
        self.mode = mode;
        self.process(token);
    }

    fn in_template(&mut self, token: Token) {
        match token {
            Token::Chars(_) | Token::Comment(_) | Token::Doctype { .. } => self.in_body(token),
            Token::Start(tag) => match tag.name.as_str() {
                "base" | "basefont" | "bgsound" | "link" | "meta" | "noframes" | "script"
                | "style" | "template" | "title" => self.in_head(Token::Start(tag)),
                "caption" | "colgroup" | "tbody" | "tfoot" | "thead" => {
                    self.template_mode(Mode::InTable, Token::Start(tag))
                }
                "col" => self.template_mode(Mode::InColumnGroup, Token::Start(tag)),
                "tr" => self.template_mode(Mode::InTableBody, Token::Start(tag)),
                "td" | "th" => self.template_mode(Mode::InRow, Token::Start(tag)),
                _ => self.template_mode(Mode::InBody, Token::Start(tag)),
            },
            Token::End(tag) if tag.name == "template" => self.in_head(Token::End(tag)),
            Token::End(_) => {}
            Token::Eof => {
                if !self.has_template() {
                    self.stopped = true;
                    return;
                }
                self.pop_until(&["template"]);
                self.clear_to_marker();
                self.templates.pop();
                self.reset_mode();
                self.process(Token::Eof);
            }
        }
    }

    fn after_body(&mut self, token: Token) {
        match token {
            Token::Chars(text) if all_space(&text) => self.body_chars(&text),
            Token::Comment(data) => {
                if let Some(&root) = self.open.first() {
                    self.comment_in(root, &data);
                }
            }
            Token::Doctype { .. } => {}
            Token::Start(tag) if tag.name == "html" => self.in_body(Token::Start(tag)),
            Token::End(tag) if tag.name == "html" => {
                if self.context.is_none() {
                    self.mode = Mode::AfterAfterBody;
                }
            }
            Token::Eof => self.stopped = true,
            Token::Chars(text) => {
                let (space, rest) = Self::leading_space(&text);
                self.body_chars(space);
                let rest = rest.to_owned();
                self.mode = Mode::InBody;
                self.process(Token::Chars(rest));
            }
            other => {
                self.mode = Mode::InBody;
                self.process(other);
            }
        }
    }

    /// Keeps only the white space of a run, for the frameset modes.
    fn spaces(text: &str) -> String {
        text.chars().filter(|c| is_space_char(*c)).collect()
    }

    fn in_frameset(&mut self, token: Token) {
        match token {
            Token::Chars(text) => {
                let kept = Self::spaces(&text);
                self.insert_text(&kept);
            }
            Token::Comment(data) => self.comment(&data),
            Token::Start(tag) => match tag.name.as_str() {
                "html" => self.in_body(Token::Start(tag)),
                "frameset" => {
                    self.insert(&tag);
                }
                "frame" => self.insert_void(&tag),
                "noframes" => self.in_head(Token::Start(tag)),
                _ => {}
            },
            Token::End(tag) if tag.name == "frameset" => {
                if self.open.len() > 1 {
                    self.pop();
                    if self.context.is_none() && !self.current_is("frameset") {
                        self.mode = Mode::AfterFrameset;
                    }
                }
            }
            Token::Eof => self.stopped = true,
            _ => {}
        }
    }

    fn after_frameset(&mut self, token: Token) {
        match token {
            Token::Chars(text) => {
                let kept = Self::spaces(&text);
                self.insert_text(&kept);
            }
            Token::Comment(data) => self.comment(&data),
            Token::Start(tag) if tag.name == "html" => self.in_body(Token::Start(tag)),
            Token::Start(tag) if tag.name == "noframes" => self.in_head(Token::Start(tag)),
            Token::End(tag) if tag.name == "html" => self.mode = Mode::AfterAfterFrameset,
            Token::Eof => self.stopped = true,
            _ => {}
        }
    }

    fn after_after_body(&mut self, token: Token) {
        match token {
            Token::Comment(data) => self.comment_in(0, &data),
            Token::Doctype { .. } => self.in_body(token),
            Token::Chars(text) if all_space(&text) => self.body_chars(&text),
            Token::Start(tag) if tag.name == "html" => self.in_body(Token::Start(tag)),
            Token::Eof => self.stopped = true,
            Token::Chars(text) => {
                let (space, rest) = Self::leading_space(&text);
                self.body_chars(space);
                let rest = rest.to_owned();
                self.mode = Mode::InBody;
                self.process(Token::Chars(rest));
            }
            other => {
                self.mode = Mode::InBody;
                self.process(other);
            }
        }
    }

    fn after_after_frameset(&mut self, token: Token) {
        match token {
            Token::Comment(data) => self.comment_in(0, &data),
            Token::Chars(text) => {
                let kept = Self::spaces(&text);
                if !kept.is_empty() {
                    self.body_chars(&kept);
                }
            }
            Token::Start(tag) if tag.name == "html" => self.in_body(Token::Start(tag)),
            Token::Start(tag) if tag.name == "noframes" => self.in_head(Token::Start(tag)),
            Token::Eof => self.stopped = true,
            _ => {}
        }
    }

    // ---- foreign content ----

    fn foreign_element(&mut self, ns: Namespace, mut tag: Tag) {
        let self_closing = tag.self_closing;
        foreign::adjust(ns, &mut tag);
        self.insert_element(ns, &tag);
        if self_closing {
            self.pop();
        }
    }

    fn leave_foreign(&mut self, token: Token) {
        while let Some(&node) = self.open.last() {
            if self.ns(node) == Namespace::Html
                || self.is_mathml_text_point(node)
                || self.is_html_point(node)
            {
                break;
            }
            self.open.pop();
        }
        self.process(token);
    }

    fn foreign(&mut self, token: Token) {
        match token {
            Token::Chars(text) => {
                if text.contains('\0') {
                    let replaced = text.replace('\0', "\u{fffd}");
                    self.insert_text(&replaced);
                } else {
                    self.insert_text(&text);
                    if !all_space(&text) {
                        self.frameset_ok = false;
                    }
                }
            }
            Token::Comment(data) => self.comment(&data),
            Token::Doctype { .. } => {}
            Token::Start(tag) => {
                let breaks = foreign::breaks_out(&tag.name)
                    || (tag.name == "font"
                        && ["color", "face", "size"]
                            .iter()
                            .any(|a| tag.attr(a).is_some()));
                if breaks {
                    self.leave_foreign(Token::Start(tag));
                    return;
                }
                let ns = self
                    .adjusted_current()
                    .map_or(Namespace::Html, |n| self.ns(n));
                self.foreign_element(ns, tag);
            }
            Token::End(tag) if tag.name == "br" || tag.name == "p" => {
                self.leave_foreign(Token::End(tag))
            }
            Token::End(tag) => {
                if self.open.is_empty() {
                    return;
                }
                let mut at = self.open.len() - 1;
                loop {
                    let node = self.open[at];
                    if at == 0 {
                        return;
                    }
                    if self.name(node).eq_ignore_ascii_case(&tag.name) {
                        self.open.truncate(at);
                        return;
                    }
                    at -= 1;
                    if self.ns(self.open[at]) == Namespace::Html {
                        break;
                    }
                }
                self.process(Token::End(tag));
            }
            Token::Eof => self.process(Token::Eof),
        }
    }

    fn run(&mut self) {
        while !self.stopped {
            self.tokens.cdata_allowed = self
                .adjusted_current()
                .is_some_and(|n| self.ns(n) != Namespace::Html);
            let mut token = self.tokens.next_token();
            if self.skip_newline {
                self.skip_newline = false;
                if let Token::Chars(text) = &mut token {
                    if text.starts_with('\n') {
                        text.remove(0);
                        if text.is_empty() {
                            continue;
                        }
                    }
                }
            }
            let end = token == Token::Eof;
            self.dispatch(token);
            if end {
                break;
            }
        }
    }
}

/// Parses `text` (no CR: see [`crate::tokenizer::normalize_newlines`]) as a document, or, with a
/// context element, as the fragment `innerHTML` of that element would read. `context` is a tag name,
/// with `svg ` or `math ` before a foreign one.
pub fn parse(
    text: &str,
    context: Option<&str>,
    scripting: bool,
    limits: Limits,
) -> Result<Document, String> {
    if text.len() > limits.max_bytes {
        return Err(format!(
            "the page is longer than {} bytes (max_bytes)",
            limits.max_bytes
        ));
    }
    let root = if context.is_some() {
        Kind::Fragment
    } else {
        Kind::Document
    };
    let mut builder = Builder {
        tokens: Tokenizer::new(text),
        doc: Document::new(root),
        mode: Mode::Initial,
        original: Mode::Initial,
        templates: Vec::new(),
        open: Vec::new(),
        formatting: Vec::new(),
        head: None,
        form: None,
        context: None,
        frameset_ok: true,
        foster: false,
        table_text: String::new(),
        scripting,
        skip_newline: false,
        limits,
        stopped: false,
        failure: None,
        steps: 0,
        attribute_bytes: 0,
    };
    if let Some(context) = context {
        let (ns, name) = match context.split_once(' ') {
            Some(("svg", name)) => (Namespace::Svg, name),
            Some(("math", name)) => (Namespace::MathMl, name),
            _ => (Namespace::Html, context),
        };
        let element = builder.create(Kind::Element, ns, name, "");
        builder.context = Some(element);
        if ns == Namespace::Html {
            builder.tokens.state = match name {
                "title" | "textarea" => State::Rcdata,
                "style" | "xmp" | "iframe" | "noembed" | "noframes" => State::Rawtext,
                "script" => State::ScriptData,
                "noscript" if scripting => State::Rawtext,
                "plaintext" => State::Plaintext,
                _ => State::Data,
            };
        }
        // The root of a fragment stands for the `html` element of the algorithm.
        let html = builder.create(Kind::Element, Namespace::Html, "html", "");
        builder.doc.append(0, html);
        builder.open.push(html);
        if ns == Namespace::Html && name == "template" {
            builder.templates.push(Mode::InTemplate);
        }
        builder.reset_mode();
        if ns == Namespace::Html && name == "form" {
            builder.form = Some(element);
        }
    }
    builder.run();
    if let Some(failure) = builder.failure {
        return Err(failure);
    }
    let mut doc = builder.doc;
    if builder.context.is_some() {
        // The fragment's nodes are the children of its stand-in `html` element.
        let html = doc.nodes[0].children.first().copied();
        if let Some(html) = html {
            let children = std::mem::take(&mut doc.nodes[html].children);
            for &child in &children {
                doc.nodes[child].parent = Some(0);
            }
            doc.nodes[html].parent = None;
            doc.nodes[0].children = children;
        }
    }
    foreign::fill_selected_content(&mut doc, limits.max_nodes)?;
    Ok(doc)
}
