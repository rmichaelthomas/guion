//! Edits that change only the lines they are about.
//!
//! Every edit is a splice of the text. The text is then read again, which must succeed and must hold the
//! value that was asked for, so an edit can never leave a document that does not say what was meant.

use crate::document::{parse_index, Document, Paths, Ref};
use crate::error::Error;
use crate::ser;
use crate::tree::{Body, Node, Origin, Span, Table};
use crate::value::Value;
use guion_sort::ColdSort as _;

/// Where a path ends up in the document: the deepest table, array or array of tables it reaches.
struct Anchor<'d> {
    found: Ref<'d>,
    /// How many segments of the path are used up.
    depth: usize,
    /// The keys of the header that would name a new table placed under `found`.
    header_path: Vec<String>,
    /// The same keys as written in the document (new headers under existing tables keep that spelling).
    header_text: Vec<String>,
    /// Whether a header can name a table under `found` (not inside an inline value, not under an earlier
    /// element of an array of tables).
    header_ok: bool,
}

fn tablish(value: &Value) -> bool {
    match value {
        Value::Table(_) => true,
        Value::Array(items) => {
            !items.is_empty() && items.iter().all(|item| matches!(item, Value::Table(_)))
        }
        _ => false,
    }
}

/// What an edit decided: the new text, or lines to take out first (the edit is planned again after).
enum Plan {
    Text(String),
    RemoveFirst(Vec<Span>),
}

