//! Client and server endpoints over any [`Transport`]: handshake,
//! connection stages, channels, compression, encryption, timeouts and stats.
//!
//! Every [`Client`] picks a random number and puts it in each packet, and so
//! does the server in its answers. That tells it from an earlier client at the
//! same address, and makes packets from others than the two hard to forge. A
//! client's first `CONNECT` is answered with a `COOKIE`, and only a `CONNECT`
//! that brings it back makes a connection.
use crate::link::{Channel, Link, LinkStats, MAX_PACKET, Seen};
use quasar_net::{Reader, Transport, Writer};
use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};
use std::hash::{BuildHasher, RandomState};
use std::io;

const MAGIC: u16 = 0x5251;
const CONNECT: u8 = 0;
const ACCEPT: u8 = 1;
const DENY: u8 = 2;
const DATA: u8 = 3;
const DISCONNECT: u8 = 4;
const COOKIE: u8 = 5;
/// A number that never comes again, then another packet, encrypted: its kind
/// and what follows the client's number in it.
const SEALED: u8 = 6;
/// A cookie is good for one to two times this long, ms.
const COOKIE_MS: u64 = 10_000;
/// An address may start one connection in this time. A program that crashed
/// and starts again asks until it may.
const AGAIN_MS: u64 = 1_000;
const COMPRESSED: u8 = 1;
/// Reserved reliable channel for stage changes.
const CONTROL: u8 = 0x3f;

/// Where a connection is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Stage {
    Login,
    Configuration,
    Play,
}

impl Stage {
    fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Login),
            1 => Some(Self::Configuration),
            2 => Some(Self::Play),
            _ => None,
        }
    }
}

/// A connection on a server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConnectionId(pub u32);

/// Compresses packets, each by itself. A packet that doesn't get shorter is
/// sent as it is.
pub trait Compression: Send + Sync {
    fn compress(&self, data: &[u8]) -> Vec<u8>;
    /// `None` if `data` is damaged, or if it would become longer than `most`
    /// bytes. A peer can send a few bytes that become gigabytes, so stop
    /// there.
    fn decompress(&self, data: &[u8], most: usize) -> Option<Vec<u8>>;
}

/// Most bytes that [`Encryption::seal`] may add to a packet.
pub const MAX_TAG: usize = 32;

/// One key of an authenticated cipher (AEAD), such as ChaCha20-Poly1305 or
/// AES-GCM. **Quasar has no cipher of its own**, nor a way to agree on a key:
/// both come from a library made for that. See
/// [`Server::seal_with`].
///
/// Use a key for one direction of one connection only. `number` is different
/// for each packet of a connection in one direction, so it can be the nonce;
/// with the same key elsewhere it would come again, which breaks the cipher.
pub trait Encryption: Send + Sync {
    /// Encrypts `packet` in place and adds the tag, [`MAX_TAG`] bytes at
    /// most.
    fn seal(&self, number: u64, packet: &mut Vec<u8>);
    /// Undoes [`seal`](Self::seal) and takes the tag off. `false` if the
    /// packet isn't what was sealed with this key and `number`; then it
    /// counts as lost.
    fn open(&self, number: u64, packet: &mut Vec<u8>) -> bool;
}

/// Endpoint settings.
#[derive(Clone, Debug, PartialEq)]
pub struct EndpointConfig {
    /// Both sides must agree.
    pub protocol: u32,
    /// Milliseconds without packets before a connection drops.
    pub timeout_ms: u64,
    /// Milliseconds between packets on an idle connection.
    pub keepalive_ms: u64,
    /// Milliseconds between connect attempts.
    pub retry_ms: u64,
    /// Most connections a server accepts.
    pub max_connections: usize,
    /// Most reliable bytes on their way to one peer at once (32 kB to 4 MB).
    /// A connection begins with 32 kB and finds what its line carries; this
    /// is where it stops.
    pub send_window: usize,
    /// Largest message in bytes. A larger one, sent or received, ends the
    /// connection, so no peer can fill the memory with one.
    pub max_message: usize,
    /// Most bytes of reliable messages that may wait for one peer. More of
    /// them ends the connection, so a peer that never takes them can't fill
    /// the memory. Watch [`Server::backlog`] to stay below.
    pub max_backlog: usize,
}

