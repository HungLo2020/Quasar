//! Headless client/server tests over every transport.
use quasar_net::{AnyAddr, AnyTransport};
use quasar_replicate::*;
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Run-length coding, to prove the compression hook.
struct Rle;
impl Compression for Rle {
    fn compress(&self, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < data.len() {
            let b = data[i];
            let mut n = 1;
            while i + n < data.len() && data[i + n] == b && n < 255 {
                n += 1;
            }
            out.extend_from_slice(&[n as u8, b]);
            i += n;
        }
        out
    }
    fn decompress(&self, data: &[u8]) -> Option<Vec<u8>> {
        if !data.len().is_multiple_of(2) {
            return None;
        }
        Some(
            data.chunks(2)
                .flat_map(|c| std::iter::repeat_n(c[1], c[0] as usize))
                .collect(),
        )
    }
}

/// XOR with a key: proves the hook, protects nothing.
struct Xor(u8);
impl Encryption for Xor {
    fn encrypt(&self, data: &mut [u8]) {
        data.iter_mut().for_each(|b| *b ^= self.0);
    }
    fn decrypt(&self, data: &mut [u8]) {
        self.encrypt(data);
    }
}

fn message(i: u32) -> Vec<u8> {
    // Every seventh message is large enough to fragment.
    let len = if i.is_multiple_of(7) {
        5000
    } else {
        20 + i as usize % 50
    };
    let mut m = i.to_le_bytes().to_vec();
    m.extend((0..len).map(|k| (k as u32 / 64 + i) as u8));
    m
}

fn index(payload: &[u8]) -> u32 {
    u32::from_le_bytes(payload[..4].try_into().unwrap())
}

/// Plays a full session: connect, stages, hooks, reliable traffic both ways
/// and unreliable traffic. `tick` advances the clock and the network.
fn session<S: Transport, C: Transport>(
    server: &mut Server<S>,
    clients: &mut [Client<C>],
    mut tick: impl FnMut(u64),
    step_ms: u64,
    max_steps: u64,
) {
    let mut now = 0;
    let messages = 60u32;
    let mut server_got: Vec<Vec<u32>> = vec![Vec::new(); clients.len()];
    let mut client_got: Vec<Vec<u32>> = vec![Vec::new(); clients.len()];
    let mut client_stages: Vec<Vec<Stage>> = vec![Vec::new(); clients.len()];
    let mut unreliable = vec![0; clients.len()];
    let mut sent = false;
    let mut connected = Vec::new();
    for _ in 0..max_steps {
        now += step_ms;
        server.update(now).unwrap();
        for c in clients.iter_mut() {
            c.update(now).unwrap();
        }
        tick(now);
        for event in server.take_events() {
            match event {
                Event::Connected(id) => {
                    connected.push(id);
                    server.set_stage(id, Stage::Configuration);
                    server.send(id, Channel::Reliable, b"config");
                    server.set_stage(id, Stage::Play);
                    server.enable_hooks(id, true, true);
                }
                Event::Message {
                    connection,
                    payload,
                    stage,
                    channel: Channel::Reliable,
                } => {
                    assert_eq!(stage, Stage::Play);
                    let slot = connected.iter().position(|c| *c == connection).unwrap();
                    assert_eq!(payload, message(index(&payload)), "intact");
                    server_got[slot].push(index(&payload));
                }
                _ => {}
            }
        }
        for (i, c) in clients.iter_mut().enumerate() {
            for event in c.take_events() {
                match event {
                    Event::StageChanged(_, stage) => {
                        client_stages[i].push(stage);
                        if stage == Stage::Play {
                            c.enable_hooks(true, true);
                        }
                    }
                    Event::Message {
                        payload,
                        stage,
                        channel,
                        ..
                    } => match channel {
                        Channel::Reliable if payload == b"config" => {
                            assert_eq!(stage, Stage::Configuration, "in order with stages")
                        }
                        Channel::Reliable => {
                            assert_eq!(payload, message(index(&payload)));
                            client_got[i].push(index(&payload));
                        }
                        Channel::Unreliable => unreliable[i] += 1,
                    },
                    _ => {}
                }
            }
        }
        if !sent && clients.iter().all(|c| c.stage() == Some(Stage::Play)) {
            sent = true;
            for (i, c) in clients.iter_mut().enumerate() {
                for m in 0..messages {
                    c.send(Channel::Reliable, &message(m));
                    c.send(Channel::Unreliable, b"ping");
                }
                let id = connected[i];
                for m in 0..messages {
                    server.send(id, Channel::Reliable, &message(m));
                }
            }
        }
        let done = sent
            && server_got.iter().all(|g| g.len() == messages as usize)
            && client_got.iter().all(|g| g.len() == messages as usize);
        if done {
            break;
        }
    }
    let expected: Vec<u32> = (0..messages).collect();
    for i in 0..clients.len() {
        assert_eq!(client_stages[i], [Stage::Configuration, Stage::Play]);
        assert_eq!(server_got[i], expected, "client {i} -> server, in order");
        assert_eq!(client_got[i], expected, "server -> client {i}, in order");
        assert!(unreliable[i] <= messages as usize);
        let stats = server.stats(connected[i]).unwrap();
        assert!(
            stats.rtt_ms > 0.0 && stats.bytes_sent > 0 && stats.delivered > 0,
            "{stats:?}"
        );
    }
}

