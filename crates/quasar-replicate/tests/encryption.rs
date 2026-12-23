//! Encryption and compression of a connection, with a toy cipher that shows
//! what a real one gets to work with. It protects nothing.
use quasar_replicate::*;
use std::cell::RefCell;
use std::io;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

/// A key stream and a tag made from the key and the packet's number.
#[derive(Clone)]
struct Toy {
    key: u64,
    /// The numbers it sealed with.
    used: Arc<Mutex<Vec<u64>>>,
}

fn mix(a: u64, b: u64) -> u64 {
    let x = (a ^ b.rotate_left(32)).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    (x ^ (x >> 29)).wrapping_mul(0xbf58_476d_1ce4_e5b9)
}

impl Toy {
    fn new(key: u64) -> Self {
        let used = Arc::default();
        Self { key, used }
    }
    fn stream(&self, number: u64, data: &mut [u8]) {
        for (i, b) in data.iter_mut().enumerate() {
            *b ^= mix(mix(self.key, number), i as u64 + 1) as u8;
        }
    }
    fn tag(&self, number: u64, data: &[u8]) -> [u8; MAX_TAG] {
        let start = mix(self.key, number);
        let sum = data.iter().fold(start, |sum, b| mix(sum, u64::from(*b)));
        std::array::from_fn(|i| mix(sum, i as u64) as u8)
    }
}

impl Encryption for Toy {
    fn seal(&self, number: u64, packet: &mut Vec<u8>) {
        self.used.lock().unwrap().push(number);
        self.stream(number, packet);
        let tag = self.tag(number, packet);
        packet.extend(tag);
    }
    fn open(&self, number: u64, packet: &mut Vec<u8>) -> bool {
        let Some(length) = packet.len().checked_sub(MAX_TAG) else {
            return false;
        };
        let tag = packet.split_off(length);
        if tag != self.tag(number, packet) {
            return false;
        }
        self.stream(number, packet);
        true
    }
}

/// Writes down everything the network brings to this end.
struct Tapped {
    end: MemoryTransport,
    came: Rc<RefCell<Vec<Vec<u8>>>>,
}

impl Transport for Tapped {
    type Addr = usize;
    fn send(&mut self, to: &usize, bytes: &[u8]) -> io::Result<()> {
        self.end.send(to, bytes)
    }
    fn recv(&mut self) -> io::Result<Option<(usize, Vec<u8>)>> {
        let next = self.end.recv()?;
        if let Some((_, bytes)) = &next {
            self.came.borrow_mut().push(bytes.clone());
        }
        Ok(next)
    }
}

struct Pair {
    network: MemoryNetwork,
    server: Server<Tapped>,
    client: Client<Tapped>,
    at_server: Rc<RefCell<Vec<Vec<u8>>>>,
    at_client: Rc<RefCell<Vec<Vec<u8>>>>,
    now: u64,
}

const TO_SERVER: u64 = 0xaaaa;
const TO_CLIENT: u64 = 0xbbbb;

impl Pair {
    fn new(conditions: LinkConditions) -> Self {
        let network = MemoryNetwork::new(conditions, 3);
        let end = |came: &Rc<RefCell<_>>| Tapped {
            end: network.endpoint(),
            came: came.clone(),
        };
        let (at_server, at_client) = <(Rc<RefCell<_>>, Rc<RefCell<_>>)>::default();
        let config = EndpointConfig::default();
        let server = end(&at_server);
        let address = server.end.address();
        let mut pair = Self {
            server: Server::new(server, config.clone()),
            client: Client::new(end(&at_client), address, "a", config),
            network,
            at_server,
            at_client,
            now: 0,
        };
        while !pair.client.is_connected() {
            pair.step();
        }
        pair.server.take_events();
        pair.client.take_events();
        pair
    }
    fn id(&self) -> ConnectionId {
        self.server.connections()[0]
    }
    fn step(&mut self) {
        self.now += 10;
        self.server.update(self.now).unwrap();
        self.client.update(self.now).unwrap();
        self.network.step();
    }
    /// Until `side` got a message.
    fn next(&mut self, take: fn(&mut Self) -> Vec<Event>) -> (Vec<u8>, bool) {
        for _ in 0..1000 {
            self.step();
            for event in take(self) {
                if let Event::Message {
                    payload, encrypted, ..
                } = event
                {
                    return (payload, encrypted);
                }
            }
        }
        panic!("nothing came");
    }
    fn at_server(&mut self) -> (Vec<u8>, bool) {
        self.next(|p| p.server.take_events())
    }
    fn at_client(&mut self) -> (Vec<u8>, bool) {
        self.next(|p| p.client.take_events())
    }
    /// As the documentation of `seal_with` tells.
    fn encrypt(&mut self, to_server: Toy, to_client: Toy) {
        self.client.send(Channel::Reliable, b"key of the client");
        assert_eq!(self.at_server(), (b"key of the client".to_vec(), false));
        let id = self.id();
        self.server.open_with(id, to_server.clone());
        self.server
            .send(id, Channel::Reliable, b"key of the server");
        assert_eq!(self.at_client(), (b"key of the server".to_vec(), false));
        self.client.open_with(to_client.clone());
        self.client.seal_with(to_server);
        self.client.send(Channel::Reliable, b"ready");
        assert_eq!(self.at_server(), (b"ready".to_vec(), true));
        self.server.seal_with(id, to_client);
    }
    fn encrypted(conditions: LinkConditions) -> Self {
        let mut pair = Self::new(conditions);
        pair.encrypt(Toy::new(TO_SERVER), Toy::new(TO_CLIENT));
        pair
    }
    /// Has the client's end send this datagram.
    fn inject(&mut self, datagram: &[u8]) {
        let to = self.server.transport().end.address();
        let end = &mut self.client.transport_mut().end;
        end.send(&to, datagram).unwrap();
    }
}

