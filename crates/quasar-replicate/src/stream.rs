//! Byte-stream connections with game-defined framing, stages, stream
//! ciphers and packet transforms.
//!
//! [`Server`](crate::Server) and [`Client`](crate::Client) speak Quasar's
//! own wire format. A game that must speak an existing protocol byte for
//! byte (its own established format, a third-party server, a ported game)
//! uses this layer instead. The engine keeps the plumbing: non-blocking IO,
//! read and write buffering, backpressure, accept and connect, idle
//! timeouts, per-connection stats and packets delivered one at a time in
//! arrival order. The game supplies the parts that define its protocol:
//!
//! * [`Framing`]: how the byte stream splits into packets
//!   ([`LengthPrefixed`] with a `u32` or VarInt length and the game's own
//!   size cap, or the game's own).
//! * [`StreamCipher`]: a transform over the whole byte stream, length
//!   prefixes included (for example AES/CFB8), switched on mid-connection.
//! * [`PacketTransform`]: a per-packet transform with the game's own header
//!   (for example zlib over a size threshold with an uncompressed-length
//!   field).
//! * Stages: any `Copy` type the game defines (handshake, status, login,
//!   configuration, play, and back), set with [`StreamServer::set_stage`].
//!   Nothing is put on the wire by the engine: no handshake, no keepalive.
//!
//! Packets are decoded lazily, one per [`StreamServer::receive`] call, so a
//! game that switches the cipher, packet transform or stage while handling
//! one packet has the change apply from exactly the next byte: bytes that
//! were already read but not yet decoded are deciphered with the new
//! cipher.
//!
//! Streams are anything that implements [`ByteStream`]: [`TcpStream`] or the
//! in-memory [`memory_stream_pair`] (tests, and a listen server joined to
//! its local client). Listeners implement [`StreamListener`]:
//! [`TcpListener`] or [`MemoryListener`]. Nothing here creates threads;
//! call `update(now_ms)` each tick (or from `BetweenTicks` work).
//!
//! The TCP transport of the Quasar endpoints ([`TcpServerTransport`](crate::TcpServerTransport))
//! is itself a [`StreamConnection`] with [`LengthPrefixed::u32_le`] framing.

use crate::endpoint::ConnectionId;
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Debug;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A non-blocking byte stream: reads and writes return
/// [`io::ErrorKind::WouldBlock`] instead of waiting.
pub trait ByteStream: Read + Write + Send {}
impl<T: Read + Write + Send> ByteStream for T {}

/// Splits a byte stream into packets and writes packets back.
pub trait Framing: Send {
    /// Appends the framed `packet` to `out`. Fails for a packet the format
    /// can't carry (too large).
    fn encode(&mut self, packet: &[u8], out: &mut Vec<u8>) -> io::Result<()>;

    /// Looks for one whole packet at the start of `buffer` (deciphered
    /// bytes). Returns `None` when more bytes are needed, or the bytes the
    /// frame took and where its packet lies in `buffer`. An error (a bad or
    /// oversized length) closes the connection.
    fn decode(&mut self, buffer: &[u8]) -> io::Result<Option<Frame>>;
}

/// One frame found by [`Framing::decode`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    /// Bytes of the buffer the frame took, length prefix included.
    pub consumed: usize,
    /// Where the packet lies in the buffer.
    pub packet: std::ops::Range<usize>,
}

/// A transform over the whole byte stream in one direction, applied in
/// place, keeping the length (a stream cipher such as AES/CFB8). A
/// connection has one for each direction.
pub trait StreamCipher: Send {
    fn apply(&mut self, data: &mut [u8]);
}

/// A transform of each packet, inside the framing (compression with the
/// game's own header, for example a size threshold and an uncompressed
/// length).
pub trait PacketTransform: Send {
    /// A packet about to be framed and sent.
    fn encode(&mut self, packet: Vec<u8>) -> io::Result<Vec<u8>>;
    /// A packet just taken out of its frame. An error closes the
    /// connection.
    fn decode(&mut self, packet: Vec<u8>) -> io::Result<Vec<u8>>;
}

/// The length of the length prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LengthPrefix {
    /// Four bytes, little-endian (Quasar's TCP framing).
    U32Le,
    /// Four bytes, big-endian.
    U32Be,
    /// An unsigned LEB128 VarInt of at most `max_bytes` bytes (Protocol
    /// Buffers and Minecraft use this with 5 and 3 bytes).
    VarInt { max_bytes: u8 },
}

/// Packets prefixed by their length, up to a size cap.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LengthPrefixed {
    pub prefix: LengthPrefix,
    /// Largest packet accepted or sent.
    pub max_packet: usize,
}

