use crate::{Checksum, HttpError, Request, Response};
use quasar_storage::NewFile;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};

/// How far a [`Transfer`] is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    /// Bytes that arrived.
    pub received: u64,
    /// How many there will be, if the server said so.
    pub total: Option<u64>,
}

/// A request that runs on a thread of its own. No call here waits for the
/// network, except [`wait`](Self::wait).
///
/// Dropping it [cancels](Self::cancel) it.
#[derive(Debug)]
pub struct Transfer(Arc<Shared>);

#[derive(Debug)]
struct Shared {
    received: AtomicU64,
    /// Unknown while it is `u64::MAX`.
    total: AtomicU64,
    state: Mutex<State>,
    done: Condvar,
}

#[derive(Debug)]
enum State {
    Running,
    Done(Result<Response, HttpError>),
    /// Nobody wants the result any more, or somebody has it.
    Over,
}

impl Shared {
    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn check_wanted(&self) -> Result<(), HttpError> {
        match *self.state() {
            State::Running => Ok(()),
            _ => Err(HttpError::Cancelled),
        }
    }
}

impl Transfer {
    pub(crate) fn start(agent: ureq::Agent, request: Request, path: Option<PathBuf>) -> Self {
        let shared = Arc::new(Shared {
            received: AtomicU64::new(0),
            total: AtomicU64::new(u64::MAX),
            state: Mutex::new(State::Running),
            done: Condvar::new(),
        });
        let on_thread = shared.clone();
        let thread = std::thread::Builder::new().name("quasar-http".into());
        let started = thread.spawn(move || {
            // Whatever goes wrong in there, nobody waits forever.
            let _over = Over(&on_thread);
            run(&on_thread, &agent, &request, path);
        });
        if let Err(error) = started {
            let why = format!("no thread for it: {error}");
            *shared.state() = State::Done(Err(HttpError::Interrupted(why)));
        }
        Self(shared)
    }

    /// How far it is.
    pub fn progress(&self) -> Progress {
        let total = self.0.total.load(Ordering::Relaxed);
        Progress {
            received: self.0.received.load(Ordering::Relaxed),
            total: (total != u64::MAX).then_some(total),
        }
    }

    /// The result, once: `None` while it runs, and after it was given out.
    /// Call it every frame.
    pub fn poll(&mut self) -> Option<Result<Response, HttpError>> {
        let mut state = self.0.state();
        match std::mem::replace(&mut *state, State::Over) {
            State::Done(result) => Some(result),
            other => {
                *state = other;
                None
            }
        }
    }

    /// Whether it still runs.
    pub fn is_running(&self) -> bool {
        matches!(*self.0.state(), State::Running)
    }

    /// Ends it. Once this returns, a file that isn't there yet never will be.
    /// The connection closes when the server sends something, or after
    /// [`silence_timeout`](crate::HttpConfig::silence_timeout).
    pub fn cancel(&mut self) {
        let mut state = self.0.state();
        if matches!(*state, State::Running) {
            *state = State::Done(Err(HttpError::Cancelled));
        }
    }

    /// Waits for the result. For tools and loading threads, as it can take
    /// long.
    pub fn wait(mut self) -> Result<Response, HttpError> {
        let shared = self.0.clone();
        let running = |state: &mut State| matches!(state, State::Running);
        let guard = shared.done.wait_while(shared.state(), running);
        drop(guard.unwrap_or_else(PoisonError::into_inner));
        self.poll().unwrap_or(Err(HttpError::Cancelled))
    }
}

impl Drop for Transfer {
    fn drop(&mut self) {
        *self.0.state() = State::Over;
    }
}

/// Ends a transfer whose thread panicked.
struct Over<'a>(&'a Shared);

impl Drop for Over<'_> {
    fn drop(&mut self) {
        let mut state = self.0.state();
        if matches!(*state, State::Running) {
            let why = "an error inside the HTTP library".into();
            *state = State::Done(Err(HttpError::Interrupted(why)));
        }
        self.0.done.notify_all();
    }
}