#[test]
fn memory_network_with_latency_jitter_loss_and_duplication() {
    let network = MemoryNetwork::new(
        LinkConditions {
            latency: 2,
            jitter: 3,
            loss: 0.1,
            duplicate: 0.05,
        },
        7,
    );
    let server_end = network.endpoint();
    let address = server_end.address();
    let mut server = Server::new(server_end, EndpointConfig::default());
    server.set_compression(Rle);
    server.set_encryption(Xor(0x5a));
    let mut clients: Vec<_> = (0..3)
        .map(|i| {
            let mut c = Client::new(
                network.endpoint(),
                address,
                &format!("bot{i}"),
                EndpointConfig::default(),
            );
            c.set_compression(Rle);
            c.set_encryption(Xor(0x5a));
            c
        })
        .collect();
    session(&mut server, &mut clients, |_| network.step(), 10, 4000);
    let (sent, dropped) = network.stats();
    assert!(dropped > 0 && sent > 0);
    let resent: u64 = server
        .connections()
        .iter()
        .map(|c| server.stats(*c).unwrap().resent)
        .sum();
    assert!(resent > 0, "loss forces resends");
    let mut names: Vec<_> = server
        .connections()
        .iter()
        .map(|c| server.name(*c).unwrap().to_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["bot0", "bot1", "bot2"]);
}

#[test]
fn the_simulator_is_deterministic() {
    let run = || {
        let network = MemoryNetwork::new(
            LinkConditions {
                latency: 1,
                jitter: 4,
                loss: 0.2,
                duplicate: 0.1,
            },
            99,
        );
        let server_end = network.endpoint();
        let address = server_end.address();
        let mut server = Server::new(server_end, EndpointConfig::default());
        let mut clients = vec![Client::new(
            network.endpoint(),
            address,
            "a",
            EndpointConfig::default(),
        )];
        session(&mut server, &mut clients, |_| network.step(), 10, 4000);
        (
            network.stats(),
            server.stats(server.connections()[0]).unwrap().packets_sent,
        )
    };
    assert_eq!(run(), run());
}

