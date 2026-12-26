//! TLS under byte streams.
use super::{ByteStream, StreamListener};
use crate::wait::{WaitListener, WaitStream, Waiter};
use quasar_tls::{TlsIdentity, TlsStream};
use std::io;

/// A listener whose connections are encrypted: around a
/// [`TcpListener`](std::net::TcpListener), or any other [`StreamListener`].
///
/// A server reports a connection as soon as it is accepted, before the two
/// ends agreed on keys. A client that speaks no TLS, or refuses the
/// certificate, is disconnected without a packet.
#[derive(Debug)]
pub struct TlsListener<L> {
    listener: L,
    identity: TlsIdentity,
}

impl<L> TlsListener<L> {
    pub fn new(listener: L, identity: TlsIdentity) -> Self {
        Self { listener, identity }
    }

    /// The listener below.
    pub fn listener(&self) -> &L {
        &self.listener
    }

    /// Uses another certificate for everybody who connects from now on, such
    /// as a renewed one.
    pub fn set_identity(&mut self, identity: TlsIdentity) {
        self.identity = identity;
    }
}

impl<L: StreamListener> StreamListener for TlsListener<L> {
    type Stream = TlsStream<L::Stream>;
    type Addr = L::Addr;
    fn accept(&mut self) -> io::Result<Option<(Self::Stream, L::Addr)>> {
        let Some((stream, addr)) = self.listener.accept()? else {
            return Ok(None);
        };
        Ok(Some((TlsStream::accept(stream, &self.identity)?, addr)))
    }
    fn finish(stream: &mut Self::Stream) -> bool {
        // The other end closes when it reads this.
        stream.finish();
        let _ = io::Write::flush(stream);
        true
    }
}

impl<L: WaitListener> WaitListener for TlsListener<L> {
    fn waiter(&self) -> io::Result<Waiter> {
        self.listener.waiter()
    }
}

impl<S: WaitStream> WaitStream for TlsStream<S>
where
    Self: ByteStream,
{
    fn waiter(&self) -> io::Result<Waiter> {
        self.stream().waiter()
    }

    fn has_input(&self) -> bool {
        self.has_input() || self.stream().has_input()
    }

    fn wants_write(&self, backlog: bool) -> bool {
        // During the handshake more to write changes nothing.
        let backlog = backlog && !self.is_handshaking();
        self.stream().wants_write(backlog || self.has_output())
    }
}
