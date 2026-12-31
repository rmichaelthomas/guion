//! HTTP responses read as they arrive, behind `Op::HttpStream`.
//!
//! A stream is an integer handle in a table that lives with the program's sockets: parallel
//! workers and tasks share it, each stream has its own lock, and whatever is open is closed when
//! the program ends. Opening one goes through the same grant, checks and redirects as
//! `http_request`. Every wait is bounded, and so are the bytes a stream may hold in all, both as
//! sent and as decoded.
use super::http_client::{
    content_coding, deadline_after, has_zlib_header, invalid_encoding, network_timeout,
    open_response, transport_error, Coding, HostHttpClient, HttpRequestBytes,
};
use super::{http_error, Budget, HostPolicy, RuntimeError, Shared, SharedText, Span, Value};
use guion_model::{BigInt, HttpErrorValue, HttpStreamFunction};
use guion_vm_core::deflate::{Format, InflateReader};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

const MAX_OPEN_STREAMS: usize = 64;
/// The most one read gives back.
const MAX_READ_BYTES: usize = 1024 * 1024;
/// How much is taken off the connection at a time.
const WIRE_BYTES: usize = 64 * 1024;

/// The open streams of one program; a clone is the same table.
#[derive(Debug, Clone, Default)]
pub(crate) struct Streams {
    state: Arc<Mutex<Table>>,
}

#[derive(Debug, Default)]
struct Table {
    open: HashMap<i64, Arc<Mutex<Stream>>>,
    next: i64,
    /// The client for the last `extra_ca_pem` a program gave, so that its connections are reused.
    trusting: Option<(String, Arc<HostHttpClient>)>,
}

fn locked<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(|error| error.into_inner())
}

impl Streams {
    pub(crate) fn open_count(&self) -> usize {
        locked(&self.state).open.len()
    }

    pub(crate) fn close_all(&self) {
        let mut table = locked(&self.state);
        table.open.clear();
        table.trusting = None;
    }

    fn check_room(&self) -> Result<(), HttpErrorValue> {
        if self.open_count() < MAX_OPEN_STREAMS {
            return Ok(());
        }
        Err(http_error(
            "R_HTTP_LIMIT",
            format!("at most {MAX_OPEN_STREAMS} HTTP streams may be open at once; close one with http_stream_close"),
        ))
    }

    fn insert(&self, stream: Stream) -> Result<i64, HttpErrorValue> {
        self.check_room()?;
        let mut table = locked(&self.state);
        table.next += 1;
        let handle = table.next;
        table.open.insert(handle, Arc::new(Mutex::new(stream)));
        Ok(handle)
    }

    fn get(&self, handle: i64) -> Result<Arc<Mutex<Stream>>, HttpErrorValue> {
        locked(&self.state)
            .open
            .get(&handle)
            .cloned()
            .ok_or_else(|| http_error("R_HTTP_STREAM", "the HTTP stream is not open"))
    }

    fn trusting(&self, pem: &str) -> Result<Arc<HostHttpClient>, HttpErrorValue> {
        if let Some((held, client)) = &locked(&self.state).trusting {
            if held == pem {
                return Ok(Arc::clone(client));
            }
        }
        let roots = super::net_ops::parse_certificates(pem)
            .map_err(|failure| http_error("R_HTTP_CERTIFICATE", failure.message))?;
        if roots.is_empty() {
            return Err(http_error(
                "R_HTTP_CERTIFICATE",
                "extra_ca_pem holds no certificate",
            ));
        }
        let client = HostHttpClient::trusting(roots.iter().map(|root| root.to_vec()).collect())
            .map_err(|error| http_error("R_HTTP_CERTIFICATE", error))?;
        let client = Arc::new(client);
        locked(&self.state).trusting = Some((pem.to_owned(), Arc::clone(&client)));
        Ok(client)
    }
}

/// What a decoder says to the stream it belongs to.
enum Event {
    /// It has used up what it was given.
    Hungry,
    Output(Vec<u8>),
    Done(Result<(), HttpErrorValue>),
}

