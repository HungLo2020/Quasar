//! Streams and a listener in memory.
use super::StreamListener;
use crate::wait::{Teller, WaitListener, WaitStream, Waiter};
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};

/// One direction of an in-memory stream.
#[derive(Default)]
struct Pipe {
    bytes: VecDeque<u8>,
    closed: bool,
    /// Ends the reading end's wait.
    reader: Option<Teller>,
}

impl Pipe {
    fn tell(&self) {
        if let Some(reader) = &self.reader {
            reader.tell();
        }
    }
}

/// One end of an in-memory byte stream ([`memory_stream_pair`]): reads
/// return `WouldBlock` when empty, and dropping or closing an end ends the
/// other's reads once drained.
pub struct MemoryStream {
    read: Arc<Mutex<Pipe>>,
    write: Arc<Mutex<Pipe>>,
}

impl MemoryStream {
    /// Ends the stream: the peer reads what is left, then end of stream.
    pub fn shutdown(&self) {
        for pipe in [&self.write, &self.read] {
            let mut pipe = pipe.lock().expect("pipe");
            pipe.closed = true;
            pipe.tell();
        }
    }
}

impl Drop for MemoryStream {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Read for MemoryStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut pipe = self.read.lock().expect("pipe");
        if pipe.bytes.is_empty() {
            return if pipe.closed {
                Ok(0)
            } else {
                Err(io::ErrorKind::WouldBlock.into())
            };
        }
        let n = buf.len().min(pipe.bytes.len());
        for (slot, byte) in buf.iter_mut().zip(pipe.bytes.drain(..n)) {
            *slot = byte;
        }
        Ok(n)
    }
}

impl Write for MemoryStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut pipe = self.write.lock().expect("pipe");
        if pipe.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        pipe.bytes.extend(buf);
        pipe.tell();
        Ok(buf.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl WaitStream for MemoryStream {
    fn waiter(&self) -> io::Result<Waiter> {
        let (waiter, teller) = Waiter::told();
        self.read.lock().expect("pipe").reader = Some(teller);
        Ok(waiter)
    }

    fn has_input(&self) -> bool {
        let pipe = self.read.lock().expect("pipe");
        pipe.closed || !pipe.bytes.is_empty()
    }
}

/// Two connected in-memory streams.
pub fn memory_stream_pair() -> (MemoryStream, MemoryStream) {
    let a = Arc::new(Mutex::new(Pipe::default()));
    let b = Arc::new(Mutex::new(Pipe::default()));
    (
        MemoryStream {
            read: a.clone(),
            write: b.clone(),
        },
        MemoryStream { read: b, write: a },
    )
}

/// Streams that wait to be accepted.
#[derive(Default)]
struct Queue {
    streams: VecDeque<MemoryStream>,
    /// Ends the listener's wait.
    listener: Option<Teller>,
}

/// An in-memory listener: [`MemoryListener::connect`] (from any thread,
/// through a clone of [`MemoryListener::connector`]) hands it one end of a
/// new stream pair.
pub struct MemoryListener {
    queue: Arc<Mutex<Queue>>,
    next: u64,
}

/// Connects to a [`MemoryListener`]; cloneable and `Send`.
#[derive(Clone)]
pub struct MemoryConnector {
    queue: Arc<Mutex<Queue>>,
}

impl MemoryConnector {
    /// Opens a stream to the listener; it is accepted on its next update.
    pub fn connect(&self) -> MemoryStream {
        let (ours, theirs) = memory_stream_pair();
        let mut queue = self.queue.lock().expect("queue");
        queue.streams.push_back(theirs);
        if let Some(listener) = &queue.listener {
            listener.tell();
        }
        drop(queue);
        ours
    }
}

impl MemoryListener {
    pub fn new() -> Self {
        Self {
            queue: Arc::default(),
            next: 0,
        }
    }

    /// A handle that opens connections to this listener.
    pub fn connector(&self) -> MemoryConnector {
        MemoryConnector {
            queue: self.queue.clone(),
        }
    }

    /// Opens a stream to this listener.
    pub fn connect(&self) -> MemoryStream {
        self.connector().connect()
    }
}

impl Default for MemoryListener {
    fn default() -> Self {
        Self::new()
    }
}

impl StreamListener for MemoryListener {
    type Stream = MemoryStream;
    /// Accept order, from 0.
    type Addr = u64;
    fn accept(&mut self) -> io::Result<Option<(MemoryStream, u64)>> {
        let stream = self.queue.lock().expect("queue").streams.pop_front();
        Ok(stream.map(|stream| {
            let addr = self.next;
            self.next += 1;
            (stream, addr)
        }))
    }
}

impl WaitListener for MemoryListener {
    fn waiter(&self) -> io::Result<Waiter> {
        let (waiter, teller) = Waiter::told();
        self.queue.lock().expect("queue").listener = Some(teller);
        Ok(waiter)
    }
}