impl LengthPrefixed {
    /// A `u32` little-endian length.
    pub fn u32_le(max_packet: usize) -> Self {
        Self {
            prefix: LengthPrefix::U32Le,
            max_packet,
        }
    }

    /// A VarInt length of at most `max_bytes` bytes.
    pub fn varint(max_bytes: u8, max_packet: usize) -> Self {
        Self {
            prefix: LengthPrefix::VarInt {
                max_bytes: max_bytes.clamp(1, 5),
            },
            max_packet,
        }
    }
}

/// Appends `value` as an unsigned LEB128 VarInt.
pub fn write_varint(out: &mut Vec<u8>, mut value: u32) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

/// Reads an unsigned LEB128 VarInt of at most `max_bytes` bytes: the value
/// and its length, `Ok(None)` when `bytes` ends first, or an error when it
/// is longer than `max_bytes`.
pub fn read_varint(bytes: &[u8], max_bytes: u8) -> io::Result<Option<(u32, usize)>> {
    let mut value = 0u32;
    for (i, byte) in bytes.iter().enumerate() {
        if i >= usize::from(max_bytes) {
            break;
        }
        value |= u32::from(byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Ok(Some((value, i + 1)));
        }
    }
    if bytes.len() < usize::from(max_bytes) {
        return Ok(None);
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "length prefix too long",
    ))
}

fn too_large() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "packet too large")
}

impl Framing for LengthPrefixed {
    fn encode(&mut self, packet: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
        if packet.len() > self.max_packet {
            return Err(too_large());
        }
        let len = u32::try_from(packet.len()).map_err(|_| too_large())?;
        match self.prefix {
            LengthPrefix::U32Le => out.extend_from_slice(&len.to_le_bytes()),
            LengthPrefix::U32Be => out.extend_from_slice(&len.to_be_bytes()),
            LengthPrefix::VarInt { max_bytes } => {
                let start = out.len();
                write_varint(out, len);
                if out.len() - start > usize::from(max_bytes) {
                    out.truncate(start);
                    return Err(too_large());
                }
            }
        }
        out.extend_from_slice(packet);
        Ok(())
    }

    fn decode(&mut self, buffer: &[u8]) -> io::Result<Option<Frame>> {
        let (len, prefix) = match self.prefix {
            LengthPrefix::U32Le | LengthPrefix::U32Be => {
                let Some(head) = buffer.get(..4) else {
                    return Ok(None);
                };
                let head: [u8; 4] = head.try_into().expect("4 bytes");
                let len = if self.prefix == LengthPrefix::U32Le {
                    u32::from_le_bytes(head)
                } else {
                    u32::from_be_bytes(head)
                };
                (len as usize, 4)
            }
            LengthPrefix::VarInt { max_bytes } => match read_varint(buffer, max_bytes)? {
                Some((len, prefix)) => (len as usize, prefix),
                None => return Ok(None),
            },
        };
        if len > self.max_packet {
            return Err(too_large());
        }
        if buffer.len() < prefix + len {
            return Ok(None);
        }
        Ok(Some(Frame {
            consumed: prefix + len,
            packet: prefix..prefix + len,
        }))
    }
}

/// Limits and timeouts of stream connections.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamConfig {
    /// Close a connection that received nothing for this long (ms);
    /// `None` never does (the game runs its own keepalive).
    pub idle_timeout_ms: Option<u64>,
    /// Stop reading from a connection while this many received bytes wait
    /// to be decoded, so a peer that sends faster than the game handles
    /// packets is slowed by the transport (TCP flow control) instead of
    /// filling memory.
    pub max_read_buffer: usize,
    /// Close a connection whose unsent bytes exceed this (a peer that
    /// stopped reading).
    pub max_write_buffer: usize,
    /// Most connections a server accepts; later ones are closed at once.
    pub max_connections: usize,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            idle_timeout_ms: Some(30_000),
            max_read_buffer: 4 << 20,
            max_write_buffer: 16 << 20,
            max_connections: 256,
        }
    }
}

/// Traffic counters of one stream connection.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StreamStats {
    pub bytes_received: u64,
    pub bytes_sent: u64,
    pub packets_received: u64,
    pub packets_sent: u64,
    /// Bytes received over the last full second.
    pub receive_rate: u64,
    /// Bytes sent over the last full second.
    pub send_rate: u64,
    /// Bytes queued and not yet accepted by the stream.
    pub write_backlog: usize,
    /// Bytes received and not yet decoded into packets.
    pub read_backlog: usize,
}

