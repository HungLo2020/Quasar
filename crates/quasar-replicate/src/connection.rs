//! What a [`StreamConnection`] and a [`PacketLink`] have in common.
use crate::stream::{PacketLink, StreamConfig, StreamConnection, StreamError, StreamStats};
use crate::wait::{WaitStream, Waker, Woken};
use std::io;
use std::time::Duration;

/// A connection that carries whole packets in order: a
/// [`StreamConnection`] to another machine or a [`PacketLink`] inside the
/// process. A [`StreamDriver`](crate::StreamDriver) runs either, and code
/// that is generic over this works on both:
///
/// ```
/// use quasar_replicate::Connection;
///
/// /// Answers pings; the game gets the rest.
/// fn handle<C: Connection>(connection: &mut C, _: C::Stage, packet: Vec<u8>) -> Option<Vec<u8>> {
///     if packet != b"ping" {
///         return Some(packet);
///     }
///     // Failing means it closed, which the game hears about anyway.
///     let _ = connection.send(b"pong");
///     None
/// }
/// ```
///
/// Times are in ms on a clock that only moves forward.
pub trait Connection: Send + 'static {
    /// The game's connection stages.
    type Stage: Copy + Send + 'static;

    /// The current stage.
    fn stage(&self) -> Self::Stage;
    /// Moves to `stage`; packets taken from now on carry it.
    fn set_stage(&mut self, stage: Self::Stage);

    /// Sends a packet, with those buffered before it. Returns its number.
    fn send(&mut self, packet: &[u8]) -> io::Result<u64> {
        let number = self.send_buffered(packet)?;
        self.mark_flush();
        Ok(number)
    }
    /// Holds a packet until [`mark_flush`](Self::mark_flush) or the next
    /// [`send`](Self::send). Returns its number.
    fn send_buffered(&mut self, packet: &[u8]) -> io::Result<u64>;
    /// Lets everything held so far go.
    fn mark_flush(&mut self);
    /// Writes what may go, as far as the transport takes it now.
    fn flush(&mut self, now: u64);
    /// Packets held by [`send_buffered`](Self::send_buffered).
    fn buffered(&self) -> u64;
    /// The number of the last packet sent (0 before the first).
    fn sent(&self) -> u64;
    /// The highest number that arrived at the transport (a stream) or was
    /// taken by the other end (a link).
    fn written(&self) -> u64;
    /// Whether closing now would lose nothing that was flushed.
    fn can_close(&self) -> bool;

    /// Writes, reads and looks at the idle timeout.
    fn update(&mut self, now: u64, config: &StreamConfig);
    /// The next packet that has arrived.
    #[allow(clippy::type_complexity)]
    fn try_next_packet(&mut self) -> Result<Option<(Self::Stage, Vec<u8>)>, StreamError>;
    /// Whether packets are still on their way although it closed.
    fn arriving(&self) -> bool {
        false
    }

    /// Ends this connection's [`wait`](Self::wait) from any thread.
    fn waker(&mut self) -> io::Result<Waker>;
    /// Sleeps until there is something to do, the waker is used or
    /// `timeout` passes. Without `receive`, packets that arrive are nothing
    /// to do, as nobody will take them now.
    fn wait(
        &mut self,
        config: &StreamConfig,
        receive: bool,
        timeout: Option<Duration>,
    ) -> io::Result<Woken>;

    /// A driver takes over, with a clock of its own that starts at 0 now.
    fn start(&mut self) {}
    /// The other end counts as heard from at `now`.
    fn heard(&mut self, now: u64) {
        let _ = now;
    }
    /// When [`update`](Self::update) starts to close it for its silence,
    /// if ever.
    fn idle_from(&self, config: &StreamConfig) -> Option<u64> {
        let _ = config;
        None
    }

    /// Closes the connection with a reason.
    fn close(&mut self, reason: String);
    /// Why it closed, once it has.
    fn closed(&self) -> Option<String>;
    /// Whether it is open.
    fn is_open(&self) -> bool {
        self.closed().is_none()
    }
    /// Traffic counters.
    fn stats(&self) -> StreamStats;
}

