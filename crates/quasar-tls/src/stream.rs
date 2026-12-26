use crate::{TlsClient, TlsIdentity, invalid};
use rustls::pki_types::ServerName;
use rustls::{ClientConnection, Connection, ServerConnection};
use std::io::{self, Read, Write};

/// An encrypted connection over another stream.
///
/// The stream below may be non-blocking. Then reads and writes return
/// [`io::ErrorKind::WouldBlock`] like its own, and the handshake goes on with
/// every read, write and flush. What is written before it is done waits, and
/// is only sent to a server whose certificate is good.
///
/// Dropping it closes the stream below without telling the other end that
/// nothing is missing: [`finish`](Self::finish) does that.
pub struct TlsStream<S> {
    tls: Connection,
    stream: S,
    /// The last read got everything there was.
    drained: bool,
}

impl<S: Read + Write> TlsStream<S> {
    /// The server's end of a stream that was just accepted.
    pub fn accept(stream: S, identity: &TlsIdentity) -> io::Result<Self> {
        let tls = ServerConnection::new(identity.0.clone()).map_err(invalid)?;
        Ok(Self::new(tls.into(), stream))
    }

    /// The client's end of a stream to `server`, which is the name or
    /// address that its certificate has to be for.
    pub fn connect(stream: S, server: &str, client: &TlsClient) -> io::Result<Self> {
        let name = ServerName::try_from(server.to_owned()).map_err(invalid)?;
        let tls = ClientConnection::new(client.0.clone(), name).map_err(invalid)?;
        Ok(Self::new(tls.into(), stream))
    }

    fn new(tls: Connection, stream: S) -> Self {
        let drained = false;
        Self {
            tls,
            stream,
            drained,
        }
    }

    /// The stream below.
    pub fn stream(&self) -> &S {
        &self.stream
    }

    /// The stream below, for socket options.
    pub fn stream_mut(&mut self) -> &mut S {
        &mut self.stream
    }

    /// Whether the two ends are still agreeing on keys.
    pub fn is_handshaking(&self) -> bool {
        self.tls.is_handshaking()
    }

    /// Whether a read may return something without the stream below having
    /// anything new.
    pub fn has_input(&self) -> bool {
        !self.drained
    }

    /// Whether encrypted bytes wait for room in the stream below. A
    /// [`flush`](Write::flush) sends them.
    pub fn has_output(&self) -> bool {
        self.tls.wants_write()
    }

    /// Tells the other end that nothing more comes. Call
    /// [`flush`](Write::flush) until it succeeds to be sure that it is sent.
    pub fn finish(&mut self) {
        self.tls.send_close_notify();
    }

    fn send(&mut self) -> io::Result<()> {
        while self.tls.wants_write() {
            match self.tls.write_tls(&mut self.stream) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    /// Sends what the stream takes.
    fn try_send(&mut self) -> io::Result<()> {
        match self.send() {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            result => result,
        }
    }

    /// Reads from the stream below once. The result is how much.
    fn receive(&mut self) -> io::Result<usize> {
        let n = self.tls.read_tls(&mut self.stream)?;
        if let Err(error) = self.tls.process_new_packets() {
            // The other end is told why.
            let _ = self.try_send();
            return Err(invalid(error));
        }
        Ok(n)
    }
}

impl<S: Read + Write> Read for TlsStream<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.drained = false;
        loop {
            match self.tls.reader().read(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                result => return result,
            }
            // Answers of the handshake, or new keys. If they fail to go out,
            // what the other end sent before it left still counts.
            let sent = self.try_send();
            match self.receive() {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    sent?;
                    self.drained = true;
                    return Err(e);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
                // Once the stream below ended, `reader` says so next.
                Ok(_) => {}
            }
        }
    }
}

impl<S: Read + Write> Write for TlsStream<S> {
    /// Encrypts some of `buf`. `Ok` says that it was taken, and it is sent as
    /// far as there is room below; see [`has_output`](TlsStream::has_output).
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Nothing new while something waits, so that the other end's pace
        // reaches the writer.
        if !self.tls.is_handshaking() {
            self.send()?;
        }
        loop {
            let n = self.tls.writer().write(buf)?;
            self.try_send()?;
            if n > 0 || buf.is_empty() {
                return Ok(n);
            }
            // As much waits for the handshake as may.
            self.drained = false;
            if self.receive()? == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        self.send()?;
        self.stream.flush()
    }
}
