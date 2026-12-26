//! The tolerant HTML tree reader behind the frames package's `read_html` (artifact format 115): a tokenizer and
//! tree builder in one pass over the bytes that make the tree pandas' lxml parser (libxml2's HTML parser) makes
//! for a table: HTML5 tokenizing of tags, comments and character references, libxml2's table of start tags that
//! end open elements and of end-tag priorities, its ignoring of misplaced `html`, `head` and `body` tags, and no
//! implied rows. It keeps a tree of parallel lists indexed by node number (node 0 is the document).

/// The most nodes a page may have, whatever the collection limit.
pub const MAX_NODES: usize = 20_000_000;
/// The deepest nesting of open elements.
const MAX_DEPTH: usize = 512;

/// A parsed page as parallel lists; `tag` is the lower-case element name or `#text`.
#[derive(Default)]
pub struct Tree {
    pub tag: Vec<String>,
    pub text: Vec<String>,
    pub parent: Vec<i64>,
    pub first: Vec<i64>,
    pub last: Vec<i64>,
    pub next: Vec<i64>,
    pub attr_start: Vec<i64>,
    pub attr_count: Vec<i64>,
    pub attr_name: Vec<String>,
    pub attr_value: Vec<String>,
}

fn is_void(tag: &str) -> bool {
    matches!(
        tag,
        "br" | "img"
            | "hr"
            | "input"
            | "meta"
            | "link"
            | "area"
            | "base"
            | "col"
            | "embed"
            | "param"
            | "source"
            | "track"
            | "wbr"
    )
}

/// Where the tag whose name ends at `at` ends: after its attributes (a quote in a value hides a `>`). `None` when
/// the page ends first.
fn tag_end(data: &[u8], mut at: usize) -> Option<usize> {
    let size = data.len();
    loop {
        while at < size && (is_white(data[at]) || data[at] == 47) {
            at += 1;
        }
        if at >= size {
            return None;
        }
        if data[at] == 62 {
            return Some(at + 1);
        }
        // An attribute name (a `=` first is part of it).
        at += 1;
        while at < size
            && !(is_white(data[at]) || data[at] == 61 || data[at] == 62 || data[at] == 47)
        {
            at += 1;
        }
        while at < size && is_white(data[at]) {
            at += 1;
        }
        if at < size && data[at] == 61 {
            at += 1;
            while at < size && is_white(data[at]) {
                at += 1;
            }
            if at < size && (data[at] == 34 || data[at] == 39) {
                let quote = data[at];
                at += 1;
                while at < size && data[at] != quote {
                    at += 1;
                }
                if at >= size {
                    return None;
                }
                at += 1;
            } else {
                while at < size && !(is_white(data[at]) || data[at] == 62) {
                    at += 1;
                }
            }
        }
    }
}

