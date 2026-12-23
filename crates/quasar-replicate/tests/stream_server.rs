//! A server that sleeps until one of its connections has something, with a
//! player in the same process, and that ends connections without losing what
//! was sent.
use quasar_replicate::*;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::time::{Duration, Instant};

fn framing() -> LengthPrefixed {
    LengthPrefixed::u32_le(4 << 20)
}

/// Everything that arrived, on a server that is updated once.
fn take_all<L: StreamListener, St: Copy>(
    server: &mut StreamServer<L, St>,
    now: u64,
) -> Vec<(ConnectionId, Vec<u8>)> {
    server.update(now).unwrap();
    std::iter::from_fn(|| server.receive())
        .map(|(id, _, packet)| (id, packet))
        .collect()
}

/// A server on a free TCP port, with a clock in ms.
fn tcp_server(config: StreamConfig) -> (StreamServer<TcpListener, ()>, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    (StreamServer::new(listener, config, framing, ()), addr)
}

const LONG: Option<Duration> = Some(Duration::from_secs(20));

/// Waits and serves until there are `count` connections and all is quiet.
fn settle(server: &mut StreamServer<TcpListener, ()>, count: usize) {
    while server.connections().len() < count {
        assert_eq!(server.wait(LONG).unwrap(), Woken::Ready);
        take_all(server, 0);
    }
    while server.wait(Some(Duration::from_millis(20))).unwrap() == Woken::Ready {
        take_all(server, 0);
    }
}

#[test]
fn a_server_sleeps_while_a_hundred_connections_are_quiet() {
    let (mut server, addr) = tcp_server(StreamConfig::default());
    // Accepting ends the wait too, as this gets everyone in.
    let mut clients: Vec<_> = (0..100)
        .map(|_| TcpStream::connect(addr).unwrap())
        .collect();
    settle(&mut server, 100);

    let started = Instant::now();
    let second = Some(Duration::from_secs(1));
    assert_eq!(server.wait(second).unwrap(), Woken::Timeout);
    assert!(started.elapsed() >= Duration::from_secs(1));

    for at in [0, 57, 99, 57] {
        // Half a length is no packet, but something to read.
        clients[at].write_all(&[1, 0]).unwrap();
        assert_eq!(server.wait(LONG).unwrap(), Woken::Ready);
        assert_eq!(take_all(&mut server, 0), []);
        let quiet = Some(Duration::from_millis(30));
        assert_eq!(server.wait(quiet).unwrap(), Woken::Timeout);
    }
    // Leaving is something to do as well, once.
    clients.swap_remove(3);
    assert_eq!(server.wait(LONG).unwrap(), Woken::Ready);
    take_all(&mut server, 0);
    assert_eq!(server.connections().len(), 99);
    let quiet = Some(Duration::from_millis(30));
    assert_eq!(server.wait(quiet).unwrap(), Woken::Timeout);
}

#[test]
fn a_wake_before_a_servers_wait_is_not_lost() {
    let (mut server, _) = tcp_server(StreamConfig::default());
    let waker = server.waker().unwrap();
    let early = waker.clone();
    std::thread::spawn(move || early.wake()).join().unwrap();
    assert_eq!(server.wait(None).unwrap(), Woken::Waker);
    let quiet = Some(Duration::from_millis(30));
    assert_eq!(server.wait(quiet).unwrap(), Woken::Timeout);
    let late = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(50));
        waker.wake();
    });
    assert_eq!(server.wait(None).unwrap(), Woken::Waker);
    late.join().unwrap();
}

#[test]
fn a_disconnected_player_still_gets_everything() {
    let (mut server, addr) = tcp_server(StreamConfig::default());
    let mut client = TcpStream::connect(addr).unwrap();
    settle(&mut server, 1);
    let id = server.connections()[0];
    let big: Vec<u8> = (0..1u32 << 20).map(|i| (i % 251) as u8).collect();
    // More than any socket buffers by itself.
    for _ in 0..8 {
        server.send(id, &big).unwrap();
    }
    server.send(id, b"you were kicked").unwrap();
    // It is still talking when it is kicked.
    client.write_all(&[9; 5000]).unwrap();
    server.disconnect(id, "kicked");
    assert!(server.connections().is_empty());
    assert_eq!(server.closing(), 1);
    assert!(server.send(id, b"late").is_err());

    let reader = std::thread::spawn(move || {
        let (mut all, mut piece) = (Vec::new(), [0; 1024]);
        loop {
            match client.read(&mut piece).expect("no reset") {
                0 => return all,
                n => all.extend_from_slice(&piece[..n]),
            }
            // And goes on while it reads.
            if all.len() < 1 << 20 {
                client.write_all(&[9; 16]).unwrap();
            }
        }
    });
    while server.closing() > 0 {
        assert_eq!(server.wait(LONG).unwrap(), Woken::Ready);
        assert_eq!(take_all(&mut server, 0), []);
    }
    let all = reader.join().unwrap();
    assert_eq!(all.len(), 8 * (big.len() + 4) + 4 + 15);
    assert!(all.ends_with(b"you were kicked"));
    assert_eq!(all[4..4 + big.len()], big);
}

