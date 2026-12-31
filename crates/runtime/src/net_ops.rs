//! TCP and UDP socket operations behind `Op::Net`.
//!
//! Sockets are integer handles in a per-instance table. Every call is bounded: connects, accepts,
//! reads and writes take a timeout capped by the host policy, reads are capped in size, and the
//! table holds a fixed number of sockets. Connecting, sending datagrams and binding are checked
//! against exact `host:port` grants (`*` matches any port); nothing is allowed by default.
use super::{GrantKind, HostPolicy, RuntimeError, Shared, SharedText, Span, Value};
use guion_model::{BigInt, GrantHint, NetFunction, TlsFunction};
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName};
use rustls::server::WebPkiClientVerifier;
use rustls::{
    ClientConfig, ClientConnection, RootCertStore, ServerConfig, ServerConnection, StreamOwned,
};
use std::collections::HashMap;
use std::io::{ErrorKind, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const MAX_OPEN_SOCKETS: usize = 64;

#[derive(Debug)]
enum Socket {
    Listener(TcpListener),
    Stream(TcpStream),
    Datagram(UdpSocket),
    Tls(TlsStream),
}

enum TlsStream {
    Client(Box<StreamOwned<ClientConnection, TcpStream>>),
    Server(Box<StreamOwned<ServerConnection, TcpStream>>),
}

impl std::fmt::Debug for TlsStream {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("TlsStream")
    }
}

impl TlsStream {
    fn tcp(&self) -> &TcpStream {
        match self {
            TlsStream::Client(stream) => &stream.sock,
            TlsStream::Server(stream) => &stream.sock,
        }
    }

    fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
        match self {
            TlsStream::Client(stream) => stream.read(buffer),
            TlsStream::Server(stream) => stream.read(buffer),
        }
    }

    fn write_all(&mut self, data: &[u8]) -> std::io::Result<()> {
        match self {
            TlsStream::Client(stream) => stream.write_all(data).and_then(|()| stream.flush()),
            TlsStream::Server(stream) => stream.write_all(data).and_then(|()| stream.flush()),
        }
    }
}

#[derive(Debug, Default)]
struct TableState {
    sockets: HashMap<i64, Arc<Mutex<Socket>>>,
    next: i64,
}

/// The open sockets of one program. Parallel workers share the table of the program that started
/// them, so a handle opened in one worker can be used in another; each socket has its own lock, so
/// a slow read on one socket never blocks the others. Only the program's own table closes sockets
/// when it ends.
#[derive(Debug)]
pub(crate) struct SocketTable {
    state: Arc<Mutex<TableState>>,
    owner: bool,
    /// The HTTP responses being read as they arrive, which open and close as the sockets do.
    pub(crate) streams: super::http_stream::Streams,
}

impl Default for SocketTable {
    fn default() -> Self {
        Self {
            state: Arc::default(),
            owner: true,
            streams: Default::default(),
        }
    }
}

impl SocketTable {
    /// A view of this table for a parallel worker. It sees the same handles but does not close
    /// them when the worker ends.
    pub(crate) fn share(&self) -> Self {
        Self {
            state: Arc::clone(&self.state),
            owner: false,
            streams: self.streams.clone(),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, TableState> {
        self.state.lock().unwrap_or_else(|error| error.into_inner())
    }

    pub(crate) fn open_count(&self) -> usize {
        self.state().sockets.len() + self.streams.open_count()
    }

    pub(crate) fn close_all(&mut self) {
        if self.owner {
            self.state().sockets.clear();
            self.streams.close_all();
        }
    }

    fn insert(&self, socket: Socket) -> Result<i64, Failure> {
        let mut state = self.state();
        if state.sockets.len() >= MAX_OPEN_SOCKETS {
            return Err(Failure::new(
                "E_NET_LIMIT",
                format!("at most {MAX_OPEN_SOCKETS} sockets may be open at once"),
            ));
        }
        state.next += 1;
        let handle = state.next;
        state.sockets.insert(handle, Arc::new(Mutex::new(socket)));
        Ok(handle)
    }

    fn get(&self, handle: i64) -> Option<Arc<Mutex<Socket>>> {
        self.state().sockets.get(&handle).cloned()
    }

    fn remove(&self, handle: i64) -> bool {
        self.state().sockets.remove(&handle).is_some()
    }
}

fn locked(slot: &Arc<Mutex<Socket>>) -> std::sync::MutexGuard<'_, Socket> {
    slot.lock().unwrap_or_else(|error| error.into_inner())
}

pub(crate) struct Failure {
    pub(crate) code: &'static str,
    pub(crate) message: String,
}

impl Failure {
    fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn io(error: &std::io::Error, what: &str) -> Self {
        let code = match error.kind() {
            ErrorKind::WouldBlock | ErrorKind::TimedOut => "E_NET_TIMEOUT",
            ErrorKind::ConnectionRefused => "E_NET_REFUSED",
            _ => "E_NET_IO",
        };
        Self::new(code, format!("{what}: {error}"))
    }