impl Default for EndpointConfig {
    fn default() -> Self {
        Self {
            protocol: 1,
            timeout_ms: 5000,
            keepalive_ms: 250,
            retry_ms: 200,
            max_connections: 256,
            send_window: 1 << 20,
            max_message: 16 << 20,
            max_backlog: 64 << 20,
        }
    }
}

/// Something that happened on an endpoint.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Connected(ConnectionId),
    /// The connection is gone; the reason is for logs.
    Disconnected(ConnectionId, String),
    /// The peer moved the connection to a new stage (client side) or the
    /// server did (server side, immediately).
    StageChanged(ConnectionId, Stage),
    Message {
        connection: ConnectionId,
        channel: Channel,
        /// The connection's stage when the message arrived.
        stage: Stage,
        /// All of it came encrypted ([`Server::open_with`]).
        encrypted: bool,
        payload: Vec<u8>,
    },
}

struct Connection<A> {
    addr: A,
    /// The client's random number.
    number: u64,
    /// When it began, on the clock of this side.
    since: u64,
    name: String,
    link: Link,
    stage: Stage,
    sealing: Option<Box<dyn Encryption>>,
    /// The number of the next packet to seal, whatever the key.
    next_sealed: u64,
    opening: Option<Box<dyn Encryption>>,
    opened: Seen,
}

impl<A> Connection<A> {
    fn new(addr: A, number: u64, since: u64, name: String, link: Link) -> Self {
        Self {
            addr,
            number,
            since,
            name,
            link,
            stage: Stage::Login,
            sealing: None,
            next_sealed: 1,
            opening: None,
            opened: Seen::after(0),
        }
    }

    fn seal_with(&mut self, key: Box<dyn Encryption>) {
        self.sealing = Some(key);
        // The number and the kind inside.
        self.link.leave_room(8 + 1 + MAX_TAG);
    }

    /// The datagram of that kind, sealed if this side seals.
    fn packet(&mut self, kind: u8, parts: [&[u8]; 2]) -> Vec<u8> {
        let Some(key) = &self.sealing else {
            let mut packet = about(kind, self.number);
            parts.iter().for_each(|p| packet.extend_from_slice(p));
            return packet;
        };
        let mut sealed = Vec::with_capacity(MAX_PACKET);
        sealed.push(kind);
        parts.iter().for_each(|p| sealed.extend_from_slice(p));
        key.seal(self.next_sealed, &mut sealed);
        let mut packet = about(SEALED, self.number);
        Writer(&mut packet).u64(self.next_sealed);
        self.next_sealed += 1;
        packet.extend_from_slice(&sealed);
        packet
    }

    /// Says goodbye, with the reason.
    fn bye(&mut self, reason: &str) -> Vec<u8> {
        self.packet(DISCONNECT, [&farewell(reason), &[]])
    }

    /// What `kind` and `rest` of a datagram for this connection say, and
    /// whether they came encrypted. `None` for one that isn't to be trusted.
    fn open<'a>(&mut self, kind: u8, rest: &'a [u8]) -> Option<(u8, Cow<'a, [u8]>, bool)> {
        let Some(key) = &self.opening else {
            return (kind != SEALED).then_some((kind, rest.into(), false));
        };
        let mut r = Reader(rest);
        let number = r
            .u64()
            .filter(|n| kind == SEALED && !self.opened.is_old(*n))?;
        let mut packet = r.rest().to_vec();
        if !key.open(number, &mut packet) || packet.is_empty() {
            return None;
        }
        self.opened.add(number);
        let kind = packet.remove(0);
        Some((kind, packet.into(), true))
    }
}

fn header(kind: u8) -> Vec<u8> {
    let mut v = Vec::with_capacity(1200);
    let mut w = Writer(&mut v);
    w.u16(MAGIC);
    w.u8(kind);
    v
}

/// A packet about the client with that number.
fn about(kind: u8, number: u64) -> Vec<u8> {
    let mut v = header(kind);
    Writer(&mut v).u64(number);
    v
}

