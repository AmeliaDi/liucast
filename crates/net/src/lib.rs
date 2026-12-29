pub mod tls;
pub mod ws;

pub use tls::{SystemTls, TlsTransport};
pub use ws::{WebSocketClient, WsRead};

use std::collections::VecDeque;
use std::fmt;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

#[derive(Debug)]
pub enum NetError {
    Io(String),
    InvalidAddress(String),
    Tls(String),
    Unsupported(&'static str),
    Closed,
    /// A socket read/write exceeded its configured timeout. Callers poll and
    /// retry without treating this as a connection failure.
    Timeout,
}

impl fmt::Display for NetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(message) => write!(f, "network I/O error: {message}"),
            Self::InvalidAddress(address) => write!(f, "invalid address: {address}"),
            Self::Tls(message) => write!(f, "TLS error: {message}"),
            Self::Unsupported(feature) => write!(f, "unsupported: {feature}"),
            Self::Closed => write!(f, "connection closed"),
            Self::Timeout => write!(f, "network timeout"),
        }
    }
}

impl std::error::Error for NetError {}

pub trait Transport: Send {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError>;
    fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError>;
    fn flush(&mut self) -> Result<(), NetError>;

    /// Configures the read timeout. `None` blocks indefinitely. Transports
    /// without timers (in-memory tests) accept the call as a no-op.
    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<(), NetError> {
        let _ = timeout;
        Ok(())
    }
}

pub struct TcpTransport {
    stream: TcpStream,
}

impl TcpTransport {
    // TODO(opt-hw): connect/DNS and socket reads/writes go through std's portable
    // syscall layer; evaluate platform async I/O or batched writes only when
    // streaming workloads justify it.
    pub fn connect(address: &str, port: u16, timeout: Duration) -> Result<Self, NetError> {
        let addresses = (address, port)
            .to_socket_addrs()
            .map_err(|error| NetError::InvalidAddress(error.to_string()))?;
        let mut last_error = None;
        for address in addresses {
            match TcpStream::connect_timeout(&address, timeout) {
                Ok(stream) => {
                    stream
                        .set_read_timeout(Some(timeout))
                        .map_err(|error| NetError::Io(error.to_string()))?;
                    stream
                        .set_write_timeout(Some(timeout))
                        .map_err(|error| NetError::Io(error.to_string()))?;
                    return Ok(Self { stream });
                }
                Err(error) => last_error = Some(error),
            }
        }
        Err(NetError::Io(
            last_error
                .map(|error| error.to_string())
                .unwrap_or_else(|| "no addresses resolved".into()),
        ))
    }

    pub fn into_inner(self) -> TcpStream {
        self.stream
    }

    fn map_io(error: std::io::Error) -> NetError {
        // Unix reports a read timeout as `WouldBlock`; Windows reports
        // `TimedOut`. Both mean "no data yet", never a dead socket.
        match error.kind() {
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => NetError::Timeout,
            _ => NetError::Io(error.to_string()),
        }
    }
}

impl Transport for TcpTransport {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
        self.stream.read(buffer).map_err(Self::map_io)
    }

    fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError> {
        self.stream.write_all(buffer).map_err(Self::map_io)
    }

    // TODO(opt-hw): one syscall per flush is acceptable for control traffic; use
    // vectored/batched output for media packets if profiling shows syscall cost.
    fn flush(&mut self) -> Result<(), NetError> {
        self.stream.flush().map_err(Self::map_io)
    }

    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<(), NetError> {
        self.stream.set_read_timeout(timeout).map_err(Self::map_io)
    }
}

#[derive(Default)]
pub struct MemoryTransport {
    incoming: VecDeque<u8>,
    written: Vec<u8>,
}

impl MemoryTransport {
    pub fn new(incoming: impl Into<Vec<u8>>) -> Self {
        Self {
            incoming: VecDeque::from(incoming.into()),
            written: Vec::new(),
        }
    }

    pub fn written(&self) -> &[u8] {
        &self.written
    }

    pub fn into_written(self) -> Vec<u8> {
        self.written
    }
}

impl Transport for MemoryTransport {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
        let mut count = 0;
        for slot in buffer {
            match self.incoming.pop_front() {
                Some(byte) => {
                    *slot = byte;
                    count += 1;
                }
                None => break,
            }
        }
        Ok(count)
    }

    fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError> {
        self.written.extend_from_slice(buffer);
        Ok(())
    }

    fn flush(&mut self) -> Result<(), NetError> {
        Ok(())
    }
}

impl<T: Transport + ?Sized> Transport for Box<T> {
    fn read(&mut self, buffer: &mut [u8]) -> Result<usize, NetError> {
        (**self).read(buffer)
    }

    fn write_all(&mut self, buffer: &[u8]) -> Result<(), NetError> {
        (**self).write_all(buffer)
    }

    fn flush(&mut self) -> Result<(), NetError> {
        (**self).flush()
    }

    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> Result<(), NetError> {
        (**self).set_read_timeout(timeout)
    }
}

pub trait TlsConnector: Send {
    fn connect_tls(
        &self,
        host: &str,
        port: u16,
        timeout: Duration,
    ) -> Result<Box<dyn Transport + Send>, NetError>;
}

#[derive(Clone, Copy, Debug, Default)]
pub struct NoTls;

impl TlsConnector for NoTls {
    fn connect_tls(
        &self,
        _host: &str,
        _port: u16,
        _timeout: Duration,
    ) -> Result<Box<dyn Transport + Send>, NetError> {
        Err(NetError::Unsupported(
            "TLS transport is not implemented; RTMPS/OAuth remain disabled",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_transport_reads_and_writes() {
        let mut transport = MemoryTransport::new(b"abc".to_vec());
        let mut buffer = [0_u8; 2];
        assert_eq!(transport.read(&mut buffer).unwrap(), 2);
        assert_eq!(&buffer, b"ab");
        transport.write_all(b"response").unwrap();
        assert_eq!(transport.written(), b"response");
    }

    #[test]
    fn tls_is_explicitly_unavailable() {
        let result = NoTls.connect_tls("example.com", 443, Duration::from_secs(1));
        assert!(matches!(result, Err(NetError::Unsupported(_))));
    }
}