#[test]
fn protocol_mismatch_is_denied_and_silent_peers_time_out() {
    let network = MemoryNetwork::new(LinkConditions::default(), 1);
    let server_end = network.endpoint();
    let address = server_end.address();
    let mut server = Server::new(server_end, EndpointConfig::default());
    let mut wrong = Client::new(
        network.endpoint(),
        address,
        "old",
        EndpointConfig {
            protocol: 2,
            ..EndpointConfig::default()
        },
    );
    let mut quiet = Client::new(
        network.endpoint(),
        address,
        "quiet",
        EndpointConfig::default(),
    );
    let mut now = 0;
    for _ in 0..20 {
        now += 10;
        server.update(now).unwrap();
        wrong.update(now).unwrap();
        quiet.update(now).unwrap();
        network.step();
    }
    assert_eq!(
        wrong.state(),
        &ClientState::Denied("protocol mismatch".into())
    );
    assert!(quiet.is_connected());
    assert_eq!(server.connections().len(), 1);
    // The quiet client stops updating; the server drops it.
    for _ in 0..600 {
        now += 10;
        server.update(now).unwrap();
        network.step();
    }
    assert!(server.connections().is_empty());
    let events = server.take_events();
    assert!(
        events
            .iter()
            .any(|e| matches!(e, Event::Disconnected(_, r) if r == "timed out"))
    );
}

#[test]
fn what_a_reliable_message_tells_of_is_known_to_the_unreliable_one_beside_it() {
    let config = EndpointConfig::default();
    let (mut link, mut server, mut client) = ListenLink::new("a", config, 10);
    while !client.is_connected() {
        link.pump(&mut server, &mut [&mut client]).unwrap();
    }
    client.take_events();
    server.broadcast(Channel::Unreliable, b"it moved");
    server.broadcast(Channel::Reliable, b"it is there");
    for _ in 0..3 {
        link.pump(&mut server, &mut [&mut client]).unwrap();
    }
    let came = client.take_events().into_iter().filter_map(|e| match e {
        Event::Message { payload, .. } => Some(payload),
        _ => None,
    });
    let came: Vec<_> = came.collect();
    assert_eq!(came, [&b"it is there"[..], b"it moved"]);
}

fn real_clock(step: u64) -> impl FnMut(u64) {
    move |_| std::thread::sleep(Duration::from_millis(step))
}

#[test]
fn udp_on_localhost() {
    let server_end = UdpTransport::bind("127.0.0.1:0").unwrap();
    let address = server_end.local_addr().unwrap();
    let mut server = Server::new(server_end, EndpointConfig::default());
    let mut clients: Vec<_> = (0..2)
        .map(|i| {
            Client::new(
                UdpTransport::bind("127.0.0.1:0").unwrap(),
                address,
                &format!("udp{i}"),
                EndpointConfig::default(),
            )
        })
        .collect();
    session(&mut server, &mut clients, real_clock(1), 1, 20_000);
}

#[cfg(feature = "streams")]
#[test]
fn tcp_on_localhost() {
    let config = EndpointConfig::default();
    let server_end = TcpServerTransport::bind("127.0.0.1:0").unwrap();
    let address = server_end.local_addr().unwrap();
    let mut server = Server::new(server_end, config.clone());
    let mut clients: Vec<_> = (0..2)
        .map(|i| {
            let transport = TcpClientTransport::connect(address).unwrap();
            let server_addr = transport.server();
            Client::new(transport, server_addr, &format!("tcp{i}"), config.clone())
        })
        .collect();
    session(&mut server, &mut clients, real_clock(1), 1, 20_000);
    assert_eq!(server.transport().peers(), 2);
    assert_eq!(server.stats(server.connections()[0]).unwrap().resent, 0);
}

/// A connection of the game's own, which brings everything in order but only
/// so many bytes at a time.
#[derive(Clone)]
struct Tunnel {
    /// What waits for the server and for the client.
    waiting: Arc<Mutex<[VecDeque<Vec<u8>>; 2]>>,
    /// What this end may receive now, in bytes.
    budget: Arc<Mutex<[usize; 2]>>,
    end: usize,
    is_reliable: bool,
}

