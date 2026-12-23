//! Listening for stream connections and serving all of them.
use super::{ByteStream, Framing, PacketLink, StreamConfig, StreamConnection, StreamError};
use crate::endpoint::ConnectionId;
use crate::wait::{GroupWoken, WaitGroup, WaitListener, WaitStream, Waiter, Waker, Woken};
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Debug;
use std::io;
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::ops::Bound;
use std::time::{Duration, Instant};

/// Accepts byte streams without blocking.
pub trait StreamListener {
    type Stream: ByteStream;
    type Addr: Clone + Debug;
    /// The next waiting connection (made non-blocking), or `None`.
    fn accept(&mut self) -> io::Result<Option<(Self::Stream, Self::Addr)>>;
    /// Tells the other end that nothing more comes, while it can still
    /// read what is on its way. Returns whether that worked: the server
    /// then waits for the other end to close too before it drops the
    /// stream, as dropping a socket too early can lose the last packets.
    /// A stream that has nothing to lose returns `false`.
    fn finish(stream: &mut Self::Stream) -> bool {
        let _ = stream;
        false
    }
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
    fn finish(stream: &mut TcpStream) -> bool {
        stream.shutdown(Shutdown::Write).is_ok()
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

/// What a server serves.
// Most are streams, so boxing them would save nothing.
#[allow(clippy::large_enum_variant)]
enum Peer<S: ByteStream, St> {
    Stream(StreamConnection<S, St>),
    Link(PacketLink<St>),
}

impl<S: ByteStream, St: Copy> Peer<S, St> {
    fn stage(&self) -> St {
        match self {
            Self::Stream(conn) => conn.stage(),
            Self::Link(link) => link.stage(),
        }
    }

    fn try_next_packet(&mut self) -> Result<Option<(St, Vec<u8>)>, StreamError> {
        match self {
            Self::Stream(conn) => conn.try_next_packet(),
            Self::Link(link) => link.try_next_packet(),
        }
    }

    /// Why it is over, once it closed and nothing more comes from it.
    fn over(&self) -> Option<String> {
        match self {
            Self::Stream(conn) => conn.closed().map(str::to_owned),
            Self::Link(link) => link.closed().filter(|_| link.incoming() == 0),
        }
    }
}

struct Accepted<S: ByteStream, St, A> {
    peer: Peer<S, St>,
    addr: A,
}

/// A connection the game is done with, whose last packets still go out.
struct Closing<S: ByteStream, St> {
    key: usize,
    conn: StreamConnection<S, St>,
    until: u64,
    /// The other end was told that nothing more comes.
    finished: bool,
}

/// The listener's key in the wait. Those of the connections are their ids,
/// which start at 1.
const LISTENER: usize = 0;

/// Accepts connections on a [`StreamListener`] and frames each with the
/// game's [`Framing`], starting in the game's first stage. Players in the
/// same process join through [`add_link`](Self::add_link).
pub struct StreamServer<L: StreamListener, St> {
    listener: L,
    listener_waiter: Option<Waiter>,
    /// The last accept failed. The listener would end every wait then.
    accept_failed: bool,
    config: StreamConfig,
    framing: Box<dyn Fn() -> Box<dyn Framing> + Send>,
    initial: St,
    connections: BTreeMap<ConnectionId, Accepted<L::Stream, St, L::Addr>>,
    /// Oldest first.
    closing: VecDeque<Closing<L::Stream, St>>,
    next_id: u32,
    cursor: Option<ConnectionId>,
    events: Vec<StreamEvent<L::Addr>>,
    now: u64,
    /// Made by the first [`wait`](Self::wait) or [`waker`](Self::waker).
    group: Option<WaitGroup>,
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
            listener_waiter: None,
            accept_failed: false,
            config,
            framing: Box::new(move || Box::new(framing())),
            initial,
            connections: BTreeMap::new(),
            closing: VecDeque::new(),
            next_id: 1,
            cursor: None,
            events: Vec::new(),
            now: 0,
            group: None,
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

    /// Serves a player in the same process: `link` is one end of a
    /// [`packet_link_pair`](super::packet_link_pair), the player has the
    /// other. Everything here works on it as on a connection that was
    /// accepted, and [`take_events`](Self::take_events) reports it with
    /// `addr`. It always gets in, but counts towards
    /// [`StreamConfig::max_connections`].
    ///
    /// [`update`](Self::update) gives this end the server's clock. If the
    /// player's end has another one, let it
    /// [use real time](PacketLink::use_real_time).
    pub fn add_link(&mut self, mut link: PacketLink<St>, addr: L::Addr) -> ConnectionId {
        link.update(self.now);
        self.add(Peer::Link(link), addr)
    }

    fn add(&mut self, peer: Peer<L::Stream, St>, addr: L::Addr) -> ConnectionId {
        let id = ConnectionId(self.next_id);
        self.next_id += 1;
        let accepted = Accepted {
            peer,
            addr: addr.clone(),
        };
        self.connections.insert(id, accepted);
        self.events.push(StreamEvent::Connected(id, addr));
        id
    }

    /// An accepted connection, for its stage, ciphers, transform and stats.
    /// `None` for a [link](Self::link).
    pub fn connection(&self, id: ConnectionId) -> Option<&StreamConnection<L::Stream, St>> {
        match &self.connections.get(&id)?.peer {
            Peer::Stream(conn) => Some(conn),
            Peer::Link(_) => None,
        }
    }

    /// An accepted connection, to change its stage, ciphers or transform.
    /// `None` for a [link](Self::link_mut).
    pub fn connection_mut(
        &mut self,
        id: ConnectionId,
    ) -> Option<&mut StreamConnection<L::Stream, St>> {
        match &mut self.connections.get_mut(&id)?.peer {
            Peer::Stream(conn) => Some(conn),
            Peer::Link(_) => None,
        }
    }

    /// A link the game [added](Self::add_link).
    pub fn link(&self, id: ConnectionId) -> Option<&PacketLink<St>> {
        match &self.connections.get(&id)?.peer {
            Peer::Stream(_) => None,
            Peer::Link(link) => Some(link),
        }
    }

    /// A link the game [added](Self::add_link), to change its latency.
    pub fn link_mut(&mut self, id: ConnectionId) -> Option<&mut PacketLink<St>> {
        match &mut self.connections.get_mut(&id)?.peer {
            Peer::Stream(_) => None,
            Peer::Link(link) => Some(link),
        }
    }

    fn peer_mut(&mut self, id: ConnectionId) -> Option<&mut Peer<L::Stream, St>> {
        self.connections.get_mut(&id).map(|a| &mut a.peer)
    }

    /// The stage of a connection.
    pub fn stage(&self, id: ConnectionId) -> Option<St> {
        self.connections.get(&id).map(|a| a.peer.stage())
    }

    /// The peer address of a connection.
    pub fn addr(&self, id: ConnectionId) -> Option<&L::Addr> {
        self.connections.get(&id).map(|a| &a.addr)
    }

    /// Moves a connection to `stage` (packets decoded from now on carry it).
    pub fn set_stage(&mut self, id: ConnectionId, stage: St) {
        match self.peer_mut(id) {
            Some(Peer::Stream(conn)) => conn.set_stage(stage),
            Some(Peer::Link(link)) => link.set_stage(stage),
            None => {}
        }
    }

    /// Queues a packet on a connection and returns its sequence number
    /// ([`StreamConnection::written`]). An error (a packet the framing
    /// can't carry) leaves the connection open.
    pub fn send(&mut self, id: ConnectionId, packet: &[u8]) -> io::Result<u64> {
        match self.peer_mut(id) {
            Some(Peer::Stream(conn)) => conn.send(packet),
            Some(Peer::Link(link)) => link.send(packet),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// Queues a packet on a connection behind its flush barrier
    /// ([`StreamConnection::send_buffered`]).
    pub fn send_buffered(&mut self, id: ConnectionId, packet: &[u8]) -> io::Result<u64> {
        match self.peer_mut(id) {
            Some(Peer::Stream(conn)) => conn.send_buffered(packet),
            Some(Peer::Link(link)) => link.send_buffered(packet),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// Makes everything queued on a connection writable
    /// ([`StreamConnection::mark_flush`]).
    pub fn mark_flush(&mut self, id: ConnectionId) {
        match self.peer_mut(id) {
            Some(Peer::Stream(conn)) => conn.mark_flush(),
            Some(Peer::Link(link)) => link.mark_flush(),
            None => {}
        }
    }

    /// Ends a connection. For the game it is gone at once, but the other
    /// end still gets what was queued up to its flush barrier: the server
    /// keeps writing in the background ([`closing`](Self::closing)) until
    /// it has everything, it closes, or
    /// [`StreamConfig::close_timeout_ms`] passed.
    pub fn disconnect(&mut self, id: ConnectionId, reason: &str) {
        let Some(accepted) = self.connections.remove(&id) else {
            return;
        };
        self.events
            .push(StreamEvent::Disconnected(id, reason.to_owned()));
        match accepted.peer {
            // What is on its way still arrives.
            Peer::Link(mut link) => link.close(reason),
            Peer::Stream(conn) => {
                let mut closing = Closing {
                    key: id.0 as usize,
                    conn,
                    until: self.now.saturating_add(self.config.close_timeout_ms),
                    finished: false,
                };
                if Self::keep_closing(&mut closing, self.now) {
                    // Not more of them than of the others.
                    if self.closing.len() >= self.config.max_connections {
                        self.closing.pop_front();
                    }
                    self.closing.push_back(closing);
                }
            }
        }
    }

    /// Connections that were [disconnected](Self::disconnect) and don't have
    /// everything yet. Before the program ends, call
    /// [`update`](Self::update) until there are none.
    pub fn closing(&self) -> usize {
        self.closing.len()
    }

    /// Goes on with a connection that is closing. Returns whether there is
    /// more to do.
    fn keep_closing(closing: &mut Closing<L::Stream, St>, now: u64) -> bool {
        let conn = &mut closing.conn;
        let written = conn.flush(now);
        conn.discard_input(now);
        if written && conn.is_open() && !closing.finished {
            closing.finished = L::finish(&mut conn.stream);
            if !closing.finished {
                return false;
            }
        }
        conn.is_open() && now < closing.until
    }

    /// Accepts, writes, reads and times out connections. `now` is
    /// milliseconds on any clock that only moves forward. The error is one of
    /// accepting (too many open files, say): the connections that are there
    /// went on, and the next update tries again.
    pub fn update(&mut self, now: u64) -> io::Result<()> {
        self.now = now;
        let accepted = self.accept();
        self.accept_failed = accepted.is_err();
        for accepted in self.connections.values_mut() {
            match &mut accepted.peer {
                Peer::Stream(conn) => conn.update(now, &self.config),
                Peer::Link(link) => link.update(now),
            }
        }
        self.closing.retain_mut(|c| Self::keep_closing(c, now));
        accepted
    }

    fn accept(&mut self) -> io::Result<()> {
        while let Some((stream, addr)) = self.listener.accept()? {
            if self.connections.len() >= self.config.max_connections {
                drop(stream);
                continue;
            }
            let conn = StreamConnection::with_boxed(
                stream,
                (self.framing)(),
                self.initial,
                Some(self.now),
            );
            self.add(Peer::Stream(conn), addr);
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
                Err(error) => {
                    // A link never fails to decode.
                    if let Some(conn) = self.connection_mut(id) {
                        conn.refuse(&error);
                    }
                }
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
            let peer = self.peer_mut(id).expect("listed");
            let stage = peer.stage();
            if let Some(packet) = peer.try_next_packet().transpose() {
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
            .filter_map(|(id, a)| Some((*id, a.peer.over()?)))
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

impl<L, St> StreamServer<L, St>
where
    L: WaitListener,
    L::Stream: WaitStream,
    St: Copy,
{
    fn group(&mut self) -> io::Result<&mut WaitGroup> {
        if self.group.is_none() {
            self.group = Some(WaitGroup::new()?);
        }
        Ok(self.group.as_mut().expect("just made"))
    }

    /// Ends this server's [`wait`](Self::wait) from any thread.
    pub fn waker(&mut self) -> io::Result<Waker> {
        Ok(self.group()?.waker())
    }

    /// Sleeps until somebody connects, any connection has something to read
    /// or takes the rest of a blocked write, a [`waker`](Self::waker) is
    /// used or `timeout` passes (`None`: never). However many connections
    /// there are, it is one sleep, and quiet ones cost next to nothing.
    ///
    /// It does no work itself: call [`update`](Self::update), take every
    /// packet with [`receive`](Self::receive), then wait again. Idle
    /// timeouts and `close_timeout_ms` are looked at by the update and end
    /// no wait, so don't wait without a `timeout` if you rely on them. After
    /// an update that couldn't accept, new connections end no wait until the
    /// next update.
    pub fn wait(&mut self, timeout: Option<Duration>) -> io::Result<Woken> {
        self.group()?;
        let started = Instant::now();
        // A timeout past the end of the clock is none.
        let deadline = timeout.and_then(|timeout| started.checked_add(timeout));
        loop {
            let Some(news) = self.join_all(started)? else {
                return Ok(Woken::Ready);
            };
            let now = Instant::now();
            let news = news.map(|news| news.saturating_sub(now - started));
            if news.is_some_and(|news| news.is_zero()) {
                return Ok(Woken::Ready);
            }
            let left = deadline.map(|d| d.saturating_duration_since(now));
            let sleep = [left, news].into_iter().flatten().min();
            match self.group()?.sleep(sleep)? {
                GroupWoken::Sockets if self.reported() => return Ok(Woken::Ready),
                GroupWoken::Waker => return Ok(Woken::Waker),
                GroupWoken::Timeout if left.is_some_and(|left| left.is_zero()) => {
                    return Ok(Woken::Timeout);
                }
                // Look again who has something.
                _ => {}
            }
        }
    }

    /// Tells the group what to wait for. Returns how long after `started`
    /// the next packet of a link arrives, or `None` if there is something to
    /// do already.
    fn join_all(&mut self, started: Instant) -> io::Result<Option<Option<Duration>>> {
        let group = self.group.as_ref().expect("made by the wait");
        let listener = match &mut self.listener_waiter {
            Some(waiter) => waiter,
            None => self.listener_waiter.insert(self.listener.waiter()?),
        };
        listener.join(group, LISTENER, !self.accept_failed, false)?;
        let mut ready = listener.take_news();
        let mut news: Option<Duration> = None;
        for (id, accepted) in &mut self.connections {
            let key = id.0 as usize;
            match &mut accepted.peer {
                Peer::Stream(conn) => ready |= conn.join(group, key, &self.config)?,
                Peer::Link(link) => {
                    link.join(group, key)?;
                    news = [news, link.next_news(started)].into_iter().flatten().min();
                }
            }
        }
        for closing in &mut self.closing {
            ready |= closing.conn.join(group, closing.key, &self.config)?;
        }
        Ok((!ready).then_some(news))
    }

    /// Takes note of the sockets the group reported. Returns whether one of
    /// them has something to do.
    fn reported(&mut self) -> bool {
        let mut any = false;
        let group = self.group.as_ref().expect("made by the wait");
        for (key, readable, writable) in group.reports() {
            let accepted = u32::try_from(key).ok().map(ConnectionId);
            let accepted = accepted.and_then(|id| self.connections.get_mut(&id));
            let waiter = match accepted.map(|a| &mut a.peer) {
                Some(Peer::Stream(conn)) => conn.waiter.as_mut(),
                Some(Peer::Link(_)) => None,
                None if key == LISTENER => self.listener_waiter.as_mut(),
                None => {
                    let closing = self.closing.iter_mut().find(|c| c.key == key);
                    closing.and_then(|c| c.conn.waiter.as_mut())
                }
            };
            any |= waiter.is_some_and(|waiter| waiter.reported(readable, writable));
        }
        any
    }
}
