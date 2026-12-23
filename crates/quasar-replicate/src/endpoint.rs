//! Client and server endpoints over any [`Transport`]: handshake,
//! connection stages, channels, hooks, timeouts and stats.
//!
//! Every [`Client`] picks a random number and puts it in each packet, and so
//! does the server in its answers. That tells it from an earlier client at the
//! same address, and makes packets from others than the two hard to forge. A
//! client's first `CONNECT` is answered with a `COOKIE`, and only a `CONNECT`
//! that brings it back makes a connection.
use crate::link::{Channel, Link, LinkStats};
use quasar_net::{Reader, Transport, Writer};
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
/// A cookie is good for one to two times this long, ms.
const COOKIE_MS: u64 = 10_000;
const COMPRESSED: u8 = 1;
const ENCRYPTED: u8 = 2;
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

/// Compresses packet bodies (for example zlib over a size threshold).
pub trait Compression: Send + Sync {
    fn compress(&self, data: &[u8]) -> Vec<u8>;
    fn decompress(&self, data: &[u8]) -> Option<Vec<u8>>;
}

/// Encrypts packet bodies in place (for example AES/CFB8 after login).
pub trait Encryption: Send + Sync {
    fn encrypt(&self, data: &mut [u8]);
    fn decrypt(&self, data: &mut [u8]);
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
        payload: Vec<u8>,
    },
}

struct Connection<A> {
    addr: A,
    /// The client's random number.
    number: u64,
    name: String,
    link: Link,
    stage: Stage,
    compress: bool,
    encrypt: bool,
}

/// Hooks shared by both endpoint kinds.
#[derive(Default)]
struct Hooks {
    compression: Option<Box<dyn Compression>>,
    encryption: Option<Box<dyn Encryption>>,
}

impl Hooks {
    fn seal(&self, compress: bool, encrypt: bool, body: &mut Vec<u8>) -> u8 {
        let mut flags = 0;
        if compress && let Some(c) = &self.compression {
            *body = c.compress(body);
            flags |= COMPRESSED;
        }
        if encrypt && let Some(e) = &self.encryption {
            e.encrypt(body);
            flags |= ENCRYPTED;
        }
        flags
    }
    fn open(&self, flags: u8, body: &[u8]) -> Option<Vec<u8>> {
        let mut body = body.to_vec();
        if flags & ENCRYPTED != 0 {
            self.encryption.as_ref()?.decrypt(&mut body);
        }
        if flags & COMPRESSED != 0 {
            body = self.compression.as_ref()?.decompress(&body)?;
        }
        Some(body)
    }
}

