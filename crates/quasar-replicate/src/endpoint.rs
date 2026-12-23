//! Client and server endpoints over any [`Transport`]: handshake,
//! connection stages, channels, hooks, timeouts and stats.
use crate::link::{Channel, Link, LinkStats};
use crate::wire::{Reader, Writer};
use quasar_net::Transport;
use std::collections::BTreeMap;
use std::io;

const MAGIC: u16 = 0x5251;
const CONNECT: u8 = 0;
const ACCEPT: u8 = 1;
const DENY: u8 = 2;
const DATA: u8 = 3;
const DISCONNECT: u8 = 4;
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
}

impl EndpointConfig {
    fn link(&self, now: u64, transport: &impl Transport) -> Link {
        let resend = !transport.is_reliable();
        Link::new(now, resend, self.send_window, self.max_message)
    }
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

fn header(kind: u8) -> Vec<u8> {
    let mut v = Vec::with_capacity(1200);
    let mut w = Writer(&mut v);
    w.u16(MAGIC);
    w.u8(kind);
    v
}

/// Says goodbye, with the reason.
fn bye(reason: &str) -> Vec<u8> {
    let mut bye = header(DISCONNECT);
    Writer(&mut bye).str(reason.get(..200).unwrap_or(reason));
    bye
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

fn send_data<A: Clone, T: Transport<Addr = A>>(
    transport: &mut T,
    hooks: &Hooks,
    conn: &mut Connection<A>,
    now: u64,
    keepalive: u64,
) -> io::Result<()> {
    for mut body in conn.link.flush(now, keepalive) {
        let flags = hooks.seal(conn.compress, conn.encrypt, &mut body);
        let mut packet = header(DATA);
        packet.push(flags);
        packet.extend_from_slice(&body);
        transport.send(&conn.addr, &packet)?;
    }
    Ok(())
}

/// Handles a data packet; returns events.
fn receive_data<A>(
    hooks: &Hooks,
    id: ConnectionId,
    conn: &mut Connection<A>,
    now: u64,
    r: &mut Reader<'_>,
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
            if let Some(stage) = payload.first().copied().and_then(Stage::from_u8) {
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
        }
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
            let _ = self.transport.send(&c.addr, &bye(reason));
            self.events
                .push(Event::Disconnected(conn, reason.to_owned()));
        }
    }

