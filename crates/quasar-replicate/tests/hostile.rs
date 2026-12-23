//! What a peer can do that is no `Client` as it should be, or whose line
//! breaks: it harms nobody else.
use quasar_replicate::*;
use std::cell::{Cell, RefCell};
use std::io;
use std::rc::Rc;

/// An end that outlives the client that uses it. Sending to `unreachable`
/// fails.
#[derive(Clone)]
struct End {
    end: Rc<RefCell<MemoryTransport>>,
    unreachable: Rc<Cell<Option<usize>>>,
    /// All that was sent.
    sent: Rc<RefCell<Vec<Vec<u8>>>>,
}

impl End {
    fn new(network: &MemoryNetwork) -> Self {
        Self {
            end: Rc::new(RefCell::new(network.endpoint())),
            unreachable: Rc::default(),
            sent: Rc::default(),
        }
    }
    fn address(&self) -> usize {
        self.end.borrow().address()
    }
}

impl Transport for End {
    type Addr = usize;
    fn send(&mut self, to: &usize, bytes: &[u8]) -> io::Result<()> {
        if self.unreachable.get() == Some(*to) {
            return Err(io::ErrorKind::HostUnreachable.into());
        }
        self.sent.borrow_mut().push(bytes.to_vec());
        self.end.borrow_mut().send(to, bytes)
    }
    fn recv(&mut self) -> io::Result<Option<(usize, Vec<u8>)>> {
        self.end.borrow_mut().recv()
    }
}

struct Game {
    network: MemoryNetwork,
    end: End,
    server: Server<End>,
    now: u64,
}

impl Game {
    fn new(latency: u32, config: EndpointConfig) -> Self {
        let conditions = LinkConditions {
            latency,
            ..LinkConditions::default()
        };
        let network = MemoryNetwork::new(conditions, 1);
        let end = End::new(&network);
        let server = Server::new(end.clone(), config);
        Self {
            network,
            end,
            server,
            now: 0,
        }
    }
    fn client(&self, end: &End, name: &str) -> Client<End> {
        let config = EndpointConfig::default();
        Client::new(end.clone(), self.end.address(), name, config)
    }
    fn run(&mut self, clients: &mut [&mut Client<End>], ms: u64) {
        for _ in 0..ms / 10 {
            self.now += 10;
            self.server.update(self.now).unwrap();
            for client in clients.iter_mut() {
                client.update(self.now).unwrap();
            }
            self.network.step();
        }
    }
    fn names(&self) -> Vec<&str> {
        let all = self.server.connections();
        all.iter().map(|c| self.server.name(*c).unwrap()).collect()
    }
}

fn came(events: Vec<Event>) -> Vec<Vec<u8>> {
    let payload = |e| match e {
        Event::Message { payload, .. } => Some(payload),
        _ => None,
    };
    events.into_iter().filter_map(payload).collect()
}

/// Says that its messages are about the stage of the connection.
struct Cheat;
impl Compression for Cheat {
    fn compress(&self, data: &[u8]) -> Vec<u8> {
        let mut data = data.to_vec();
        // After sequence number and acknowledgements.
        if let Some(channel) = data.get_mut(8).filter(|c| **c == 1) {
            *channel = 0x3f;
        }
        data
    }
    fn decompress(&self, data: &[u8]) -> Option<Vec<u8>> {
        Some(data.to_vec())
    }
}

#[test]
fn only_the_server_moves_a_connection_to_another_stage() {
    let mut game = Game::new(0, EndpointConfig::default());
    game.server.set_compression(Cheat);
    let mut client = game.client(&End::new(&game.network), "a");
    client.set_compression(Cheat);
    game.run(&mut [&mut client], 100);
    let id = game.server.connections()[0];
    client.enable_hooks(true, false);
    client.send(Channel::Reliable, &[Stage::Play as u8]);
    game.run(&mut [&mut client], 100);
    assert_eq!(game.server.stats(id).unwrap().delivered, 1);
    assert_eq!(game.server.stage(id), Some(Stage::Login));
    assert_eq!(game.server.take_events(), [Event::Connected(id)]);
    game.server.set_stage(id, Stage::Play);
    game.run(&mut [&mut client], 100);
    assert_eq!(client.stage(), Some(Stage::Play));
}

#[test]
fn one_peer_out_of_reach_or_a_moment_without_network_ends_nothing() {
    let mut game = Game::new(0, EndpointConfig::default());
    let ends = [End::new(&game.network), End::new(&game.network)];
    let mut first = game.client(&ends[0], "first");
    let mut second = game.client(&ends[1], "second");
    game.run(&mut [&mut first, &mut second], 200);
    // The first one closed the lid of its computer.
    game.end.unreachable.set(Some(ends[0].address()));
    game.server.broadcast(Channel::Reliable, b"hello");
    game.run(&mut [&mut second], 100);
    assert_eq!(came(second.take_events()), [b"hello"]);
    game.run(&mut [&mut second], 6000);
    assert_eq!(game.names(), ["second"]);
    // Another network, for two seconds.
    ends[1].unreachable.set(Some(game.end.address()));
    second.send(Channel::Reliable, b"back");
    game.run(&mut [&mut second], 2000);
    ends[1].unreachable.set(None);
    game.run(&mut [&mut second], 1000);
    assert!(second.is_connected());
    assert_eq!(came(game.server.take_events()), [b"back"]);
}

