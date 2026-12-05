//! The TOML parser: text to a tree that remembers where everything sits, in TOML 1.1 or strict TOML 1.0.

use crate::datetime::{self, Datetime};
use crate::error::Error;
use crate::tree::{Body, Entry, Node, Origin, Scalar, Span, Table};
use crate::Version;

/// A step from a table to a table inside it.
#[derive(Clone, Copy)]
enum Step {
    /// The table that is the value of entry `n`.
    Entry(usize),
    /// The last table of the array of tables that is the value of entry `n`.
    Last(usize),
}

fn walk<'t>(mut table: &'t mut Table, steps: &[Step]) -> &'t mut Table {
    for step in steps {
        table = match *step {
            Step::Entry(position) => match &mut table.entries[position].node.body {
                Body::Table(inner) => inner,
                _ => unreachable!("a step names a table"),
            },
            Step::Last(position) => match &mut table.entries[position].node.body {
                Body::Aot(elements) => elements
                    .last_mut()
                    .expect("an array of tables has an element"),
                _ => unreachable!("a step names an array of tables"),
            },
        };
    }
    table
}

pub(crate) struct Parsed {
    pub root: Table,
    /// Where the first `[table]` line begins, if there is one.
    pub first_header: Option<usize>,
}

/// One key of a key path: its text and where it was written.
struct KeyPart {
    key: String,
    span: Span,
}

struct Parser<'a> {
    text: &'a str,
    bytes: &'a [u8],
    pos: usize,
    version: Version,
    depth: usize,
}

const MAX_DEPTH: usize = 256;

pub(crate) fn parse(text: &str, version: Version) -> Result<Parsed, Error> {
    let mut parser = Parser {
        text,
        bytes: text.as_bytes(),
        pos: 0,
        version,
        depth: 0,
    };
    parser.document()
}

impl<'a> Parser<'a> {
    fn error(&self, at: usize, message: impl Into<String>) -> Error {
        Error::at(self.text, at, message)
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn at(&self, offset: usize) -> Option<u8> {
        self.bytes.get(self.pos + offset).copied()
    }

    fn skip_blanks(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t')) {
            self.pos += 1;
        }
    }

    /// Spaces, tabs, a comment, and whether a line break follows. Does not consume the line break.
    fn skip_comment(&mut self) -> Result<(), Error> {
        if self.peek() != Some(b'#') {
            return Ok(());
        }
        let start = self.pos;
        self.pos += 1;
        while let Some(byte) = self.peek() {
            match byte {
                b'\n' => break,
                b'\r' => {
                    if self.at(1) == Some(b'\n') {
                        break;
                    }
                    return Err(self.error(
                        self.pos,
                        "a carriage return in a comment must be followed by a line feed",
                    ));
                }
                byte if (byte < 0x20 && byte != b'\t') || byte == 0x7f => {
                    return Err(
                        self.error(self.pos, "control characters are not allowed in comments")
                    );
                }
                _ => self.pos += 1,
            }
        }
        let _ = start;
        Ok(())
    }

    /// Consumes `\n` or `\r\n`. Returns whether one was there.
    fn newline(&mut self) -> bool {
        match self.peek() {
            Some(b'\n') => {
                self.pos += 1;
                true
            }
            Some(b'\r') if self.at(1) == Some(b'\n') => {
                self.pos += 2;
                true
            }
            _ => false,
        }
    }

    /// Spaces, tabs, comments and line breaks (inside arrays and TOML 1.1 inline tables).
    fn skip_space_comments_newlines(&mut self) -> Result<(), Error> {
        loop {
            self.skip_blanks();
            match self.peek() {
                Some(b'#') => self.skip_comment()?,
                Some(b'\n') => self.pos += 1,
                Some(b'\r') if self.at(1) == Some(b'\n') => self.pos += 2,
                _ => return Ok(()),
            }
        }
    }

