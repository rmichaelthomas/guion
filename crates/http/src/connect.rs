//! Opening connections and keeping them for the next request.

use crate::proxy::Proxy;
use crate::transport::{would_block, Tls, Transport};
use crate::{failed, Control, Error, Url, SLICE};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long an idle connection is kept, and how many are kept for one server.
const IDLE: Duration = Duration::from_secs(90);
const IDLE_PER_KEY: usize = 32;
const IDLE_TOTAL: usize = 64;
/// How long one address is waited for before the next is tried beside it (RFC 8305).
const NEXT_ADDRESS: Duration = Duration::from_millis(250);
/// The most a proxy's answer to CONNECT may be.
const MAX_TUNNEL_HEAD: usize = 8192;

pub(crate) struct Connection {
    pub(crate) stream: Box<dyn Transport>,
    /// Bytes read from the stream and not yet used.
    pub(crate) buffer: Vec<u8>,
    /// Whether anything has arrived for the current request.
    pub(crate) received: bool,
}

pub(crate) fn key(url: &Url, proxy: Option<&Proxy>) -> String {
    let port = url.port_or_known_default().unwrap_or_default();
    let host = url.host_str().unwrap_or_default();
    let via = proxy.map_or_else(String::new, Proxy::key);
    format!("{}://{host}:{port} {via}", url.scheme())
}

#[derive(Default)]
pub(crate) struct Pool {
    idle: Mutex<HashMap<String, Vec<(Instant, Connection)>>>,
}

impl Pool {
    fn idle(&self) -> std::sync::MutexGuard<'_, HashMap<String, Vec<(Instant, Connection)>>> {
        self.idle.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn take(&self, key: &str) -> Option<Connection> {
        loop {
            let (since, connection) = self.idle().get_mut(key)?.pop()?;
            if since.elapsed() < IDLE && connection.is_quiet() {
                return Some(connection);
            }
        }
    }

    pub(crate) fn keep(&self, key: &str, connection: Connection) {
        let mut idle = self.idle();
        idle.retain(|_, kept| {
            kept.retain(|(since, _)| since.elapsed() < IDLE);
            !kept.is_empty()
        });
        if idle.values().map(Vec::len).sum::<usize>() >= IDLE_TOTAL {
            return;
        }
        let kept = idle.entry(key.to_owned()).or_default();
        if kept.len() < IDLE_PER_KEY {
            kept.push((Instant::now(), connection));
        }
    }
}

impl Connection {
    /// Whether an idle connection is still open with nothing to read: a server that has closed it,
    /// or sent something unasked, makes it unusable.
    fn is_quiet(&self) -> bool {
        let tcp = self.stream.tcp();
        if tcp.set_nonblocking(true).is_err() {
            return false;
        }
        let quiet = matches!(
            tcp.peek(&mut [0]),
            Err(error) if error.kind() == ErrorKind::WouldBlock
        );
        quiet && tcp.set_nonblocking(false).is_ok()
    }

    pub(crate) fn open(
        url: &Url,
        proxy: Option<&Proxy>,
        tls: &Arc<rustls::ClientConfig>,
        control: Control<'_>,
    ) -> Result<Connection, Error> {
        let host = url.host_str().unwrap_or_default();
        let port = url.port_or_known_default().unwrap_or(80);
        let mut stream: Box<dyn Transport> = match proxy {
            None => Box::new(tcp(host, port, control)?),
            Some(proxy) => {
                proxy.usable()?;
                let stream: Box<dyn Transport> = Box::new(tcp(&proxy.host, proxy.port, control)?);
                if proxy.scheme == "https" {
                    Box::new(Tls::connect(tls, &proxy.host, stream, control)?)
                } else {
                    stream
                }
            }
        };
        if url.scheme() == "https" {
            if let Some(proxy) = proxy {
                tunnel(&mut stream, host, port, proxy, control)?;
            }
            stream = Box::new(Tls::connect(tls, host, stream, control)?);
        }
        Ok(Connection {
            stream,
            buffer: Vec::new(),
            received: false,
        })
    }
}

