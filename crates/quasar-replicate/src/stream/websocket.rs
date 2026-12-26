//! A server for WebSocket clients: browsers, and programs in any language.
//!
//! [`WebSocketListener`] goes around another listener, a
//! [`TcpListener`](std::net::TcpListener) or a `TlsListener` around one, and
//! [`into_server`](WebSocketListener::into_server) makes it a
//! [`StreamServer`], where each packet is one message.
use super::{ByteStream, Frame, Framing, StreamConfig, StreamListener, StreamServer};
use crate::wait::{WaitListener, WaitStream, Waiter};
use std::io::{self, Read, Write};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tungstenite::handshake::server::{ErrorResponse, Request, Response, ServerHandshake};
use tungstenite::handshake::{HandshakeError, MidHandshake};
use tungstenite::http::{HeaderValue, StatusCode, header};
use tungstenite::protocol::frame::{CloseFrame, coding::CloseCode};
use tungstenite::{Error, Message, WebSocket, protocol::WebSocketConfig as Limits};

/// What the messages of a connection are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MessageKind {
    /// UTF-8, such as JSON.
    #[default]
    Text,
    /// Any bytes.
    Binary,
}

/// Settings of a [`WebSocketListener`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebSocketConfig {
    /// What both ends send. A client that sends the other kind is
    /// disconnected.
    pub kind: MessageKind,
    /// The largest message accepted, in bytes. A client that sends a larger
    /// one is disconnected.
    pub max_message: usize,
    /// How long a client may take to ask for a WebSocket.
    pub handshake_timeout: Duration,
    /// Asks a client that was silent for this long whether it is still there.
    /// Has to be shorter than [`StreamConfig::idle_timeout_ms`], which then
    /// only ends connections that are lost.
    pub ping_after: Duration,
}

impl Default for WebSocketConfig {
    fn default() -> Self {
        Self {
            kind: MessageKind::Text,
            max_message: 1 << 20,
            handshake_timeout: Duration::from_secs(10),
            ping_after: Duration::from_secs(10),
        }
    }
}

/// What a client asks for when it connects.
#[derive(Clone, Copy, Debug)]
pub struct WebSocketRequest<'a>(&'a Request);

impl<'a> WebSocketRequest<'a> {
    /// The path of the address, such as `/admin`.
    pub fn path(&self) -> &'a str {
        self.0.uri().path()
    }

    /// What follows the `?` in the address.
    pub fn query(&self) -> Option<&'a str> {
        self.0.uri().query()
    }

    /// A header, such as `Authorization` or `Origin`. The case of the name
    /// doesn't matter. `None` if it is missing or not plain text.
    pub fn header(&self, name: &str) -> Option<&'a str> {
        self.0.headers().get(name)?.to_str().ok()
    }

    /// The protocols on top of WebSocket that the client offers, best first.
    pub fn protocols(&self) -> impl Iterator<Item = &'a str> {
        let headers = self.0.headers().get_all(header::SEC_WEBSOCKET_PROTOCOL);
        let lists = headers.iter().filter_map(|value| value.to_str().ok());
        lists.flat_map(|list| list.split(',')).map(str::trim)
    }
}

/// The answer to a [`WebSocketRequest`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebSocketAnswer {
    Accept,
    /// Accepts with one of the [protocols](WebSocketRequest::protocols) the
    /// client offered.
    AcceptProtocol(String),
    /// Refuses with an HTTP status, such as 401 for a wrong password or 404
    /// for a wrong path.
    Refuse(u16),
}

