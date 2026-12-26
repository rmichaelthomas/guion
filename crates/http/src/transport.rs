//! A byte stream to a server: TCP, or TLS over another transport (over TCP, or over a TLS
//! tunnel through an HTTPS proxy). Reads and writes wait at most [`SLICE`](crate::SLICE) and then
//! report `WouldBlock`, so that the caller can look at its deadline.
//!
//! The wait is the socket's own timeout, except on Windows, where a socket is left in an
//! undefined state by a timed-out call: there the socket does not block, and the wait is a sleep
//! that grows from a few microseconds up to the slice.

use crate::{failed, Control, Error, SLICE};
use rustls::pki_types::ServerName;
use rustls::{ClientConfig, ClientConnection};
use std::io::{self, ErrorKind, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

pub(crate) trait Transport: Read + Write + Send {
    fn tcp(&self) -> &TcpStream;

    /// Whether nothing already taken from the socket is waiting to be read.
    fn drained(&mut self) -> bool {
        true
    }
}

/// Whether sockets are polled rather than given timeouts.
pub(crate) const POLLED: bool = cfg!(windows);
const SHORTEST_PAUSE: Duration = Duration::from_micros(20);

pub(crate) struct Socket {
    stream: TcpStream,
    pause: Duration,
}

impl Socket {
    pub(crate) fn new(stream: TcpStream) -> io::Result<Socket> {
        stream.set_nodelay(true)?;
        if POLLED {
            stream.set_nonblocking(true)?;
        } else {
            stream.set_read_timeout(Some(SLICE))?;
            stream.set_write_timeout(Some(SLICE))?;
        }
        Ok(Socket {
            stream,
            pause: SHORTEST_PAUSE,
        })
    }

    fn paced(&mut self, result: io::Result<usize>) -> io::Result<usize> {
        if POLLED {
            match &result {
                Err(error) if would_block(error) => {
                    std::thread::sleep(self.pause);
                    self.pause = (self.pause * 2).min(SLICE);
                }
                _ => self.pause = SHORTEST_PAUSE,
            }
        }
        result
    }
}

impl Read for Socket {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let result = self.stream.read(buffer);
        self.paced(result)
    }
}

impl Write for Socket {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let result = self.stream.write(data);
        self.paced(result)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

impl Transport for Socket {
    fn tcp(&self) -> &TcpStream {
        &self.stream
    }
}

pub(crate) fn would_block(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
    )
}

pub(crate) struct Tls {
    connection: ClientConnection,
    inner: Box<dyn Transport>,
}

impl Tls {
    /// Performs the handshake with `host` over `inner`.
    pub(crate) fn connect(
        config: &Arc<ClientConfig>,
        host: &str,
        inner: Box<dyn Transport>,
        control: Control<'_>,
    ) -> Result<Tls, Error> {
        let name = host.trim_start_matches('[').trim_end_matches(']');
        let name = ServerName::try_from(name.to_owned()).map_err(|_| failed("invalid DNS name"))?;
        let connection = ClientConnection::new(Arc::clone(config), name)
            .map_err(|error| failed(error.to_string()))?;
        let mut tls = Tls { connection, inner };
        while tls.connection.is_handshaking() {
            control.check()?;
            let step = if tls.connection.wants_write() {
                tls.send_tls()
            } else {
                tls.receive_tls()
            };
            match step {
                Ok(()) => {}
                Err(error) if would_block(&error) => {}
                Err(error) => return Err(failed(format!("TLS handshake failed: {error}"))),
            }
        }
        Ok(tls)
    }

    fn send_tls(&mut self) -> io::Result<()> {
        while self.connection.wants_write() {
            if self.connection.write_tls(&mut self.inner)? == 0 {
                return Err(ErrorKind::WriteZero.into());
            }
        }
        self.inner.flush()
    }

    /// Reads one batch of records; the end of the transport is left for `reader` to report.
    fn receive_tls(&mut self) -> io::Result<()> {
        let count = self.connection.read_tls(&mut self.inner)?;
        if let Err(error) = self.connection.process_new_packets() {
            // Tell the peer why before giving up.
            let _ = self.send_tls();
            return Err(io::Error::new(ErrorKind::InvalidData, error));
        }
        if count == 0 && self.connection.is_handshaking() {
            return Err(ErrorKind::UnexpectedEof.into());
        }
        Ok(())
    }
}

impl Read for Tls {
    /// Receives at most one batch from the transport. A batch that holds no plaintext (part of a
    /// record, or a record that is only TLS's own) is reported as `WouldBlock`, so that a peer
    /// that keeps sending them cannot keep the caller from its deadline.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let mut received = false;
        loop {
            match self.connection.reader().read(buffer) {
                // Nothing decrypted is waiting. A connection cut without `close_notify` is an
                // error here, never a short body.
                Err(error) if error.kind() == ErrorKind::WouldBlock => {}
                result => return result,
            }
            if self.connection.wants_write() {
                match self.send_tls() {
                    Err(error) if !would_block(&error) => return Err(error),
                    _ => {}
                }
            }
            if received {
                return Err(ErrorKind::WouldBlock.into());
            }
            self.receive_tls()?;
            received = true;
        }
    }
}

impl Write for Tls {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // Records still queued go first, so that the queue stays bounded.
        self.send_tls()?;
        let count = self.connection.writer().write(data)?;
        match self.send_tls() {
            // The bytes are taken; `flush` sends what is left.
            Err(error) if !would_block(&error) => Err(error),
            _ => Ok(count),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send_tls()
    }
}

impl Transport for Tls {
    fn tcp(&self) -> &TcpStream {
        self.inner.tcp()
    }

    fn drained(&mut self) -> bool {
        matches!(
            self.connection.reader().read(&mut [0]),
            Err(error) if error.kind() == ErrorKind::WouldBlock
        ) && self.inner.drained()
    }
}

impl Transport for Box<dyn Transport> {
    fn tcp(&self) -> &TcpStream {
        (**self).tcp()
    }

    fn drained(&mut self) -> bool {
        (**self).drained()
    }
}

/// A transport with bytes already read from it, which are read again first.
pub(crate) struct Prefixed {
    pub(crate) first: io::Cursor<Vec<u8>>,
    pub(crate) inner: Box<dyn Transport>,
}

impl Prefixed {
    fn spent(&self) -> bool {
        self.first.position() == self.first.get_ref().len() as u64
    }
}

impl Read for Prefixed {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.spent() {
            self.inner.read(buffer)
        } else {
            self.first.read(buffer)
        }
    }
}

impl Write for Prefixed {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.inner.write(data)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Transport for Prefixed {
    fn tcp(&self) -> &TcpStream {
        self.inner.tcp()
    }

    fn drained(&mut self) -> bool {
        self.spent() && self.inner.drained()
    }
}
