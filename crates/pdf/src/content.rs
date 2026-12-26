//! The content stream interpreter (ISO 32000 8 and 9): the text operators, the graphics state
//! that places them, form XObjects and marked content. It keeps what each glyph says and where it
//! is; nothing is drawn.

use std::collections::HashMap;
use std::rc::Rc;

use crate::file::File;
use crate::font::Font;
use crate::object::{is_space, Dict, Object, Parser, Token};
use crate::Error;

const MAX_STATES: usize = 512;
const MAX_FORMS: usize = 16;

/// One placed glyph, in the page's default user space.
#[derive(Clone, Debug)]
pub struct Placed {
    pub text: String,
    /// The origin on the baseline.
    pub x: f64,
    pub y: f64,
    /// Where the glyph's own width ends.
    pub end_x: f64,
    pub end_y: f64,
    /// The font size as it appears.
    pub size: f64,
    /// The index of the font's name.
    pub font: usize,
    /// The marked-content identifier it was drawn under, or -1.
    pub mcid: i64,
}

type Matrix = [f64; 6];

const IDENTITY: Matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    [
        a[0] * b[0] + a[1] * b[2],
        a[0] * b[1] + a[1] * b[3],
        a[2] * b[0] + a[3] * b[2],
        a[2] * b[1] + a[3] * b[3],
        a[4] * b[0] + a[5] * b[2] + b[4],
        a[4] * b[1] + a[5] * b[3] + b[5],
    ]
}

fn apply(m: &Matrix, x: f64, y: f64) -> (f64, f64) {
    (m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5])
}

#[derive(Clone)]
struct State {
    ctm: Matrix,
    char_space: f64,
    word_space: f64,
    scale: f64,
    leading: f64,
    rise: f64,
    size: f64,
    font: Option<(Rc<Font>, usize)>,
}

/// What is shared by every page: the fonts already read, and the work done.
#[derive(Default)]
pub struct Shared {
    fonts: HashMap<(u32, u16), (Rc<Font>, usize)>,
    pub names: Vec<String>,
    name_ids: HashMap<String, usize>,
    pub operations: usize,
    pub glyphs: usize,
    pub text_bytes: usize,
}

impl Shared {
    fn name_id(&mut self, name: &str) -> usize {
        if let Some(&id) = self.name_ids.get(name) {
            return id;
        }
        self.names.push(name.to_owned());
        self.name_ids.insert(name.to_owned(), self.names.len() - 1);
        self.names.len() - 1
    }
}

struct Marked {
    actual: Option<String>,
    start: usize,
    mcid: i64,
}

pub struct Interpreter<'f, 'd> {
    file: &'f File<'d>,
    shared: &'f mut Shared,
    pub out: Vec<Placed>,
    marks: Vec<Marked>,
    forms: Vec<u32>,
}

/// A PDF text string: UTF-16BE or UTF-8 after its byte order mark, else PDFDocEncoding.
pub fn text_string(bytes: &[u8]) -> String {
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        let units = rest
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]));
        return char::decode_utf16(units)
            .map(|c| c.unwrap_or('\u{FFFD}'))
            .collect();
    }
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(rest).into_owned();
    }
    // PDFDocEncoding is Latin-1 but for these ranges (ISO 32000 D.3).
    const LOW: [char; 8] = ['˘', 'ˇ', 'ˆ', '˙', '˝', '˛', '˚', '˜'];
    const HIGH: [char; 33] = [
        '•', '†', '‡', '…', '—', '–', 'ƒ', '⁄', '‹', '›', '−', '‰', '„', '“', '”', '‘', '’', '‚',
        '™', 'ﬁ', 'ﬂ', 'Ł', 'Œ', 'Š', 'Ÿ', 'Ž', 'ı', 'ł', 'œ', 'š', 'ž', '\u{FFFD}', '€',
    ];
    bytes
        .iter()
        .map(|&b| match b {
            0x18..=0x1F => LOW[usize::from(b - 0x18)],
            0x80..=0xA0 => HIGH[usize::from(b - 0x80)],
            _ => char::from(b),
        })
        .collect()
}

