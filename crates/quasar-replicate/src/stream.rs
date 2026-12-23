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
//! call `update(now_ms)` each tick (or from `BetweenTicks` work). For a
//! connection on a thread of its own there is
//! [`StreamDriver`](crate::StreamDriver).
//!
//! The TCP transport of the Quasar endpoints ([`TcpServerTransport`](crate::TcpServerTransport))
//! is itself a [`StreamConnection`] with [`LengthPrefixed::u32_le`] framing.
//!
//! For a game's own connection loop, a [`StreamConnection`] also gives:
//!
//! * Send tracking: [`send`](StreamConnection::send) returns a sequence
//!   number and [`written`](StreamConnection::written) the highest one whose
//!   bytes the stream has fully taken (order a close after a goodbye
//!   packet, or signal flow control).
//! * Write vs write-and-flush:
//!   [`send_buffered`](StreamConnection::send_buffered) encodes a packet
//!   now (with the transform and cipher in force now) but keeps it behind
//!   a flush barrier: [`flush`](StreamConnection::flush) writes only up to
//!   the last [`mark_flush`](StreamConnection::mark_flush), and
//!   [`send`](StreamConnection::send) marks after its packet. So a
//!   packet's [`written`](StreamConnection::written) completion fires only
//!   after the game flushed it, as in netty-style stacks.
//! * Typed errors: [`try_next_packet`](StreamConnection::try_next_packet)
//!   returns a [`StreamError`] (framing or transform, with the
//!   `io::Error`) and leaves the connection open, so the game can answer
//!   (a disconnect packet with a reason) before it closes.
//!   [`next_packet`](StreamConnection::next_packet) still closes by itself.
//! * Raw bytes: [`peek_raw`](StreamConnection::peek_raw) and
//!   [`take_raw`](StreamConnection::take_raw) read undecoded bytes (sniff a
//!   legacy ping or proxy header before choosing a framing), and
//!   [`set_unframed`](StreamConnection::set_unframed) runs the connection
//!   raw for good (a console).
//! * Wire sizes: [`last_frame_received`](StreamConnection::last_frame_received)
//!   and [`last_frame_sent`](StreamConnection::last_frame_sent).
//! * Sleeping: [`wait`](StreamConnection::wait) ends when the stream can go
//!   on, and a [`waker`](StreamConnection::waker) ends it from another
//!   thread.
//! * External readiness: [`fill`](StreamConnection::fill) and
//!   [`flush`](StreamConnection::flush) read and write until the stream
//!   says `WouldBlock`, so they are safe under edge-triggered polling
//!   (register [`stream_mut`](StreamConnection::stream_mut) with your own
//!   poller). The exception is a full read buffer: `fill` then returns
//!   `true` and must be called again once packets were taken, without
//!   waiting for a new readiness event.
//!
//! [`packet_link_pair`] joins two in-process ends with the same interface
//! but no bytes at all (a listen server and its local client), with
//! optional simulated latency and jitter.

use crate::endpoint::ConnectionId;
use crate::wait::{Teller, WaitStream, Waiter, Waker, Woken};
use std::collections::{BTreeMap, VecDeque};
use std::fmt::Debug;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::ops::Bound;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    /// Buffers use this with 5).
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
///
/// More than 5 bytes are too many for a `u32`, whatever `max_bytes` says.
pub fn read_varint(bytes: &[u8], max_bytes: u8) -> io::Result<Option<(u32, usize)>> {
    let max_bytes = max_bytes.min(5);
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
    /// filling memory. It has to be larger than the largest packet with its
    /// length: one that doesn't fit is a [`StreamErrorKind::Framing`] error.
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

/// Which step rejected a received packet ([`StreamError`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamErrorKind {
    /// The [`Framing`] (a bad or oversized length).
    Framing,
    /// The [`PacketTransform`] (a bad compressed packet, say).
    Transform,
}

/// A received packet the connection could not decode
/// ([`StreamConnection::try_next_packet`]).
#[derive(Debug)]
pub struct StreamError {
    pub kind: StreamErrorKind,
    /// The error the framing or transform returned, kind and inner error
    /// kept.
    pub error: io::Error,
}

impl std::fmt::Display for StreamError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.kind {
            StreamErrorKind::Framing => write!(f, "bad frame: {}", self.error),
            StreamErrorKind::Transform => write!(f, "bad packet: {}", self.error),
        }
    }
}