/// What a `DISCONNECT` says.
fn farewell(reason: &str) -> Vec<u8> {
    let mut v = Vec::new();
    Writer(&mut v).str(reason.get(..200).unwrap_or(reason));
    v
}

/// Turns someone away. The reason comes first, where every version of this
/// protocol looks for it.
fn deny(number: u64, reason: &str) -> Vec<u8> {
    let mut deny = header(DENY);
    let mut w = Writer(&mut deny);
    w.str(reason);
    w.u64(number);
    deny
}

fn app_channel(channel: Channel) -> u8 {
    match channel {
        Channel::Reliable => 1,
        Channel::Unreliable => 2,
    }
}

fn from_app(channel: u8) -> Option<Channel> {
    match channel {
        1 => Some(Channel::Reliable),
        2 => Some(Channel::Unreliable),
        _ => None,
    }
}

/// Sends to one peer. A packet that can't be sent, because the network is down
/// or that peer is out of reach, is a lost packet: the timeout decides.
fn send<T: Transport>(transport: &mut T, to: &T::Addr, packet: &[u8]) {
    let _ = transport.send(to, packet);
}

fn send_data<T: Transport>(
    transport: &mut T,
    compression: Option<&dyn Compression>,
    conn: &mut Connection<T::Addr>,
    now: u64,
    keepalive: u64,
) {
    for body in conn.link.flush(now, keepalive) {
        let smaller = compression.map(|c| c.compress(&body));
        let packet = match smaller.filter(|s| s.len() < body.len()) {
            Some(smaller) => conn.packet(DATA, [&[COMPRESSED], &smaller]),
            None => conn.packet(DATA, [&[0], &body]),
        };
        send(transport, &conn.addr, &packet);
    }
}

/// Handles what a data packet says; returns events. Only a server moves a
/// connection to another stage, so what a client says of it doesn't count.
fn receive_data<A>(
    compression: Option<&dyn Compression>,
    id: ConnectionId,
    conn: &mut Connection<A>,
    now: u64,
    (packet, encrypted): (&[u8], bool),
    from_server: bool,
    events: &mut Vec<Event>,
) {
    let Some((flags, mut body)) = packet.split_first() else {
        return;
    };
    let whole;
    if flags & COMPRESSED != 0 {
        let decompressed = compression.and_then(|c| c.decompress(body, MAX_PACKET));
        let Some(decompressed) = decompressed.filter(|d| d.len() <= MAX_PACKET) else {
            return;
        };
        whole = decompressed;
        body = &whole;
    }
    let Some(messages) = conn.link.receive(now, body, encrypted) else {
        return;
    };
    for message in messages {
        if message.channel == CONTROL {
            let stage = message.payload.first().copied().and_then(Stage::from_u8);
            if let Some(stage) = stage.filter(|_| from_server) {
                conn.stage = stage;
                events.push(Event::StageChanged(id, stage));
            }
            continue;
        }
        if let Some(channel) = from_app(message.channel) {
            events.push(Event::Message {
                connection: id,
                channel,
                stage: conn.stage,
                encrypted: message.encrypted,
                payload: message.payload,
            });
        }
    }
}

/// A connection that ended.
struct Over<A> {
    addr: A,
    number: u64,
    since: u64,
    ended: u64,
}

/// The server side: accepts clients and talks to each.
pub struct Server<T: Transport> {
    transport: T,
    config: EndpointConfig,
    compression: Option<Box<dyn Compression>>,
    connections: BTreeMap<ConnectionId, Connection<T::Addr>>,
    next_id: u32,
    events: Vec<Event>,
    now: u64,
    /// Makes the cookies.
    secret: RandomState,
    /// The last connections that ended. A copy of their `CONNECT` may still
    /// be on its way.
    over: VecDeque<Over<T::Addr>>,
}

