//! Opening connections and keeping them for the next request.

use crate::proxy::Proxy;
use crate::transport::{would_block, Prefixed, Socket, Tls, Transport, POLLED};
use crate::{failed, Control, Error, Url, SLICE};
use std::collections::HashMap;
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// How long an idle connection is kept, and how many are kept for one server.
const IDLE: Duration = Duration::from_secs(90);
const IDLE_PER_KEY: usize = 32;
const IDLE_TOTAL: usize = 64;
/// How long one address is waited for before the next is tried beside it (RFC 8305).
const NEXT_ADDRESS: Duration = Duration::from_millis(250);
/// The most a proxy's answer to CONNECT may be.
const MAX_TUNNEL_HEAD: usize = 8192;
/// The most names the system's resolver may be asked about at once, in the whole process.
const MAX_LOOKUPS: usize = 64;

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
            let (since, mut connection) = self.idle().get_mut(key)?.pop()?;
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
    fn is_quiet(&mut self) -> bool {
        if !self.stream.drained() {
            return false;
        }
        let tcp = self.stream.tcp();
        if tcp.set_nonblocking(true).is_err() {
            return false;
        }
        let quiet = matches!(
            tcp.peek(&mut [0]),
            Err(error) if error.kind() == ErrorKind::WouldBlock
        );
        quiet && tcp.set_nonblocking(POLLED).is_ok()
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
                let early = tunnel(&mut stream, host, port, proxy, control)?;
                if !early.is_empty() {
                    stream = Box::new(Prefixed {
                        first: std::io::Cursor::new(early),
                        inner: stream,
                    });
                }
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

type Lookup = Result<Vec<SocketAddr>, String>;
type Resolve = dyn Fn(&str, u16) -> std::io::Result<Vec<SocketAddr>> + Send + Sync;

/// One question the resolver is still answering.
#[derive(Default)]
struct Pending {
    answer: Mutex<Option<Lookup>>,
    answered: Condvar,
}

/// Name lookups on their own threads. The system call cannot be interrupted, so a request that
/// gives up leaves its thread behind: the next request for the same name waits for that thread's
/// answer instead of starting another, and at most `limit` names are asked about at once.
struct Resolver {
    pending: Mutex<HashMap<(String, u16), Arc<Pending>>>,
    limit: usize,
    resolve: Box<Resolve>,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|error| error.into_inner())
}

impl Resolver {
    fn system() -> &'static Arc<Resolver> {
        static SYSTEM: OnceLock<Arc<Resolver>> = OnceLock::new();
        SYSTEM.get_or_init(|| {
            Arc::new(Resolver {
                pending: Mutex::default(),
                limit: MAX_LOOKUPS,
                resolve: Box::new(|host, port| Ok((host, port).to_socket_addrs()?.collect())),
            })
        })
    }

    /// The pending lookup for `host`, started if there is none.
    fn ask(self: &Arc<Self>, host: &str, port: u16) -> Result<Arc<Pending>, Error> {
        let key = (host.to_owned(), port);
        let mut pending = locked(&self.pending);
        if let Some(found) = pending.get(&key) {
            return Ok(Arc::clone(found));
        }
        if pending.len() >= self.limit {
            return Err(failed(format!(
                "cannot resolve `{host}`: {} name lookups are still waiting for the resolver",
                pending.len()
            )));
        }
        let lookup = Arc::new(Pending::default());
        let (resolver, answering) = (Arc::clone(self), Arc::clone(&lookup));
        let asked = key.clone();
        std::thread::Builder::new()
            .name("guion-http-resolve".to_owned())
            .spawn(move || {
                let answer =
                    (resolver.resolve)(&asked.0, asked.1).map_err(|error| error.to_string());
                // Gone before it is answered: a later request asks again.
                locked(&resolver.pending).remove(&asked);
                *locked(&answering.answer) = Some(answer);
                answering.answered.notify_all();
            })
            .map_err(|error| failed(format!("cannot start connecting: {error}")))?;
        pending.insert(key, Arc::clone(&lookup));
        Ok(lookup)
    }

    fn addresses(
        self: &Arc<Self>,
        host: &str,
        port: u16,
        control: Control<'_>,
    ) -> Result<Vec<SocketAddr>, Error> {
        if let Ok(address) = host.parse::<IpAddr>() {
            // An IPv4 address written as `::ffff:127.0.0.1` is connected to as IPv4, which every
            // system does; Windows does not reach it from an IPv6 socket.
            return Ok(vec![SocketAddr::new(address.to_canonical(), port)]);
        }
        let lookup = self.ask(host, port)?;
        let mut answer = locked(&lookup.answer);
        loop {
            if let Some(found) = answer.as_ref() {
                return found
                    .clone()
                    .map_err(|error| failed(format!("cannot resolve `{host}`: {error}")));
            }
            control.check()?;
            answer = lookup
                .answered
                .wait_timeout(answer, SLICE)
                .unwrap_or_else(|error| error.into_inner())
                .0;
        }
    }
}