type Decide = Arc<dyn Fn(&WebSocketRequest<'_>) -> WebSocketAnswer + Send + Sync>;
type OnRequest = Box<dyn FnOnce(&Request, Response) -> Result<Response, ErrorResponse> + Send>;

/// A listener for WebSocket clients, around another one.
pub struct WebSocketListener<L> {
    listener: L,
    config: WebSocketConfig,
    decide: Decide,
}

impl<L: StreamListener> WebSocketListener<L> {
    /// `decide` is asked about every client, on the thread that updates the
    /// server. Check here who it is. A website can make its visitors'
    /// browsers connect to any address, also one that only they reach, so if
    /// browsers may connect, check the `Origin` header too.
    pub fn new(
        listener: L,
        config: WebSocketConfig,
        decide: impl Fn(&WebSocketRequest<'_>) -> WebSocketAnswer + Send + Sync + 'static,
    ) -> Self {
        let decide = Arc::new(decide);
        Self {
            listener,
            config,
            decide,
        }
    }

    /// The listener below.
    pub fn listener(&self) -> &L {
        &self.listener
    }

    /// The listener below, such as to give a `TlsListener` a new certificate.
    pub fn listener_mut(&mut self) -> &mut L {
        &mut self.listener
    }

    /// A server where every packet is one message. Leave its connections'
    /// framing, ciphers and packet transform alone.
    ///
    /// It reports a client as connected before `decide` was asked. Whatever
    /// is sent before that waits, and a refused client gets none of it.
    pub fn into_server<St: Copy>(
        self,
        mut config: StreamConfig,
        stage: St,
    ) -> StreamServer<Self, St> {
        let room = self.config.max_message.saturating_add(2 * PREFIX);
        config.max_read_buffer = config.max_read_buffer.max(room);
        let kind = self.config.kind;
        StreamServer::new(self, config, move || Messages(kind), stage)
    }
}

impl<L: StreamListener> StreamListener for WebSocketListener<L> {
    type Stream = WebSocketStream<L::Stream>;
    type Addr = L::Addr;
    fn accept(&mut self) -> io::Result<Option<(Self::Stream, L::Addr)>> {
        let Some((stream, addr)) = self.listener.accept()? else {
            return Ok(None);
        };
        let decide = self.decide.clone();
        let on_request: OnRequest =
            Box::new(move |request, response| answer(decide(&WebSocketRequest(request)), response));
        let limits = Limits::default()
            .read_buffer_size(16 << 10)
            .write_buffer_size(16 << 10)
            .max_message_size(Some(self.config.max_message))
            .max_frame_size(Some(self.config.max_message));
        let below = Below {
            stream,
            blocked: false,
        };
        let handshake = ServerHandshake::start(below, on_request, Some(limits));
        let stream = WebSocketStream {
            state: State::Handshake(Box::new(handshake)),
            config: self.config.clone(),
            finish: L::finish,
            heard: Instant::now(),
            pinged: false,
            drained: false,
            incoming: Vec::new(),
            taken: 0,
            outgoing: Vec::new(),
        };
        Ok(Some((stream, addr)))
    }
    fn finish(stream: &mut Self::Stream) -> bool {
        let State::Open(socket) = &mut stream.state else {
            return false;
        };
        // The client answers it, and then the connection is over.
        let _ = socket.close(Some(CloseFrame {
            code: CloseCode::Normal,
            reason: "".into(),
        }));
        true
    }
}

impl<L: WaitListener> WaitListener for WebSocketListener<L> {
    fn waiter(&self) -> io::Result<Waiter> {
        self.listener.waiter()
    }
}

// The size is tungstenite's choice.
#[allow(clippy::result_large_err)]
fn answer(answer: WebSocketAnswer, mut response: Response) -> Result<Response, ErrorResponse> {
    let refuse = |status: StatusCode| {
        let mut response = ErrorResponse::new(None);
        *response.status_mut() = status;
        let headers = response.headers_mut();
        headers.insert(header::CONTENT_LENGTH, HeaderValue::from_static("0"));
        headers.insert(header::CONNECTION, HeaderValue::from_static("close"));
        Err(response)
    };
    match answer {
        WebSocketAnswer::Accept => Ok(response),
        WebSocketAnswer::AcceptProtocol(protocol) => match HeaderValue::from_str(&protocol) {
            Ok(protocol) => {
                let headers = response.headers_mut();
                headers.insert(header::SEC_WEBSOCKET_PROTOCOL, protocol);
                Ok(response)
            }
            Err(_) => refuse(StatusCode::INTERNAL_SERVER_ERROR),
        },
        WebSocketAnswer::Refuse(status) => {
            let status = StatusCode::from_u16(status).ok();
            // Anything else would not be a refusal.
            let status = status.filter(|s| s.is_client_error() || s.is_server_error());
            refuse(status.unwrap_or(StatusCode::FORBIDDEN))
        }
    }
}

/// Bytes of the length in front of each message, between a
/// [`WebSocketStream`] and the [`Messages`] of its connection.
const PREFIX: usize = 4;

fn length(bytes: &[u8]) -> Option<usize> {
    let prefix = bytes.first_chunk::<PREFIX>()?;
    Some(u32::from_le_bytes(*prefix) as usize)
}

/// Turns what a [`WebSocketStream`] gives into packets.
struct Messages(MessageKind);

impl Framing for Messages {
    fn encode(&mut self, packet: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
        let refuse = |why: &str| Err(io::Error::new(io::ErrorKind::InvalidInput, why));
        if self.0 == MessageKind::Text && std::str::from_utf8(packet).is_err() {
            return refuse("a text message has to be UTF-8");
        }
        let Ok(length) = u32::try_from(packet.len()) else {
            return refuse("message too large");
        };
        out.extend_from_slice(&length.to_le_bytes());
        out.extend_from_slice(packet);
        Ok(())
    }

    fn decode(&mut self, buffer: &[u8]) -> io::Result<Option<Frame>> {
        let end = length(buffer).map(|length| PREFIX + length);
        let end = end.filter(|end| buffer.len() >= *end);
        Ok(end.map(|consumed| Frame {
            consumed,
            packet: PREFIX..consumed,
        }))
    }
}

/// The stream below, and whether it had no room for the last write.
#[derive(Debug)]
struct Below<S> {
    stream: S,
    blocked: bool,
}

impl<S> Below<S> {
    fn note<T>(&mut self, result: io::Result<T>) -> io::Result<T> {
        self.blocked = matches!(&result, Err(e) if e.kind() == io::ErrorKind::WouldBlock);
        result
    }
}

impl<S: Read> Read for Below<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.stream.read(buf)
    }
}