impl std::error::Error for StreamError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(&self.error)
    }
}

/// Bytes added at the back and taken off the front. Taking moves only an
/// offset; the rest is moved to the front once at least as many bytes were
/// taken as are left, so each byte is moved at most once on average however
/// small the pieces are.
#[derive(Default)]
struct ByteQueue {
    data: Vec<u8>,
    start: usize,
}

impl ByteQueue {
    fn len(&self) -> usize {
        self.data.len() - self.start
    }

    fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn bytes(&self) -> &[u8] {
        &self.data[self.start..]
    }

    fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.data[self.start..]
    }

    /// Takes `n` bytes off the front.
    fn consume(&mut self, n: usize) {
        self.start += n;
        let left = self.len();
        if left == 0 {
            self.clear();
        } else if self.start >= left {
            self.data.copy_within(self.start.., 0);
            self.data.truncate(left);
            self.start = 0;
        }
    }

    fn clear(&mut self) {
        self.data.clear();
        self.start = 0;
    }
}

/// One framed connection over a byte stream.
///
/// Usable alone (a client) or through [`StreamServer`].
pub struct StreamConnection<S: ByteStream, St> {
    /// Made by the first [`wait`](Self::wait) or [`waker`](Self::waker).
    waiter: Option<Waiter>,
    stream: S,
    /// `None`: unframed ([`set_unframed`](Self::set_unframed)).
    framing: Option<Box<dyn Framing>>,
    /// Sequence number of the last queued packet.
    sent_seq: u64,
    /// Highest sequence number fully written.
    written_seq: u64,
    /// Bytes ever queued and ever written.
    queued_total: u64,
    written_total: u64,
    /// End offset (in `queued_total` terms) of each packet not yet written.
    pending_ends: VecDeque<(u64, u64)>,
    /// The flush barrier: bytes (in `queued_total` terms) and packets that
    /// `flush` may write.
    marked_total: u64,
    marked_seq: u64,
    last_frame_received: usize,
    last_frame_sent: usize,
    /// Received bytes not yet decoded, as they came off the stream. Empty
    /// while there is no inbound cipher (`plain` holds the same bytes).
    raw: ByteQueue,
    /// The same bytes deciphered with the current inbound cipher.
    plain: ByteQueue,
    write: ByteQueue,
    /// `fill` reads no further than this many undecoded bytes.
    read_limit: usize,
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
            waiter: None,
            stream,
            framing: Some(framing),
            sent_seq: 0,
            written_seq: 0,
            queued_total: 0,
            written_total: 0,
            pending_ends: VecDeque::new(),
            marked_total: 0,
            marked_seq: 0,
            last_frame_received: 0,
            last_frame_sent: 0,
            raw: ByteQueue::default(),
            plain: ByteQueue::default(),
            write: ByteQueue::default(),
            read_limit: usize::MAX,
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
        if self.cipher_in.is_some() {
            // Back to the bytes as they came off the stream.
            self.plain = std::mem::take(&mut self.raw);
        }
        self.cipher_in = cipher;
        if let Some(cipher) = &mut self.cipher_in {
            self.raw.data.extend_from_slice(self.plain.bytes());
            cipher.apply(self.plain.bytes_mut());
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
        self.framing = Some(Box::new(framing));
    }

    /// Drops the framing: from now on [`send`](Self::send) writes each
    /// packet's bytes as they are (no packet transform; the outbound cipher
    /// still applies), and [`next_packet`](Self::next_packet) returns every
    /// byte received so far as one packet. [`set_framing`](Self::set_framing)
    /// turns framing back on.
    pub fn set_unframed(&mut self) {
        self.framing = None;
    }

    /// Whether a framing is set.
    pub fn is_framed(&self) -> bool {
        self.framing.is_some()
    }

    /// Received bytes not yet decoded into packets, deciphered with the
    /// current inbound cipher (look at the first bytes before choosing a
    /// framing).
    pub fn peek_raw(&self) -> &[u8] {
        self.plain.bytes()
    }

    /// Takes up to `n` undecoded bytes ([`peek_raw`](Self::peek_raw)) off
    /// the front of the read buffer.
    pub fn take_raw(&mut self, n: usize) -> Vec<u8> {
        let n = n.min(self.plain.len());
        let taken = self.plain.bytes()[..n].to_vec();
        self.consume(n);
        taken
    }

