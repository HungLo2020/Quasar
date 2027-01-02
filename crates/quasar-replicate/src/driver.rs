//! A [`Connection`] on a thread of its own.
use crate::connection::Connection;
use crate::stream::{StreamConfig, StreamError, StreamStats};
use crate::wait::Waker;
use std::collections::VecDeque;
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Settings of a [`StreamDriver`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriverConfig {
    /// The thread's name.
    pub name: String,
    /// The connection's limits and idle timeout. A
    /// [`PacketLink`](crate::PacketLink) has none.
    pub stream: StreamConfig,
    /// Packets that may wait for the game. Past this the thread stops
    /// decoding, and once its read buffer is full too, the transport slows
    /// the other end down.
    pub max_waiting: usize,
    /// The same limit in bytes, as the packets came out of the connection
    /// (decompressed, before the function of
    /// [`spawn_with`](StreamDriver::spawn_with) made something else of
    /// them). One packet may go past it.
    pub max_waiting_bytes: usize,
    /// How long [`StreamDriver::close`] keeps trying to write what was
    /// sent before it.
    pub close_timeout: Duration,
}

impl Default for DriverConfig {
    fn default() -> Self {
        Self {
            name: "quasar-connection".into(),
            stream: StreamConfig::default(),
            max_waiting: 4096,
            max_waiting_bytes: usize::MAX,
            close_timeout: Duration::from_secs(1),
        }
    }
}

/// Runs on the connection's thread.
type Job<C> = Box<dyn FnOnce(&mut C) + Send>;

enum Command<C: Connection> {
    Send(Vec<u8>),
    SendBuffered(Vec<u8>),
    MarkFlush,
    Run(Job<C>),
    Close(String),
}

struct Queue<C: Connection> {
    commands: Vec<Command<C>>,
    /// Packets sent through the handle.
    sent: u64,
}

struct Inbox<St, P> {
    /// Each with its size as it was received.
    packets: VecDeque<(St, P, usize)>,
    /// The sum of those sizes.
    bytes: usize,
    /// The packet that could not be decoded, after `packets`.
    error: Option<StreamError>,
    /// The thread has stopped decoding until there is room.
    stalled: bool,
    closed: Option<String>,
    written: u64,
    stats: StreamStats,
}

struct Shared<C: Connection, P> {
    queue: Mutex<Queue<C>>,
    /// Whether `queue` has commands, to look at between packets.
    waiting: AtomicBool,
    /// Bytes of the packets sent through the handle and not yet written.
    /// Goes down only with `inbox` locked.
    unwritten: AtomicUsize,
    inbox: Mutex<Inbox<C::Stage, P>>,
    /// Something new in `inbox` for [`StreamDriver::wait`].
    news: Condvar,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the thread may hand over another packet.
fn has_room<St, P>(inbox: &Inbox<St, P>, max: usize, max_bytes: usize) -> bool {
    inbox.packets.len() < max.max(1) && inbox.bytes < max_bytes.max(1)
}

/// A connection that runs on a named thread of its own, and the
/// handle to it. The thread reads, decodes and writes at once, however long
/// the game's frame takes, and sleeps while there is nothing to do.
///
/// Received packets come out of [`next_packet`](Self::next_packet) in order.
/// What the game sends or changes through the handle happens on the thread
/// in the order of the calls. No call here waits for the network.
///
/// A packet that changes how the next one is read (compression or
/// encryption starts here) has to be handled on the thread, before the
/// next one is decoded: give [`spawn_with`](Self::spawn_with) a function
/// that does it. The same function can do the heavy part of handling a
/// packet, such as decoding a chunk.
///
/// It runs a [`StreamConnection`](crate::StreamConnection) as well as a
/// [`PacketLink`](crate::PacketLink), so a game can treat its own listen
/// server like a remote one. See [`Connection`] for a function that handles
/// the packets of both.
///
/// A producer that is faster than the network or the other end looks at
/// [`unwritten_bytes`](Self::unwritten_bytes) before it sends more. Nothing
/// is refused here, so what must go out always can.
///
/// Dropping the handle closes the connection like [`close`](Self::close),
/// without waiting for it.
pub struct StreamDriver<C: Connection, P = Vec<u8>> {
    shared: Arc<Shared<C, P>>,
    waker: Waker,
    max_waiting: usize,
    max_waiting_bytes: usize,
    thread: Option<JoinHandle<()>>,
}

impl<C> StreamDriver<C>
where
    C: Connection,
{
    /// Runs `connection` on a new thread. The handle gives out packets as
    /// they are.
    pub fn spawn(connection: C, config: DriverConfig) -> io::Result<Self> {
        Self::spawn_with(connection, config, |_, _, packet| Some(packet))
    }
}

impl<C, P> StreamDriver<C, P>
where
    C: Connection,
    P: Send + 'static,
{
    /// Runs `connection` on a new thread, which calls
    /// `handle(connection, stage, packet)` for each packet. The game gets
    /// what it returns; `None` keeps the packet from the game.
    ///
    /// `handle` may change the connection (stage, ciphers, packet
    /// transform), send and close: changes apply from exactly the next
    /// packet.
    pub fn spawn_with(
        mut connection: C,
        config: DriverConfig,
        handle: impl FnMut(&mut C, C::Stage, Vec<u8>) -> Option<P> + Send + 'static,
    ) -> io::Result<Self> {
        let waker = connection.waker()?;
        connection.start();
        let shared = Arc::new(Shared {
            queue: Mutex::new(Queue {
                commands: Vec::new(),
                sent: 0,
            }),
            waiting: AtomicBool::new(false),
            unwritten: AtomicUsize::new(0),
            inbox: Mutex::new(Inbox {
                packets: VecDeque::new(),
                bytes: 0,
                error: None,
                stalled: false,
                closed: None,
                written: 0,
                stats: connection.stats(),
            }),
            news: Condvar::new(),
        });
        let max_waiting = config.max_waiting.max(1);
        let max_waiting_bytes = config.max_waiting_bytes;
        let thread = std::thread::Builder::new().name(config.name.clone());
        let runner = Runner {
            sent: 0,
            unwritten: VecDeque::new(),
            closing: None,
            failed: false,
            stalled: false,
            started: Instant::now(),
            shared: shared.clone(),
            connection,
            config,
            handle,
        };
        let thread = thread.spawn(move || runner.run())?;
        Ok(Self {
            shared,
            waker,
            max_waiting,
            max_waiting_bytes,
            thread: Some(thread),
        })
    }

    fn command(&self, command: Command<C>) -> io::Result<u64> {
        if lock(&self.shared.inbox).closed.is_some() {
            return Err(io::ErrorKind::NotConnected.into());
        }
        let mut queue = lock(&self.shared.queue);
        if let Command::Send(packet) | Command::SendBuffered(packet) = &command {
            queue.sent += 1;
            self.shared
                .unwritten
                .fetch_add(packet.len(), Ordering::Relaxed);
        }
        queue.commands.push(command);
        let sent = queue.sent;
        self.shared.waiting.store(true, Ordering::Release);
        drop(queue);
        self.waker.wake();
        Ok(sent)
    }

    /// Sends a packet, like [`Connection::send`]. Returns its number
    /// among those sent through this handle (1, 2, ...; see
    /// [`written`](Self::written)). A packet that can't be encoded (too
    /// large) closes the connection, since the thread can't answer here.
    pub fn send(&self, packet: impl Into<Vec<u8>>) -> io::Result<u64> {
        self.command(Command::Send(packet.into()))
    }

    /// Queues a packet behind the flush barrier, like
    /// [`Connection::send_buffered`].
    pub fn send_buffered(&self, packet: impl Into<Vec<u8>>) -> io::Result<u64> {
        self.command(Command::SendBuffered(packet.into()))
    }

    /// Makes everything queued so far writable
    /// ([`Connection::mark_flush`]).
    pub fn mark_flush(&self) -> io::Result<()> {
        self.command(Command::MarkFlush).map(drop)
    }

    /// Moves to `stage`; packets decoded from then on carry it.
    pub fn set_stage(&self, stage: C::Stage) -> io::Result<()> {
        self.run(move |connection| connection.set_stage(stage))
    }

    /// Runs `job` with the connection on its thread, after what was sent
    /// before and ahead of what is sent later: changes the outgoing cipher
    /// or the packet transform between two packets, sets socket options.
    pub fn run(&self, job: impl FnOnce(&mut C) + Send + 'static) -> io::Result<()> {
        self.command(Command::Run(Box::new(job))).map(drop)
    }

    /// Closes the connection once everything flushed before this is
    /// written, or [`DriverConfig::close_timeout`] passed. Packets that
    /// arrive until then still come out.
    pub fn close(&self, reason: impl Into<String>) {
        // Closed already is fine.
        let _ = self.command(Command::Close(reason.into()));
    }

    /// Closes the connection like [`close`](Self::close) and waits for the
    /// thread to end, so that a goodbye is out before the game exits.
    pub fn close_and_join(mut self, reason: impl Into<String>) {
        self.close(reason);
        if let Some(thread) = self.thread.take() {
            // The packets nobody takes any more must not hold it up.
            let _ = thread.join();
        }
    }

    /// The next packet and the stage it was decoded in, or `None` if none
    /// waits. A packet that can't be decoded closes the connection. Packets
    /// from before a close still come out.
    pub fn next_packet(&self) -> Option<(C::Stage, P)> {
        self.try_next_packet().unwrap_or_else(|error| {
            self.close(error.to_string());
            None
        })
    }

    /// Like [`next_packet`](Self::next_packet), but a packet that can't be
    /// decoded comes back as its error, once, and the connection stays open
    /// for sending: say why, then [`close`](Self::close). Nothing more is
    /// received after it.
    pub fn try_next_packet(&self) -> Result<Option<(C::Stage, P)>, StreamError> {
        let mut inbox = lock(&self.shared.inbox);
        let Some((stage, packet, size)) = inbox.packets.pop_front() else {
            return inbox.error.take().map_or(Ok(None), Err);
        };
        inbox.bytes -= size;
        // Half empty, so that it doesn't start and stop for every packet.
        let resume = inbox.stalled
            && inbox.packets.len() <= self.max_waiting / 2
            && inbox.bytes <= self.max_waiting_bytes / 2;
        if resume {
            inbox.stalled = false;
            drop(inbox);
            self.waker.wake();
        }
        Ok(Some((stage, packet)))
    }

    /// Sleeps until [`next_packet`](Self::next_packet) has something, the
    /// connection closed or `timeout` passed. Returns whether it was one of
    /// the first two. For a game's own threads, not for its frame.
    pub fn wait(&self, timeout: Duration) -> bool {
        let quiet = |inbox: &mut Inbox<C::Stage, P>| {
            inbox.packets.is_empty() && inbox.error.is_none() && inbox.closed.is_none()
        };
        let inbox = lock(&self.shared.inbox);
        let result = self.shared.news.wait_timeout_while(inbox, timeout, quiet);
        let (mut inbox, _) = result.unwrap_or_else(PoisonError::into_inner);
        !quiet(&mut inbox)
    }

    /// Packets waiting for [`next_packet`](Self::next_packet).
    pub fn waiting(&self) -> usize {
        lock(&self.shared.inbox).packets.len()
    }

    /// Bytes of the packets that wait, counted as in
    /// [`DriverConfig::max_waiting_bytes`].
    pub fn waiting_bytes(&self) -> usize {
        lock(&self.shared.inbox).bytes
    }

    /// Bytes of the packets sent through this handle and not yet
    /// [`written`](Self::written): those the thread hasn't come to, those
    /// behind the flush barrier and those the transport hasn't taken. On a
    /// [`PacketLink`](crate::PacketLink) they count until the other end takes
    /// them. Counted as handed to [`send`](Self::send).
    ///
    /// If you have much to send, such as a world, send the next part only
    /// while this is small, and the rest in a later frame. A stream closes
    /// when more than [`StreamConfig::max_write_buffer`] wait in it.
    pub fn unwritten_bytes(&self) -> usize {
        self.shared.unwritten.load(Ordering::Relaxed)
    }

    /// Sleeps until at most `max_bytes` are
    /// [unwritten](Self::unwritten_bytes), the connection closed or `timeout`
    /// passed. Returns whether it was one of the first two. For a thread that
    /// produces packets, not for the game's frame. Flush first: what is
    /// behind the flush barrier isn't written.
    pub fn wait_written(&self, max_bytes: usize, timeout: Duration) -> bool {
        let full = |inbox: &mut Inbox<C::Stage, P>| {
            inbox.closed.is_none() && self.unwritten_bytes() > max_bytes
        };
        let inbox = lock(&self.shared.inbox);
        let result = self.shared.news.wait_timeout_while(inbox, timeout, full);
        let (mut inbox, _) = result.unwrap_or_else(PoisonError::into_inner);
        !full(&mut inbox)
    }

    /// Why the connection closed, once it has and every packet was taken.
    pub fn closed(&self) -> Option<String> {
        let inbox = lock(&self.shared.inbox);
        if !inbox.packets.is_empty() || inbox.error.is_some() {
            return None;
        }
        inbox.closed.clone()
    }

    /// Whether the connection is open or has packets left.
    pub fn is_open(&self) -> bool {
        self.closed().is_none()
    }

    /// Packets sent through this handle.
    pub fn sent(&self) -> u64 {
        lock(&self.shared.queue).sent
    }

    /// The highest number from [`send`](Self::send) whose packet the stream
    /// has fully taken, like
    /// [`Connection::written`].
    pub fn written(&self) -> u64 {
        lock(&self.shared.inbox).written
    }

    /// Traffic counters, as of the thread's last round.
    pub fn stats(&self) -> StreamStats {
        lock(&self.shared.inbox).stats
    }
}

impl<C: Connection, P> Drop for StreamDriver<C, P> {
    fn drop(&mut self) {
        let mut queue = lock(&self.shared.queue);
        queue
            .commands
            .push(Command::Close("the game dropped the connection".into()));
        self.shared.waiting.store(true, Ordering::Release);
        drop(queue);
        self.waker.wake();
    }
}

/// The thread's side.
struct Runner<C: Connection, P, F> {
    shared: Arc<Shared<C, P>>,
    connection: C,
    config: DriverConfig,
    handle: F,
    started: Instant,
    /// Packets taken from the handle.
    sent: u64,
    /// (number in the connection, number in the handle, bytes) of packets
    /// not yet written.
    unwritten: VecDeque<(u64, u64, usize)>,
    /// Until when to write before closing, and the reason.
    closing: Option<(Instant, String)>,
    /// A packet could not be decoded: receive nothing more.
    failed: bool,
    /// Not decoding, as the game has enough packets to take.
    stalled: bool,
}

/// Reports the end of the thread also when the game's function panics.
struct Ending<C: Connection, P> {
    shared: Arc<Shared<C, P>>,
    reason: Option<String>,
}

impl<C: Connection, P> Drop for Ending<C, P> {
    fn drop(&mut self) {
        let reason = self.reason.take();
        let reason = reason.unwrap_or_else(|| "the connection's thread panicked".into());
        lock(&self.shared.inbox).closed = Some(reason);
        self.shared.news.notify_all();
        // Commands that came too late may hold things of the game's.
        let commands = std::mem::take(&mut lock(&self.shared.queue).commands);
        drop(commands);
    }
}

impl<C, P, F> Runner<C, P, F>
where
    C: Connection,
    F: FnMut(&mut C, C::Stage, Vec<u8>) -> Option<P>,
{
    fn run(mut self) {
        let mut ending = Ending {
            shared: self.shared.clone(),
            reason: None,
        };
        loop {
            self.take_commands();
            let now = self.now();
            if self.stalled {
                // Silence it asked for is no idle peer.
                self.connection.heard(now);
            }
            self.connection.update(now, &self.config.stream);
            let more = self.receive();
            // What the game's function sent goes out now too.
            self.connection.flush(now);
            self.close_if_due();
            self.publish();
            if more {
                continue;
            }
            if let Some(reason) = self.connection.closed() {
                let done = self.failed || self.closing.is_some();
                if done || !self.connection.arriving() {
                    ending.reason = Some(reason);
                    // Close the stream first: whoever sees the end may rely
                    // on it.
                    drop(self);
                    return;
                }
            }
            let timeout = self.timeout();
            if let Err(e) = self
                .connection
                .wait(&self.config.stream, !self.stalled, timeout)
            {
                self.connection.close(format!("io error: {e}"));
            }
        }
    }

    fn now(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn take_commands(&mut self) {
        if !self.shared.waiting.load(Ordering::Acquire) {
            return;
        }
        let commands = {
            let mut queue = lock(&self.shared.queue);
            self.shared.waiting.store(false, Ordering::Release);
            std::mem::take(&mut queue.commands)
        };
        for command in commands {
            if self.closing.is_some() {
                // What comes after a close is not sent.
                return;
            }
            let (result, size) = match command {
                Command::Send(packet) => (self.connection.send(&packet), packet.len()),
                Command::SendBuffered(packet) => {
                    (self.connection.send_buffered(&packet), packet.len())
                }
                Command::MarkFlush => {
                    self.connection.mark_flush();
                    continue;
                }
                Command::Run(job) => {
                    job(&mut self.connection);
                    continue;
                }
                Command::Close(reason) => {
                    let until = Instant::now() + self.config.close_timeout;
                    self.closing = Some((until, reason));
                    continue;
                }
            };
            self.sent += 1;
            match result {
                Ok(number) => self.unwritten.push_back((number, self.sent, size)),
                // Going on would leave a gap the other end can't see.
                Err(e) => self.connection.close(format!("packet not sent: {e}")),
            }
        }
    }

    /// Hands packets to the game. Returns whether it stopped early, with
    /// commands to look at first.
    fn receive(&mut self) -> bool {
        while !self.failed {
            // After the end what was read is all there will be, so it needs
            // no limit.
            if self.connection.is_open() {
                let mut inbox = lock(&self.shared.inbox);
                let config = &self.config;
                let room = has_room(&inbox, config.max_waiting, config.max_waiting_bytes);
                if inbox.stalled || !room {
                    inbox.stalled = true;
                    self.stalled = true;
                    return false;
                }
                drop(inbox);
                self.stalled = false;
                if self.shared.waiting.load(Ordering::Acquire) {
                    return true;
                }
            }
            match self.connection.try_next_packet() {
                Ok(Some((stage, packet))) => {
                    let open = self.connection.is_open();
                    let size = packet.len();
                    let packet = (self.handle)(&mut self.connection, stage, packet);
                    // The game's function closed it: nothing after that.
                    self.failed = open && !self.connection.is_open();
                    let Some(packet) = packet else {
                        continue;
                    };
                    let mut inbox = lock(&self.shared.inbox);
                    inbox.packets.push_back((stage, packet, size));
                    inbox.bytes += size;
                    drop(inbox);
                    self.shared.news.notify_all();
                }
                Ok(None) => return false,
                Err(error) => {
                    self.failed = true;
                    lock(&self.shared.inbox).error = Some(error);
                    self.shared.news.notify_all();
                }
            }
        }
        false
    }

    fn close_if_due(&mut self) {
        let Some((until, reason)) = &self.closing else {
            return;
        };
        let connection = &mut self.connection;
        let ready = connection.can_close() || Instant::now() >= *until;
        if ready && connection.is_open() {
            connection.close(reason.clone());
            // What was read before still goes to the game.
            self.receive();
        }
    }

    fn publish(&mut self) {
        let written = self.connection.written();
        let (mut done, mut bytes) = (None, 0);
        while let Some(&(number, ours, size)) = self.unwritten.front() {
            if number > written {
                break;
            }
            done = Some(ours);
            bytes += size;
            self.unwritten.pop_front();
        }
        let mut inbox = lock(&self.shared.inbox);
        inbox.stats = self.connection.stats();
        if let Some(done) = done {
            inbox.written = done;
            self.shared.unwritten.fetch_sub(bytes, Ordering::Relaxed);
            drop(inbox);
            self.shared.news.notify_all();
        }
    }

    /// How long nothing has to happen.
    fn timeout(&self) -> Option<Duration> {
        let elapsed = self.started.elapsed();
        let idle = self.connection.idle_from(&self.config.stream);
        let idle = idle.filter(|_| !self.stalled);
        let idle = idle.map(|at| Duration::from_millis(at).saturating_sub(elapsed));
        let closing = self.closing.as_ref();
        let closing = closing.map(|(until, _)| until.saturating_duration_since(Instant::now()));
        [idle, closing].into_iter().flatten().min()
    }
}
