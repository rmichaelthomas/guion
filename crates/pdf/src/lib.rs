//! Guion's PDF reader: what a PDF says, not how it looks. Pages, their sizes, their text with
//! positions in reading order, the outline, the document information and XMP metadata.
//!
//! A damaged or hostile file is an error or a bounded result: references that loop, forms that
//! draw themselves, and streams that expand without end stop at [`Limits`].

#[rustfmt::skip]
mod cidmaps;
mod cmap;
mod content;
mod crypt;
mod file;
mod filter;
mod font;
mod layout;
mod metrics;
mod object;
mod structure;
mod truetype;

use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use content::{text_string, Interpreter, Placed, Shared};
use file::File;
use object::{Dict, Object};

pub use font::glyph_text;
pub use layout::Run;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Error {
    pub code: &'static str,
    pub message: String,
}

impl Error {
    fn format(message: &str) -> Error {
        Error {
            code: "E_PDF_READ",
            message: message.to_owned(),
        }
    }

    fn unsupported(message: &str) -> Error {
        Error {
            code: "E_PDF_UNSUPPORTED",
            message: message.to_owned(),
        }
    }

    fn password(message: &str) -> Error {
        Error {
            code: "E_PDF_PASSWORD",
            message: message.to_owned(),
        }
    }

    fn limit(what: &str) -> Error {
        Error {
            code: "E_PDF_LIMIT",
            message: format!("the file needs more {what} than the limits allow"),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    /// The file.
    pub max_bytes: usize,
    /// All streams decoded while reading, together.
    pub max_decoded_bytes: usize,
    pub max_objects: usize,
    pub max_pages: usize,
    pub max_glyphs: usize,
    pub max_operations: usize,
    /// All text returned.
    pub max_text_bytes: usize,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            max_bytes: 512 << 20,
            max_decoded_bytes: 1 << 30,
            max_objects: 2_000_000,
            max_pages: 100_000,
            max_glyphs: 10_000_000,
            max_operations: 100_000_000,
            max_text_bytes: 128 << 20,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Options {
    pub password: Vec<u8>,
    /// Read page text.
    pub text: bool,
    /// Keep positioned runs.
    pub runs: bool,
    pub outline: bool,
    /// The first page to read text from, counted from 0, and how many (0: the rest).
    pub first: usize,
    pub count: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Page {
    /// Counted from 1.
    pub number: usize,
    /// The displayed size in points, after rotation.
    pub width: f64,
    pub height: f64,
    pub rotation: i64,
    pub text: String,
    pub runs: Vec<Run>,
}

#[derive(Clone, Debug, Default)]
pub struct Bookmark {
    pub title: String,
    /// 1 for the top level.
    pub level: usize,
    /// Counted from 1; 0 when it leads nowhere in this file.
    pub page: usize,
}

#[derive(Clone, Debug, Default)]
pub struct Document {
    pub version: String,
    pub encrypted: bool,
    pub page_count: usize,
    /// The pages asked for.
    pub pages: Vec<Page>,
    pub info: Vec<(String, String)>,
    pub xmp: String,
    pub outline: Vec<Bookmark>,
    /// Font names; [`Run::font`] indexes them.
    pub fonts: Vec<String>,
}

struct PageNode {
    reference: Option<u32>,
    dict: Rc<Dict>,
    resources: Dict,
    media: [f64; 4],
    crop: Option<[f64; 4]>,
    rotate: i64,
}

fn rectangle(file: &File, object: &Object) -> Option<[f64; 4]> {
    let resolved = file.resolve(object);
    let items = resolved.as_array()?;
    if items.len() < 4 {
        return None;
    }
    let mut out = [0.0; 4];
    for (slot, item) in out.iter_mut().zip(items) {
        *slot = file.resolve(item).as_number()?.clamp(-1e7, 1e7);
    }
    Some([
        out[0].min(out[2]),
        out[1].min(out[3]),
        out[0].max(out[2]),
        out[1].max(out[3]),
    ])
}

/// The leaves of the page tree, with what each inherits.
fn page_tree(file: &File, root: &Dict) -> Result<Vec<PageNode>, Error> {
    #[derive(Clone)]
    struct Inherited {
        resources: Object,
        media: Object,
        crop: Object,
        rotate: Object,
    }
    let mut pages = Vec::new();
    let start = Inherited {
        resources: Object::Null,
        media: Object::Null,
        crop: Object::Null,
        rotate: Object::Null,
    };
    let mut work = vec![(root.get("Pages").clone(), start)];
    let mut seen = HashSet::new();
    let mut visited = 0usize;
    while let Some((entry, mut inherited)) = work.pop() {
        visited += 1;
        if visited > file.limits.max_pages.saturating_mul(2) {
            return Err(Error::limit("pages"));
        }
        let reference = match entry {
            Object::Ref(n, _) => {
                if !seen.insert(n) {
                    continue;
                }
                Some(n)
            }
            _ => None,
        };
        let Object::Dict(dict) = file.resolve(&entry) else {
            continue;
        };
        for (key, slot) in [
            ("Resources", &mut inherited.resources),
            ("MediaBox", &mut inherited.media),
            ("CropBox", &mut inherited.crop),
            ("Rotate", &mut inherited.rotate),
        ] {
            if dict.get(key) != &Object::Null {
                *slot = dict.get(key).clone();
            }
        }
        let kids = file.resolve_key(&dict, "Kids");
        if let Some(kids) = kids.as_array() {
            if work.len().saturating_add(kids.len()) > file.limits.max_pages.saturating_mul(2) {
                return Err(Error::limit("pages"));
            }
            for kid in kids.iter().rev() {
                work.push((kid.clone(), inherited.clone()));
            }
            continue;
        }
        if dict.get("Type").as_name() == Some("Pages") {
            continue;
        }
        if pages.len() >= file.limits.max_pages {
            return Err(Error::limit("pages"));
        }
        let resources = file.resolve(&inherited.resources);
        pages.push(PageNode {
            reference,
            resources: resources.as_dict().cloned().unwrap_or_default(),
            media: rectangle(file, &inherited.media).unwrap_or([0.0, 0.0, 612.0, 792.0]),
            crop: rectangle(file, &inherited.crop),
            rotate: file
                .resolve(&inherited.rotate)
                .as_int()
                .unwrap_or(0)
                .rem_euclid(360),
            dict,
        });
    }
    Ok(pages)
}

/// The visible box: the crop box within the media box.
fn visible(page: &PageNode) -> [f64; 4] {
    let media = page.media;
    let Some(crop) = page.crop else {
        return media;
    };
    let cut = [
        crop[0].max(media[0]),
        crop[1].max(media[1]),
        crop[2].min(media[2]),
        crop[3].min(media[3]),
    ];
    if cut[2] > cut[0] && cut[3] > cut[1] {
        cut
    } else {
        media
    }
}

fn read_page(
    file: &File,
    shared: &mut Shared,
    node: &PageNode,
    page: &mut Page,
    keep_runs: bool,
    order: &structure::Order,
) -> Result<(), Error> {
    let contents = file.resolve_key(&node.dict, "Contents");
    let mut content = Vec::new();
    match &contents {
        Object::Array(items) => {
            for item in items.iter() {
                if let Some(data) = file.data_of(item) {
                    content.extend_from_slice(&data);
                    content.push(b'\n');
                }
                file.check()?;
            }
        }
        Object::Stream(stream) => content = file.stream_data(stream),
        _ => {}
    }
    file.check()?;
    let mut interpreter = Interpreter::new(file, shared);
    interpreter.run(&content, &node.resources)?;
    let mut glyphs = std::mem::take(&mut interpreter.out);
    file.check()?;
    // Into the page as shown: the visible box's corner at the origin, rotation applied.
    let [x0, y0, x1, y1] = visible(node);
    let (w, h) = (x1 - x0, y1 - y0);
    let turn = |x: f64, y: f64| {
        let (x, y) = (x - x0, y - y0);
        match node.rotate {
            90 => (y, w - x),
            180 => (w - x, h - y),
            270 => (h - y, x),
            _ => (x, y),
        }
    };
    let slack = 2.0;
    glyphs.retain(|g: &Placed| {
        g.x >= x0 - slack && g.x <= x1 + slack && g.y >= y0 - slack && g.y <= y1 + slack
    });
    for glyph in &mut glyphs {
        (glyph.x, glyph.y) = turn(glyph.x, glyph.y);
        (glyph.end_x, glyph.end_y) = turn(glyph.end_x, glyph.end_y);
    }
    let blocks = node.reference.and_then(|number| order.get(&number));
    let (text, runs) = layout::read(&glyphs, blocks);
    page.text = text;
    if keep_runs {
        page.runs = runs;
    }
    Ok(())
}

fn information(file: &File) -> Vec<(String, String)> {
    let info = file.resolve_key(&file.trailer, "Info");
    let Some(info) = info.as_dict() else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> = Vec::new();
    for (key, _) in info.0.iter().take(256) {
        if out.iter().any(|(k, _)| k == &**key) {
            continue;
        }
        let value = match file.resolve_key(info, key) {
            Object::String(s) => text_string(&s[..s.len().min(65_536)]),
            Object::Name(n) => n.to_string(),
            _ => continue,
        };
        out.push((key.to_string(), value));
    }
    out
}

fn metadata(file: &File, root: &Dict) -> String {
    match file.data_of(root.get("Metadata")) {
        Some(data) => match data.strip_prefix(&[0xFE, 0xFF]) {
            Some(_) => text_string(&data),
            None => String::from_utf8_lossy(&data).into_owned(),
        },
        None => String::new(),
    }
}

/// The entry for `key` in a name tree.
fn named(file: &File, tree: &Object, key: &[u8]) -> Object {
    let mut work = vec![tree.clone()];
    let mut seen = HashSet::new();
    while let Some(node) = work.pop() {
        if let Object::Ref(n, _) = node {
            if !seen.insert(n) {
                continue;
            }
        }
        let resolved = file.resolve(&node);
        let Some(dict) = resolved.as_dict() else {
            continue;
        };
        if let Some(names) = file.resolve_key(dict, "Names").as_array() {
            for pair in names.chunks_exact(2) {
                if file.resolve(&pair[0]).as_string() == Some(key) {
                    return pair[1].clone();
                }
            }
        }
        if let Some(kids) = file.resolve_key(dict, "Kids").as_array() {
            if seen.len() < 100_000 {
                work.extend(kids.iter().cloned());
            }
        }
    }
    Object::Null
}

fn outline(file: &File, root: &Dict, pages: &[PageNode]) -> Vec<Bookmark> {
    let numbers: HashMap<u32, usize> = pages
        .iter()
        .enumerate()
        .filter_map(|(i, p)| Some((p.reference?, i + 1)))
        .collect();
    let destinations = file.resolve_key(root, "Dests");
    let names = file.resolve_key(root, "Names");
    let tree = names
        .as_dict()
        .map(|n| n.get("Dests").clone())
        .unwrap_or(Object::Null);
    // Named destinations are looked up once each.
    let mut found: HashMap<Vec<u8>, Object> = HashMap::new();
    let mut page_of = |destination: Object| -> usize {
        let mut current = file.resolve(&destination);
        for _ in 0..4 {
            current = match &current {
                Object::Name(name) => destinations
                    .as_dict()
                    .map(|d| file.resolve_key(d, name))
                    .unwrap_or(Object::Null),
                Object::String(key) => {
                    let key = key.to_vec();
                    if found.len() > 10_000 && !found.contains_key(&key) {
                        return 0;
                    }
                    let entry = found
                        .entry(key.clone())
                        .or_insert_with(|| named(file, &tree, &key))
                        .clone();
                    file.resolve(&entry)
                }
                Object::Dict(d) => file.resolve_key(d, "D"),
                Object::Array(items) => {
                    return match items.first() {
                        Some(Object::Ref(n, _)) => numbers.get(n).copied().unwrap_or(0),
                        _ => 0,
                    };
                }
                _ => return 0,
            };
        }
        0
    };
    let mut out = Vec::new();
    let top = file.resolve_key(root, "Outlines");
    let Some(top) = top.as_dict() else {
        return out;
    };
    let mut seen = HashSet::new();
    let mut work = vec![(top.get("First").clone(), 1usize)];
    while let Some((entry, level)) = work.pop() {
        let Object::Ref(n, _) = entry else {
            continue;
        };
        if !seen.insert(n) || out.len() >= 100_000 {
            continue;
        }
        let item = file.resolve(&entry);
        let Some(item) = item.as_dict() else {
            continue;
        };
        let title = file
            .resolve_key(item, "Title")
            .as_string()
            .map(|s| text_string(&s[..s.len().min(4096)]))
            .unwrap_or_default();
        let mut destination = item.get("Dest").clone();
        if destination == Object::Null {
            let action = file.resolve_key(item, "A");
            if let Some(action) = action.as_dict() {
                if action.get("S").as_name() == Some("GoTo") {
                    destination = action.get("D").clone();
                }
            }
        }
        out.push(Bookmark {
            title,
            level,
            page: page_of(destination),
        });
        // The next sibling waits under the children.
        work.push((item.get("Next").clone(), level));
        if level < 64 {
            work.push((item.get("First").clone(), level + 1));
        }
    }
    out
}

/// Reads `data` as far as `options` asks.
pub fn read(data: &[u8], options: &Options, limits: Limits) -> Result<Document, Error> {
    if data.len() > limits.max_bytes {
        return Err(Error::limit("bytes (max_bytes)"));
    }
    let file = File::open(data, &options.password, limits)?;
    let root = file.resolve_key(&file.trailer, "Root");
    let root = root
        .as_dict()
        .ok_or_else(|| Error::format("the file has no document catalog"))?;
    let nodes = page_tree(&file, root)?;
    let mut shared = Shared::default();
    let mut document = Document {
        version: file.version(),
        encrypted: file.encrypted(),
        page_count: nodes.len(),
        info: information(&file),
        xmp: metadata(&file, root),
        ..Document::default()
    };
    // A catalog may name a later version than the header.
    if let Some(version) = root.get("Version").as_name() {
        if version > document.version.as_str() {
            document.version = version.to_owned();
        }
    }
    if options.outline {
        document.outline = outline(&file, root, &nodes);
    }
    let end = match options.count {
        0 => nodes.len(),
        count => options.first.saturating_add(count).min(nodes.len()),
    };
    let mut held = 0usize;
    let order = if options.text || options.runs {
        structure::read(&file, root)
    } else {
        structure::Order::new()
    };
    for (at, node) in nodes.iter().enumerate().take(end).skip(options.first) {
        let [x0, y0, x1, y1] = visible(node);
        let (mut width, mut height) = (x1 - x0, y1 - y0);
        if node.rotate % 180 == 90 {
            std::mem::swap(&mut width, &mut height);
        }
        let mut page = Page {
            number: at + 1,
            width,
            height,
            rotation: node.rotate,
            ..Page::default()
        };
        if options.text || options.runs {
            read_page(&file, &mut shared, node, &mut page, options.runs, &order)?;
            held += page.text.len();
            if held > limits.max_text_bytes {
                return Err(Error::limit("text"));
            }
        }
        document.pages.push(page);
    }
    file.check()?;
    document.fonts = shared.names;
    Ok(document)
}