    /// The message, with how a wait that was too short can be made longer.
    fn explained(&self, policy: &HostPolicy) -> String {
        if self.code != "E_NET_TIMEOUT" {
            return self.message.clone();
        }
        format!(
            "{}; a call waits its timeout_ms, or the project's limit when that is less: `[sockets].timeout_ms` in guion.toml sets it (now {})",
            self.message,
            policy.max_socket_timeout.as_millis()
        )
    }
}

fn text(value: &str) -> Value {
    Value::Text(SharedText::from(value))
}

fn int(value: i64) -> Value {
    Value::Int(BigInt::from_i64(value))
}

fn type_error(span: Span) -> RuntimeError {
    RuntimeError::new(
        "R_TYPE_INVALID",
        "socket function received an invalid operand",
        span,
    )
}

fn granted(grants: &std::collections::HashSet<String>, host: &str, port: u16) -> bool {
    grants.contains(&format!("{host}:{port}")) || grants.contains(&format!("{host}:*"))
}

fn port_of(value: i64) -> Result<u16, Failure> {
    u16::try_from(value).map_err(|_| Failure::new("E_NET_ARGUMENT", "port must be 0 to 65535"))
}

fn timeout_of(policy: &HostPolicy, value: i64) -> Result<Duration, Failure> {
    if value < 1 {
        return Err(Failure::new(
            "E_NET_ARGUMENT",
            format!("timeout must be at least 1 millisecond, not {value}"),
        ));
    }
    // Longer than the project's limit is that limit, as for an HTTP request.
    let wait = Duration::from_millis(value as u64).min(policy.max_socket_timeout);
    // An item with a deadline never waits past it, whatever timeout the program asked for.
    Ok(policy.cap(wait))
}

/// How long a send waits for the other end to take the data; a program does not choose this one.
fn send_timeout(policy: &HostPolicy) -> Duration {
    policy.max_socket_timeout.min(Duration::from_secs(30))
}

/// What came of setting a timeout. macOS refuses that with EINVAL on a connection the other end has
/// reset. Nothing waits on one, so the read or write that follows goes on: it gives what had
/// arrived before the reset, or the reason the connection is gone.
fn still_open(set: std::io::Result<()>) -> Result<(), Failure> {
    const EINVAL: i32 = 22;
    match set {
        Err(error) if cfg!(target_os = "macos") && error.raw_os_error() == Some(EINVAL) => Ok(()),
        other => other.map_err(|error| Failure::io(&error, "cannot configure socket")),
    }
}

fn resolve(host: &str, port: u16) -> Result<Vec<SocketAddr>, Failure> {
    (host, port)
        .to_socket_addrs()
        .map(|addresses| addresses.collect())
        .map_err(|error| Failure::new("E_NET_RESOLVE", format!("cannot resolve `{host}`: {error}")))
}

pub(crate) fn run(
    policy: &HostPolicy,
    table: &mut SocketTable,
    function: NetFunction,
    mut operands: Vec<Value>,
    span: Span,
) -> Result<Value, RuntimeError> {
    // Operands arrive in push order; reverse so `pop` yields the first one.
    operands.reverse();
    let mut next = || operands.pop().ok_or_else(|| type_error(span));
    let outcome = match function {
        NetFunction::TcpConnect => {
            let (Value::Text(host), Value::Int(port), Value::Int(timeout)) =
                (next()?, next()?, next()?)
            else {
                return Err(type_error(span));
            };
            let (port, timeout) = (port.to_i64().unwrap_or(-1), timeout.to_i64().unwrap_or(-1));
            tcp_connect(policy, table, host.as_ref(), port, timeout)
        }
        NetFunction::TcpListen | NetFunction::UdpBind => {
            let (Value::Text(host), Value::Int(port)) = (next()?, next()?) else {
                return Err(type_error(span));
            };
            bind(
                policy,
                table,
                function,
                host.as_ref(),
                port.to_i64().unwrap_or(-1),
            )
        }
        NetFunction::TcpAccept => {
            let (Value::Int(handle), Value::Int(timeout)) = (next()?, next()?) else {
                return Err(type_error(span));
            };
            tcp_accept(
                policy,
                table,
                handle.to_i64().unwrap_or(-1),
                timeout.to_i64().unwrap_or(-1),
            )
        }
        NetFunction::LocalPort => {
            let Value::Int(handle) = next()? else {
                return Err(type_error(span));
            };
            local_port(table, handle.to_i64().unwrap_or(-1))
        }
        NetFunction::PeerAddress => {
            let Value::Int(handle) = next()? else {
                return Err(type_error(span));
            };
            peer_address(table, handle.to_i64().unwrap_or(-1))
        }
        NetFunction::Send => {
            let (Value::Int(handle), Value::Bytes(data)) = (next()?, next()?) else {
                return Err(type_error(span));
            };
            send(policy, table, handle.to_i64().unwrap_or(-1), &data)
        }
        NetFunction::Recv => {
            let (Value::Int(handle), Value::Int(max), Value::Int(timeout)) =
                (next()?, next()?, next()?)
            else {
                return Err(type_error(span));
            };
            recv(
                policy,
                table,
                handle.to_i64().unwrap_or(-1),
                max.to_i64().unwrap_or(-1),
                timeout.to_i64().unwrap_or(-1),
            )
        }
        NetFunction::Close => {
            let Value::Int(handle) = next()? else {
                return Err(type_error(span));
            };
            if table.remove(handle.to_i64().unwrap_or(-1)) {
                Ok(Value::Unit)
            } else {
                Err(Failure::new("E_NET_HANDLE", "socket handle is not open"))
            }
        }
        NetFunction::UdpSendTo => {
            let (Value::Int(handle), Value::Text(host), Value::Int(port), Value::Bytes(data)) =
                (next()?, next()?, next()?, next()?)
            else {
                return Err(type_error(span));
            };
            udp_send_to(
                policy,
                table,
                handle.to_i64().unwrap_or(-1),
                host.as_ref(),
                port.to_i64().unwrap_or(-1),
                &data,
            )
        }
        NetFunction::UdpRecvFrom => {
            let (Value::Int(handle), Value::Int(max), Value::Int(timeout)) =
                (next()?, next()?, next()?)
            else {
                return Err(type_error(span));
            };
            udp_recv_from(
                policy,
                table,
                handle.to_i64().unwrap_or(-1),
                max.to_i64().unwrap_or(-1),
                timeout.to_i64().unwrap_or(-1),
            )
        }
    };
    Ok(match outcome {
        Ok(value) => Value::ResultOk(Box::new(value)),
        Err(failure) => Value::ResultErr(Box::new(Value::List(Shared::new(vec![
            text(failure.code),
            text(&failure.explained(policy)),
        ])))),
    })
}

fn tcp_connect(
    policy: &HostPolicy,
    table: &mut SocketTable,
    host: &str,
    port: i64,
    timeout: i64,
) -> Result<Value, Failure> {
    let port = port_of(port)?;
    let timeout = timeout_of(policy, timeout)?;
    if !permitted(policy, false, host, port) {
        return Err(denied(
            policy,
            "connect",
            host,
            port,
            "--allow-connect",
            false,
        ));
    }
    let mut last = Failure::new("E_NET_RESOLVE", format!("`{host}` has no addresses"));
    for address in resolve(host, port)? {
        match TcpStream::connect_timeout(&address, timeout) {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                return Ok(int(table.insert(Socket::Stream(stream))?));
            }
            Err(error) => last = Failure::io(&error, &format!("cannot connect to {host}:{port}")),
        }
    }
    Err(last)
}