/// A TCP connection to `host`. Name lookup and connect run on their own threads, so that the
/// deadline and cancel check hold while the system calls are still waiting.
fn tcp(host: &str, port: u16, control: Control<'_>) -> Result<TcpStream, Error> {
    let name = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let timeout = control.deadline.saturating_duration_since(Instant::now());
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("guion-http-connect".to_owned())
        .spawn(move || {
            let result = race(&name, port, timeout);
            let _ = sender.send(result);
        })
        .map_err(|error| failed(format!("cannot start connecting: {error}")))?;
    let stream = loop {
        control.check()?;
        match receiver.recv_timeout(SLICE) {
            Ok(result) => break result?,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Err(failed("connecting failed")),
        }
    };
    stream
        .set_nodelay(true)
        .and_then(|()| stream.set_read_timeout(Some(SLICE)))
        .and_then(|()| stream.set_write_timeout(Some(SLICE)))
        .map_err(|error| failed(format!("cannot configure the socket: {error}")))?;
    Ok(stream)
}

/// Connects to the first of the host's addresses that answers. An address that is slow has the
/// next one tried beside it.
fn race(host: &str, port: u16, timeout: Duration) -> Result<TcpStream, Error> {
    let started = Instant::now();
    let addresses: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|error| failed(format!("cannot resolve `{host}`: {error}")))?
        .collect();
    let mut remaining = interleave(addresses).into_iter();
    let (sender, receiver) = mpsc::channel();
    let mut waiting = 0;
    let mut last = failed(format!("`{host}` has no addresses"));
    loop {
        let left = timeout.saturating_sub(started.elapsed());
        if left.is_zero() {
            return Err(Error::Timeout);
        }
        if let Some(address) = remaining.next() {
            let sender = sender.clone();
            std::thread::Builder::new()
                .name("guion-http-address".to_owned())
                .spawn(move || {
                    let _ = sender.send(TcpStream::connect_timeout(&address, left));
                })
                .map_err(|error| failed(format!("cannot start connecting: {error}")))?;
            waiting += 1;
        } else if waiting == 0 {
            return Err(last);
        }
        let wait = if remaining.len() > 0 {
            NEXT_ADDRESS.min(left)
        } else {
            left
        };
        match receiver.recv_timeout(wait) {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err(error)) => {
                waiting -= 1;
                last = if error.kind() == ErrorKind::TimedOut {
                    Error::Timeout
                } else {
                    failed(format!("cannot connect to {host}:{port}: {error}"))
                };
            }
            Err(_) => {}
        }
    }
}

/// Addresses with the two families taking turns, the resolver's first choice leading.
fn interleave(addresses: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let Some(first) = addresses.first().map(SocketAddr::is_ipv6) else {
        return addresses;
    };
    let (mut ours, mut theirs): (Vec<_>, Vec<_>) =
        addresses.into_iter().partition(|a| a.is_ipv6() == first);
    ours.reverse();
    theirs.reverse();
    let mut out = Vec::new();
    while !ours.is_empty() || !theirs.is_empty() {
        out.extend(ours.pop());
        out.extend(theirs.pop());
    }
    out
}

/// Asks a proxy to carry bytes to `host:port`.
fn tunnel(
    stream: &mut Box<dyn Transport>,
    host: &str,
    port: u16,
    proxy: &Proxy,
    control: Control<'_>,
) -> Result<(), Error> {
    let mut request = format!("CONNECT {host}:{port} HTTP/1.1\r\nHost: {host}:{port}\r\n");
    if let Some(authorization) = &proxy.authorization {
        request.push_str(&format!("Proxy-Authorization: {authorization}\r\n"));
    }
    request.push_str("\r\n");
    crate::response::write(stream, request.as_bytes(), control)?;
    let mut head = Vec::new();
    loop {
        control.check()?;
        let mut chunk = [0; 1024];
        match std::io::Read::read(stream, &mut chunk) {
            Ok(0) => return Err(failed("tunnel error: unexpected end of file")),
            Ok(count) => head.extend_from_slice(&chunk[..count]),
            Err(error) if would_block(&error) => continue,
            Err(error) => return Err(failed(format!("tunnel error: {error}"))),
        }
        let status = head.get(..head.len().min(12)).unwrap_or_default();
        let ok = b"HTTP/1.1 200".starts_with(status) || b"HTTP/1.0 200".starts_with(status);
        if !ok {
            return Err(failed(if status.starts_with(b"HTTP/1.1 407") {
                "tunnel error: proxy authorization required"
            } else {
                "tunnel error: unsuccessful"
            }));
        }
        if status.len() == 12 && head.ends_with(b"\r\n\r\n") {
            return Ok(());
        }
        if head.len() > MAX_TUNNEL_HEAD {
            return Err(failed("tunnel error: proxy response headers too long"));
        }
    }
}
