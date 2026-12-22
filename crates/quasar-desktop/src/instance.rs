//! One running copy of a program: a second launch hands what it was asked to
//! open to the first and ends.
//!
//! The first copy holds a lock for as long as it runs. The system drops the
//! lock when the program ends in any way, so a crash leaves nothing to clean
//! up. The lock and the address other launches write to live in a folder only
//! this person can open.
use std::{
    ffi::OsString,
    fs::{File, TryLockError},
    io::{Error, ErrorKind, Read, Result, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, PoisonError},
    time::{Duration, Instant},
};

mod folder;
#[cfg(any(not(unix), test))]
mod loopback;
#[cfg(unix)]
mod socket;

#[cfg(not(unix))]
use loopback as wire;
#[cfg(unix)]
use socket as wire;

/// The longest message a launch may send.
const LONGEST: usize = 1024 * 1024;
/// Launches kept for a program that is busy.
const MOST_WAITING: usize = 64;
/// How long a launch waits for the running copy to answer.
const PATIENCE: Duration = Duration::from_secs(3);
/// The first bytes of a message; the last one changes with its form.
const GREETING: &[u8; 8] = b"quasar\0\x01";
const ACCEPTED: &[u8; 2] = b"ok";

/// What one launch of the program was asked to do.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct Launch {
    /// The command line without the program's own name.
    pub arguments: Vec<OsString>,
    /// The folder the program was started in.
    pub folder: PathBuf,
    /// The desktop's proof that the person started it, for
    /// `GameWindow::bring_forward` in quasar-window.
    pub token: Option<String>,
}

impl Launch {
    /// This process's own launch.
    pub fn current() -> Self {
        let token = ["XDG_ACTIVATION_TOKEN", "DESKTOP_STARTUP_ID"]
            .into_iter()
            .find_map(|name| std::env::var(name).ok().filter(|token| !token.is_empty()));
        Self {
            arguments: std::env::args_os().skip(1).collect(),
            folder: std::env::current_dir().unwrap_or_default(),
            token,
        }
    }

    /// A path from the command line, as seen from where the launch was made.
    /// The running copy usually stands in another folder.
    pub fn path(&self, argument: impl AsRef<Path>) -> PathBuf {
        self.folder.join(argument)
    }

    fn write(&self) -> Result<Vec<u8>> {
        let mut message = GREETING.to_vec();
        let mut part = |bytes: &[u8]| {
            message.extend_from_slice(&(bytes.len() as u64).to_le_bytes());
            message.extend_from_slice(bytes);
        };
        part(self.token.as_deref().unwrap_or("").as_bytes());
        part(&wire::to_bytes(self.folder.as_os_str()));
        for argument in &self.arguments {
            part(&wire::to_bytes(argument));
        }
        if message.len() > LONGEST {
            return Err(Error::new(
                ErrorKind::InvalidInput,
                "the command line is too long to hand over",
            ));
        }
        Ok(message)
    }

    fn read(message: &[u8]) -> Option<Self> {
        let mut rest = message.strip_prefix(GREETING)?;
        let mut parts = Vec::new();
        while !rest.is_empty() {
            let (length, after) = rest.split_first_chunk::<8>()?;
            let length = usize::try_from(u64::from_le_bytes(*length)).ok()?;
            let (part, after) = after.split_at_checked(length)?;
            parts.push(part);
            rest = after;
        }
        let mut parts = parts.into_iter();
        let token = String::from_utf8(parts.next()?.to_vec()).ok()?;
        Some(Self {
            token: (!token.is_empty()).then_some(token),
            folder: wire::from_bytes(parts.next()?)?.into(),
            arguments: parts.map(wire::from_bytes).collect::<Option<_>>()?,
        })
    }
}

/// The outcome of [`SingleInstance::claim`].
#[derive(Debug)]
pub enum Claim {
    /// No copy was running: this is the one. Keep it for as long as the
    /// program runs.
    First(SingleInstance),
    /// A running copy took the launch over, so this one should end.
    HandedOver,
}

/// Launches that arrived, and who to tell.
#[derive(Default)]
struct Inbox {
    launches: Vec<Launch>,
    notify: Option<Box<dyn Fn() + Send>>,
}

fn locked(inbox: &Mutex<Inbox>) -> std::sync::MutexGuard<'_, Inbox> {
    inbox.lock().unwrap_or_else(PoisonError::into_inner)
}