    fn document(&mut self) -> Result<Parsed, Error> {
        let mut root = Table::new(Origin::Root);
        let mut current: Vec<Step> = Vec::new();
        let mut first_header = None;
        if self.text.starts_with('\u{feff}') {
            self.pos = 3;
        }
        loop {
            let line_start = self.pos;
            self.skip_blanks();
            match self.peek() {
                None => break,
                Some(b'#') => {
                    self.skip_comment()?;
                    self.end_of_line()?;
                }
                Some(b'\n') => self.pos += 1,
                Some(b'\r') => {
                    if !self.newline() {
                        return Err(self.error(
                            self.pos,
                            "a carriage return must be followed by a line feed",
                        ));
                    }
                }
                Some(b'[') => {
                    if first_header.is_none() {
                        first_header = Some(line_start);
                    }
                    current = self.header(&mut root)?;
                    let end = self.pos;
                    self.end_of_line()?;
                    walk(&mut root, &current).body_end = self.pos.max(end);
                }
                Some(_) => {
                    let keys = self.key_path()?;
                    self.skip_blanks();
                    if self.peek() != Some(b'=') {
                        return Err(self.error(self.pos, "expected `=` after the key"));
                    }
                    self.pos += 1;
                    self.skip_blanks();
                    let value = self.value()?;
                    self.end_of_line()?;
                    let line = (line_start, self.pos);
                    let table = walk(&mut root, &current);
                    self.insert(table, &keys, value, line, true)?;
                }
            }
        }
        Ok(Parsed { root, first_header })
    }

    /// After a statement: blanks, an optional comment, then a line break or the end of the text.
    fn end_of_line(&mut self) -> Result<(), Error> {
        self.skip_blanks();
        self.skip_comment()?;
        match self.peek() {
            None => Ok(()),
            Some(b'\n') => {
                self.pos += 1;
                Ok(())
            }
            Some(b'\r') if self.at(1) == Some(b'\n') => {
                self.pos += 2;
                Ok(())
            }
            Some(b'\r') => Err(self.error(
                self.pos,
                "a carriage return must be followed by a line feed",
            )),
            Some(_) => Err(self.error(self.pos, "expected a line break after the value")),
        }
    }

    // ------------------------------------------------------------ keys

    fn key_path(&mut self) -> Result<Vec<KeyPart>, Error> {
        let mut parts = Vec::new();
        loop {
            self.skip_blanks();
            let start = self.pos;
            let key = match self.peek() {
                Some(b'"') => {
                    if self.at(1) == Some(b'"') && self.at(2) == Some(b'"') {
                        return Err(self.error(self.pos, "a key cannot be a multi-line string"));
                    }
                    self.pos += 1;
                    self.basic_string(false)?
                }
                Some(b'\'') => {
                    if self.at(1) == Some(b'\'') && self.at(2) == Some(b'\'') {
                        return Err(self.error(self.pos, "a key cannot be a multi-line string"));
                    }
                    self.pos += 1;
                    self.literal_string(false)?
                }
                Some(byte) if is_bare(byte) => {
                    while self.peek().is_some_and(is_bare) {
                        self.pos += 1;
                    }
                    self.text[start..self.pos].to_owned()
                }
                _ => return Err(self.error(self.pos, "expected a key")),
            };
            parts.push(KeyPart {
                key,
                span: (start, self.pos),
            });
            self.skip_blanks();
            if self.peek() == Some(b'.') {
                self.pos += 1;
            } else {
                return Ok(parts);
            }
        }
    }

    // ------------------------------------------------------------ headers