impl<A> Connection<A> {
    fn new(addr: A, number: u64, name: String, link: Link) -> Self {
        Self {
            addr,
            number,
            name,
            link,
            stage: Stage::Login,
            compress: false,
            encrypt: false,
        }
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

/// Says goodbye, with the reason.
fn bye(number: u64, reason: &str) -> Vec<u8> {
    let mut bye = about(DISCONNECT, number);
    Writer(&mut bye).str(reason.get(..200).unwrap_or(reason));
    bye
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
    hooks: &Hooks,
    conn: &mut Connection<T::Addr>,
    now: u64,
    keepalive: u64,
) {
    for mut body in conn.link.flush(now, keepalive) {
        let flags = hooks.seal(conn.compress, conn.encrypt, &mut body);
        let mut packet = about(DATA, conn.number);
        packet.push(flags);
        packet.extend_from_slice(&body);
        send(transport, &conn.addr, &packet);
    }
}

/// Handles a data packet; returns events. Only a server moves a connection to
/// another stage, so what a client says of it doesn't count.
fn receive_data<A>(
    hooks: &Hooks,
    id: ConnectionId,
    conn: &mut Connection<A>,
    now: u64,
    r: &mut Reader<'_>,
    from_server: bool,
    events: &mut Vec<Event>,
) {
    let Some(flags) = r.u8() else { return };
    let Some(body) = hooks.open(flags, r.rest()) else {
        return;
    };
    let Some(messages) = conn.link.receive(now, &body) else {
        return;
    };
    for (channel, payload) in messages {
        if channel == CONTROL {
            let stage = payload.first().copied().and_then(Stage::from_u8);
            if let Some(stage) = stage.filter(|_| from_server) {
                conn.stage = stage;
                events.push(Event::StageChanged(id, stage));
            }
            continue;
        }
        if let Some(channel) = from_app(channel) {
            events.push(Event::Message {
                connection: id,
                channel,
                stage: conn.stage,
                payload,
            });
        }
    }
}

/// The server side: accepts clients and talks to each.
pub struct Server<T: Transport> {
    transport: T,
    config: EndpointConfig,
    hooks: Hooks,
    connections: BTreeMap<ConnectionId, Connection<T::Addr>>,
    next_id: u32,
    events: Vec<Event>,
    now: u64,
    /// Makes the cookies.
    secret: RandomState,
    /// When connections ended, and their numbers. A copy of their `CONNECT`
    /// may still be on its way.
    over: VecDeque<(u64, u64)>,
}

impl<T: Transport> Server<T> {
    pub fn new(transport: T, config: EndpointConfig) -> Self {
        Self {
            transport,
            config,
            hooks: Hooks::default(),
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
    pub fn set_compression(&mut self, c: impl Compression + 'static) {
        self.hooks.compression = Some(Box::new(c));
    }
    pub fn set_encryption(&mut self, e: impl Encryption + 'static) {
        self.hooks.encryption = Some(Box::new(e));
    }
    /// Compresses and/or encrypts what this server sends on `conn` from now
    /// on (the client opens whatever it receives).
    pub fn enable_hooks(&mut self, conn: ConnectionId, compress: bool, encrypt: bool) {
        if let Some(c) = self.connections.get_mut(&conn) {
            c.compress = compress;
            c.encrypt = encrypt;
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
        if let Some(c) = self.connections.remove(&conn) {
            send(&mut self.transport, &c.addr, &bye(c.number, reason));
            self.ended(conn, c.number, reason.to_owned());
        }
    }

    fn ended(&mut self, conn: ConnectionId, number: u64, why: String) {
        self.over.push_back((self.now, number));
        self.events.push(Event::Disconnected(conn, why));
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
            if self.over.iter().any(|(_, n)| *n == number) {
                let bye = bye(number, "the connection is over");
                return send(&mut self.transport, &from, &bye);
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
            let conn = Connection::new(from.clone(), number, name, link);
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
        while self.over.pop_front_if(|(at, _)| is_old(*at)).is_some() {}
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
            match kind {
                Some(DATA) => {
                    let events = &mut self.events;
                    receive_data(&self.hooks, id, conn, now, &mut r, false, events);
                }
                Some(DISCONNECT) => {
                    let number = conn.number;
                    self.connections.remove(&id);
                    let why = r.str().filter(|why| !why.is_empty());
                    self.ended(id, number, why.unwrap_or_else(|| "client left".into()));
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
        for conn in self.connections.values_mut() {
            send_data(&mut self.transport, &self.hooks, conn, now, keepalive);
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
    hooks: Hooks,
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
            hooks: Hooks::default(),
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
    pub fn set_compression(&mut self, c: impl Compression + 'static) {
        self.hooks.compression = Some(Box::new(c));
    }
    pub fn set_encryption(&mut self, e: impl Encryption + 'static) {
        self.hooks.encryption = Some(Box::new(e));
    }
    /// Compresses and/or encrypts what this client sends from now on.
    pub fn enable_hooks(&mut self, compress: bool, encrypt: bool) {
        if let Some(c) = &mut self.conn {
            c.compress = compress;
            c.encrypt = encrypt;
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
        if self.conn.take().is_some() {
            let _ = self
                .transport
                .send(&self.server, &about(DISCONNECT, self.number));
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
                    send(&mut self.transport, &self.server, &bye(self.number, why));
                    self.end(why.into());
                } else {
                    let keepalive = self.config.keepalive_ms;
                    send_data(&mut self.transport, &self.hooks, conn, now, keepalive);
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
        match kind {
            Some(COOKIE) if is_connecting => {
                if let Some(cookie) = r.u64().filter(|c| *c != self.cookie) {
                    self.cookie = cookie;
                    // Answered at once.
                    self.last_attempt = None;
                }
            }
            Some(ACCEPT) if is_connecting => {
                let Some(id) = r.u32().map(ConnectionId) else {
                    return;
                };
                let link = Link::new(now, !self.transport.is_reliable(), &self.config);
                let (addr, name) = (self.server.clone(), self.name.clone());
                self.conn = Some(Connection::new(addr, self.number, name, link));
                self.state = ClientState::Connected(id);
                self.events.push(Event::Connected(id));
            }
            Some(DATA) => {
                if let (Some(conn), ClientState::Connected(id)) = (&mut self.conn, &self.state) {
                    let events = &mut self.events;
                    receive_data(&self.hooks, *id, conn, now, &mut r, true, events);
                }
            }
            Some(DISCONNECT) if is_connecting || self.conn.is_some() => {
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
