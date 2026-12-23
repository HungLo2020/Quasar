//! One connection's reliability layer: packet sequence numbers and acks,
//! a reliable ordered channel with fragmentation and resends, and an
//! unreliable channel.
use crate::EndpointConfig;
use quasar_net::{Reader, Writer};
use std::collections::{BTreeMap, VecDeque};

/// Largest payload of one frame; bigger reliable messages are split.
pub const FRAGMENT: usize = 1000;
/// Largest datagram an endpoint sends.
pub const MAX_PACKET: usize = 1200;
/// Mark, kind, the client's number and flags of the endpoint, then sequence
/// number and acknowledgements of the link.
const HEADER: usize = (2 + 1 + 8 + 1) + (2 + 2 + 4);
/// Frame channel byte: the message continues in the next fragment.
const MORE: u8 = 0x80;
/// Most reliable fragments on their way at once, and so the most the other
/// side keeps until a missing one comes. Both sides must agree.
const MAX_FLYING: usize = 4096;
/// The send window begins here and never gets smaller, bytes.
const SMALL_WINDOW: usize = 32 * 1024;
/// Packets the receiver remembers, to acknowledge them and tell copies.
const REMEMBERED: u64 = MAX_FLYING as u64;
/// A packet with no acknowledgement for this long is forgotten, ms.
const FORGET: u64 = 4000;

/// A message channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Channel {
    /// Delivered once, in order, resent until acknowledged; at most
    /// [`EndpointConfig::max_message`](crate::EndpointConfig) bytes.
    Reliable,
    /// Delivered at most once, possibly out of order or not at all; at most
    /// [`FRAGMENT`] bytes. A larger one is not sent
    /// ([`LinkStats::refused`]).
    Unreliable,
}

/// Traffic counters for one connection.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LinkStats {
    pub packets_sent: u64,
    pub packets_received: u64,
    pub bytes_sent: u64,
    pub bytes_received: u64,
    /// Reliable fragments sent again after no acknowledgement.
    pub resent: u64,
    /// Unreliable messages that were not sent because they are larger than
    /// [`FRAGMENT`].
    pub refused: u64,
    /// Messages delivered to the application.
    pub delivered: u64,
    /// Smoothed round trip, milliseconds (0 until measured).
    pub rtt_ms: f64,
    /// Bytes sent over the last full second.
    pub send_rate: u64,
    /// Bytes received over the last full second.
    pub receive_rate: u64,
    /// Reliable fragments not yet acknowledged, those that wait to be sent
    /// included.
    pub unacked: usize,
    /// Most reliable bytes on their way at once, as the line allows now.
    pub send_window: usize,
}

struct Pending {
    channel: u8,
    payload: Vec<u8>,
    sent_at: Option<u64>,
    arrived: bool,
}

impl Pending {
    /// Bytes in a packet, with the frame's header.
    fn size(&self) -> usize {
        5 + self.payload.len()
    }
    /// Bytes in memory.
    fn weight(&self) -> usize {
        size_of::<Self>() + self.payload.len()
    }
}

struct Sent {
    at: u64,
    reliable: Vec<u16>,
    arrived: bool,
}

/// Whether `a` is newer than `b`, though the numbers start over.
fn newer(a: u16, b: u16) -> bool {
    a != b && a.wrapping_sub(b) < 0x8000
}

/// The packets that came lately, by numbers that never start over.
pub(crate) struct Seen {
    latest: u64,
    bits: [u64; REMEMBERED as usize / 64],
}