/// One framed connection over a byte stream.
///
/// Usable alone (a client) or through [`StreamServer`].
pub struct StreamConnection<S: ByteStream, St> {
    stream: S,
    framing: Box<dyn Framing>,
    /// Received bytes not yet decoded, as they came off the stream.
    raw: Vec<u8>,
    /// The same bytes deciphered with the current inbound cipher.
    plain: Vec<u8>,
    write: Vec<u8>,
    cipher_in: Option<Box<dyn StreamCipher>>,
    cipher_out: Option<Box<dyn StreamCipher>>,
    transform: Option<Box<dyn PacketTransform>>,
    stage: St,
    stats: StreamStats,
    window: (u64, u64, u64),
    /// Set by the first update when the connection was made without a
    /// clock.
    last_received: Option<u64>,
    closed: Option<String>,
}

impl<S: ByteStream, St: Copy> StreamConnection<S, St> {
    /// A connection over `stream` (already non-blocking) in `stage`.
    pub fn new(stream: S, framing: impl Framing + 'static, stage: St) -> Self {
        Self::with_boxed(stream, Box::new(framing), stage, None)
    }

    fn with_boxed(stream: S, framing: Box<dyn Framing>, stage: St, now: Option<u64>) -> Self {
        Self {
            stream,
            framing,
            raw: Vec::new(),
            plain: Vec::new(),
            write: Vec::new(),
            cipher_in: None,
            cipher_out: None,
            transform: None,
            stage,
            stats: StreamStats::default(),
            window: (now.unwrap_or(0), 0, 0),
            last_received: now,
            closed: None,
        }
    }

    /// The stream.
    pub fn stream(&self) -> &S {
        &self.stream
    }

    /// The stream, for socket options.
    pub fn stream_mut(&mut self) -> &mut S {
        &mut self.stream
    }

    /// The current stage.
    pub fn stage(&self) -> St {
        self.stage
    }

    /// Moves to `stage`; packets decoded from now on carry it.
    pub fn set_stage(&mut self, stage: St) {
        self.stage = stage;
    }

    /// Enciphers every byte written from now on (`None`: plain).
    pub fn set_outbound_cipher(&mut self, cipher: Option<Box<dyn StreamCipher>>) {
        self.cipher_out = cipher;
    }

    /// Deciphers every byte not yet decoded, including bytes already read,
    /// with `cipher` (`None`: plain).
    pub fn set_inbound_cipher(&mut self, cipher: Option<Box<dyn StreamCipher>>) {
        self.cipher_in = cipher;
        self.plain.clone_from(&self.raw);
        if let Some(cipher) = &mut self.cipher_in {
            cipher.apply(&mut self.plain);
        }
    }

    /// Sets both directions' ciphers at once.
    pub fn set_ciphers(
        &mut self,
        outbound: Option<Box<dyn StreamCipher>>,
        inbound: Option<Box<dyn StreamCipher>>,
    ) {
        self.set_outbound_cipher(outbound);
        self.set_inbound_cipher(inbound);
    }

    /// Transforms each packet from the next one on, both ways (`None`:
    /// none).
    pub fn set_packet_transform(&mut self, transform: Option<Box<dyn PacketTransform>>) {
        self.transform = transform;
    }

    /// Replaces the framing from the next packet on.
    pub fn set_framing(&mut self, framing: impl Framing + 'static) {
        self.framing = Box::new(framing);
    }

    /// Traffic counters.
    pub fn stats(&self) -> StreamStats {
        let mut stats = self.stats;
        stats.write_backlog = self.write.len();
        stats.read_backlog = self.plain.len();
        stats
    }

    /// Why the connection closed, once it has.
    pub fn closed(&self) -> Option<&str> {
        self.closed.as_deref()
    }

    /// Whether the connection is open.
    pub fn is_open(&self) -> bool {
        self.closed.is_none()
    }

    /// Closes the connection with a reason (sends nothing; flush first to
    /// get a goodbye packet out).
    pub fn close(&mut self, reason: impl Into<String>) {
        if self.closed.is_none() {
            self.closed = Some(reason.into());
        }
    }

    /// Queues a packet: transform, frame, encipher. Written on the next
    /// [`flush`](Self::flush) (or [`update`](Self::update)).
    pub fn send(&mut self, packet: &[u8]) -> io::Result<()> {
        if self.closed.is_some() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let packet = match &mut self.transform {
            Some(t) => t.encode(packet.to_vec())?,
            None => packet.to_vec(),
        };
        let start = self.write.len();
        self.framing.encode(&packet, &mut self.write)?;
        if let Some(cipher) = &mut self.cipher_out {
            cipher.apply(&mut self.write[start..]);
        }
        self.stats.packets_sent += 1;
        Ok(())
    }

