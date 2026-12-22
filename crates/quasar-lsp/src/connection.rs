//! JSON messages with a `Content-Length` header over a program's standard
//! input and output, as language servers and debug adapters speak.
use serde_json::Value;
use std::{
    collections::VecDeque,
    io::{self, BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    thread,
    time::{Duration, Instant},
};

/// Messages larger than this end the connection.
const MESSAGE_LIMIT: usize = 64 * 1024 * 1024;
/// Longest header line accepted.
const HEADER_LIMIT: u64 = 8 * 1024;
/// Standard error kept for error reports.
const STDERR_TAIL: usize = 4096;
const QUEUE_BYTES: usize = 64 * 1024 * 1024;
const QUEUE_MESSAGES: usize = 1024;
/// A write to the program blocked this long: it no longer reads its input.
const STALLED: Duration = Duration::from_secs(10);
/// How long a program has to end by itself when the connection is dropped.
const GRACE: Duration = Duration::from_secs(2);

/// Messages waiting for the writer thread.
#[derive(Default)]
struct Outgoing {
    /// Framed messages, each with the key of `send_replacing`.
    queue: VecDeque<(Option<String>, Vec<u8>)>,
    /// Queued bytes, and those being written.
    bytes: usize,
    /// Since when the writer has been blocked writing.
    writing: Option<Instant>,
    closed: bool,
}

type Shared = Arc<(Mutex<Outgoing>, Condvar)>;

/// A conversation with a program. Threads read and write, so sending never
/// waits. Dropping it stops the program and what it started.
///
/// [`Client`](crate::Client) is built on it; use it directly for other
/// protocols framed the same way, such as the Debug Adapter Protocol.
pub struct Connection {
    child: Option<Child>,
    outgoing: Shared,
}

impl std::fmt::Debug for Connection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Connection")
            .field("process", &self.child.as_ref().map(Child::id))
            .finish_non_exhaustive()
    }
}

/// A message as it is sent.
pub fn frame(message: &Value) -> Vec<u8> {
    let body = message.to_string();
    let mut out = format!("Content-Length: {}\r\n\r\n", body.len()).into_bytes();
    out.extend(body.into_bytes());
    out
}