impl<S: Write> Write for Below<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let result = self.stream.write(buf);
        self.note(result)
    }
    fn flush(&mut self) -> io::Result<()> {
        let result = self.stream.flush();
        self.note(result)
    }
}

type Handshake<S> = MidHandshake<ServerHandshake<Below<S>, OnRequest>>;

enum State<S: ByteStream> {
    Handshake(Box<Handshake<S>>),
    Open(Box<WebSocket<Below<S>>>),
    Closed,
}

/// The stream of one WebSocket client in a [`StreamServer`]. It is made for
/// [`WebSocketListener::into_server`] and is of no use without it.
pub struct WebSocketStream<S: ByteStream> {
    state: State<S>,
    config: WebSocketConfig,
    /// Ends the stream below.
    finish: fn(&mut S) -> bool,
    /// When the client last sent something, or connected.
    heard: Instant,
    pinged: bool,
    /// The last read got everything there was.
    drained: bool,
    /// The last message with its length, of which `taken` bytes were read.
    incoming: Vec<u8>,
    taken: usize,
    /// The beginning of the next message with its length.
    outgoing: Vec<u8>,
}

impl<S: ByteStream> WebSocketStream<S> {
    /// The stream below. `None` once it is closed.
    pub fn stream(&self) -> Option<&S> {
        match &self.state {
            State::Handshake(handshake) => Some(&handshake.get_ref().get_ref().stream),
            State::Open(socket) => Some(&socket.get_ref().stream),
            State::Closed => None,
        }
    }

    /// Whether the client asked and was accepted, and hasn't left.
    pub fn is_open(&self) -> bool {
        matches!(self.state, State::Open(_))
    }

    /// Goes on with the handshake until it is done.
    fn open(&mut self) -> io::Result<()> {
        let State::Handshake(_) = &self.state else {
            return Ok(());
        };
        if self.heard.elapsed() > self.config.handshake_timeout {
            let why = "no WebSocket request in time";
            return Err(io::Error::new(io::ErrorKind::TimedOut, why));
        }
        let State::Handshake(handshake) = std::mem::replace(&mut self.state, State::Closed) else {
            unreachable!("just seen");
        };
        match handshake.handshake() {
            Ok(socket) => {
                self.state = State::Open(Box::new(socket));
                self.heard = Instant::now();
                Ok(())
            }
            Err(HandshakeError::Interrupted(handshake)) => {
                self.state = State::Handshake(Box::new(handshake));
                Err(io::ErrorKind::WouldBlock.into())
            }
            Err(HandshakeError::Failure(Error::Http(response))) => {
                let why = format!("refused with status {}", response.status().as_u16());
                Err(io::Error::new(io::ErrorKind::PermissionDenied, why))
            }
            Err(HandshakeError::Failure(error)) => Err(broken(error)),
        }
    }

