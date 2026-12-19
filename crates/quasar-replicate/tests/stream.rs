//! Byte-stream connections with a game-defined protocol (#148): VarInt
//! framing, a compression header, a stream cipher switched on mid-stream
//! and the game's own stages, over memory streams and TCP.
use quasar_replicate::stream::{read_varint, write_varint};
use quasar_replicate::*;
use std::io;
use std::net::TcpListener;
use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Handshake,
    Login,
    Configuration,
    Play,
}

/// A stateful stream cipher (each byte also feeds the key stream, like
/// CFB8), so bytes deciphered in the wrong order or with the wrong state
/// come out wrong.
struct Feedback {
    state: u8,
    encrypt: bool,
}
impl StreamCipher for Feedback {
    fn apply(&mut self, data: &mut [u8]) {
        for b in data {
            let out = *b ^ self.state;
            let cipher = if self.encrypt { out } else { *b };
            self.state = self.state.wrapping_mul(31).wrapping_add(cipher);
            *b = out;
        }
    }
}
fn ciphers(key: u8) -> (Box<dyn StreamCipher>, Box<dyn StreamCipher>) {
    (
        Box::new(Feedback {
            state: key,
            encrypt: true,
        }),
        Box::new(Feedback {
            state: key,
            encrypt: false,
        }),
    )
}

/// Minecraft-style compression header: VarInt uncompressed length (0 when
/// under the threshold), then the body (here run-length coded).
struct Threshold(usize);
impl PacketTransform for Threshold {
    fn encode(&mut self, packet: Vec<u8>) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        if packet.len() < self.0 {
            write_varint(&mut out, 0);
            out.extend_from_slice(&packet);
        } else {
            write_varint(&mut out, packet.len() as u32);
            for chunk in packet.chunk_by(|a, b| a == b) {
                for part in chunk.chunks(255) {
                    out.extend_from_slice(&[part.len() as u8, part[0]]);
                }
            }
        }
        Ok(out)
    }
    fn decode(&mut self, packet: Vec<u8>) -> io::Result<Vec<u8>> {
        let (len, head) = read_varint(&packet, 5)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "short"))?;
        let body = &packet[head..];
        if len == 0 {
            return Ok(body.to_vec());
        }
        let out: Vec<u8> = body
            .chunks(2)
            .flat_map(|c| std::iter::repeat_n(c[1], c[0] as usize))
            .collect();
        if out.len() != len as usize {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "bad length"));
        }
        Ok(out)
    }
}

fn framing() -> LengthPrefixed {
    LengthPrefixed::varint(3, 2 << 20)
}

fn drain<L: StreamListener>(server: &mut StreamServer<L, State>) -> Vec<(State, Vec<u8>)> {
    let mut got = Vec::new();
    while let Some((_, stage, packet)) = server.receive() {
        got.push((stage, packet));
    }
    got
}

#[test]
fn varint_framing_round_trips_and_rejects_oversized_lengths() {
    let mut f = LengthPrefixed::varint(3, 300);
    let mut out = Vec::new();
    f.encode(&[7; 200], &mut out).unwrap();
    assert_eq!(&out[..2], &[0xc8, 0x01]);
    let frame = f.decode(&out).unwrap().unwrap();
    assert_eq!(frame.consumed, 202);
    assert_eq!(frame.packet, 2..202);
    assert_eq!(f.decode(&out[..100]).unwrap(), None, "partial");
    assert!(f.encode(&[0; 301], &mut Vec::new()).is_err());
    let mut big = Vec::new();
    write_varint(&mut big, 301);
    assert!(f.decode(&big).is_err(), "over the cap");
    assert!(
        f.decode(&[0x80, 0x80, 0x80, 0x01]).is_err(),
        "prefix too long"
    );
}

