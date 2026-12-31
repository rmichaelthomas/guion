//! A blocking HTTP/1.1 client (RFC 9110 and RFC 9112).
//!
//! [`Client::send`] writes one request and reads the response head; [`Response::read_body`] reads
//! the body under a byte limit. Every wait, name lookup and connect included, ends at the
//! request's deadline or when its cancel check says so. Redirects are not followed and content
//! encodings are not decoded: those are the caller's.
//!
//! Connections are kept and reused. A response whose framing is ambiguous (`Content-Length` with
//! `Transfer-Encoding`, differing lengths, a transfer coding other than `chunked`, malformed
//! chunks) is refused, and so is a request whose method or headers could carry a line break.

#![forbid(unsafe_code)]

mod connect;
mod proxy;
mod response;
mod transport;

pub use guion_url::{secrets, ParseError, Url};
pub use proxy::Proxies;
pub use response::{Body, Response};

use connect::{Connection, Pool};
use std::fmt;
use std::sync::Arc;
use std::time::{Duration, Instant};

/// What went wrong. A failure in [`Client::send`] happened before the response head was complete;
/// one in [`Response::read_body`] happened in the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// The deadline, or the connect timeout, passed.
    Timeout,
    /// The request's cancel check said to stop.
    Cancelled,
    /// The body is longer than the caller's limit.
    TooLarge,
    /// Anything else: connecting, TLS, the socket, or a response that is not valid HTTP.
    Failed(String),
}

impl fmt::Display for Error {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Timeout => formatter.write_str("the request timed out"),
            Error::Cancelled => formatter.write_str("the request was cancelled"),
            Error::TooLarge => formatter.write_str("the response body is too large"),
            Error::Failed(why) => formatter.write_str(why),
        }
    }
}

impl std::error::Error for Error {}

pub(crate) fn failed(why: impl Into<String>) -> Error {
    Error::Failed(why.into())
}

/// When a request has to stop.
#[derive(Clone, Copy)]
pub struct Control<'a> {
    pub deadline: Instant,
    /// Asked about every few milliseconds while the request waits.
    pub cancelled: &'a dyn Fn() -> bool,
}

impl Control<'_> {
    pub(crate) fn check(&self) -> Result<(), Error> {
        if (self.cancelled)() {
            return Err(Error::Cancelled);
        }
        if Instant::now() >= self.deadline {
            return Err(Error::Timeout);
        }
        Ok(())
    }
}

/// The longest a single socket wait lasts before the deadline and cancel check are looked at.
pub(crate) const SLICE: Duration = Duration::from_millis(5);

/// One request. `headers` are sent with lowercase names, after `accept: */*` when none of them is
/// `accept`; `host` and `content-length` are the client's.
pub struct Request<'a> {
    pub method: &'a str,
    pub url: &'a Url,
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
}

/// A client and its idle connections. It can be shared between threads.
pub struct Client {
    pool: Arc<Pool>,
    tls: Arc<rustls::ClientConfig>,
    proxies: Proxies,
    connect_timeout: Option<Duration>,
}

impl fmt::Debug for Client {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Client")
    }
}

/// How a client is set up.
#[derive(Default)]
pub struct Config {
    /// The proxies requests go through; none unless given.
    pub proxies: Proxies,
    /// A limit on making a connection, within the request's deadline.
    pub connect_timeout: Option<Duration>,
    /// Certificate authorities trusted as well as the built-in web roots (DER).
    pub extra_roots: Vec<Vec<u8>>,
}

impl Client {
    pub fn new(config: Config) -> Result<Client, Error> {
        let mut roots =
            rustls::RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        for der in config.extra_roots {
            roots
                .add(der.into())
                .map_err(|error| failed(format!("bad certificate authority: {error}")))?;
        }
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let mut tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|error| failed(error.to_string()))?
            .with_root_certificates(roots)
            .with_no_client_auth();
        tls.alpn_protocols = vec![b"http/1.1".to_vec()];
        Ok(Client {
            pool: Arc::default(),
            tls: Arc::new(tls),
            proxies: config.proxies,
            connect_timeout: config.connect_timeout,
        })
    }

    /// Sends `request` and reads the response head.
    pub fn send<'c>(
        &self,
        request: &Request<'_>,
        control: Control<'c>,
    ) -> Result<Response<'c>, Error> {
        control.check()?;
        let url = request.url;
        if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
            return Err(failed("only http and https URLs can be requested"));
        }
        let proxy = self.proxies.for_url(url)?;
        // Plain HTTP through a proxy names the whole URL; everything else only the path.
        let through = proxy.filter(|_| url.scheme() == "http");
        let head = head(request, through)?;
        let key = connect::key(url, proxy);
        let idempotent = matches!(
            request.method,
            "GET" | "HEAD" | "PUT" | "DELETE" | "OPTIONS" | "TRACE"
        );
        let mut reuse = true;
        loop {
            let kept = if reuse { self.pool.take(&key) } else { None };
            let reused = kept.is_some();
            let mut connection = match kept {
                Some(connection) => connection,
                None => {
                    let deadline = self
                        .connect_timeout
                        .and_then(|limit| Instant::now().checked_add(limit))
                        .map_or(control.deadline, |limit| limit.min(control.deadline));
                    let control = Control {
                        deadline,
                        ..control
                    };
                    Connection::open(url, proxy, &self.tls, control)?
                }
            };
            connection.received = false;
            let outcome = response::exchange(&mut connection, &head, request.body, control);
            match outcome {
                Ok(parsed) => {
                    return Ok(Response::new(
                        parsed,
                        request.method == "HEAD",
                        connection,
                        Arc::clone(&self.pool),
                        key,
                        control,
                    ))
                }
                // The server closed a connection it had kept: ask again on a new one, when
                // asking twice is harmless and nothing of an answer arrived.
                Err(Error::Failed(_)) if reused && idempotent && !connection.received => {
                    reuse = false;
                }
                Err(error) => return Err(error),
            }
        }
    }
}