impl<'f, 'd> Interpreter<'f, 'd> {
    pub fn new(file: &'f File<'d>, shared: &'f mut Shared) -> Interpreter<'f, 'd> {
        Interpreter {
            file,
            shared,
            out: Vec::new(),
            marks: Vec::new(),
            forms: Vec::new(),
        }
    }

    fn font(&mut self, resources: &Dict, name: &str) -> (Rc<Font>, usize) {
        let fonts = self.file.resolve_key(resources, "Font");
        let entry = fonts.as_dict().map(|f| f.get(name).clone());
        self.font_of(entry.unwrap_or(Object::Null))
    }

    fn font_of(&mut self, entry: Object) -> (Rc<Font>, usize) {
        let key = match entry {
            Object::Ref(n, g) => Some((n, g)),
            _ => None,
        };
        if let Some(found) = key.and_then(|k| self.shared.fonts.get(&k)) {
            return found.clone();
        }
        let resolved = self.file.resolve(&entry);
        let font = match resolved.as_dict() {
            Some(dict) => Font::load(self.file, dict),
            None => Font::missing(),
        };
        let id = self.shared.name_id(&font.name);
        let loaded = (Rc::new(font), id);
        if let Some(key) = key {
            self.shared.fonts.insert(key, loaded.clone());
        }
        loaded
    }

    /// Runs a page's content.
    pub fn run(&mut self, content: &[u8], resources: &Dict) -> Result<(), Error> {
        let state = State {
            ctm: IDENTITY,
            char_space: 0.0,
            word_space: 0.0,
            scale: 1.0,
            leading: 0.0,
            rise: 0.0,
            size: 0.0,
            font: None,
        };
        self.execute(content, resources, state)?;
        while !self.marks.is_empty() {
            self.end_marked();
        }
        Ok(())
    }

    fn end_marked(&mut self) {
        let Some(mark) = self.marks.pop() else {
            return;
        };
        let Some(actual) = mark.actual else {
            return;
        };
        if mark.start >= self.out.len() {
            return;
        }
        // The replacement text stands where the glyphs it replaces stood.
        let last = self.out[self.out.len() - 1].clone();
        self.out.truncate(mark.start + 1);
        let first = &mut self.out[mark.start];
        first.text = actual;
        first.end_x = last.end_x;
        first.end_y = last.end_y;
    }

