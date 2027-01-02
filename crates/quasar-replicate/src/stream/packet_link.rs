//! Two ends in one process that hand over whole packets.
use super::{StreamError, StreamStats};
use crate::wait::{Teller, WaitGroup, Waiter, Waker, Woken};
use std::collections::VecDeque;
use std::io;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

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
    /// What `packets` hold together.
    bytes: usize,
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
/// [`StreamConnection`](super::StreamConnection), carrying whole packets
/// with no framing, packet transform or cipher.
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
    held_bytes: usize,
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
        held_bytes: 0,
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

    /// Like [`StreamConnection::send_buffered`](super::StreamConnection::send_buffered):
    /// numbers the packet now but holds it until [`mark_flush`](Self::mark_flush) or the next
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
        self.held_bytes += packet.len();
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
        shared.directions[self.side].bytes += std::mem::take(&mut self.held_bytes);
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
            {
                let shared = self.lock();
                let sending = &shared.directions[self.side];
                if sending.report && sending.delivered != self.reported {
                    let taken = sending.delivered;
                    drop(shared);
                    self.reported = taken;
                    return Ok(Woken::Ready);
                }
                if shared.closed.is_some() && !receive {
                    return Ok(Woken::Ready);
                }
            }
            let arrives = match receive {
                true => self.next_news(started),
                false => None,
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

    /// How long after `started` there is something to do at this end: the
    /// next packet has arrived or, after the last, the link is closed.
    /// `started` is when the wait began, with this end's clock set just
    /// before.
    pub(crate) fn next_news(&self, started: Instant) -> Option<Duration> {
        let shared = self.lock();
        match shared.directions[1 - self.side].packets.front() {
            Some(first) if self.real_time => Some(first.arrives.saturating_duration_since(started)),
            Some(first) => Some(Duration::from_millis(first.due.saturating_sub(self.now))),
            None => shared.closed.is_some().then_some(Duration::ZERO),
        }
    }

    /// See [`Waiter::join`].
    pub(crate) fn join(&mut self, group: &WaitGroup, key: usize) -> io::Result<()> {
        self.waiter.join(group, key, true, false)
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
        incoming.bytes -= packet.bytes.len();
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
    /// decode), for code shared with [`StreamConnection`](super::StreamConnection).
    pub fn try_next_packet(&mut self) -> Result<Option<(St, Vec<u8>)>, StreamError> {
        Ok(self.next_packet())
    }

    /// Packets waiting for this end, arrived or not.
    pub fn incoming(&self) -> usize {
        self.lock().directions[1 - self.side].packets.len()
    }

    /// Payload counters (no wire overhead). `write_backlog` is what this end
    /// sent and the other hasn't taken, held packets included; a link has no
    /// limit, so look at it before sending much. `read_backlog` is what waits
    /// for this end, arrived or not.
    pub fn stats(&self) -> StreamStats {
        let shared = self.lock();
        StreamStats {
            write_backlog: shared.directions[self.side].bytes + self.held_bytes,
            read_backlog: shared.directions[1 - self.side].bytes,
            ..self.stats
        }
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