fn is_token(text: &str) -> bool {
    !text.is_empty()
        && text
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
}

/// Whether a header value can be written: no control character but tab.
fn is_value(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b == b'\t' || (b >= 0x20 && b != 0x7f))
}

/// The request line and header block. A [`Url`] holds no control characters or spaces in the
/// parts written here.
fn head(request: &Request<'_>, proxy: Option<&proxy::Proxy>) -> Result<Vec<u8>, Error> {
    let url = request.url;
    if !is_token(request.method) {
        return Err(failed("invalid request method"));
    }
    let mut head = format!("{} ", request.method);
    if proxy.is_some() {
        head.push_str(url.scheme());
        head.push_str("://");
        head.push_str(&url.authority_host());
    }
    head.push_str(&url.path());
    if let Some(query) = url.query() {
        head.push('?');
        head.push_str(query);
    }
    head.push_str(" HTTP/1.1\r\n");
    let given = |name: &str| {
        request
            .headers
            .iter()
            .any(|(have, _)| have.eq_ignore_ascii_case(name))
    };
    if !given("accept") {
        head.push_str("accept: */*\r\n");
    }
    for (name, value) in request.headers {
        if !is_token(name) || !is_value(value) {
            return Err(failed("invalid request header"));
        }
        if ["host", "content-length", "transfer-encoding"]
            .iter()
            .any(|own| name.eq_ignore_ascii_case(own))
        {
            return Err(failed("request header is managed by the HTTP client"));
        }
        head.push_str(&name.to_ascii_lowercase());
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    if let Some(authorization) = proxy.and_then(|proxy| proxy.authorization.as_deref()) {
        if !given("proxy-authorization") {
            head.push_str(&format!("proxy-authorization: {authorization}\r\n"));
        }
    }
    head.push_str(&format!("host: {}\r\n", url.authority_host()));
    // These methods give a body meaning, so its length is said when it is empty too (RFC 9110
    // section 8.6).
    if !request.body.is_empty() || matches!(request.method, "POST" | "PUT" | "PATCH") {
        head.push_str(&format!("content-length: {}\r\n", request.body.len()));
    }
    head.push_str("\r\n");
    Ok(head.into_bytes())
}

/// The reason phrase RFC 9110 and the status code registry give `status`.
pub fn reason_phrase(status: u16) -> Option<&'static str> {
    Some(match status {
        100 => "Continue",
        101 => "Switching Protocols",
        102 => "Processing",
        200 => "OK",
        201 => "Created",
        202 => "Accepted",
        203 => "Non Authoritative Information",
        204 => "No Content",
        205 => "Reset Content",
        206 => "Partial Content",
        207 => "Multi-Status",
        208 => "Already Reported",
        226 => "IM Used",
        300 => "Multiple Choices",
        301 => "Moved Permanently",
        302 => "Found",
        303 => "See Other",
        304 => "Not Modified",
        305 => "Use Proxy",
        307 => "Temporary Redirect",
        308 => "Permanent Redirect",
        400 => "Bad Request",
        401 => "Unauthorized",
        402 => "Payment Required",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        406 => "Not Acceptable",
        407 => "Proxy Authentication Required",
        408 => "Request Timeout",
        409 => "Conflict",
        410 => "Gone",
        411 => "Length Required",
        412 => "Precondition Failed",
        413 => "Payload Too Large",
        414 => "URI Too Long",
        415 => "Unsupported Media Type",
        416 => "Range Not Satisfiable",
        417 => "Expectation Failed",
        418 => "I'm a teapot",
        421 => "Misdirected Request",
        422 => "Unprocessable Entity",
        423 => "Locked",
        424 => "Failed Dependency",
        426 => "Upgrade Required",
        428 => "Precondition Required",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        451 => "Unavailable For Legal Reasons",
        500 => "Internal Server Error",
        501 => "Not Implemented",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        504 => "Gateway Timeout",
        505 => "HTTP Version Not Supported",
        506 => "Variant Also Negotiates",
        507 => "Insufficient Storage",
        508 => "Loop Detected",
        510 => "Not Extended",
        511 => "Network Authentication Required",
        _ => return None,
    })
}