impl Transport for Tunnel {
    type Addr = usize;
    fn send(&mut self, to: &usize, bytes: &[u8]) -> std::io::Result<()> {
        self.waiting.lock().unwrap()[*to].push_back(bytes.to_vec());
        Ok(())
    }
    fn recv(&mut self) -> std::io::Result<Option<(usize, Vec<u8>)>> {
        let budget = &mut self.budget.lock().unwrap()[self.end];
        let waiting = &mut self.waiting.lock().unwrap()[self.end];
        if waiting.front().is_none_or(|next| next.len() > *budget) {
            return Ok(None);
        }
        let next = waiting.pop_front().unwrap();
        *budget -= next.len();
        Ok(Some((1 - self.end, next)))
    }
    fn is_reliable(&self) -> bool {
        self.is_reliable
    }
}

/// How much is sent again when a message takes seconds to go through.
fn sent_again(is_reliable: bool) -> u64 {
    let end = Tunnel {
        waiting: Arc::default(),
        budget: Arc::default(),
        end: 0,
        is_reliable,
    };
    let budget = end.budget.clone();
    // As the multiplayer of a game has it.
    let server_end = AnyTransport::new(end.clone());
    let client_end = AnyTransport::new(Tunnel { end: 1, ..end });
    let mut server = Server::new(server_end, EndpointConfig::default());
    let config = EndpointConfig::default();
    let mut client = Client::new(client_end, AnyAddr::Number(0), "slow", config);
    let large: Vec<u8> = (0..100_000u32).map(|i| (i / 7) as u8).collect();
    for now in (0..60_000).step_by(10) {
        for budget in budget.lock().unwrap().iter_mut() {
            *budget = (*budget + 400).min(1500);
        }
        server.update(now).unwrap();
        client.update(now).unwrap();
        for event in server.take_events() {
            if let Event::Connected(conn) = event {
                assert_eq!(server.address(conn), Some(&AnyAddr::Number(1)));
                assert_eq!(server.connection_at(&AnyAddr::Number(1)), Some(conn));
                assert_eq!(server.connection_at(&AnyAddr::Number(2)), None);
                server.send(conn, Channel::Reliable, &large);
            }
        }
        for event in client.take_events() {
            if let Event::Message { payload, .. } = event {
                assert!(payload == large, "it came whole");
                return server.stats(server.connections()[0]).unwrap().resent;
            }
        }
    }
    panic!("it never came");
}

#[test]
fn over_a_reliable_line_nothing_is_sent_again() {
    assert_eq!(sent_again(true), 0);
    assert!(sent_again(false) > 0, "the line is slow enough to tell");
}

#[cfg(feature = "streams")]
#[test]
fn a_tcp_peer_that_never_reads_is_let_go_and_harms_no_one() {
    use std::io::Write;
    let mut server = TcpServerTransport::bind("127.0.0.1:0").unwrap();
    let to = server.local_addr().unwrap();
    let mut streams: Vec<_> = (0..2)
        .map(|_| std::net::TcpStream::connect(to).unwrap())
        .collect();
    let mut packets = Vec::new();
    for stream in &mut streams {
        for i in 0..100u8 {
            packets.extend(2u32.to_le_bytes());
            packets.extend([i, 0]);
        }
        stream.write_all(&packets).unwrap();
    }
    let mut came = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while came.len() < 300 {
        came.extend(server.recv().unwrap().map(|(from, _)| from));
        assert!(std::time::Instant::now() < deadline);
    }
    assert_eq!(server.peers(), 2);
    let deaf = streams[0].local_addr().unwrap();
    let frame = vec![0; 1 << 20];
    let mut sent = 0;
    while server.peers() == 2 {
        assert_eq!(server.recv().unwrap(), None);
        server.send(&deaf, &frame).unwrap();
        sent += 1;
        assert!(sent < 200, "the buffer has no end");
    }
    server.send(&deaf, &frame).unwrap();
    let other = streams[1].local_addr().unwrap();
    streams[1].write_all(&[1, 0, 0, 0, 7]).unwrap();
    let next = loop {
        if let Some(next) = server.recv().unwrap() {
            break next;
        }
        assert!(std::time::Instant::now() < deadline);
    };
    assert_eq!(next, (other, vec![7]));
}
