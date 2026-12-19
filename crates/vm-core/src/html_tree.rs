//! The tolerant HTML tree reader behind the frames package's `read_html` (artifact format 115): the
//! tokenizer and tree builder the package had in Guion, with the same results, as one pass over
//! the bytes. It keeps a tree of parallel lists indexed by node number (node 0 is the document).

/// The most nodes a page may have.
const MAX_NODES: usize = 20_000_000;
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

fn entity(name: &str) -> Option<&'static str> {
    match name {
        "amp" => Some("&"),
        "lt" => Some("<"),
        "gt" => Some(">"),
        "quot" => Some("\""),
        "apos" => Some("'"),
        "nbsp" => Some("\u{a0}"),
        "copy" => Some("\u{a9}"),
        "reg" => Some("\u{ae}"),
        "trade" => Some("\u{2122}"),
        "hellip" => Some("\u{2026}"),
        "mdash" => Some("\u{2014}"),
        "ndash" => Some("\u{2013}"),
        "lsquo" => Some("\u{2018}"),
        "rsquo" => Some("\u{2019}"),
        "ldquo" => Some("\u{201c}"),
        "rdquo" => Some("\u{201d}"),
        "bull" => Some("\u{2022}"),
        "middot" => Some("\u{b7}"),
        "euro" => Some("\u{20ac}"),
        "pound" => Some("\u{a3}"),
        "yen" => Some("\u{a5}"),
        "cent" => Some("\u{a2}"),
        "sect" => Some("\u{a7}"),
        "deg" => Some("\u{b0}"),
        "plusmn" => Some("\u{b1}"),
        "times" => Some("\u{d7}"),
        "divide" => Some("\u{f7}"),
        "laquo" => Some("\u{ab}"),
        "raquo" => Some("\u{bb}"),
        "para" => Some("\u{b6}"),
        "frac12" => Some("\u{bd}"),
        "frac14" => Some("\u{bc}"),
        "frac34" => Some("\u{be}"),
        "sup2" => Some("\u{b2}"),
        "sup3" => Some("\u{b3}"),
        "micro" => Some("\u{b5}"),
        "larr" => Some("\u{2190}"),
        "rarr" => Some("\u{2192}"),
        "uarr" => Some("\u{2191}"),
        "darr" => Some("\u{2193}"),
        "ensp" => Some("\u{2002}"),
        "emsp" => Some("\u{2003}"),
        "thinsp" => Some("\u{2009}"),
        "zwj" => Some("\u{200d}"),
        "zwnj" => Some("\u{200c}"),
        "shy" => Some("\u{ad}"),
        "iexcl" => Some("\u{a1}"),
        "iquest" => Some("\u{bf}"),
        "eacute" => Some("\u{e9}"),
        "egrave" => Some("\u{e8}"),
        "agrave" => Some("\u{e0}"),
        "aacute" => Some("\u{e1}"),
        "ntilde" => Some("\u{f1}"),
        "uuml" => Some("\u{fc}"),
        "ouml" => Some("\u{f6}"),
        "auml" => Some("\u{e4}"),
        "szlig" => Some("\u{df}"),
        "ccedil" => Some("\u{e7}"),
        "minus" => Some("\u{2212}"),
        "infin" => Some("\u{221e}"),
        "ne" => Some("\u{2260}"),
        "le" => Some("\u{2264}"),
        "ge" => Some("\u{2265}"),
        _ => None,
    }
}

/// The text with its character references replaced; an unknown or unfinished one stays as written.
pub fn decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while at < text.len() {
        let Some(found) = text[at..].find('&') else {
            out.push_str(&text[at..]);
            break;
        };
        let amp = at + found;
        out.push_str(&text[at..amp]);
        let semi = text[amp..].find(';').map(|offset| amp + offset);
        let Some(semi) = semi.filter(|semi| text[amp..*semi].chars().count() <= 32) else {
            out.push('&');
            at = amp + 1;
            continue;
        };
        let body = &text[amp + 1..semi];
        let replaced: Option<String> = if let Some(number) = body.strip_prefix('#') {
            let code = if let Some(hex) = number.strip_prefix(['x', 'X']) {
                i64::from_str_radix(hex, 16).ok()
            } else {
                number.parse::<i64>().ok()
            };
            code.filter(|code| *code > 0 && *code <= 1_114_111 && !(55_296..=57_343).contains(code))
                .and_then(|code| char::from_u32(code as u32))
                .map(|c| c.to_string())
        } else {
            entity(body).map(str::to_owned)
        };
        match replaced {
            Some(found) => {
                out.push_str(&found);
                at = semi + 1;
            }
            None => {
                out.push('&');
                at = amp + 1;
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

/// Parses a page. An `Err` is a limit: more than 20,000,000 nodes, or nesting past 512 elements.
pub fn parse(data: &[u8]) -> Result<Tree, String> {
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
    while at < size {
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
                    if tree.tag.len() >= MAX_NODES {
                        return Err("more than 20000000 nodes".into());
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
                        if tree.tag.len() >= MAX_NODES {
                            return Err("more than 20000000 nodes".into());
                        }
                        let id = tree.push_node("tr", String::new(), top, None);
                        open.push(id);
                    }
                }
            }
            if tree.tag.len() >= MAX_NODES {
                return Err("more than 20000000 nodes".into());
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
            }
            at += 1;
        }
    }
    Ok(tree)
}
