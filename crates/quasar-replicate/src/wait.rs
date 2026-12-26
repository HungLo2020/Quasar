//! Sleeping until a connection has something to do.
//!
//! [`StreamConnection::wait`](crate::StreamConnection::wait) and
//! [`PacketLink::wait`](crate::PacketLink::wait) are built on these, and
//! [`StreamServer::wait`](crate::StreamServer::wait) on many of them at once
//! ([`WaitGroup`]). A game's own [`ByteStream`] joins in through
//! [`WaitStream`], its own [`StreamListener`] through [`WaitListener`].
use crate::stream::{ByteStream, StreamListener};
use polling::{Event, Events, Poller};
use std::io;
use std::net::{TcpListener, TcpStream};
use std::num::NonZeroUsize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

/// Why a wait ended. Whichever it says, more than one can be true, so a
/// loop does all its work after every wait.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Woken {
    /// The connection can go on: there is something to read, a blocked
    /// write fits again, or it closed. For a server, one of its connections
    /// can, or somebody new connects.
    Ready,
    /// A [`Waker`] was used.
    Waker,
    /// The time is over.
    Timeout,
}

/// Ends a connection's or a server's wait from any thread. A wake while nobody waits
/// ends the next wait at once, so none is lost. Several wakes before a wait
/// count as one. Clones wake the same one; it does nothing once that is
/// gone.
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
    /// On one socket, in the system's poller. Made by the first wait, as a
    /// connection of a server never waits alone.
    Socket(OnceLock<Poller>),
    /// Until told.
    Told(Mutex<Told>, Condvar),
    /// On the sockets of a [`WaitGroup`], and until told.
    Group(Poller, AtomicBool),
}

struct Told {
    /// Something happened on the stream.
    news: bool,
    /// The group that is told as well.
    group: Option<Arc<Shared>>,
}

impl Shared {
    fn new(sleep: Sleep) -> Arc<Self> {
        let woken = AtomicBool::new(false);
        Arc::new(Self { woken, sleep })
    }

    fn end_sleep(&self) {
        // Notifying only fails if the poller is broken, which the wait
        // reports.
        match &self.sleep {
            // Without a poller nobody sleeps yet. Who makes one looks at
            // `woken` after that.
            Sleep::Socket(poller) => drop(poller.get().map(Poller::notify)),
            Sleep::Group(poller, _) => drop(poller.notify()),
            Sleep::Told(told, condvar) => {
                // Taking the lock puts this before the sleeper's look at
                // `woken` or after it went to sleep.
                drop(lock(told));
                condvar.notify_all();
            }
        }
    }

    fn tell(&self) {
        match &self.sleep {
            Sleep::Socket(_) => {}
            Sleep::Group(poller, told) => {
                if !told.swap(true, Ordering::AcqRel) {
                    let _ = poller.notify();
                }
            }
            Sleep::Told(told, condvar) => {
                let mut told = lock(told);
                told.news = true;
                condvar.notify_all();
                if let Some(group) = &told.group {
                    group.tell();
                }
            }
        }
    }
}

fn lock(told: &Mutex<Told>) -> MutexGuard<'_, Told> {
    told.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Tells a [`Waiter::told`] that its stream has something to read or
/// closed. For the writing end of a stream without a socket.
#[derive(Clone)]
pub struct Teller(Arc<Shared>);

impl Teller {
    /// Ends the wait, or the next one.
    pub fn tell(&self) {
        self.0.tell();
    }
}

/// A handle of the waiter's own, so that it is open for as long as it is
/// registered with a poller.
enum Socket {
    Stream(TcpStream),
    Listener(TcpListener),
}

impl Socket {
    /// # Safety
    /// The socket has to be deleted from the poller before it is dropped.
    #[allow(unsafe_code)]
    unsafe fn add(&self, poller: &Poller, interest: Event) -> io::Result<()> {
        // SAFETY: passed on to the caller.
        unsafe {
            match self {
                Self::Stream(socket) => poller.add(socket, interest),
                Self::Listener(socket) => poller.add(socket, interest),
            }
        }
    }