    /// Takes `n` undecoded bytes off the read buffer.
    fn consume(&mut self, n: usize) {
        self.plain.consume(n);
        if self.cipher_in.is_some() {
            self.raw.consume(n);
        }
    }

    /// Queues `bytes` without framing or packet transform (the outbound
    /// cipher still applies), for example a reply to a sniffed legacy
    /// request. Returns its sequence number like [`send`](Self::send), and
    /// marks a flush like it.
    pub fn send_raw(&mut self, bytes: &[u8]) -> io::Result<u64> {
        let seq = self.queue_raw(bytes)?;
        self.mark_flush();
        Ok(seq)
    }

    fn queue_raw(&mut self, bytes: &[u8]) -> io::Result<u64> {
        if self.closed.is_some() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let start = self.write.data.len();
        self.write.data.extend_from_slice(bytes);
        Ok(self.queued(start))
    }

    /// Makes everything queued so far writable: the next
    /// [`flush`](Self::flush) (or [`update`](Self::update)) writes up to
    /// here. [`send`](Self::send) and [`send_raw`](Self::send_raw) imply it.
    pub fn mark_flush(&mut self) {
        self.marked_total = self.queued_total;
        self.marked_seq = self.sent_seq;
        self.settle();
    }

    /// Packets queued behind the flush barrier
    /// ([`send_buffered`](Self::send_buffered) since the last
    /// [`mark_flush`](Self::mark_flush)).
    pub fn buffered(&self) -> u64 {
        self.sent_seq - self.marked_seq
    }

    /// Moves `written` past every flushed packet whose bytes are out.
    fn settle(&mut self) {
        while let Some(&(seq, end)) = self.pending_ends.front() {
            if end > self.written_total || seq > self.marked_seq {
                break;
            }
            self.written_seq = seq;
            self.pending_ends.pop_front();
        }
    }

    /// Enciphers what was just queued after `start` (an index into the
    /// write buffer's storage), and numbers it.
    fn queued(&mut self, start: usize) -> u64 {
        if let Some(cipher) = &mut self.cipher_out {
            cipher.apply(&mut self.write.data[start..]);
        }
        let len = self.write.data.len() - start;
        self.last_frame_sent = len;
        self.queued_total += len as u64;
        self.sent_seq += 1;
        // Settled once flushed (at once for an empty packet).
        self.pending_ends
            .push_back((self.sent_seq, self.queued_total));
        self.sent_seq
    }

    /// Sequence number of the last packet queued (0 before the first).
    pub fn sent(&self) -> u64 {
        self.sent_seq
    }

    /// The highest sequence number whose bytes the stream has fully taken
    /// (every earlier packet is written too).
    pub fn written(&self) -> u64 {
        self.written_seq
    }

    /// Wire bytes of the last packet received: its whole frame, length
    /// prefix included, as it came off the stream (compressed size).
    pub fn last_frame_received(&self) -> usize {
        self.last_frame_received
    }