/// This program's claim to be the only copy. Later launches arrive in
/// [`Self::launches`]. Dropping it lets another copy start.
pub struct SingleInstance {
    inbox: Arc<Mutex<Inbox>>,
    listener: wire::Stop,
    /// Held until the listener has stopped: fields drop in this order.
    _lock: File,
}

impl std::fmt::Debug for SingleInstance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SingleInstance").finish_non_exhaustive()
    }
}

impl SingleInstance {
    /// Becomes the program's one running copy, or hands `launch` to the copy
    /// that already runs. `id` names the program, such as its application ID;
    /// it may hold letters, digits, `.`, `-` and `_`.
    ///
    /// An error means that neither worked, for example because the running
    /// copy hangs. It is best to report it and start normally.
    pub fn claim(id: &str, launch: &Launch) -> Result<Claim> {
        Self::claim_in(&folder::for_program(id)?, launch)
    }

    /// [`Self::claim`] with a folder of the caller's choice, which should be
    /// one that no other person can open.
    pub fn claim_in(folder: &Path, launch: &Launch) -> Result<Claim> {
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(folder.join("lock"))?;
        let deadline = Instant::now() + PATIENCE;
        loop {
            match lock.try_lock() {
                Ok(()) => return Self::listen(folder, lock).map(Claim::First),
                Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(error)) => return Err(error),
            }
            match wire::connect(folder).and_then(|stream| hand_over(stream, launch)) {
                Ok(()) => return Ok(Claim::HandedOver),
                // The other copy is still starting, or just ended.
                Err(error) if Instant::now() >= deadline => {
                    return Err(Error::new(
                        error.kind(),
                        format!("the running copy does not answer: {error}"),
                    ));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
    }

    fn listen(folder: &Path, lock: File) -> Result<Self> {
        let inbox = Arc::new(Mutex::new(Inbox::default()));
        let theirs = inbox.clone();
        let listener = wire::listen(folder, move |stream| {
            // A launch that sends nonsense or goes silent is dropped.
            let _ = accept(stream, &theirs);
        })?;
        Ok(Self {
            inbox,
            listener,
            _lock: lock,
        })
    }

    /// Calls `notify` when a launch arrives, from another thread: wake the
    /// program's loop there, for example with quasar-app's `WakeHandle`.
    pub fn on_launch(&self, notify: impl Fn() + Send + 'static) {
        let mut inbox = locked(&self.inbox);
        if !inbox.launches.is_empty() {
            notify();
        }
        inbox.notify = Some(Box::new(notify));
    }

    /// Takes the launches that arrived since the last call, oldest first.
    pub fn launches(&self) -> Vec<Launch> {
        std::mem::take(&mut locked(&self.inbox).launches)
    }
}

impl Drop for SingleInstance {
    fn drop(&mut self) {
        self.listener.stop();
    }
}

fn hand_over(mut stream: wire::Stream, launch: &Launch) -> Result<()> {
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    let message = launch.write()?;
    stream.write_all(&(message.len() as u64).to_le_bytes())?;
    stream.write_all(&message)?;
    let mut answer = [0; ACCEPTED.len()];
    stream.read_exact(&mut answer)?;
    if &answer == ACCEPTED {
        Ok(())
    } else {
        Err(Error::other("it refused the files"))
    }
}

fn accept(mut stream: wire::Stream, inbox: &Mutex<Inbox>) -> Result<()> {
    // Launches are served one after the other, so none may take long.
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    stream.set_write_timeout(Some(Duration::from_millis(500)))?;
    let mut length = [0; 8];
    stream.read_exact(&mut length)?;
    let length = u64::from_le_bytes(length);
    if length > LONGEST as u64 {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut message = Vec::new();
    Read::by_ref(&mut stream)
        .take(length)
        .read_to_end(&mut message)?;
    if message.len() as u64 != length {
        return Err(ErrorKind::UnexpectedEof.into());
    }
    let launch = Launch::read(&message).ok_or(ErrorKind::InvalidData)?;
    let mut inbox = locked(inbox);
    if inbox.launches.len() >= MOST_WAITING {
        return stream.write_all(b"no");
    }
    stream.write_all(ACCEPTED)?;
    inbox.launches.push(launch);
    if let Some(notify) = &inbox.notify {
        notify();
    }
    Ok(())
}

#[cfg(test)]
mod tests;
