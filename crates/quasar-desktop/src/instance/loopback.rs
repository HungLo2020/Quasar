//! Where the standard library has no Unix sockets (Windows): a connection
//! inside this computer. Any program can connect to it, so the address file
//! in the private folder also holds a secret that both sides must know.
use std::{
    hash::{BuildHasher, RandomState},
    io::{Error, ErrorKind, Read, Result, Write},
    net::{Ipv4Addr, SocketAddr, TcpListener},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::JoinHandle,
    time::Duration,
};

#[cfg(not(unix))]
use std::ffi::{OsStr, OsString};

pub use std::net::TcpStream as Stream;

const NAME: &str = "address";
const SECRET: usize = 32;

/// Random characters from the system's own source, which seeds every
/// `RandomState`.
fn secret() -> String {
    let word = |n: u64| RandomState::new().hash_one(n);
    format!("{:016x}{:016x}", word(1), word(2))
}

pub fn connect(folder: &Path) -> Result<Stream> {
    let address = std::fs::read_to_string(folder.join(NAME))?;
    let broken = || Error::from(ErrorKind::InvalidData);
    let (port, secret) = address.trim().split_once(' ').ok_or_else(broken)?;
    let port: u16 = port.parse().map_err(|_| broken())?;
    let address = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = Stream::connect_timeout(&address, Duration::from_secs(1))?;
    stream.set_write_timeout(Some(Duration::from_secs(1)))?;
    stream.write_all(secret.as_bytes())?;
    Ok(stream)
}

/// Ends the listener thread.
pub struct Stop {
    path: PathBuf,
    address: SocketAddr,
    ending: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Stop {
    pub fn stop(&mut self) {
        self.ending.store(true, Ordering::Release);
        let woken = Stream::connect_timeout(&self.address, Duration::from_secs(1)).is_ok();
        let _ = std::fs::remove_file(&self.path);
        if let Some(thread) = self.thread.take()
            && woken
        {
            let _ = thread.join();
        }
    }
}

fn knows(stream: &mut Stream, secret: &str) -> Result<bool> {
    stream.set_read_timeout(Some(Duration::from_millis(500)))?;
    let mut said = [0; SECRET];
    stream.read_exact(&mut said)?;
    // Compares every byte, so that the time taken tells nothing.
    let different = said
        .iter()
        .zip(secret.bytes())
        .fold(0, |d, (a, b)| d | (a ^ b));
    Ok(different == 0)
}

/// Calls `serve` with each connection that knows the secret.
pub fn listen(folder: &Path, serve: impl Fn(Stream) + Send + 'static) -> Result<Stop> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let address = listener.local_addr()?;
    let secret = secret();
    let path = folder.join(NAME);
    std::fs::write(&path, format!("{} {secret}\n", address.port()))?;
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
                    Ok(mut stream) => {
                        if knows(&mut stream, &secret).unwrap_or(false) {
                            serve(stream);
                        }
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(100)),
                }
            }
        })?;
    Ok(Stop {
        path,
        address,
        ending,
        thread: Some(thread),
    })
}

#[cfg(windows)]
pub fn to_bytes(text: &OsStr) -> Vec<u8> {
    use std::os::windows::ffi::OsStrExt;
    text.encode_wide().flat_map(u16::to_le_bytes).collect()
}

#[cfg(windows)]
pub fn from_bytes(bytes: &[u8]) -> Option<OsString> {
    use std::os::windows::ffi::OsStringExt;
    let (units, rest) = bytes.as_chunks::<2>();
    let units: Vec<u16> = units.iter().map(|unit| u16::from_le_bytes(*unit)).collect();
    rest.is_empty().then(|| OsString::from_wide(&units))
}

#[cfg(all(not(windows), not(unix)))]
pub fn to_bytes(text: &OsStr) -> Vec<u8> {
    text.to_string_lossy().into_owned().into_bytes()
}

#[cfg(all(not(windows), not(unix)))]
pub fn from_bytes(bytes: &[u8]) -> Option<OsString> {
    String::from_utf8(bytes.to_vec()).ok().map(Into::into)
}
