//! TCP as a [`Transport`]: each datagram is a length-prefixed frame on a
//! stream (a [`StreamConnection`] with [`LengthPrefixed::u32_le`] framing).
//! Non-blocking; partial reads and writes are buffered. Use
//! [`EndpointConfig::resend`](crate::EndpointConfig) `= false` over TCP,
//! which already delivers in order. A peer that sends a frame over the cap,
//! doesn't read what it is sent, or is silent for half a minute is
//! disconnected.
use crate::endpoint::ConnectionId;
use crate::stream::{LengthPrefixed, StreamConfig, StreamConnection, StreamEvent, StreamServer};
use quasar_net::Transport;
use std::collections::BTreeMap;
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::time::Instant;

/// Largest frame accepted.
const MAX_FRAME: usize = 1 << 20;

fn config() -> StreamConfig {
    StreamConfig {
        // `EndpointConfig::max_connections` limits those that can play.
        max_connections: 4096,
        ..StreamConfig::default()
    }
}

fn framing() -> LengthPrefixed {
    LengthPrefixed::u32_le(MAX_FRAME)
}

/// The time for the stream layer, and whether the streams were looked at
/// since the last time that nothing was waiting. Once is enough for all that
/// is received in a row, and a peer that sends all the time doesn't keep the
/// others waiting.
struct Turn {
    started: Instant,
    looked: bool,
}

impl Turn {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            looked: false,
        }
    }

    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    /// The next packet of `streams`, out of `next`, with `look` in between.
    fn receive<S, P>(
        &mut self,
        streams: &mut S,
        look: fn(&mut S, u64),
        next: fn(&mut S) -> Option<P>,
    ) -> Option<P> {
        let mut packet = next(streams);
        if packet.is_none() && !self.looked {
            look(streams, self.now());
            packet = next(streams);
        }
        self.looked = packet.is_some();
        packet
    }
}

fn queue(s: &mut StreamConnection<TcpStream, ()>, bytes: &[u8], now: u64) -> io::Result<()> {
    if s.is_open() {
        s.send(bytes)?;
        s.flush(now);
    }
    // Gone: like a lost datagram.
    Ok(())
}

/// A listening TCP transport; peers are addressed by their socket address.
pub struct TcpServerTransport {
    streams: Streams,
    turn: Turn,
}

struct Streams {
    server: StreamServer<TcpListener, ()>,
    ids: BTreeMap<SocketAddr, ConnectionId>,
}

impl Streams {
    fn look(&mut self, now: u64) {
        // Nobody else can connect for now, which harms nobody who is there.
        let _ = self.server.update(now);
        self.note();
    }

    fn next(&mut self) -> Option<(SocketAddr, Vec<u8>)> {
        let next = self.server.receive();
        if next.is_none() {
            // Those that closed are gone now.
            self.note();
        }
        let (id, (), frame) = next?;
        Some((*self.server.addr(id)?, frame))
    }

    fn note(&mut self) {
        for event in self.server.take_events() {
            match event {
                StreamEvent::Connected(id, addr) => {
                    self.ids.insert(addr, id);
                }
                StreamEvent::Disconnected(id, _) => self.ids.retain(|_, i| *i != id),
            }
        }
    }
}

impl TcpServerTransport {
    pub fn bind(addr: impl ToSocketAddrs) -> io::Result<Self> {
        let listener = TcpListener::bind(addr)?;
        listener.set_nonblocking(true)?;
        Ok(Self {
            streams: Streams {
                server: StreamServer::new(listener, config(), framing, ()),
                ids: BTreeMap::new(),
            },
            turn: Turn::new(),
        })
    }
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.streams.server.listener().local_addr()
    }
    /// Open streams.
    pub fn peers(&self) -> usize {
        self.streams.ids.len()
    }
}

impl Transport for TcpServerTransport {
    type Addr = SocketAddr;
    fn send(&mut self, to: &SocketAddr, bytes: &[u8]) -> io::Result<()> {
        let id = self.streams.ids.get(to);
        match id.and_then(|id| self.streams.server.connection_mut(*id)) {
            Some(s) => queue(s, bytes, self.turn.now()),
            // Gone: like a lost datagram.
            None => Ok(()),
        }
    }
    fn recv(&mut self) -> io::Result<Option<(SocketAddr, Vec<u8>)>> {
        let turn = &mut self.turn;
        Ok(turn.receive(&mut self.streams, Streams::look, Streams::next))
    }
}

/// A TCP connection to a server; the server is the only peer.
pub struct TcpClientTransport {
    stream: StreamConnection<TcpStream, ()>,
    server: SocketAddr,
    turn: Turn,
}

impl TcpClientTransport {
    pub fn connect(addr: impl ToSocketAddrs) -> io::Result<Self> {
        let s = TcpStream::connect(addr)?;
        s.set_nonblocking(true)?;
        s.set_nodelay(true)?;
        Ok(Self {
            server: s.peer_addr()?,
            stream: StreamConnection::new(s, framing(), ()),
            turn: Turn::new(),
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
        queue(&mut self.stream, bytes, self.turn.now())
    }
    fn recv(&mut self) -> io::Result<Option<(SocketAddr, Vec<u8>)>> {
        let look = |s: &mut StreamConnection<_, _>, now| s.update(now, &config());
        let next = StreamConnection::next_packet;
        let packet = self.turn.receive(&mut self.stream, look, next);
        Ok(packet.map(|((), frame)| (self.server, frame)))
    }
}