impl Seen {
    /// `latest` counts as gone by; the first packet has a later number.
    pub fn after(latest: u64) -> Self {
        Self {
            latest,
            bits: [0; _],
        }
    }
    fn slot(number: u64) -> (usize, u64) {
        let bit = number % REMEMBERED;
        ((bit / 64) as usize, 1 << (bit % 64))
    }
    fn is_forgotten(&self, number: u64) -> bool {
        self.latest
            .checked_sub(REMEMBERED)
            .is_some_and(|gone| number <= gone)
    }
    fn has(&self, number: u64) -> bool {
        let (word, bit) = Self::slot(number);
        number <= self.latest && !self.is_forgotten(number) && self.bits[word] & bit != 0
    }
    /// Whether this packet can't be told from one that came before.
    pub fn is_old(&self, number: u64) -> bool {
        self.is_forgotten(number) || self.has(number)
    }
    /// Notes `number`; false if it came before.
    pub fn add(&mut self, number: u64) -> bool {
        if number > self.latest {
            for k in 0..(number - self.latest).min(REMEMBERED) {
                let (word, bit) = Self::slot(number - k);
                self.bits[word] &= !bit;
            }
            self.latest = number;
        }
        if self.has(number) {
            return false;
        }
        if !self.is_forgotten(number) {
            let (word, bit) = Self::slot(number);
            self.bits[word] |= bit;
        }
        true
    }
    /// The whole of a number of which a packet has the lower half: the one
    /// nearest to the latest.
    fn whole(&self, seq: u16) -> u64 {
        let ahead = seq.wrapping_sub(self.latest as u16).cast_signed();
        self.latest.wrapping_add_signed(ahead.into())
    }
}

/// A reliable fragment that came before the one it has to wait for.
struct Early {
    channel: u8,
    payload: Vec<u8>,
    encrypted: bool,
}

/// A whole message.
pub(crate) struct Delivered {
    pub channel: u8,
    pub payload: Vec<u8>,
    /// All of it came encrypted.
    pub encrypted: bool,
}

/// Reliability state of one connection.
pub(crate) struct Link {
    next_seq: u16,
    /// Most bytes of frames in one packet.
    room: usize,
    seen: Seen,
    /// Packets that came and are not acknowledged yet.
    owed: Vec<u64>,
    /// Fragment ID of the first of `pending`; the others follow it.
    first_pending: u16,
    pending: VecDeque<Pending>,
    /// What those of `pending` that did not arrive yet weigh together, and
    /// how much they may.
    backlog: usize,
    max_backlog: usize,
    unreliable: VecDeque<Vec<u8>>,
    /// The last packets, up to `next_seq`.
    sent: VecDeque<Sent>,
    /// Most the send window may grow to.
    max_window: usize,
    /// Up to here the window doubles each round trip, then it grows slowly.
    steady: usize,
    /// More was waiting than the window let through.
    held_back: bool,
    /// Bytes lost since `lost_since`, which may be a little ahead.
    lost: usize,
    lost_since: u64,
    max_message: usize,
    /// A message was larger than `max_message`: the connection must end.
    too_large: bool,
    expected: u16,
    out_of_order: BTreeMap<u16, Early>,
    assembling: Vec<u8>,
    /// Whether all of `assembling` came encrypted.
    all_encrypted: bool,
    /// Whether to resend (off over a reliable transport such as TCP).
    pub resend: bool,
    pub stats: LinkStats,
    window_start: u64,
    window_sent: u64,
    window_received: u64,
    pub last_received: u64,
    pub last_sent: u64,
}

impl Link {
    pub fn new(now: u64, config: &EndpointConfig) -> Self {
        let max_window = config
            .send_window
            .clamp(SMALL_WINDOW, MAX_FLYING * FRAGMENT);
        Self {
            next_seq: 0,
            room: MAX_PACKET - HEADER,
            // Before the first packet, so acknowledging it says nothing.
            seen: Seen::after(u16::MAX.into()),
            owed: Vec::new(),
            first_pending: 0,
            pending: VecDeque::new(),
            backlog: 0,
            max_backlog: config.max_backlog,
            unreliable: VecDeque::new(),
            sent: VecDeque::new(),
            max_window,
            steady: max_window,
            held_back: false,
            lost: 0,
            lost_since: now,
            max_message: config.max_message,
            too_large: false,
            expected: 0,
            out_of_order: BTreeMap::new(),
            assembling: Vec::new(),
            all_encrypted: true,
            resend: config.resend,
            stats: LinkStats {
                send_window: SMALL_WINDOW,
                ..LinkStats::default()
            },
            window_start: now,
            window_sent: 0,
            window_received: 0,
            last_received: now,
            last_sent: now,
        }
    }