    fn header(&mut self, root: &mut Table) -> Result<Vec<Step>, Error> {
        let start = self.pos;
        self.pos += 1;
        let aot = self.peek() == Some(b'[');
        if aot {
            self.pos += 1;
        }
        let keys = self.key_path()?;
        self.skip_blanks();
        if self.peek() != Some(b']') {
            return Err(self.error(self.pos, "expected `]` to end the table name"));
        }
        self.pos += 1;
        if aot {
            if self.peek() != Some(b']') {
                return Err(self.error(self.pos, "expected `]]` to end the array of tables name"));
            }
            self.pos += 1;
        }
        let header = (start, self.pos);
        let mut steps: Vec<Step> = Vec::new();
        for (index, part) in keys.iter().enumerate() {
            let last = index + 1 == keys.len();
            let table = walk(root, &steps);
            match table.find(&part.key) {
                None => {
                    let position = if !last {
                        table.push(Entry {
                            key: part.key.clone(),
                            line: (0, 0),
                            node: Node {
                                span: (0, 0),
                                body: Body::Table({
                                    let mut implied = Table::new(Origin::Implicit);
                                    implied.key_text =
                                        self.text[part.span.0..part.span.1].to_owned();
                                    implied
                                }),
                            },
                        })
                    } else if aot {
                        let mut element = Table::new(Origin::Header);
                        element.header = header;
                        element.key_text = self.text[part.span.0..part.span.1].to_owned();
                        table.push(Entry {
                            key: part.key.clone(),
                            line: (0, 0),
                            node: Node {
                                span: header,
                                body: Body::Aot(vec![element]),
                            },
                        })
                    } else {
                        let mut created = Table::new(Origin::Header);
                        created.header = header;
                        created.key_text = self.text[part.span.0..part.span.1].to_owned();
                        table.push(Entry {
                            key: part.key.clone(),
                            line: (0, 0),
                            node: Node {
                                span: header,
                                body: Body::Table(created),
                            },
                        })
                    };
                    steps.push(if last && aot {
                        Step::Last(position)
                    } else {
                        Step::Entry(position)
                    });
                }
                Some(position) => match &mut table.entries[position].node.body {
                    Body::Table(inner) => {
                        if inner.origin == Origin::Inline {
                            return Err(self.error(
                                part.span.0,
                                format!("`{}` is an inline table and cannot be extended", part.key),
                            ));
                        }
                        if last {
                            if aot {
                                return Err(self.error(
                                    part.span.0,
                                    format!(
                                        "`{}` is a table and cannot become an array of tables",
                                        part.key
                                    ),
                                ));
                            }
                            if inner.origin != Origin::Implicit {
                                return Err(self.error(
                                    part.span.0,
                                    format!("the table `{}` is defined more than once", part.key),
                                ));
                            }
                            inner.origin = Origin::Header;
                            inner.header = header;
                            table.entries[position].node.span = header;
                        }
                        steps.push(Step::Entry(position));
                    }
                    Body::Aot(elements) => {
                        if last {
                            if !aot {
                                return Err(self.error(
                                    part.span.0,
                                    format!(
                                        "`{}` is an array of tables and cannot become a table",
                                        part.key
                                    ),
                                ));
                            }
                            let mut element = Table::new(Origin::Header);
                            element.header = header;
                            element.key_text = self.text[part.span.0..part.span.1].to_owned();
                            elements.push(element);
                        }
                        steps.push(Step::Last(position));
                    }
                    _ => {
                        return Err(self.error(
                            part.span.0,
                            format!("`{}` is a value and cannot be used as a table", part.key),
                        ));
                    }
                },
            }
        }
        Ok(steps)
    }

    // ------------------------------------------------------------ key-value insertion

    /// Adds `keys = value` to `table`, making the tables a dotted key passes through.
    fn insert(
        &self,
        table: &mut Table,
        keys: &[KeyPart],
        value: Node,
        line: Span,
        section_line: bool,
    ) -> Result<(), Error> {
        let first_start = keys[0].span.0;
        let mut table = table;
        if section_line {
            table.body_end = line.1;
        }
        for part in &keys[..keys.len() - 1] {
            let position = match table.find(&part.key) {
                Some(position) => position,
                None => {
                    let mut created = Table::new(Origin::Dotted);
                    created.prefix = self.text[first_start..part.span.1].to_owned();
                    created.key_text = self.text[part.span.0..part.span.1].to_owned();
                    table.push(Entry {
                        key: part.key.clone(),
                        line,
                        node: Node {
                            span: (0, 0),
                            body: Body::Table(created),
                        },
                    })
                }
            };
            table = match &mut table.entries[position].node.body {
                Body::Table(inner) if inner.origin == Origin::Dotted => inner,
                Body::Table(_) => {
                    return Err(self.error(
                        part.span.0,
                        format!("the table `{}` was defined by a header or an inline table and cannot be extended with a dotted key", part.key),
                    ));
                }
                _ => {
                    return Err(self.error(
                        part.span.0,
                        format!("`{}` is a value and cannot be used as a table", part.key),
                    ));
                }
            };
            if section_line {
                table.body_end = line.1;
            }
        }
        let last = &keys[keys.len() - 1];
        if table.find(&last.key).is_some() {
            return Err(self.error(
                last.span.0,
                format!("the key `{}` is defined more than once", last.key),
            ));
        }
        table.push(Entry {
            key: last.key.clone(),
            line,
            node: value,
        });
        Ok(())
    }

