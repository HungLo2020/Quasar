//! One connection's reliability layer: packet sequence numbers and acks,
//! a reliable ordered channel with fragmentation and resends, and an
//! unreliable channel.
use crate::wire::{Reader, Writer, newer};
use std::collections::{BTreeMap, VecDeque};

/// Largest payload of one frame; bigger reliable messages are split.
pub const FRAGMENT: usize = 1000;
/// Largest datagram the link builds.
pub const MAX_PACKET: usize = 1200;
const HEADER: usize = 2 + 1 + 1 + 2 + 2 + 4;
/// Frame channel byte: the message continues in the next fragment.
const MORE: u8 = 0x80;

/// A message channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Channel {
    /// Delivered once, in order, resent until acknowledged; any size.
    Reliable,
    /// Delivered at most once, possibly out of order or not at all; at most
    /// [`FRAGMENT`] bytes.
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
    /// Messages delivered to the application.
    pub delivered: u64,
    /// Smoothed round trip, milliseconds (0 until measured).
    pub rtt_ms: f64,
    /// Bytes sent over the last full second.
    pub send_rate: u64,
    /// Bytes received over the last full second.
    pub receive_rate: u64,
    /// Reliable fragments waiting for acknowledgement.
    pub unacked: usize,
}

struct Pending {
    id: u16,
    channel: u8,
    payload: Vec<u8>,
    sent_at: Option<u64>,
}

struct Sent {
    seq: u16,
    at: u64,
    reliable: Vec<u16>,
}

/// Reliability state of one connection.
pub(crate) struct Link {
    next_seq: u16,
    remote_seq: Option<u16>,
    remote_bits: u32,
    acks_owed: bool,
    next_reliable: u16,
    pending: VecDeque<Pending>,
    unreliable: VecDeque<Vec<u8>>,
    sent: VecDeque<Sent>,
    expected: u16,
    out_of_order: BTreeMap<u16, (u8, Vec<u8>)>,
    assembling: Vec<u8>,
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
    pub fn new(now: u64, resend: bool) -> Self {
        Self {
            next_seq: 0,
            remote_seq: None,
            remote_bits: 0,
            acks_owed: false,
            next_reliable: 0,
            pending: VecDeque::new(),
            unreliable: VecDeque::new(),
            sent: VecDeque::new(),
            expected: 0,
            out_of_order: BTreeMap::new(),
            assembling: Vec::new(),
            resend,
            stats: LinkStats::default(),
            window_start: now,
            window_sent: 0,
            window_received: 0,
            last_received: now,
            last_sent: now,
        }
    }

    /// Queues an application message (`channel` is the frame's channel id).
    pub fn queue(&mut self, kind: Channel, channel: u8, payload: &[u8]) {
        match kind {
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
            Channel::Unreliable => {
                let mut frame = vec![channel | UNRELIABLE_BIT];
                frame.extend_from_slice(&payload[..payload.len().min(FRAGMENT)]);
                self.unreliable.push_back(frame);
            }
        }
    }

    fn push_reliable(&mut self, channel: u8, payload: Vec<u8>) {
        let id = self.next_reliable;
        self.next_reliable = self.next_reliable.wrapping_add(1);
        self.pending.push_back(Pending {
            id,
            channel,
            payload,
            sent_at: None,
        });
    }

    fn resend_after(&self) -> u64 {
        ((self.stats.rtt_ms * 1.5) as u64).clamp(40, 1000)
    }