/// A TCP connection to `host`. Name lookup and connect run on their own threads, so that the
/// deadline and cancel check hold while the system calls are still waiting.
fn tcp(host: &str, port: u16, control: Control<'_>) -> Result<Socket, Error> {
    let name = host
        .trim_start_matches('[')
        .trim_end_matches(']')
        .to_owned();
    let addresses = Resolver::system().addresses(&name, port, control)?;
    let timeout = control.deadline.saturating_duration_since(Instant::now());
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("guion-http-connect".to_owned())
        .spawn(move || {
            let result = race(&name, port, addresses, timeout);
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
    Socket::new(stream).map_err(|error| failed(format!("cannot configure the socket: {error}")))
}

/// Connects to the first of the host's addresses that answers. An address that is slow has the
/// next one tried beside it.
fn race(
    host: &str,
    port: u16,
    addresses: Vec<SocketAddr>,
    timeout: Duration,
) -> Result<TcpStream, Error> {
    let started = Instant::now();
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

/// Asks a proxy to carry bytes to `host:port`. Returns what arrived behind the proxy's answer:
/// those bytes are the tunnel's.
fn tunnel(
    stream: &mut Box<dyn Transport>,
    host: &str,
    port: u16,
    proxy: &Proxy,
    control: Control<'_>,
) -> Result<Vec<u8>, Error> {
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
        let may = |want: &[u8]| want.starts_with(status);
        if !may(b"HTTP/1.1 200") && !may(b"HTTP/1.0 200") {
            // Enough of the line to say which refusal it is, when there is more to come.
            if status.len() < 12 && may(b"HTTP/1.1 407") {
                continue;
            }
            return Err(failed(if status.starts_with(b"HTTP/1.1 407") {
                "tunnel error: proxy authorization required"
            } else {
                "tunnel error: unsuccessful"
            }));
        }
        let end = crate::response::head_end(&head, 0);
        if end.unwrap_or(head.len()) > MAX_TUNNEL_HEAD {
            return Err(failed("tunnel error: proxy response headers too long"));
        }
        if let Some(end) = end {
            return Ok(head.split_off(end));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn never() -> bool {
        false
    }

    fn within(milliseconds: u64) -> Control<'static> {
        Control {
            deadline: Instant::now() + Duration::from_millis(milliseconds),
            cancelled: &never,
        }
    }

    /// Requests that give up on a resolver that does not answer leave one thread for each name,
    /// and no more than the limit of them.
    #[test]
    fn a_dead_resolver_holds_a_bounded_number_of_threads() {
        let started = Arc::new(AtomicUsize::new(0));
        let release = Arc::new(std::sync::Barrier::new(3));
        let (count, gate) = (Arc::clone(&started), Arc::clone(&release));
        let resolver = Arc::new(Resolver {
            pending: Mutex::default(),
            limit: 2,
            resolve: Box::new(move |_, port| {
                count.fetch_add(1, Ordering::SeqCst);
                gate.wait();
                Ok(vec![SocketAddr::from(([127, 0, 0, 1], port))])
            }),
        });
        for _ in 0..20 {
            for name in ["a.test", "b.test"] {
                let outcome = resolver.addresses(name, 80, within(2));
                assert_eq!(outcome.unwrap_err(), Error::Timeout);
            }
        }
        let refused = resolver.addresses("c.test", 80, within(2000)).unwrap_err();
        assert!(refused.to_string().contains("still waiting"), "{refused}");
        // An address needs no resolver.
        assert!(resolver.addresses("::1", 80, within(2000)).is_ok());

        // A request that joins a waiting lookup gets its answer, and the names are forgotten.
        let lookup = resolver.ask("a.test", 80).unwrap();
        release.wait();
        while lookup.answer.lock().unwrap().is_none() {
            std::thread::sleep(Duration::from_millis(1));
        }
        while !locked(&resolver.pending).is_empty() {
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(started.load(Ordering::SeqCst), 2);
    }
}