/// Whether the start tag `new` ends the open element `old` that is on top of the stack: libxml2's table of
/// start tags that close open elements (a `td` ends an open `span`, `td` or `p`, a `tr` ends a `td`, and so on),
/// read off lxml for every pair of the HTML 4 and HTML 5 element names.
fn closes(old: &str, new: &str) -> bool {
    match new {
        "a" => matches!(old, "a"),
        "address" => matches!(old, "p" | "ul"),
        "blockquote" => matches!(old, "p"),
        "caption" => matches!(old, "p"),
        "center" => matches!(old, "b" | "font" | "i" | "p"),
        "col" => matches!(old, "caption" | "p"),
        "colgroup" => matches!(old, "caption" | "colgroup" | "p"),
        "dd" => matches!(old, "address" | "dir" | "dt" | "menu" | "p" | "pre"),
        "dir" => matches!(old, "p"),
        "div" => matches!(old, "p"),
        "dl" => matches!(old, "address" | "dir" | "dt" | "menu" | "p" | "pre"),
        "dt" => matches!(old, "address" | "dd" | "dir" | "menu" | "p" | "pre"),
        "fieldset" => matches!(
            old,
            "a" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "legend" | "p" | "pre"
        ),
        "form" => matches!(
            old,
            "address"
                | "dir"
                | "dl"
                | "form"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "menu"
                | "ol"
                | "p"
                | "pre"
                | "ul"
        ),
        "frameset" => matches!(old, "p"),
        "h1" => matches!(old, "p"),
        "h2" => matches!(old, "p"),
        "h3" => matches!(old, "p"),
        "h4" => matches!(old, "p"),
        "h5" => matches!(old, "p"),
        "h6" => matches!(old, "p"),
        "hr" => matches!(old, "p"),
        "li" => matches!(
            old,
            "address" | "dl" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "li" | "p" | "pre"
        ),
        "menu" => matches!(old, "p" | "ul"),
        "ol" => matches!(old, "p"),
        "optgroup" => matches!(old, "option"),
        "option" => matches!(old, "option"),
        "p" => matches!(
            old,
            "b" | "big"
                | "h1"
                | "h2"
                | "h3"
                | "h4"
                | "h5"
                | "h6"
                | "i"
                | "p"
                | "s"
                | "small"
                | "strike"
                | "tt"
                | "u"
        ),
        "pre" => matches!(old, "p" | "ul"),
        "table" => matches!(
            old,
            "a" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "p" | "pre"
        ),
        "tbody" => matches!(
            old,
            "caption" | "colgroup" | "p" | "tbody" | "td" | "tfoot" | "th" | "thead" | "tr"
        ),
        "td" => matches!(
            old,
            "a" | "b" | "font" | "i" | "p" | "span" | "td" | "th" | "u"
        ),
        "tfoot" => matches!(
            old,
            "caption" | "colgroup" | "p" | "tbody" | "td" | "th" | "thead" | "tr"
        ),
        "th" => matches!(
            old,
            "a" | "b" | "font" | "i" | "p" | "span" | "td" | "th" | "u"
        ),
        "thead" => matches!(old, "caption" | "colgroup"),
        "title" => matches!(old, "p"),
        "tr" => matches!(old, "caption" | "colgroup" | "p" | "td" | "th" | "tr"),
        "ul" => matches!(old, "address" | "dir" | "menu" | "p" | "pre"),
        _ => false,
    }
}

/// How hard an end tag is to ignore: an end tag does not close past an open element of a higher priority.
fn end_priority(tag: &str) -> u32 {
    match tag {
        "div" => 150,
        "td" | "th" => 160,
        "tr" => 170,
        "thead" | "tbody" | "tfoot" => 180,
        "table" => 190,
        "head" | "body" => 200,
        "html" => 220,
        _ => 100,
    }
}

fn is_section(tag: &str) -> bool {
    matches!(tag, "thead" | "tbody" | "tfoot")
}

fn is_white(byte: u8) -> bool {
    matches!(byte, 32 | 9 | 10 | 13 | 12)
}

fn is_name_byte(byte: u8) -> bool {
    !(is_white(byte) || byte == 47 || byte == 62 || byte == 61)
}

/// The text a character reference number stands for: the windows-1252 letters for 128 to 159, as pages and
/// parsers read them, and `None` for 0, a surrogate or a number past U+10FFFF.
fn numeric_reference(code: u32) -> Option<char> {
    const CP1252: [u32; 32] = [
        0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039,
        0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
        0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178,
    ];
    match code {
        // The replacement character stands for zero, a surrogate and a number past the last code point.
        0 => Some('\u{fffd}'),
        128..=159 => char::from_u32(CP1252[(code - 128) as usize]),
        _ => Some(char::from_u32(code).unwrap_or('\u{fffd}')),
    }
}

/// The value of a name written with its `;` (`amp;`) or, for the legacy names, without it.
fn named(name: &str) -> Option<&'static str> {
    let entities = crate::entities::entities();
    entities
        .binary_search_by(|(known, _)| (*known).cmp(name))
        .ok()
        .map(|at| entities[at].1)
}

/// The text with its character references replaced (the HTML Standard's names, and numbers with or without
/// the closing `;`); an unknown or unfinished one stays as written. One pass: each `&` looks at the next 33
/// characters at most.
pub fn decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let Some(found) = text[at..].find('&') else {
            out.push_str(&text[at..]);
            break;
        };
        let amp = at + found;
        out.push_str(&text[at..amp]);
        let start = amp + 1;
        if bytes.get(start) == Some(&b'#') {
            let (radix, digits_at) = match bytes.get(start + 1) {
                Some(b'x' | b'X') => (16, start + 2),
                _ => (10, start + 1),
            };
            let mut end = digits_at;
            while end < bytes.len() && (bytes[end] as char).is_digit(radix) {
                end += 1;
            }
            if end > digits_at {
                // A number too long for 32 bits is past the last code point.
                let code = u32::from_str_radix(&text[digits_at..end], radix).unwrap_or(u32::MAX);
                if let Some(c) = numeric_reference(code) {
                    out.push(c);
                    at = if bytes.get(end) == Some(&b';') {
                        end + 1
                    } else {
                        end
                    };
                    continue;
                }
            }
            out.push('&');
            at = start;
            continue;
        }
        // The longest run of letters and digits (a name is at most 31 characters).
        let mut end = start;
        while end < bytes.len() && end - start < 32 && bytes[end].is_ascii_alphanumeric() {
            end += 1;
        }
        if bytes.get(end) == Some(&b';') && end > start {
            if let Some(value) = named(&text[start..=end]) {
                out.push_str(value);
                at = end + 1;
                continue;
            }
        }
        // A legacy name stands without its `;`: the longest one that is a prefix of the run.
        let mut cut = end;
        let mut hit = None;
        while cut > start {
            if let Some(value) = named(&text[start..cut]) {
                hit = Some((value, cut));
                break;
            }
            cut -= 1;
        }
        match hit {
            Some((value, cut)) => {
                out.push_str(value);
                at = cut;
            }
            None => {
                out.push('&');
                at = start;
            }
        }
    }
    out
}