    // ------------------------------------------------------------ values

    fn value(&mut self) -> Result<Node, Error> {
        let start = self.pos;
        let scalar = |parser: &Parser, scalar: Scalar, start: usize| Node {
            span: (start, parser.pos),
            body: Body::Scalar(scalar),
        };
        match self.peek() {
            Some(b'"') => {
                let text = if self.at(1) == Some(b'"') && self.at(2) == Some(b'"') {
                    self.pos += 3;
                    self.multiline_basic()?
                } else {
                    self.pos += 1;
                    self.basic_string(true)?
                };
                Ok(scalar(self, Scalar::Str(text), start))
            }
            Some(b'\'') => {
                let text = if self.at(1) == Some(b'\'') && self.at(2) == Some(b'\'') {
                    self.pos += 3;
                    self.multiline_literal()?
                } else {
                    self.pos += 1;
                    self.literal_string(true)?
                };
                Ok(scalar(self, Scalar::Str(text), start))
            }
            Some(b'[') => self.array(),
            Some(b'{') => self.inline_table(),
            Some(b't') => self.keyword(b"true", Scalar::Bool(true), start),
            Some(b'f') => self.keyword(b"false", Scalar::Bool(false), start),
            Some(byte) if byte.is_ascii_digit() || matches!(byte, b'+' | b'-' | b'i' | b'n') => {
                if byte.is_ascii_digit() && datetime::starts_datetime(self.bytes, self.pos) {
                    match datetime::scan(self.bytes, self.pos, self.version == Version::V1_1) {
                        Ok((moment, end)) => {
                            self.pos = end;
                            return Ok(scalar(self, Scalar::Date(moment), start));
                        }
                        Err(problem) => return Err(self.error(problem.at, problem.message)),
                    }
                }
                self.number(start)
            }
            Some(_) => Err(self.error(self.pos, "expected a value")),
            None => Err(self.error(self.pos, "expected a value, found the end of the text")),
        }
    }

    fn keyword(&mut self, word: &[u8], value: Scalar, start: usize) -> Result<Node, Error> {
        if self.bytes[self.pos..].starts_with(word)
            && !self
                .bytes
                .get(self.pos + word.len())
                .is_some_and(|byte| is_bare(*byte))
        {
            self.pos += word.len();
            Ok(Node {
                span: (start, self.pos),
                body: Body::Scalar(value),
            })
        } else {
            Err(self.error(self.pos, "expected a value"))
        }
    }