/// The bytes of the connection as a decoder reads them.
struct Feed {
    input: Receiver<Vec<u8>>,
    events: SyncSender<Event>,
    held: Vec<u8>,
    at: usize,
    /// Whether anything has been asked for. A decoder starts with input on its way.
    asked: bool,
    ended: bool,
}

impl Read for Feed {
    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        if self.at == self.held.len() && !self.ended {
            let gone = || std::io::Error::other("the stream was closed");
            if self.asked {
                self.events.send(Event::Hungry).map_err(|_| gone())?;
            }
            self.asked = true;
            self.held = self.input.recv().map_err(|_| gone())?;
            self.at = 0;
            self.ended = self.held.is_empty();
        }
        let count = buffer.len().min(self.held.len() - self.at);
        buffer[..count].copy_from_slice(&self.held[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}

/// A decoder running in a thread of its own, which takes input only when it has given out
/// everything it could make of what came before. It is started when the first input is ready, and
/// ends when its stream is dropped.
#[derive(Debug)]
struct Decoder {
    input: SyncSender<Vec<u8>>,
    events: Receiver<Event>,
    hungry: bool,
}

impl Decoder {
    fn start(coding: Coding, limit: usize) -> Result<Self, HttpErrorValue> {
        let (input, received) = sync_channel(1);
        let (sender, events) = sync_channel(1);
        std::thread::Builder::new()
            .name("guion-http-decode".into())
            .spawn(move || {
                let feed = Feed {
                    input: received,
                    events: sender.clone(),
                    held: Vec::new(),
                    at: 0,
                    asked: false,
                    ended: false,
                };
                let result = decode(coding, feed, limit, &sender);
                // Nobody listens once the stream is closed.
                let _ = sender.send(Event::Done(result));
            })
            .map_err(|error| {
                http_error(
                    "R_HTTP_CLIENT",
                    format!("cannot start a thread to decode the response: {error}"),
                )
            })?;
        Ok(Self {
            input,
            events,
            hungry: false,
        })
    }
}

fn decode(
    coding: Coding,
    mut feed: Feed,
    limit: usize,
    events: &SyncSender<Event>,
) -> Result<(), HttpErrorValue> {
    let name = match coding {
        Coding::Zstd => "zstd",
        Coding::Brotli => "brotli",
        Coding::Gzip => "gzip",
        Coding::Deflate => "deflate",
    };
    let mut sink = |bytes: &[u8]| {
        // Failing to send means the stream was closed: the next read of the feed says so.
        let _ = events.send(Event::Output(bytes.to_vec()));
        Ok(())
    };
    let found = match coding {
        Coding::Zstd => guion_vm_core::zstd::decompress_arriving(feed, limit as u64, &mut sink)
            .0
            .map(|_| ()),
        Coding::Brotli => guion_vm_core::brotli::decompress_arriving(
            feed,
            limit as u64,
            guion_vm_core::brotli::DEFAULT_MAX_WINDOW_LOG,
            &mut sink,
        )
        .0
        .map(|_| ()),
        Coding::Gzip => inflate(feed, Format::Gzip, limit, &mut sink),
        Coding::Deflate => {
            // The first two bytes tell the zlib format from a raw deflate stream.
            let mut first = Vec::new();
            feed.by_ref()
                .take(2)
                .read_to_end(&mut first)
                .map_err(|_| invalid_encoding(name))?;
            let format = if has_zlib_header(&first) {
                Format::Zlib
            } else {
                Format::Raw
            };
            inflate(
                std::io::Cursor::new(first).chain(feed),
                format,
                limit,
                &mut sink,
            )
        }
    };
    found.map_err(|failure| {
        if failure.code == "E_COMPRESS_LIMIT" {
            stream_limit_error(limit)
        } else {
            invalid_encoding(name)
        }
    })
}

type Failure = guion_vm_core::compress::CompressFailure;

fn inflate(
    input: impl Read,
    format: Format,
    limit: usize,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), Failure>,
) -> Result<(), Failure> {
    let mut reader = InflateReader::new(input, format, limit as u64);
    while let Some(chunk) = reader.next_chunk()? {
        sink(chunk)?;
    }
    Ok(())
}

fn stream_limit_error(limit: usize) -> HttpErrorValue {
    http_error(
        "R_HTTP_LIMIT",
        format!(
            "HTTP stream exceeds the configured byte limit; `[network].max_stream_bytes` in guion.toml sets it (now {limit})"
        ),
    )
}

/// One response being read.
#[derive(Debug)]
struct Stream {
    body: guion_http::Body,
    /// What the body is encoded with, until its first byte starts the decoder.
    coding: Option<Coding>,
    decoder: Option<Decoder>,
    /// Bytes for the program that it has not taken, from `at`.
    ready: Vec<u8>,
    at: usize,
    ended: bool,
    /// Why nothing more can be read.
    failed: Option<HttpErrorValue>,
}

/// The limits on one wait for data.
struct Wait<'a> {
    policy: &'a HostPolicy,
    budget: &'a Budget,
    idle: Duration,
}