#[test]
fn closing_ends_after_its_time_and_never_piles_up() {
    let config = StreamConfig {
        close_timeout_ms: 100,
        max_connections: 2,
        ..StreamConfig::default()
    };
    let (mut server, addr) = tcp_server(config);
    // They never read and never close.
    let mut clients = Vec::new();
    for _ in 0..3 {
        clients.push(TcpStream::connect(addr).unwrap());
        settle(&mut server, 1);
        let id = server.connections()[0];
        for _ in 0..8 {
            server.send(id, &vec![0; 1 << 20]).unwrap();
        }
        server.disconnect(id, "bye");
    }
    assert_eq!(server.closing(), 2);
    server.update(99).unwrap();
    assert_eq!(server.closing(), 2);
    server.update(100).unwrap();
    assert_eq!(server.closing(), 0);
}

#[test]
fn a_server_serves_its_own_player_next_to_those_on_the_network() {
    let (mut server, addr) = tcp_server(StreamConfig::default());
    let mut clients: Vec<_> = (0..2)
        .map(|_| {
            let stream = stream::connect_tcp(addr, Duration::from_secs(5)).unwrap();
            StreamConnection::new(stream, framing(), ())
        })
        .collect();
    settle(&mut server, 2);
    let (link, mut local) = packet_link_pair((), PacketLinkConfig::default());
    let id = server.add_link(link, addr);
    assert_eq!(server.addr(id), Some(&addr));
    assert_eq!(server.connections().len(), 3);
    assert!(server.connection(id).is_none() && server.link(id).is_some());
    let joined = server.take_events();
    assert_eq!(joined.last(), Some(&StreamEvent::Connected(id, addr)));

    let mut from = std::collections::BTreeSet::new();
    for client in &mut clients {
        client.send(b"tcp").unwrap();
        client.flush(0);
        assert_eq!(server.wait(LONG).unwrap(), Woken::Ready);
        let came = take_all(&mut server, 0);
        assert_eq!(came.len(), 1);
        assert_eq!(came[0].1, b"tcp");
        from.insert(came[0].0);
    }
    for now in 1..=2 {
        // Sent while the server sleeps, by another thread.
        let mut end = local;
        let sender = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            end.send(b"local").unwrap();
            end
        });
        assert_eq!(server.wait(LONG).unwrap(), Woken::Ready);
        let came = take_all(&mut server, now);
        assert_eq!(came, [(id, b"local".to_vec())]);
        from.insert(came[0].0);
        local = sender.join().unwrap();
        // What was taken ends no wait.
        let quiet = Some(Duration::from_millis(30));
        assert_eq!(server.wait(quiet).unwrap(), Woken::Timeout);
    }
    assert_eq!(from.len(), 3);

    server.send(id, b"goodbye").unwrap();
    server.disconnect(id, "closing the world");
    assert_eq!(server.closing(), 0);
    // Both ends count on the same clock.
    local.update(2);
    assert_eq!(local.next_packet().unwrap().1, b"goodbye");
    assert_eq!(local.closed().as_deref(), Some("closing the world"));
}

#[test]
fn a_wait_ends_when_a_delayed_packet_arrives() {
    let config = PacketLinkConfig {
        latency_ms: 80,
        ..PacketLinkConfig::default()
    };
    let mut server = StreamServer::new(MemoryListener::new(), StreamConfig::default(), framing, ());
    let (link, mut local) = packet_link_pair((), config);
    server.add_link(link, 0);
    let started = Instant::now();
    let clock = || started.elapsed().as_millis() as u64;
    local.send(b"late").unwrap();
    drop(local);
    let mut came = Vec::new();
    while came.is_empty() {
        let _ = server.wait(LONG).unwrap();
        came = take_all(&mut server, clock());
    }
    assert!(started.elapsed() >= Duration::from_millis(80));
    assert!(server.connections().is_empty());
}

#[test]
fn a_server_in_memory_waits_like_one_on_the_network() {
    let listener = MemoryListener::new();
    let connector = listener.connector();
    let mut server = StreamServer::new(listener, StreamConfig::default(), framing, ());
    let quiet = Some(Duration::from_millis(30));
    // The first wait looks at the listener.
    assert_eq!(server.wait(quiet).unwrap(), Woken::Ready);
    assert_eq!(server.wait(quiet).unwrap(), Woken::Timeout);
    let sleeper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(30));
        connector.connect()
    });
    assert_eq!(server.wait(LONG).unwrap(), Woken::Ready);
    take_all(&mut server, 0);
    assert_eq!(server.connections().len(), 1);
    let mut client = StreamConnection::new(sleeper.join().unwrap(), framing(), ());
    while server.wait(quiet).unwrap() == Woken::Ready {}
    client.send(b"hello").unwrap();
    client.flush(0);
    assert_eq!(server.wait(LONG).unwrap(), Woken::Ready);
    assert_eq!(take_all(&mut server, 0).len(), 1);
}