    fn modify(&self, poller: &Poller, interest: Event) -> io::Result<()> {
        match self {
            Self::Stream(socket) => poller.modify(socket, interest),
            Self::Listener(socket) => poller.modify(socket, interest),
        }
    }

    fn delete(&self, poller: &Poller) {
        let _ = match self {
            Self::Stream(socket) => poller.delete(socket),
            Self::Listener(socket) => poller.delete(socket),
        };
    }
}

/// A waiter's place in a [`WaitGroup`].
struct Member {
    group: Arc<Shared>,
    /// What the group's poller reports about the socket, once: reading,
    /// writing.
    armed: (bool, bool),
}

/// Waits for one stream or listener.
pub struct Waiter {
    shared: Arc<Shared>,
    socket: Option<Socket>,
    member: Option<Member>,
    events: Events,
}

const KEY: usize = 0;

impl Waiter {
    /// Waits for a TCP socket. Also for streams on top of one (TLS): give
    /// the socket underneath.
    pub fn tcp(stream: &TcpStream) -> io::Result<Self> {
        Ok(Self::socket(Socket::Stream(stream.try_clone()?)))
    }

    /// Waits for somebody to connect to a TCP listener.
    pub fn listener(listener: &TcpListener) -> io::Result<Self> {
        Ok(Self::socket(Socket::Listener(listener.try_clone()?)))
    }

    /// Waits until told, for a stream without a socket. The first wait ends
    /// at once, as the stream may have something already.
    pub fn told() -> (Self, Teller) {
        let told = Told {
            news: true,
            group: None,
        };
        let waiter = Self::new(Sleep::Told(Mutex::new(told), Condvar::new()), None);
        let teller = Teller(waiter.shared.clone());
        (waiter, teller)
    }

    fn socket(socket: Socket) -> Self {
        Self::new(Sleep::Socket(OnceLock::new()), Some(socket))
    }

    fn new(sleep: Sleep, socket: Option<Socket>) -> Self {
        Self {
            shared: Shared::new(sleep),
            socket,
            member: None,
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
                let poller = match poller.get() {
                    Some(poller) => poller,
                    None => {
                        let new = Poller::new()?;
                        // SAFETY: `Drop` deletes it, and nothing else gets
                        // the socket.
                        #[allow(unsafe_code)]
                        unsafe {
                            socket.add(&new, Event::none(KEY))?;
                        }
                        poller.get_or_init(|| new)
                    }
                };
                // One event at most, then the socket is quiet until the next
                // wait: a hang-up nobody asked about ends no other wait.
                socket.modify(poller, Event::new(KEY, read, write))?;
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
                    if std::mem::take(&mut told.news) {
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
            Sleep::Group(..) => unreachable!("only a group's own"),
        }
    }

    /// Lets `group` wait for the same as [`wait`](Self::wait) with these
    /// arguments, and report it with `key`. Costs nothing while nothing
    /// changed.
    pub(crate) fn join(
        &mut self,
        group: &WaitGroup,
        key: usize,
        read: bool,
        write: bool,
    ) -> io::Result<()> {
        let Some(socket) = &self.socket else {
            if self.member.is_none() {
                if let Sleep::Told(told, _) = &self.shared.sleep {
                    lock(told).group = Some(group.shared.clone());
                }
                self.member = Some(Member {
                    group: group.shared.clone(),
                    armed: (false, false),
                });
            }
            return Ok(());
        };
        let armed = (read, write);
        match &mut self.member {
            Some(member) if member.armed == armed => {}
            Some(member) => {
                socket.modify(group.poller(), Event::new(key, read, write))?;
                member.armed = armed;
            }
            None => {
                // SAFETY: `Drop` deletes it, and nothing else gets the
                // socket.
                #[allow(unsafe_code)]
                unsafe {
                    socket.add(group.poller(), Event::new(key, read, write))?;
                }
                let group = group.shared.clone();
                self.member = Some(Member { group, armed });
            }
        }
        Ok(())
    }

    /// The group reported this waiter's socket, which it does once for each
    /// time it was armed. Returns whether it was asked for: a hang-up is
    /// also reported when it wasn't, and then stays quiet.
    pub(crate) fn reported(&mut self, readable: bool, writable: bool) -> bool {
        let Some(Member { armed, .. }) = &mut self.member else {
            return false;
        };
        let wanted = (armed.0 && readable) || (armed.1 && writable);
        if wanted {
            *armed = (false, false);
        }
        wanted
    }

    /// Whether the stream's [`Teller`] was used since the last look.
    pub(crate) fn take_news(&mut self) -> bool {
        match &self.shared.sleep {
            Sleep::Told(told, _) => std::mem::take(&mut lock(told).news),
            _ => false,
        }
    }
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let Some(socket) = &self.socket else {
            return;
        };
        if let Sleep::Socket(poller) = &self.shared.sleep
            && let Some(poller) = poller.get()
        {
            socket.delete(poller);
        }
        if let Some(member) = &self.member
            && let Sleep::Group(poller, _) = &member.group.sleep
        {
            socket.delete(poller);
        }
    }
}