    /// Writes what the stream takes without blocking.
    pub fn flush(&mut self, now: u64) {
        while !self.write.is_empty() && self.closed.is_none() {
            match self.stream.write(&self.write) {
                Ok(0) => self.close("connection closed"),
                Ok(n) => {
                    self.write.drain(..n);
                    self.count(now, 0, n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => self.close(closed_reason(&e)),
            }
        }
        let _ = self.stream.flush();
    }

    /// Reads what the stream has without blocking, up to the read buffer
    /// limit.
    pub fn fill(&mut self, now: u64, max_read_buffer: usize) {
        let mut buf = [0u8; 16 * 1024];
        while self.closed.is_none() && self.raw.len() < max_read_buffer {
            match self.stream.read(&mut buf) {
                Ok(0) => self.close("connection closed"),
                Ok(n) => {
                    let start = self.plain.len();
                    self.raw.extend_from_slice(&buf[..n]);
                    self.plain.extend_from_slice(&buf[..n]);
                    if let Some(cipher) = &mut self.cipher_in {
                        cipher.apply(&mut self.plain[start..]);
                    }
                    self.last_received = Some(now);
                    self.count(now, n, 0);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => self.close(closed_reason(&e)),
            }
        }
    }

    fn count(&mut self, now: u64, received: usize, sent: usize) {
        if now >= self.window.0 + 1000 {
            self.stats.receive_rate = self.window.1;
            self.stats.send_rate = self.window.2;
            self.window = (now, 0, 0);
        }
        self.window.1 += received as u64;
        self.window.2 += sent as u64;
        self.stats.bytes_received += received as u64;
        self.stats.bytes_sent += sent as u64;
    }

    /// The next whole packet already received, with the stage it arrived
    /// in, or `None`. A framing or transform error closes the connection.
    /// Bytes still buffered after a close are delivered first.
    pub fn next_packet(&mut self) -> Option<(St, Vec<u8>)> {
        let frame = match self.framing.decode(&self.plain) {
            Ok(Some(frame)) => frame,
            Ok(None) => return None,
            Err(e) => {
                self.close(format!("bad frame: {e}"));
                self.raw.clear();
                self.plain.clear();
                return None;
            }
        };
        let packet = self.plain[frame.packet.clone()].to_vec();
        self.raw.drain(..frame.consumed);
        self.plain.drain(..frame.consumed);
        let packet = match &mut self.transform {
            Some(t) => match t.decode(packet) {
                Ok(packet) => packet,
                Err(e) => {
                    self.close(format!("bad packet: {e}"));
                    self.raw.clear();
                    self.plain.clear();
                    return None;
                }
            },
            None => packet,
        };
        self.stats.packets_received += 1;
        Some((self.stage, packet))
    }

    /// Flushes, reads, and closes on idle timeout or a full write buffer.
    pub fn update(&mut self, now: u64, config: &StreamConfig) {
        let last_received = *self.last_received.get_or_insert(now);
        self.flush(now);
        self.fill(now, config.max_read_buffer);
        if self.closed.is_none() {
            if self.write.len() > config.max_write_buffer {
                self.close("write buffer full");
            } else if config
                .idle_timeout_ms
                .is_some_and(|t| now > self.last_received.unwrap_or(last_received) + t)
            {
                self.close("timed out");
            }
        }
    }
}

fn closed_reason(e: &io::Error) -> String {
    match e.kind() {
        io::ErrorKind::ConnectionReset
        | io::ErrorKind::BrokenPipe
        | io::ErrorKind::ConnectionAborted
        | io::ErrorKind::UnexpectedEof => "connection closed".into(),
        _ => format!("io error: {e}"),
    }
}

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

    /// Queues a packet on a connection. An error (a packet the framing
    /// can't carry) leaves the connection open.
    pub fn send(&mut self, id: ConnectionId, packet: &[u8]) -> io::Result<()> {
        match self.connection_mut(id) {
            Some(conn) => conn.send(packet),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    /// Flushes what is queued for `id` and closes it.
    pub fn disconnect(&mut self, id: ConnectionId, reason: &str) {
        let now = self.now;
        if let Some(mut accepted) = self.connections.remove(&id) {
            accepted.conn.flush(now);
            self.events
                .push(StreamEvent::Disconnected(id, reason.to_owned()));
        }
    }

    /// Accepts, writes, reads and times out connections. `now` is
    /// milliseconds on any clock that only moves forward.
    pub fn update(&mut self, now: u64) -> io::Result<()> {
        self.now = now;
        while let Some((stream, addr)) = self.listener.accept()? {
            if self.connections.len() >= self.config.max_connections {
                drop(stream);
                continue;
            }
            let id = ConnectionId(self.next_id);
            self.next_id += 1;
            let conn =
                StreamConnection::with_boxed(stream, (self.framing)(), self.initial, Some(now));
            self.connections.insert(
                id,
                Accepted {
                    conn,
                    addr: addr.clone(),
                },
            );
            self.events.push(StreamEvent::Connected(id, addr));
        }
        for accepted in self.connections.values_mut() {
            accepted.conn.update(now, &self.config);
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
        let ids: Vec<ConnectionId> = self.connections.keys().copied().collect();
        if ids.is_empty() {
            return None;
        }
        let start = self
            .cursor
            .and_then(|c| ids.iter().position(|id| *id > c))
            .unwrap_or(0);
        for i in 0..ids.len() {
            let id = ids[(start + i) % ids.len()];
            let accepted = self.connections.get_mut(&id).expect("listed");
            if let Some((stage, packet)) = accepted.conn.next_packet() {
                self.cursor = Some(id);
                return Some((id, stage, packet));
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

/// One direction of an in-memory stream.
#[derive(Default)]
struct Pipe {
    bytes: VecDeque<u8>,
    closed: bool,
}

/// One end of an in-memory byte stream ([`memory_stream_pair`]): reads
/// return `WouldBlock` when empty, and dropping or closing an end ends the
/// other's reads once drained.
pub struct MemoryStream {
    read: Arc<Mutex<Pipe>>,
    write: Arc<Mutex<Pipe>>,
}

impl MemoryStream {
    /// Ends the stream: the peer reads what is left, then end of stream.
    pub fn shutdown(&self) {
        self.write.lock().expect("pipe").closed = true;
        self.read.lock().expect("pipe").closed = true;
    }
}

impl Drop for MemoryStream {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Read for MemoryStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut pipe = self.read.lock().expect("pipe");
        if pipe.bytes.is_empty() {
            return if pipe.closed {
                Ok(0)
            } else {
                Err(io::ErrorKind::WouldBlock.into())
            };
        }
        let n = buf.len().min(pipe.bytes.len());
        for (slot, byte) in buf.iter_mut().zip(pipe.bytes.drain(..n)) {
            *slot = byte;
        }
        Ok(n)
    }
}

impl Write for MemoryStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut pipe = self.write.lock().expect("pipe");
        if pipe.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        pipe.bytes.extend(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Two connected in-memory streams.
pub fn memory_stream_pair() -> (MemoryStream, MemoryStream) {
    let a = Arc::new(Mutex::new(Pipe::default()));
    let b = Arc::new(Mutex::new(Pipe::default()));
    (
        MemoryStream {
            read: a.clone(),
            write: b.clone(),
        },
        MemoryStream { read: b, write: a },
    )
}

/// An in-memory listener: [`MemoryListener::connect`] (from any thread,
/// through a clone of [`MemoryListener::connector`]) hands it one end of a
/// new stream pair.
pub struct MemoryListener {
    queue: Arc<Mutex<VecDeque<MemoryStream>>>,
    next: u64,
}

/// Connects to a [`MemoryListener`]; cloneable and `Send`.
#[derive(Clone)]
pub struct MemoryConnector {
    queue: Arc<Mutex<VecDeque<MemoryStream>>>,
}

impl MemoryConnector {
    /// Opens a stream to the listener; it is accepted on its next update.
    pub fn connect(&self) -> MemoryStream {
        let (ours, theirs) = memory_stream_pair();
        self.queue.lock().expect("queue").push_back(theirs);
        ours
    }
}

impl MemoryListener {
    pub fn new() -> Self {
        Self {
            queue: Arc::default(),
            next: 0,
        }
    }

    /// A handle that opens connections to this listener.
    pub fn connector(&self) -> MemoryConnector {
        MemoryConnector {
            queue: self.queue.clone(),
        }
    }

    /// Opens a stream to this listener.
    pub fn connect(&self) -> MemoryStream {
        self.connector().connect()
    }
}

impl Default for MemoryListener {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamListener for MemoryListener {
    type Stream = MemoryStream;
    /// Accept order, from 0.
    type Addr = u64;
    fn accept(&mut self) -> io::Result<Option<(MemoryStream, u64)>> {
        let stream = self.queue.lock().expect("queue").pop_front();
        Ok(stream.map(|stream| {
            let addr = self.next;
            self.next += 1;
            (stream, addr)
        }))
    }
}
