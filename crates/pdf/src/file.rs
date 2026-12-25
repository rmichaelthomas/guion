//! The file structure (ISO 32000 7.5): cross-reference tables and streams, object streams,
//! incremental updates, and a scan of the whole file when the table is wrong.

use guion_sort::ColdSort as _;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use crate::crypt::Security;
use crate::filter;
use crate::object::{is_regular, is_space, Dict, Object, Parser, Stream, Token};
use crate::{Error, Limits};

#[derive(Clone, Copy, Debug)]
enum Entry {
    Free,
    At(usize),
    /// In the object stream with this number.
    In(u32),
}

/// One object stream, decoded: the objects it holds by number.
type Packed = Rc<HashMap<u32, Object>>;

pub struct File<'a> {
    data: &'a [u8],
    /// Bytes before `%PDF`, which offsets in the file do not count.
    base: usize,
    entries: HashMap<u32, Entry>,
    pub trailer: Dict,
    security: Option<Security>,
    encrypt_object: Option<u32>,
    cache: RefCell<HashMap<u32, Object>>,
    packed: RefCell<HashMap<u32, Packed>>,
    resolving: RefCell<HashSet<u32>>,
    repaired: Cell<bool>,
    /// Bytes of decoded streams still allowed.
    budget: Cell<usize>,
    /// Set once a limit is passed; the read ends with it.
    pub exceeded: RefCell<Option<Error>>,
    pub limits: Limits,
}

fn find(data: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let first = *needle.first()?;
    let mut at = from;
    while at + needle.len() <= data.len() {
        let next = data[at..].iter().position(|&b| b == first)? + at;
        if data[next..].starts_with(needle) {
            return Some(next);
        }
        at = next + 1;
    }
    None
}