fn denied(
    policy: &HostPolicy,
    action: &str,
    host: &str,
    port: u16,
    flag: &str,
    bind: bool,
) -> Failure {
    let target = format!("{host}:{port}");
    let hint = if bind {
        GrantHint::socket_bind(&target)
    } else {
        GrantHint::socket_connect(&target)
    };
    let table_key = if bind { "bind" } else { "connect" };
    let message = format!(
        "{action} to `{target}` is not granted; add `[sockets] {table_key} = [{target:?}]` to guion.toml or pass {flag} {target}"
    );
    policy.record_denial("E_NET_DENIED", &message, Some(&hint));
    Failure::new("E_NET_DENIED", message)
}

/// Whether `host:port` may be used: granted by the fixed sets, or by a person asked now.
fn permitted(policy: &HostPolicy, bind: bool, host: &str, port: u16) -> bool {
    let (grants, kind, hint) = if bind {
        (
            &policy.allowed_bind,
            GrantKind::Bind,
            GrantHint::socket_bind(&format!("{host}:{port}")),
        )
    } else {
        (
            &policy.allowed_connect,
            GrantKind::Connect,
            GrantHint::socket_connect(&format!("{host}:{port}")),
        )
    };
    policy.authorize(
        kind,
        &format!("{host}:{port}"),
        granted(grants, host, port),
        &hint,
    )
}