    /// Wire bytes of the last packet queued, as [`last_frame_received`]
    /// counts them.
    ///
    /// [`last_frame_received`]: Self::last_frame_received
    pub fn last_frame_sent(&self) -> usize {
        self.last_frame_sent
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
    /// [`flush`](Self::flush) (or [`update`](Self::update)). Returns the
    /// packet's sequence number (1, 2, ...; see [`written`](Self::written)).
    /// Unframed ([`set_unframed`](Self::set_unframed)), the bytes go as
    /// they are.
    pub fn send(&mut self, packet: &[u8]) -> io::Result<u64> {
        let seq = self.send_buffered(packet)?;
        self.mark_flush();
        Ok(seq)
    }

    /// Queues a packet like [`send`](Self::send) (encoded now, with the
    /// packet transform and cipher in force now) behind the flush barrier:
    /// [`flush`](Self::flush) leaves it in the buffer until a later
    /// [`mark_flush`](Self::mark_flush) or `send`. Its
    /// [`written`](Self::written) completion waits for that too. A game
    /// mirroring a "write" vs "write and flush" API uses this for "write".
    pub fn send_buffered(&mut self, packet: &[u8]) -> io::Result<u64> {
        if self.closed.is_some() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let Some(framing) = &mut self.framing else {
            self.stats.packets_sent += 1;
            return self.queue_raw(packet);
        };
        let start = self.write.data.len();
        match &mut self.transform {
            Some(t) => framing.encode(&t.encode(packet.to_vec())?, &mut self.write.data)?,
            None => framing.encode(packet, &mut self.write.data)?,
        }
        self.stats.packets_sent += 1;
        Ok(self.queued(start))
    }

    /// Writes what the stream takes up to the flush barrier
    /// ([`mark_flush`](Self::mark_flush)), until it says `WouldBlock`.
    /// Returns whether everything up to the barrier is written (packets
    /// behind it, from [`send_buffered`](Self::send_buffered), stay).
    pub fn flush(&mut self, now: u64) -> bool {
        loop {
            let limit = (self.marked_total - self.written_total) as usize;
            if limit == 0 || self.closed.is_some() {
                break;
            }
            match self.stream.write(&self.write.bytes()[..limit]) {
                Ok(0) => self.close("connection closed"),
                Ok(n) => {
                    self.write.consume(n);
                    self.written_total += n as u64;
                    self.settle();
                    self.count(now, 0, n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => self.close(closed_reason(&e)),
            }
        }
        let _ = self.stream.flush();
        self.marked_total == self.written_total
    }

    /// Reads what the stream has, until it says `WouldBlock` or the read
    /// buffer holds `max_read_buffer` bytes. Returns `true` when it stopped
    /// at that limit: call it again after taking packets, since the stream
    /// may have more without signalling readiness again.
    pub fn fill(&mut self, now: u64, max_read_buffer: usize) -> bool {
        self.read_limit = max_read_buffer;
        let mut buf = [0u8; 16 * 1024];
        while self.closed.is_none() {
            if self.plain.len() >= max_read_buffer {
                return true;
            }
            match self.stream.read(&mut buf) {
                Ok(0) => self.close("connection closed"),
                Ok(n) => {
                    let start = self.plain.data.len();
                    self.plain.data.extend_from_slice(&buf[..n]);
                    if let Some(cipher) = &mut self.cipher_in {
                        self.raw.data.extend_from_slice(&buf[..n]);
                        cipher.apply(&mut self.plain.data[start..]);
                    }
                    self.last_received = Some(now);
                    self.count(now, n, 0);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => self.close(closed_reason(&e)),
            }
        }
        false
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
    /// in, or `None`. A framing or transform error closes the connection
    /// (use [`try_next_packet`](Self::try_next_packet) to answer first).
    /// Bytes still buffered after a close are delivered first.
    pub fn next_packet(&mut self) -> Option<(St, Vec<u8>)> {
        match self.try_next_packet() {
            Ok(packet) => packet,
            Err(error) => {
                self.refuse(&error);
                None
            }
        }
    }

    /// Closes because of a packet that can't be decoded. What came after it
    /// can't be told apart any more.
    fn refuse(&mut self, error: &StreamError) {
        self.close(error.to_string());
        self.raw.clear();
        self.plain.clear();
    }

    /// Like [`next_packet`](Self::next_packet), but a framing or transform
    /// error comes back typed and the connection stays open: the game may
    /// send a reply, then [`close`](Self::close). After a framing error the
    /// undecodable bytes stay buffered, so the same error comes back until
    /// the game closes or takes them ([`take_raw`](Self::take_raw)); after
    /// a transform error the bad packet is gone.
    pub fn try_next_packet(&mut self) -> Result<Option<(St, Vec<u8>)>, StreamError> {
        let Some(framing) = &mut self.framing else {
            if self.plain.is_empty() {
                return Ok(None);
            }
            let n = self.plain.len();
            self.last_frame_received = n;
            self.stats.packets_received += 1;
            return Ok(Some((self.stage, self.take_raw(n))));
        };
        let frame = framing.decode(self.plain.bytes()).and_then(|frame| {
            if frame.is_none() && self.plain.len() >= self.read_limit {
                // No more of it will be read.
                let why = "packet larger than the read buffer";
                return Err(io::Error::new(io::ErrorKind::InvalidData, why));
            }
            Ok(frame)
        });
        let frame = frame.map_err(|error| StreamError {
            kind: StreamErrorKind::Framing,
            error,
        })?;
        let Some(frame) = frame else {
            return Ok(None);
        };
        let packet = self.plain.bytes()[frame.packet].to_vec();
        self.consume(frame.consumed);
        self.last_frame_received = frame.consumed;
        let packet = match &mut self.transform {
            Some(t) => t.decode(packet).map_err(|error| StreamError {
                kind: StreamErrorKind::Transform,
                error,
            })?,
            None => packet,
        };
        self.stats.packets_received += 1;
        Ok(Some((self.stage, packet)))
    }

    /// The next [`update`](Self::update) counts from another clock.
    pub(crate) fn restart_clock(&mut self) {
        self.last_received = None;
        self.window = (0, 0, 0);
    }

    /// The other end counts as heard from at `now`.
    pub(crate) fn heard(&mut self, now: u64) {
        self.last_received = Some(now);
    }

    /// When [`update`](Self::update) starts to close it as idle, unless
    /// something arrives.
    pub(crate) fn idle_from(&self, config: &StreamConfig) -> Option<u64> {
        let last = self.last_received.unwrap_or(0);
        let idle = config.idle_timeout_ms?;
        Some(last.saturating_add(idle).saturating_add(1))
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

impl<S: WaitStream, St: Copy> StreamConnection<S, St> {
    fn waiter(&mut self) -> io::Result<&mut Waiter> {
        if self.waiter.is_none() {
            self.waiter = Some(self.stream.waiter()?);
        }
        Ok(self.waiter.as_mut().expect("just made"))
    }

    /// Ends this connection's [`wait`](Self::wait) from any thread.
    pub fn waker(&mut self) -> io::Result<Waker> {
        Ok(self.waiter()?.waker())
    }

    /// Sleeps until the stream has something to read, takes the rest of a
    /// blocked write, a [`waker`](Self::waker) is used or `timeout` passes
    /// (`None`: never). It does no work itself: call
    /// [`update`](Self::update) and take every packet, then wait again.
    ///
    /// While `max_read_buffer` bytes wait to be decoded nothing more is
    /// read, so then only the other reasons end it. A closed connection
    /// doesn't sleep.
    pub fn wait(&mut self, config: &StreamConfig, timeout: Option<Duration>) -> io::Result<Woken> {
        let read = self.plain.len() < config.max_read_buffer;
        if self.closed.is_some() || (read && self.stream.has_input()) {
            return Ok(Woken::Ready);
        }
        let write = self.marked_total > self.written_total;
        self.waiter()?.wait(read, write, timeout)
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

/// One direction of an in-memory stream.
#[derive(Default)]
struct Pipe {
    bytes: VecDeque<u8>,
    closed: bool,
    /// Ends the reading end's wait.
    reader: Option<Teller>,
}

impl Pipe {
    fn tell(&self) {
        if let Some(reader) = &self.reader {
            reader.tell();
        }
    }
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
        for pipe in [&self.write, &self.read] {
            let mut pipe = pipe.lock().expect("pipe");
            pipe.closed = true;
            pipe.tell();
        }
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
        pipe.tell();
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl WaitStream for MemoryStream {
    fn waiter(&self) -> io::Result<Waiter> {
        let (waiter, teller) = Waiter::told();
        self.read.lock().expect("pipe").reader = Some(teller);
        Ok(waiter)
    }

    fn has_input(&self) -> bool {
        let pipe = self.read.lock().expect("pipe");
        pipe.closed || !pipe.bytes.is_empty()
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

/// Simulated delivery of a [`packet_link_pair`]. Set at the start, or on a
/// live end with [`PacketLink::set_latency`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PacketLinkConfig {
    /// Each packet arrives this many ms after it was sent (on the
    /// receiver's clock, from [`PacketLink::update`]).
    pub latency_ms: u64,
    /// Plus a deterministic random extra of up to this many ms. Packets
    /// still arrive in order.
    pub jitter_ms: u64,
    /// Seed of the jitter.
    pub seed: u64,
}

struct LinkPacket {
    /// When it arrives, on the clock given to [`PacketLink::update`].
    due: u64,
    /// The same in real time, for an end that follows it.
    arrives: Instant,
    seq: u64,
    bytes: Vec<u8>,
}

#[derive(Default)]
struct LinkDirection {
    packets: VecDeque<LinkPacket>,
    /// Highest sequence number the receiver took.
    delivered: u64,
    /// Taking a packet ends the sender's wait, as its driver passes on what
    /// was taken.
    report: bool,
}

#[derive(Default)]
struct LinkShared {
    directions: [LinkDirection; 2],
    closed: Option<String>,
    /// Each end's clock, by side.
    now: [u64; 2],
    /// End the wait of each end, by side.
    tellers: Vec<Teller>,
}

impl LinkShared {
    fn close(&mut self, reason: String) {
        if self.closed.is_none() {
            self.closed = Some(reason);
            self.tellers.iter().for_each(Teller::tell);
        }
    }
}

/// One end of an in-process packet link ([`packet_link_pair`]): the same
/// `send` / `next_packet` / stage / close interface as a
/// [`StreamConnection`], carrying whole packets with no framing, packet
/// transform or cipher.
pub struct PacketLink<St> {
    shared: Arc<Mutex<LinkShared>>,
    /// The direction this end sends on.
    side: usize,
    stage: St,
    config: PacketLinkConfig,
    random: u64,
    now: u64,
    /// See [`use_real_time`](Self::use_real_time).
    real_time: bool,
    sent_seq: u64,
    last_due: u64,
    last_arrives: Option<Instant>,
    /// What the other end had taken by the last wait.
    reported: u64,
    stats: StreamStats,
    /// Packets behind the flush barrier ([`PacketLink::send_buffered`]):
    /// sequence number, the game's extra delay (else drawn jitter), packet.
    held: Vec<(u64, Option<u64>, Vec<u8>)>,
    waiter: Waiter,
}

/// Two joined [`PacketLink`] ends, both starting in `stage` (a listen
/// server and its in-process client).
pub fn packet_link_pair<St: Copy>(
    stage: St,
    config: PacketLinkConfig,
) -> (PacketLink<St>, PacketLink<St>) {
    let [(first, tell_first), (second, tell_second)] = [Waiter::told(), Waiter::told()];
    let shared = Arc::new(Mutex::new(LinkShared {
        tellers: vec![tell_first, tell_second],
        ..LinkShared::default()
    }));
    let end = |side: usize, waiter: Waiter| PacketLink {
        shared: shared.clone(),
        side,
        stage,
        config,
        random: (config.seed ^ (side as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)) | 1,
        now: 0,
        real_time: false,
        sent_seq: 0,
        last_due: 0,
        last_arrives: None,
        reported: 0,
        stats: StreamStats::default(),
        held: Vec::new(),
        waiter,
    };
    (end(0, first), end(1, second))
}

impl<St: Copy> PacketLink<St> {
    fn lock(&self) -> std::sync::MutexGuard<'_, LinkShared> {
        self.shared.lock().expect("packet link")
    }

    /// Advances this end's clock (ms, any clock that only moves forward):
    /// packets sent from now on are due relative to it, and received
    /// packets are delivered once it reaches their due time. Both ends must
    /// be given the same clock, unless one of them uses
    /// [real time](Self::use_real_time).
    pub fn update(&mut self, now: u64) {
        if now > self.now && !self.real_time {
            self.now = now;
            let side = self.side;
            self.lock().now[side] = now;
        }
    }

    /// Lets this end follow real time from now on instead of the clock of
    /// [`update`](Self::update): for an end with a thread of its own, which
    /// has no clock in common with the other end. What it receives arrives
    /// after real milliseconds, and what it sends arrives on the other
    /// end's clock, whichever that is. A [`StreamDriver`](crate::StreamDriver)
    /// does this by itself.
    pub fn use_real_time(&mut self) {
        self.real_time = true;
        // It was counted on the clock before.
        self.last_due = 0;
    }

    /// From now on, waits also end when the other end took a packet.
    pub(crate) fn report_written(&mut self) {
        let side = self.side;
        self.lock().directions[side].report = true;
    }

    /// Whether `packet` has arrived at this end.
    fn has_arrived(&self, packet: &LinkPacket) -> bool {
        if self.real_time {
            packet.arrives <= Instant::now()
        } else {
            packet.due <= self.now
        }
    }

    /// The current stage.
    pub fn stage(&self) -> St {
        self.stage
    }

    /// Moves to `stage`; packets taken from now on carry it.
    pub fn set_stage(&mut self, stage: St) {
        self.stage = stage;
    }

    /// The simulated delivery of packets this end sends.
    pub fn latency(&self) -> PacketLinkConfig {
        self.config
    }

    /// Changes the simulated delivery of packets this end sends, on a live
    /// link (a "simulate lag" option, a debug console). It applies to
    /// packets flushed from now on; packets already on their way keep
    /// their due time, and delivery stays in order, so a lower latency
    /// waits behind packets sent before it. A new `seed` restarts the
    /// jitter sequence; the same seed carries on with it. Each end sets its
    /// own sending direction: to delay what one end receives, set it on the
    /// other end.
    pub fn set_latency(&mut self, config: PacketLinkConfig) {
        if config.seed != self.config.seed {
            self.random =
                (config.seed ^ (self.side as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)) | 1;
        }
        self.config = config;
    }

    /// Queues a packet for the other end and returns its sequence number
    /// (sending any packets held by [`send_buffered`](Self::send_buffered)
    /// first).
    pub fn send(&mut self, packet: &[u8]) -> io::Result<u64> {
        let seq = self.send_buffered(packet)?;
        self.mark_flush();
        Ok(seq)
    }

    /// Like [`StreamConnection::send_buffered`]: numbers the packet now but
    /// holds it until [`mark_flush`](Self::mark_flush) or the next
    /// [`send`](Self::send); its latency counts from then.
    pub fn send_buffered(&mut self, packet: &[u8]) -> io::Result<u64> {
        self.hold(packet, None)
    }

    /// Like [`send`](Self::send), but the packet's extra delay is
    /// `extra_ms` instead of a jitter drawn from the config: it arrives
    /// `latency_ms + extra_ms` after it is sent (still in order). For a
    /// game's own jitter range and random source.
    pub fn send_delayed(&mut self, packet: &[u8], extra_ms: u64) -> io::Result<u64> {
        let seq = self.send_buffered_delayed(packet, extra_ms)?;
        self.mark_flush();
        Ok(seq)
    }

    /// [`send_buffered`](Self::send_buffered) with the game's extra delay,
    /// as in [`send_delayed`](Self::send_delayed).
    pub fn send_buffered_delayed(&mut self, packet: &[u8], extra_ms: u64) -> io::Result<u64> {
        self.hold(packet, Some(extra_ms))
    }

    fn hold(&mut self, packet: &[u8], extra: Option<u64>) -> io::Result<u64> {
        if self.lock().closed.is_some() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        self.sent_seq += 1;
        self.held.push((self.sent_seq, extra, packet.to_vec()));
        self.stats.packets_sent += 1;
        self.stats.bytes_sent += packet.len() as u64;
        Ok(self.sent_seq)
    }

    /// Sends every held packet, in order.
    pub fn mark_flush(&mut self) {
        if self.held.is_empty() {
            return;
        }
        let shared = self.shared.clone();
        let mut shared = shared.lock().expect("packet link");
        // The other end's clock is the one that counts; this end's is the
        // same unless it has none.
        let now = match self.real_time {
            true => shared.now[1 - self.side],
            false => self.now,
        };
        let real_now = Instant::now();
        for (seq, extra, bytes) in std::mem::take(&mut self.held) {
            let jitter = if let Some(extra) = extra {
                extra
            } else if self.config.jitter_ms == 0 {
                0
            } else {
                // xorshift64
                self.random ^= self.random << 13;
                self.random ^= self.random >> 7;
                self.random ^= self.random << 17;
                self.random % (self.config.jitter_ms + 1)
            };
            let delay = self.config.latency_ms.saturating_add(jitter);
            let due = now.saturating_add(delay).max(self.last_due);
            self.last_due = due;
            // Past the end of the clock is as good as a year.
            let year = Duration::from_secs(365 * 24 * 3600);
            let delay = Duration::from_millis(delay).min(year);
            let arrives = real_now + delay;
            let arrives = self.last_arrives.map_or(arrives, |last| arrives.max(last));
            self.last_arrives = Some(arrives);
            shared.directions[self.side].packets.push_back(LinkPacket {
                due,
                arrives,
                seq,
                bytes,
            });
        }
        shared.tellers[1 - self.side].tell();
    }

    /// Ends this end's [`wait`](Self::wait) from any thread.
    pub fn waker(&self) -> Waker {
        self.waiter.waker()
    }

    /// Sleeps until a packet arrives (its latency included), either end
    /// closes, a [`waker`](Self::waker) is used or `timeout` passes
    /// (`None`: never). It doesn't move this end's clock: call
    /// [`update`](Self::update) and take every packet, then wait again. A
    /// closed link sleeps only while packets are still on their way.
    pub fn wait(&mut self, timeout: Option<Duration>) -> io::Result<Woken> {
        self.wait_for(true, timeout)
    }

    /// Without `receive`, only a close or the waker ends it early.
    pub(crate) fn wait_for(
        &mut self,
        receive: bool,
        timeout: Option<Duration>,
    ) -> io::Result<Woken> {
        let deadline = timeout.and_then(|timeout| Instant::now().checked_add(timeout));
        let started = Instant::now();
        loop {
            let arrives = {
                let shared = self.lock();
                let sending = &shared.directions[self.side];
                if sending.report && sending.delivered != self.reported {
                    let taken = sending.delivered;
                    drop(shared);
                    self.reported = taken;
                    return Ok(Woken::Ready);
                }
                let first = shared.directions[1 - self.side].packets.front();
                if shared.closed.is_some() && (first.is_none() || !receive) {
                    return Ok(Woken::Ready);
                }
                // Counted from the start of the wait.
                first.filter(|_| receive).map(|first| match self.real_time {
                    true => first.arrives.saturating_duration_since(started),
                    false => Duration::from_millis(first.due.saturating_sub(self.now)),
                })
            };
            let slept = started.elapsed();
            if arrives.is_some_and(|arrives| arrives <= slept) {
                return Ok(Woken::Ready);
            }
            let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
            if left.is_some_and(|left| left.is_zero()) {
                return Ok(Woken::Timeout);
            }
            let arrives = arrives.map(|arrives| arrives - slept);
            let sleep = [left, arrives].into_iter().flatten().min();
            // Told: look again, as what was flushed may arrive later.
            if self.waiter.wait(true, false, sleep)? == Woken::Waker {
                return Ok(Woken::Waker);
            }
        }
    }

    /// Packets held behind the flush barrier.
    pub fn buffered(&self) -> u64 {
        self.held.len() as u64
    }

    /// Sequence number of the last packet sent (0 before the first).
    pub fn sent(&self) -> u64 {
        self.sent_seq
    }

    /// The highest sequence number the other end has taken.
    pub fn written(&self) -> u64 {
        self.lock().directions[self.side].delivered
    }

    /// The next packet that has arrived, with this end's stage. Packets
    /// sent before a close are still delivered.
    pub fn next_packet(&mut self) -> Option<(St, Vec<u8>)> {
        let mut shared = self.lock();
        let incoming = &mut shared.directions[1 - self.side];
        if !self.has_arrived(incoming.packets.front()?) {
            return None;
        }
        let packet = incoming.packets.pop_front().expect("front");
        incoming.delivered = packet.seq;
        if incoming.report {
            shared.tellers[1 - self.side].tell();
        }
        let packet = packet.bytes;
        drop(shared);
        self.stats.packets_received += 1;
        self.stats.bytes_received += packet.len() as u64;
        Some((self.stage, packet))
    }

    /// Same as [`next_packet`](Self::next_packet) (a link never fails to
    /// decode), for code shared with [`StreamConnection`].
    pub fn try_next_packet(&mut self) -> Result<Option<(St, Vec<u8>)>, StreamError> {
        Ok(self.next_packet())
    }

    /// Packets waiting for this end, arrived or not.
    pub fn incoming(&self) -> usize {
        self.lock().directions[1 - self.side].packets.len()
    }

    /// Payload counters (no wire overhead).
    pub fn stats(&self) -> StreamStats {
        self.stats
    }

    /// Closes both ends with a reason.
    pub fn close(&mut self, reason: impl Into<String>) {
        self.lock().close(reason.into());
    }

    /// Why the link closed, once either end closed it.
    pub fn closed(&self) -> Option<String> {
        self.lock().closed.clone()
    }

    /// Whether the link is open.
    pub fn is_open(&self) -> bool {
        self.lock().closed.is_none()
    }
}

impl<St> Drop for PacketLink<St> {
    fn drop(&mut self) {
        if let Ok(mut shared) = self.shared.lock() {
            shared.close("connection closed".into());
        }
    }
}
