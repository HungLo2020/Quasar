//! TCP as a [`Transport`]: each datagram is a length-prefixed frame on a
//! stream. Non-blocking; partial reads and writes are buffered. Use
//! [`EndpointConfig::resend`](crate::EndpointConfig) `= false` over TCP,
//! which already delivers in order.
use quasar_net::Transport;
use std::collections::BTreeMap;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};

/// Largest frame accepted.
const MAX_FRAME: usize = 1 << 20;

struct Stream {
    stream: TcpStream,
    read: Vec<u8>,
    write: Vec<u8>,
    closed: bool,
}

impl Stream {
    fn new(stream: TcpStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        stream.set_nodelay(true)?;
        Ok(Self {
            stream,
            read: Vec::new(),
            write: Vec::new(),
            closed: false,
        })
    }

    fn queue(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() > MAX_FRAME {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "frame too large",
            ));
        }
        self.write
            .extend_from_slice(&(bytes.len() as u32).to_le_bytes());
        self.write.extend_from_slice(bytes);
        self.flush()
    }

    fn flush(&mut self) -> io::Result<()> {
        while !self.write.is_empty() && !self.closed {
            match self.stream.write(&self.write) {
                Ok(0) => self.closed = true,
                Ok(n) => {
                    self.write.drain(..n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if is_closed(&e) => self.closed = true,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn fill(&mut self) -> io::Result<()> {
        let mut buf = [0u8; 16 * 1024];
        while !self.closed {
            match self.stream.read(&mut buf) {
                Ok(0) => self.closed = true,
                Ok(n) => self.read.extend_from_slice(&buf[..n]),
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if is_closed(&e) => self.closed = true,
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    fn frame(&mut self) -> io::Result<Option<Vec<u8>>> {
        if self.read.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_le_bytes(self.read[..4].try_into().expect("4 bytes")) as usize;
        if len > MAX_FRAME {
            self.closed = true;
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "frame too large",
            ));
        }
        if self.read.len() < 4 + len {
            return Ok(None);
        }
        let frame = self.read[4..4 + len].to_vec();
        self.read.drain(..4 + len);
        Ok(Some(frame))
    }
}

fn is_closed(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionAborted
    )
}

/// A listening TCP transport; peers are addressed by their socket address.
pub struct TcpServerTransport {
    listener: TcpListener,
    streams: BTreeMap<SocketAddr, Stream>,
}

impl TcpServerTransport {
    pub fn bind(addr: impl ToSocketAddrs) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            listener,
            streams: BTreeMap::new(),
        })
    }
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }
    /// Open streams.
    pub fn peers(&self) -> usize {
        self.streams.len()
    }
}

impl Transport for TcpServerTransport {
    type Addr = SocketAddr;
    fn send(&mut self, to: &SocketAddr, bytes: &[u8]) -> io::Result<()> {
        match self.streams.get_mut(to) {
            Some(s) => s.queue(bytes),
            // Gone: like a lost datagram.
            None => Ok(()),
        }
    }
    fn recv(&mut self) -> io::Result<Option<(SocketAddr, Vec<u8>)>> {
        loop {
            match self.listener.accept() {
                Ok((stream, addr)) => {
                    self.streams.insert(addr, Stream::new(stream)?);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        let mut found = None;
        for (addr, s) in &mut self.streams {
            s.flush()?;
            s.fill()?;
            if let Some(frame) = s.frame()? {
                found = Some((*addr, frame));
                break;
            }
        }
        self.streams.retain(|_, s| !(s.closed && s.read.len() < 4));
        Ok(found)
    }
}

/// A TCP connection to a server; the server is the only peer.
pub struct TcpClientTransport {
    stream: Stream,
    server: SocketAddr,
}

impl TcpClientTransport {
    pub fn connect(addr: impl ToSocketAddrs) -> io::Result<Self> {
        let stream = TcpStream::connect(addr)?;
        let server = stream.peer_addr()?;
        Ok(Self {
            stream: Stream::new(stream)?,
            server,
        })
    }
    pub fn server(&self) -> SocketAddr {
        self.server
    }
    pub fn is_closed(&self) -> bool {
        self.stream.closed
    }
}

impl Transport for TcpClientTransport {
    type Addr = SocketAddr;
    fn send(&mut self, _to: &SocketAddr, bytes: &[u8]) -> io::Result<()> {
        self.stream.queue(bytes)
    }
    fn recv(&mut self) -> io::Result<Option<(SocketAddr, Vec<u8>)>> {
        self.stream.flush()?;
        self.stream.fill()?;
        Ok(self.stream.frame()?.map(|f| (self.server, f)))
    }
}
