//! Sleeping until a connection has something to do.
//!
//! [`StreamConnection::wait`](crate::StreamConnection::wait) and
//! [`PacketLink::wait`](crate::PacketLink::wait) are built on these. A
//! game's own [`ByteStream`] joins in through [`WaitStream`].
use crate::stream::ByteStream;
use polling::{Event, Events, Poller};
use std::io;
use std::net::TcpStream;
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Why a wait ended. Whichever it says, more than one can be true, so a
/// loop does all its work after every wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Woken {
    /// The connection can go on: there is something to read, a blocked
    /// write fits again, or it closed.
    Ready,
    /// A [`Waker`] was used.
    Waker,
    /// The time is over.
    Timeout,
}

/// Ends a connection's wait from any thread. A wake while nobody waits
/// ends the next wait at once, so none is lost. Several wakes before a wait
/// count as one. Clones wake the same connection; it does nothing once the
/// connection is gone.
#[derive(Clone)]
pub struct Waker(Arc<Shared>);

impl Waker {
    /// Ends the wait.
    pub fn wake(&self) {
        // Only the first wake since the last wait has to reach the sleeper.
        if self.0.woken.swap(true, Ordering::AcqRel) {
            return;
        }
        self.0.end_sleep();
    }
}

impl std::fmt::Debug for Waker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Waker")
    }
}

struct Shared {
    woken: AtomicBool,
    sleep: Sleep,
}

enum Sleep {
    /// On a socket, in the system's poller.
    Socket(Poller),
    /// Until told. The flag: something happened on the stream.
    Told(Mutex<bool>, Condvar),
}

impl Shared {
    fn end_sleep(&self) {
        match &self.sleep {
            // It only fails if the poller is broken, which the wait reports.
            Sleep::Socket(poller) => drop(poller.notify()),
            Sleep::Told(told, condvar) => {
                // Taking the lock puts this before the sleeper's look at
                // `woken` or after it went to sleep.
                drop(lock(told));
                condvar.notify_all();
            }
        }
    }
}

fn lock(told: &Mutex<bool>) -> MutexGuard<'_, bool> {
    told.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Tells a [`Waiter::told`] that its stream has something to read or
/// closed. For the writing end of a stream without a socket.
#[derive(Clone)]
pub struct Teller(Arc<Shared>);

impl Teller {
    /// Ends the wait, or the next one.
    pub fn tell(&self) {
        if let Sleep::Told(told, condvar) = &self.0.sleep {
            *lock(told) = true;
            condvar.notify_all();
        }
    }
}

/// Waits for one stream.
pub struct Waiter {
    shared: Arc<Shared>,
    /// The socket registered with the poller: a handle of its own, so that
    /// it is open for as long as it is registered.
    socket: Option<TcpStream>,
    events: Events,
}

const KEY: usize = 0;

impl Waiter {
    /// Waits for a TCP socket. Also for streams on top of one (TLS): give
    /// the socket underneath.
    #[allow(unsafe_code)]
    pub fn tcp(stream: &TcpStream) -> io::Result<Self> {
        let socket = stream.try_clone()?;
        let poller = Poller::new()?;
        // SAFETY: `add` needs the source deleted from the poller before it
        // is dropped. `Drop` does that, and nothing else gets `socket`.
        unsafe { poller.add(&socket, Event::none(KEY))? };
        Ok(Self::new(Sleep::Socket(poller), Some(socket)))
    }

    /// Waits until told, for a stream without a socket. The first wait ends
    /// at once, as the stream may have something already.
    pub fn told() -> (Self, Teller) {
        let waiter = Self::new(Sleep::Told(Mutex::new(true), Condvar::new()), None);
        let teller = Teller(waiter.shared.clone());
        (waiter, teller)
    }

    fn new(sleep: Sleep, socket: Option<TcpStream>) -> Self {
        Self {
            shared: Arc::new(Shared {
                woken: AtomicBool::new(false),
                sleep,
            }),
            socket,
            events: Events::with_capacity(NonZeroUsize::new(4).expect("not 0")),
        }
    }

    /// Ends this waiter's waits.
    pub fn waker(&self) -> Waker {
        Waker(self.shared.clone())
    }

    /// Sleeps until the stream can be read (if `read`) or written (if
    /// `write`), a waker is used or `timeout` passes (`None`: never). A
    /// stream without a socket always takes writes, so there only its
    /// [`Teller`] counts.
    pub fn wait(
        &mut self,
        read: bool,
        write: bool,
        timeout: Option<Duration>,
    ) -> io::Result<Woken> {
        // A timeout past the end of the clock is none.
        let deadline = timeout.and_then(|timeout| Instant::now().checked_add(timeout));
        let woken = &self.shared.woken;
        match &self.shared.sleep {
            Sleep::Socket(poller) => {
                let socket = self.socket.as_ref().expect("a socket's waiter");
                // One event at most, then the socket is quiet until the next
                // wait: a hang-up nobody asked about ends no other wait.
                poller.modify(socket, Event::new(KEY, read, write))?;
                loop {
                    if woken.swap(false, Ordering::AcqRel) {
                        return Ok(Woken::Waker);
                    }
                    let left = deadline.map(|d| d.saturating_duration_since(Instant::now()));
                    self.events.clear();
                    match poller.wait(&mut self.events, left) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        result => drop(result?),
                    }
                    let ready = |e: Event| (read && e.readable) || (write && e.writable);
                    if self.events.iter().any(ready) {
                        return Ok(Woken::Ready);
                    }
                    if !woken.load(Ordering::Acquire) && left.is_some_and(|left| left.is_zero()) {
                        return Ok(Woken::Timeout);
                    }
                }
            }
            Sleep::Told(told, condvar) => {
                let mut told = lock(told);
                loop {
                    if std::mem::take(&mut *told) {
                        return Ok(Woken::Ready);
                    }
                    if woken.swap(false, Ordering::AcqRel) {
                        return Ok(Woken::Waker);
                    }
                    told = match deadline.map(|d| d.saturating_duration_since(Instant::now())) {
                        None => condvar.wait(told).unwrap_or_else(PoisonError::into_inner),
                        Some(Duration::ZERO) => return Ok(Woken::Timeout),
                        Some(left) => {
                            let result = condvar.wait_timeout(told, left);
                            result.unwrap_or_else(PoisonError::into_inner).0
                        }
                    };
                }
            }
        }
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        if let (Sleep::Socket(poller), Some(socket)) = (&self.shared.sleep, &self.socket) {
            let _ = poller.delete(socket);
        }
    }
}

/// A [`ByteStream`] that can be waited for: `TcpStream`,
/// [`MemoryStream`](crate::MemoryStream), and a game's own.
pub trait WaitStream: ByteStream {
    /// A waiter for this stream ([`Waiter::tcp`] or [`Waiter::told`]).
    fn waiter(&self) -> io::Result<Waiter>;

    /// Whether a read would return at once, for streams the system can't be
    /// asked about. Checked before each sleep.
    fn has_input(&self) -> bool {
        false
    }
}

impl WaitStream for TcpStream {
    fn waiter(&self) -> io::Result<Waiter> {
        Waiter::tcp(self)
    }
}