impl<T: Transport> Server<T> {
    pub fn new(transport: T, config: EndpointConfig) -> Self {
        Self {
            transport,
            config,
            compression: None,
            connections: BTreeMap::new(),
            next_id: 1,
            events: Vec::new(),
            now: 0,
            secret: RandomState::new(),
            over: VecDeque::new(),
        }
    }
    /// Changes [`EndpointConfig::max_connections`]. Those that are there stay.
    pub fn set_max_connections(&mut self, most: usize) {
        self.config.max_connections = most;
    }
    /// Compresses all that is sent from now on, and reads what came
    /// compressed. Give both sides the same one before they connect.
    pub fn set_compression(&mut self, c: impl Compression + 'static) {
        self.compression = Some(Box::new(c));
    }
    /// Encrypts all that is sent to `conn` from now on, also what is sent
    /// again. The other side has to have the key already: until its
    /// `open_with` it can't read any of it.
    ///
    /// The two sides agree on keys, one for each direction, with messages of
    /// the game:
    ///
    /// 1. The client sends its part of the key exchange.
    /// 2. The server calls `open_with` and sends its part, still readable.
    /// 3. The client calls `open_with` and `seal_with`, and sends that it is
    ///    ready.
    /// 4. The server gets that and calls `seal_with`.
    ///
    /// Neither sends anything else in between: a transport that
    /// [`is_reliable`](Transport::is_reliable) would lose it. From when it has called
    /// `open_with`, each side ends the connection at an [`Event::Message`]
    /// that isn't `encrypted`: it came before the call, and somebody on the
    /// line may have put it there.
    ///
    /// Whoever can change the packets on their way can still end the
    /// connection.
    pub fn seal_with(&mut self, conn: ConnectionId, key: impl Encryption + 'static) {
        if let Some(c) = self.connections.get_mut(&conn) {
            c.seal_with(Box::new(key));
        }
    }
    /// Takes from `conn` only packets that this key opens from now on. A
    /// packet that isn't encrypted, was altered or came before counts as
    /// lost.
    pub fn open_with(&mut self, conn: ConnectionId, key: impl Encryption + 'static) {
        if let Some(c) = self.connections.get_mut(&conn) {
            c.opening = Some(Box::new(key));
        }
    }
    pub fn transport(&self) -> &T {
        &self.transport
    }
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }
    pub fn connections(&self) -> Vec<ConnectionId> {
        self.connections.keys().copied().collect()
    }
    pub fn name(&self, conn: ConnectionId) -> Option<&str> {
        self.connections.get(&conn).map(|c| c.name.as_str())
    }
    /// Where its packets come from.
    pub fn address(&self, conn: ConnectionId) -> Option<&T::Addr> {
        self.connections.get(&conn).map(|c| &c.addr)
    }
    /// The connection from an address.
    pub fn connection_at(&self, address: &T::Addr) -> Option<ConnectionId> {
        let mut all = self.connections.iter();
        all.find(|(_, c)| c.addr == *address).map(|(id, _)| *id)
    }
    pub fn stage(&self, conn: ConnectionId) -> Option<Stage> {
        self.connections.get(&conn).map(|c| c.stage)
    }
    pub fn stats(&self, conn: ConnectionId) -> Option<LinkStats> {
        self.connections.get(&conn).map(|c| c.link.stats)
    }

    /// Moves `conn` to `stage`; the client sees it in order with messages.
    pub fn set_stage(&mut self, conn: ConnectionId, stage: Stage) {
        if let Some(c) = self.connections.get_mut(&conn) {
            c.stage = stage;
            c.link.queue(Channel::Reliable, CONTROL, &[stage as u8]);
            self.events.push(Event::StageChanged(conn, stage));
        }
    }

    pub fn send(&mut self, conn: ConnectionId, channel: Channel, payload: &[u8]) {
        if let Some(c) = self.connections.get_mut(&conn) {
            c.link.queue(channel, app_channel(channel), payload);
        }
    }

    pub fn broadcast(&mut self, channel: Channel, payload: &[u8]) {
        for c in self.connections.values_mut() {
            c.link.queue(channel, app_channel(channel), payload);
        }
    }

    /// How many fragments ([`FRAGMENT`](crate::FRAGMENT) bytes at most) of
    /// `conn`'s reliable channel wait to be sent or acknowledged. A game with
    /// much to send, such as a world, waits with more while this is high.
    pub fn backlog(&self, conn: ConnectionId) -> usize {
        self.connections
            .get(&conn)
            .map_or(0, |c| c.link.stats.unacked)
    }

    pub fn disconnect(&mut self, conn: ConnectionId, reason: &str) {
        if let Some(mut c) = self.connections.remove(&conn) {
            let bye = c.bye(reason);
            send(&mut self.transport, &c.addr, &bye);
            self.ended(conn, c, reason.to_owned());
        }
    }

    fn ended(&mut self, id: ConnectionId, conn: Connection<T::Addr>, why: String) {
        self.over.push_back(Over {
            addr: conn.addr,
            number: conn.number,
            since: conn.since,
            ended: self.now,
        });
        self.events.push(Event::Disconnected(id, why));
    }

    /// Proof that whoever asks to connect gets what is sent to `addr`, so
    /// that nobody takes places, ends connections or has data sent to others
    /// by writing a false address on a packet. The server keeps nothing for
    /// it. It says nothing about who that is, and doesn't stop somebody who
    /// can read the packets on their way, or who has many addresses.
    ///
    /// `RandomState` is a keyed hash (SipHash) whose key nobody else knows.
    fn cookie(&self, addr: &T::Addr, number: u64, time: u64) -> u64 {
        self.secret.hash_one((addr, number, time / COOKIE_MS))
    }

    /// Someone wants in, or didn't hear that they are.
    fn connect(&mut self, from: T::Addr, existing: Option<ConnectionId>, r: &mut Reader<'_>) {
        let protocol = r.u32();
        let number = r.u64().unwrap_or_default();
        if protocol != Some(self.config.protocol) {
            let deny = deny(number, "protocol mismatch");
            return send(&mut self.transport, &from, &deny);
        }
        let (Some(cookie), Some(name)) = (r.u64(), r.str()) else {
            return;
        };
        let is_same = |id: &ConnectionId| self.connections[id].number == number;
        let id = if let Some(id) = existing.filter(is_same) {
            id
        } else {
            let times = [self.now, self.now.saturating_sub(COOKIE_MS)];
            if !times
                .iter()
                .any(|t| self.cookie(&from, number, *t) == cookie)
            {
                let mut answer = about(COOKIE, number);
                Writer(&mut answer).u64(self.cookie(&from, number, self.now));
                return send(&mut self.transport, &from, &answer);
            }
            if self.over.iter().any(|o| o.number == number) {
                let mut bye = about(DISCONNECT, number);
                bye.extend(farewell("the connection is over"));
                return send(&mut self.transport, &from, &bye);
            }
            // Beginnings and ends are news to everyone else, so nobody gets
            // to make many of them.
            let last = existing.map(|id| self.connections[&id].since);
            let before = self.over.iter().filter(|o| o.addr == from);
            let last = last.max(before.map(|o| o.since).max());
            if last.is_some_and(|at| self.now < at + AGAIN_MS) {
                return;
            }
            // That program is gone: only one can be at an address.
            if let Some(old) = existing {
                self.disconnect(old, "connected anew");
            }
            if self.connections.len() >= self.config.max_connections {
                let deny = deny(number, "server full");
                return send(&mut self.transport, &from, &deny);
            }
            let id = ConnectionId(self.next_id);
            self.next_id += 1;
            let link = Link::new(self.now, !self.transport.is_reliable(), &self.config);
            let conn = Connection::new(from.clone(), number, self.now, name, link);
            self.connections.insert(id, conn);
            self.events.push(Event::Connected(id));
            id
        };
        let mut accept = about(ACCEPT, number);
        Writer(&mut accept).u32(id.0);
        send(&mut self.transport, &from, &accept);
    }

    /// Receives, times out, resends and sends. `now` is milliseconds on any
    /// clock that only moves forward. The error is one of receiving: a peer
    /// that nothing can be sent to times out.
    pub fn update(&mut self, now: u64) -> io::Result<()> {
        self.now = now;
        let is_old = |at: u64| now > at + 2 * COOKIE_MS;
        while self.over.pop_front_if(|o| is_old(o.ended)).is_some() {}
        while let Some((from, bytes)) = self.transport.recv()? {
            let mut r = Reader(&bytes);
            if r.u16() != Some(MAGIC) {
                continue;
            }
            let kind = r.u8();
            let existing = self.connection_at(&from);
            if kind == Some(CONNECT) {
                self.connect(from, existing, &mut r);
                continue;
            }
            let Some(id) = existing else { continue };
            let conn = self.connections.get_mut(&id).expect("known");
            if r.u64() != Some(conn.number) {
                continue;
            }
            let Some((kind, rest, encrypted)) = conn.open(kind.unwrap_or(u8::MAX), r.rest()) else {
                continue;
            };
            match kind {
                DATA => {
                    let events = &mut self.events;
                    let compression = self.compression.as_deref();
                    let packet = (&*rest, encrypted);
                    receive_data(compression, id, conn, now, packet, false, events);
                }
                DISCONNECT => {
                    let why = Reader(&rest).str().filter(|why| !why.is_empty());
                    let conn = self.connections.remove(&id).expect("known");
                    self.ended(id, conn, why.unwrap_or_else(|| "client left".into()));
                }
                _ => {}
            }
        }
        let timeout = self.config.timeout_ms;
        let ended = |(id, c): (&ConnectionId, &Connection<T::Addr>)| {
            Some((*id, c.link.ended(now, timeout)?))
        };
        let ended: Vec<_> = self.connections.iter().filter_map(ended).collect();
        for (id, why) in ended {
            self.disconnect(id, why);
        }
        let keepalive = self.config.keepalive_ms;
        let compression = self.compression.as_deref();
        for conn in self.connections.values_mut() {
            send_data(&mut self.transport, compression, conn, now, keepalive);
        }
        Ok(())
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
}

