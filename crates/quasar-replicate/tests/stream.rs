//! Byte-stream connections with a game-defined protocol (#148): VarInt
//! framing, a compression header, a stream cipher switched on mid-stream
//! and the game's own stages, over memory streams and TCP.
use quasar_replicate::stream::{read_varint, write_varint};
use quasar_replicate::*;
use std::io::{self, Write};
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

/// A game's own compression header: VarInt uncompressed length (0 when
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

/// Accepts at most `budget` bytes per write call, then blocks.
struct Trickle {
    budget: usize,
    written: Vec<u8>,
}
impl io::Read for Trickle {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::WouldBlock.into())
    }
}
impl io::Write for Trickle {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.budget == 0 {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let n = data.len().min(self.budget);
        self.budget -= n;
        self.written.extend_from_slice(&data[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn sends_are_numbered_and_reported_once_fully_written() {
    let stream = Trickle {
        budget: 0,
        written: Vec::new(),
    };
    let mut conn = StreamConnection::new(stream, framing(), State::Play);
    conn.set_packet_transform(Some(Box::new(Threshold(64))));
    assert_eq!(conn.send(&[1; 10]).unwrap(), 1);
    // 1-byte VarInt prefix + 1-byte header + 10 bytes.
    assert_eq!(conn.last_frame_sent(), 12);
    assert_eq!(conn.send(&[7; 200]).unwrap(), 2);
    // Compressed: 2 runs (255 max) -> header (2 bytes) + 2 pairs.
    assert_eq!(conn.last_frame_sent(), 1 + 2 + 2);
    assert_eq!(conn.send(&[2; 3]).unwrap(), 3);
    assert_eq!((conn.sent(), conn.written()), (3, 0));
    assert!(!conn.flush(0));
    conn.stream_mut().budget = 13; // the first packet and one byte more
    assert!(!conn.flush(1));
    assert_eq!(conn.written(), 1);
    conn.stream_mut().budget = 4;
    conn.flush(2);
    assert_eq!(conn.written(), 2);
    conn.stream_mut().budget = 100;
    assert!(conn.flush(3));
    assert_eq!(conn.written(), 3);
    assert_eq!(
        conn.stats().bytes_sent as usize,
        conn.stream().written.len()
    );
}

#[test]
fn errors_come_back_typed_and_raw_bytes_can_be_read_first() {
    let (mut peer, ours) = memory_stream_pair();
    let mut conn = StreamConnection::new(ours, framing(), State::Handshake);
    let config = StreamConfig {
        idle_timeout_ms: None,
        ..StreamConfig::default()
    };
    // A legacy request sniffed before any framing applies.
    peer.write_all(&[0xfe, 0x01]).unwrap();
    conn.update(0, &config);
    assert_eq!(conn.peek_raw(), &[0xfe, 0x01]);
    assert_eq!(conn.take_raw(1), vec![0xfe]);
    assert_eq!(conn.take_raw(9), vec![0x01]);
    assert!(conn.peek_raw().is_empty());
    conn.send_raw(b"legacy reply").unwrap();
    // A bad length: typed error, connection still open, error repeats
    // until the game acts.
    peer.write_all(&[0xff, 0xff, 0xff, 0x7f]).unwrap();
    conn.update(1, &config);
    let error = conn.try_next_packet().unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::Framing);
    assert!(conn.is_open());
    assert!(conn.try_next_packet().is_err());
    // The game answers, then closes.
    conn.send(b"disconnect: bad frame").unwrap();
    conn.flush(2);
    conn.close(error.to_string());
    let mut got = vec![0u8; 64];
    let n = io::Read::read(&mut peer, &mut got).unwrap();
    assert!(got[..n].starts_with(b"legacy reply"));
    assert!(got[..n].ends_with(b"disconnect: bad frame"));

    // A bad compressed packet: the frame is consumed, the next one reads.
    let (mut peer, ours) = memory_stream_pair();
    let mut conn = StreamConnection::new(ours, framing(), State::Play);
    conn.set_packet_transform(Some(Box::new(Threshold(64))));
    let mut wire = Vec::new();
    framing().encode(&[5, 2, 9], &mut wire).unwrap(); // claims 5 bytes, decodes 2
    framing().encode(&[0, 42], &mut wire).unwrap();
    peer.write_all(&wire).unwrap();
    conn.update(0, &config);
    let error = conn.try_next_packet().unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::Transform);
    assert_eq!(error.error.kind(), io::ErrorKind::InvalidData);
    assert_eq!(
        conn.try_next_packet().unwrap(),
        Some((State::Play, vec![42]))
    );
    assert_eq!(conn.last_frame_received(), 3);

    // Unframed: whatever arrived is one packet, sends go as they are.
    let (mut peer, ours) = memory_stream_pair();
    let mut conn = StreamConnection::new(ours, framing(), State::Play);
    conn.set_unframed();
    assert!(!conn.is_framed());
    peer.write_all(b"list\n").unwrap();
    conn.update(0, &config);
    assert_eq!(conn.next_packet(), Some((State::Play, b"list\n".to_vec())));
    conn.send(b"ok\n").unwrap();
    conn.flush(1);
    let n = io::Read::read(&mut peer, &mut got).unwrap();
    assert_eq!(&got[..n], b"ok\n");
}

#[test]
fn a_stream_server_can_report_bad_packets_without_closing() {
    let mut server = StreamServer::new(
        MemoryListener::new(),
        StreamConfig::default(),
        framing,
        State::Play,
    );
    let mut client = server.listener().connect();
    server.update(0).unwrap();
    let id = server.connections()[0];
    client.write_all(&[0xff, 0xff, 0xff, 0x7f]).unwrap();
    server.update(1).unwrap();
    let (got, stage, result) = server.receive_checked().unwrap();
    assert_eq!((got, stage), (id, State::Play));
    assert_eq!(result.unwrap_err().kind, StreamErrorKind::Framing);
    assert!(server.connection(id).unwrap().is_open());
    server.disconnect(id, "bad frame");
    assert!(server.connections().is_empty());
}

#[test]
fn packet_links_carry_packets_in_order_with_latency() {
    let config = PacketLinkConfig {
        latency_ms: 50,
        jitter_ms: 20,
        seed: 7,
    };
    let (mut server, mut client) = packet_link_pair(State::Login, config);
    for i in 0..10u8 {
        assert_eq!(client.send(&[i]).unwrap(), u64::from(i) + 1);
    }
    server.update(49);
    assert_eq!(server.next_packet(), None);
    assert_eq!(server.incoming(), 10);
    server.update(100);
    server.set_stage(State::Play);
    let got: Vec<u8> = std::iter::from_fn(|| server.next_packet())
        .map(|(stage, p)| {
            assert_eq!(stage, State::Play);
            p[0]
        })
        .collect();
    assert_eq!(got, (0..10).collect::<Vec<u8>>());
    assert_eq!(client.written(), 10);
    server.send(b"bye").unwrap();
    server.close("done");
    assert!(client.send(b"late").is_err());
    client.update(200);
    // Sent before the close: still delivered.
    assert_eq!(client.next_packet(), Some((State::Login, b"bye".to_vec())));
    assert_eq!(client.closed().as_deref(), Some("done"));
    // Without latency packets arrive at once.
    let (mut a, mut b) = packet_link_pair((), PacketLinkConfig::default());
    a.send(b"x").unwrap();
    assert_eq!(b.next_packet(), Some(((), b"x".to_vec())));
    drop(a);
    assert!(!b.is_open());
}

#[test]
fn buffered_packets_wait_for_a_flush_mark_and_keep_their_encoding() {
    let (a, b) = memory_stream_pair();
    let mut ours = StreamConnection::new(a, framing(), State::Play);
    let mut theirs = StreamConnection::new(b, framing(), State::Play);
    let small = [5u8; 3];
    let big = [9u8; 300];
    assert_eq!(ours.send_buffered(&small).unwrap(), 1);
    // Compression turns on after the first packet was queued: it stays
    // uncompressed, the second is compressed.
    ours.set_packet_transform(Some(Box::new(Threshold(64))));
    assert_eq!(ours.send_buffered(&big).unwrap(), 2);
    assert_eq!(ours.buffered(), 2);
    assert!(ours.flush(0), "nothing up to the barrier");
    assert_eq!(ours.written(), 0);
    theirs.fill(0, 1 << 20);
    assert_eq!(theirs.next_packet(), None, "nothing written yet");
    ours.mark_flush();
    assert_eq!(ours.buffered(), 0);
    assert!(ours.flush(1));
    assert_eq!(ours.written(), 2);
    theirs.fill(1, 1 << 20);
    assert_eq!(theirs.next_packet(), Some((State::Play, small.to_vec())));
    theirs.set_packet_transform(Some(Box::new(Threshold(64))));
    assert_eq!(theirs.next_packet(), Some((State::Play, big.to_vec())));
    // `send` marks the packets queued before it too.
    ours.send_buffered(&[1]).unwrap();
    ours.send_buffered(&[]).unwrap();
    assert!(ours.flush(2));
    assert_eq!((ours.sent(), ours.written(), ours.buffered()), (4, 2, 2));
    assert_eq!(ours.send(&[2]).unwrap(), 5);
    assert!(ours.flush(3));
    assert_eq!(ours.written(), 5);
    theirs.fill(3, 1 << 20);
    let got: Vec<Vec<u8>> = std::iter::from_fn(|| theirs.next_packet().map(|(_, p)| p)).collect();
    assert_eq!(got, [vec![1], vec![], vec![2]]);
}

#[test]
fn packet_links_hold_buffered_packets_until_marked() {
    let (mut server, mut client) = packet_link_pair(State::Play, PacketLinkConfig::default());
    assert_eq!(client.send_buffered(&[1]).unwrap(), 1);
    assert_eq!(client.send_buffered(&[2]).unwrap(), 2);
    assert_eq!((client.buffered(), server.incoming()), (2, 0));
    assert_eq!(client.send(&[3]).unwrap(), 3);
    assert_eq!((client.buffered(), server.incoming()), (0, 3));
    client.send_buffered(&[4]).unwrap();
    client.mark_flush();
    let got: Vec<Vec<u8>> = std::iter::from_fn(|| server.next_packet().map(|(_, p)| p)).collect();
    assert_eq!(got, [vec![1], vec![2], vec![3], vec![4]]);
    assert_eq!(client.written(), 4);
}

#[test]
fn packet_link_latency_changes_on_a_live_link_and_games_pick_each_delay() {
    let (mut a, mut b) = packet_link_pair(0u8, PacketLinkConfig::default());
    assert_eq!(a.latency(), PacketLinkConfig::default());
    a.send(b"now").unwrap();
    assert_eq!(b.next_packet().unwrap().1, b"now");

    // Lag turned on mid-connection: only packets sent from then on wait.
    a.set_latency(PacketLinkConfig {
        latency_ms: 100,
        ..Default::default()
    });
    a.send(b"slow").unwrap();
    b.update(99);
    assert!(b.next_packet().is_none());
    b.update(100);
    assert_eq!(b.next_packet().unwrap().1, b"slow");

    // The game's own jitter: latency plus the chosen extra delay.
    a.update(200);
    a.send_delayed(b"late", 30).unwrap();
    // Turned off again: the next packet waits behind the delayed one.
    a.set_latency(PacketLinkConfig::default());
    a.send(b"after").unwrap();
    b.update(329);
    assert!(b.next_packet().is_none());
    b.update(330);
    assert_eq!(b.next_packet().unwrap().1, b"late");
    assert_eq!(b.next_packet().unwrap().1, b"after");

    // Buffered packets keep their chosen delay until the flush mark.
    a.update(400);
    a.send_buffered_delayed(b"held", 5).unwrap();
    assert!(b.next_packet().is_none());
    a.update(410);
    a.mark_flush();
    b.update(414);
    assert!(b.next_packet().is_none());
    b.update(415);
    assert_eq!(b.next_packet().unwrap().1, b"held");
    assert_eq!(b.incoming(), 0);
}

/// Takes at most `chunk` bytes per write, then blocks once.
struct SlowPeer {
    out: Vec<u8>,
    chunk: usize,
    ready: bool,
}
impl io::Read for SlowPeer {
    fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
        Err(io::ErrorKind::WouldBlock.into())
    }
}
impl io::Write for SlowPeer {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.ready = !self.ready;
        if !self.ready {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let n = data.len().min(self.chunk);
        self.out.extend_from_slice(&data[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// #191: buffers keep a read offset. Every packet, raw take and cipher
/// switch in the middle of a burst must still see exactly the right bytes.
#[test]
fn bursts_survive_partial_takes_cipher_switches_and_partial_writes() {
    let (a, b) = memory_stream_pair();
    let framing = LengthPrefixed::varint(3, 1 << 16);
    let mut sender = StreamConnection::new(a, framing, ());
    let mut receiver = StreamConnection::new(b, framing, ());
    let packet = |i: usize| vec![i as u8; i * 7 % 300];
    // Plain, enciphered, plain again, enciphered with another key, all in
    // one burst.
    let mut packets = 0;
    for key in [None, Some(3), None, Some(200)] {
        sender.set_outbound_cipher(key.map(|k| ciphers(k).0));
        for _ in 0..250 {
            sender.send(&packet(packets)).unwrap();
            packets += 1;
        }
        sender.send_raw(b"tail").unwrap();
    }
    assert!(sender.flush(0));
    receiver.fill(0, 1 << 20);
    let mut i = 0;
    for key in [None, Some(3), None, Some(200)] {
        receiver.set_inbound_cipher(key.map(|k| ciphers(k).1));
        for _ in 0..250 {
            assert_eq!(receiver.next_packet().unwrap().1, packet(i), "packet {i}");
            i += 1;
        }
        assert_eq!(&receiver.peek_raw()[..4], b"tail");
        assert_eq!(receiver.take_raw(3), b"tai");
        assert_eq!(receiver.take_raw(1), b"l");
    }
    assert_eq!(receiver.stats().read_backlog, 0);
    assert!(receiver.next_packet().is_none());

    // A slow peer takes the backlog a few bytes at a time while more is
    // queued behind it.
    let slow = SlowPeer {
        out: Vec::new(),
        chunk: 777,
        ready: false,
    };
    let mut conn = StreamConnection::new(slow, framing, ());
    let mut expected = Vec::new();
    for i in 0..400 {
        let packet = packet(i);
        write_varint(&mut expected, packet.len() as u32);
        expected.extend_from_slice(&packet);
        conn.send(&packet).unwrap();
        conn.flush(0);
        let queued = expected.len() - conn.stream().out.len();
        assert_eq!(conn.stats().write_backlog, queued);
    }
    while !conn.flush(0) {}
    assert_eq!(conn.stream().out, expected);
    assert_eq!(conn.written(), 400);
}

/// #191: taking a burst costs time in proportion to its bytes, not to their
/// square. Counted against the same bytes in small bursts, so a slow machine
/// does not fail it (the old front removal was over 20x here).
#[test]
fn taking_a_burst_scales_with_its_size() {
    let take = |bursts: usize, packets: usize| {
        let (a, b) = memory_stream_pair();
        let framing = LengthPrefixed::varint(3, 1 << 16);
        let mut sender = StreamConnection::new(a, framing, ());
        let mut receiver = StreamConnection::new(b, framing, ());
        let mut time = Duration::ZERO;
        for _ in 0..bursts {
            for _ in 0..packets {
                sender.send(&[7; 20]).unwrap();
            }
            sender.flush(0);
            receiver.fill(0, 1 << 24);
            let start = std::time::Instant::now();
            let mut taken = 0;
            while receiver.next_packet().is_some() {
                taken += 1;
            }
            time += start.elapsed();
            assert_eq!(taken, packets);
        }
        time
    };
    let best = |bursts, packets| (0..5).map(|_| take(bursts, packets)).min().unwrap();
    let (small, large) = (best(64, 390), best(1, 64 * 390));
    println!("64 bursts of 390 packets: {small:?}, one of 24,960: {large:?}");
    assert!(large < small * 6, "{small:?} against {large:?}");
}

#[test]
fn a_packet_that_never_fits_the_read_buffer_is_an_error() {
    let config = StreamConfig {
        max_read_buffer: 40_000,
        ..StreamConfig::default()
    };
    let (mut peer, ours) = memory_stream_pair();
    let mut conn = StreamConnection::new(ours, LengthPrefixed::u32_le(1 << 20), ());
    peer.write_all(&100_000u32.to_le_bytes()).unwrap();
    peer.write_all(&[0; 20_000]).unwrap();
    conn.update(0, &config);
    // It may still come.
    assert!(conn.try_next_packet().unwrap().is_none());
    peer.write_all(&[0; 80_000]).unwrap();
    conn.update(0, &config);
    let error = conn.try_next_packet().unwrap_err();
    assert_eq!(error.kind, StreamErrorKind::Framing);
    assert!(error.to_string().contains("read buffer"), "{error}");
    assert!(conn.next_packet().is_none() && !conn.is_open());
}

#[test]
fn a_varint_ends_after_five_bytes_whatever_the_limit() {
    let mut framing = LengthPrefixed {
        prefix: LengthPrefix::VarInt { max_bytes: 9 },
        max_packet: 10,
    };
    assert!(framing.decode(&[0x80; 4]).unwrap().is_none());
    assert!(framing.decode(&[0x80; 9]).is_err());
}

/// Gives what it is told to: streams, and errors.
struct Doors(Vec<io::Result<MemoryStream>>);

impl StreamListener for Doors {
    type Stream = MemoryStream;
    type Addr = ();
    fn accept(&mut self) -> io::Result<Option<(MemoryStream, ())>> {
        self.0.pop().transpose().map(|s| s.map(|s| (s, ())))
    }
}

#[test]
fn everyone_gets_a_turn_while_nobody_else_can_connect() {
    let config = StreamConfig::default();
    let (mut ends, streams): (Vec<_>, Vec<_>) = (0..3).map(|_| memory_stream_pair()).unzip();
    let mut doors = vec![Err(io::ErrorKind::QuotaExceeded.into())];
    doors.extend(streams.into_iter().rev().map(Ok));
    let mut server = StreamServer::new(Doors(doors), config, || LengthPrefixed::u32_le(9), ());
    for (i, end) in ends.iter_mut().enumerate() {
        for k in 0..3u8 {
            // The second one says something that is none.
            let len = if (i, k) == (1, 1) { 200 } else { 2u32 };
            end.write_all(&len.to_le_bytes()).unwrap();
            end.write_all(&[i as u8, k]).unwrap();
        }
    }
    assert!(server.update(0).is_err());
    let came: Vec<_> = std::iter::from_fn(|| server.receive())
        .map(|(_, (), packet)| [packet[0], packet[1]])
        .collect();
    let order = [[0, 0], [1, 0], [2, 0], [0, 1], [2, 1], [0, 2], [2, 2]];
    assert_eq!(came, order);
    assert_eq!(server.connections().len(), 2);
}