    fn number(&mut self, start: usize) -> Result<Node, Error> {
        while self.peek().is_some_and(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'+' | b'-' | b'.')
        }) {
            self.pos += 1;
        }
        let token = &self.text[start..self.pos];
        match parse_number(token) {
            Ok(scalar) => Ok(Node {
                span: (start, self.pos),
                body: Body::Scalar(scalar),
            }),
            Err(message) => Err(self.error(start, message)),
        }
    }

    fn array(&mut self) -> Result<Node, Error> {
        let start = self.pos;
        self.pos += 1;
        self.enter(start)?;
        let mut items = Vec::new();
        loop {
            self.skip_space_comments_newlines()?;
            match self.peek() {
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                None => return Err(self.error(self.pos, "the array is not closed")),
                _ => {}
            }
            items.push(self.value()?);
            self.skip_space_comments_newlines()?;
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    break;
                }
                None => return Err(self.error(self.pos, "the array is not closed")),
                _ => return Err(self.error(self.pos, "expected `,` or `]` in the array")),
            }
        }
        self.depth -= 1;
        Ok(Node {
            span: (start, self.pos),
            body: Body::Array(items),
        })
    }

    fn enter(&mut self, at: usize) -> Result<(), Error> {
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return Err(self.error(at, "arrays and inline tables are nested too deeply"));
        }
        Ok(())
    }

    fn inline_table(&mut self) -> Result<Node, Error> {
        let start = self.pos;
        self.pos += 1;
        self.enter(start)?;
        let relaxed = self.version == Version::V1_1;
        let mut table = Table::new(Origin::Inline);
        let skip = |parser: &mut Parser| -> Result<(), Error> {
            if relaxed {
                parser.skip_space_comments_newlines()
            } else {
                parser.skip_blanks();
                if matches!(parser.peek(), Some(b'\n' | b'\r' | b'#')) {
                    return Err(parser.error(
                        parser.pos,
                        "a line break or a comment inside an inline table is not allowed in TOML 1.0",
                    ));
                }
                Ok(())
            }
        };
        skip(self)?;
        if self.peek() == Some(b'}') {
            self.pos += 1;
        } else {
            loop {
                skip(self)?;
                let entry_start = self.pos;
                let keys = self.key_path()?;
                self.skip_blanks();
                if self.peek() != Some(b'=') {
                    return Err(self.error(self.pos, "expected `=` after the key"));
                }
                self.pos += 1;
                self.skip_blanks();
                let value = self.value()?;
                self.insert(&mut table, &keys, value, (entry_start, self.pos), false)?;
                skip(self)?;
                match self.peek() {
                    Some(b',') => {
                        self.pos += 1;
                        skip(self)?;
                        if self.peek() == Some(b'}') {
                            if !relaxed {
                                return Err(self.error(self.pos, "a trailing comma is not allowed in an inline table in TOML 1.0"));
                            }
                            self.pos += 1;
                            break;
                        }
                    }
                    Some(b'}') => {
                        self.pos += 1;
                        break;
                    }
                    None => return Err(self.error(self.pos, "the inline table is not closed")),
                    _ => {
                        return Err(self.error(self.pos, "expected `,` or `}` in the inline table"))
                    }
                }
            }
        }
        self.depth -= 1;
        Ok(Node {
            span: (start, self.pos),
            body: Body::Table(table),
        })
    }

    // ------------------------------------------------------------ strings

    fn check_control(&self, byte: u8, multiline: bool) -> Result<(), Error> {
        if (byte < 0x20 && byte != b'\t') || byte == 0x7f {
            if multiline && byte == b'\n' {
                return Ok(());
            }
            if multiline && byte == b'\r' && self.at(1) == Some(b'\n') {
                return Ok(());
            }
            return Err(self.error(self.pos, "control characters in a string must be escaped"));
        }
        Ok(())
    }

    /// After the opening `"` of a single-line basic string.
    fn basic_string(&mut self, _value: bool) -> Result<String, Error> {
        let mut out = String::new();
        loop {
            let run = self.pos;
            while let Some(byte) = self.peek() {
                if byte == b'"' || byte == b'\\' || byte < 0x20 || byte == 0x7f {
                    break;
                }
                self.pos += 1;
            }
            out.push_str(&self.text[run..self.pos]);
            match self.peek() {
                Some(b'"') => {
                    self.pos += 1;
                    return Ok(out);
                }
                Some(b'\\') => self.escape(&mut out)?,
                Some(byte) => {
                    self.check_control(byte, false)?;
                    self.pos += 1;
                    out.push(byte as char);
                }
                None => return Err(self.error(self.pos, "the string is not closed")),
            }
        }
    }

    fn escape(&mut self, out: &mut String) -> Result<(), Error> {
        let at = self.pos;
        self.pos += 1;
        let Some(byte) = self.peek() else {
            return Err(self.error(at, "the string is not closed"));
        };
        self.pos += 1;
        let hex = |parser: &mut Parser, count: usize| -> Result<u32, Error> {
            let mut value = 0u32;
            for _ in 0..count {
                let Some(digit) = parser.peek().and_then(|byte| (byte as char).to_digit(16)) else {
                    return Err(parser.error(at, "an escape needs hexadecimal digits"));
                };
                value = value * 16 + digit;
                parser.pos += 1;
            }
            Ok(value)
        };
        match byte {
            b'b' => out.push('\u{8}'),
            b't' => out.push('\t'),
            b'n' => out.push('\n'),
            b'f' => out.push('\u{c}'),
            b'r' => out.push('\r'),
            b'"' => out.push('"'),
            b'\\' => out.push('\\'),
            b'e' if self.version == Version::V1_1 => out.push('\u{1b}'),
            b'x' if self.version == Version::V1_1 => {
                let value = hex(self, 2)?;
                out.push(char::from_u32(value).unwrap_or('\u{fffd}'));
            }
            b'u' | b'U' => {
                let value = hex(self, if byte == b'u' { 4 } else { 8 })?;
                match char::from_u32(value) {
                    Some(character) => out.push(character),
                    None => {
                        return Err(self.error(at, "an escape must name a Unicode scalar value"))
                    }
                }
            }
            _ => return Err(self.error(at, "unknown escape in the string")),
        }
        Ok(())
    }

    /// After the opening `'` of a single-line literal string.
    fn literal_string(&mut self, _value: bool) -> Result<String, Error> {
        let start = self.pos;
        while let Some(byte) = self.peek() {
            if byte == b'\'' {
                let text = self.text[start..self.pos].to_owned();
                self.pos += 1;
                return Ok(text);
            }
            self.check_control(byte, false)?;
            self.pos += 1;
        }
        Err(self.error(self.pos, "the string is not closed"))
    }

    /// After the opening `"""`.
    fn multiline_basic(&mut self) -> Result<String, Error> {
        let mut out = String::new();
        self.newline();
        loop {
            let run = self.pos;
            while let Some(byte) = self.peek() {
                if byte == b'"'
                    || byte == b'\\'
                    || (byte < 0x20 && byte != b'\t' && byte != b'\n' && byte != b'\r')
                    || byte == 0x7f
                {
                    break;
                }
                if byte == b'\r' && self.at(1) != Some(b'\n') {
                    break;
                }
                self.pos += 1;
            }
            out.push_str(&self.text[run..self.pos]);
            match self.peek() {
                Some(b'"') => {
                    let mut quotes = 0;
                    while self.peek() == Some(b'"') {
                        quotes += 1;
                        self.pos += 1;
                    }
                    if quotes >= 3 {
                        if quotes > 5 {
                            return Err(self.error(
                                self.pos - quotes + 5,
                                "too many quotes at the end of the string",
                            ));
                        }
                        for _ in 0..quotes - 3 {
                            out.push('"');
                        }
                        return Ok(out);
                    }
                    for _ in 0..quotes {
                        out.push('"');
                    }
                }
                Some(b'\\') => {
                    // A backslash at the end of a line removes the line break and the blanks after it.
                    let mut look = self.pos + 1;
                    while matches!(self.bytes.get(look), Some(b' ' | b'\t')) {
                        look += 1;
                    }
                    let breaks = match self.bytes.get(look) {
                        Some(b'\n') => true,
                        Some(b'\r') => self.bytes.get(look + 1) == Some(&b'\n'),
                        _ => false,
                    };
                    if breaks {
                        self.pos = look;
                        loop {
                            match self.peek() {
                                Some(b' ' | b'\t' | b'\n') => self.pos += 1,
                                Some(b'\r') if self.at(1) == Some(b'\n') => self.pos += 2,
                                _ => break,
                            }
                        }
                    } else {
                        self.escape(&mut out)?;
                    }
                }
                Some(byte) => {
                    self.check_control(byte, true)?;
                    return Err(self.error(
                        self.pos,
                        "a carriage return must be followed by a line feed",
                    ));
                }
                None => return Err(self.error(self.pos, "the string is not closed")),
            }
        }
    }

    /// After the opening `'''`.
    fn multiline_literal(&mut self) -> Result<String, Error> {
        self.newline();
        let mut out = String::new();
        loop {
            let run = self.pos;
            while let Some(byte) = self.peek() {
                if byte == b'\''
                    || (byte < 0x20 && byte != b'\t' && byte != b'\n' && byte != b'\r')
                    || byte == 0x7f
                {
                    break;
                }
                if byte == b'\r' && self.at(1) != Some(b'\n') {
                    break;
                }
                self.pos += 1;
            }
            out.push_str(&self.text[run..self.pos]);
            match self.peek() {
                Some(b'\'') => {
                    let mut quotes = 0;
                    while self.peek() == Some(b'\'') {
                        quotes += 1;
                        self.pos += 1;
                    }
                    if quotes >= 3 {
                        if quotes > 5 {
                            return Err(self.error(
                                self.pos - quotes + 5,
                                "too many quotes at the end of the string",
                            ));
                        }
                        for _ in 0..quotes - 3 {
                            out.push('\'');
                        }
                        return Ok(out);
                    }
                    for _ in 0..quotes {
                        out.push('\'');
                    }
                }
                Some(byte) => {
                    self.check_control(byte, true)?;
                    return Err(self.error(
                        self.pos,
                        "a carriage return must be followed by a line feed",
                    ));
                }
                None => return Err(self.error(self.pos, "the string is not closed")),
            }
        }
    }
}

