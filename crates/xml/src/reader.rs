//! The stream form: events in document order, holding memory in proportion to nesting depth.
//!
//! Input arrives in pieces ([`Reader::feed`]); [`Reader::next`] answers an event, or
//! [`Pull::NeedInput`] when the next construct is not all there yet. Text already turned into
//! events is dropped from the buffer, so the reader keeps at most the construct being read, the
//! piece it arrived in, and the names of the open elements.

use crate::detect::detect;
use crate::driver::{Driver, Item, Name, Step};
use crate::error::{limit, Limits, XmlError, ENCODING};
use crate::lexer::{attribute_value, text_value, Lexer};
use crate::tree::lex_error;
use guion_encodings::Decoder;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventKind {
    Start,
    End,
    Text,
    CData,
    Comment,
    Instruction,
    Eof,
}

impl EventKind {
    pub fn name(self) -> &'static str {
        match self {
            EventKind::Start => "start",
            EventKind::End => "end",
            EventKind::Text => "text",
            EventKind::CData => "cdata",
            EventKind::Comment => "comment",
            EventKind::Instruction => "instruction",
            EventKind::Eof => "eof",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub kind: EventKind,
    /// Start and end: the element. Instruction: the target, as `local`.
    pub name: Name,
    /// Start only: every attribute, namespace declarations included.
    pub attributes: Vec<(Name, String)>,
    /// Text, CDATA, comment, instruction data.
    pub text: String,
    /// A start written `<a/>`; its end event still follows.
    pub empty: bool,
}

impl Event {
    fn new(kind: EventKind) -> Self {
        Event {
            kind,
            name: Name::default(),
            attributes: Vec::new(),
            text: String::new(),
            empty: false,
        }
    }
}

#[derive(Debug)]
pub enum Pull {
    Event(Event),
    NeedInput,
}

/// Pieces of a whole in-memory source are decoded this many bytes at a time.
const PIECE: usize = 64 * 1024;

pub struct Reader {
    limits: Limits,
    head: Vec<u8>,
    decoder: Option<Decoder>,
    buf: String,
    pos: usize,
    dropped: bool,
    base_line: usize,
    base_column: usize,
    eof: bool,
    total: u64,
    driver: Driver,
    open: Vec<Name>,
    pending_end: Option<Name>,
    done: bool,
    failed: Option<XmlError>,
    need: usize,
    skip_to: Option<usize>,
    /// A whole source given at once, decoded piece by piece as the reader advances.
    source: Vec<u8>,
    source_pos: usize,
    memory: bool,
}

fn normalize_lines(raw: &str) -> String {
    if raw.contains('\r') {
        raw.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        raw.to_owned()
    }
}

impl Reader {
    /// A reader waiting for input.
    pub fn new(limits: Limits) -> Self {
        Reader {
            limits,
            head: Vec::new(),
            decoder: None,
            buf: String::new(),
            pos: 0,
            dropped: false,
            base_line: 0,
            base_column: 0,
            eof: false,
            total: 0,
            driver: Driver::new(),
            open: Vec::new(),
            pending_end: None,
            done: false,
            failed: None,
            need: 0,
            skip_to: None,
            source: Vec::new(),
            source_pos: 0,
            memory: false,
        }
    }

    /// A reader over a whole source held in memory.
    pub fn from_bytes(source: &[u8], limits: Limits) -> Result<Self, XmlError> {
        if source.len() as u64 > limits.max_bytes {
            return Err(limit("max_bytes", limits.max_bytes));
        }
        let mut reader = Reader::new(limits);
        reader.source = source.to_vec();
        reader.memory = true;
        Ok(reader)
    }

    /// Bytes fed so far.
    pub fn offset(&self) -> u64 {
        self.total
    }

    /// Whether the reader was told no more input follows.
    pub fn at_end_of_input(&self) -> bool {
        self.eof
    }

    /// The element names open where the reader stands, outermost first.
    pub fn depth(&self) -> usize {
        self.open.len()
    }

    /// Adds input. `last` says nothing follows it.
    pub fn feed(&mut self, bytes: &[u8], last: bool) -> Result<(), XmlError> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        let result = self.feed_inner(bytes, last);
        if let Err(error) = &result {
            self.failed = Some(error.clone());
        }
        result
    }

    fn feed_inner(&mut self, bytes: &[u8], last: bool) -> Result<(), XmlError> {
        if self.eof {
            return Ok(());
        }
        self.total += bytes.len() as u64;
        if self.total > self.limits.max_bytes {
            return Err(limit("max_bytes", self.limits.max_bytes));
        }
        self.eof = last;
        self.compact();
        let mut input: &[u8] = bytes;
        let mut head = Vec::new();
        if self.decoder.is_none() {
            self.head.extend_from_slice(bytes);
            match detect(&self.head, last)? {
                None => return Ok(()),
                Some(detected) => {
                    self.decoder = Some(Decoder::new(detected.encoding));
                    head = std::mem::take(&mut self.head);
                    input = &head;
                }
            }
        }
        let decoder = self.decoder.as_mut().unwrap();
        decoder
            .decode(input, last, &mut self.buf, true)
            .map_err(|error| {
                XmlError::new(
                    ENCODING,
                    format!(
                        "the document is not valid {} at byte {}",
                        decoder.encoding().name(),
                        error.offset
                    ),
                )
            })?;
        drop(head);
        Ok(())
    }