    fn execute(&mut self, content: &[u8], resources: &Dict, mut state: State) -> Result<(), Error> {
        let mut parser = Parser::new(content, 0);
        parser.references = false;
        let mut operands: Vec<Object> = Vec::new();
        let mut stack: Vec<State> = Vec::new();
        let mut text = IDENTITY;
        let mut line = IDENTITY;
        loop {
            let word = match parser.token(0) {
                Token::End => break,
                Token::Value(value) => {
                    if operands.len() < 1024 {
                        operands.push(value);
                    }
                    continue;
                }
                Token::Word(word) => word,
            };
            self.shared.operations += 1;
            if self.shared.operations > self.file.limits.max_operations {
                return Err(Error::limit("content operators"));
            }
            let n = operands.len();
            let number = |from_end: usize| {
                n.checked_sub(from_end)
                    .and_then(|i| operands[i].as_number())
                    .unwrap_or(0.0)
            };
            let matrix = || {
                [
                    number(6),
                    number(5),
                    number(4),
                    number(3),
                    number(2),
                    number(1),
                ]
            };
            match word {
                b"q" => {
                    if stack.len() < MAX_STATES {
                        stack.push(state.clone());
                    }
                }
                b"Q" => {
                    if let Some(saved) = stack.pop() {
                        state = saved;
                    }
                }
                b"cm" => state.ctm = multiply(&matrix(), &state.ctm),
                b"BT" => {
                    text = IDENTITY;
                    line = IDENTITY;
                }
                b"Tc" => state.char_space = number(1),
                b"Tw" => state.word_space = number(1),
                b"Tz" => state.scale = number(1) / 100.0,
                b"TL" => state.leading = number(1),
                b"Ts" => state.rise = number(1),
                b"Tf" => {
                    let name = n
                        .checked_sub(2)
                        .and_then(|i| operands[i].as_name())
                        .unwrap_or("")
                        .to_owned();
                    state.size = number(1);
                    state.font = Some(self.font(resources, &name));
                }
                b"Td" | b"TD" => {
                    let (tx, ty) = (number(2), number(1));
                    if word == b"TD" {
                        state.leading = -ty;
                    }
                    line = multiply(&[1.0, 0.0, 0.0, 1.0, tx, ty], &line);
                    text = line;
                }
                b"Tm" => {
                    line = matrix();
                    text = line;
                }
                b"T*" => {
                    line = multiply(&[1.0, 0.0, 0.0, 1.0, 0.0, -state.leading], &line);
                    text = line;
                }
                b"Tj" => {
                    if let Some(s) = operands.last().and_then(Object::as_string) {
                        self.show(s, &state, &mut text)?;
                    }
                }
                b"'" | b"\"" => {
                    if word == b"\"" {
                        state.word_space = number(3);
                        state.char_space = number(2);
                    }
                    line = multiply(&[1.0, 0.0, 0.0, 1.0, 0.0, -state.leading], &line);
                    text = line;
                    if let Some(s) = operands.last().and_then(Object::as_string) {
                        self.show(s, &state, &mut text)?;
                    }
                }
                b"TJ" => {
                    if let Some(items) = operands.last().and_then(Object::as_array) {
                        for item in items {
                            match item {
                                Object::String(s) => self.show(s, &state, &mut text)?,
                                other => {
                                    if let Some(adjust) = other.as_number() {
                                        let shift = -adjust / 1000.0 * state.size;
                                        let vertical =
                                            state.font.as_ref().is_some_and(|f| f.0.vertical);
                                        let (tx, ty) = if vertical {
                                            (0.0, shift)
                                        } else {
                                            (shift * state.scale, 0.0)
                                        };
                                        text = multiply(&[1.0, 0.0, 0.0, 1.0, tx, ty], &text);
                                    }
                                }
                            }
                        }
                    }
                }
                b"gs" => {
                    let name = operands.last().and_then(Object::as_name).unwrap_or("");
                    let states = self.file.resolve_key(resources, "ExtGState");
                    let entry = states
                        .as_dict()
                        .map(|d| self.file.resolve_key(d, name))
                        .unwrap_or(Object::Null);
                    let font = entry
                        .as_dict()
                        .map(|d| self.file.resolve_key(d, "Font"))
                        .unwrap_or(Object::Null);
                    if let Some([font, size]) = font.as_array() {
                        state.size = self.file.resolve(size).as_number().unwrap_or(0.0);
                        state.font = Some(self.font_of(font.clone()));
                    }
                }
                b"Do" => {
                    let name = operands.last().and_then(Object::as_name).unwrap_or("");
                    self.form(name, resources, &state)?;
                }
                b"BMC" | b"BDC" => {
                    let mut actual = None;
                    let mut mcid = self.marks.last().map_or(-1, |mark| mark.mcid);
                    if word == b"BDC" {
                        let properties = match operands.last() {
                            Some(Object::Name(name)) => {
                                let lists = self.file.resolve_key(resources, "Properties");
                                lists
                                    .as_dict()
                                    .map(|d| self.file.resolve_key(d, name))
                                    .unwrap_or(Object::Null)
                            }
                            Some(other) => other.clone(),
                            None => Object::Null,
                        };
                        // Identifiers in a form XObject are the form's own.
                        if self.forms.is_empty() {
                            if let Some(own) =
                                properties.as_dict().and_then(|d| d.get("MCID").as_int())
                            {
                                mcid = own;
                            }
                        }
                        actual = properties
                            .as_dict()
                            .and_then(|d| d.get("ActualText").as_string())
                            .map(text_string);
                    }
                    if self.marks.len() < MAX_STATES {
                        self.marks.push(Marked {
                            actual,
                            start: self.out.len(),
                            mcid,
                        });
                    }
                }
                b"EMC" => self.end_marked(),
                b"ID" => skip_image(&mut parser, &operands),
                _ => {}
            }
            // An inline image's dictionary is read as operands of BI until ID.
            if word != b"BI" {
                operands.clear();
            }
        }
        Ok(())
    }

