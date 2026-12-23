//! Large messages over `Server` and `Client`: how fast they leave, over good,
//! lossy and narrow lines.
use quasar_replicate::*;
use std::collections::VecDeque;
use std::io;

/// A line that carries `rate` bytes per millisecond, holds `room` bytes that
/// wait for it (as a router does) and drops the rest.
struct Line {
    end: MemoryTransport,
    rate: usize,
    room: usize,
    credit: usize,
    waiting: VecDeque<(usize, Vec<u8>)>,
    held: usize,
    /// Bytes given to the line.
    sent: usize,
}

impl Line {
    fn new(end: MemoryTransport, rate: usize, room: usize) -> Self {
        Self {
            end,
            rate,
            room,
            credit: 0,
            waiting: VecDeque::new(),
            held: 0,
            sent: 0,
        }
    }
    fn carry(&mut self, ms: u64) {
        self.credit += self.rate * ms as usize;
        while let Some((to, bytes)) = self.waiting.pop_front_if(|w| w.1.len() <= self.credit) {
            self.credit -= bytes.len();
            self.held -= bytes.len();
            self.end.send(&to, &bytes).unwrap();
        }
        if self.waiting.is_empty() {
            self.credit = 0;
        }
    }
}

impl Transport for Line {
    type Addr = usize;
    fn send(&mut self, to: &usize, bytes: &[u8]) -> io::Result<()> {
        self.sent += bytes.len();
        if self.held + bytes.len() <= self.room {
            self.held += bytes.len();
            self.waiting.push_back((*to, bytes.to_vec()));
        }
        Ok(())
    }
    fn recv(&mut self) -> io::Result<Option<(usize, Vec<u8>)>> {
        self.end.recv()
    }
}

#[derive(Debug, PartialEq)]
struct Sent {
    /// Until the message was there, milliseconds.
    took: u64,
    /// Bytes sent for it.
    bytes: usize,
    /// Most bytes in one update.
    burst: usize,
    resent: u64,
}

const TICK: u64 = 10;
/// Faster than any message here needs.
const WIDE: usize = 1 << 30;

fn pattern(len: usize) -> Vec<u8> {
    (0..len as u32)
        .map(|i| (i.wrapping_mul(0x9e37_79b9) >> 24) as u8)
        .collect()
}

/// Sends one message of `len` bytes from the server, `each_way` ms away.
fn send(len: usize, each_way: u64, loss: f32, rate: usize, room: usize) -> Sent {
    let conditions = LinkConditions {
        latency: (each_way / TICK) as u32,
        loss,
        ..LinkConditions::default()
    };
    let network = MemoryNetwork::new(conditions, 5);
    let end = network.endpoint();
    let address = end.address();
    let config = EndpointConfig::default();
    let mut server = Server::new(Line::new(end, rate, room), config.clone());
    let mut client = Client::new(network.endpoint(), address, "a", config);
    let message = pattern(len);
    let (mut burst, mut before, mut started) = (0, 0, 0);
    for now in (0..600_000).step_by(TICK as usize) {
        // A second to connect and to measure the round trip.
        if now == 1000 {
            let id = server.connections()[0];
            before = server.transport().sent;
            started = now;
            server.send(id, Channel::Reliable, &message);
        }
        let was = server.transport().sent;
        server.update(now).unwrap();
        burst = burst.max(server.transport().sent - was);
        server.transport_mut().carry(TICK);
        client.update(now).unwrap();
        network.step();
        for event in client.take_events() {
            match event {
                Event::Message { payload, .. } => {
                    assert!(payload == message, "intact");
                    let stats = server.stats(server.connections()[0]).unwrap();
                    return Sent {
                        took: now - started,
                        bytes: server.transport().sent - before,
                        burst,
                        resent: stats.resent,
                    };
                }
                Event::Disconnected(_, why) => panic!("{why} at {now}"),
                _ => {}
            }
        }
    }
    panic!("never arrived");
}

const MB: usize = 1_000_000;

#[test]
fn a_large_message_fills_a_narrow_line_and_no_more() {
    // 20 Mbit/s behind a router that holds 125 kB: two seconds of line.
    let sent = send(5 * MB, 50, 0.0, 2500, 125_000);
    assert!(sent.took < 3000, "{sent:?}");
    assert!(sent.bytes < 5 * MB * 5 / 4, "{sent:?}");
    assert!(sent.burst < 125_000, "{sent:?}");
}

