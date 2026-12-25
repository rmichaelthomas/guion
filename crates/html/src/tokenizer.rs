//! The HTML Standard's tokenizer (section 13.2.5), over text whose line ends are already LF.

use crate::entities::entities;

#[derive(Clone, Debug, PartialEq)]
pub enum Token {
    Doctype {
        name: Option<String>,
        public: Option<String>,
        system: Option<String>,
        force_quirks: bool,
    },
    Start(Tag),
    End(Tag),
    Comment(String),
    /// A run of characters; U+0000 is kept where the Standard emits it as it is.
    Chars(String),
    Eof,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Tag {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub self_closing: bool,
}

impl Tag {
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs
            .iter()
            .find(|(known, _)| known == name)
            .map(|(_, value)| value.as_str())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Data,
    Rcdata,
    Rawtext,
    ScriptData,
    Plaintext,
    CdataSection,
}

/// The attributes kept on one tag; a tag with more loses the rest.
const MAX_ATTRIBUTES: usize = 4096;

pub struct Tokenizer<'a> {
    text: &'a str,
    at: usize,
    pub state: State,
    /// The name of the last start tag, which an end tag in raw text must match.
    pub last_start: String,
    /// Set by the tree builder: whether `<![CDATA[` starts a section (the adjusted current node is foreign).
    pub cdata_allowed: bool,
    pending: Option<Token>,
    chars: String,
}

fn is_space(byte: u8) -> bool {
    matches!(byte, b'\t' | b'\n' | 0x0c | b' ' | b'\r')
}

/// The text with its line ends as the tokenizer reads them: CR LF and a lone CR are LF.
pub fn normalize_newlines(text: &str) -> std::borrow::Cow<'_, str> {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n").into()
    } else {
        text.into()
    }
}

/// The value a numeric character reference stands for.
fn numeric_value(code: u32) -> char {
    const CP1252: [u32; 32] = [
        0x20ac, 0x81, 0x201a, 0x192, 0x201e, 0x2026, 0x2020, 0x2021, 0x2c6, 0x2030, 0x160, 0x2039,
        0x152, 0x8d, 0x17d, 0x8f, 0x90, 0x2018, 0x2019, 0x201c, 0x201d, 0x2022, 0x2013, 0x2014,
        0x2dc, 0x2122, 0x161, 0x203a, 0x153, 0x9d, 0x17e, 0x178,
    ];
    let code = match code {
        0 => 0xfffd,
        128..=159 => CP1252[(code - 128) as usize],
        _ => code,
    };
    char::from_u32(code).unwrap_or('\u{fffd}')
}

fn named(name: &str) -> Option<&'static str> {
    let entities = entities();
    entities
        .binary_search_by(|(known, _)| (*known).cmp(name))
        .ok()
        .map(|at| entities[at].1)
}

/// Reads the character reference at `text[at..]`, where `text[at]` is `&`: appends what it stands for to
/// `out` and returns where it ends.
pub fn character_reference(text: &str, at: usize, in_attribute: bool, out: &mut String) -> usize {
    let bytes = text.as_bytes();
    let start = at + 1;
    if bytes.get(start) == Some(&b'#') {
        let (radix, digits) = match bytes.get(start + 1) {
            Some(b'x' | b'X') => (16u32, start + 2),
            _ => (10u32, start + 1),
        };
        let mut end = digits;
        let mut code = 0u32;
        while let Some(value) = bytes.get(end).and_then(|b| (*b as char).to_digit(radix)) {
            code = code
                .saturating_mul(radix)
                .saturating_add(value)
                .min(0x11_0000);
            end += 1;
        }
        if end == digits {
            out.push_str(&text[at..digits]);
            return digits;
        }
        out.push(numeric_value(code));
        return if bytes.get(end) == Some(&b';') {
            end + 1
        } else {
            end
        };
    }
    // The longest name in the table that the text starts with (a name is at most 31 characters).
    let mut end = start;
    while end < bytes.len() && end - start < 32 && bytes[end].is_ascii_alphanumeric() {
        end += 1;
    }
    if end > start && bytes.get(end) == Some(&b';') {
        if let Some(value) = named(&text[start..=end]) {
            out.push_str(value);
            return end + 1;
        }
    }
    let mut cut = end;
    while cut > start {
        if let Some(value) = named(&text[start..cut]) {
            // In an attribute, a legacy name followed by `=` or a letter or digit is left as written.
            let next = bytes.get(cut);
            if in_attribute && next.is_some_and(|b| *b == b'=' || b.is_ascii_alphanumeric()) {
                break;
            }
            out.push_str(value);
            return cut;
        }
        cut -= 1;
    }
    out.push('&');
    start
}