#[test]
fn who_crashed_can_come_back_from_the_same_address() {
    let mut game = Game::new(1, EndpointConfig::default());
    let end = End::new(&game.network);
    let mut client = game.client(&end, "a");
    game.run(&mut [&mut client], 200);
    game.server.broadcast(Channel::Reliable, b"old");
    client.send(Channel::Reliable, b"old");
    game.run(&mut [&mut client], 200);
    let old = game.server.connections()[0];
    game.server.take_events();
    // It says no goodbye.
    drop(client);
    let mut client = game.client(&end, "a");
    game.run(&mut [&mut client], 200);
    let new = game.server.connections()[0];
    let gone = Event::Disconnected(old, "connected anew".into());
    assert_eq!(game.server.take_events(), [gone, Event::Connected(new)]);
    client.send(Channel::Reliable, b"new");
    game.server.broadcast(Channel::Reliable, b"new");
    game.run(&mut [&mut client], 200);
    assert_eq!(came(game.server.take_events()), [b"new"]);
    assert_eq!(came(client.take_events()), [b"new"]);
}

#[test]
fn false_addresses_take_no_places_and_end_nothing() {
    let config = EndpointConfig {
        max_connections: 2,
        ..EndpointConfig::default()
    };
    let mut game = Game::new(0, config);
    let end = End::new(&game.network);
    let mut client = game.client(&end, "a");
    client.update(0).unwrap();
    let connect = end.sent.borrow()[0].clone();
    // Those at these addresses never asked, and don't answer.
    let to = game.end.address();
    let mut others: Vec<_> = (0..20).map(|_| game.network.endpoint()).collect();
    for other in &mut others {
        other.send(&to, &connect).unwrap();
    }
    game.run(&mut [], 10);
    assert!(game.server.connections().is_empty());
    for other in &mut others {
        let (_, answer) = other.recv().unwrap().expect("a cookie");
        assert!(answer.len() <= connect.len(), "it makes no flood bigger");
        assert!(other.recv().unwrap().is_none(), "and nothing more");
    }
    game.run(&mut [&mut client], 100);
    assert!(client.is_connected());
    // In the name of the client, without its number.
    for kind in 0..=5 {
        let mut packet = end.sent.borrow()[0][..2].to_vec();
        packet.push(kind);
        end.end.borrow_mut().send(&to, &packet).unwrap();
        packet.extend([7; 40]);
        end.end.borrow_mut().send(&to, &packet).unwrap();
        // And in the server's.
        let to = end.address();
        game.end.end.borrow_mut().send(&to, &packet).unwrap();
    }
    game.run(&mut [&mut client], 100);
    assert!(client.is_connected());
    assert_eq!(game.names(), ["a"]);
}

#[test]
fn who_was_sent_away_stays_away() {
    // So far that a second `CONNECT` leaves before the first answer.
    let mut game = Game::new(30, EndpointConfig::default());
    let mut client = game.client(&End::new(&game.network), "a");
    let mut kicked = 0;
    for _ in 0..300 {
        game.run(&mut [&mut client], 10);
        for event in game.server.take_events() {
            if let Event::Connected(id) = event {
                game.server.disconnect(id, "sent away");
                kicked += 1;
            }
        }
    }
    assert_eq!(kicked, 1);
    let state = ClientState::Disconnected("sent away".into());
    assert_eq!(*client.state(), state);
    let id = ConnectionId(1);
    let gone = Event::Disconnected(id, "sent away".into());
    assert_eq!(client.take_events(), [Event::Connected(id), gone]);
    assert!(game.server.connections().is_empty());
}

#[test]
fn an_unreliable_message_that_is_too_large_is_not_cut() {
    let mut game = Game::new(0, EndpointConfig::default());
    let mut client = game.client(&End::new(&game.network), "a");
    game.run(&mut [&mut client], 100);
    game.server.take_events();
    client.send(Channel::Unreliable, &[1; FRAGMENT + 1]);
    client.send(Channel::Unreliable, &[2; FRAGMENT]);
    game.run(&mut [&mut client], 100);
    assert_eq!(came(game.server.take_events()), [[2; FRAGMENT]]);
    assert_eq!(client.stats().unwrap().refused, 1);
}

#[test]
fn a_peer_that_never_takes_what_is_sent_is_let_go() {
    let config = EndpointConfig {
        max_backlog: 100_000,
        ..EndpointConfig::default()
    };
    let mut game = Game::new(0, config);
    let end = End::new(&game.network);
    let mut good = game.client(&End::new(&game.network), "good");
    let mut bad = game.client(&end, "bad");
    game.run(&mut [&mut good, &mut bad], 100);
    // It is heard from, but hears nothing.
    game.end.unreachable.set(Some(end.address()));
    for _ in 0..60 {
        game.server.broadcast(Channel::Reliable, &[0; 5000]);
        game.run(&mut [&mut good, &mut bad], 20);
    }
    assert_eq!(game.names(), ["good"]);
    let why = |e: &Event| matches!(e, Event::Disconnected(_, why) if why == "doesn't keep up");
    assert!(game.server.take_events().iter().any(why));
}