impl Document {
    fn eol(&self) -> &'static str {
        if self.source.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        }
    }

    fn anchor(&self, keys: &[String]) -> Anchor<'_> {
        let mut found = Ref::Table(&self.root);
        let mut header_path: Vec<String> = Vec::new();
        let mut header_text: Vec<String> = Vec::new();
        let mut header_ok = true;
        let mut depth = 0;
        for key in &keys[..keys.len() - 1] {
            let next = match found {
                Ref::Table(table) => table.find(key).map(|position| {
                    header_path.push(key.clone());
                    header_text.push(written_key(&table.entries[position].node, key));
                    Ref::Node(&table.entries[position].node)
                }),
                Ref::Node(node) => match &node.body {
                    Body::Table(table) => {
                        if table.origin == Origin::Inline {
                            header_ok = false;
                        }
                        table.find(key).map(|position| {
                            header_path.push(key.clone());
                            header_text.push(written_key(&table.entries[position].node, key));
                            Ref::Node(&table.entries[position].node)
                        })
                    }
                    Body::Array(items) => {
                        header_ok = false;
                        parse_index(key)
                            .and_then(|index| items.get(index))
                            .map(Ref::Node)
                    }
                    Body::Aot(elements) => parse_index(key).and_then(|index| {
                        if index + 1 != elements.len() {
                            header_ok = false;
                        }
                        elements.get(index).map(Ref::Table)
                    }),
                    Body::Scalar(_) => None,
                },
            };
            match next {
                Some(next) => {
                    found = next;
                    depth += 1;
                }
                None => break,
            }
        }
        Anchor {
            found,
            depth,
            header_path,
            header_text,
            header_ok,
        }
    }

    /// The text with `edits` (start, end, replacement) applied.
    fn spliced(&self, edits: &[(usize, usize, String)]) -> String {
        let mut text = self.source.clone();
        let mut ordered: Vec<&(usize, usize, String)> = edits.iter().collect();
        ordered.cold_sort_by_key(|edit| std::cmp::Reverse(edit.0));
        for (start, end, replacement) in ordered {
            text.replace_range(*start..*end, replacement);
        }
        text
    }

    fn reread(&self, text: String) -> Result<Document, Error> {
        Document::parse_with(&text, self.version).map_err(|problem| {
            Error::plain(format!("the edit would leave invalid TOML ({problem})"))
        })
    }

    // ------------------------------------------------------------ set

    /// Sets the value at `path`: replaces what is there, or adds it, making any tables on the way. A segment
    /// that is a position (decimal digits) names an array item; the position one past the end adds an item.
    /// Everything the edit does not touch stays byte for byte.
    pub fn set<S: AsRef<str>>(&mut self, path: &[S], value: &Value) -> Result<(), Error> {
        self.set_as(path, value, false)
    }

    /// Like `set`, with a table or an array of tables written as an inline value (`{ a = 1 }`,
    /// `[{ a = 1 }]`) in place of `[table]` and `[[array]]` sections.
    pub fn set_inline<S: AsRef<str>>(&mut self, path: &[S], value: &Value) -> Result<(), Error> {
        self.set_as(path, value, true)
    }

    fn set_as<S: AsRef<str>>(
        &mut self,
        path: &[S],
        value: &Value,
        inline: bool,
    ) -> Result<(), Error> {
        let keys: Vec<String> = path
            .iter()
            .map(|segment| segment.as_ref().to_owned())
            .collect();
        if keys.is_empty() {
            return Err(Error::plain("the path to set is empty"));
        }
        // The value is there already: the text stays exactly as it is.
        if self
            .at(&keys, Paths::Indexed)
            .is_some_and(|view| view.to_value() == *value)
        {
            return Ok(());
        }
        let mut current = self.clone();
        current.inline = inline;
        for _ in 0..2 {
            match current.plan_set(&keys, value)? {
                Plan::Text(text) => {
                    let edited = current.reread(text)?;
                    return match edited.at(&keys, Paths::Indexed) {
                        Some(view) if view.to_value() == *value => {
                            *self = edited;
                            Ok(())
                        }
                        _ => Err(Error::plain(
                            "the edited document did not keep the requested value",
                        )),
                    };
                }
                Plan::RemoveFirst(spans) => {
                    let text = current.removed(&spans, None);
                    current = current.reread(text)?;
                    current.inline = inline;
                }
            }
        }
        Err(Error::plain("the value could not be put in place"))
    }

    fn plan_set(&self, keys: &[String], value: &Value) -> Result<Plan, Error> {
        let eol = self.eol();
        let anchor = self.anchor(keys);
        let rest = &keys[anchor.depth..];
        let key = &keys[keys.len() - 1];
        let header_path = anchor.header_path.clone();
        let header_text = anchor.header_text.clone();
        let header_ok = anchor.header_ok;
        // The parent of the last key exists.
        if rest.len() == 1 {
            return match anchor.found {
                Ref::Table(table) => self.plan_in_table(
                    table,
                    key,
                    value,
                    (&header_path, &header_text),
                    header_ok,
                    eol,
                ),
                Ref::Node(node) => match &node.body {
                    Body::Table(table) => self.plan_in_table(
                        table,
                        key,
                        value,
                        (&header_path, &header_text),
                        header_ok,
                        eol,
                    ),
                    Body::Array(items) => {
                        let Some(index) = parse_index(key) else {
                            return Err(Error::plain(format!(
                                "`{key}` is not a position in an array"
                            )));
                        };
                        let text = ser::value_text(value);
                        if index < items.len() {
                            let span = items[index].span;
                            Ok(Plan::Text(self.spliced(&[(span.0, span.1, text)])))
                        } else if index == items.len() {
                            Ok(Plan::Text(self.pushed(node, &text)))
                        } else {
                            Err(Error::plain(format!(
                                "position {index} is past the end of the array"
                            )))
                        }
                    }
                    Body::Aot(elements) => {
                        let Some(index) = parse_index(key) else {
                            return Err(Error::plain(format!(
                                "`{key}` is not a position in an array of tables"
                            )));
                        };
                        let Value::Table(table) = value else {
                            return Err(Error::plain("an array of tables holds tables"));
                        };
                        if !header_ok {
                            return Err(Error::plain(
                                "this array of tables cannot be changed from here",
                            ));
                        }
                        let element = ser::sections_encoded(&header_text, true, table, false);
                        if index < elements.len() {
                            let spans = self.element_spans(&elements[index]);
                            Ok(Plan::Text(self.removed(&spans, Some(element))))
                        } else if index == elements.len() {
                            Ok(Plan::Text(self.appended(&header_path, &[element], eol)))
                        } else {
                            Err(Error::plain(format!(
                                "position {index} is past the end of the array of tables"
                            )))
                        }
                    }
                    Body::Scalar(_) => Err(Error::plain("a value cannot hold other values")),
                },
            };
        }
        // Tables on the way are missing.
        let missing = &rest[..rest.len() - 1];
        if let Some(position) = missing
            .iter()
            .position(|segment| parse_index(segment).is_some())
        {
            return Err(Error::plain(format!(
                "`{}` is not there to hold a position",
                keys[..anchor.depth + position].join(".")
            )));
        }
        let parent_table: &Table = match anchor.found {
            Ref::Table(table) => table,
            Ref::Node(Node {
                body: Body::Table(table),
                ..
            }) => table,
            _ => return Err(Error::plain("only a table can get new keys")),
        };
        if parent_table.origin == Origin::Inline || !header_ok {
            // Inside an inline table, or where no header can go: the missing tables are inline too.
            let mut nested = value.clone();
            for segment in rest[1..].iter().rev() {
                let mut table = crate::value::Table::new();
                table.insert(segment.clone(), nested);
                nested = Value::Table(table);
            }
            return self.plan_insert(
                parent_table,
                &rest[0],
                &nested,
                (&header_path, &header_text),
                false,
                eol,
            );
        }
        let missing_text: Vec<String> = missing
            .iter()
            .map(|segment| ser::key_text(segment))
            .collect();
        let parts = new_sections(&header_text, &missing_text, key, value, self.inline);
        Ok(Plan::Text(self.appended(&header_path, &parts, eol)))
    }

    fn plan_in_table(
        &self,
        table: &Table,
        key: &str,
        value: &Value,
        header: (&[String], &[String]),
        header_ok: bool,
        eol: &'static str,
    ) -> Result<Plan, Error> {
        let Some(position) = table.find(key) else {
            return self.plan_insert(table, key, value, header, header_ok, eol);
        };
        let entry = &table.entries[position];
        let value_form = match &entry.node.body {
            Body::Scalar(_) | Body::Array(_) => true,
            Body::Table(inner) => inner.origin == Origin::Inline,
            Body::Aot(_) => false,
        };
        if value_form && !tablish_section(value, header_ok, table.origin, self.inline) {
            let span = entry.node.span;
            return Ok(Plan::Text(self.spliced(&[(
                span.0,
                span.1,
                ser::value_text(value),
            )])));
        }
        // Another kind of thing is there: take it out, then put the new value in its place.
        let mut spans = Vec::new();
        self.entry_spans(table, position, &mut spans);
        Ok(Plan::RemoveFirst(spans))
    }

    /// Adds `key = value` (or the sections of a table) to a table that does not have `key`.
    fn plan_insert(
        &self,
        table: &Table,
        key: &str,
        value: &Value,
        header: (&[String], &[String]),
        header_ok: bool,
        eol: &'static str,
    ) -> Result<Plan, Error> {
        if table.origin == Origin::Inline {
            return Ok(Plan::Text(self.inserted_inline(table, key, value)));
        }
        if tablish_section(value, header_ok, table.origin, self.inline) {
            let parts = new_sections(header.1, &[], key, value, self.inline);
            return Ok(Plan::Text(self.appended(header.0, &parts, eol)));
        }
        if table.origin == Origin::Implicit && header_ok && !header.0.is_empty() {
            // A table only implied by longer headers gets a header of its own.
            let last = header.0.len() - 1;
            let parts = new_sections(
                &header.1[..last],
                &header.1[last..],
                key,
                value,
                self.inline,
            );
            return Ok(Plan::Text(self.appended(header.0, &parts, eol)));
        }
        let mut line = String::new();
        if table.origin == Origin::Dotted {
            line.push_str(&table.prefix);
            line.push('.');
        }
        line.push_str(&ser::key_text(key));
        line.push_str(" = ");
        line.push_str(&ser::value_text(value));
        let source_len = self.source.len();
        let (offset, extra_blank) = if table.origin == Origin::Root {
            if table.body_end > 0 {
                (table.body_end, false)
            } else if let Some(header) = self.first_header {
                (self.attached_comment_start(header), true)
            } else {
                (source_len, false)
            }
        } else if table.origin == Origin::Header {
            (self.after_last_plain_entry(table), false)
        } else {
            (table.body_end, false)
        };
        let mut insertion = String::new();
        if offset == source_len && offset > 0 && !self.source.ends_with('\n') {
            insertion.push_str(eol);
        }
        insertion.push_str(&line);
        if offset < source_len || self.source.ends_with('\n') || extra_blank {
            insertion.push_str(eol);
        }
        if extra_blank {
            insertion.push_str(eol);
        }
        Ok(Plan::Text(self.spliced(&[(offset, offset, insertion)])))
    }

    /// Where a new plain key goes in a table written with a header: on the line after the last plain
    /// `key = value` entry (dotted keys and sub-tables after it do not count), and with none, on the line
    /// after the header.
    fn after_last_plain_entry(&self, table: &Table) -> usize {
        let plain_end = table
            .entries
            .iter()
            .filter(|entry| match &entry.node.body {
                Body::Scalar(_) | Body::Array(_) => true,
                Body::Table(inner) => inner.origin == Origin::Inline,
                Body::Aot(_) => false,
            })
            .map(|entry| entry.node.span.1)
            .max();
        let Some(from) = plain_end.or_else(|| table.entries.first().map(|_| table.header.1)) else {
            return table.body_end;
        };
        match self.source[from..].find('\n') {
            Some(relative) => from + relative + 1,
            None => self.source.len(),
        }
    }

    fn inserted_inline(&self, table: &Table, key: &str, value: &Value) -> String {
        let entry_text = format!("{} = {}", ser::key_text(key), ser::value_text(value));
        let node_span = self.inline_span(table);
        let Some(last) = table.entries.last() else {
            return self.spliced(&[(node_span.0, node_span.1, format!("{{ {entry_text} }}"))]);
        };
        let last_end = last.line.1;
        let separator = if table.entries.len() >= 2 {
            let previous = &table.entries[table.entries.len() - 2];
            let between = &self.source[previous.line.1..last.line.0];
            if between.contains(',') {
                between.to_owned()
            } else {
                ", ".to_owned()
            }
        } else {
            ", ".to_owned()
        };
        // A trailing comma after the last entry stays a trailing comma.
        if let Some(comma) = self.comma_after(last_end, node_span.1) {
            let leading = separator.trim_start_matches(',').to_owned();
            self.spliced(&[(comma + 1, comma + 1, format!("{leading}{entry_text},"))])
        } else {
            self.spliced(&[(last_end, last_end, format!("{separator}{entry_text}"))])
        }
    }

    /// The span of the inline table `table`, found from the tree.
    fn inline_span(&self, table: &Table) -> Span {
        fn search(node: &Node, target: &Table) -> Option<Span> {
            match &node.body {
                Body::Table(inner) => {
                    if std::ptr::eq(inner, target) {
                        return Some(node.span);
                    }
                    inner
                        .entries
                        .iter()
                        .find_map(|entry| search(&entry.node, target))
                }
                Body::Array(items) => items.iter().find_map(|item| search(item, target)),
                Body::Aot(elements) => elements.iter().find_map(|element| {
                    element
                        .entries
                        .iter()
                        .find_map(|entry| search(&entry.node, target))
                }),
                Body::Scalar(_) => None,
            }
        }
        self.root
            .entries
            .iter()
            .find_map(|entry| search(&entry.node, table))
            .unwrap_or((0, 0))
    }

    /// The byte offset of a comma between `from` and `until`, ignoring blanks, line breaks and comments.
    fn comma_after(&self, from: usize, until: usize) -> Option<usize> {
        let bytes = self.source.as_bytes();
        let mut at = from;
        while at < until {
            match bytes[at] {
                b' ' | b'\t' | b'\n' | b'\r' => at += 1,
                b'#' => {
                    while at < until && bytes[at] != b'\n' {
                        at += 1;
                    }
                }
                b',' => return Some(at),
                _ => return None,
            }
        }
        None
    }

    /// The array with `text` added after its last item, as `, item` (an array written over several lines
    /// keeps its line breaks and its trailing comma where they are).
    fn pushed(&self, node: &Node, text: &str) -> String {
        let Body::Array(items) = &node.body else {
            unreachable!("an array node")
        };
        match items.last() {
            None => self.spliced(&[(node.span.0, node.span.1, format!("[{text}]"))]),
            Some(last) => {
                // An array written one item to a line grows by a line in the same indentation.
                let before = &self.source[..last.span.0];
                let line_start = before.rfind('\n').map_or(0, |at| at + 1);
                let indent = &before[line_start..];
                let own_line = line_start > node.span.0
                    && !indent.is_empty()
                    && indent.bytes().all(|byte| byte == b' ' || byte == b'\t');
                if own_line {
                    let eol = if self.source.contains("\r\n") {
                        "\r\n"
                    } else {
                        "\n"
                    };
                    self.spliced(&[(last.span.1, last.span.1, format!(",{eol}{indent}{text}"))])
                } else {
                    self.spliced(&[(last.span.1, last.span.1, format!(", {text}"))])
                }
            }
        }
    }

    /// The text with `parts` (whole tables) added as new tables under the table named by `parent`.
    ///
    /// Tables are written in the order they were first written in the document, and a new one has no place
    /// of its own: it takes the place of the table the walk of the document reaches just before it, so it goes
    /// right after that table's last key-value line, behind a blank line. Blank lines and comments after that
    /// line stay where they are.
    fn appended(&self, parent: &[String], parts: &[String], eol: &'static str) -> String {
        let (offset, blank_before) = self.table_slot(parent);
        let mut insertion = String::new();
        if offset == self.source.len() && offset > 0 && !self.source.ends_with('\n') {
            insertion.push_str(eol);
        }
        if blank_before {
            insertion.push_str(eol);
        }
        let joined = parts.join("\n");
        insertion.push_str(&with_eol(&joined, eol));
        self.spliced(&[(offset, offset, insertion)])
    }

    /// Where new tables under `parent` go: the offset, and whether a blank line goes before them.
    fn table_slot(&self, parent: &[String]) -> (usize, bool) {
        struct Walk {
            ordinals: Vec<usize>,
            last: usize,
            counter: usize,
            tables: Vec<(usize, usize, usize)>,
            end_of_parent: Option<(usize, usize)>,
        }
        fn visit(table: &Table, path: &mut Vec<String>, parent: &[String], walk: &mut Walk) {
            if !path.is_empty() && table.origin != Origin::Dotted {
                if table.origin == Origin::Header {
                    if let Ok(position) = walk.ordinals.binary_search(&table.header.0) {
                        walk.last = position + 1;
                    }
                    walk.tables
                        .push((walk.last, walk.counter, table.body_end.max(table.header.1)));
                }
                walk.counter += 1;
            }
            // The order `toml_edit` keeps tables in: a table written with a header is filed when its section
            // ends, one only implied by a longer header when that header first names it.
            let mut children: Vec<(usize, &crate::tree::Entry)> = table
                .entries
                .iter()
                .filter_map(|entry| match &entry.node.body {
                    Body::Table(inner) if inner.origin != Origin::Inline => Some((
                        match inner.origin {
                            Origin::Header => inner.body_end.max(inner.header.1),
                            Origin::Implicit => min_header(inner).unwrap_or(entry.line.0),
                            _ => entry.line.0,
                        },
                        entry,
                    )),
                    Body::Aot(elements) => Some((
                        elements
                            .first()
                            .map_or(0, |first| first.body_end.max(first.header.1)),
                        entry,
                    )),
                    _ => None,
                })
                .collect();
            children.cold_sort_by_key(|(time, _)| *time);
            for (_, entry) in children {
                match &entry.node.body {
                    Body::Table(inner) => {
                        path.push(entry.key.clone());
                        visit(inner, path, parent, walk);
                        path.pop();
                    }
                    Body::Aot(elements) => {
                        for element in elements {
                            path.push(entry.key.clone());
                            visit(element, path, parent, walk);
                            path.pop();
                        }
                    }
                    _ => {}
                }
            }
            if path.as_slice() == parent {
                walk.end_of_parent = Some((walk.last, walk.counter));
            }
        }
        fn min_header(table: &Table) -> Option<usize> {
            let mut least = (table.origin == Origin::Header).then_some(table.header.0);
            for entry in &table.entries {
                let inner = match &entry.node.body {
                    Body::Table(inner) if inner.origin != Origin::Inline => min_header(inner),
                    Body::Aot(elements) => elements.iter().filter_map(min_header).min(),
                    _ => None,
                };
                least = match (least, inner) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
            }
            least
        }
        fn headers(table: &Table, out: &mut Vec<usize>) {
            if table.origin == Origin::Header {
                out.push(table.header.0);
            }
            for entry in &table.entries {
                match &entry.node.body {
                    Body::Table(inner) if inner.origin != Origin::Inline => headers(inner, out),
                    Body::Aot(elements) => {
                        for element in elements {
                            headers(element, out);
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut ordinals = Vec::new();
        headers(&self.root, &mut ordinals);
        ordinals.cold_sort_unstable();
        let mut walk = Walk {
            ordinals,
            last: 0,
            counter: 0,
            tables: Vec::new(),
            end_of_parent: None,
        };
        visit(&self.root, &mut Vec::new(), parent, &mut walk);
        let (id, index) = walk.end_of_parent.unwrap_or((walk.last, walk.counter));
        let mut before: Vec<&(usize, usize, usize)> = walk
            .tables
            .iter()
            .filter(|table| (table.0, table.1) < (id, index))
            .collect();
        before.cold_sort_by_key(|table| (table.0, table.1));
        match before.last() {
            Some(previous) => (previous.2, true),
            None if self.root.body_end > 0 => (self.root.body_end, true),
            None => (0, false),
        }
    }

    // ------------------------------------------------------------ remove

    /// Removes the value at `path` together with the lines that wrote it. Returns whether there was one.
    pub fn remove<S: AsRef<str>>(&mut self, path: &[S]) -> Result<bool, Error> {
        let keys: Vec<String> = path
            .iter()
            .map(|segment| segment.as_ref().to_owned())
            .collect();
        if keys.is_empty() {
            return Err(Error::plain("the path to remove is empty"));
        }
        let anchor = self.anchor(&keys);
        if anchor.depth + 1 != keys.len() {
            return Ok(false);
        }
        let key = &keys[keys.len() - 1];
        let mut spans: Vec<Span> = Vec::new();
        let mut inline_items: Vec<Span> = Vec::new();
        match anchor.found {
            Ref::Table(table) => {
                let Some(position) = table.find(key) else {
                    return Ok(false);
                };
                self.entry_spans(table, position, &mut spans);
            }
            Ref::Node(node) => match &node.body {
                Body::Table(table) => {
                    let Some(position) = table.find(key) else {
                        return Ok(false);
                    };
                    if table.origin == Origin::Inline {
                        self.entry_spans(table, position, &mut inline_items);
                    } else {
                        self.entry_spans(table, position, &mut spans);
                    }
                }
                Body::Array(items) => {
                    let Some(item) = parse_index(key).and_then(|index| items.get(index)) else {
                        return Ok(false);
                    };
                    inline_items.push(item.span);
                }
                Body::Aot(elements) => {
                    let Some(element) = parse_index(key).and_then(|index| elements.get(index))
                    else {
                        return Ok(false);
                    };
                    spans = self.element_spans(element);
                }
                Body::Scalar(_) => return Ok(false),
            },
        }
        let text = if inline_items.is_empty() {
            self.removed(&spans, None)
        } else {
            self.removed_items(&inline_items)
        };
        let edited = self.reread(text)?;
        let was_position = parse_index(key).is_some();
        if !was_position && edited.at(&keys, Paths::Indexed).is_some() {
            return Err(Error::plain(
                "the edited document still holds the removed value",
            ));
        }
        *self = edited;
        Ok(true)
    }

    /// The text ranges that write entry `position` of `table` and everything below it.
    fn entry_spans(&self, table: &Table, position: usize, out: &mut Vec<Span>) {
        let entry = &table.entries[position];
        match &entry.node.body {
            Body::Scalar(_) | Body::Array(_) => out.push(entry.line),
            Body::Table(inner) => match inner.origin {
                Origin::Inline => out.push(entry.line),
                Origin::Header => self.section_spans(inner, out),
                Origin::Implicit | Origin::Root => self.descend_spans(inner, out),
                Origin::Dotted => self.dotted_spans(inner, out, entry.line),
            },
            Body::Aot(elements) => {
                for element in elements {
                    out.extend(self.element_spans(element));
                }
            }
        }
    }

    fn element_spans(&self, element: &Table) -> Vec<Span> {
        let mut out = Vec::new();
        self.section_spans(element, &mut out);
        out
    }

    /// The lines of a table written with a header, and every header section below it.
    fn section_spans(&self, table: &Table, out: &mut Vec<Span>) {
        let header_start = self.line_start(table.header.0);
        out.push((header_start, table.body_end.max(table.header.1)));
        self.descend_spans(table, out);
    }

    fn descend_spans(&self, table: &Table, out: &mut Vec<Span>) {
        for entry in &table.entries {
            match &entry.node.body {
                Body::Table(inner) => match inner.origin {
                    Origin::Header => self.section_spans(inner, out),
                    Origin::Implicit | Origin::Dotted | Origin::Root => {
                        self.descend_spans(inner, out)
                    }
                    Origin::Inline => {}
                },
                Body::Aot(elements) => {
                    for element in elements {
                        self.section_spans(element, out);
                    }
                }
                _ => {}
            }
        }
    }

    fn dotted_spans(&self, table: &Table, out: &mut Vec<Span>, _line: Span) {
        for entry in &table.entries {
            match &entry.node.body {
                Body::Table(inner) => match inner.origin {
                    Origin::Dotted => self.dotted_spans(inner, out, entry.line),
                    Origin::Header => self.section_spans(inner, out),
                    Origin::Implicit => self.descend_spans(inner, out),
                    Origin::Inline | Origin::Root => out.push(entry.line),
                },
                Body::Aot(elements) => {
                    for element in elements {
                        self.section_spans(element, out);
                    }
                }
                _ => out.push(entry.line),
            }
        }
    }

    /// The text without the lines in `spans` (and the comment lines directly above them). With a
    /// `replacement`, it takes the place of the first span instead.
    fn removed(&self, spans: &[Span], replacement: Option<String>) -> String {
        let mut ranges: Vec<Span> = spans
            .iter()
            .map(|(start, end)| {
                let start = self.attached_comment_start(self.line_start(*start));
                (start, *end)
            })
            .collect();
        ranges.cold_sort();
        let mut merged: Vec<Span> = Vec::new();
        for range in ranges {
            match merged.last_mut() {
                Some(last) if range.0 <= last.1 => last.1 = last.1.max(range.1),
                _ => merged.push(range),
            }
        }
        let mut text = self.source.clone();
        let first_start = merged.first().map(|range| range.0);
        for (start, end) in merged.into_iter().rev() {
            let mut start = start;
            let mut end = end;
            // The statement's own line break goes with it.
            if end > 0 && !text[..end].ends_with('\n') {
                if text[end..].starts_with("\r\n") {
                    end += 2;
                } else if text[end..].starts_with('\n') {
                    end += 1;
                }
            }
            if replacement.is_some() && Some(start) == first_start {
                let mut inserted = replacement.clone().unwrap_or_default();
                if !inserted.ends_with('\n') {
                    inserted.push('\n');
                }
                inserted = with_eol(&inserted, self.eol());
                text.replace_range(start..end, &inserted);
                continue;
            }
            // A blank line that only separated the removed lines from what follows goes too.
            if start == 0 || is_blank_line_before(&text, start) {
                if let Some(length) = blank_line_at(&text, end) {
                    end += length;
                }
            }
            if end >= text.len() && start > 0 {
                // Nothing follows: do not leave a blank line at the end.
                while start > 0 && is_blank_line_before(&text, start) {
                    start = previous_line_start(&text, start);
                }
            }
            text.replace_range(start..end, "");
        }
        text
    }

    /// The text without items of an inline array or inline table, and the comma that separated each.
    fn removed_items(&self, items: &[Span]) -> String {
        let mut text = self.source.clone();
        let mut ordered: Vec<Span> = items.to_vec();
        ordered.cold_sort();
        for (start, end) in ordered.into_iter().rev() {
            let bytes = text.as_bytes();
            let mut look = end;
            let mut comma = None;
            while look < bytes.len() {
                match bytes[look] {
                    b' ' | b'\t' | b'\n' | b'\r' => look += 1,
                    b'#' => {
                        while look < bytes.len() && bytes[look] != b'\n' {
                            look += 1;
                        }
                    }
                    b',' => {
                        comma = Some(look);
                        break;
                    }
                    _ => break,
                }
            }
            if let Some(comma) = comma {
                let mut after = comma + 1;
                while matches!(bytes.get(after), Some(b' ' | b'\t')) {
                    after += 1;
                }
                // An item alone on its lines takes its lines with it.
                let line_begin = self.line_start_in(&text, start);
                let alone_before = text[line_begin..start].trim().is_empty();
                let rest_of_line = text[after..].split('\n').next().unwrap_or("");
                let alone_after =
                    rest_of_line.trim().is_empty() || rest_of_line.trim_start().starts_with('#');
                if alone_before && alone_after && line_begin < start {
                    let line_end = text[after..]
                        .find('\n')
                        .map_or(text.len(), |position| after + position + 1);
                    text.replace_range(line_begin..line_end, "");
                } else {
                    text.replace_range(start..after, "");
                }
            } else {
                // The last item: the comma before it goes instead.
                let mut back = start;
                while back > 0 && matches!(bytes[back - 1], b' ' | b'\t' | b'\n' | b'\r') {
                    back -= 1;
                }
                if back > 0 && bytes[back - 1] == b',' {
                    text.replace_range(back - 1..end, "");
                } else {
                    text.replace_range(start..end, "");
                }
            }
        }
        text
    }

    // ------------------------------------------------------------ text helpers

    fn line_start(&self, offset: usize) -> usize {
        self.line_start_in(&self.source, offset)
    }

    fn line_start_in(&self, text: &str, offset: usize) -> usize {
        text[..offset]
            .rfind('\n')
            .map_or(0, |position| position + 1)
    }

    /// Moves back over comment-only lines directly above `line_start` (no blank line between).
    fn attached_comment_start(&self, line_start: usize) -> usize {
        let mut start = line_start;
        while start > 0 {
            let previous = previous_line_start(&self.source, start);
            let line = self.source[previous..start].trim();
            if line.starts_with('#') {
                start = previous;
            } else {
                break;
            }
        }
        start
    }
}

/// Whether a value goes into the document as header sections rather than as `key = value`.
fn tablish_section(value: &Value, header_ok: bool, parent: Origin, inline: bool) -> bool {
    !inline
        && header_ok
        && tablish(value)
        && matches!(
            parent,
            Origin::Root | Origin::Header | Origin::Implicit | Origin::Dotted
        )
}

/// The text of the sections that put `value` at `key` under `base` (keys written as TOML key text), after the tables `missing` that do not
/// exist yet (each written with its own header).
fn new_sections(
    base: &[String],
    missing: &[String],
    key: &str,
    value: &Value,
    inline: bool,
) -> Vec<String> {
    let tablish = |value: &Value| !inline && tablish(value);
    let mut parts = Vec::new();
    let mut path: Vec<String> = base.to_vec();
    for (index, segment) in missing.iter().enumerate() {
        path.push(segment.clone());
        let header = format!("[{}]\n", path.join("."));
        if index + 1 == missing.len() && !tablish(value) {
            parts.push(format!(
                "{header}{} = {}\n",
                ser::key_text(key),
                ser::value_text(value)
            ));
        } else {
            parts.push(header);
        }
    }
    if tablish(value) {
        let mut full = path;
        full.push(ser::key_text(key));
        match value {
            Value::Table(table) => parts.push(ser::sections_encoded(&full, false, table, false)),
            Value::Array(items) => {
                for item in items {
                    if let Value::Table(table) = item {
                        parts.push(ser::sections_encoded(&full, true, table, false));
                    }
                }
            }
            _ => {}
        }
    } else if missing.is_empty() {
        parts.push(format!(
            "{} = {}\n",
            ser::key_text(key),
            ser::value_text(value)
        ));
    }
    parts
}

fn previous_line_start(text: &str, offset: usize) -> usize {
    let before = &text[..offset.saturating_sub(1)];
    before.rfind('\n').map_or(0, |position| position + 1)
}

fn is_blank_line_before(text: &str, offset: usize) -> bool {
    if offset == 0 {
        return false;
    }
    let previous = previous_line_start(text, offset);
    text[previous..offset].trim().is_empty()
}

/// The length of the blank line at `offset`, if there is one.
fn blank_line_at(text: &str, offset: usize) -> Option<usize> {
    let rest = &text[offset..];
    let line_end = rest.find('\n')?;
    rest[..line_end].trim().is_empty().then_some(line_end + 1)
}

/// The generated TOML `text` (written with `\n` line ends) with the line ends of the document it joins.
/// A line end inside a string is part of the value and stays as written.
fn with_eol(text: &str, eol: &str) -> String {
    if eol == "\n" && !text.contains('\r') {
        return text.to_owned();
    }
    #[derive(PartialEq)]
    enum In {
        Code,
        Basic,
        Literal,
        MultiBasic,
        MultiLiteral,
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len() + 16);
    let mut state = In::Code;
    let mut index = 0;
    let mut start = 0;
    while index < bytes.len() {
        let byte = bytes[index];
        match state {
            In::Code => {
                if text[index..].starts_with("\"\"\"") {
                    state = In::MultiBasic;
                    index += 3;
                    continue;
                } else if text[index..].starts_with("'''") {
                    state = In::MultiLiteral;
                    index += 3;
                    continue;
                } else if byte == b'"' {
                    state = In::Basic;
                } else if byte == b'\'' {
                    state = In::Literal;
                } else if byte == b'\n' {
                    out.push_str(&text[start..index]);
                    if !out.ends_with('\r') {
                        out.push_str(eol);
                    } else {
                        out.push('\n');
                    }
                    start = index + 1;
                }
            }
            In::Basic | In::MultiBasic if byte == b'\\' => index += 1,
            In::Basic if byte == b'"' => state = In::Code,
            In::Literal if byte == b'\'' => state = In::Code,
            In::MultiBasic if text[index..].starts_with("\"\"\"") => {
                state = In::Code;
                index += 3;
                continue;
            }
            In::MultiLiteral if text[index..].starts_with("'''") => {
                state = In::Code;
                index += 3;
                continue;
            }
            _ => {}
        }
        index += 1;
    }
    out.push_str(&text[start..]);
    out
}

/// How the key of a table is written in the document, when its header or dotted key says.
fn written_key(node: &Node, key: &str) -> String {
    let text = match &node.body {
        Body::Table(table) => table.key_text.as_str(),
        Body::Aot(elements) => elements.first().map_or("", |first| first.key_text.as_str()),
        _ => "",
    };
    if text.is_empty() {
        ser::key_text(key)
    } else {
        text.to_owned()
    }
}