impl<'a> File<'a> {
    pub fn open(data: &'a [u8], password: &[u8], limits: Limits) -> Result<File<'a>, Error> {
        let head = &data[..data.len().min(4096)];
        let Some(base) = find(head, b"%PDF-", 0) else {
            return Err(Error::format("the data is not a PDF file"));
        };
        let mut file = File {
            data,
            base,
            entries: HashMap::new(),
            trailer: Dict::default(),
            security: None,
            encrypt_object: None,
            cache: RefCell::default(),
            packed: RefCell::default(),
            resolving: RefCell::default(),
            repaired: Cell::new(false),
            budget: Cell::new(limits.max_decoded_bytes),
            exceeded: RefCell::new(None),
            limits,
        };
        let read = file.read_tables();
        if read.is_err() || file.trailer.get("Root") == &Object::Null {
            file.repair()?;
        }
        file.open_security(password)?;
        if file.resolve_key(&file.trailer, "Root").as_dict().is_none() {
            file.repair_and_reset()?;
        }
        if file.resolve_key(&file.trailer, "Root").as_dict().is_none() {
            file.check()?;
            return Err(Error::format("the file has no document catalog"));
        }
        Ok(file)
    }

    pub fn version(&self) -> String {
        let at = self.base + 5;
        let digits = self.data[at..self.data.len().min(at + 8)]
            .iter()
            .take_while(|&&b| b.is_ascii_digit() || b == b'.')
            .map(|&b| b as char)
            .collect::<String>();
        digits
    }

    pub fn encrypted(&self) -> bool {
        self.security.is_some()
    }

    pub fn check(&self) -> Result<(), Error> {
        match &*self.exceeded.borrow() {
            Some(error) => Err(error.clone()),
            None => Ok(()),
        }
    }

    fn fail(&self, error: Error) {
        self.exceeded.borrow_mut().get_or_insert(error);
    }

    fn open_security(&mut self, password: &[u8]) -> Result<(), Error> {
        let entry = self.trailer.get("Encrypt").clone();
        if entry == Object::Null {
            return Ok(());
        }
        if let Object::Ref(number, _) = entry {
            self.encrypt_object = Some(number);
        }
        let resolved = self.resolve(&entry);
        let Some(dict) = resolved.as_dict() else {
            return Err(Error::format("the encryption dictionary is missing"));
        };
        let id = self
            .trailer
            .get("ID")
            .as_array()
            .and_then(|ids| ids.first())
            .and_then(|id| id.as_string())
            .unwrap_or(&[]);
        self.security = Some(Security::open(dict, id, password)?);
        self.cache.borrow_mut().clear();
        self.packed.borrow_mut().clear();
        Ok(())
    }

    fn read_tables(&mut self) -> Result<(), Error> {
        let tail = self.data.len().saturating_sub(4096);
        let mut at = None;
        let mut from = tail;
        while let Some(found) = find(self.data, b"startxref", from) {
            at = Some(found);
            from = found + 1;
        }
        let Some(at) = at else {
            return Err(Error::format("no startxref"));
        };
        let mut parser = Parser::new(self.data, at + 9);
        parser.references = false;
        let Object::Int(offset) = parser.object() else {
            return Err(Error::format("no cross-reference offset"));
        };
        let mut next = Some(offset);
        let mut seen = HashSet::new();
        while let Some(offset) = next.take() {
            let Some(offset) = usize::try_from(offset)
                .ok()
                .and_then(|o| o.checked_add(self.base))
                .filter(|&o| o < self.data.len())
            else {
                return Err(Error::format(
                    "a cross-reference offset is outside the file",
                ));
            };
            if !seen.insert(offset) || seen.len() > 4096 {
                break;
            }
            let trailer = self.read_section(offset)?;
            next = trailer.get("Prev").as_int();
            if let Some(hybrid) = trailer.get("XRefStm").as_int() {
                if let Ok(at) = usize::try_from(hybrid) {
                    let _ = self.read_section(at.saturating_add(self.base));
                }
            }
            for (key, value) in trailer.0 {
                if self.trailer.get(&key) == &Object::Null {
                    self.trailer.0.push((key, value));
                }
            }
        }
        Ok(())
    }

    fn add(&mut self, number: u32, entry: Entry) -> Result<(), Error> {
        if self.entries.len() >= self.limits.max_objects {
            return Err(Error::limit("objects"));
        }
        // Sections are read newest first, so the first entry for a number stands.
        self.entries.entry(number).or_insert(entry);
        Ok(())
    }

    fn read_section(&mut self, offset: usize) -> Result<Dict, Error> {
        let data = self.data;
        let mut parser = Parser::new(data, offset);
        parser.references = false;
        parser.skip_space();
        if data[parser.at..].starts_with(b"xref") {
            parser.at += 4;
            loop {
                parser.skip_space();
                if data[parser.at..].starts_with(b"trailer") {
                    parser.at += 7;
                    parser.references = true;
                    return match parser.object() {
                        Object::Dict(dict) => Ok((*dict).clone()),
                        _ => Err(Error::format("the trailer is not a dictionary")),
                    };
                }
                let (Object::Int(mut start), Object::Int(count)) =
                    (parser.object(), parser.object())
                else {
                    return Err(Error::format("a broken cross-reference table"));
                };
                for i in 0..count.max(0) {
                    let (Object::Int(offset), Object::Int(_)) = (parser.object(), parser.object())
                    else {
                        return Err(Error::format("a broken cross-reference entry"));
                    };
                    let Token::Word(kind) = parser.token(0) else {
                        return Err(Error::format("a broken cross-reference entry"));
                    };
                    // Some writers number the first subsection from 1 for a table that
                    // starts with the free head.
                    if i == 0 && start == 1 && kind == b"f" && offset == 0 {
                        start = 0;
                    }
                    let entry = match (kind, usize::try_from(offset)) {
                        (b"n", Ok(at)) if at > 0 => Entry::At(at.saturating_add(self.base)),
                        _ => Entry::Free,
                    };
                    if let Ok(number) = u32::try_from(start.saturating_add(i)) {
                        self.add(number, entry)?;
                    }
                }
            }
        }
        // A cross-reference stream.
        let Some((_, Object::Stream(stream))) = self.parse_at(offset) else {
            return Err(Error::format(
                "no cross-reference section where startxref points",
            ));
        };
        let dict = stream.dict.clone();
        let widths: Vec<usize> = dict
            .get("W")
            .as_array()
            .unwrap_or(&[])
            .iter()
            .map(|w| w.as_int().unwrap_or(0).clamp(0, 8) as usize)
            .collect();
        if widths.len() != 3 {
            return Err(Error::format("a cross-reference stream without /W"));
        }
        let chain = filter::chain(dict.get("Filter"), dict.get("DecodeParms"));
        let raw = filter::decode(&stream.data, &chain, self.budget.get())?;
        self.budget.set(self.budget.get().saturating_sub(raw.len()));
        let size = dict.get("Size").as_int().unwrap_or(0);
        let index: Vec<i64> = match dict.get("Index").as_array() {
            Some(items) => items.iter().filter_map(Object::as_int).collect(),
            None => vec![0, size],
        };
        let row = widths.iter().sum::<usize>().max(1);
        let mut rows = raw.chunks_exact(row);
        for pair in index.chunks_exact(2) {
            for i in 0..pair[1].max(0) {
                let Some(row) = rows.next() else {
                    break;
                };
                let mut at = 0;
                let mut field = |width: usize, default: u64| {
                    let value = row[at..at + width]
                        .iter()
                        .fold(0u64, |v, &b| (v << 8) | u64::from(b));
                    at += width;
                    if width == 0 {
                        default
                    } else {
                        value
                    }
                };
                let kind = field(widths[0], 1);
                let second = field(widths[1], 0);
                let _index = field(widths[2], 0);
                let entry = match kind {
                    1 => Entry::At((second as usize).saturating_add(self.base)),
                    2 => Entry::In(second as u32),
                    _ => Entry::Free,
                };
                if let Ok(number) = u32::try_from(pair[0].saturating_add(i)) {
                    self.add(number, entry)?;
                }
            }
        }
        Ok(dict)
    }

    /// Reads `n g obj ...` at `offset`: the number and the object.
    fn parse_at(&self, offset: usize) -> Option<(u32, Object)> {
        let data = self.data;
        let mut parser = Parser::new(data, offset);
        parser.references = false;
        let (Object::Int(number), Object::Int(generation)) = (parser.object(), parser.object())
        else {
            return None;
        };
        let Token::Word(b"obj") = parser.token(0) else {
            return None;
        };
        let number = u32::try_from(number).ok()?;
        let generation = u16::try_from(generation).unwrap_or(0);
        parser.references = true;
        let object = parser.object();
        let Object::Dict(dict) = &object else {
            return Some((number, object));
        };
        parser.skip_space();
        if !data[parser.at..].starts_with(b"stream") {
            return Some((number, object));
        }
        let mut start = parser.at + 6;
        if data.get(start) == Some(&b'\r') {
            start += 1;
        }
        if data.get(start) == Some(&b'\n') {
            start += 1;
        }
        let dict: Dict = (**dict).clone();
        // The length may itself be an object; a wrong one is replaced by where endstream is.
        let declared = match dict.get("Length") {
            Object::Int(n) => usize::try_from(*n).ok(),
            Object::Ref(n, _) if *n != number => match self.load(*n) {
                Object::Int(n) => usize::try_from(n).ok(),
                _ => None,
            },
            _ => None,
        };
        let fits = |length: usize| {
            let end = start.checked_add(length)?;
            let rest = data.get(end..data.len().min(end.checked_add(32)?))?;
            let skip = rest.iter().take_while(|&&b| is_space(b)).count();
            rest[skip..].starts_with(b"endstream").then_some(end)
        };
        let end = match declared.and_then(fits) {
            Some(end) => end,
            None => {
                let mut end = find(data, b"endstream", start).unwrap_or(data.len());
                while end > start && matches!(data[end - 1], b'\n' | b'\r') {
                    end -= 1;
                }
                end
            }
        };
        let body = &data[start.min(data.len())..end.max(start).min(data.len())];
        // The copy is charged, so a file whose streams overlap cannot grow without bound.
        if body.len() > self.budget.get() {
            self.fail(Error::limit("decoded streams"));
            return Some((number, Object::Null));
        }
        self.budget.set(self.budget.get() - body.len());
        let stream = Stream {
            dict,
            data: body.into(),
            id: (number, generation),
        };
        Some((number, Object::Stream(Rc::new(stream))))
    }

    /// Scans the whole file for `n g obj`, as readers do when the table is broken.
    fn repair(&mut self) -> Result<(), Error> {
        self.repaired.set(true);
        self.entries.clear();
        self.cache.borrow_mut().clear();
        self.packed.borrow_mut().clear();
        let data = self.data;
        let mut trailers: Vec<Dict> = Vec::new();
        let mut at = self.base;
        while let Some(found) = find(data, b"obj", at) {
            at = found + 3;
            if data.get(at).is_some_and(|&b| is_regular(b)) {
                continue;
            }
            // Walk back over `n g `.
            let mut i = found;
            let back = |i: &mut usize, test: fn(u8) -> bool| {
                let before = *i;
                while *i > 0 && test(data[*i - 1]) {
                    *i -= 1;
                }
                before - *i
            };
            if back(&mut i, is_space) == 0
                || back(&mut i, |b| b.is_ascii_digit()) == 0
                || back(&mut i, is_space) == 0
            {
                continue;
            }
            let end = i;
            if back(&mut i, |b| b.is_ascii_digit()) == 0 {
                continue;
            }
            if let Some(number) = std::str::from_utf8(&data[i..end])
                .ok()
                .and_then(|text| text.parse::<u32>().ok())
            {
                if self.entries.len() >= self.limits.max_objects {
                    return Err(Error::limit("objects"));
                }
                // A later definition replaces an earlier one.
                self.entries.insert(number, Entry::At(i));
            }
        }
        let mut at = self.base;
        while let Some(found) = find(data, b"trailer", at) {
            at = found + 7;
            if let Object::Dict(dict) = Parser::new(data, at).object() {
                trailers.push((*dict).clone());
            }
        }
        // Objects held in object streams, and the trailer keys of cross-reference streams.
        let mut numbers: Vec<(u32, usize)> = self
            .entries
            .iter()
            .filter_map(|(&n, e)| match e {
                Entry::At(at) => Some((n, *at)),
                _ => None,
            })
            .collect();
        numbers.cold_sort_by_key(|&(_, at)| at);
        let mut catalog = None;
        for (number, offset) in numbers {
            let head = &data[offset..data.len().min(offset + 1024)];
            if find(head, b"/ObjStm", 0).is_some() {
                for inside in self.packed_numbers(number) {
                    if self.entries.len() < self.limits.max_objects {
                        self.entries.entry(inside).or_insert(Entry::In(number));
                    }
                }
            } else if find(head, b"/XRef", 0).is_some() {
                if let Some((_, Object::Stream(stream))) = self.parse_at(offset) {
                    trailers.push(stream.dict.clone());
                }
            } else if find(head, b"/Catalog", 0).is_some() {
                catalog = Some(number);
            }
        }
        let mut trailer = Dict::default();
        for found in trailers.into_iter().rev() {
            for (key, value) in found.0 {
                if matches!(&*key, "Root" | "Info" | "Encrypt" | "ID")
                    && trailer.get(&key) == &Object::Null
                {
                    trailer.0.push((key, value));
                }
            }
        }
        if trailer.get("Root") == &Object::Null {
            if let Some(number) = catalog {
                trailer.0.push(("Root".into(), Object::Ref(number, 0)));
            }
        }
        self.trailer = trailer;
        self.check()
    }

    fn repair_and_reset(&mut self) -> Result<(), Error> {
        if self.repaired.get() {
            return Ok(());
        }
        let trailer = self.trailer.clone();
        self.repair()?;
        if self.trailer.get("Root") == &Object::Null {
            self.trailer = trailer;
        }
        Ok(())
    }

    fn packed_numbers(&self, stream: u32) -> Vec<u32> {
        let objects = self.object_stream(stream);
        let mut numbers: Vec<u32> = objects.keys().copied().collect();
        numbers.cold_sort_unstable();
        numbers
    }

    fn object_stream(&self, number: u32) -> Packed {
        if let Some(found) = self.packed.borrow().get(&number) {
            return found.clone();
        }
        // Held as empty while it is read, so a stream that holds itself ends.
        self.packed.borrow_mut().insert(number, Packed::default());
        let mut objects = HashMap::new();
        let holder = match self.entries.get(&number) {
            // The stream is decrypted as a whole; the objects in it are not again.
            Some(Entry::At(at)) => self
                .parse_at(*at)
                .map(|(_, object)| self.decrypt(object, number)),
            _ => None,
        };
        if let Some(Object::Stream(stream)) = holder {
            let data = self.stream_data(&stream);
            let count = self
                .resolve_key(&stream.dict, "N")
                .as_int()
                .unwrap_or(0)
                .clamp(0, self.limits.max_objects as i64);
            let first = self
                .resolve_key(&stream.dict, "First")
                .as_int()
                .unwrap_or(0);
            let first = usize::try_from(first).unwrap_or(0);
            let mut header = Parser::new(&data, 0);
            header.references = false;
            for _ in 0..count {
                let (Object::Int(n), Object::Int(offset)) = (header.object(), header.object())
                else {
                    break;
                };
                let at = first.saturating_add(usize::try_from(offset).unwrap_or(0));
                if at < data.len() {
                    if let Ok(n) = u32::try_from(n) {
                        objects.insert(n, Parser::new(&data, at).object());
                    }
                }
            }
        }
        let objects = Rc::new(objects);
        self.packed.borrow_mut().insert(number, objects.clone());
        objects
    }

    /// Object `number`, or `Null` for one that is free, missing or part of a cycle.
    fn load(&self, number: u32) -> Object {
        if let Some(found) = self.cache.borrow().get(&number) {
            return found.clone();
        }
        if self.resolving.borrow().len() > 64 || !self.resolving.borrow_mut().insert(number) {
            return Object::Null;
        }
        let object = match self.entries.get(&number) {
            Some(Entry::At(at)) => match self.parse_at(*at) {
                Some((found, object)) if found == number => self.decrypt(object, number),
                _ => Object::Null,
            },
            Some(Entry::In(stream)) => self
                .object_stream(*stream)
                .get(&number)
                .cloned()
                .unwrap_or(Object::Null),
            _ => Object::Null,
        };
        self.resolving.borrow_mut().remove(&number);
        self.cache.borrow_mut().insert(number, object.clone());
        object
    }

    /// Decrypts the strings of an object read from the file body.
    fn decrypt(&self, object: Object, number: u32) -> Object {
        let Some(security) = &self.security else {
            return object;
        };
        if self.encrypt_object == Some(number) {
            return object;
        }
        fn walk(security: &Security, object: Object, id: (u32, u16)) -> Object {
            match object {
                Object::String(s) => Object::String(security.string(&s, id).into()),
                Object::Array(items) => Object::Array(
                    items
                        .iter()
                        .map(|item| walk(security, item.clone(), id))
                        .collect(),
                ),
                Object::Dict(dict) => Object::Dict(Rc::new(walk_dict(security, &dict, id))),
                Object::Stream(stream) => {
                    let dict = walk_dict(security, &stream.dict, id);
                    let kind = dict.get("Type").as_name();
                    let clear =
                        kind == Some("XRef") || (kind == Some("Metadata") && !security.metadata);
                    let data = if clear {
                        stream.data.clone()
                    } else {
                        security.stream(&stream.data, stream.id).into()
                    };
                    Object::Stream(Rc::new(Stream {
                        dict,
                        data,
                        id: stream.id,
                    }))
                }
                other => other,
            }
        }
        fn walk_dict(security: &Security, dict: &Dict, id: (u32, u16)) -> Dict {
            Dict(
                dict.0
                    .iter()
                    .map(|(key, value)| (key.clone(), walk(security, value.clone(), id)))
                    .collect(),
            )
        }
        let generation = match &object {
            Object::Stream(stream) => stream.id.1,
            _ => self.generation(number),
        };
        walk(security, object, (number, generation))
    }

    fn generation(&self, number: u32) -> u16 {
        let Some(Entry::At(at)) = self.entries.get(&number) else {
            return 0;
        };
        let mut parser = Parser::new(self.data, *at);
        parser.references = false;
        let _ = parser.object();
        parser.object().as_int().unwrap_or(0).clamp(0, 65535) as u16
    }

    /// Follows references until a value that is not one.
    pub fn resolve(&self, object: &Object) -> Object {
        let mut current = object.clone();
        for _ in 0..32 {
            match current {
                Object::Ref(number, _) => current = self.load(number),
                other => return other,
            }
        }
        Object::Null
    }

    pub fn resolve_key(&self, dict: &Dict, key: &str) -> Object {
        self.resolve(dict.get(key))
    }

    /// The decoded bytes of a stream.
    pub fn stream_data(&self, stream: &Stream) -> Vec<u8> {
        let filter = self.resolve_key(&stream.dict, "Filter");
        let filter = match filter {
            Object::Array(items) => Object::Array(items.iter().map(|i| self.resolve(i)).collect()),
            other => other,
        };
        let params = self.resolve_key(&stream.dict, "DecodeParms");
        let params = match params {
            Object::Array(items) => Object::Array(items.iter().map(|i| self.resolve(i)).collect()),
            other => other,
        };
        let chain = filter::chain(&filter, &params);
        match filter::decode(&stream.data, &chain, self.budget.get()) {
            Ok(data) => {
                self.budget
                    .set(self.budget.get().saturating_sub(data.len()));
                data
            }
            Err(error) => {
                if error.code == "E_PDF_LIMIT" {
                    self.budget.set(0);
                    self.fail(error);
                }
                Vec::new()
            }
        }
    }

    /// The decoded bytes of the stream `object` is or refers to.
    pub fn data_of(&self, object: &Object) -> Option<Vec<u8>> {
        match self.resolve(object) {
            Object::Stream(stream) => Some(self.stream_data(&stream)),
            _ => None,
        }
    }
}