    fn socket(&mut self) -> io::Result<&mut WebSocket<Below<S>>> {
        match &mut self.state {
            State::Open(socket) => Ok(socket),
            State::Handshake(_) => Err(io::ErrorKind::WouldBlock.into()),
            State::Closed => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// Asks a silent client whether it is still there.
    fn ping(&mut self) -> io::Result<()> {
        if self.pinged || self.heard.elapsed() < self.config.ping_after {
            return Ok(());
        }
        self.pinged = true;
        let socket = self.socket()?;
        sent(socket.write(Message::Ping(Default::default())))?;
        sent(socket.flush())
    }

    /// Reads one message into `incoming`. `false` when the client left.
    fn receive(&mut self) -> io::Result<bool> {
        let kind = self.config.kind;
        let finish = self.finish;
        let socket = self.socket()?;
        let message = match socket.read() {
            Ok(message) => message,
            Err(Error::ConnectionClosed | Error::AlreadyClosed) => {
                finish(&mut socket.get_mut().stream);
                return Ok(false);
            }
            Err(Error::Io(error)) => return Err(error),
            Err(error) => {
                let code = match &error {
                    Error::Capacity(_) => CloseCode::Size,
                    Error::Utf8(_) => CloseCode::Invalid,
                    _ => CloseCode::Protocol,
                };
                let error = broken(error);
                self.give_up(code);
                return Err(error);
            }
        };
        self.heard = Instant::now();
        self.pinged = false;
        let bytes: &[u8] = match (&message, kind) {
            (Message::Text(text), MessageKind::Text) => text.as_bytes(),
            (Message::Binary(bytes), MessageKind::Binary) => bytes,
            (Message::Text(_) | Message::Binary(_), _) => {
                self.give_up(CloseCode::Unsupported);
                let why = "text where binary was expected, or the reverse";
                return Err(io::Error::new(io::ErrorKind::InvalidData, why));
            }
            // tungstenite answers pings and closing by itself. For the
            // connection it is a sign of life.
            _ => return Err(io::ErrorKind::Interrupted.into()),
        };
        self.taken = 0;
        self.incoming.clear();
        // Small ones again after a large one.
        self.incoming.shrink_to(64 << 10);
        // `max_message` fits, or its `StreamServer` couldn't read it anyway.
        let length = bytes.len() as u32;
        self.incoming.extend_from_slice(&length.to_le_bytes());
        self.incoming.extend_from_slice(bytes);
        Ok(true)
    }

    /// Tells the client why it is disconnected, if there is room.
    fn give_up(&mut self, code: CloseCode) {
        if let State::Open(socket) = &mut self.state {
            let reason = "".into();
            let _ = socket.close(Some(CloseFrame { code, reason }));
        }
    }
}

/// tungstenite keeps what found no room, and a flush sends it.
fn sent(result: Result<(), Error>) -> io::Result<()> {
    match result {
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => Ok(()),
        result => result.map_err(broken),
    }
}

fn broken(error: Error) -> io::Error {
    match error {
        Error::Io(error) => error,
        Error::ConnectionClosed | Error::AlreadyClosed => io::ErrorKind::BrokenPipe.into(),
        Error::Protocol(tungstenite::error::ProtocolError::ResetWithoutClosingHandshake) => {
            io::ErrorKind::UnexpectedEof.into()
        }
        error => io::Error::new(io::ErrorKind::InvalidData, error),
    }
}

impl<S: ByteStream> Read for WebSocketStream<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.drained = false;
        if self.taken == self.incoming.len() {
            let received = self.open().and_then(|()| {
                self.ping()?;
                self.receive()
            });
            match received {
                Ok(true) => {}
                Ok(false) => return Ok(0),
                Err(error) => {
                    self.drained = error.kind() == io::ErrorKind::WouldBlock;
                    return Err(error);
                }
            }
        }
        let n = (&self.incoming[self.taken..]).read(buf)?;
        self.taken += n;
        Ok(n)
    }
}

impl<S: ByteStream> Write for WebSocketStream<S> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // One message at a time, so that the client's pace reaches the server.
        self.socket()?.flush().map_err(broken)?;
        let end = length(&self.outgoing).map_or(PREFIX, |length| PREFIX + length);
        let n = buf.len().min(end - self.outgoing.len());
        self.outgoing.extend_from_slice(&buf[..n]);
        if length(&self.outgoing).is_some_and(|length| PREFIX + length == self.outgoing.len()) {
            let message = std::mem::take(&mut self.outgoing).split_off(PREFIX);
            let message = match self.config.kind {
                MessageKind::Text => {
                    let text = String::from_utf8(message);
                    let text = text.map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
                    Message::Text(text.into())
                }
                MessageKind::Binary => Message::Binary(message.into()),
            };
            let socket = self.socket()?;
            sent(socket.write(message))?;
            sent(socket.flush())?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        match &mut self.state {
            State::Open(socket) => socket.flush().map_err(broken),
            _ => Ok(()),
        }
    }
}

impl<S: WaitStream> WaitStream for WebSocketStream<S> {
    fn waiter(&self) -> io::Result<Waiter> {
        match self.stream() {
            Some(stream) => stream.waiter(),
            None => Err(io::ErrorKind::NotConnected.into()),
        }
    }

    fn has_input(&self) -> bool {
        !self.drained || self.stream().is_some_and(WaitStream::has_input)
    }

    fn wants_write(&self, backlog: bool) -> bool {
        match &self.state {
            // During the handshake more to write changes nothing.
            State::Handshake(handshake) => {
                let below = handshake.get_ref().get_ref();
                below.stream.wants_write(below.blocked)
            }
            State::Open(socket) => {
                let below = socket.get_ref();
                below.stream.wants_write(backlog || below.blocked)
            }
            State::Closed => false,
        }
    }
}