    /// Leaves `bytes` of each packet to the endpoint.
    pub fn leave_room(&mut self, bytes: usize) {
        self.room = MAX_PACKET - HEADER - bytes;
    }

    /// Queues an application message (`channel` is the frame's channel id).
    pub fn queue(&mut self, kind: Channel, channel: u8, payload: &[u8]) {
        match kind {
            Channel::Reliable if payload.len() > self.max_message => self.too_large = true,
            Channel::Reliable => {
                let mut chunks = payload.chunks(FRAGMENT).peekable();
                if payload.is_empty() {
                    self.push_reliable(channel, Vec::new());
                }
                while let Some(chunk) = chunks.next() {
                    let flag = if chunks.peek().is_some() { MORE } else { 0 };
                    self.push_reliable(channel | flag, chunk.to_vec());
                }
            }
            // A part of it would be taken for the whole.
            Channel::Unreliable if payload.len() > FRAGMENT => self.stats.refused += 1,
            Channel::Unreliable => {
                let mut frame = vec![channel | UNRELIABLE_BIT];
                frame.extend_from_slice(payload);
                self.unreliable.push_back(frame);
            }
        }
    }

    fn push_reliable(&mut self, channel: u8, payload: Vec<u8>) {
        let pending = Pending {
            channel,
            payload,
            sent_at: None,
            arrived: false,
        };
        self.stats.unacked += 1;
        self.backlog += pending.weight();
        self.pending.push_back(pending);
    }

    fn resend_after(&self) -> u64 {
        if self.stats.rtt_ms == 0.0 {
            return 250;
        }
        ((self.stats.rtt_ms * 1.5) as u64).clamp(40, 1000)
    }

    /// The fragments to send now, as places in `pending`, last one first:
    /// lost ones and new ones, as many as the window has room for.
    fn due(&mut self, now: u64) -> Vec<usize> {
        let resend_after = self.resend_after();
        let lost = |p: &Pending, at: u64| self.resend && !p.arrived && now >= at + resend_after;
        let (mut flying, mut gone) = (0, 0);
        for p in &self.pending {
            match p.sent_at {
                None => break,
                Some(at) if lost(p, at) => gone += p.size(),
                Some(_) if p.arrived => {}
                Some(_) => flying += p.size(),
            }
        }
        if now >= self.lost_since + resend_after {
            self.lost = 0;
            self.lost_since = now;
        }
        if now >= self.lost_since {
            self.lost += gone;
        }
        // A few lost packets are the line's nature; a tenth of them means
        // that it is full.
        if self.lost > self.stats.send_window / 10 {
            self.stats.send_window = (self.stats.send_window / 2).max(SMALL_WINDOW);
            self.steady = self.stats.send_window;
            // Once for all that a full line drops together.
            self.lost = 0;
            self.lost_since = now + resend_after;
        }
        self.held_back = false;
        let mut due = Vec::new();
        // Oldest first, so a reliable stream never stalls behind newer data.
        for (i, p) in self.pending.iter().enumerate().take(MAX_FLYING) {
            if p.sent_at.is_some_and(|at| !lost(p, at)) {
                continue;
            }
            flying += p.size();
            if flying > self.stats.send_window {
                self.held_back = true;
                break;
            }
            due.push(i);
        }
        due.reverse();
        due
    }

    /// The next acknowledgement: a packet, and which of the 32 before it
    /// came. Without any owed, the latest again.
    fn next_ack(&mut self) -> (u16, u32) {
        let ack = self.owed.pop().unwrap_or(self.seen.latest);
        while let Some(seq) = self.owed.last()
            && (*seq == ack || (ack - seq <= 32 && self.seen.has(*seq)))
        {
            self.owed.pop();
        }
        let came = |k: &u64| self.seen.has(ack - (k + 1));
        let bits = (0..32).filter(came).fold(0, |bits, k| bits | 1 << k);
        (ack as u16, bits)
    }

