//! What is typed and pasted, written to the program by a thread so that one
//! that does not read never stops the window.
use std::{
    io::{self, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
};

/// Most bytes that may wait, those being written included.
pub const INPUT_LIMIT: usize = 4 * 1024 * 1024;
const MESSAGES: usize = 1024;

#[derive(Default)]
struct State {
    bytes: AtomicUsize,
    closed: AtomicBool,
}

struct Message {
    bytes: Vec<u8>,
    state: Arc<State>,
}

impl Drop for Message {
    fn drop(&mut self) {
        self.state
            .bytes
            .fetch_sub(self.bytes.len(), Ordering::AcqRel);
    }
}

#[derive(Clone)]
pub(crate) struct InputQueue {
    sender: mpsc::SyncSender<Message>,
    state: Arc<State>,
}

impl InputQueue {
    pub(crate) fn start(mut writer: impl Write + Send + 'static) -> io::Result<Self> {
        let (sender, receiver) = mpsc::sync_channel::<Message>(MESSAGES);
        let state = Arc::new(State::default());
        let output = state.clone();
        std::thread::Builder::new()
            .name("terminal input".into())
            .spawn(move || {
                for message in receiver {
                    if output.closed.load(Ordering::Acquire)
                        || writer.write_all(&message.bytes).is_err()
                        || writer.flush().is_err()
                    {
                        break;
                    }
                }
                output.closed.store(true, Ordering::Release);
            })?;
        Ok(Self { sender, state })
    }

    /// Queues all of `bytes` or none of them.
    pub(crate) fn send(&self, bytes: &[u8]) -> io::Result<()> {
        let gone = || io::Error::new(io::ErrorKind::BrokenPipe, "the program has ended");
        let full = || {
            io::Error::new(
                io::ErrorKind::WouldBlock,
                "the program does not read its input, and 4 MiB already wait; nothing was sent",
            )
        };
        if self.state.closed.load(Ordering::Acquire) {
            return Err(gone());
        }
        if bytes.is_empty() {
            return Ok(());
        }
        let reserve = |used: usize| Some(used + bytes.len()).filter(|n| *n <= INPUT_LIMIT);
        self.state
            .bytes
            .try_update(Ordering::AcqRel, Ordering::Acquire, reserve)
            .map_err(|_| full())?;
        let message = Message {
            bytes: bytes.to_vec(),
            state: self.state.clone(),
        };
        self.sender.try_send(message).map_err(|e| match e {
            mpsc::TrySendError::Full(_) => full(),
            mpsc::TrySendError::Disconnected(_) => gone(),
        })
    }

    pub(crate) fn close(&self) {
        self.state.closed.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        sync::Mutex,
        time::{Duration, Instant},
    };

    /// Writes only while `release` lets it.
    struct Stalled {
        entered: mpsc::SyncSender<()>,
        release: mpsc::Receiver<()>,
        output: Arc<Mutex<Vec<u8>>>,
    }

    impl Write for Stalled {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            let _ = self.entered.try_send(());
            let _ = self.release.recv();
            self.output.lock().unwrap().extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    type Parts = (
        InputQueue,
        mpsc::Receiver<()>,
        mpsc::Sender<()>,
        Arc<Mutex<Vec<u8>>>,
    );

    fn stalled() -> Parts {
        let (entered, seen) = mpsc::sync_channel(1);
        let (release, resume) = mpsc::channel();
        let output = Arc::new(Mutex::new(Vec::new()));
        let queue = InputQueue::start(Stalled {
            entered,
            release: resume,
            output: output.clone(),
        })
        .unwrap();
        (queue, seen, release, output)
    }

    fn wait(check: impl Fn() -> bool) {
        let until = Instant::now() + Duration::from_secs(10);
        while !check() {
            assert!(Instant::now() < until);
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn the_limit_counts_what_is_being_written_and_refuses_whole_messages() {
        let (queue, entered, release, output) = stalled();
        queue.send(&vec![b'x'; INPUT_LIMIT]).unwrap();
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
        let refused = queue.send(b"no").unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::WouldBlock);
        release.send(()).unwrap();
        wait(|| queue.state.bytes.load(Ordering::Acquire) == 0);
        queue.send(b"retry").unwrap();
        release.send(()).unwrap();
        wait(|| output.lock().unwrap().len() == INPUT_LIMIT + 5);
        assert!(output.lock().unwrap().ends_with(b"retry"));
    }

    #[test]
    fn messages_keep_their_order_and_closing_drops_the_rest() {
        let (queue, entered, release, output) = stalled();
        queue.send(b"first").unwrap();
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
        for i in 0..MESSAGES {
            queue.send(&i.to_le_bytes()).unwrap();
        }
        let waiting = queue.state.bytes.load(Ordering::Acquire);
        assert!(queue.send(b"extra").is_err());
        assert_eq!(queue.state.bytes.load(Ordering::Acquire), waiting);
        for _ in 0..100 {
            release.send(()).unwrap();
        }
        wait(|| output.lock().unwrap().len() == 5 + 99 * 8);
        queue.close();
        drop(release);
        wait(|| queue.state.bytes.load(Ordering::Acquire) == 0);
        let expected: Vec<u8> = b"first"
            .iter()
            .copied()
            .chain((0..100).flat_map(usize::to_le_bytes))
            .collect();
        assert_eq!(*output.lock().unwrap(), expected);
        assert_eq!(
            queue.send(b"late").unwrap_err().kind(),
            io::ErrorKind::BrokenPipe
        );
    }
}