fn bind(
    policy: &HostPolicy,
    table: &mut SocketTable,
    function: NetFunction,
    host: &str,
    port: i64,
) -> Result<Value, Failure> {
    let port = port_of(port)?;
    if !permitted(policy, true, host, port) {
        return Err(denied(policy, "binding", host, port, "--allow-bind", true));
    }
    let address = resolve(host, port)?
        .into_iter()
        .next()
        .ok_or_else(|| Failure::new("E_NET_RESOLVE", format!("`{host}` has no addresses")))?;
    let socket = if function == NetFunction::TcpListen {
        Socket::Listener(
            TcpListener::bind(address)
                .map_err(|error| Failure::io(&error, &format!("cannot listen on {host}:{port}")))?,
        )
    } else {
        Socket::Datagram(
            UdpSocket::bind(address)
                .map_err(|error| Failure::io(&error, &format!("cannot bind {host}:{port}")))?,
        )
    };
    Ok(int(table.insert(socket)?))
}

fn tcp_accept(
    policy: &HostPolicy,
    table: &mut SocketTable,
    handle: i64,
    timeout: i64,
) -> Result<Value, Failure> {
    let accepted = accept_stream(policy, table, handle, timeout)?;
    Ok(int(table.insert(Socket::Stream(accepted))?))
}