fn noise(length: usize, seed: u64) -> Vec<u8> {
    let byte = |i| (mix(seed, i as u64) >> 40) as u8;
    (0..length).map(byte).collect()
}

/// The kind of a datagram; 6 is an encrypted one.
fn kind(datagram: &[u8]) -> u8 {
    datagram[2]
}

#[test]
fn an_encrypted_connection_works_over_a_bad_line() {
    let mut pair = Pair::new(LinkConditions {
        latency: 2,
        jitter: 4,
        loss: 0.15,
        duplicate: 0.1,
    });
    let (to_server, to_client) = (Toy::new(TO_SERVER), Toy::new(TO_CLIENT));
    pair.encrypt(to_server.clone(), to_client.clone());
    pair.at_server.borrow_mut().clear();
    let id = pair.id();
    let (up, down) = (noise(100_000, 1), noise(100_000, 2));
    pair.client.send(Channel::Reliable, &up);
    pair.client.send(Channel::Unreliable, &[1; FRAGMENT]);
    pair.server.send(id, Channel::Reliable, &down);
    let (mut at_server, mut at_client) = (Vec::new(), Vec::new());
    for _ in 0..2000 {
        pair.step();
        for (events, came) in [
            (pair.server.take_events(), &mut at_server),
            (pair.client.take_events(), &mut at_client),
        ] {
            for event in events {
                let Event::Message {
                    payload, encrypted, ..
                } = event
                else {
                    panic!("{event:?}");
                };
                assert!(encrypted);
                came.push(payload);
            }
        }
        if at_server.contains(&up) && at_client.contains(&down) {
            break;
        }
    }
    assert!(at_server.contains(&up) && at_client.contains(&down));
    assert!(pair.server.stats(id).unwrap().resent > 0);
    let came = pair.at_server.borrow();
    assert!(came.iter().all(|d| kind(d) == 6), "nothing is readable");
    let longest = came.iter().map(Vec::len).max().unwrap();
    assert!(longest > 1000 && longest <= MAX_PACKET, "{longest}");
    for toy in [to_server, to_client] {
        let used = toy.used.lock().unwrap();
        assert!(used.len() > 100 && used.is_sorted_by(|a, b| a < b));
    }
}

#[test]
fn an_altered_a_repeated_and_a_plain_packet_count_as_lost() {
    let mut pair = Pair::new(LinkConditions::default());
    let plain = {
        pair.client.send(Channel::Unreliable, b"plain");
        assert_eq!(pair.at_server(), (b"plain".to_vec(), false));
        pair.at_server.borrow().last().unwrap().clone()
    };
    pair.encrypt(Toy::new(TO_SERVER), Toy::new(TO_CLIENT));
    pair.client.send(Channel::Unreliable, b"sealed");
    assert_eq!(pair.at_server(), (b"sealed".to_vec(), true));
    let sealed = pair.at_server.borrow().last().unwrap().clone();
    let id = pair.id();
    let before = pair.server.stats(id).unwrap().packets_received;
    for place in 11..sealed.len() {
        let mut altered = sealed.clone();
        altered[place] ^= 1;
        pair.inject(&altered);
    }
    for length in 0..sealed.len() {
        pair.inject(&sealed[..length]);
    }
    let mut last = sealed[..11].to_vec();
    last.extend([0xff; 60]);
    pair.inject(&last);
    pair.inject(&sealed);
    pair.inject(&plain);
    // "Goodbye", with the right number of the client.
    let mut bye = plain[..11].to_vec();
    bye[2] = 4;
    pair.inject(&bye);
    let injected = pair.at_server.borrow().len();
    pair.server.update(pair.now).unwrap();
    assert!(pair.at_server.borrow().len() > injected + 2 * 40);
    assert_eq!(pair.server.take_events(), []);
    let after = pair.server.stats(id).unwrap().packets_received;
    assert!(after <= before + 1, "none was taken: {before} {after}");
    // The numbers inside start over after 65536 packets, so that this one would
    // look new. Those outside don't start over.
    for _ in 0..65_000 {
        pair.client.send(Channel::Unreliable, &[0; 4]);
        if pair.client.stats().unwrap().packets_sent.is_multiple_of(64) {
            pair.step();
        }
        pair.client.update(pair.now).unwrap();
    }
    pair.step();
    pair.server.take_events();
    pair.inject(&sealed);
    pair.step();
    assert_eq!(pair.server.take_events(), []);
    pair.client.send(Channel::Reliable, b"goes on");
    assert_eq!(pair.at_server(), (b"goes on".to_vec(), true));
}