#[test]
fn a_line_that_loses_a_little_is_not_taken_for_a_full_one() {
    let sent = send(5 * MB, 50, 0.01, WIDE, WIDE);
    assert!(sent.took < 2000, "{sent:?}");
    assert!(sent.bytes < 5 * MB * 11 / 10, "{sent:?}");
}

#[test]
fn a_good_line_sends_nothing_twice_and_small_messages_at_once() {
    let sent = send(5 * MB, 50, 0.0, WIDE, WIDE);
    assert_eq!(sent.resent, 0);
    assert!(sent.took < 1500, "{sent:?}");
    assert!(sent.burst < 1_100_000, "the window: {sent:?}");
    assert_eq!(send(20_000, 50, 0.0, WIDE, WIDE).took, 50);
}

/// A connected server and client; `run` lets time go on.
struct Pair {
    network: MemoryNetwork,
    server: Server<Line>,
    client: Client<MemoryTransport>,
    now: u64,
}

impl Pair {
    fn new(
        conditions: LinkConditions,
        on_server: EndpointConfig,
        on_client: EndpointConfig,
    ) -> Self {
        let network = MemoryNetwork::new(conditions, 11);
        let end = network.endpoint();
        let address = end.address();
        let server = Server::new(Line::new(end, WIDE, WIDE), on_server);
        let client = Client::new(network.endpoint(), address, "a", on_client);
        let mut pair = Self {
            network,
            server,
            client,
            now: 0,
        };
        while pair.server.connections().is_empty() || !pair.client.is_connected() {
            pair.run();
        }
        pair
    }
    fn run(&mut self) {
        self.now += TICK;
        self.server.update(self.now).unwrap();
        self.server.transport_mut().carry(TICK);
        self.client.update(self.now).unwrap();
        self.network.step();
    }
    fn id(&self) -> ConnectionId {
        self.server.connections()[0]
    }
}

#[test]
fn more_messages_than_there_are_numbers_come_in_order() {
    let lossy = LinkConditions {
        latency: 1,
        jitter: 1,
        loss: 0.03,
        duplicate: 0.02,
    };
    let config = EndpointConfig::default();
    let mut pair = Pair::new(lossy, config.clone(), config);
    let id = pair.id();
    // Fragments are numbered with 16 bits.
    const MANY: u32 = 70_000;
    for i in 0..MANY {
        pair.server.send(id, Channel::Reliable, &i.to_le_bytes());
        pair.client.send(Channel::Unreliable, &i.to_le_bytes());
    }
    assert_eq!(pair.server.backlog(id), MANY as usize);
    let (mut next, mut once) = (0u32, vec![false; MANY as usize]);
    for _ in 0..3000 {
        pair.run();
        for event in pair.client.take_events() {
            if let Event::Message { payload, .. } = event {
                assert_eq!(payload, next.to_le_bytes());
                next += 1;
            }
        }
        for event in pair.server.take_events() {
            if let Event::Message { payload, .. } = event {
                let i = u32::from_le_bytes(payload.try_into().unwrap()) as usize;
                assert!(!std::mem::replace(&mut once[i], true), "{i} came twice");
            }
        }
        if next == MANY && pair.server.backlog(id) == 0 {
            return;
        }
    }
    panic!("{next} came, {} wait", pair.server.backlog(id));
}

#[test]
fn a_first_packet_that_is_lost_is_sent_again() {
    let config = EndpointConfig::default();
    let mut pair = Pair::new(LinkConditions::default(), config.clone(), config);
    let id = pair.id();
    pair.server.send(id, Channel::Reliable, b"hello");
    pair.now += TICK;
    pair.server.update(pair.now).unwrap();
    // Lost, and the client has yet to hear anything it could acknowledge.
    pair.server.transport_mut().waiting.clear();
    pair.server.transport_mut().held = 0;
    pair.client.send(Channel::Unreliable, b"hi");
    for _ in 0..100 {
        pair.run();
    }
    let hello = |e: &Event| matches!(e, Event::Message { payload, .. } if payload == b"hello");
    assert!(pair.client.take_events().iter().any(hello));
}

#[test]
fn a_message_over_the_limit_ends_the_connection() {
    let config = EndpointConfig::default();
    let small = EndpointConfig {
        max_message: 100_000,
        ..config.clone()
    };
    let gone = |events: Vec<Event>| {
        let why = |e| match e {
            Event::Disconnected(_, why) => Some(why),
            _ => None,
        };
        events.into_iter().find_map(why)
    };
    // The one that receives it has the limit, then the one that sends it.
    for (on_server, on_client) in [(&small, &config), (&config, &small)] {
        for len in [100_000, 100_001] {
            let mut pair = Pair::new(
                LinkConditions::default(),
                on_server.clone(),
                on_client.clone(),
            );
            pair.client.send(Channel::Reliable, &pattern(len));
            for _ in 0..50 {
                pair.run();
            }
            let why = (len > 100_000).then(|| "message too large".to_owned());
            assert_eq!(gone(pair.server.take_events()), why);
            assert_eq!(gone(pair.client.take_events()), why);
        }
    }
}

