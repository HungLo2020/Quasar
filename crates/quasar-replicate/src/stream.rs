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
//! Streams are anything that implements [`ByteStream`]: [`TcpStream`](std::net::TcpStream) or the
//! in-memory [`memory_stream_pair`] (tests, and a listen server joined to
//! its local client). Listeners implement [`StreamListener`]:
//! [`TcpListener`](std::net::TcpListener) or [`MemoryListener`], and around
//! one of these `TlsListener` (feature `tls`) for encryption and
//! `websocket::WebSocketListener` (feature `websocket`). Nothing here creates threads;
//! call `update(now_ms)` each tick (or from `BetweenTicks` work, sleeping in
//! [`StreamServer::wait`] while there is nothing to do). For a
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
//! optional simulated latency and jitter. [`StreamServer::add_link`] serves
//! one next to the sockets.

mod framing;
mod memory;
mod packet_link;
mod server;
#[cfg(feature = "tls")]
mod tls;
#[cfg(feature = "websocket")]
pub mod websocket;

pub use framing::{
    Frame, Framing, LengthPrefix, LengthPrefixed, PacketTransform, StreamCipher, read_varint,
    write_varint,
};
pub use memory::{MemoryConnector, MemoryListener, MemoryStream, memory_stream_pair};
pub use packet_link::{PacketLink, PacketLinkConfig, packet_link_pair};
pub use server::{StreamEvent, StreamListener, StreamServer, connect_tcp};

#[cfg(feature = "tls")]
pub use tls::TlsListener;

use crate::wait::{WaitGroup, WaitStream, Waiter, Waker, Woken};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::time::Duration;

/// A non-blocking byte stream: reads and writes return
/// [`io::ErrorKind::WouldBlock`] instead of waiting.
///
/// A stream with a protocol of its own can return
/// [`io::ErrorKind::Interrupted`] from a read that got a sign of life but no
/// data. The connection reads on, and doesn't count as idle.
pub trait ByteStream: Read + Write + Send {}
impl<T: Read + Write + Send> ByteStream for T {}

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
    /// How long (ms) a server tries to get the last packets to a connection
    /// it [disconnected](StreamServer::disconnect).
    pub close_timeout_ms: u64,
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            idle_timeout_ms: Some(30_000),
            max_read_buffer: 4 << 20,
            max_write_buffer: 16 << 20,
            max_connections: 256,
            close_timeout_ms: 5_000,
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
    /// behind it, from [`send_buffered`](Self::send_buffered), stay), also
    /// by a stream that holds bytes back itself.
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
        // Whether it broke shows the next read or write.
        let held = matches!(self.stream.flush(), Err(e) if e.kind() == io::ErrorKind::WouldBlock);
        self.marked_total == self.written_total && !held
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
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {
                    self.last_received = Some(now);
                }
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

    /// Whether something up to the flush barrier is not written yet.
    fn has_backlog(&self) -> bool {
        self.marked_total > self.written_total
    }

    /// Reads and drops what arrives. A closed socket with something unread
    /// makes the other end lose what it hasn't read either.
    fn discard_input(&mut self, now: u64) {
        self.fill(now, 64 * 1024);
        self.raw.clear();
        self.plain.clear();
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
        let write = self.stream.wants_write(self.has_backlog());
        self.waiter()?.wait(read, write, timeout)
    }

    /// Lets `group` wait for the same as [`wait`](Self::wait). Returns
    /// whether that would end at once.
    fn join(&mut self, group: &WaitGroup, key: usize, config: &StreamConfig) -> io::Result<bool> {
        let read = self.plain.len() < config.max_read_buffer;
        if self.closed.is_some() || (read && self.stream.has_input()) {
            return Ok(true);
        }
        let write = self.stream.wants_write(self.has_backlog());
        let waiter = self.waiter()?;
        waiter.join(group, key, read, write)?;
        Ok(read && waiter.take_news())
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