    fn form(&mut self, name: &str, resources: &Dict, state: &State) -> Result<(), Error> {
        let objects = self.file.resolve_key(resources, "XObject");
        let Some(entry) = objects.as_dict().map(|d| d.get(name).clone()) else {
            return Ok(());
        };
        let number = match entry {
            Object::Ref(n, _) => n,
            _ => return Ok(()),
        };
        if self.forms.len() >= MAX_FORMS || self.forms.contains(&number) {
            return Ok(());
        }
        let Object::Stream(stream) = self.file.resolve(&entry) else {
            return Ok(());
        };
        if self.file.resolve_key(&stream.dict, "Subtype").as_name() != Some("Form") {
            return Ok(());
        }
        let content = self.file.stream_data(&stream);
        self.file.check()?;
        let own = self.file.resolve_key(&stream.dict, "Resources");
        let resources = own.as_dict().unwrap_or(resources).clone();
        let mut inner = state.clone();
        let matrix = self.file.resolve_key(&stream.dict, "Matrix");
        if let Some(m) = matrix.as_array().filter(|m| m.len() == 6) {
            let mut values = IDENTITY;
            for (slot, value) in values.iter_mut().zip(m) {
                *slot = self.file.resolve(value).as_number().unwrap_or(0.0);
            }
            inner.ctm = multiply(&values, &state.ctm);
        }
        self.forms.push(number);
        let marks = self.marks.len();
        let result = self.execute(&content, &resources, inner);
        while self.marks.len() > marks {
            self.end_marked();
        }
        self.forms.pop();
        result
    }

    fn show(&mut self, bytes: &[u8], state: &State, text: &mut Matrix) -> Result<(), Error> {
        let Some((font, name)) = &state.font else {
            return Ok(());
        };
        let mut at = 0;
        while at < bytes.len() {
            let (glyph, length) = font.next(&bytes[at..]);
            at += length.max(1);
            self.shared.glyphs += 1;
            self.shared.text_bytes += glyph.text.len();
            if self.shared.glyphs > self.file.limits.max_glyphs
                || self.shared.text_bytes > self.file.limits.max_text_bytes
            {
                return Err(Error::limit("text"));
            }
            let spacing = state.char_space + if glyph.space { state.word_space } else { 0.0 };
            let trm = multiply(text, &state.ctm);
            let (x, y) = apply(&trm, 0.0, state.rise);
            let size = (trm[2] * state.size).hypot(trm[3] * state.size);
            let (end, move_x, move_y) = if font.vertical {
                let end = apply(&trm, 0.0, state.rise - state.size);
                (end, 0.0, -state.size + spacing)
            } else {
                let advance = glyph.width * state.size;
                let end = apply(&trm, advance * state.scale, state.rise);
                (end, (advance + spacing) * state.scale, 0.0)
            };
            if !glyph.text.is_empty() && x.is_finite() && y.is_finite() && size.is_finite() {
                self.out.push(Placed {
                    text: glyph.text,
                    x,
                    y,
                    end_x: end.0,
                    end_y: end.1,
                    size,
                    font: *name,
                    mcid: self.marks.last().map_or(-1, |mark| mark.mcid),
                });
            }
            *text = multiply(&[1.0, 0.0, 0.0, 1.0, move_x, move_y], text);
        }
        Ok(())
    }
}

/// Moves past the data of an inline image, which ends at `EI`.
fn skip_image(parser: &mut Parser, operands: &[Object]) {
    // One white-space byte follows ID.
    if parser.data.get(parser.at).is_some_and(|&b| is_space(b)) {
        parser.at += 1;
    }
    let length = operands.windows(2).find_map(|pair| {
        matches!(pair[0].as_name(), Some("L" | "Length"))
            .then(|| pair[1].as_int())
            .flatten()
    });
    if let Some(length) = length.and_then(|l| usize::try_from(l).ok()) {
        parser.at = parser.at.saturating_add(length).min(parser.data.len());
    }
    let data = parser.data;
    let mut at = parser.at;
    while at + 2 <= data.len() {
        if &data[at..at + 2] == b"EI"
            && (at == 0 || is_space(data[at - 1]))
            && data.get(at + 2).is_none_or(|&b| is_space(b))
        {
            parser.at = at + 2;
            return;
        }
        at += 1;
    }
    parser.at = data.len();
}
