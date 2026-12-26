//! PDF syntax (ISO 32000 7.2 and 7.3): the object model and the parser, which the file body,
//! object streams, content streams and CMaps all share.

use std::rc::Rc;

/// Arrays and dictionaries nested deeper than this are refused.
pub const MAX_NESTING: usize = 100;

#[derive(Clone, Debug, PartialEq)]
pub enum Object {
    Null,
    Bool(bool),
    Int(i64),
    Real(f64),
    Name(Rc<str>),
    String(Rc<[u8]>),
    Array(Rc<[Object]>),
    Dict(Rc<Dict>),
    Stream(Rc<Stream>),
    Ref(u32, u16),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dict(pub Vec<(Rc<str>, Object)>);

impl Dict {
    pub fn get(&self, key: &str) -> &Object {
        // A repeated key takes its last value, as readers commonly do.
        self.0
            .iter()
            .rev()
            .find(|(name, _)| &**name == key)
            .map_or(&Object::Null, |(_, value)| value)
    }
}

/// A stream: its dictionary and where its data lies in the buffer it was read from.
#[derive(Clone, Debug, PartialEq)]
pub struct Stream {
    pub dict: Dict,
    /// The data as stored (still encrypted and filtered).
    pub data: Rc<[u8]>,
    /// The object that holds it, for decryption.
    pub id: (u32, u16),
}

impl Object {
    pub fn as_int(&self) -> Option<i64> {
        match self {
            Object::Int(n) => Some(*n),
            Object::Real(r) if r.is_finite() => Some(*r as i64),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<f64> {
        match self {
            Object::Int(n) => Some(*n as f64),
            Object::Real(r) if r.is_finite() => Some(*r),
            _ => None,
        }
    }

    pub fn as_name(&self) -> Option<&str> {
        match self {
            Object::Name(name) => Some(name),
            _ => None,
        }
    }

    pub fn as_string(&self) -> Option<&[u8]> {
        match self {
            Object::String(bytes) => Some(bytes),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Object]> {
        match self {
            Object::Array(items) => Some(items),
            _ => None,
        }
    }

    /// The dictionary of a dictionary or a stream.
    pub fn as_dict(&self) -> Option<&Dict> {
        match self {
            Object::Dict(dict) => Some(dict),
            Object::Stream(stream) => Some(&stream.dict),
            _ => None,
        }
    }
}

pub fn is_space(byte: u8) -> bool {
    matches!(byte, 0 | 9 | 10 | 12 | 13 | 32)
}

pub fn is_delimiter(byte: u8) -> bool {
    matches!(
        byte,
        b'(' | b')' | b'<' | b'>' | b'[' | b']' | b'{' | b'}' | b'/' | b'%'
    )
}

pub fn is_regular(byte: u8) -> bool {
    !is_space(byte) && !is_delimiter(byte)
}

/// What the lexer met: a value, or a keyword such as `obj`, `R`, `Tj` or `]`.
pub enum Token<'a> {
    Value(Object),
    Word(&'a [u8]),
    End,
}

pub struct Parser<'a> {
    pub data: &'a [u8],
    pub at: usize,
    /// Whether `n g R` is read as a reference; content streams have none.
    pub references: bool,
}

impl<'a> Parser<'a> {
    pub fn new(data: &'a [u8], at: usize) -> Parser<'a> {
        Parser {
            data,
            at,
            references: true,
        }
    }

    pub fn skip_space(&mut self) {
        while let Some(&byte) = self.data.get(self.at) {
            if byte == b'%' {
                while !matches!(self.data.get(self.at), None | Some(b'\r' | b'\n')) {
                    self.at += 1;
                }
            } else if is_space(byte) {
                self.at += 1;
            } else {
                break;
            }
        }
    }

    fn word(&mut self) -> &'a [u8] {
        let start = self.at;
        while self.data.get(self.at).is_some_and(|&b| is_regular(b)) {
            self.at += 1;
        }
        &self.data[start..self.at]
    }

    fn name(&mut self) -> Object {
        self.at += 1;
        let raw = self.word();
        let mut out = Vec::with_capacity(raw.len());
        let mut i = 0;
        while i < raw.len() {
            if raw[i] == b'#' && i + 2 < raw.len() {
                if let (Some(high), Some(low)) = (hex(raw[i + 1]), hex(raw[i + 2])) {
                    out.push(high * 16 + low);
                    i += 3;
                    continue;
                }
            }
            out.push(raw[i]);
            i += 1;
        }
        Object::Name(String::from_utf8_lossy(&out).into())
    }

    fn literal_string(&mut self) -> Object {
        self.at += 1;
        let mut out = Vec::new();
        let mut depth = 0usize;
        while let Some(&byte) = self.data.get(self.at) {
            self.at += 1;
            match byte {
                b'(' => {
                    depth += 1;
                    out.push(byte);
                }
                b')' => {
                    if depth == 0 {
                        break;
                    }
                    depth -= 1;
                    out.push(byte);
                }
                b'\r' => {
                    if self.data.get(self.at) == Some(&b'\n') {
                        self.at += 1;
                    }
                    out.push(b'\n');
                }
                b'\\' => {
                    let Some(&next) = self.data.get(self.at) else {
                        break;
                    };
                    self.at += 1;
                    match next {
                        b'n' => out.push(b'\n'),
                        b'r' => out.push(b'\r'),
                        b't' => out.push(b'\t'),
                        b'b' => out.push(8),
                        b'f' => out.push(12),
                        b'\n' => {}
                        b'\r' => {
                            if self.data.get(self.at) == Some(&b'\n') {
                                self.at += 1;
                            }
                        }
                        b'0'..=b'7' => {
                            let mut value = u32::from(next - b'0');
                            for _ in 0..2 {
                                match self.data.get(self.at) {
                                    Some(&d @ b'0'..=b'7') => {
                                        value = value * 8 + u32::from(d - b'0');
                                        self.at += 1;
                                    }
                                    _ => break,
                                }
                            }
                            out.push((value & 255) as u8);
                        }
                        other => out.push(other),
                    }
                }
                other => out.push(other),
            }
        }
        Object::String(out.into())
    }

    fn hex_string(&mut self) -> Object {
        self.at += 1;
        let mut out = Vec::new();
        let mut high = None;
        while let Some(&byte) = self.data.get(self.at) {
            self.at += 1;
            if byte == b'>' {
                break;
            }
            if let Some(value) = hex(byte) {
                match high.take() {
                    Some(h) => out.push(h * 16 + value),
                    None => high = Some(value),
                }
            }
        }
        if let Some(h) = high {
            out.push(h * 16);
        }
        Object::String(out.into())
    }

    /// The next token. `depth` bounds nesting.
    pub fn token(&mut self, depth: usize) -> Token<'a> {
        self.skip_space();
        let Some(&byte) = self.data.get(self.at) else {
            return Token::End;
        };
        match byte {
            b'/' => Token::Value(self.name()),
            b'(' => Token::Value(self.literal_string()),
            b'<' if self.data.get(self.at + 1) == Some(&b'<') => {
                self.at += 2;
                Token::Value(self.dictionary(depth + 1))
            }
            b'<' => Token::Value(self.hex_string()),
            b'[' => {
                self.at += 1;
                Token::Value(self.array(depth + 1))
            }
            b'>' if self.data.get(self.at + 1) == Some(&b'>') => {
                self.at += 2;
                Token::Word(b">>")
            }
            b']' | b'>' | b')' | b'{' | b'}' => {
                self.at += 1;
                Token::Word(&self.data[self.at - 1..self.at])
            }
            _ => {
                let word = self.word();
                match number(word) {
                    Some(Object::Int(n)) if self.references && n >= 0 => {
                        Token::Value(self.maybe_reference(n))
                    }
                    Some(value) => Token::Value(value),
                    None => match word {
                        b"true" => Token::Value(Object::Bool(true)),
                        b"false" => Token::Value(Object::Bool(false)),
                        b"null" => Token::Value(Object::Null),
                        _ => Token::Word(word),
                    },
                }
            }
        }
    }

    fn maybe_reference(&mut self, number_value: i64) -> Object {
        let start = self.at;
        self.skip_space();
        let generation = self.word();
        if let Some(Object::Int(g @ 0..=65535)) = number(generation) {
            self.skip_space();
            if self.data.get(self.at) == Some(&b'R')
                && !self.data.get(self.at + 1).is_some_and(|&b| is_regular(b))
            {
                self.at += 1;
                return match u32::try_from(number_value) {
                    Ok(id) => Object::Ref(id, g as u16),
                    Err(_) => Object::Null,
                };
            }
        }
        self.at = start;
        Object::Int(number_value)
    }

    fn array(&mut self, depth: usize) -> Object {
        let mut items = Vec::new();
        if depth > MAX_NESTING {
            self.at = self.data.len();
            return Object::Null;
        }
        loop {
            match self.token(depth) {
                Token::Value(value) => items.push(value),
                Token::Word(b"]") | Token::End => break,
                // A stray `>>` or `endobj` ends a broken array.
                Token::Word(b">>" | b"endobj") => break,
                Token::Word(_) => {}
            }
        }
        Object::Array(items.into())
    }

    fn dictionary(&mut self, depth: usize) -> Object {
        let mut entries = Vec::new();
        if depth > MAX_NESTING {
            self.at = self.data.len();
            return Object::Null;
        }
        loop {
            match self.token(depth) {
                Token::Value(Object::Name(key)) => match self.token(depth) {
                    Token::Value(value) => entries.push((key, value)),
                    Token::Word(b">>") | Token::End | Token::Word(b"endobj") => break,
                    Token::Word(_) => {}
                },
                Token::Word(b">>" | b"endobj") | Token::End => break,
                _ => {}
            }
        }
        Object::Dict(Rc::new(Dict(entries)))
    }

    /// The next value; a keyword or the end is `Null`.
    pub fn object(&mut self) -> Object {
        match self.token(0) {
            Token::Value(value) => value,
            _ => Object::Null,
        }
    }
}

fn number(word: &[u8]) -> Option<Object> {
    let first = *word.first()?;
    if !(first.is_ascii_digit() || matches!(first, b'+' | b'-' | b'.')) {
        return None;
    }
    let text = std::str::from_utf8(word).ok()?;
    if let Ok(value) = text.parse::<i64>() {
        return Some(Object::Int(value));
    }
    // Producers write `-.002`, `12.`, and now and then `--3`.
    let cleaned = text.trim_start_matches("--");
    cleaned
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
        .map(Object::Real)
}

pub fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