impl Stream {
    fn unread(&self) -> &[u8] {
        &self.ready[self.at..]
    }

    fn take(&mut self, count: usize) -> Vec<u8> {
        let taken = self.ready[self.at..self.at + count].to_vec();
        self.at += count;
        if self.at == self.ready.len() {
            self.ready.clear();
            self.at = 0;
        }
        taken
    }

    /// Waits for more bytes and puts them after the unread ones; `false` at the end. A wait that
    /// was too short loses nothing, and any other failure is the end of the stream.
    fn more(&mut self, wait: &Wait<'_>) -> Result<bool, HttpErrorValue> {
        if self.ended {
            return Ok(false);
        }
        if let Some(error) = &self.failed {
            return Err(error.clone());
        }
        // A sender of a byte at a time does not keep an item past its deadline.
        if wait.policy.deadline_passed() {
            return Err(http_error(
                "R_HTTP_TIMEOUT",
                "the item's deadline passed while it read an HTTP stream",
            ));
        }
        if self.at > 0 {
            self.ready.drain(..self.at);
            self.at = 0;
        }
        let result = self.receive(wait);
        match &result {
            Ok(true) => {}
            Ok(false) => self.finish(),
            Err(error) if matches!(error.code.as_ref(), "R_HTTP_TIMEOUT" | "R_HTTP_CANCELLED") => {}
            Err(error) => {
                self.failed = Some(error.clone());
                self.decoder = None;
            }
        }
        result
    }

    fn finish(&mut self) {
        self.ended = true;
        self.decoder = None;
    }

    fn receive(&mut self, wait: &Wait<'_>) -> Result<bool, HttpErrorValue> {
        let before = self.ready.len();
        let mut deadline = deadline_after(wait.policy.cap(wait.idle))?;
        let cancelled = || wait.budget.is_cancelled();
        loop {
            // A running decoder is asked first: it may have more to give without more input.
            if let Some(decoder) = &mut self.decoder {
                while !decoder.hungry {
                    match decoder.events.recv_timeout(Duration::from_millis(5)) {
                        Ok(Event::Output(bytes)) => {
                            self.ready.extend_from_slice(&bytes);
                            return Ok(true);
                        }
                        Ok(Event::Hungry) => decoder.hungry = true,
                        Ok(Event::Done(result)) => return result.map(|()| false),
                        Err(RecvTimeoutError::Timeout) => {
                            if cancelled() {
                                return Err(http_error(
                                    "R_HTTP_CANCELLED",
                                    "HTTP request was cancelled",
                                ));
                            }
                        }
                        Err(RecvTimeoutError::Disconnected) => {
                            return Err(http_error(
                                "R_HTTP_ENCODING",
                                "the decoder of the HTTP response stopped",
                            ));
                        }
                    }
                }
            }
            let mut wire = Vec::new();
            let direct = self.coding.is_none();
            let count = self
                .body
                .read(
                    if direct { &mut self.ready } else { &mut wire },
                    WIRE_BYTES,
                    guion_http::Control {
                        deadline,
                        cancelled: &cancelled,
                    },
                )
                .map_err(|error| match error {
                    guion_http::Error::Timeout => http_error(
                        "R_HTTP_TIMEOUT",
                        format!(
                            "nothing arrived on the HTTP stream for {} ms; a read waits its idle_timeout_ms, or the project's limit when that is less: {}",
                            wait.policy.cap(wait.idle).as_millis(),
                            network_timeout(wait.policy)
                        ),
                    ),
                    guion_http::Error::TooLarge => {
                        stream_limit_error(wait.policy.max_http_stream_bytes)
                    }
                    other => transport_error(other, "could not read HTTP response", wait.policy),
                })?;
            if direct {
                return Ok(self.ready.len() > before);
            }
            let decoder = match (&mut self.decoder, self.coding) {
                (Some(decoder), _) => decoder,
                // An encoding named on a body with nothing in it is no failure.
                (None, _) if count == 0 => return Ok(false),
                (slot, coding) => slot.insert(Decoder::start(
                    coding.unwrap_or(Coding::Gzip),
                    wait.policy.max_http_stream_bytes,
                )?),
            };
            // It took everything it had been given, so this does not wait.
            decoder.hungry = false;
            let _ = decoder.input.send(wire);
            // Something came, though the decoder may make nothing of it yet.
            deadline = deadline_after(wait.policy.cap(wait.idle))?;
        }
    }