/// Reads one framed message; `None` at the end.
pub fn read_message(reader: &mut impl BufRead) -> io::Result<Option<Value>> {
    let mut length = None;
    loop {
        // Header lines are short; one that never ends must not grow this
        // without bound.
        let mut line = Vec::new();
        if reader.take(HEADER_LIMIT).read_until(b'\n', &mut line)? == 0 {
            return Ok(None);
        }
        if line.last() != Some(&b'\n') && line.len() as u64 >= HEADER_LIMIT {
            return Err(io::Error::other("header line too long"));
        }
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end();
        if line.is_empty() {
            if length.is_some() {
                break;
            }
            continue;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim().eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse::<usize>().ok();
        }
    }
    let length = length.unwrap_or(0);
    if length > MESSAGE_LIMIT {
        return Err(io::Error::other("message too large"));
    }
    let mut body = Vec::new();
    if reader.take(length as u64).read_to_end(&mut body)? < length {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    serde_json::from_slice(&body)
        .map(Some)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}

fn lock(outgoing: &Shared) -> MutexGuard<'_, Outgoing> {
    outgoing.0.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Writes what is queued until the connection closes.
fn write_queued(shared: &Shared, mut to: impl Write) {
    loop {
        let bytes = {
            let mut s = lock(shared);
            while s.queue.is_empty() && !s.closed {
                s = shared.1.wait(s).unwrap_or_else(PoisonError::into_inner);
            }
            let Some((_, bytes)) = s.queue.pop_front() else {
                return;
            };
            s.writing = Some(Instant::now());
            bytes
        };
        let result = to.write_all(&bytes).and_then(|()| to.flush());
        let mut s = lock(shared);
        // Counted until written, like the queue.
        s.bytes -= bytes.len();
        s.writing = None;
        if result.is_err() {
            s.closed = true;
            s.queue.clear();
            s.bytes = 0;
            return;
        }
    }
}

/// Keeps the end of what the program writes to standard error.
fn keep_tail(mut from: impl Read, tail: &Mutex<Vec<u8>>) {
    let mut buffer = [0u8; 4096];
    while let Ok(n @ 1..) = from.read(&mut buffer) {
        let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
        tail.extend_from_slice(&buffer[..n]);
        let excess = tail.len().saturating_sub(STDERR_TAIL);
        tail.drain(..excess);
    }
}

fn start(name: &str, run: impl FnOnce() + Send + 'static) -> io::Result<()> {
    thread::Builder::new()
        .name(name.into())
        .spawn(run)
        .map(|_| ())
}

impl Connection {
    /// Starts `command` in the folder `cwd`. `on_message` runs on the
    /// reading thread for each message and says whether to go on, and
    /// `on_end` once there are no more, with a reason.
    pub fn spawn(
        command: &[String],
        cwd: &Path,
        on_message: impl FnMut(Value) -> bool + Send + 'static,
        on_end: impl FnOnce(String) + Send + 'static,
    ) -> io::Result<Self> {
        let (program, args) = command
            .split_first()
            .ok_or_else(|| io::Error::other("empty command"))?;
        let mut child = quasar_process::prepare(Command::new(program).args(args))
            .current_dir(cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let (Some(input), Some(output), Some(errors)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(io::Error::other("no pipes"));
        };
        let tail = Arc::new(Mutex::new(Vec::new()));
        let kept = tail.clone();
        start("server errors", move || keep_tail(errors, &kept))?;
        let on_end = move |reason: String| {
            // Give standard error a moment to arrive for the report.
            thread::sleep(Duration::from_millis(50));
            let tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
            let errors = String::from_utf8_lossy(&tail);
            on_end(match errors.trim().lines().last() {
                Some(last) => format!("{reason}: {last}"),
                None => reason,
            });
        };
        let mut connection = Self::over(output, input, on_message, on_end)?;
        connection.child = Some(child);
        Ok(connection)
    }

    /// A conversation over any two streams, such as a socket or, in tests,
    /// pipes to a stand-in.
    pub fn over(
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        mut on_message: impl FnMut(Value) -> bool + Send + 'static,
        on_end: impl FnOnce(String) + Send + 'static,
    ) -> io::Result<Self> {
        let outgoing = Shared::default();
        let queued = outgoing.clone();
        start("server input", move || write_queued(&queued, writer))?;
        start("server output", move || {
            let mut reader = BufReader::new(reader);
            let reason = loop {
                match read_message(&mut reader) {
                    Ok(Some(message)) => {
                        if !on_message(message) {
                            break "stopped".to_owned();
                        }
                    }
                    Ok(None) => break "it ended".to_owned(),
                    Err(e) => break e.to_string(),
                }
            };
            on_end(reason);
        })?;
        Ok(Self {
            child: None,
            outgoing,
        })
    }

    /// Queues `message`. False when it was not queued: the program is busy
    /// and its queue is full, or it is gone. A busy program is left running
    /// unless it has stopped reading altogether.
    pub fn send(&self, message: &Value) -> bool {
        self.enqueue(None, message)
    }

    /// Queues `message` in the place of one with the same `key` that was not
    /// written yet. For messages that make earlier ones pointless, such as
    /// a document's whole text.
    pub fn send_replacing(&self, key: &str, message: &Value) -> bool {
        self.enqueue(Some(key), message)
    }

    /// Messages queued so far with this `key` are no longer replaced.
    pub fn forget_key(&self, key: &str) {
        for (queued, _) in &mut lock(&self.outgoing).queue {
            if queued.as_deref() == Some(key) {
                *queued = None;
            }
        }
    }

    fn enqueue(&self, key: Option<&str>, message: &Value) -> bool {
        let bytes = frame(message);
        let mut s = lock(&self.outgoing);
        if s.closed {
            return false;
        }
        let earlier = key.and_then(|key| {
            s.queue
                .iter()
                .position(|(queued, _)| queued.as_deref() == Some(key))
        });
        let freed = earlier.map_or(0, |i| s.queue[i].1.len());
        let fits = s.bytes - freed + bytes.len() <= QUEUE_BYTES
            && (earlier.is_some() || s.queue.len() < QUEUE_MESSAGES);
        if !fits {
            if s.writing.is_some_and(|since| since.elapsed() >= STALLED)
                && let Some(child) = &self.child
            {
                quasar_process::kill_group(child.id());
            }
            return false;
        }
        s.bytes = s.bytes - freed + bytes.len();
        match earlier {
            Some(i) => s.queue[i].1 = bytes,
            None => s.queue.push_back((key.map(str::to_owned), bytes)),
        }
        self.outgoing.1.notify_one();
        true
    }

    /// Stops the program now, giving it `grace` to end by itself. Dropping
    /// the connection does this in the background.
    pub fn stop(mut self, grace: Duration) {
        if let Some(mut child) = self.child.take() {
            quasar_process::stop(&mut child, grace);
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        // What is queued (a request to end, say) is still written.
        lock(&self.outgoing).closed = true;
        self.outgoing.1.notify_one();
        if let Some(mut child) = self.child.take() {
            let id = child.id();
            let reap = move || {
                let until = Instant::now() + GRACE;
                while Instant::now() < until && !matches!(child.try_wait(), Ok(Some(_))) {
                    thread::sleep(Duration::from_millis(20));
                }
                quasar_process::stop(&mut child, Duration::from_millis(100));
            };
            if start("server end", reap).is_err() {
                quasar_process::kill_group(id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc;

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn frames_round_trip_and_tolerate_extra_headers() {
        let message = json!({"jsonrpc": "2.0", "id": 1, "result": "ünï"});
        let mut bytes = frame(&message);
        bytes.extend(b"Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n");
        bytes.extend(frame(&message));
        let mut reader = io::Cursor::new(bytes);
        assert_eq!(read_message(&mut reader).unwrap(), Some(message.clone()));
        assert_eq!(read_message(&mut reader).unwrap(), Some(message));
        assert_eq!(read_message(&mut reader).unwrap(), None);
        for bad in [
            &b"Content-Length: 99999999999\r\n\r\n{}"[..],
            b"Content-Length: 50\r\n\r\n{}",
            b"Content-Length: 2\r\n\r\n{]",
        ] {
            assert!(read_message(&mut io::Cursor::new(bad)).is_err());
        }
        let endless = vec![b'x'; 100_000];
        assert!(read_message(&mut io::Cursor::new(endless)).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn a_program_echoes_messages_and_says_why_it_ended() {
        let (tx, rx) = mpsc::channel();
        let (done, ended) = mpsc::channel();
        let connection = Connection::spawn(
            &["sh".into(), "-c".into(), "cat; echo bad luck >&2".into()],
            Path::new("/"),
            move |m| tx.send(m).is_ok(),
            move |reason| done.send(reason).unwrap(),
        )
        .unwrap();
        let message = json!({"method": "ping", "params": [1, 2]});
        assert!(connection.send(&message));
        assert_eq!(rx.recv_timeout(LONG).unwrap(), message);
        // Closing its input ends it.
        drop(connection);
        assert_eq!(ended.recv_timeout(LONG).unwrap(), "it ended: bad luck");
    }

    #[cfg(unix)]
    #[test]
    fn a_busy_program_keeps_running_and_replaced_messages_keep_their_place() {
        let command = ["sleep".into(), "60".into()];
        let mut connection = Connection::spawn(&command, Path::new("/"), |_| true, |_| {}).unwrap();
        // Larger than a pipe: the writer stays blocked writing it.
        let big = json!({"text": "q".repeat(QUEUE_BYTES - 1024 * 1024)});
        assert!(connection.send(&big));
        let until = Instant::now() + LONG;
        loop {
            let state = lock(&connection.outgoing);
            if state.queue.is_empty() && state.writing.is_some() {
                break;
            }
            drop(state);
            assert!(Instant::now() < until, "the writer never started");
            thread::sleep(Duration::from_millis(5));
        }
        let text = |n: usize| json!({"method": "didChange", "text": n});
        assert!(connection.send_replacing("doc", &text(1)));
        assert!(connection.send(&json!({"method": "hover"})));
        for n in 2..50 {
            assert!(connection.send_replacing("doc", &text(n)));
        }
        let queued: Vec<Value> = lock(&connection.outgoing)
            .queue
            .iter()
            .map(|(_, b)| read_message(&mut io::Cursor::new(b)).unwrap().unwrap())
            .collect();
        assert_eq!(queued, [text(49), json!({"method": "hover"})]);
        // Over the budget: refused, but the program is not killed.
        assert!(!connection.send(&big));
        let child = connection.child.as_mut().unwrap();
        assert!(child.try_wait().unwrap().is_none());
        connection.stop(Duration::from_millis(100));
    }
}