    /// Drops text already read, keeping line numbers right.
    fn compact(&mut self) {
        if self.pos == 0 || (self.pos < PIECE && self.pos * 2 < self.buf.len()) {
            return;
        }
        let dropped = &self.buf[..self.pos];
        let newlines = dropped.bytes().filter(|b| *b == b'\n').count();
        let after_last = match dropped.rfind('\n') {
            Some(at) => dropped[at + 1..].chars().count(),
            None => self.base_column + dropped.chars().count(),
        };
        self.base_column = after_last;
        self.base_line += newlines;
        self.buf.drain(..self.pos);
        self.pos = 0;
        self.dropped = true;
    }

    fn error_at(&self, error: crate::lexer::LexError) -> XmlError {
        let mut error = lex_error(&self.buf, self.base_line, error);
        if error.line == self.base_line + 1 {
            error.column += self.base_column;
        }
        error
    }

    /// The next event, or `NeedInput` when more bytes must be fed first.
    pub fn pull(&mut self) -> Result<Pull, XmlError> {
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        let result = self.next_inner();
        if let Err(error) = &result {
            self.failed = Some(error.clone());
        }
        result
    }

    /// Feeds the next piece of an in-memory source. `false` when there is none to feed.
    fn ensure_input(&mut self) -> Result<bool, XmlError> {
        if !self.memory || self.eof {
            return Ok(false);
        }
        let end = (self.source_pos + PIECE.max(self.need)).min(self.source.len());
        let piece = self.source[self.source_pos..end].to_vec();
        self.source_pos = end;
        self.feed(&piece, end == self.source.len())?;
        Ok(true)
    }

    fn next_inner(&mut self) -> Result<Pull, XmlError> {
        if let Some(name) = self.pending_end.take() {
            let mut event = Event::new(EventKind::End);
            event.name = name;
            return Ok(Pull::Event(event));
        }
        if self.done {
            return Ok(Pull::Event(Event::new(EventKind::Eof)));
        }
        loop {
            if self.decoder.is_none() || (!self.eof && self.buf.len() - self.pos < self.need) {
                if self.ensure_input()? {
                    continue;
                }
                if !self.eof || self.decoder.is_none() {
                    return Ok(Pull::NeedInput);
                }
            }
            let lexer = Lexer::new(&self.buf, self.eof, &self.limits);
            let document_start = !self.dropped && self.pos == 0;
            let step = self
                .driver
                .next(&lexer, self.pos, document_start)
                .map_err(|error| self.error_at(error))?;
            let (item, next) = match step {
                Step::NeedMore => {
                    // Wait until the text left has doubled before lexing again, so a long
                    // construct arriving in small pieces is not rescanned for each piece.
                    let pending = self.buf.len() - self.pos;
                    self.need = (pending * 2).max(pending + 1);
                    if self.ensure_input()? {
                        continue;
                    }
                    return Ok(Pull::NeedInput);
                }
                Step::Item(item, next) => (item, next),
            };
            self.need = 0;
            let buf = &self.buf;
            let event = match item {
                Item::Start {
                    name, attrs, empty, ..
                } => {
                    let mut event = Event::new(EventKind::Start);
                    event.attributes = attrs
                        .into_iter()
                        .map(|attr| {
                            (
                                attr.name,
                                attribute_value(&buf[attr.raw.value]).into_owned(),
                            )
                        })
                        .collect();
                    event.empty = empty;
                    if empty {
                        self.pending_end = Some(name.clone());
                    } else {
                        self.open.push(name.clone());
                    }
                    event.name = name;
                    Some(event)
                }
                Item::End { .. } => {
                    let mut event = Event::new(EventKind::End);
                    event.name = self.open.pop().unwrap_or_default();
                    Some(event)
                }
                Item::Text { span } => {
                    let mut event = Event::new(EventKind::Text);
                    event.text = text_value(&buf[span]).into_owned();
                    Some(event)
                }
                Item::CData { content, .. } => {
                    let mut event = Event::new(EventKind::CData);
                    event.text = normalize_lines(&buf[content]);
                    Some(event)
                }
                Item::Comment { content, .. } => {
                    let mut event = Event::new(EventKind::Comment);
                    event.text = normalize_lines(&buf[content]);
                    Some(event)
                }
                Item::Pi { target, data, .. } => {
                    let mut event = Event::new(EventKind::Instruction);
                    event.name.local = buf[target].to_owned();
                    event.text = normalize_lines(&buf[data]);
                    Some(event)
                }
                Item::Outside { .. } => None,
                Item::Eof => {
                    self.done = true;
                    Some(Event::new(EventKind::Eof))
                }
            };
            self.pos = next;
            if let Some(event) = event {
                return Ok(Pull::Event(event));
            }
        }
    }

    /// After a start event, reads on to just past its end. `Ok(false)` means more input is
    /// needed: feed it and call `skip` again to continue.
    pub fn skip(&mut self) -> Result<bool, XmlError> {
        if self.skip_to.is_none() {
            if self.pending_end.take().is_some() {
                return Ok(true);
            }
            if self.open.is_empty() {
                return Ok(true);
            }
            self.skip_to = Some(self.open.len() - 1);
        }
        let target = self.skip_to.unwrap();
        loop {
            match self.pull()? {
                Pull::NeedInput => return Ok(false),
                Pull::Event(event) => {
                    if event.kind == EventKind::Eof {
                        self.skip_to = None;
                        return Ok(true);
                    }
                    if event.kind == EventKind::End
                        && self.open.len() == target
                        && self.pending_end.is_none()
                    {
                        self.skip_to = None;
                        return Ok(true);
                    }
                }
            }
        }
    }
}