fn accept_stream(
    policy: &HostPolicy,
    table: &mut SocketTable,
    handle: i64,
    timeout: i64,
) -> Result<TcpStream, Failure> {
    let timeout = timeout_of(policy, timeout)?;
    let accepted = {
        // Wait on a duplicate of the listener so other workers can accept on it at the same time.
        let listener = {
            let slot = table
                .get(handle)
                .ok_or_else(|| Failure::new("E_NET_HANDLE", "handle is not a listening socket"))?;
            let guard = locked(&slot);
            let Socket::Listener(listener) = &*guard else {
                return Err(Failure::new(
                    "E_NET_HANDLE",
                    "handle is not a listening socket",
                ));
            };
            listener
                .try_clone()
                .map_err(|error| Failure::io(&error, "cannot configure listener"))?
        };
        listener
            .set_nonblocking(true)
            .map_err(|error| Failure::io(&error, "cannot configure listener"))?;
        let started = Instant::now();
        loop {
            match listener.accept() {
                Ok((stream, _)) => break stream,
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    if started.elapsed() >= timeout {
                        return Err(Failure::new(
                            "E_NET_TIMEOUT",
                            "no connection arrived in time",
                        ));
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Err(error) => return Err(Failure::io(&error, "accept failed")),
            }
        }
    };
    accepted
        .set_nonblocking(false)
        .map_err(|error| Failure::io(&error, "cannot configure connection"))?;
    let _ = accepted.set_nodelay(true);
    Ok(accepted)
}

fn local_port(table: &SocketTable, handle: i64) -> Result<Value, Failure> {
    let slot = table
        .get(handle)
        .ok_or_else(|| Failure::new("E_NET_HANDLE", "socket handle is not open"))?;
    let address = match &*locked(&slot) {
        Socket::Listener(socket) => socket.local_addr(),
        Socket::Stream(socket) => socket.local_addr(),
        Socket::Datagram(socket) => socket.local_addr(),
        Socket::Tls(stream) => stream.tcp().local_addr(),
    }
    .map_err(|error| Failure::io(&error, "cannot read local address"))?;
    Ok(int(i64::from(address.port())))
}

/// The peer of a connected TCP or TLS socket as `host:port`, with an IPv6 host in brackets and an
/// IPv4-mapped IPv6 address (a dual-stack listener) written as the IPv4 address it carries.
fn peer_address(table: &SocketTable, handle: i64) -> Result<Value, Failure> {
    let slot = table.get(handle).ok_or_else(|| {
        Failure::new(
            "E_NET_HANDLE",
            "handle is not a connected TCP or TLS socket",
        )
    })?;
    let address = match &*locked(&slot) {
        Socket::Stream(socket) => socket.peer_addr(),
        Socket::Tls(stream) => stream.tcp().peer_addr(),
        _ => {
            return Err(Failure::new(
                "E_NET_HANDLE",
                "handle is not a connected TCP or TLS socket",
            ))
        }
    }
    .map_err(|error| Failure::io(&error, "cannot read peer address"))?;
    Ok(text(&format_peer(address)))
}

fn format_peer(address: SocketAddr) -> String {
    match address.ip() {
        std::net::IpAddr::V4(host) => format!("{host}:{}", address.port()),
        std::net::IpAddr::V6(host) => match host.to_ipv4_mapped() {
            Some(mapped) => format!("{mapped}:{}", address.port()),
            None => format!("[{host}]:{}", address.port()),
        },
    }
}

fn send(
    policy: &HostPolicy,
    table: &mut SocketTable,
    handle: i64,
    data: &[u8],
) -> Result<Value, Failure> {
    let slot = table.get(handle).ok_or_else(|| {
        Failure::new(
            "E_NET_HANDLE",
            "handle is not a connected TCP or TLS socket",
        )
    })?;
    match &mut *locked(&slot) {
        Socket::Stream(stream) => {
            still_open(stream.set_write_timeout(Some(send_timeout(policy))))?;
            stream
                .write_all(data)
                .map_err(|error| Failure::io(&error, "send failed"))?;
        }
        Socket::Tls(stream) => {
            still_open(stream.tcp().set_write_timeout(Some(send_timeout(policy))))?;
            stream
                .write_all(data)
                .map_err(|error| Failure::io(&error, "send failed"))?;
        }
        _ => {
            return Err(Failure::new(
                "E_NET_HANDLE",
                "handle is not a connected TCP or TLS socket",
            ))
        }
    }
    Ok(int(data.len() as i64))
}

fn read_limit(policy: &HostPolicy, max: i64) -> Result<usize, Failure> {
    let cap = policy.max_socket_read_bytes as i64;
    if max < 1 || max > cap {
        return Err(Failure::new(
            "E_NET_ARGUMENT",
            format!("read size must be 1 to {cap} bytes; `[sockets].max_read_bytes` in guion.toml sets the most"),
        ));
    }
    Ok(max as usize)
}

fn recv(
    policy: &HostPolicy,
    table: &mut SocketTable,
    handle: i64,
    max: i64,
    timeout: i64,
) -> Result<Value, Failure> {
    let max = read_limit(policy, max)?;
    let timeout = timeout_of(policy, timeout)?;
    let mut buffer = vec![0u8; max];
    let slot = table.get(handle).ok_or_else(|| {
        Failure::new(
            "E_NET_HANDLE",
            "handle is not a connected TCP or TLS socket",
        )
    })?;
    let count = match &mut *locked(&slot) {
        Socket::Stream(stream) => {
            still_open(stream.set_read_timeout(Some(timeout)))?;
            stream.read(&mut buffer)
        }
        Socket::Tls(stream) => {
            still_open(stream.tcp().set_read_timeout(Some(timeout)))?;
            stream.read(&mut buffer)
        }
        _ => {
            return Err(Failure::new(
                "E_NET_HANDLE",
                "handle is not a connected TCP or TLS socket",
            ))
        }
    }
    .map_err(|error| Failure::io(&error, "receive failed"))?;
    buffer.truncate(count);
    Ok(Value::Bytes(Shared::new(buffer)))
}

fn udp_send_to(
    policy: &HostPolicy,
    table: &mut SocketTable,
    handle: i64,
    host: &str,
    port: i64,
    data: &[u8],
) -> Result<Value, Failure> {
    let port = port_of(port)?;
    if !permitted(policy, false, host, port) {
        return Err(denied(
            policy,
            "sending",
            host,
            port,
            "--allow-connect",
            false,
        ));
    }
    if data.len() > policy.max_socket_read_bytes {
        return Err(Failure::new(
            "E_NET_ARGUMENT",
            format!(
                "datagram of {} bytes is too large; `[sockets].max_read_bytes` in guion.toml sets the most (now {})",
                data.len(),
                policy.max_socket_read_bytes
            ),
        ));
    }
    let address = resolve(host, port)?
        .into_iter()
        .next()
        .ok_or_else(|| Failure::new("E_NET_RESOLVE", format!("`{host}` has no addresses")))?;
    let slot = table
        .get(handle)
        .ok_or_else(|| Failure::new("E_NET_HANDLE", "handle is not a UDP socket"))?;
    let guard = locked(&slot);
    let Socket::Datagram(socket) = &*guard else {
        return Err(Failure::new("E_NET_HANDLE", "handle is not a UDP socket"));
    };
    let sent = socket
        .send_to(data, address)
        .map_err(|error| Failure::io(&error, "send failed"))?;
    Ok(int(sent as i64))
}

fn udp_recv_from(
    policy: &HostPolicy,
    table: &mut SocketTable,
    handle: i64,
    max: i64,
    timeout: i64,
) -> Result<Value, Failure> {
    let max = read_limit(policy, max)?;
    let timeout = timeout_of(policy, timeout)?;
    let slot = table
        .get(handle)
        .ok_or_else(|| Failure::new("E_NET_HANDLE", "handle is not a UDP socket"))?;
    let guard = locked(&slot);
    let Socket::Datagram(socket) = &*guard else {
        return Err(Failure::new("E_NET_HANDLE", "handle is not a UDP socket"));
    };
    socket
        .set_read_timeout(Some(timeout))
        .map_err(|error| Failure::io(&error, "cannot configure socket"))?;
    let mut buffer = vec![0u8; max];
    let (count, sender) = socket
        .recv_from(&mut buffer)
        .map_err(|error| Failure::io(&error, "receive failed"))?;
    buffer.truncate(count);
    Ok(Value::List(Shared::new(vec![
        Value::Bytes(Shared::new(buffer)),
        Value::Bytes(Shared::new(sender.to_string().into_bytes())),
    ])))
}

const MAX_PEM_BYTES: usize = 256 * 1024;

fn crypto_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

fn tls_io(error: &std::io::Error, what: &str) -> Failure {
    let tls = error
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<rustls::Error>());
    match tls {
        Some(rustls::Error::InvalidCertificate(reason)) => Failure::new(
            "E_TLS_CERTIFICATE",
            format!("{what}: certificate rejected: {reason:?}"),
        ),
        Some(other) => Failure::new("E_TLS_HANDSHAKE", format!("{what}: {other}")),
        None => {
            let failure = Failure::io(error, what);
            if failure.code == "E_NET_IO" {
                Failure::new("E_TLS_HANDSHAKE", failure.message)
            } else {
                failure
            }
        }
    }
}

