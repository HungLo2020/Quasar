//! A server for WebSocket clients, against the clients of `tungstenite`.
use quasar_replicate::tls::{Certificates, TlsClient, TlsIdentity, TlsStream, Trust};
use quasar_replicate::websocket::*;
use quasar_replicate::*;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use tungstenite::client::IntoClientRequest;
use tungstenite::protocol::frame::coding::CloseCode;
use tungstenite::{Error, Message, WebSocket};

const LONG: Duration = Duration::from_secs(20);

/// A server that answers every message with the same, on its own thread
/// until the sender is dropped. It says why each client left.
struct Echo {
    addr: SocketAddr,
    _stop: mpsc::Sender<()>,
    thread: JoinHandle<Vec<String>>,
}

impl Echo {
    fn stop(self) -> Vec<String> {
        drop(self._stop);
        self.thread.join().unwrap()
    }
}

fn decide(request: &WebSocketRequest<'_>) -> WebSocketAnswer {
    if request.path() != "/admin" {
        return WebSocketAnswer::Refuse(404);
    }
    if request.header("authorization") != Some("Bearer swordfish") {
        return WebSocketAnswer::Refuse(401);
    }
    match request.protocols().find(|p| *p == "echo-v1") {
        Some(protocol) => WebSocketAnswer::AcceptProtocol(protocol.to_owned()),
        None => WebSocketAnswer::Accept,
    }
}

fn echo<L>(listener: L, addr: SocketAddr, config: WebSocketConfig, streams: StreamConfig) -> Echo
where
    L: WaitListener + Send + 'static,
    L::Stream: WaitStream,
    L::Addr: Send,
{
    let (stop, stopped) = mpsc::channel();
    let mut server = WebSocketListener::new(listener, config, decide).into_server(streams, ());
    let thread = thread::spawn(move || {
        let started = Instant::now();
        let mut reasons = vec![];
        while stopped.try_recv() != Err(mpsc::TryRecvError::Disconnected) {
            server.update(started.elapsed().as_millis() as u64).unwrap();
            while let Some((id, (), packet)) = server.receive() {
                server.send(id, &packet).unwrap();
                if packet == b"bye" {
                    server.disconnect(id, "said bye");
                }
            }
            for event in server.take_events() {
                if let StreamEvent::Disconnected(_, reason) = event {
                    reasons.push(reason);
                }
            }
            server.wait(Some(Duration::from_millis(20))).unwrap();
        }
        reasons
    });
    Echo {
        addr,
        _stop: stop,
        thread,
    }
}

fn plain(config: WebSocketConfig, streams: StreamConfig) -> Echo {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    echo(listener, addr, config, streams)
}

type Reply = tungstenite::handshake::client::Response;

fn connect<S: Read + Write>(
    stream: S,
    url: &str,
    headers: &[(&'static str, &'static str)],
) -> Result<(WebSocket<S>, Reply), u16> {
    let mut request = url.into_client_request().unwrap();
    for (name, value) in headers {
        request.headers_mut().insert(*name, value.parse().unwrap());
    }
    tungstenite::client(request, stream).map_err(|e| match e {
        tungstenite::HandshakeError::Failure(Error::Http(response)) => response.status().as_u16(),
        e => panic!("{e}"),
    })
}

const PASSWORD: (&str, &str) = ("Authorization", "Bearer swordfish");

fn tcp(echo: &Echo) -> TcpStream {
    let stream = TcpStream::connect(echo.addr).unwrap();
    stream.set_read_timeout(Some(LONG)).unwrap();
    stream
}

fn open(echo: &Echo) -> WebSocket<TcpStream> {
    connect(tcp(echo), "ws://localhost/admin", &[PASSWORD])
        .unwrap()
        .0
}

/// The code the server closes with.
fn close_code<S: Read + Write>(socket: &mut WebSocket<S>) -> CloseCode {
    loop {
        match socket.read().unwrap() {
            Message::Close(frame) => return frame.unwrap().code,
            other => assert!(!other.is_close()),
        }
    }
}

#[test]
fn messages_go_both_ways_until_the_client_leaves() {
    let echo = plain(WebSocketConfig::default(), StreamConfig::default());
    let mut socket = open(&echo);
    let large = "ä".repeat(400_000);
    for text in ["", "{\"id\": 1}", &large, "after"] {
        socket.send(Message::text(text)).unwrap();
        assert_eq!(socket.read().unwrap(), Message::text(text));
    }
    socket.close(None).unwrap();
    while socket.read().is_ok() {}
    drop(socket);
    assert_eq!(echo.stop(), ["connection closed"]);
}