/// Where a client is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ClientState {
    Connecting,
    Connected(ConnectionId),
    Denied(String),
    Disconnected(String),
}

/// The client side: one connection to a server.
pub struct Client<T: Transport> {
    transport: T,
    config: EndpointConfig,
    compression: Option<Box<dyn Compression>>,
    server: T::Addr,
    name: String,
    /// Tells this client from any other, before it and at the same time.
    number: u64,
    /// What the server wants to have back with the next `CONNECT`.
    cookie: u64,
    state: ClientState,
    conn: Option<Connection<T::Addr>>,
    last_attempt: Option<u64>,
    started: Option<u64>,
    events: Vec<Event>,
}

impl<T: Transport> Client<T> {
    pub fn new(transport: T, server: T::Addr, name: &str, config: EndpointConfig) -> Self {
        Self {
            transport,
            config,
            compression: None,
            server,
            name: name.to_owned(),
            // Every `RandomState` has another random key.
            number: RandomState::new().hash_one(()),
            cookie: 0,
            state: ClientState::Connecting,
            conn: None,
            last_attempt: None,
            started: None,
            events: Vec::new(),
        }
    }
    /// As [`Server::set_compression`].
    pub fn set_compression(&mut self, c: impl Compression + 'static) {
        self.compression = Some(Box::new(c));
    }
    /// As [`Server::seal_with`]. Does nothing without a connection.
    pub fn seal_with(&mut self, key: impl Encryption + 'static) {
        if let Some(c) = &mut self.conn {
            c.seal_with(Box::new(key));
        }
    }
    /// As [`Server::open_with`]. Does nothing without a connection.
    pub fn open_with(&mut self, key: impl Encryption + 'static) {
        if let Some(c) = &mut self.conn {
            c.opening = Some(Box::new(key));
        }
    }
    pub fn state(&self) -> &ClientState {
        &self.state
    }
    pub fn is_connected(&self) -> bool {
        matches!(self.state, ClientState::Connected(_))
    }
    pub fn stage(&self) -> Option<Stage> {
        self.conn.as_ref().map(|c| c.stage)
    }
    pub fn stats(&self) -> Option<LinkStats> {
        self.conn.as_ref().map(|c| c.link.stats)
    }
    pub fn transport(&self) -> &T {
        &self.transport
    }
    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.transport
    }
    pub fn send(&mut self, channel: Channel, payload: &[u8]) {
        if let Some(c) = &mut self.conn {
            c.link.queue(channel, app_channel(channel), payload);
        }
    }
    pub fn disconnect(&mut self) {
        if let Some(mut conn) = self.conn.take() {
            send(&mut self.transport, &self.server, &conn.bye(""));
            self.state = ClientState::Disconnected("left".into());
        }
    }

    /// As [`Server::update`].
    pub fn update(&mut self, now: u64) -> io::Result<()> {
        let started = *self.started.get_or_insert(now);
        while let Some((from, bytes)) = self.transport.recv()? {
            if from == self.server {
                self.receive(now, &bytes);
            }
        }
        match self.state {
            ClientState::Connecting => {
                let last = self.last_attempt;
                if now > started + self.config.timeout_ms {
                    self.end("connect timed out".into());
                } else if last.is_none_or(|at| now >= at + self.config.retry_ms) {
                    let mut connect = header(CONNECT);
                    let mut w = Writer(&mut connect);
                    w.u32(self.config.protocol);
                    w.u64(self.number);
                    w.u64(self.cookie);
                    w.str(&self.name);
                    send(&mut self.transport, &self.server, &connect);
                    self.last_attempt = Some(now);
                }
            }
            ClientState::Connected(_) => {
                let conn = self.conn.as_mut().expect("connected");
                if let Some(why) = conn.link.ended(now, self.config.timeout_ms) {
                    send(&mut self.transport, &self.server, &conn.bye(why));
                    self.end(why.into());
                } else {
                    let keepalive = self.config.keepalive_ms;
                    let compression = self.compression.as_deref();
                    send_data(&mut self.transport, compression, conn, now, keepalive);
                }
            }
            ClientState::Denied(_) | ClientState::Disconnected(_) => {}
        }
        Ok(())
    }

    fn receive(&mut self, now: u64, bytes: &[u8]) {
        let mut r = Reader(bytes);
        if r.u16() != Some(MAGIC) {
            return;
        }
        let kind = r.u8();
        let is_connecting = self.state == ClientState::Connecting;
        if kind == Some(DENY) {
            let why = r.str().unwrap_or_default();
            if is_connecting && r.u64() == Some(self.number) {
                self.end(why.clone());
                self.state = ClientState::Denied(why);
            }
            return;
        }
        if r.u64() != Some(self.number) {
            return;
        }
        let (kind, rest) = (kind.unwrap_or(u8::MAX), r.rest());
        let packet = match &mut self.conn {
            Some(conn) => conn.open(kind, rest),
            None => Some((kind, rest.into(), false)),
        };
        let Some((kind, rest, encrypted)) = packet else {
            return;
        };
        let mut r = Reader(&rest);
        match kind {
            COOKIE if is_connecting => {
                if let Some(cookie) = r.u64().filter(|c| *c != self.cookie) {
                    self.cookie = cookie;
                    // Answered at once.
                    self.last_attempt = None;
                }
            }
            ACCEPT if is_connecting => {
                let Some(id) = r.u32().map(ConnectionId) else {
                    return;
                };
                let link = Link::new(now, !self.transport.is_reliable(), &self.config);
                let (addr, name) = (self.server.clone(), self.name.clone());
                self.conn = Some(Connection::new(addr, self.number, now, name, link));
                self.state = ClientState::Connected(id);
                self.events.push(Event::Connected(id));
            }
            DATA => {
                if let (Some(conn), ClientState::Connected(id)) = (&mut self.conn, &self.state) {
                    let events = &mut self.events;
                    let compression = self.compression.as_deref();
                    let packet = (&*rest, encrypted);
                    receive_data(compression, *id, conn, now, packet, true, events);
                }
            }
            DISCONNECT if is_connecting || self.conn.is_some() => {
                let why = r.str().filter(|why| !why.is_empty());
                self.end(why.unwrap_or_else(|| "server closed".into()));
            }
            _ => {}
        }
    }

    /// The connection is over, or never came about.
    fn end(&mut self, why: String) {
        let id = match self.state {
            ClientState::Connected(id) => id,
            _ => ConnectionId(0),
        };
        self.conn = None;
        self.state = ClientState::Disconnected(why.clone());
        self.events.push(Event::Disconnected(id, why));
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
}