pub(crate) fn parse_certificates(pem: &str) -> Result<Vec<CertificateDer<'static>>, Failure> {
    if pem.len() > MAX_PEM_BYTES {
        return Err(Failure::new("E_TLS_ARGUMENT", "PEM text is too large"));
    }
    CertificateDer::pem_slice_iter(pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(|error| {
            Failure::new(
                "E_TLS_ARGUMENT",
                format!("invalid certificate PEM: {error}"),
            )
        })
}

fn parse_private_key(pem: &str) -> Result<PrivateKeyDer<'static>, Failure> {
    if pem.len() > MAX_PEM_BYTES {
        return Err(Failure::new("E_TLS_ARGUMENT", "PEM text is too large"));
    }
    PrivateKeyDer::from_pem_slice(pem.as_bytes()).map_err(|error| {
        Failure::new(
            "E_TLS_ARGUMENT",
            format!("invalid private key PEM: {error}"),
        )
    })
}

fn complete_handshake<D>(
    connection: &mut rustls::ConnectionCommon<D>,
    tcp: &mut TcpStream,
    timeout: Duration,
) -> Result<(), Failure> {
    still_open(tcp.set_read_timeout(Some(timeout)))?;
    still_open(tcp.set_write_timeout(Some(timeout)))?;
    let started = Instant::now();
    while connection.is_handshaking() {
        if started.elapsed() >= timeout {
            return Err(Failure::new("E_NET_TIMEOUT", "TLS handshake timed out"));
        }
        connection
            .complete_io(tcp)
            .map_err(|error| tls_io(&error, "TLS handshake failed"))?;
    }
    Ok(())
}

/// Takes any certificate. The handshake's own signature is still checked, so the server holds the
/// key of the certificate it shows; whose certificate it is stays unknown.
#[derive(Debug)]
struct AnyCertificate(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: rustls::pki_types::UnixTime,
    ) -> Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            certificate,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &rustls::DigitallySignedStruct,
    ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            certificate,
            signature,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// `tls_connect(host, port, timeout_ms, extra_ca_pem)`,
/// `tls_accept(listener, timeout_ms, certificate_chain_pem, private_key_pem)`, their forms with
/// client certificates, `tls_upgrade` and `tls_server_end_point`.
pub(crate) fn run_tls(
    policy: &HostPolicy,
    table: &mut SocketTable,
    function: TlsFunction,
    mut operands: Vec<Value>,
    span: Span,
) -> Result<Value, RuntimeError> {
    operands.reverse();
    let mut next = || operands.pop().ok_or_else(|| type_error(span));
    let outcome = match function {
        TlsFunction::Connect | TlsFunction::ConnectIdentity => {
            let (Value::Text(host), Value::Int(port), Value::Int(timeout), Value::Text(ca)) =
                (next()?, next()?, next()?, next()?)
            else {
                return Err(type_error(span));
            };
            let identity = if function == TlsFunction::ConnectIdentity {
                let (Value::Text(chain), Value::Text(key)) = (next()?, next()?) else {
                    return Err(type_error(span));
                };
                Some((chain, key))
            } else {
                None
            };
            tls_connect(
                policy,
                table,
                host.as_ref(),
                port.to_i64().unwrap_or(-1),
                timeout.to_i64().unwrap_or(-1),
                ca.as_ref(),
                identity
                    .as_ref()
                    .map(|(chain, key)| (chain.as_ref(), key.as_ref())),
            )
        }
        TlsFunction::Accept | TlsFunction::AcceptVerified => {
            let (Value::Int(handle), Value::Int(timeout), Value::Text(chain), Value::Text(key)) =
                (next()?, next()?, next()?, next()?)
            else {
                return Err(type_error(span));
            };
            let client_ca = if function == TlsFunction::AcceptVerified {
                let Value::Text(client_ca) = next()? else {
                    return Err(type_error(span));
                };
                Some(client_ca)
            } else {
                None
            };
            tls_accept(
                policy,
                table,
                handle.to_i64().unwrap_or(-1),
                timeout.to_i64().unwrap_or(-1),
                chain.as_ref(),
                key.as_ref(),
                client_ca.as_ref().map(|client_ca| client_ca.as_ref()),
            )
        }
        TlsFunction::Upgrade => {
            let (
                Value::Int(handle),
                Value::Text(server_name),
                Value::Int(timeout),
                Value::Text(ca),
                Value::Text(chain),
                Value::Text(key),
                Value::Bool(verified),
            ) = (
                next()?,
                next()?,
                next()?,
                next()?,
                next()?,
                next()?,
                next()?,
            )
            else {
                return Err(type_error(span));
            };
            let identity: Option<(&str, &str)> =
                if chain.as_ref().is_empty() && key.as_ref().is_empty() {
                    None
                } else {
                    Some((chain.as_ref(), key.as_ref()))
                };
            tls_upgrade(
                policy,
                table,
                handle.to_i64().unwrap_or(-1),
                server_name.as_ref(),
                timeout.to_i64().unwrap_or(-1),
                ca.as_ref(),
                identity,
                verified,
            )
        }
        TlsFunction::ServerEndPoint => {
            let Value::Int(handle) = next()? else {
                return Err(type_error(span));
            };
            tls_server_end_point(table, handle.to_i64().unwrap_or(-1))
        }
    };
    Ok(match outcome {
        Ok(value) => Value::ResultOk(Box::new(value)),
        Err(failure) => Value::ResultErr(Box::new(Value::List(Shared::new(vec![
            text(failure.code),
            text(&failure.explained(policy)),
        ])))),
    })
}