#[test]
fn it_works_over_tls_with_a_protocol() {
    let made = rcgen::generate_simple_self_signed(["localhost".to_owned()]).unwrap();
    let (certificate, key) = (made.cert.pem(), made.signing_key.serialize_pem());
    let identity = TlsIdentity::from_pem(certificate.as_bytes(), key.as_bytes()).unwrap();
    let trust = Trust::Only(Certificates::from_pem(certificate.as_bytes()).unwrap());
    let client = TlsClient::new(&trust).unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let config = WebSocketConfig {
        kind: MessageKind::Binary,
        ..Default::default()
    };
    let listener = TlsListener::new(listener, identity);
    let echo = echo(listener, addr, config, StreamConfig::default());

    let stream = TlsStream::connect(tcp(&echo), "localhost", &client).unwrap();
    let offer = ("Sec-WebSocket-Protocol", "echo-v2, echo-v1");
    let (mut socket, reply) = connect(stream, "wss://localhost/admin", &[PASSWORD, offer]).unwrap();
    assert_eq!(reply.headers()["sec-websocket-protocol"], "echo-v1");
    let large: Vec<u8> = (0..900_000u32).map(|i| (i % 251) as u8).collect();
    for bytes in [large, b"bye".to_vec()] {
        socket.send(Message::binary(bytes.clone())).unwrap();
        assert_eq!(socket.read().unwrap(), Message::binary(bytes));
    }
    // The server ends it, after its last message.
    assert_eq!(close_code(&mut socket), CloseCode::Normal);
    assert!(matches!(socket.read(), Err(Error::ConnectionClosed)));
    assert_eq!(echo.stop(), ["said bye"]);
}

#[test]
fn the_game_refuses_whom_it_wants() {
    let echo = plain(WebSocketConfig::default(), StreamConfig::default());
    let refused = |url, headers: &[_]| connect(tcp(&echo), url, headers).err();
    assert_eq!(refused("ws://localhost/other", &[PASSWORD]), Some(404));
    assert_eq!(refused("ws://localhost/admin?x=1", &[]), Some(401));
    let wrong = ("Authorization", "Bearer sword");
    assert_eq!(refused("ws://localhost/admin", &[wrong]), Some(401));
    assert!(open(&echo).can_write());
    let reasons = echo.stop();
    let refusals = reasons.iter().filter(|r| r.contains("refused with status"));
    assert_eq!(refusals.count(), 3);
}

#[test]
fn what_breaks_the_rules_is_disconnected_with_a_reason() {
    let config = WebSocketConfig {
        max_message: 1000,
        ..Default::default()
    };
    let echo = plain(config, StreamConfig::default());
    let mut socket = open(&echo);
    socket.send(Message::text("x".repeat(1000))).unwrap();
    assert_eq!(socket.read().unwrap().len(), 1000);
    socket.send(Message::text("x".repeat(1001))).unwrap();
    assert_eq!(close_code(&mut socket), CloseCode::Size);

    let mut socket = open(&echo);
    socket.send(Message::binary(vec![1, 2, 3])).unwrap();
    assert_eq!(close_code(&mut socket), CloseCode::Unsupported);

    // A web page, not a WebSocket.
    let mut stream = tcp(&echo);
    let request = b"GET /admin HTTP/1.1\r\nHost: localhost\r\n\r\n";
    stream.write_all(request).unwrap();
    assert!(matches!(stream.read(&mut [0; 10]), Ok(0) | Err(_)));
    echo.stop();
}

#[test]
fn quiet_clients_stay_and_lost_or_silent_ones_go() {
    let config = WebSocketConfig {
        handshake_timeout: Duration::from_millis(300),
        ping_after: Duration::from_millis(100),
        ..Default::default()
    };
    let streams = StreamConfig {
        idle_timeout_ms: Some(400),
        ..Default::default()
    };
    let echo = plain(config, streams);
    // It never asks for anything.
    let mut silent = tcp(&echo);
    // It never answers.
    let _lost = open(&echo);
    // It answers pings, but has nothing to say.
    let mut quiet = open(&echo);
    let stream = quiet.get_ref().try_clone().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_millis(20)))
        .unwrap();
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) {
        match quiet.read() {
            Ok(message) => assert!(message.is_ping()),
            Err(Error::Io(_)) => {}
            Err(e) => panic!("{e}"),
        }
    }
    stream.set_read_timeout(Some(LONG)).unwrap();
    quiet.send(Message::text("still here")).unwrap();
    while quiet.read().unwrap() != Message::text("still here") {}
    assert!(matches!(silent.read(&mut [0; 10]), Ok(0) | Err(_)));
    let mut reasons = echo.stop();
    reasons.sort();
    assert_eq!(reasons.len(), 2);
    assert!(reasons[0].contains("no WebSocket request in time"));
    assert_eq!(reasons[1], "timed out");
}

#[test]
fn text_that_is_none_is_refused_when_it_is_sent() {
    let accept = |_: &WebSocketRequest<'_>| WebSocketAnswer::Accept;
    let listener = MemoryListener::new();
    let mut client = listener.connect();
    let listener = WebSocketListener::new(listener, WebSocketConfig::default(), accept);
    let mut server = listener.into_server(StreamConfig::default(), ());
    server.update(0).unwrap();
    let id = server.connections()[0];
    assert!(server.send(id, &[0xff, 0xfe]).is_err());
    // It is still there, and what was sent early comes after the answer.
    server.send(id, b"early").unwrap();
    let request = "GET / HTTP/1.1\r\nHost: a\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
        Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\r\n";
    client.write_all(request.as_bytes()).unwrap();
    server.update(1).unwrap();
    server.update(2).unwrap();
    let mut got = [0; 1000];
    let n = client.read(&mut got).unwrap();
    let got = &got[..n];
    assert!(got.starts_with(b"HTTP/1.1 101"));
    assert!(got.ends_with(b"\r\n\r\n\x81\x05early"));
}