impl<'a> Tokenizer<'a> {
    /// `text` must have no CR (see [`normalize_newlines`]).
    pub fn new(text: &'a str) -> Self {
        Tokenizer {
            text,
            at: 0,
            state: State::Data,
            last_start: String::new(),
            cdata_allowed: false,
            pending: None,
            chars: String::new(),
        }
    }

    /// The length of the whole text in bytes.
    pub fn length(&self) -> usize {
        self.text.len()
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.text.as_bytes().get(at).copied()
    }

    fn peek(&self) -> Option<u8> {
        self.byte(self.at)
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(is_space) {
            self.at += 1;
        }
    }

    fn starts_ci(&self, word: &str) -> bool {
        self.text.as_bytes()[self.at..]
            .get(..word.len())
            .is_some_and(|found| found.eq_ignore_ascii_case(word.as_bytes()))
    }

    /// The text up to the first of `stops` (all ASCII), or to the end.
    fn run(&mut self, stops: impl Fn(u8) -> bool) -> &'a str {
        let text = self.text;
        let start = self.at;
        let rest = &text.as_bytes()[start..];
        let length = rest.iter().position(|b| stops(*b)).unwrap_or(rest.len());
        self.at = start + length;
        &text[start..self.at]
    }

    pub fn next_token(&mut self) -> Token {
        if let Some(token) = self.pending.take() {
            return token;
        }
        loop {
            let token = match self.state {
                State::Data => self.data(),
                State::Rcdata => self.raw(true),
                State::Rawtext => self.raw(false),
                State::ScriptData => self.script(),
                State::Plaintext => self.plaintext(),
                State::CdataSection => self.cdata(),
            };
            match token {
                Some(token) => {
                    if !self.chars.is_empty() {
                        self.pending = Some(token);
                        return Token::Chars(std::mem::take(&mut self.chars));
                    }
                    return token;
                }
                None => {
                    // The characters so far are a token; the state may have changed.
                    if !self.chars.is_empty() {
                        return Token::Chars(std::mem::take(&mut self.chars));
                    }
                }
            }
        }
    }

    fn data(&mut self) -> Option<Token> {
        loop {
            let run = self.run(|b| b == b'<' || b == b'&' || b == 0);
            self.chars.push_str(run);
            match self.peek() {
                None => return Some(Token::Eof),
                Some(b'&') => {
                    self.at = character_reference(self.text, self.at, false, &mut self.chars);
                }
                Some(0) => {
                    // Kept apart so that the tree builder can tell it from the text around it.
                    if self.chars.is_empty() {
                        self.at += 1;
                        self.chars.push('\0');
                    }
                    return None;
                }
                Some(_) => return self.tag_open(),
            }
        }
    }

    fn tag_open(&mut self) -> Option<Token> {
        self.at += 1;
        match self.peek() {
            Some(b'!') => {
                self.at += 1;
                self.markup_declaration()
            }
            Some(b'/') => {
                self.at += 1;
                match self.peek() {
                    Some(b) if b.is_ascii_alphabetic() => self.tag(true),
                    Some(b'>') => {
                        self.at += 1;
                        None
                    }
                    None => {
                        self.chars.push_str("</");
                        None
                    }
                    Some(_) => Some(self.bogus_comment(String::new())),
                }
            }
            Some(b) if b.is_ascii_alphabetic() => self.tag(false),
            Some(b'?') => Some(self.bogus_comment(String::new())),
            _ => {
                self.chars.push('<');
                None
            }
        }
    }

    fn bogus_comment(&mut self, mut data: String) -> Token {
        let run = self.run(|b| b == b'>');
        data.push_str(&run.replace('\0', "\u{fffd}"));
        if self.peek() == Some(b'>') {
            self.at += 1;
        }
        Token::Comment(data)
    }

    fn lowered(run: &str) -> String {
        let mut out = run.to_ascii_lowercase();
        if out.contains('\0') {
            out = out.replace('\0', "\u{fffd}");
        }
        out
    }

    /// From the first letter of a tag's name. `None` when the page ends first: the tag is dropped.
    fn tag(&mut self, end: bool) -> Option<Token> {
        let mut tag = Tag {
            name: Self::lowered(self.run(|b| is_space(b) || b == b'/' || b == b'>')),
            attrs: Vec::new(),
            self_closing: false,
        };
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        loop {
            self.skip_space();
            match self.peek() {
                None => return None,
                Some(b'>') => {
                    self.at += 1;
                    break;
                }
                Some(b'/') => {
                    self.at += 1;
                    if self.peek() == Some(b'>') {
                        self.at += 1;
                        tag.self_closing = true;
                        break;
                    }
                    continue;
                }
                Some(first) => {
                    // A leading `=` is part of the name.
                    let start = self.at;
                    if first == b'=' {
                        self.at += 1;
                    }
                    self.run(|b| is_space(b) || b == b'/' || b == b'>' || b == b'=');
                    let name = Self::lowered(&self.text[start..self.at]);
                    self.skip_space();
                    let mut value = String::new();
                    if self.peek() == Some(b'=') {
                        self.at += 1;
                        self.skip_space();
                        match self.peek() {
                            Some(quote @ (b'"' | b'\'')) => {
                                self.at += 1;
                                loop {
                                    let run = self.run(|b| b == quote || b == b'&' || b == 0);
                                    value.push_str(run);
                                    match self.peek() {
                                        None => return None,
                                        Some(b'&') => {
                                            self.at = character_reference(
                                                self.text, self.at, true, &mut value,
                                            );
                                        }
                                        Some(0) => {
                                            value.push('\u{fffd}');
                                            self.at += 1;
                                        }
                                        Some(_) => {
                                            self.at += 1;
                                            break;
                                        }
                                    }
                                }
                            }
                            _ => loop {
                                let run =
                                    self.run(|b| is_space(b) || b == b'>' || b == b'&' || b == 0);
                                value.push_str(run);
                                match self.peek() {
                                    Some(b'&') => {
                                        self.at = character_reference(
                                            self.text, self.at, true, &mut value,
                                        );
                                    }
                                    Some(0) => {
                                        value.push('\u{fffd}');
                                        self.at += 1;
                                    }
                                    _ => break,
                                }
                            },
                        }
                    }
                    if tag.attrs.len() < MAX_ATTRIBUTES && seen.insert(name.clone()) {
                        tag.attrs.push((name, value));
                    }
                }
            }
        }
        if end {
            // An end tag changes the state only where raw text ends.
            self.state = State::Data;
            Some(Token::End(tag))
        } else {
            self.last_start.clone_from(&tag.name);
            Some(Token::Start(tag))
        }
    }

    fn markup_declaration(&mut self) -> Option<Token> {
        if self.text[self.at..].starts_with("--") {
            self.at += 2;
            return Some(self.comment());
        }
        if self.starts_ci("doctype") {
            self.at += 7;
            return Some(self.doctype());
        }
        if self.text[self.at..].starts_with("[CDATA[") {
            self.at += 7;
            if self.cdata_allowed {
                self.state = State::CdataSection;
                return None;
            }
            return Some(self.bogus_comment("[CDATA[".to_owned()));
        }
        Some(self.bogus_comment(String::new()))
    }

    fn comment(&mut self) -> Token {
        let mut data = String::new();
        // `<!-->` and `<!--->` are whole comments.
        if self.peek() == Some(b'>') {
            self.at += 1;
            return Token::Comment(data);
        }
        if self.text[self.at..].starts_with("->") {
            self.at += 2;
            return Token::Comment(data);
        }
        loop {
            let run = self.run(|b| b == b'-' || b == 0);
            data.push_str(run);
            match self.peek() {
                None => return Token::Comment(data),
                Some(0) => {
                    data.push('\u{fffd}');
                    self.at += 1;
                }
                Some(_) => {
                    let mut dashes = 0usize;
                    while self.peek() == Some(b'-') {
                        self.at += 1;
                        dashes += 1;
                    }
                    let extra = |data: &mut String, count: usize| {
                        for _ in 0..count {
                            data.push('-');
                        }
                    };
                    match self.peek() {
                        // The page ends in the dashes: up to two of them are the closing ones.
                        None => {
                            extra(&mut data, dashes.saturating_sub(2));
                            return Token::Comment(data);
                        }
                        Some(b'>') if dashes >= 2 => {
                            self.at += 1;
                            extra(&mut data, dashes - 2);
                            return Token::Comment(data);
                        }
                        Some(b'!') if dashes >= 2 => {
                            self.at += 1;
                            extra(&mut data, dashes - 2);
                            match self.peek() {
                                None => return Token::Comment(data),
                                Some(b'>') => {
                                    self.at += 1;
                                    return Token::Comment(data);
                                }
                                Some(_) => data.push_str("--!"),
                            }
                        }
                        _ => extra(&mut data, dashes),
                    }
                }
            }
        }
    }

    /// A quoted identifier of a DOCTYPE, from its quote; `true` when it closed.
    fn quoted_identifier(&mut self, quote: u8) -> (String, bool) {
        self.at += 1;
        let run = self.run(|b| b == quote || b == b'>');
        let value = run.replace('\0', "\u{fffd}");
        if self.peek() == Some(quote) {
            self.at += 1;
            (value, true)
        } else {
            (value, false)
        }
    }

    fn doctype(&mut self) -> Token {
        let mut name = None;
        let mut public = None;
        let mut system = None;
        macro_rules! finish {
            ($quirks:expr) => {
                return Token::Doctype {
                    name,
                    public,
                    system,
                    force_quirks: $quirks,
                }
            };
        }
        // Up to the `>`, which ends a DOCTYPE wherever it stands.
        macro_rules! bogus {
            ($quirks:expr) => {{
                self.run(|b| b == b'>');
                if self.peek() == Some(b'>') {
                    self.at += 1;
                }
                finish!($quirks)
            }};
        }
        // The end of the page or `>` before something that had to be there.
        macro_rules! need {
            () => {
                match self.peek() {
                    None => finish!(true),
                    Some(b'>') => {
                        self.at += 1;
                        finish!(true)
                    }
                    Some(byte) => byte,
                }
            };
        }
        self.skip_space();
        need!();
        name = Some(Self::lowered(self.run(|b| is_space(b) || b == b'>')));
        self.skip_space();
        match self.peek() {
            None => finish!(true),
            Some(b'>') => {
                self.at += 1;
                finish!(false)
            }
            _ => {}
        }
        let has_public = self.starts_ci("public");
        if !has_public && !self.starts_ci("system") {
            bogus!(true);
        }
        self.at += 6;
        self.skip_space();
        let quote = need!();
        if quote != b'"' && quote != b'\'' {
            bogus!(true);
        }
        let (value, closed) = self.quoted_identifier(quote);
        if has_public {
            public = Some(value);
        } else {
            system = Some(value);
        }
        if !closed {
            if self.peek() == Some(b'>') {
                self.at += 1;
            }
            finish!(true);
        }
        self.skip_space();
        match self.peek() {
            None => finish!(true),
            Some(b'>') => {
                self.at += 1;
                finish!(false)
            }
            Some(next) if has_public && (next == b'"' || next == b'\'') => {
                let (value, closed) = self.quoted_identifier(next);
                system = Some(value);
                if !closed {
                    if self.peek() == Some(b'>') {
                        self.at += 1;
                    }
                    finish!(true);
                }
                self.skip_space();
                match self.peek() {
                    None => finish!(true),
                    Some(b'>') => {
                        self.at += 1;
                        finish!(false)
                    }
                    _ => bogus!(false),
                }
            }
            Some(_) => bogus!(has_public),
        }
    }

    /// Whether `</` at `self.at` ends the raw text: the last start tag's name, then a space, `/` or `>`.
    fn at_end_tag(&self) -> bool {
        let rest = &self.text.as_bytes()[self.at..];
        let name = self.last_start.as_bytes();
        !name.is_empty()
            && rest.len() > name.len() + 2
            && rest.starts_with(b"</")
            && rest[2..2 + name.len()].eq_ignore_ascii_case(name)
            && (is_space(rest[2 + name.len()]) || matches!(rest[2 + name.len()], b'/' | b'>'))
    }

    fn raw(&mut self, references: bool) -> Option<Token> {
        loop {
            let run = self.run(|b| b == b'<' || b == 0 || (references && b == b'&'));
            self.chars.push_str(run);
            match self.peek() {
                None => return Some(Token::Eof),
                Some(0) => {
                    self.chars.push('\u{fffd}');
                    self.at += 1;
                }
                Some(b'&') => {
                    self.at = character_reference(self.text, self.at, false, &mut self.chars);
                }
                Some(_) => {
                    if self.at_end_tag() {
                        self.at += 2;
                        return self.tag(true).or(Some(Token::Eof));
                    }
                    self.chars.push('<');
                    self.at += 1;
                }
            }
        }
    }

    fn script(&mut self) -> Option<Token> {
        #[derive(Clone, Copy, PartialEq)]
        enum Part {
            Plain,
            /// Inside `<!--`, with the dashes just read.
            Escaped(u8),
            /// Inside `<!--` and `<script`.
            Double(u8),
        }
        let mut part = Part::Plain;
        loop {
            let Some(byte) = self.peek() else {
                return Some(Token::Eof);
            };
            if byte == b'<' {
                match part {
                    Part::Double(_) => {
                        self.chars.push('<');
                        self.at += 1;
                        // `</script` followed by a delimiter leaves the doubly escaped text.
                        if self.peek() == Some(b'/') {
                            self.chars.push('/');
                            self.at += 1;
                            let word = self.run(|b| !b.is_ascii_alphabetic());
                            self.chars.push_str(word);
                            let delimiter = self
                                .peek()
                                .is_some_and(|b| is_space(b) || b == b'/' || b == b'>');
                            part = if delimiter && word.eq_ignore_ascii_case("script") {
                                let next = self.peek().unwrap_or(b' ');
                                self.chars.push(next as char);
                                self.at += 1;
                                Part::Escaped(0)
                            } else {
                                Part::Double(0)
                            };
                        } else {
                            part = Part::Double(0);
                        }
                        continue;
                    }
                    _ => {
                        if self.at_end_tag() {
                            self.at += 2;
                            return self.tag(true).or(Some(Token::Eof));
                        }
                    }
                }
                self.chars.push('<');
                self.at += 1;
                if part == Part::Plain {
                    if self.text[self.at..].starts_with("!--") {
                        self.chars.push_str("!--");
                        self.at += 3;
                        part = Part::Escaped(2);
                    }
                } else {
                    part = Part::Escaped(0);
                    if self.peek().is_some_and(|b| b.is_ascii_alphabetic()) {
                        let word = self.run(|b| !b.is_ascii_alphabetic());
                        self.chars.push_str(word);
                        if let Some(next) = self.peek() {
                            if (is_space(next) || next == b'/' || next == b'>')
                                && word.eq_ignore_ascii_case("script")
                            {
                                self.chars.push(next as char);
                                self.at += 1;
                                part = Part::Double(0);
                            }
                        }
                    }
                }
                continue;
            }
            if byte == 0 {
                self.chars.push('\u{fffd}');
                self.at += 1;
            } else if byte == b'-' || byte == b'>' {
                self.chars.push(byte as char);
                self.at += 1;
            } else {
                let run = self.run(|b| b == b'<' || b == b'-' || b == b'>' || b == 0);
                self.chars.push_str(run);
            }
            part = match (part, byte) {
                (Part::Plain, _) => Part::Plain,
                (Part::Escaped(n), b'-') => Part::Escaped((n + 1).min(2)),
                (Part::Double(n), b'-') => Part::Double((n + 1).min(2)),
                (Part::Escaped(2) | Part::Double(2), b'>') => Part::Plain,
                (Part::Escaped(_), _) => Part::Escaped(0),
                (Part::Double(_), _) => Part::Double(0),
            };
        }
    }

    fn plaintext(&mut self) -> Option<Token> {
        let rest = &self.text[self.at..];
        self.at = self.text.len();
        self.chars.push_str(&rest.replace('\0', "\u{fffd}"));
        Some(Token::Eof)
    }

    fn cdata(&mut self) -> Option<Token> {
        let rest = &self.text[self.at..];
        match rest.find("]]>") {
            Some(length) => {
                self.chars.push_str(&rest[..length]);
                self.at += length + 3;
                self.state = State::Data;
                None
            }
            None => {
                self.chars.push_str(rest);
                self.at = self.text.len();
                Some(Token::Eof)
            }
        }
    }
}