#[test]
fn game_protocol_with_stages_compression_and_a_mid_stream_cipher() {
    let mut server = StreamServer::new(
        MemoryListener::new(),
        StreamConfig::default(),
        framing,
        State::Handshake,
    );
    let stream = server.listener().connect();
    let mut client = StreamConnection::new(stream, framing(), State::Handshake);
    let config = StreamConfig::default();

    // Handshake -> login.
    client.send(b"hello").unwrap();
    client.set_stage(State::Login);
    client.send(b"login start").unwrap();
    client.update(1, &config);
    server.update(1).unwrap();
    let events = server.take_events();
    let StreamEvent::Connected(id, 0) = events[0] else {
        panic!("{events:?}")
    };
    let (_, stage, packet) = server.receive().unwrap();
    assert_eq!(
        (stage, packet.as_slice()),
        (State::Handshake, &b"hello"[..])
    );
    server.set_stage(id, State::Login);
    let (_, stage, packet) = server.receive().unwrap();
    assert_eq!(
        (stage, packet.as_slice()),
        (State::Login, &b"login start"[..])
    );

    // The server asks for encryption; the client answers and then turns
    // its cipher on at once, sending more in the same burst: the server
    // reads those bytes before it has the key.
    server.send(id, b"encryption request").unwrap();
    server.update(2).unwrap();
    client.update(2, &config);
    assert_eq!(
        client.next_packet().unwrap().1,
        b"encryption request".to_vec()
    );
    client.send(b"encryption response").unwrap();
    let (out, inbound) = ciphers(42);
    client.set_ciphers(Some(out), Some(inbound));
    client.send(b"first encrypted").unwrap();
    client.set_packet_transform(Some(Box::new(Threshold(16))));
    client.send(&[9; 400]).unwrap();
    client.send(b"tiny").unwrap();
    client.update(3, &config);
    server.update(3).unwrap();
    let (_, _, packet) = server.receive().unwrap();
    assert_eq!(packet, b"encryption response".to_vec());
    let (out, inbound) = ciphers(42);
    let conn = server.connection_mut(id).unwrap();
    conn.set_ciphers(Some(out), Some(inbound));
    assert_eq!(server.receive().unwrap().2, b"first encrypted".to_vec());
    server
        .connection_mut(id)
        .unwrap()
        .set_packet_transform(Some(Box::new(Threshold(16))));
    assert_eq!(server.receive().unwrap().2, vec![9; 400]);
    assert_eq!(server.receive().unwrap().2, b"tiny".to_vec());

    // Login -> configuration -> play -> back to configuration.
    for stage in [State::Configuration, State::Play, State::Configuration] {
        server.set_stage(id, stage);
        server.send(id, format!("{stage:?}").as_bytes()).unwrap();
        server.update(4).unwrap();
        client.update(4, &config);
        let (_, packet) = client.next_packet().unwrap();
        assert_eq!(packet, format!("{stage:?}").into_bytes());
        client.set_stage(stage);
        client.send(b"ack").unwrap();
        client.update(4, &config);
        server.update(4).unwrap();
        assert_eq!(drain(&mut server), vec![(stage, b"ack".to_vec())]);
    }
    let stats = server.connection(id).unwrap().stats();
    assert_eq!(stats.packets_received, 9);
    assert!(stats.bytes_received < 200, "compressed: {stats:?}");

    // Closing the client: the server reports it after its last packet.
    client.send(b"bye").unwrap();
    client.update(5, &config);
    drop(client);
    server.update(5).unwrap();
    assert_eq!(
        drain(&mut server),
        vec![(State::Configuration, b"bye".to_vec())]
    );
    assert_eq!(
        server.take_events(),
        vec![StreamEvent::Disconnected(id, "connection closed".into())]
    );
    assert!(server.connections().is_empty());
}

#[test]
fn bad_frames_idle_peers_and_full_write_buffers_close_connections() {
    let config = StreamConfig {
        idle_timeout_ms: Some(100),
        max_write_buffer: 1000,
        ..StreamConfig::default()
    };
    let mut server = StreamServer::new(MemoryListener::new(), config.clone(), framing, State::Play);
    let mut raw = server.listener().connect();
    let idle = server.listener().connect();
    let quiet = server.listener().connect();
    server.update(0).unwrap();
    let ids = server.connections();
    use std::io::Write;
    raw.write_all(&[0xff, 0xff, 0xff, 0x7f]).unwrap(); // a length over the cap
    server.update(10).unwrap();
    assert_eq!(server.receive(), None);
    // The idle one times out; the quiet one never reads what we send it.
    for _ in 0..3 {
        server.send(ids[2], &[0; 600]).unwrap();
    }
    server.update(200).unwrap();
    assert_eq!(server.receive(), None);
    let events = server.take_events();
    assert!(events.contains(&StreamEvent::Connected(ids[0], 0)));
    let closed: Vec<_> = events
        .into_iter()
        .filter_map(|e| match e {
            StreamEvent::Disconnected(id, reason) => Some((id, reason)),
            _ => None,
        })
        .collect();
    assert_eq!(closed.len(), 3, "{closed:?}");
    assert!(closed[0].1.starts_with("bad frame"), "{closed:?}");
    assert_eq!(closed[1].1, "timed out");
    // Memory streams accept every write, so the quiet one timed out too:
    // the write limit is checked on a stream that blocks (below).
    drop((idle, quiet));

    // A stream that never accepts bytes: the write buffer fills.
    struct Stuck;
    impl io::Read for Stuck {
        fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::WouldBlock.into())
        }
    }
    impl io::Write for Stuck {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::ErrorKind::WouldBlock.into())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let mut stuck = StreamConnection::new(Stuck, framing(), ());
    stuck.update(0, &config);
    stuck.send(&[1; 800]).unwrap();
    stuck.update(1, &config);
    assert!(stuck.is_open());
    stuck.send(&[1; 800]).unwrap();
    stuck.update(2, &config);
    assert_eq!(stuck.closed(), Some("write buffer full"));
}

#[test]
fn the_read_buffer_limit_applies_backpressure() {
    let (mut ours, theirs) = memory_stream_pair();
    use std::io::Write;
    ours.write_all(&[0u8; 100_000]).unwrap();
    let config = StreamConfig {
        max_read_buffer: 20_000,
        idle_timeout_ms: None,
        ..StreamConfig::default()
    };
    let mut conn = StreamConnection::new(theirs, LengthPrefixed::u32_le(1 << 20), ());
    conn.update(0, &config);
    let backlog = conn.stats().read_backlog;
    assert!((20_000..40_000).contains(&backlog), "{backlog}");
}

#[test]
fn stream_server_over_tcp() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let mut server = StreamServer::new(listener, StreamConfig::default(), framing, State::Login);
    let stream = stream::connect_tcp(addr, Duration::from_secs(5)).unwrap();
    let mut client = StreamConnection::new(stream, framing(), State::Login);
    let config = StreamConfig::default();
    client.send(&vec![5; 70_000]).unwrap();
    let mut got = None;
    for now in 0..2000 {
        client.update(now, &config);
        server.update(now).unwrap();
        if let Some(packet) = server.receive() {
            got = Some(packet);
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    let (id, stage, packet) = got.expect("received over TCP");
    assert_eq!((stage, packet.len()), (State::Login, 70_000));
    assert!(matches!(server.addr(id), Some(a) if a.ip().is_loopback()));
}