    /// Builds the packets to send now, without the endpoint's header.
    pub fn flush(&mut self, now: u64, keepalive_ms: u64) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        let mut due = self.due(now);
        // Newest last, as `next_ack` takes them.
        self.owed.sort_unstable();
        loop {
            let mut body = Vec::with_capacity(MAX_PACKET);
            let mut reliable = Vec::new();
            while let Some(&i) = due.last() {
                let p = &self.pending[i];
                if body.len() + p.size() > self.room {
                    break;
                }
                let id = self.first_pending.wrapping_add(i as u16);
                let mut w = Writer(&mut body);
                w.u8(p.channel);
                w.u16(id);
                w.u16(p.payload.len() as u16);
                w.bytes(&p.payload);
                reliable.push(id);
                if p.sent_at.is_some() {
                    self.stats.resent += 1;
                }
                self.pending[i].sent_at = Some(now);
                due.pop();
            }
            while let Some(frame) = self.unreliable.front() {
                if body.len() + 2 + frame.len() > self.room {
                    break;
                }
                let frame = self.unreliable.pop_front().expect("front");
                let mut w = Writer(&mut body);
                w.u8(frame[0]);
                w.u16((frame.len() - 1) as u16);
                w.bytes(&frame[1..]);
            }
            let idle = now >= self.last_sent + keepalive_ms;
            if body.is_empty() && self.owed.is_empty() && !idle {
                break;
            }
            let seq = self.next_seq;
            let (ack, ack_bits) = self.next_ack();
            self.next_seq = self.next_seq.wrapping_add(1);
            let mut packet = Vec::with_capacity(8 + body.len());
            let mut w = Writer(&mut packet);
            w.u16(seq);
            w.u16(ack);
            w.u32(ack_bits);
            w.bytes(&body);
            self.sent.push_back(Sent {
                at: now,
                reliable,
                arrived: false,
            });
            self.last_sent = now;
            self.count_sent(now, packet.len());
            packets.push(packet);
            if due.is_empty() && self.unreliable.is_empty() && self.owed.is_empty() {
                break;
            }
        }
        self.forget_sent(now);
        packets
    }

    fn forget_sent(&mut self, now: u64) {
        while let Some(s) = self.sent.front()
            && (s.arrived || now > s.at + FORGET || self.sent.len() > MAX_FLYING)
        {
            let s = self.sent.pop_front().expect("front");
            // A transport that is reliable itself has brought it.
            if !self.resend && !s.arrived {
                self.arrived(&s.reliable);
            }
        }
    }

    /// Notes that these fragments are with the other side.
    fn arrived(&mut self, ids: &[u16]) {
        let mut bytes = 0;
        for id in ids {
            let place = usize::from(id.wrapping_sub(self.first_pending));
            if let Some(p) = self.pending.get_mut(place)
                && p.sent_at.is_some()
                && !p.arrived
            {
                bytes += p.size();
                self.backlog -= p.weight();
                p.arrived = true;
                p.payload = Vec::new();
                self.stats.unacked -= 1;
            }
        }
        while self.pending.front().is_some_and(|p| p.arrived) {
            self.pending.pop_front();
            self.first_pending = self.first_pending.wrapping_add(1);
        }
        // The line took all it was given, so try more.
        if self.held_back {
            let window = self.stats.send_window;
            let more = if window < self.steady {
                bytes
            } else {
                FRAGMENT * bytes / window
            };
            self.stats.send_window = (window + more).min(self.max_window);
        }
    }

    fn count_sent(&mut self, now: u64, bytes: usize) {
        self.roll_window(now);
        self.stats.packets_sent += 1;
        self.stats.bytes_sent += bytes as u64;
        self.window_sent += bytes as u64;
    }

    fn roll_window(&mut self, now: u64) {
        if now >= self.window_start + 1000 {
            self.stats.send_rate = self.window_sent;
            self.stats.receive_rate = self.window_received;
            self.window_sent = 0;
            self.window_received = 0;
            self.window_start = now;
        }
    }

    /// Reads a data packet body (after the endpoint header), which came
    /// `encrypted` or not; returns the messages that are whole now.
    pub fn receive(&mut self, now: u64, packet: &[u8], encrypted: bool) -> Option<Vec<Delivered>> {
        let mut r = Reader(packet);
        let seq = self.seen.whole(r.u16()?);
        let ack = r.u16()?;
        let ack_bits = r.u32()?;
        // All of it is read before anything is noted: a damaged packet
        // counts as lost.
        let mut frames = Vec::new();
        while !r.is_empty() {
            let channel = r.u8()?;
            let id = match channel & UNRELIABLE_BIT {
                0 => Some(r.u16()?),
                _ => None,
            };
            let len = usize::from(r.u16()?);
            if len > FRAGMENT || id.is_some_and(|id| self.too_early(id)) {
                return None;
            }
            frames.push((channel, id, r.take(len)?));
        }
        self.roll_window(now);
        self.stats.packets_received += 1;
        self.stats.bytes_received += packet.len() as u64;
        self.window_received += packet.len() as u64;
        self.last_received = now;
        // Their acks of our packets.
        for back in 0..=32u16 {
            if back == 0 || ack_bits & (1 << (back - 1)) != 0 {
                self.acknowledged(ack.wrapping_sub(back), now);
            }
        }
        self.forget_sent(now);
        self.owed.push(seq);
        let mut out = Vec::new();
        if !self.seen.add(seq) {
            return Some(out);
        }
        // An unreliable message may be about something that a reliable one in
        // the same packet tells of, so it comes after it.
        let mut unreliable = Vec::new();
        for (channel, id, payload) in frames {
            let Some(id) = id else {
                unreliable.push(Delivered {
                    channel: channel & 0x3f,
                    payload: payload.to_vec(),
                    encrypted,
                });
                self.stats.delivered += 1;
                continue;
            };
            if id == self.expected || newer(id, self.expected) {
                let frame = || Early {
                    channel,
                    payload: payload.to_vec(),
                    encrypted,
                };
                self.out_of_order.entry(id).or_insert_with(frame);
            }
        }
        while let Some(part) = self.out_of_order.remove(&self.expected) {
            self.expected = self.expected.wrapping_add(1);
            if self.assembling.len() + part.payload.len() > self.max_message {
                self.too_large = true;
                break;
            }
            self.assembling.extend_from_slice(&part.payload);
            self.all_encrypted &= part.encrypted;
            if part.channel & MORE == 0 {
                out.push(Delivered {
                    channel: part.channel & 0x3f,
                    payload: std::mem::take(&mut self.assembling),
                    encrypted: std::mem::replace(&mut self.all_encrypted, true),
                });
                self.stats.delivered += 1;
            }
        }
        out.extend(unreliable);
        Some(out)
    }

    /// Whether a fragment is further ahead than the other side may send.
    fn too_early(&self, id: u16) -> bool {
        newer(id, self.expected) && usize::from(id.wrapping_sub(self.expected)) >= MAX_FLYING
    }

    fn acknowledged(&mut self, seq: u16, now: u64) {
        let back = usize::from(self.next_seq.wrapping_sub(seq));
        let Some(place) = self.sent.len().checked_sub(back) else {
            return;
        };
        let Some(s) = self.sent.get_mut(place).filter(|s| !s.arrived) else {
            return;
        };
        s.arrived = true;
        let reliable = std::mem::take(&mut s.reliable);
        let sample = now.saturating_sub(s.at) as f64;
        self.stats.rtt_ms = if self.stats.rtt_ms == 0.0 {
            sample.max(0.001)
        } else {
            self.stats.rtt_ms * 0.875 + sample * 0.125
        };
        self.arrived(&reliable);
    }

    /// Why this connection has to end now, if it does.
    pub fn ended(&self, now: u64, timeout_ms: u64) -> Option<&'static str> {
        if self.too_large {
            Some("message too large")
        } else if self.backlog > self.max_backlog {
            Some("doesn't keep up")
        } else if now > self.last_received + timeout_ms {
            Some("timed out")
        } else {
            None
        }
    }
}

/// Marks a channel id as unreliable on the wire.
pub(crate) const UNRELIABLE_BIT: u8 = 0x40;
