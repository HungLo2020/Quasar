//! Unix: a socket in the private folder.
use std::{
    ffi::{OsStr, OsString},
    io::Result,
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
};

pub use std::os::unix::net::UnixStream as Stream;

const NAME: &str = "socket";

pub fn connect(folder: &Path) -> Result<Stream> {
    Stream::connect(folder.join(NAME))
}

/// Ends the listener thread.
pub struct Stop {
    path: PathBuf,
    ending: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Stop {
    pub fn stop(&mut self) {
        self.ending.store(true, Ordering::Release);
        // A connection of our own ends the wait for the next one.
        let woken = Stream::connect(&self.path).is_ok();
        let _ = std::fs::remove_file(&self.path);
        if let Some(thread) = self.thread.take()
            && woken
        {
            let _ = thread.join();
        }
    }
}

/// Calls `serve` with each connection. The caller holds the lock, so a socket
/// that is already there was left by a copy that crashed.
pub fn listen(folder: &Path, serve: impl Fn(Stream) + Send + 'static) -> Result<Stop> {
    let path = folder.join(NAME);
    let _ = std::fs::remove_file(&path);
    let listener = std::os::unix::net::UnixListener::bind(&path)?;
    let ending = Arc::new(AtomicBool::new(false));
    let ended = ending.clone();
    let thread = std::thread::Builder::new()
        .name("other launches".into())
        .spawn(move || {
            for stream in listener.incoming() {
                if ended.load(Ordering::Acquire) {
                    return;
                }
                match stream {
                    Ok(stream) => serve(stream),
                    // Such as too many open files: try again in a while.
                    Err(_) => std::thread::sleep(std::time::Duration::from_millis(100)),
                }
            }
        })?;
    Ok(Stop {
        path,
        ending,
        thread: Some(thread),
    })
}

pub fn to_bytes(text: &OsStr) -> Vec<u8> {
    text.as_bytes().to_vec()
}

pub fn from_bytes(bytes: &[u8]) -> Option<OsString> {
    Some(OsString::from_vec(bytes.to_vec()))
}
