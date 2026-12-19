//! The tolerant HTML tree reader behind the frames package's `read_html` (artifact format 115): the
//! tokenizer and tree builder the package had in Guion, with the same results, as one pass over
//! the bytes. It keeps a tree of parallel lists indexed by node number (node 0 is the document).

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

fn is_block(tag: &str) -> bool {
    matches!(
        tag,
        "p" | "div"
            | "ul"
            | "ol"
            | "table"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "pre"
            | "form"
            | "blockquote"
            | "dl"
            | "hr"
            | "address"
            | "fieldset"
            | "section"
            | "article"
            | "header"
            | "footer"
            | "nav"
            | "aside"
            | "main"
    )
}

fn is_section(tag: &str) -> bool {
    matches!(tag, "thead" | "tbody" | "tfoot")
}

fn is_cell(tag: &str) -> bool {
    matches!(tag, "td" | "th")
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
        0 => None,
        128..=159 => char::from_u32(CP1252[(code - 128) as usize]),
        _ => char::from_u32(code),
    }
}

/// The value of a name written with its `;` (`amp;`) or, for the legacy names, without it.
fn named(name: &str) -> Option<&'static str> {
    crate::html_entities::ENTITIES
        .binary_search_by(|(known, _)| (*known).cmp(name))
        .ok()
        .map(|at| crate::html_entities::ENTITIES[at].1)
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
            while end < bytes.len() && end - digits_at < 8 && (bytes[end] as char).is_digit(radix) {
                end += 1;
            }
            if end > digits_at {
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

    /// Adds `chunk` as text under `top`, joining a text node that is already the last child.
    fn add_text(&mut self, top: usize, chunk: String) {
        let last = self.last[top];
        if last >= 0 && self.tag[last as usize] == "#text" {
            self.text[last as usize].push_str(&chunk);
        } else {
            self.push_node("#text", chunk, top, None);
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
            let skip = chunk.trim().is_empty()
                && (matches!(
                    top_tag,
                    "table" | "tr" | "html" | "head" | "#document" | "colgroup"
                ) || is_section(top_tag));
            if !skip {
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
                at = find(data, b"-->", at + 4).map_or(size, |close| close + 3);
            } else if at + 8 < size && &data[at + 2..at + 9] == b"[CDATA[" {
                let (inner, next) = match find(data, b"]]>", at + 9) {
                    None => (slice(data, at + 9, size), size),
                    Some(close) => (slice(data, at + 9, close), close + 3),
                };
                at = next;
                if !inner.is_empty() {
                    let top = *open.last().expect("the document is open");
                    tree.add_text(top, inner);
                }
            } else {
                at = find(data, b">", at + 2).map_or(size, |close| close + 1);
            }
        } else if c == 63 {
            at = find(data, b">", at + 2).map_or(size, |close| close + 1);
        } else if c == 47 {
            let mut j = at + 2;
            while j < size && is_name_byte(data[j]) {
                j += 1;
            }
            let name = slice(data, at + 2, j).to_lowercase();
            at = find(data, b">", j).map_or(size, |close| close + 1);
            if !name.is_empty() {
                let mut k = open.len() as i64 - 1;
                let mut found_at: i64 = -1;
                while k >= 1 {
                    let t = tree.tag[open[k as usize]].as_str();
                    if t == name {
                        found_at = k;
                        break;
                    }
                    // A table, or a cell or caption this end tag is not about, bounds the search.
                    let bounded = (t == "table" && name != "table")
                        || ((t == "td" || t == "th" || t == "caption")
                            && !(is_cell(&name)
                                || name == "tr"
                                || is_section(&name)
                                || name == "caption"
                                || name == "table"
                                || name == "colgroup"));
                    if bounded {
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
            loop {
                while j < size && is_white(data[j]) {
                    j += 1;
                }
                if j >= size {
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
            // Implied end tags before this start tag.
            loop {
                let top = *open.last().expect("the document is open");
                let top_tag = tree.tag[top].as_str();
                let mut closing = false;
                if open.len() > 1 {
                    closing = (top_tag == "p" && is_block(&name))
                        || (top_tag == "li" && name == "li")
                        || ((top_tag == "dt" || top_tag == "dd") && (name == "dt" || name == "dd"))
                        || (top_tag == "option" && (name == "option" || name == "optgroup"))
                        || (top_tag == "caption"
                            && (is_section(&name)
                                || name == "tr"
                                || is_cell(&name)
                                || name == "caption"))
                        || (top_tag == "colgroup" && name != "col");
                    if closing {
                        open.pop();
                    }
                }
                if !closing {
                    break;
                }
            }
            if is_cell(&name) || name == "tr" || is_section(&name) {
                let mut k = open.len() as i64 - 1;
                let mut cut: i64 = -1;
                while k >= 1 {
                    let t = tree.tag[open[k as usize]].as_str();
                    if t == "table" {
                        break;
                    } else if is_cell(t) {
                        if is_cell(&name) || name == "tr" || is_section(&name) {
                            cut = k;
                        }
                    } else if t == "tr" {
                        if name == "tr" || is_section(&name) {
                            cut = k;
                        }
                    } else if is_section(t) && is_section(&name) {
                        cut = k;
                    }
                    k -= 1;
                }
                if cut >= 1 {
                    open.truncate(cut as usize);
                }
                if is_cell(&name) {
                    let top = *open.last().expect("the document is open");
                    let top_tag = tree.tag[top].as_str();
                    if top_tag == "table" || is_section(top_tag) {
                        if tree.tag.len() >= max_nodes {
                            return Err(format!("more than {max_nodes} nodes"));
                        }
                        let id = tree.push_node("tr", String::new(), top, None);
                        open.push(id);
                    }
                }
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
                    // Raw text up to the matching end tag; it is read and dropped.
                    let mut scan_from = at;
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