/// What ended the sleep of a [`WaitGroup`].
pub(crate) enum GroupWoken {
    /// Sockets were reported: [`WaitGroup::reports`].
    Sockets,
    /// A [`Teller`] of one of the streams without a socket was used.
    Told,
    Waker,
    Timeout,
}

/// Many waiters that sleep as one, on one poller of the system.
pub(crate) struct WaitGroup {
    shared: Arc<Shared>,
    events: Events,
}

impl WaitGroup {
    pub(crate) fn new() -> io::Result<Self> {
        let sleep = Sleep::Group(Poller::new()?, AtomicBool::new(false));
        Ok(Self {
            shared: Shared::new(sleep),
            events: Events::new(),
        })
    }

    pub(crate) fn waker(&self) -> Waker {
        Waker(self.shared.clone())
    }

    fn poller(&self) -> &Poller {
        match &self.shared.sleep {
            Sleep::Group(poller, _) => poller,
            _ => unreachable!("a group sleeps on a poller"),
        }
    }

    /// Sleeps until something happens, at most `timeout`.
    pub(crate) fn sleep(&mut self, timeout: Option<Duration>) -> io::Result<GroupWoken> {
        let Sleep::Group(poller, told) = &self.shared.sleep else {
            unreachable!("a group sleeps on a poller");
        };
        let flags = || {
            if told.swap(false, Ordering::AcqRel) {
                Some(GroupWoken::Told)
            } else if self.shared.woken.swap(false, Ordering::AcqRel) {
                Some(GroupWoken::Waker)
            } else {
                None
            }
        };
        self.events.clear();
        if let Some(woken) = flags() {
            return Ok(woken);
        }
        match poller.wait(&mut self.events, timeout) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            result => drop(result?),
        }
        Ok(if self.events.is_empty() {
            flags().unwrap_or(GroupWoken::Timeout)
        } else {
            GroupWoken::Sockets
        })
    }

    /// The sockets the last sleep reported: their keys, and whether they can
    /// be read and written.
    pub(crate) fn reports(&self) -> impl Iterator<Item = (usize, bool, bool)> {
        self.events.iter().map(|e| (e.key, e.readable, e.writable))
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

    /// Whether the stream has to be able to write before it can go on.
    /// `backlog` says that the connection has something for it. A stream that
    /// holds bytes back itself (TLS) or can't take any yet says so here.
    fn wants_write(&self, backlog: bool) -> bool {
        backlog
    }
}

impl WaitStream for TcpStream {
    fn waiter(&self) -> io::Result<Waiter> {
        Waiter::tcp(self)
    }
}

/// A [`StreamListener`] that can be waited for.
pub trait WaitListener: StreamListener {
    /// A waiter that ends when somebody connects ([`Waiter::listener`] or
    /// [`Waiter::told`]).
    fn waiter(&self) -> io::Result<Waiter>;
}

impl WaitListener for TcpListener {
    fn waiter(&self) -> io::Result<Waiter> {
        Waiter::listener(self)
    }
}
