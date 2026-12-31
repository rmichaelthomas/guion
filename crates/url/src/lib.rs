//! The WHATWG URL Standard (<https://url.spec.whatwg.org/>): parsing, reference resolution and
//! serialization, with UTS #46 domain processing over Guion's own Unicode tables.
//!
//! Every string parses or is refused; nothing panics. Setters are not provided: a [`Url`] is made
//! by [`Url::parse`] or [`Url::join`] and read through its accessors.

#![forbid(unsafe_code)]

mod host;
mod idna;
mod parser;
mod percent;
pub mod secrets;

pub use idna::domain_to_ascii;
use std::fmt;

/// Why a string is not a URL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParseError {
    RelativeUrlWithoutBase,
    RelativeUrlWithOpaqueBase,
    EmptyHost,
    InvalidDomain,
    InvalidDomainCharacter,
    InvalidIpv4Address,
    InvalidIpv6Address,
    InvalidPort,
}

impl fmt::Display for ParseError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            ParseError::RelativeUrlWithoutBase => "relative URL without a base",
            ParseError::RelativeUrlWithOpaqueBase => "relative URL with a cannot-be-a-base base",
            ParseError::EmptyHost => "empty host",
            ParseError::InvalidDomain => "invalid international domain name",
            ParseError::InvalidDomainCharacter => "invalid domain character",
            ParseError::InvalidIpv4Address => "invalid IPv4 address",
            ParseError::InvalidIpv6Address => "invalid IPv6 address",
            ParseError::InvalidPort => "invalid port number",
        })
    }
}

impl std::error::Error for ParseError {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Path {
    /// The path of a URL such as `mailto:a@b`, which has no segments.
    Opaque(String),
    Segments(Vec<String>),
}

/// A parsed URL. Every component is already percent-encoded or normalized as the standard says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Url {
    pub(crate) scheme: String,
    pub(crate) username: String,
    pub(crate) password: String,
    /// The serialized host; an IPv6 address is in brackets.
    pub(crate) host: Option<String>,
    pub(crate) port: Option<u16>,
    pub(crate) path: Path,
    pub(crate) query: Option<String>,
    pub(crate) fragment: Option<String>,
}

/// The port a special scheme implies; `file` and every other scheme have none.
pub fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        "ftp" => Some(21),
        _ => None,
    }
}

pub(crate) fn is_special(scheme: &str) -> bool {
    matches!(scheme, "http" | "https" | "ws" | "wss" | "ftp" | "file")
}

impl Url {
    /// Parses an absolute URL.
    pub fn parse(input: &str) -> Result<Url, ParseError> {
        parser::parse(input, None)
    }

    /// Resolves `reference`, relative or absolute, against this URL.
    pub fn join(&self, reference: &str) -> Result<Url, ParseError> {
        parser::parse(reference, Some(self))
    }

    pub fn scheme(&self) -> &str {
        &self.scheme
    }

    pub fn username(&self) -> &str {
        &self.username
    }

    /// `None` when the password is empty.
    pub fn password(&self) -> Option<&str> {
        Some(self.password.as_str()).filter(|password| !password.is_empty())
    }

    /// The serialized host (an IPv6 address keeps its brackets). `None` for a URL with no host
    /// and for the empty host of `file:///`.
    pub fn host_str(&self) -> Option<&str> {
        self.host.as_deref().filter(|host| !host.is_empty())
    }

    /// The port, when it is not the scheme's default.
    pub fn port(&self) -> Option<u16> {
        self.port
    }

    pub fn port_or_known_default(&self) -> Option<u16> {
        self.port.or_else(|| default_port(&self.scheme))
    }

    pub fn path(&self) -> String {
        match &self.path {
            Path::Opaque(path) => path.clone(),
            Path::Segments(segments) => {
                let mut out = String::new();
                for segment in segments {
                    out.push('/');
                    out.push_str(segment);
                }
                out
            }
        }
    }

    pub fn query(&self) -> Option<&str> {
        self.query.as_deref()
    }

    pub fn fragment(&self) -> Option<&str> {
        self.fragment.as_deref()
    }

    /// `host` or `host:port`, the port only when it is not the default. Empty with no host.
    pub fn authority_host(&self) -> String {
        match (&self.host, self.port) {
            (Some(host), Some(port)) => format!("{host}:{port}"),
            (Some(host), None) => host.clone(),
            (None, _) => String::new(),
        }
    }

    /// The origin as the standard serializes it: `scheme://host[:port]` for the special schemes
    /// other than `file`, that of the inner URL for `blob:`, and `null` otherwise.
    pub fn origin(&self) -> String {
        match self.scheme.as_str() {
            "http" | "https" | "ws" | "wss" | "ftp" => {
                format!("{}://{}", self.scheme, self.authority_host())
            }
            "blob" => match Url::parse(&self.path()) {
                Ok(inner) if matches!(inner.scheme(), "http" | "https") => inner.origin(),
                _ => "null".to_owned(),
            },
            _ => "null".to_owned(),
        }
    }
}

impl fmt::Display for Url {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}:", self.scheme)?;
        if let Some(host) = &self.host {
            formatter.write_str("//")?;
            if !self.username.is_empty() || !self.password.is_empty() {
                formatter.write_str(&self.username)?;
                if !self.password.is_empty() {
                    write!(formatter, ":{}", self.password)?;
                }
                formatter.write_str("@")?;
            }
            formatter.write_str(host)?;
            if let Some(port) = self.port {
                write!(formatter, ":{port}")?;
            }
        } else if let Path::Segments(segments) = &self.path {
            if segments.len() > 1 && segments[0].is_empty() {
                formatter.write_str("/.")?;
            }
        }
        formatter.write_str(&self.path())?;
        if let Some(query) = &self.query {
            write!(formatter, "?{query}")?;
        }
        if let Some(fragment) = &self.fragment {
            write!(formatter, "#{fragment}")?;
        }
        Ok(())
    }
}