fn tls_connect(
    policy: &HostPolicy,
    table: &mut SocketTable,
    host: &str,
    port: i64,
    timeout: i64,
    extra_ca: &str,
    identity: Option<(&str, &str)>,
) -> Result<Value, Failure> {
    let port = port_of(port)?;
    let timeout_value = timeout_of(policy, timeout)?;
    if !permitted(policy, false, host, port) {
        return Err(denied(
            policy,
            "connect",
            host,
            port,
            "--allow-connect",
            false,
        ));
    }
    let mut connection = client_connection(host, extra_ca, identity, true)?;
    let mut last = Failure::new("E_NET_RESOLVE", format!("`{host}` has no addresses"));
    for address in resolve(host, port)? {
        match TcpStream::connect_timeout(&address, timeout_value) {
            Ok(mut tcp) => {
                let _ = tcp.set_nodelay(true);
                complete_handshake(&mut connection, &mut tcp, timeout_value)?;
                let stream = StreamOwned::new(connection, tcp);
                return Ok(int(
                    table.insert(Socket::Tls(TlsStream::Client(Box::new(stream))))?
                ));
            }
            Err(error) => last = Failure::io(&error, &format!("cannot connect to {host}:{port}")),
        }
    }
    Err(last)
}

/// The client side of a handshake with the server called `host`. With `verified` false any
/// certificate is taken.
fn client_connection(
    host: &str,
    extra_ca: &str,
    identity: Option<(&str, &str)>,
    verified: bool,
) -> Result<ClientConnection, Failure> {
    let server_name = ServerName::try_from(host.to_owned()).map_err(|_| {
        Failure::new(
            "E_TLS_ARGUMENT",
            format!("`{host}` is not a valid server name"),
        )
    })?;
    let mut roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    if !extra_ca.is_empty() {
        for certificate in parse_certificates(extra_ca)? {
            roots.add(certificate).map_err(|error| {
                Failure::new("E_TLS_ARGUMENT", format!("bad CA certificate: {error}"))
            })?;
        }
    }
    let builder = ClientConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .map_err(|error| Failure::new("E_TLS_HANDSHAKE", error.to_string()))?;
    let builder = if verified {
        builder.with_root_certificates(roots)
    } else {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate(crypto_provider())))
    };
    let config = match identity {
        None => builder.with_no_client_auth(),
        Some((chain, key)) => builder
            .with_client_auth_cert(parse_certificates(chain)?, parse_private_key(key)?)
            .map_err(|error| {
                Failure::new(
                    "E_TLS_ARGUMENT",
                    format!("client certificate and key do not match: {error}"),
                )
            })?,
    };
    ClientConnection::new(Arc::new(config), server_name)
        .map_err(|error| Failure::new("E_TLS_HANDSHAKE", error.to_string()))
}

