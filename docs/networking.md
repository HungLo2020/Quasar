# Networking

This page covers Quasar's networking libraries: for downloads, and for games that
don't use components or need more control. To let friends join a game made of components,
read [Multiplayer](multiplayer.md) instead.

| You need | Use |
|---|---|
| Exactly the same game on every machine, sending only inputs (fighting games, RTS) | [Lockstep and rollback](#lockstep-and-rollback) with `quasar-net` |
| A server that decides, with clients that predict and interpolate | [Client and server](#client-and-server) with `quasar-replicate` |
| To speak an existing or your own TCP protocol | [Byte streams](#byte-streams) with `quasar-replicate` |
| A TCP protocol nobody can read or change on the way | [Encrypted streams](#encrypted-streams) with `quasar-replicate` |
| To talk with browsers, or with tools that speak WebSocket | [WebSocket server](#websocket-server) with `quasar-replicate` |
| To get files from the web | [Downloads](#downloads) with `quasar-http` |

In the `quasar` crate these are the features `net`, `replicate`, `streams`, `tls`,
`websocket` and `http`. Only downloads over HTTPS and streams with `tls` are encrypted
without work of your own.

## Lockstep and rollback

`quasar-net` runs a [deterministic simulation](simulation.md) on every machine
and exchanges only the players' inputs. The simulation's `Input` is a `Vec` with
one entry per player:

<!-- sample:
use quasar_sim::{Simulation, StateHash, Tick};
#[derive(Default, Clone)] struct Duel;
impl Simulation for Duel {
    type Input = Vec<u8>; type Snapshot = Duel; type Error = std::convert::Infallible;
    fn update(&mut self, _: Tick, _: &Vec<u8>) -> Result<(), Self::Error> { Ok(()) }
    fn state_hash(&self) -> StateHash { StateHash::new(0) }
    fn snapshot(&self) -> Duel { self.clone() }
    fn restore(&mut self, _: &Duel) -> Result<(), Self::Error> { Ok(()) }
}
let buttons = 0u8; -->
```rust
use quasar_net::{NetEvent, Session, SessionConfig, SyncMode, UdpTransport};
use quasar_sim::SimulationConfig;

let mode = SyncMode::Rollback { max_prediction: 8 };
let mut config = SessionConfig::new(2, 0, mode, SimulationConfig::new(1, 42, "duel"));
config.input_delay = 2; // ticks

let transport = UdpTransport::bind("0.0.0.0:7700")?;
let peers = vec![(1, "192.168.1.5:7700".parse()?)]; // player number and address
let mut session = Session::new(config, Duel::default(), transport, peers)?;

// Once per fixed tick, with this player's input (here a u8 of button bits):
let advance = session.advance(buttons)?;
if advance.tick.is_none() {
    // Still waiting for the others. Send the same input again next tick.
}
for event in session.take_events() {
    if let NetEvent::Desync { tick, .. } = event {
        eprintln!("the machines disagree since tick {tick}");
    }
}
```

`SyncMode` decides what happens while another player's input is on its way:

- `Lockstep` waits for it. Set `input_delay` to at least the round trip in
  ticks and it never has to wait, but your own input lags by that much.
- `Rollback` assumes the others keep doing what they did. If that was wrong, it
  restores a snapshot and simulates again. `max_prediction` is how many ticks it
  may run ahead. `snapshot` and `restore` must be fast, because they run often.

Integers and byte arrays work as inputs. For your own type, implement `NetInput`,
which writes it into a fixed number of bytes. Keep analog values as integers, so
that small differences don't cause rollbacks.

Each packet repeats every input the other side hasn't acknowledged, so lost
packets need no handling. A peer that is silent for `timeout` (5 seconds)
is reported as `Disconnected`, and as `Reconnected` when it returns. Call `poll`
while the game is paused to keep the connection alive.

After a desync, compare `Session::journal` from both machines, or replay one
with [`quasar-sim`](simulation.md).

A runnable example plays a duel between two players on your machine:

```sh
cargo run -p quasar-net --example net_duel
```

## Client and server

`Server` and `Client` in `quasar-replicate` handle connecting, timeouts,
reliable and unreliable messages, and measuring the connection. You decide what
the messages contain.

```rust
use quasar_replicate::{Channel, Client, EndpointConfig, Event, Server, Stage, UdpTransport};

let mut server = Server::new(UdpTransport::bind("0.0.0.0:7600")?, EndpointConfig::default());

let address = "127.0.0.1:7600".parse()?;
let transport = UdpTransport::bind("0.0.0.0:0")?;
let mut client = Client::new(transport, address, "Ann", EndpointConfig::default());

// Each tick on the server, with a clock in milliseconds:
let now = 0;
server.update(now)?;
for event in server.take_events() {
    match event {
        Event::Connected(player) => {
            server.set_stage(player, Stage::Play);
            server.send(player, Channel::Reliable, b"welcome");
        }
        Event::Message { connection, payload, .. } => println!("{connection:?}: {payload:?}"),
        Event::Disconnected(player, reason) => println!("{player:?} left: {reason}"),
        Event::StageChanged(..) => {}
    }
}

// Each tick on the client:
client.update(now)?;
client.send(Channel::Unreliable, b"input");
```

- `Channel::Reliable` messages arrive once and in order. `Channel::Unreliable`
  messages can be lost or reordered. Those over 1000 bytes are not sent, and
  `LinkStats::refused` counts them. Use unreliable
  messages for anything the next tick replaces, such as positions.
- A connection moves through `Stage::Login`, `Configuration` and `Play` when the
  server calls `set_stage`. Every message carries the stage it arrived in.
- `EndpointConfig::protocol` must be the same on both sides. Change it when old
  clients can no longer join.
- `stats` returns round trip, data rates and resends for a connection.
- An address has one connection, and can start a new one once a second. A client that
  crashed and starts again sooner waits for that by itself.

`TcpServerTransport` and `TcpClientTransport` (feature `streams`) replace UDP
where it is blocked. To carry the packets some other way, implement `Transport`. If
that way never loses or reorders anything, return true from `is_reliable`, and nothing
is resent. `Server::address` and `connection_at` find the address of a connection and
the reverse.

### Large messages

A reliable message can be up to 16 MB (`EndpointConfig::max_message`, the same on
both sides). A larger one ends the connection. Quasar splits it up and adapts the
sending rate to the connection.

Reliable messages behind a large one wait for it. Send a world in pieces, nearest
first, and pause while `Server::backlog` is high. A peer with more than 64 MB waiting
(`EndpointConfig::max_backlog`) is disconnected. For fast connections over long
distances, raise `send_window` from 1 MB to up to 4 MB.

### Compression and encryption

For compression, give both sides the same `Compression` with `set_compression`
before they connect. A packet that doesn't get shorter is sent as it is.
`decompress` is told how long a packet may become and must stop there, or a few
hostile bytes could fill the memory.

**Quasar doesn't encrypt these connections by itself.** Everything that `Server` and `Client` send can
be read and changed on the way until your game supplies one through the
`Encryption` trait. Use an authenticated cipher from a library, such as
ChaCha20-Poly1305, and make its nonce from the packet number that `seal` and
`open` get. Agreeing on keys, and proving who the other side is, is also up to the
game.

Every connection needs a key of its own for each direction. `seal_with` encrypts
everything a side sends from then on. After `open_with`, a side drops all packets
that its key doesn't open. Switch it on in this order, and send nothing else
meanwhile:

1. The client sends its part of the key exchange.
2. The server calls `open_with` and sends its part.
3. The client calls `open_with` and `seal_with`, and sends that it is ready.
4. The server receives that and calls `seal_with`.

After its call to `open_with`, a side must end the connection if an
`Event::Message` has `encrypted: false`. That message arrived before the call, so
anyone could have written it. Someone who can change packets on their way can
still end a connection.

### Moving objects

These types send positions in few bytes and play them back smoothly. Send them on
the unreliable channel.

| Type | Where | |
|---|---|---|
| `Known` | Server | Per player: which objects are near enough to know about. `look` returns the new ones, nearest first, and the ones to forget |
| `Moves` | Server | The positions for one tick. `Moves::is_due` says which objects to include, `write` makes packets that fit |
| `HostClock` | Client | Which server tick to show. It stays slightly in the past, so that late and lost packets don't show |
| `Following` | Client | Per object: its recent positions, interpolated. `now` can also show one as soon as its news arrive, for a vehicle that the player steers |

On the client:

<!-- sample:
use quasar_replicate::{Following, HostClock};
use std::collections::HashMap;
let packet: Vec<u8> = vec![];
let mut clock = HostClock::default();
let mut objects: HashMap<u32, Following> = HashMap::new(); -->
```rust
use quasar_replicate::Moves;

// For each packet:
if let Some(moves) = Moves::read(&packet) {
    clock.hear(moves.tick);
    for group in &moves.from {
        for moved in &group.moved {
            let place = group.origin + moved.at.translation.as_dvec3();
            objects.entry(moved.id).or_default().hear(moves.tick, place, moved);
        }
    }
}

// Once per tick:
clock.tick();
for (id, object) in &mut objects {
    let steered = *id == 7;
    if let Some(at) = object.now(&clock, steered) {
        println!("draw {id} at {}", at.place);
    }
}
```

Change `Moved::jumps` when an object teleports, so that it doesn't slide there.

### Predicting your own player

A player shouldn't have to wait for the server to see their own movement. The
client sends its inputs as `Inputs`, which repeats the last few ticks to survive
packet loss. On the server, an `InputLine` per player gives you one input per tick
with `take`. The client moves at once and corrects itself in one of two ways:

- `Prediction` reruns your movement code. Implement `PredictionModel` with the
  player's state, input and one `step`. `predict` applies an input, and
  `reconcile` compares with the server's state and replays what came after it. It
  is exact, but the result of `step` may depend only on state and input. Create
  the server's `InputLine` with more room, such as `InputLine::new(64)`, because
  each input it drops causes a correction.
- `SmoothPrediction` works with any movement code, including physics. `note`
  records where the player was after each tick, and `correct` returns how far to
  move it, in small steps, when the server disagrees.

Players see a moving ship slightly in the past, so a player who stands on one is never
in the same world position on both computers. If your game has moving platforms, let the
server send the player's place on the ship instead: put the ship's number in `Moved::on` and
the result of `Place::inside` in `Moved::at`. On the client, `SmoothPrediction::on` tells you
which body the server named. Pass `note` the place inside that body as the client shows it,
and turn the step from `correct` by the body's rotation.

### Lag compensation

Players see others slightly in the past, so a shot that hits on the shooter's
screen would miss on the server. `HitboxHistory` stores the hitboxes of the last
few ticks and tests the shot at the tick the shooter saw:

<!-- sample:
use quasar_replicate::{InputLine, Hitbox};
let line = InputLine::<u8>::default();
let (tick, boxes) = (1, Vec::<Hitbox<u32>>::new());
let (from, direction, shooter) = (Vec3::ZERO, Vec3::X, 1u32); -->
```rust
use quasar_replicate::HitboxHistory;

let mut history = HitboxHistory::new(30); // ticks

// Each tick on the server:
history.record(tick, boxes);
if let Some(hit) = history.raycast(line.seen(), from, direction, 100.0, Some(shooter)) {
    println!("hit player {} at {}", hit.key, hit.point);
}
```

`InputLine::seen` is the tick the player saw when making the current input. The
length of the history limits how far back a shot can reach.

### Hosting and testing in one process

`ListenLink::new` returns a server and a client connected in memory, so that a
player who hosts runs the same code as one who joins. `pump` updates both.
`ListenLink::threaded` is for a server on its own thread, such as
`quasar_runtime::ListenServer`.

`ListenLink::with_conditions` simulates latency, jitter, loss and duplicate
packets with a seed, for tests that are the same on every run. `MemoryNetwork`
does it for any number of endpoints, and works with `quasar-net` too. `Delayed`
adds latency and packet loss to a real transport.

## Byte streams

With the feature `streams`, `quasar-replicate` can speak a TCP protocol byte for
byte, for example that of an existing game or server. It does the buffering,
limits and timeouts, and adds nothing to the stream. You supply the format:

- `Framing` splits the stream into packets. `LengthPrefixed` has the common
  ones: `u32_le` and `varint`.
- `PacketTransform` changes each packet, for example to compress it.
- `StreamCipher` encrypts the whole stream. You can switch it on in the middle
  of a connection; it applies from exactly the next byte.
- The stage is any `Copy` type of yours, such as handshake, login and play.

```rust
use quasar_replicate::{LengthPrefixed, StreamConfig, StreamEvent, StreamServer};
use std::net::TcpListener;

#[derive(Clone, Copy, Debug)]
enum Stage { Handshake, Play }

let listener = TcpListener::bind("0.0.0.0:25565")?;
let framing = || LengthPrefixed::varint(3, 1 << 21); // length bytes, largest packet
let mut server = StreamServer::new(listener, StreamConfig::default(), framing, Stage::Handshake);

// Each tick, with a clock in milliseconds:
server.update(0)?;
while let Some((player, stage, packet)) = server.receive() {
    println!("{stage:?}: {} bytes", packet.len());
    server.set_stage(player, Stage::Play);
    server.send(player, b"hello")?;
}
for event in server.take_events() {
    if let StreamEvent::Disconnected(player, reason) = event {
        println!("{player:?} left: {reason}");
    }
}
```

For a client, wrap the stream from `stream::connect_tcp` in a `StreamConnection`. It has
`next_packet`, `send` and `update`, and these for finer control:

| Function | |
|---|---|
| `send_buffered`, `mark_flush` | Queue several packets and write them together |
| `written` | The number of the last packet fully written. `send` returns each packet's number |
| `try_next_packet` | Returns a decoding error instead of closing, so you can send a reason first |
| `peek_raw`, `take_raw`, `send_raw`, `set_unframed` | Work with bytes outside the framing |
| `wait`, `waker` | Sleep until there is something to do, for your own network thread |

`StreamConfig` limits the read and write buffers and the number of connections,
and closes connections that are silent for 30 seconds.

**Sleeping between packets.** `server.wait(timeout)` sleeps until somebody connects,
any connection has something, or the time is over. It is one sleep however many
connections there are. `server.waker()` ends it from another thread. In a server made
with `run_server`, wait in `BetweenTicks`, so packets are read when they arrive and not
at the next tick:

<!-- sample:
use quasar_replicate::{LengthPrefixed, StreamConfig, StreamServer};
let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
let server = StreamServer::new(listener, StreamConfig::default(), || LengthPrefixed::u32_le(1 << 20), ());
-->
```rust
use std::net::TcpListener;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Resource)]
struct Net {
    server: Mutex<StreamServer<TcpListener, ()>>, // a resource needs the Mutex
    started: Instant,
}

fn read_packets(
    mut net: ResMut<Net>,
    deadline: Res<TickDeadline>,
    mut work: ResMut<BetweenTicksWork>,
) -> Result {
    let Net { server, started } = &mut *net;
    let server = server.get_mut().unwrap();
    server.wait(Some(deadline.remaining()))?;
    server.update(started.elapsed().as_millis() as u64)?;
    while let Some((player, _, packet)) = server.receive() {
        println!("{player:?}: {} bytes", packet.len());
    }
    work.more(); // again until the next tick is due
    Ok(())
}
app.insert_resource(Net { server: Mutex::new(server), started: Instant::now() });
app.add_systems(BetweenTicks, read_packets);
```

**A player in the same process.** Make two ends with `packet_link_pair` and give one to
`server.add_link(link, addr)`. The server then treats it like any other connection, but
its packets are handed over as they are, without framing, compression or encryption.

**Ending a connection.** `server.disconnect(player, reason)` sends what is still queued,
such as the packet that says why, even if the player reads slowly. This goes on in the
background for up to `close_timeout_ms`. Before your program ends, call `update` until
`server.closing()` is 0.

### A connection on its own thread

If you update once per frame, every packet waits for the next frame.
`StreamDriver` runs a connection on its own thread, which reads and writes as
soon as it can:

<!-- sample:
use quasar_replicate::{LengthPrefixed, StreamConnection, stream::connect_tcp};
let stream = connect_tcp("127.0.0.1:25565", std::time::Duration::from_secs(5))?;
let connection = StreamConnection::new(stream, LengthPrefixed::u32_le(1 << 20), ());
let packet: Vec<u8> = vec![]; -->
```rust
use quasar_replicate::{DriverConfig, StreamDriver};

let driver = StreamDriver::spawn(connection, DriverConfig::default())?;
driver.send(packet)?;
while let Some((_stage, _packet)) = driver.next_packet() {
    // Handle it.
}
if let Some(reason) = driver.closed() {
    println!("connection closed: {reason}");
}
```

None of these calls wait for the network. Use `run` to change the connection from
your thread. If a received packet changes how the next one is read, such as one
that starts encryption, handle it on the network thread: `spawn_with` takes a
function that is called there for every packet and may also decode it into your own
type. When `max_waiting` decoded inbox entries are waiting for you, the driver
stops taking packets from the connection. With a TCP stream, the separate read
buffer eventually fills and flow control slows the other side.

`max_waiting_bytes` is the same limit in bytes. It counts packets as they were
received, not what your function made of them.

A successful `send` queues a packet and gives it a number. It does not mean that the
transport accepted it or the other side processed it. `written` is the number of the last
packet that was written, and `unwritten_bytes` is how much is still waiting, from the
driver's queue to the socket. Nothing is refused, so if you have much to send, such as a
world, keep the rest yourself and send it in a later frame:

<!-- sample:
use quasar_replicate::{DriverConfig, PacketLinkConfig, StreamDriver, packet_link_pair};
let (link, _other) = packet_link_pair((), PacketLinkConfig::default());
let driver = StreamDriver::spawn(link, DriverConfig::default())?;
let mut chunks = std::collections::VecDeque::from([vec![0u8; 100]]); -->
```rust
// Each frame:
while driver.unwritten_bytes() < 1 << 20 {
    let Some(chunk) = chunks.pop_front() else { break };
    driver.send(chunk)?;
}
```

A thread that only produces packets can sleep in `wait_written(max_bytes, timeout)`
instead. Stay below the stream's `max_write_buffer` (16 MiB unless you change it): a
connection with more unsent bytes is closed.

`packet_link_pair` connects two ends in the same process with the same functions
and no framing, compression or encryption, optionally with simulated latency.
Write your code against the `Connection` trait and it works with both. A link has no
buffer limits: if the receiver stops taking packets, they stay in the link. They count as
unwritten until the other side takes them, so the loop above works here too. Without a
driver, such as for a link in a `StreamServer`, look at `stats().write_backlog`.

`close` requests graceful closure, allowing previously flushed data to go out;
dropping the driver requests closure without waiting for its worker. If the
program needs to know that the worker has actually stopped, keep the driver
and use `close_and_join`. A retained callback can still run until the worker
exits, so session-owned state must not be reused merely because closure was
requested.

### Encrypted streams

With the feature `tls`, byte streams are encrypted with TLS, the same as HTTPS. On the
server, put a `TlsListener` around the TCP listener:

<!-- sample:
use quasar_replicate::{LengthPrefixed, StreamConfig, StreamServer};
use std::net::TcpListener;
let framing = || LengthPrefixed::u32_le(1 << 20); -->
```rust
use quasar_replicate::{TlsListener, tls::TlsIdentity};

let certificate = std::fs::read("certificate.pem")?;
let key = std::fs::read("key.pem")?;
let identity = TlsIdentity::from_pem(&certificate, &key)?;

let listener = TlsListener::new(TcpListener::bind("0.0.0.0:7700")?, identity);
let mut server = StreamServer::new(listener, StreamConfig::default(), framing, ());
```

On the client, put a `TlsStream` around the TCP stream:

<!-- sample:
use quasar_replicate::{LengthPrefixed, StreamConnection, stream::connect_tcp};
use std::time::Duration; -->
```rust
use quasar_replicate::tls::{TlsClient, TlsStream, Trust};

let client = TlsClient::new(&Trust::System)?; // keep it for later connections
let stream = connect_tcp("play.example.com:7700", Duration::from_secs(5))?;
let stream = TlsStream::connect(stream, "play.example.com", &client)?;
let connection = StreamConnection::new(stream, LengthPrefixed::u32_le(1 << 20), ());
```

Everything else works as before, `StreamDriver` too.

- **Certificates.** `Trust::System` accepts servers with a certificate from a public
  authority, such as Let's Encrypt. If players run servers without one, ship your own
  certificate and use `Trust::Only`. There is no way to switch the check off.
- **Files.** Certificate and key are PEM files, and the key can't have a password.
  `TlsListener::set_identity` uses a renewed certificate for everyone who connects after
  that.
- **Who is connected.** The server reports a connection before the two ends agreed on
  keys. Trust it only after its first packet, and check who the player is yourself.
- **Building.** Encryption comes from the library ring, which has parts in C. Cargo
  builds them with the C compiler that Rust already uses for linking. On Windows on ARM,
  install clang too. To build for another kind of machine, you need a C compiler for it.

## WebSocket server

With the feature `websocket`, a browser or any other WebSocket client can connect to your
game, for example an admin page for a dedicated server. A `WebSocketListener` makes a
`StreamServer` in which every packet is one message:

```rust
use quasar_replicate::StreamConfig;
use quasar_replicate::websocket::{WebSocketAnswer, WebSocketConfig, WebSocketListener};
use std::net::TcpListener;

let listener = TcpListener::bind("127.0.0.1:7800")?;
let password = "Bearer swordfish"; // read it from your settings
let listener = WebSocketListener::new(listener, WebSocketConfig::default(), move |request| {
    if request.path() != "/admin" {
        WebSocketAnswer::Refuse(404)
    } else if request.header("Authorization") != Some(password) {
        WebSocketAnswer::Refuse(401)
    } else {
        WebSocketAnswer::Accept
    }
});
let mut server = listener.into_server(StreamConfig::default(), ());

// Each tick, with a clock in milliseconds:
server.update(0)?;
while let Some((client, _, message)) = server.receive() {
    println!("{}", String::from_utf8_lossy(&message));
    server.send(client, br#"{"players": 3}"#)?;
}
```

- To encrypt it, give it a [`TlsListener`](#encrypted-streams) in place of the TCP
  listener. Do that whenever it can be reached from other computers, because the password
  is readable otherwise.
- Browsers can't send an `Authorization` header. They can offer protocols, which
  `request.protocols()` lists. Answer with one of them: `WebSocketAnswer::AcceptProtocol`.
- Any website can make its visitors' browsers connect to your server, also to one on
  their own computer. If you let browsers in, check the header `Origin` too.
- Messages are text, or bytes with `MessageKind::Binary`. A client that sends the other
  kind, or a message over 1 MB (`max_message`), is disconnected.
- Quiet clients are asked every 10 seconds whether they are still there
  (`ping_after`). Keep that shorter than `StreamConfig::idle_timeout_ms`, and call
  `update` at least that often.

There is no WebSocket client.

## Downloads

`quasar-http` gets files over HTTP and HTTPS. Each request runs on its own thread, so no
frame waits for it:

```rust
use quasar_http::{Checksum, Http, Request};

let http = Http::default(); // keep it for later requests
let mut request = Request::new("https://example.com/maps/canyon.zip").max_size(50 << 20);
let sha256 = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
if let Some(checksum) = Checksum::from_hex(sha256) {
    request = request.checksum(checksum);
}
let mut download = http.download(request, "maps/canyon.zip");

// Every frame:
let progress = download.progress();
println!("{} of {:?} bytes", progress.received, progress.total);
match download.poll() {
    None => {} // still running
    Some(Ok(_)) => println!("the map is there"),
    Some(Err(error)) => println!("no map: {error}"),
}
```

The file only appears under its name once all of it arrived and the checksum is right.
`cancel`, or dropping the `Transfer`, ends it without a file. For something small, such as
news or a list of servers, `Http::fetch` puts the answer in `Response::body`.

| Limit | Set with | Unless you set it |
|---|---|---|
| Largest size | `Request::max_size` | 256 MB |
| Time for all of it | `Request::time_limit` | None |
| Time without anything arriving | `HttpConfig::silence_timeout` | 30 seconds |
| Redirects to another address | `HttpConfig::max_redirects` | 8 |

If an address comes from somebody else, such as the server a player joined, ask the
player first. The request comes from the player's computer, so it can reach their home
network, and the server that gets it sees their IP address.

HTTPS checks the server's certificate like [encrypted streams](#encrypted-streams) do, with
`HttpConfig::trust`, and never goes on to an address without HTTPS. The library can't send
files or forms.