impl<S, St> Connection for StreamConnection<S, St>
where
    S: WaitStream + 'static,
    St: Copy + Send + 'static,
{
    type Stage = St;

    fn stage(&self) -> St {
        self.stage()
    }
    fn set_stage(&mut self, stage: St) {
        self.set_stage(stage);
    }
    fn send(&mut self, packet: &[u8]) -> io::Result<u64> {
        self.send(packet)
    }
    fn send_buffered(&mut self, packet: &[u8]) -> io::Result<u64> {
        self.send_buffered(packet)
    }
    fn mark_flush(&mut self) {
        self.mark_flush();
    }
    fn flush(&mut self, now: u64) {
        self.flush(now);
    }
    fn buffered(&self) -> u64 {
        self.buffered()
    }
    fn sent(&self) -> u64 {
        self.sent()
    }
    fn written(&self) -> u64 {
        self.written()
    }
    fn can_close(&self) -> bool {
        self.sent() == self.written() + self.buffered()
    }
    fn update(&mut self, now: u64, config: &StreamConfig) {
        self.update(now, config);
    }
    fn try_next_packet(&mut self) -> Result<Option<(St, Vec<u8>)>, StreamError> {
        self.try_next_packet()
    }
    fn waker(&mut self) -> io::Result<Waker> {
        self.waker()
    }
    fn wait(
        &mut self,
        config: &StreamConfig,
        _receive: bool,
        timeout: Option<Duration>,
    ) -> io::Result<Woken> {
        // Not taking packets ends in a full read buffer, which ends the
        // interest in reading by itself.
        self.wait(config, timeout)
    }
    fn start(&mut self) {
        self.restart_clock();
    }
    fn heard(&mut self, now: u64) {
        self.heard(now);
    }
    fn idle_from(&self, config: &StreamConfig) -> Option<u64> {
        self.idle_from(config)
    }
    fn close(&mut self, reason: String) {
        self.close(reason);
    }
    fn closed(&self) -> Option<String> {
        self.closed().map(str::to_owned)
    }
    fn is_open(&self) -> bool {
        self.is_open()
    }
    fn stats(&self) -> StreamStats {
        self.stats()
    }
}

/// Nothing here fails to decode, times out or needs writing.
impl<St: Copy + Send + 'static> Connection for PacketLink<St> {
    type Stage = St;

    fn stage(&self) -> St {
        self.stage()
    }
    fn set_stage(&mut self, stage: St) {
        self.set_stage(stage);
    }
    fn send(&mut self, packet: &[u8]) -> io::Result<u64> {
        self.send(packet)
    }
    fn send_buffered(&mut self, packet: &[u8]) -> io::Result<u64> {
        self.send_buffered(packet)
    }
    fn mark_flush(&mut self) {
        self.mark_flush();
    }
    fn flush(&mut self, _now: u64) {}
    fn buffered(&self) -> u64 {
        self.buffered()
    }
    fn sent(&self) -> u64 {
        self.sent()
    }
    fn written(&self) -> u64 {
        self.written()
    }
    fn can_close(&self) -> bool {
        // The other end still gets what is on its way.
        true
    }
    fn update(&mut self, now: u64, _config: &StreamConfig) {
        self.update(now);
    }
    fn try_next_packet(&mut self) -> Result<Option<(St, Vec<u8>)>, StreamError> {
        self.try_next_packet()
    }
    fn arriving(&self) -> bool {
        self.incoming() > 0
    }
    fn waker(&mut self) -> io::Result<Waker> {
        Ok(PacketLink::waker(self))
    }
    fn wait(
        &mut self,
        _config: &StreamConfig,
        receive: bool,
        timeout: Option<Duration>,
    ) -> io::Result<Woken> {
        self.wait_for(receive, timeout)
    }
    fn start(&mut self) {
        self.use_real_time();
        self.report_written();
    }
    fn close(&mut self, reason: String) {
        self.close(reason);
    }
    fn closed(&self) -> Option<String> {
        self.closed()
    }
    fn is_open(&self) -> bool {
        self.is_open()
    }
    fn stats(&self) -> StreamStats {
        self.stats()
    }
}