fn find(data: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if from >= data.len() {
        return None;
    }
    data[from..]
        .windows(needle.len())
        .position(|window| window == needle)
        .map(|at| from + at)
}

fn slice(data: &[u8], start: usize, stop: usize) -> String {
    String::from_utf8_lossy(&data[start..stop.min(data.len())]).into_owned()
}

impl Tree {
    fn push_node(
        &mut self,
        tag: &str,
        text: String,
        parent: usize,
        attrs: Option<(Vec<String>, Vec<String>)>,
    ) -> usize {
        let id = self.tag.len();
        self.tag.push(tag.to_owned());
        self.text.push(text);
        self.parent.push(parent as i64);
        self.first.push(-1);
        self.last.push(-1);
        self.next.push(-1);
        self.attr_start.push(self.attr_name.len() as i64);
        match attrs {
            Some((names, values)) => {
                self.attr_count.push(names.len() as i64);
                self.attr_name.extend(names);
                self.attr_value.extend(values);
            }
            None => self.attr_count.push(0),
        }
        let before = self.last[parent];
        if before >= 0 {
            self.next[before as usize] = id as i64;
        } else {
            self.first[parent] = id as i64;
        }
        self.last[parent] = id as i64;
        id
    }
}

impl Tree {
    /// Adds `chunk` as text under `top`, joining a text node that is already the last child.
    fn push_text(&mut self, top: usize, chunk: &str) {
        let last = self.last[top];
        if last >= 0 && self.tag[last as usize] == "#text" {
            self.text[last as usize].push_str(chunk);
        } else {
            self.push_node("#text", chunk.to_string(), top, None);
        }
    }
}

/// The bytes one node takes in the tree (its entries in the ten lists, and a short tag).
pub const NODE_BYTES: usize = 200;
/// Nodes charged at a time.
const CHARGE_NODES: usize = 4096;

