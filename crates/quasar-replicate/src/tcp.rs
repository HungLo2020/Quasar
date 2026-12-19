//! TCP as a [`Transport`]: each datagram is a length-prefixed frame on a
//! stream (a [`StreamConnection`] with [`LengthPrefixed::u32_le`] framing).
//! Non-blocking; partial reads and writes are buffered. Use
//! [`EndpointConfig::resend`](crate::EndpointConfig) `= false` over TCP,
//! which already delivers in order. A peer that sends a frame over the cap
//! is disconnected.
use crate::stream::{LengthPrefixed, StreamConnection};
use quasar_net::Transport;
use std::collections::BTreeMap;
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};

/// Largest frame accepted.
const MAX_FRAME: usize = 1 << 20;

type Stream = StreamConnection<TcpStream, ()>;

fn stream(stream: TcpStream) -> io::Result<Stream> {
    stream.set_nonblocking(true)?;
    stream.set_nodelay(true)?;
    Ok(StreamConnection::new(
        stream,
        LengthPrefixed::u32_le(MAX_FRAME),
        (),
    ))
}

/// Writes and reads what the stream takes and has, without blocking.
fn pump(s: &mut Stream) {
    s.flush(0);
    s.fill(0, usize::MAX);
}

fn queue(s: &mut Stream, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > MAX_FRAME {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "frame too large",
        ));
    }
    if !s.is_open() {
        // Gone: like a lost datagram.
        return Ok(());
    }
    s.send(bytes)?;
    s.flush(0);
    Ok(())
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
            Some(s) => queue(s, bytes),
            // Gone: like a lost datagram.
            None => Ok(()),
        }
    }
    fn recv(&mut self) -> io::Result<Option<(SocketAddr, Vec<u8>)>> {
        loop {
            match self.listener.accept() {
                Ok((s, addr)) => {
                    self.streams.insert(addr, stream(s)?);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        let mut found = None;
        let mut finished = Vec::new();
        for (addr, s) in &mut self.streams {
            pump(s);
            if let Some(((), frame)) = s.next_packet() {
                found = Some((*addr, frame));
                break;
            }
            if !s.is_open() {
                finished.push(*addr);
            }
        }
        for addr in finished {
            self.streams.remove(&addr);
        }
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
        let s = TcpStream::connect(addr)?;
        let server = s.peer_addr()?;
        Ok(Self {
            stream: stream(s)?,
            server,
        })
    }
    pub fn server(&self) -> SocketAddr {
        self.server
    }
    pub fn is_closed(&self) -> bool {
        !self.stream.is_open()
    }
}

impl Transport for TcpClientTransport {
    type Addr = SocketAddr;
    fn send(&mut self, _to: &SocketAddr, bytes: &[u8]) -> io::Result<()> {
        queue(&mut self.stream, bytes)
    }
    fn recv(&mut self) -> io::Result<Option<(SocketAddr, Vec<u8>)>> {
        pump(&mut self.stream);
        Ok(self.stream.next_packet().map(|((), f)| (self.server, f)))
    }
}