    fn read(&mut self, most: usize, wait: &Wait<'_>) -> Result<Vec<u8>, HttpErrorValue> {
        while self.unread().is_empty() {
            if !self.more(wait)? {
                return Ok(Vec::new());
            }
        }
        Ok(self.take(most.min(self.unread().len())))
    }

    fn line(&mut self, most: usize, wait: &Wait<'_>) -> Result<Option<String>, HttpErrorValue> {
        let mut searched = 0;
        let (length, ending) = loop {
            if let Some(at) = self.unread()[searched..]
                .iter()
                .position(|&byte| byte == b'\n')
            {
                break (searched + at, 1);
            }
            searched = self.unread().len();
            // One more than the limit, for a line of just that length that ends in "\r\n".
            if searched > most.saturating_add(1) {
                break (searched, 0);
            }
            if !self.more(wait)? {
                if searched == 0 {
                    return Ok(None);
                }
                break (searched, 0);
            }
        };
        let carriage = usize::from(ending == 1 && self.unread()[..length].ends_with(b"\r"));
        if length - carriage > most {
            // It stays unread: `http_stream_read` can still take it.
            return Err(http_error(
                "R_HTTP_LIMIT",
                format!("a line of the HTTP stream is longer than {most} bytes"),
            ));
        }
        let mut line = self.take(length + ending);
        line.truncate(length - carriage);
        String::from_utf8(line).map(Some).map_err(|_| {
            http_error(
                "R_HTTP_ENCODING",
                "a line of the HTTP stream is not valid UTF-8",
            )
        })
    }
}

fn type_error(span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_TYPE_INVALID",
        "HTTP stream function received an invalid operand",
        span,
    )
}

/// A positive number of milliseconds, no more than the project's limit.
fn wait_of(policy: &HostPolicy, value: &BigInt, name: &str) -> Result<Duration, HttpErrorValue> {
    match value.to_usize().and_then(|value| u64::try_from(value).ok()) {
        Some(value) if value > 0 => Ok(policy.http_timeout.min(Duration::from_millis(value))),
        _ => Err(http_error(
            "R_HTTP_TIMEOUT",
            format!("{name} must be a positive 64-bit integer"),
        )),
    }
}

