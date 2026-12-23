//! Listening for stream connections and serving all of them.
use super::{ByteStream, Framing, StreamConfig, StreamConnection, StreamError};
use crate::endpoint::ConnectionId;
use std::collections::BTreeMap;
use std::fmt::Debug;
use std::io;
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::ops::Bound;
use std::time::Duration;

/// Accepts byte streams without blocking.
pub trait StreamListener {
    type Stream: ByteStream;
    type Addr: Clone + Debug;
    /// The next waiting connection (made non-blocking), or `None`.
    fn accept(&mut self) -> io::Result<Option<(Self::Stream, Self::Addr)>>;
}

impl StreamListener for TcpListener {
    type Stream = TcpStream;
    type Addr = SocketAddr;
    fn accept(&mut self) -> io::Result<Option<(TcpStream, SocketAddr)>> {
        self.set_nonblocking(true)?;
        match TcpListener::accept(self) {
            Ok((stream, addr)) => {
                stream.set_nonblocking(true)?;
                stream.set_nodelay(true)?;
                Ok(Some((stream, addr)))
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// Connects a non-blocking TCP stream (with `TCP_NODELAY`), waiting at
/// most `timeout` for the connection.
pub fn connect_tcp(addr: impl ToSocketAddrs, timeout: Duration) -> io::Result<TcpStream> {
    let mut last = None;
    for addr in addr.to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, timeout) {
            Ok(stream) => {
                stream.set_nonblocking(true)?;
                stream.set_nodelay(true)?;
                return Ok(stream);
            }
            Err(e) => last = Some(e),
        }
    }
    Err(last.unwrap_or_else(|| io::ErrorKind::AddrNotAvailable.into()))
}

/// Something that happened on a [`StreamServer`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StreamEvent<A> {
    Connected(ConnectionId, A),
    /// The connection is gone; the reason is for logs.
    Disconnected(ConnectionId, String),
}

struct Accepted<S: ByteStream, St, A> {
    conn: StreamConnection<S, St>,
    addr: A,
}

/// Accepts connections on a [`StreamListener`] and frames each with the
/// game's [`Framing`], starting in the game's first stage.
pub struct StreamServer<L: StreamListener, St> {
    listener: L,
    config: StreamConfig,
    framing: Box<dyn Fn() -> Box<dyn Framing> + Send>,
    initial: St,
    connections: BTreeMap<ConnectionId, Accepted<L::Stream, St, L::Addr>>,
    next_id: u32,
    cursor: Option<ConnectionId>,
    events: Vec<StreamEvent<L::Addr>>,
    now: u64,
}

impl<L: StreamListener, St: Copy> StreamServer<L, St> {
    /// A server that gives each new connection `framing()` and `initial`
    /// stage.
    pub fn new<F, Fr>(listener: L, config: StreamConfig, framing: F, initial: St) -> Self
    where
        F: Fn() -> Fr + Send + 'static,
        Fr: Framing + 'static,
    {
        Self {
            listener,
            config,
            framing: Box::new(move || Box::new(framing())),
            initial,
            connections: BTreeMap::new(),
            next_id: 1,
            cursor: None,
            events: Vec::new(),
            now: 0,
        }
    }

    /// The listener.
    pub fn listener(&self) -> &L {
        &self.listener
    }

    /// Open connections.
    pub fn connections(&self) -> Vec<ConnectionId> {
        self.connections.keys().copied().collect()
    }

    /// A connection, for its stage, ciphers, transform and stats.
    pub fn connection(&self, id: ConnectionId) -> Option<&StreamConnection<L::Stream, St>> {
        self.connections.get(&id).map(|a| &a.conn)
    }

    /// A connection, to change its stage, ciphers or transform.
    pub fn connection_mut(
        &mut self,
        id: ConnectionId,
    ) -> Option<&mut StreamConnection<L::Stream, St>> {
        self.connections.get_mut(&id).map(|a| &mut a.conn)
    }

    /// The peer address of a connection.
    pub fn addr(&self, id: ConnectionId) -> Option<&L::Addr> {
        self.connections.get(&id).map(|a| &a.addr)
    }

    /// Moves a connection to `stage` (packets decoded from now on carry it).
    pub fn set_stage(&mut self, id: ConnectionId, stage: St) {
        if let Some(conn) = self.connection_mut(id) {
            conn.set_stage(stage);
        }
    }