/// A client handshake on a TCP connection that is open. The handle stays the same and is a TLS
/// connection afterwards. A handshake that fails closes it: what the peer sent of the handshake is
/// gone, so nothing can follow in the clear.
#[allow(clippy::too_many_arguments)]
fn tls_upgrade(
    policy: &HostPolicy,
    table: &mut SocketTable,
    handle: i64,
    server_name: &str,
    timeout: i64,
    extra_ca: &str,
    identity: Option<(&str, &str)>,
    verified: bool,
) -> Result<Value, Failure> {
    let timeout_value = timeout_of(policy, timeout)?;
    let slot = table
        .get(handle)
        .ok_or_else(|| Failure::new("E_NET_HANDLE", "handle is not a connected TCP socket"))?;
    let mut connection = client_connection(server_name, extra_ca, identity, verified)?;
    let mut socket = locked(&slot);
    let Socket::Stream(stream) = &*socket else {
        return Err(Failure::new(
            "E_NET_HANDLE",
            "handle is not a connected TCP socket",
        ));
    };
    let mut tcp = stream
        .try_clone()
        .map_err(|error| Failure::io(&error, "cannot configure socket"))?;
    if let Err(failure) = complete_handshake(&mut connection, &mut tcp, timeout_value) {
        let _ = tcp.shutdown(std::net::Shutdown::Both);
        drop(socket);
        table.remove(handle);
        return Err(failure);
    }
    *socket = Socket::Tls(TlsStream::Client(Box::new(StreamOwned::new(
        connection, tcp,
    ))));
    Ok(int(handle))
}

fn tls_server_end_point(table: &SocketTable, handle: i64) -> Result<Value, Failure> {
    let missing = || Failure::new("E_NET_HANDLE", "handle is not a TLS connection to a server");
    let slot = table.get(handle).ok_or_else(missing)?;
    let socket = locked(&slot);
    let Socket::Tls(TlsStream::Client(stream)) = &*socket else {
        return Err(missing());
    };
    let certificate = stream
        .conn
        .peer_certificates()
        .and_then(|chain| chain.first())
        .ok_or_else(missing)?;
    guion_crypto::tls_server_end_point(certificate)
        .map(|digest| Value::Bytes(Shared::new(digest)))
        .map_err(|error| Failure::new("E_TLS_CERTIFICATE", error.message))
}

fn tls_accept(
    policy: &HostPolicy,
    table: &mut SocketTable,
    handle: i64,
    timeout: i64,
    chain: &str,
    key: &str,
    client_ca: Option<&str>,
) -> Result<Value, Failure> {
    let timeout_value = timeout_of(policy, timeout)?;
    let certificates = parse_certificates(chain)?;
    let key = parse_private_key(key)?;
    let builder = ServerConfig::builder_with_provider(crypto_provider())
        .with_safe_default_protocol_versions()
        .map_err(|error| Failure::new("E_TLS_HANDSHAKE", error.to_string()))?;
    let builder = match client_ca {
        None => builder.with_no_client_auth(),
        Some(client_ca) => {
            let mut roots = RootCertStore::empty();
            for certificate in parse_certificates(client_ca)? {
                roots.add(certificate).map_err(|error| {
                    Failure::new(
                        "E_TLS_ARGUMENT",
                        format!("bad client CA certificate: {error}"),
                    )
                })?;
            }
            let verifier =
                WebPkiClientVerifier::builder_with_provider(Arc::new(roots), crypto_provider())
                    .build()
                    .map_err(|error| {
                        Failure::new("E_TLS_ARGUMENT", format!("bad client CA: {error}"))
                    })?;
            builder.with_client_cert_verifier(verifier)
        }
    };
    let config = builder
        .with_single_cert(certificates, key)
        .map_err(|error| {
            Failure::new(
                "E_TLS_ARGUMENT",
                format!("certificate and key do not match: {error}"),
            )
        })?;
    let mut tcp = accept_stream(policy, table, handle, timeout)?;
    let mut connection = ServerConnection::new(Arc::new(config))
        .map_err(|error| Failure::new("E_TLS_HANDSHAKE", error.to_string()))?;
    complete_handshake(&mut connection, &mut tcp, timeout_value)?;
    let stream = StreamOwned::new(connection, tcp);
    Ok(int(table.insert(Socket::Tls(TlsStream::Server(
        Box::new(stream),
    )))?))
}

#[cfg(test)]
mod tests {
    use super::format_peer;

    #[test]
    fn peers_are_written_as_host_and_port_with_ipv6_in_brackets() {
        let peer = |text: &str| format_peer(text.parse().unwrap());
        assert_eq!(peer("127.0.0.1:4000"), "127.0.0.1:4000");
        assert_eq!(peer("[::1]:4000"), "[::1]:4000");
        assert_eq!(peer("[2001:db8::7]:80"), "[2001:db8::7]:80");
        // A dual-stack listener reports an IPv4 client as an IPv4-mapped IPv6 address.
        assert_eq!(peer("[::ffff:192.0.2.9]:4000"), "192.0.2.9:4000");
        assert_eq!(peer("[::ffff:7f00:1]:1"), "127.0.0.1:1");
    }
}