fn run(shared: &Shared, agent: &ureq::Agent, request: &Request, path: Option<PathBuf>) {
    let result = receive(shared, agent, request, path);
    let mut state = shared.state();
    // Not if it was cancelled.
    if matches!(*state, State::Running) {
        *state = State::Done(match result {
            Ok((response, None)) => Ok(response),
            // Under the lock, so that a cancelled file never appears. It is
            // on the disk already, so this is quick.
            Ok((response, Some(file))) => match file.finish() {
                Ok(()) => Ok(response),
                Err(error) => Err(HttpError::File(error)),
            },
            Err(error) => Err(error),
        });
    }
}

/// Everything but putting the file in its place.
fn receive(
    shared: &Shared,
    agent: &ureq::Agent,
    request: &Request,
    path: Option<PathBuf>,
) -> Result<(Response, Option<NewFile>), HttpError> {
    let secure = request
        .url
        .get(..8)
        .is_some_and(|start| start.eq_ignore_ascii_case("https://"));
    let mut call = agent.get(&request.url);
    for (name, value) in &request.headers {
        call = call.header(name, value);
    }
    let call = call
        .config()
        // One that starts safe stays safe.
        .https_only(secure)
        .timeout_global(request.time_limit)
        .build();
    let answer = call.call().map_err(HttpError::of_request)?;
    let status = answer.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(HttpError::Status(status));
    }
    let headers = answer.headers().iter();
    let headers = headers.filter_map(|(name, value)| {
        let value = value.to_str().ok()?;
        Some((name.as_str().to_owned(), value.to_owned()))
    });
    let mut response = Response {
        status,
        headers: headers.collect(),
        size: 0,
        body: Vec::new(),
    };

    let mut body = answer.into_body();
    let total = body.content_length();
    if let Some(total) = total {
        if total > request.max_size {
            return Err(HttpError::TooLarge);
        }
        shared.total.store(total, Ordering::Relaxed);
    }
    let mut file = match path {
        Some(path) => Some(NewFile::create(&path).map_err(HttpError::File)?),
        None => None,
    };
    let mut sum = request.checksum.map(Sum::new);
    let mut reader = body.as_reader();
    let mut buf = vec![0; 64 << 10];
    loop {
        let n = match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(HttpError::of_reading(e)),
        };
        shared.check_wanted()?;
        response.size += n as u64;
        if response.size > request.max_size {
            return Err(HttpError::TooLarge);
        }
        let bytes = &buf[..n];
        match &mut file {
            Some(file) => file.write_all(bytes).map_err(HttpError::File)?,
            None => response.body.extend_from_slice(bytes),
        }
        if let Some(sum) = &mut sum {
            sum.add(bytes);
        }
        shared.received.store(response.size, Ordering::Relaxed);
    }
    if total.is_some_and(|total| total != response.size) {
        return Err(HttpError::Interrupted("something is missing".into()));
    }
    if sum.map(Sum::finish) != request.checksum {
        return Err(HttpError::WrongChecksum);
    }
    if let Some(file) = &file {
        file.sync().map_err(HttpError::File)?;
    }
    Ok((response, file))
}

enum Sum {
    Sha256(Sha256),
    Sha1(Sha1),
}

impl Sum {
    fn new(expected: Checksum) -> Self {
        match expected {
            Checksum::Sha256(_) => Self::Sha256(Sha256::new()),
            Checksum::Sha1(_) => Self::Sha1(Sha1::new()),
        }
    }

    fn add(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha256(sum) => sum.update(bytes),
            Self::Sha1(sum) => sum.update(bytes),
        }
    }

    fn finish(self) -> Checksum {
        match self {
            Self::Sha256(sum) => Checksum::Sha256(sum.finalize().into()),
            Self::Sha1(sum) => Checksum::Sha1(sum.finalize().into()),
        }
    }
}