    /// Builds the datagrams to send now (each starts with the data header;
    /// `flags` is left 0 for the endpoint to fill).
    pub fn flush(&mut self, now: u64, keepalive_ms: u64) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        let resend_after = self.resend_after();
        // Oldest unacknowledged first, so a reliable stream never stalls
        // behind newer data.
        let mut due: Vec<usize> = self
            .pending
            .iter()
            .enumerate()
            .filter(|(_, p)| match p.sent_at {
                None => true,
                Some(at) => self.resend && now >= at + resend_after,
            })
            .map(|(i, _)| i)
            .collect();
        due.reverse();
        loop {
            let mut body = Vec::with_capacity(MAX_PACKET);
            let mut reliable = Vec::new();
            while let Some(&i) = due.last() {
                let p = &self.pending[i];
                if HEADER + body.len() + 5 + p.payload.len() > MAX_PACKET {
                    break;
                }
                let mut w = Writer(&mut body);
                w.u8(p.channel);
                w.u16(p.id);
                w.u16(p.payload.len() as u16);
                w.bytes(&p.payload);
                reliable.push(p.id);
                if p.sent_at.is_some() {
                    self.stats.resent += 1;
                }
                self.pending[i].sent_at = Some(now);
                due.pop();
            }
            while let Some(frame) = self.unreliable.front() {
                if HEADER + body.len() + 2 + frame.len() > MAX_PACKET {
                    break;
                }
                let frame = self.unreliable.pop_front().expect("front");
                let mut w = Writer(&mut body);
                w.u8(frame[0]);
                w.u16((frame.len() - 1) as u16);
                w.bytes(&frame[1..]);
            }
            let idle = now >= self.last_sent + keepalive_ms;
            if body.is_empty() && !self.acks_owed && !idle {
                break;
            }
            let seq = self.next_seq;
            self.next_seq = self.next_seq.wrapping_add(1);
            let mut packet = Vec::with_capacity(HEADER + body.len());
            let mut w = Writer(&mut packet);
            w.u16(seq);
            w.u16(self.remote_seq.unwrap_or(0));
            w.u32(if self.remote_seq.is_some() {
                self.remote_bits
            } else {
                0
            });
            w.bytes(&body);
            self.sent.push_back(Sent {
                seq,
                at: now,
                reliable,
            });
            while self.sent.len() > 512 {
                self.sent.pop_front();
            }
            self.acks_owed = false;
            self.last_sent = now;
            self.count_sent(now, packet.len());
            packets.push(packet);
            if due.is_empty() && self.unreliable.is_empty() {
                break;
            }
        }
        self.stats.unacked = self.pending.len();
        packets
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

    /// Reads a data packet body (after the endpoint header); returns the
    /// delivered messages as `(channel, payload)`.
    pub fn receive(&mut self, now: u64, packet: &[u8]) -> Option<Vec<(u8, Vec<u8>)>> {
        let mut r = Reader(packet);
        let seq = r.u16()?;
        let ack = r.u16()?;
        let ack_bits = r.u32()?;
        self.roll_window(now);
        self.stats.packets_received += 1;
        self.stats.bytes_received += packet.len() as u64;
        self.window_received += packet.len() as u64;
        self.last_received = now;
        // Record the remote sequence for our acks.
        match self.remote_seq {
            None => {
                self.remote_seq = Some(seq);
                self.remote_bits = 0;
            }
            Some(latest) if newer(seq, latest) => {
                let shift = seq.wrapping_sub(latest) as u32;
                self.remote_bits = if shift >= 32 {
                    0
                } else {
                    (self.remote_bits << shift) | (1 << (shift - 1))
                };
                self.remote_seq = Some(seq);
            }
            Some(latest) => {
                let back = latest.wrapping_sub(seq) as u32;
                if back == 0 {
                    // Duplicate of the latest packet.
                } else if back <= 32 {
                    self.remote_bits |= 1 << (back - 1);
                }
            }
        }
        self.acks_owed = true;
        // Their acks of our packets.
        let mut acked = Vec::new();
        self.sent.retain(|s| {
            let back = ack.wrapping_sub(s.seq) as u32;
            let hit =
                s.seq == ack || ((1..=32).contains(&back) && ack_bits & (1 << (back - 1)) != 0);
            if hit {
                acked.push((s.at, s.reliable.clone()));
            }
            !hit
        });
        for (at, ids) in acked {
            let sample = now.saturating_sub(at) as f64;
            self.stats.rtt_ms = if self.stats.rtt_ms == 0.0 {
                sample.max(0.001)
            } else {
                self.stats.rtt_ms * 0.875 + sample * 0.125
            };
            self.pending.retain(|p| !ids.contains(&p.id));
        }
        self.stats.unacked = self.pending.len();
        // Frames.
        let mut out = Vec::new();
        while !r.is_empty() {
            let channel = r.u8()?;
            if channel & UNRELIABLE_BIT != 0 {
                let len = r.u16()? as usize;
                out.push((channel & 0x3f, r.take(len)?.to_vec()));
                self.stats.delivered += 1;
                continue;
            }
            let id = r.u16()?;
            let len = r.u16()? as usize;
            let payload = r.take(len)?.to_vec();
            if id == self.expected || newer(id, self.expected) {
                self.out_of_order.entry(id).or_insert((channel, payload));
            }
        }
        while let Some((channel, payload)) = self.out_of_order.remove(&self.expected) {
            self.expected = self.expected.wrapping_add(1);
            self.assembling.extend_from_slice(&payload);
            if channel & MORE == 0 {
                out.push((channel & 0x3f, std::mem::take(&mut self.assembling)));
                self.stats.delivered += 1;
            }
        }
        Some(out)
    }
}

/// Marks a channel id as unreliable on the wire.
pub(crate) const UNRELIABLE_BIT: u8 = 0x40;