#[test]
fn a_connection_with_another_key_is_not_heard() {
    let mut pair = Pair::new(LinkConditions::default());
    let id = pair.id();
    pair.server.open_with(id, Toy::new(1));
    pair.client.seal_with(Toy::new(2));
    pair.client.send(Channel::Reliable, b"hello");
    for _ in 0..600 {
        pair.step();
    }
    let gone = Event::Disconnected(id, "timed out".into());
    assert_eq!(pair.server.take_events(), [gone]);
}

#[test]
fn a_message_that_began_before_encryption_says_so() {
    let mut pair = Pair::new(LinkConditions {
        latency: 1,
        ..LinkConditions::default()
    });
    // More than goes out at once, so part of it is on its way.
    let message = noise(60_000, 5);
    pair.client.send(Channel::Reliable, &message);
    pair.step();
    pair.step();
    pair.step();
    let id = pair.id();
    assert!(pair.server.stats(id).unwrap().bytes_received > 20_000);
    pair.server.open_with(id, Toy::new(TO_SERVER));
    pair.client.seal_with(Toy::new(TO_SERVER));
    pair.client.send(Channel::Reliable, b"after");
    assert_eq!(pair.at_server(), (message, false));
    pair.client.send(Channel::Reliable, b"later");
    pair.server.take_events();
    assert_eq!(pair.at_server(), (b"later".to_vec(), true));
}

#[test]
fn goodbye_is_encrypted_and_heard() {
    let mut pair = Pair::encrypted(LinkConditions::default());
    pair.step();
    pair.at_client.borrow_mut().clear();
    let id = pair.id();
    pair.server.disconnect(id, "a secret reason");
    pair.step();
    pair.step();
    let state = ClientState::Disconnected("a secret reason".into());
    assert_eq!(*pair.client.state(), state);
    assert!(pair.at_client.borrow().iter().all(|d| kind(d) == 6));

    let mut pair = Pair::encrypted(LinkConditions::default());
    let id = pair.id();
    pair.client.disconnect();
    pair.step();
    let gone = Event::Disconnected(id, "client left".into());
    assert_eq!(pair.server.take_events(), [gone]);
}

/// Takes the zeros off the end. `bomb` ones don't stop where they should.
#[derive(Clone, Copy)]
struct Zeros {
    bomb: bool,
}
impl Compression for Zeros {
    fn compress(&self, data: &[u8]) -> Vec<u8> {
        let zeros = data.iter().rev().take_while(|b| **b == 0).count();
        let mut out = if self.bomb {
            1_000_000u32
        } else {
            zeros as u32
        }
        .to_le_bytes()
        .to_vec();
        out.extend(&data[..data.len() - zeros]);
        out
    }
    fn decompress(&self, data: &[u8], most: usize) -> Option<Vec<u8>> {
        let mut r = Reader(data);
        let zeros = r.u32()? as usize;
        let mut out = r.rest().to_vec();
        if !self.bomb && out.len() + zeros > most {
            return None;
        }
        out.resize(out.len() + zeros, 0);
        Some(out)
    }
}

#[test]
fn packets_are_compressed_before_they_are_encrypted() {
    let mut pair = Pair::new(LinkConditions::default());
    let id = pair.id();
    pair.server.set_compression(Zeros { bomb: false });
    pair.client.set_compression(Zeros { bomb: false });
    pair.encrypt(Toy::new(TO_SERVER), Toy::new(TO_CLIENT));
    pair.at_client.borrow_mut().clear();
    let mut message = noise(2, 1);
    message.resize(50_000, 0);
    pair.server.send(id, Channel::Reliable, &message);
    assert_eq!(pair.at_client(), (message, true));
    let came: usize = pair.at_client.borrow().iter().map(Vec::len).sum();
    assert!(came < 15_000, "{came}");
    // What can't be made smaller is no larger than without.
    pair.at_client.borrow_mut().clear();
    let message = noise(50_000, 1);
    pair.server.send(id, Channel::Reliable, &message);
    assert_eq!(pair.at_client(), (message, true));
    let came = pair.at_client.borrow();
    assert!(came.iter().all(|d| d.len() <= MAX_PACKET));
}

#[test]
fn a_packet_that_becomes_too_long_is_not_read() {
    for bomb in [false, true] {
        let mut pair = Pair::new(LinkConditions::default());
        pair.client.set_compression(Zeros { bomb: true });
        pair.server.set_compression(Zeros { bomb });
        pair.client.send(Channel::Unreliable, &[0; 900]);
        for _ in 0..10 {
            pair.step();
        }
        assert_eq!(pair.server.take_events(), []);
    }
}