pub(crate) fn run(
    policy: &HostPolicy,
    streams: &Streams,
    shared: &Arc<HostHttpClient>,
    function: HttpStreamFunction,
    operands: &[Value],
    budget: &Budget,
    span: Span,
) -> Result<Value, RuntimeError> {
    let outcome = match (function, operands) {
        (
            HttpStreamFunction::Open,
            [Value::Text(method), Value::Text(url), Value::Map(headers), Value::Bytes(body), Value::Int(timeout), Value::Text(extra_ca_pem)],
        ) => {
            let mut sent = BTreeMap::new();
            for (name, value) in headers.iter() {
                let Value::Text(value) = value else {
                    return Err(type_error(span));
                };
                sent.insert(name.to_string(), value.to_string());
            }
            wait_of(policy, timeout, "timeout_ms").and_then(|timeout| {
                open(
                    policy,
                    streams,
                    shared,
                    &HttpRequestBytes {
                        method,
                        input: url,
                        headers: &sent,
                        body,
                        timeout: policy.cap(timeout),
                    },
                    extra_ca_pem,
                    budget,
                )
            })
        }
        (
            HttpStreamFunction::Read | HttpStreamFunction::ReadLine,
            [Value::Int(handle), Value::Int(most), Value::Int(idle)],
        ) => {
            let handle = handle.to_i64().unwrap_or(-1);
            let ceiling = if function == HttpStreamFunction::Read {
                MAX_READ_BYTES
            } else {
                policy.max_text_bytes
            };
            // A number too large for the machine is as much as the ceiling.
            let most = if *most < BigInt::from_i64(1) {
                Err(http_error("R_HTTP_LIMIT", "max_bytes must be at least 1"))
            } else {
                Ok(most.to_usize().unwrap_or(usize::MAX).min(ceiling))
            };
            most.and_then(|most| {
                let wait = Wait {
                    policy,
                    budget,
                    idle: wait_of(policy, idle, "idle_timeout_ms")?,
                };
                let stream = streams.get(handle)?;
                let mut stream = locked(&stream);
                if function == HttpStreamFunction::Read {
                    stream
                        .read(most, &wait)
                        .map(|bytes| Value::Bytes(Shared::new(bytes)))
                } else {
                    stream.line(most, &wait).map(|line| match line {
                        Some(line) => {
                            Value::OptionSome(Box::new(Value::Text(SharedText::from(line))))
                        }
                        None => Value::OptionNone,
                    })
                }
            })
        }
        (HttpStreamFunction::Close, [Value::Int(handle)]) => {
            let closed = handle
                .to_i64()
                .and_then(|handle| locked(&streams.state).open.remove(&handle));
            drop(closed);
            return Ok(Value::Unit);
        }
        _ => return Err(type_error(span)),
    };
    Ok(match outcome {
        Ok(value) => Value::ResultOk(Box::new(value)),
        Err(mut error) => {
            error.trace.push(span);
            Value::ResultErr(Box::new(Value::HttpError(Box::new(error))))
        }
    })
}

fn open(
    policy: &HostPolicy,
    streams: &Streams,
    shared: &Arc<HostHttpClient>,
    request: &HttpRequestBytes<'_>,
    extra_ca_pem: &str,
    budget: &Budget,
) -> Result<Value, HttpErrorValue> {
    // Asked before anything is sent.
    streams.check_room()?;
    let client = if extra_ca_pem.is_empty() {
        Arc::clone(shared)
    } else {
        streams.trusting(extra_ca_pem)?
    };
    let cancelled = || budget.is_cancelled();
    let (response, mut headers) = open_response(
        &client.client,
        policy,
        request,
        guion_http::Control {
            deadline: deadline_after(request.timeout)?,
            cancelled: &cancelled,
        },
    )?;
    let status = response.status();
    let limit = policy.max_http_stream_bytes;
    let body = response
        .into_body(limit as u64)
        .map_err(|error| match error {
            guion_http::Error::TooLarge => stream_limit_error(limit),
            other => transport_error(other, "could not read HTTP response", policy),
        })?;
    let mut coding = None;
    if !body.is_done() {
        coding = content_coding(&headers)?;
        if coding.is_some() {
            headers.remove("content-encoding");
            headers.remove("content-length");
        }
    }
    let handle = streams.insert(Stream {
        body,
        coding,
        decoder: None,
        ready: Vec::new(),
        at: 0,
        ended: false,
        failed: None,
    })?;
    Ok(Value::Record(
        "HttpStream".into(),
        Shared::new(vec![
            Value::Int(BigInt::from_i64(i64::from(status))),
            Value::Map(Shared::new(
                headers
                    .into_iter()
                    .map(|(name, value)| (name, Value::Text(value.into())))
                    .collect(),
            )),
            Value::Int(BigInt::from_i64(handle)),
        ]),
    ))
}