    /// Queues a packet on a connection and returns its sequence number
    /// ([`StreamConnection::written`]). An error (a packet the framing
    /// can't carry) leaves the connection open.
    pub fn send(&mut self, id: ConnectionId, packet: &[u8]) -> io::Result<u64> {
        match self.connection_mut(id) {
            Some(conn) => conn.send(packet),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// Queues a packet on a connection behind its flush barrier
    /// ([`StreamConnection::send_buffered`]).
    pub fn send_buffered(&mut self, id: ConnectionId, packet: &[u8]) -> io::Result<u64> {
        match self.connection_mut(id) {
            Some(conn) => conn.send_buffered(packet),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// Makes everything queued on a connection writable
    /// ([`StreamConnection::mark_flush`]).
    pub fn mark_flush(&mut self, id: ConnectionId) {
        if let Some(conn) = self.connection_mut(id) {
            conn.mark_flush();
        }
    }

    /// Flushes what is queued for `id` up to its flush barrier and closes
    /// it.
    pub fn disconnect(&mut self, id: ConnectionId, reason: &str) {
        let now = self.now;
        if let Some(mut accepted) = self.connections.remove(&id) {
            accepted.conn.flush(now);
            self.events
                .push(StreamEvent::Disconnected(id, reason.to_owned()));
        }
    }

    /// Accepts, writes, reads and times out connections. `now` is
    /// milliseconds on any clock that only moves forward. The error is one of
    /// accepting (too many open files, say): the connections that are there
    /// went on, and the next update tries again.
    pub fn update(&mut self, now: u64) -> io::Result<()> {
        self.now = now;
        let accepted = self.accept();
        for accepted in self.connections.values_mut() {
            accepted.conn.update(now, &self.config);
        }
        accepted
    }

    fn accept(&mut self) -> io::Result<()> {
        while let Some((stream, addr)) = self.listener.accept()? {
            if self.connections.len() >= self.config.max_connections {
                drop(stream);
                continue;
            }
            let id = ConnectionId(self.next_id);
            self.next_id += 1;
            let conn = StreamConnection::with_boxed(
                stream,
                (self.framing)(),
                self.initial,
                Some(self.now),
            );
            self.connections.insert(
                id,
                Accepted {
                    conn,
                    addr: addr.clone(),
                },
            );
            self.events.push(StreamEvent::Connected(id, addr));
        }
        Ok(())
    }

    /// The next received packet of any connection, with its stage, one at a
    /// time (round robin over connections, in order within each). Handle it
    /// fully (switching stage or cipher if it says so) before asking for
    /// the next. Connections that closed are reported in
    /// [`take_events`](Self::take_events) once their buffered packets are
    /// out.
    pub fn receive(&mut self) -> Option<(ConnectionId, St, Vec<u8>)> {
        loop {
            let (id, stage, packet) = self.receive_checked()?;
            match packet {
                Ok(packet) => return Some((id, stage, packet)),
                Err(error) => self.connection_mut(id).expect("just heard").refuse(&error),
            }
        }
    }

    /// Like [`receive`](Self::receive), but a packet a connection can't
    /// decode comes back as its [`StreamError`] with the connection left
    /// open ([`StreamConnection::try_next_packet`]): answer, then
    /// [`disconnect`](Self::disconnect) it.
    pub fn receive_checked(&mut self) -> Option<(ConnectionId, St, Result<Vec<u8>, StreamError>)> {
        let mut last = self.cursor;
        for _ in 0..self.connections.len() {
            // The next one, and after the last the first.
            let after = last.map_or(Bound::Unbounded, Bound::Excluded);
            let mut rest = self.connections.range((after, Bound::Unbounded));
            let next = rest.next().or_else(|| self.connections.first_key_value());
            let id = *next?.0;
            last = Some(id);
            let conn = &mut self.connections.get_mut(&id).expect("listed").conn;
            let stage = conn.stage();
            if let Some(packet) = conn.try_next_packet().transpose() {
                self.cursor = last;
                return Some((id, stage, packet.map(|(_, packet)| packet)));
            }
        }
        self.reap();
        None
    }

    fn reap(&mut self) {
        let closed: Vec<(ConnectionId, String)> = self
            .connections
            .iter()
            .filter_map(|(id, a)| a.conn.closed().map(|r| (*id, r.to_owned())))
            .collect();
        for (id, reason) in closed {
            self.connections.remove(&id);
            self.events.push(StreamEvent::Disconnected(id, reason));
        }
    }

    /// Connections opened and closed since the last call. Closed
    /// connections are reported after their last packet was received.
    pub fn take_events(&mut self) -> Vec<StreamEvent<L::Addr>> {
        std::mem::take(&mut self.events)
    }
}