fn is_bare(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

/// An integer or a float, from the text of the whole token.
fn parse_number(token: &str) -> Result<Scalar, &'static str> {
    let bytes = token.as_bytes();
    let (negative, rest) = match bytes.first() {
        Some(b'+') => (false, &token[1..]),
        Some(b'-') => (true, &token[1..]),
        _ => (false, token),
    };
    let signed = rest.len() != token.len();
    if rest == "inf" {
        return Ok(Scalar::Float(if negative {
            f64::NEG_INFINITY
        } else {
            f64::INFINITY
        }));
    }
    if rest == "nan" {
        return Ok(Scalar::Float(if negative { -f64::NAN } else { f64::NAN }));
    }
    let rest_bytes = rest.as_bytes();
    if !signed && rest_bytes.len() > 1 && rest_bytes[0] == b'0' {
        let radix = match rest_bytes[1] {
            b'x' => Some(16),
            b'o' => Some(8),
            b'b' => Some(2),
            _ => None,
        };
        if let Some(radix) = radix {
            let digits = &rest[2..];
            if digits.is_empty() {
                return Err("expected digits after the base prefix");
            }
            let mut clean = String::with_capacity(digits.len());
            let mut previous_digit = false;
            for (index, byte) in digits.bytes().enumerate() {
                if byte == b'_' {
                    if !previous_digit || index + 1 == digits.len() {
                        return Err("an underscore must sit between digits");
                    }
                    previous_digit = false;
                } else if (byte as char).is_digit(radix) {
                    clean.push(byte as char);
                    previous_digit = true;
                } else {
                    return Err("invalid digit in the number");
                }
            }
            return match i64::from_str_radix(&clean, radix) {
                Ok(value) => Ok(Scalar::Int(value)),
                Err(_) => Err("the integer does not fit in 64 bits"),
            };
        }
    }
    // Decimal: integer part, optional fraction, optional exponent.
    let mut clean = String::with_capacity(token.len());
    if negative {
        clean.push('-');
    }
    let mut index = 0;
    let digits = |index: &mut usize, clean: &mut String| -> Result<usize, &'static str> {
        let begin = *index;
        let mut previous_digit = false;
        while let Some(byte) = rest_bytes.get(*index) {
            if byte.is_ascii_digit() {
                clean.push(*byte as char);
                previous_digit = true;
            } else if *byte == b'_' {
                if !previous_digit || !rest_bytes.get(*index + 1).is_some_and(u8::is_ascii_digit) {
                    return Err("an underscore must sit between digits");
                }
                previous_digit = false;
            } else {
                break;
            }
            *index += 1;
        }
        Ok(*index - begin)
    };
    let integer_digits = digits(&mut index, &mut clean)?;
    if integer_digits == 0 {
        return Err("expected a number");
    }
    let integer_text = &rest[..index];
    if integer_text.len() > 1 && integer_text.starts_with('0') {
        return Err("a number cannot start with a zero");
    }
    let mut float = false;
    if rest_bytes.get(index) == Some(&b'.') {
        float = true;
        clean.push('.');
        index += 1;
        if digits(&mut index, &mut clean)? == 0 {
            return Err("a fraction needs at least one digit");
        }
    }
    if matches!(rest_bytes.get(index), Some(b'e' | b'E')) {
        float = true;
        clean.push('e');
        index += 1;
        if let Some(sign @ (b'+' | b'-')) = rest_bytes.get(index) {
            clean.push(*sign as char);
            index += 1;
        }
        if digits(&mut index, &mut clean)? == 0 {
            return Err("an exponent needs at least one digit");
        }
    }
    if index != rest_bytes.len() {
        return Err("unexpected characters in the number");
    }
    if float {
        clean
            .parse::<f64>()
            .map(Scalar::Float)
            .map_err(|_| "invalid float")
    } else {
        clean
            .parse::<i64>()
            .map(Scalar::Int)
            .map_err(|_| "the integer does not fit in 64 bits")
    }
}

impl From<Datetime> for Scalar {
    fn from(moment: Datetime) -> Scalar {
        Scalar::Date(moment)
    }
}