/// Parses a page into at most `node_cap` nodes. An `Err` is a limit: too many nodes, or nesting past 512
/// elements, or `charge` (called with the bytes the next 4,096 nodes will take) refusing.
pub fn parse(
    data: &[u8],
    node_cap: usize,
    charge: &mut dyn FnMut(usize) -> bool,
) -> Result<Tree, String> {
    let max_nodes = node_cap.min(MAX_NODES);
    let mut tree = Tree::default();
    tree.tag.push("#document".into());
    tree.text.push(String::new());
    tree.parent.push(-1);
    tree.first.push(-1);
    tree.last.push(-1);
    tree.next.push(-1);
    tree.attr_start.push(0);
    tree.attr_count.push(0);
    let mut open: Vec<usize> = vec![0];
    // The `html`, `head` and `body` start tags that count as the document's own (libxml2 opens them itself and
    // takes a later one as misplaced: it is ignored, and the end tag that matches it is ignored too).
    let mut html_seen = false;
    let mut head_seen = false;
    let mut body_seen = false;
    let mut content_seen = false;
    let mut misplaced = 0usize;
    let size = data.len();
    let mut at = 0usize;
    let mut charged_to = 0usize;
    while at < size {
        if tree.tag.len() >= charged_to {
            if !charge(CHARGE_NODES * NODE_BYTES) {
                return Err("the page needs more memory than the allocation limit allows".into());
            }
            charged_to += CHARGE_NODES;
        }
        let found = find(data, b"<", at);
        let stop = found.unwrap_or(size);
        if stop > at {
            let chunk = decode(&slice(data, at, stop));
            let top = *open.last().expect("the document is open");
            let top_tag = tree.tag[top].as_str();
            // Blank text between the tags of a table (outside every cell) is not kept as a node.
            let skip = chunk.trim().is_empty()
                && (matches!(
                    top_tag,
                    "table" | "tr" | "html" | "head" | "#document" | "colgroup"
                ) || is_section(top_tag))
                && !open
                    .iter()
                    .any(|&node| matches!(tree.tag[node].as_str(), "td" | "th"));
            if !chunk.trim().is_empty() && !body_seen {
                content_seen = true;
            }
            if skip {
                // Blank text between the tags of a table is not a node, but the element remembers the first of it:
                // the `match` of a table looks at it as it does at any text.
                if tree.text[top].is_empty()
                    || (tree.text[top].bytes().all(|byte| byte == b'\n')
                        && chunk.bytes().any(|byte| byte != b'\n'))
                {
                    tree.text[top] = chunk;
                }
            } else {
                let last = tree.last[top];
                if last >= 0 && tree.tag[last as usize] == "#text" {
                    tree.text[last as usize].push_str(&chunk);
                } else {
                    if tree.tag.len() >= max_nodes {
                        return Err(format!("more than {max_nodes} nodes"));
                    }
                    tree.push_node("#text", chunk, top, None);
                }
            }
        }
        let Some(found) = found else {
            break;
        };
        at = found;
        let c = if at + 1 < size { data[at + 1] } else { 0 };
        if c == 33 {
            if at + 3 < size && data[at + 2] == 45 && data[at + 3] == 45 {
                // `<!-->` and `<!--->` are whole (empty) comments.
                if at + 4 < size && data[at + 4] == 62 {
                    at += 5;
                } else if at + 5 < size && data[at + 4] == 45 && data[at + 5] == 62 {
                    at += 6;
                } else {
                    at = find(data, b"-->", at + 4).map_or(size, |close| close + 3);
                }
            } else {
                // A doctype, a CDATA section outside foreign content and any other `<!` run to the first `>`.
                at = find(data, b">", at + 2).map_or(size, |close| close + 1);
            }
        } else if c == 63 {
            at = find(data, b">", at + 2).map_or(size, |close| close + 1);
        } else if c == 47 {
            let after = if at + 2 < size { data[at + 2] } else { 0 };
            if at + 2 >= size {
                // `</` at the end of the page is text.
                let top = *open.last().expect("the document is open");
                if tree.tag.len() >= max_nodes {
                    return Err(format!("more than {max_nodes} nodes"));
                }
                tree.push_text(top, "</");
                at = size;
            } else if after == 62 {
                at += 3;
            } else if !after.is_ascii_alphabetic() {
                // `</` and something that is not a name is a bogus comment up to the next `>`.
                at = find(data, b">", at + 2).map_or(size, |close| close + 1);
            } else {
                let mut j = at + 2;
                while j < size && is_name_byte(data[j]) {
                    j += 1;
                }
                let name = slice(data, at + 2, j).to_lowercase();
                match tag_end(data, j) {
                    // An end tag cut off by the end of the page is dropped.
                    None => at = size,
                    Some(close) => at = close,
                }
                // The end tag of a misplaced `html`, `head` or `body` is ignored; the document's own `html` and
                // `body` end tags close everything that is open.
                if name == "html" || name == "head" || name == "body" {
                    if misplaced > 0 {
                        misplaced -= 1;
                    } else if name != "head" {
                        open.truncate(1);
                    }
                    continue;
                }
                // libxml2 closes up to the nearest open element of that name, unless an element of a higher end
                // priority sits in between.
                let priority = end_priority(&name);
                let mut k = open.len() as i64 - 1;
                let mut found_at: i64 = -1;
                while k >= 1 {
                    let t = tree.tag[open[k as usize]].as_str();
                    if t == name {
                        found_at = k;
                        break;
                    }
                    if end_priority(t) > priority {
                        break;
                    }
                    k -= 1;
                }
                if found_at >= 1 {
                    open.truncate(found_at as usize);
                }
            }
        } else if c.is_ascii_alphabetic() {
            let mut j = at + 1;
            while j < size && is_name_byte(data[j]) {
                j += 1;
            }
            let name = slice(data, at + 1, j).to_lowercase();
            let mut names: Vec<String> = Vec::new();
            let mut values: Vec<String> = Vec::new();
            let mut self_closed = false;
            let mut cut_off = false;
            loop {
                while j < size && is_white(data[j]) {
                    j += 1;
                }
                if j >= size {
                    cut_off = true;
                    break;
                }
                if data[j] == 62 {
                    j += 1;
                    break;
                }
                if data[j] == 47 {
                    self_closed = true;
                    j += 1;
                    continue;
                }
                self_closed = false;
                let name_start = j;
                while j < size
                    && !(is_white(data[j]) || data[j] == 61 || data[j] == 62 || data[j] == 47)
                {
                    j += 1;
                }
                if j == name_start {
                    j += 1;
                    continue;
                }
                let attribute = slice(data, name_start, j).to_lowercase();
                while j < size && is_white(data[j]) {
                    j += 1;
                }
                let mut value = String::new();
                if j < size && data[j] == 61 {
                    j += 1;
                    while j < size && is_white(data[j]) {
                        j += 1;
                    }
                    if j < size && (data[j] == 34 || data[j] == 39) {
                        let quote = data[j];
                        let value_start = j + 1;
                        j = value_start;
                        while j < size && data[j] != quote {
                            j += 1;
                        }
                        value = decode(&slice(data, value_start, j));
                        if j < size {
                            j += 1;
                        }
                    } else {
                        let value_start = j;
                        while j < size && !(is_white(data[j]) || data[j] == 62) {
                            j += 1;
                        }
                        value = decode(&slice(data, value_start, j));
                    }
                }
                if names.len() < 256 && !names.contains(&attribute) {
                    names.push(attribute);
                    values.push(value);
                }
            }
            at = j;
            if cut_off {
                // A start tag cut off by the end of the page is dropped.
                continue;
            }
            if matches!(name.as_str(), "html" | "head" | "body") {
                // Here these are not nodes at all; one that is not the document's own is counted.
                let own = match name.as_str() {
                    "html" => !html_seen && !content_seen && !head_seen && !body_seen,
                    "head" => !content_seen && !head_seen && !body_seen,
                    _ => !content_seen && !body_seen,
                };
                match name.as_str() {
                    "html" => html_seen = true,
                    "head" => head_seen = true,
                    _ => body_seen = true,
                }
                if !own {
                    misplaced += 1;
                }
                continue;
            }
            if !(body_seen
                || matches!(
                    name.as_str(),
                    "title" | "meta" | "link" | "base" | "script" | "style"
                ))
            {
                content_seen = true;
            }
            // Open elements this start tag ends.
            while open.len() > 1
                && closes(
                    tree.tag[*open.last().expect("the document is open")].as_str(),
                    &name,
                )
            {
                open.pop();
            }
            if tree.tag.len() >= max_nodes {
                return Err(format!("more than {max_nodes} nodes"));
            }
            let top = *open.last().expect("the document is open");
            let id = tree.push_node(&name, String::new(), top, Some((names, values)));
            if !(is_void(&name) || self_closed) {
                if open.len() >= MAX_DEPTH {
                    return Err("elements nested deeper than 512".into());
                }
                open.push(id);
                if name == "script" || name == "style" {
                    // Raw text up to the matching end tag, kept as the text of the element (lxml's `text_content`
                    // holds a script's text; a style is left out later when hidden parts are).
                    let mut scan_from = at;
                    let text_from = at;
                    loop {
                        match find(data, b"</", scan_from) {
                            None => {
                                at = size;
                                break;
                            }
                            Some(probe) => {
                                let probe_name =
                                    slice(data, probe + 2, (probe + 2 + name.len()).min(size))
                                        .to_lowercase();
                                if probe_name == name {
                                    at = probe;
                                    break;
                                }
                                scan_from = probe + 2;
                            }
                        }
                    }
                    if at > text_from {
                        if tree.tag.len() >= max_nodes {
                            return Err(format!("more than {max_nodes} nodes"));
                        }
                        tree.push_node("#text", slice(data, text_from, at), id, None);
                    }
                    open.pop();
                    at = find(data, b">", at).map_or(size, |close| close + 1);
                }
            }
        } else {
            // A `<` that starts nothing is text.
            let top = *open.last().expect("the document is open");
            let last = tree.last[top];
            if last >= 0 && tree.tag[last as usize] == "#text" {
                tree.text[last as usize].push('<');
            } else {
                if tree.tag.len() >= max_nodes {
                    return Err(format!("more than {max_nodes} nodes"));
                }
                tree.push_node("#text", "<".into(), top, None);
            }
            at += 1;
        }
    }
    Ok(tree)
}