    /// Receives, times out, resends and sends. `now` is milliseconds on any
    /// clock that only moves forward.
    pub fn update(&mut self, now: u64) -> io::Result<()> {
        self.now = now;
        while let Some((from, bytes)) = self.transport.recv()? {
            let mut r = Reader(&bytes);
            if r.u16() != Some(MAGIC) {
                continue;
            }
            let id = self.connection_at(&from);
            match (r.u8(), id) {
                (Some(CONNECT), existing) => {
                    let protocol = r.u32();
                    let name = r.str().unwrap_or_default();
                    if protocol != Some(self.config.protocol) {
                        let mut deny = header(DENY);
                        Writer(&mut deny).str("protocol mismatch");
                        self.transport.send(&from, &deny)?;
                        continue;
                    }
                    let id = match existing {
                        Some(id) => id,
                        None => {
                            if self.connections.len() >= self.config.max_connections {
                                let mut deny = header(DENY);
                                Writer(&mut deny).str("server full");
                                self.transport.send(&from, &deny)?;
                                continue;
                            }
                            let id = ConnectionId(self.next_id);
                            self.next_id += 1;
                            self.connections.insert(
                                id,
                                Connection {
                                    addr: from.clone(),
                                    name,
                                    link: self.config.link(now, &self.transport),
                                    stage: Stage::Login,
                                    compress: false,
                                    encrypt: false,
                                },
                            );
                            self.events.push(Event::Connected(id));
                            id
                        }
                    };
                    let mut accept = header(ACCEPT);
                    Writer(&mut accept).u32(id.0);
                    self.transport.send(&from, &accept)?;
                }
                (Some(DATA), Some(id)) => {
                    let conn = self.connections.get_mut(&id).expect("known");
                    receive_data(&self.hooks, id, conn, now, &mut r, &mut self.events);
                }
                (Some(DISCONNECT), Some(id)) => {
                    self.connections.remove(&id);
                    let why = r.str().filter(|why| !why.is_empty());
                    let why = why.unwrap_or_else(|| "client left".into());
                    self.events.push(Event::Disconnected(id, why));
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
        for conn in self.connections.values_mut() {
            send_data(
                &mut self.transport,
                &self.hooks,
                conn,
                now,
                self.config.keepalive_ms,
            )?;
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
            let _ = self.transport.send(&self.server, &header(DISCONNECT));
            self.state = ClientState::Disconnected("left".into());
        }
    }

    pub fn update(&mut self, now: u64) -> io::Result<()> {
        let started = *self.started.get_or_insert(now);
        while let Some((from, bytes)) = self.transport.recv()? {
            if from != self.server {
                continue;
            }
            let mut r = Reader(&bytes);
            if r.u16() != Some(MAGIC) {
                continue;
            }
            match r.u8() {
                Some(ACCEPT) if self.conn.is_none() => {
                    let Some(id) = r.u32() else { continue };
                    let id = ConnectionId(id);
                    self.conn = Some(Connection {
                        addr: self.server.clone(),
                        name: self.name.clone(),
                        link: self.config.link(now, &self.transport),
                        stage: Stage::Login,
                        compress: false,
                        encrypt: false,
                    });
                    self.state = ClientState::Connected(id);
                    self.events.push(Event::Connected(id));
                }
                Some(DENY) if self.conn.is_none() => {
                    let reason = r.str().unwrap_or_default();
                    self.state = ClientState::Denied(reason.clone());
                    self.events
                        .push(Event::Disconnected(ConnectionId(0), reason));
                }
                Some(DATA) => {
                    if let (Some(conn), ClientState::Connected(id)) = (&mut self.conn, &self.state)
                    {
                        receive_data(&self.hooks, *id, conn, now, &mut r, &mut self.events);
                    }
                }
                Some(DISCONNECT) => {
                    if let ClientState::Connected(id) = self.state {
                        self.conn = None;
                        let why = r.str().filter(|why| !why.is_empty());
                        let why = why.unwrap_or_else(|| "server closed".into());
                        self.state = ClientState::Disconnected(why.clone());
                        self.events.push(Event::Disconnected(id, why));
                    }
                }
                _ => {}
            }
        }
        match &self.state {
            ClientState::Connecting => {
                if now > started + self.config.timeout_ms {
                    self.state = ClientState::Disconnected("connect timed out".into());
                    self.events.push(Event::Disconnected(
                        ConnectionId(0),
                        "connect timed out".into(),
                    ));
                } else if self
                    .last_attempt
                    .is_none_or(|at| now >= at + self.config.retry_ms)
                {
                    let mut connect = header(CONNECT);
                    let mut w = Writer(&mut connect);
                    w.u32(self.config.protocol);
                    w.str(&self.name);
                    self.transport.send(&self.server, &connect)?;
                    self.last_attempt = Some(now);
                }
            }
            ClientState::Connected(id) => {
                let id = *id;
                let conn = self.conn.as_mut().expect("connected");
                if let Some(why) = conn.link.ended(now, self.config.timeout_ms) {
                    self.conn = None;
                    let _ = self.transport.send(&self.server, &bye(why));
                    self.state = ClientState::Disconnected(why.into());
                    self.events.push(Event::Disconnected(id, why.into()));
                } else {
                    send_data(
                        &mut self.transport,
                        &self.hooks,
                        conn,
                        now,
                        self.config.keepalive_ms,
                    )?;
                }
            }
            _ => {}
        }
        Ok(())
    }

    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
}