/// Hands on most packets, and damages, cuts, repeats or makes up the others.
struct Damaging {
    end: MemoryTransport,
    random: u64,
    old: Vec<u8>,
}

impl Damaging {
    fn below(&mut self, n: usize) -> usize {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 7;
        self.random ^= self.random << 17;
        (self.random >> 20) as usize % n
    }
}

impl Transport for Damaging {
    type Addr = usize;
    fn send(&mut self, to: &usize, bytes: &[u8]) -> io::Result<()> {
        let mut bytes = bytes.to_vec();
        match self.below(12) {
            0 => {
                for _ in 0..=self.below(4) {
                    let i = self.below(bytes.len());
                    bytes[i] ^= 1 << self.below(8);
                }
            }
            1 => bytes.truncate(self.below(bytes.len())),
            2 => std::mem::swap(&mut bytes, &mut self.old),
            // Real beginnings, so that it is read as data.
            3 => (4..bytes.len()).for_each(|i| bytes[i] = self.below(256) as u8),
            _ => {}
        }
        self.end.send(to, &bytes)
    }
    fn recv(&mut self) -> io::Result<Option<(usize, Vec<u8>)>> {
        self.end.recv()
    }
}

#[test]
fn damaged_packets_harm_no_one_else() {
    let network = MemoryNetwork::new(LinkConditions::default(), 3);
    let end = network.endpoint();
    let address = end.address();
    let config = EndpointConfig::default();
    let mut server = Server::new(end, config.clone());
    let mut good = Client::new(network.endpoint(), address, "good", config.clone());
    let mut now = 0;
    let mut came = 0;
    for seed in 1..=60 {
        let line = Damaging {
            end: network.endpoint(),
            random: 0x9e37_79b9_7f4a_7c15u64.wrapping_mul(seed),
            old: Vec::new(),
        };
        let mut bad = Client::new(line, address, "bad", config.clone());
        for turn in 0..200u32 {
            now += TICK;
            bad.send(Channel::Reliable, &pattern(turn as usize * 37));
            bad.send(Channel::Unreliable, &turn.to_le_bytes());
            good.send(Channel::Reliable, b"fine");
            server.broadcast(Channel::Reliable, &pattern(3000));
            server.update(now).unwrap();
            bad.update(now).unwrap();
            good.update(now).unwrap();
            network.step();
            for event in server.take_events() {
                if let Event::Message {
                    connection,
                    payload,
                    ..
                } = event
                    && server.name(connection) == Some("good")
                {
                    assert_eq!(payload, b"fine");
                    came += 1;
                }
            }
            good.take_events();
        }
    }
    assert!(good.is_connected());
    assert!(came > 60 * 200 - 10, "{came}");
}

#[test]
#[ignore = "prints the numbers of the guide"]
fn measure() {
    for (name, len, each_way, loss, rate, room) in [
        ("5 MB, same computer", 5 * MB, 0, 0.0, WIDE, WIDE),
        ("5 MB, 50 ms, fast line", 5 * MB, 50, 0.0, WIDE, WIDE),
        ("5 MB, 50 ms, 1% lost", 5 * MB, 50, 0.01, WIDE, WIDE),
        ("5 MB, 50 ms, 5% lost", 5 * MB, 50, 0.05, WIDE, WIDE),
        ("5 MB, 20 ms, 100 Mbit/s", 5 * MB, 20, 0.0, 12_500, 250_000),
        ("5 MB, 50 ms, 20 Mbit/s", 5 * MB, 50, 0.0, 2500, 125_000),
        ("5 MB, 50 ms, 5 Mbit/s", 5 * MB, 50, 0.0, 625, 64_000),
        ("20 kB, 50 ms, fast line", 20_000, 50, 0.0, WIDE, WIDE),
        ("20 kB, 50 ms, 5% lost", 20_000, 50, 0.05, WIDE, WIDE),
    ] {
        let sent = std::panic::catch_unwind(|| send(len, each_way, loss, rate, room));
        println!("{name}: {sent:?}");
    }
}
