# Networking

This page is about the parts. To let friends join your game, begin with
[Playing together](multiplayer.md): it is done with a few components.

`quasar-net` synchronises a deterministic `quasar-sim` game between peers by
exchanging player inputs only. Every machine runs the same
[`Simulation`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-sim/src/lib.rs) on the same inputs, so they
compute the same frames without sending state.

## Sessions

```rust
let mut config = SessionConfig::new(2, local_player, SyncMode::Lockstep, sim_config);
config.input_delay = 3;
let mut session = Session::new(config, game, UdpTransport::bind("0.0.0.0:7700")?, peers)?;
// once per fixed tick:
let advance = session.advance(my_input)?;
for event in session.take_events() { /* Desync, Disconnected, Reconnected */ }
```

The simulation's input is `Vec<I>`: every player's input for the frame,
indexed by player. `I` implements `NetInput` (a fixed-size wire encoding;
integers and byte arrays already do).

- **Lockstep** runs a frame once every player's input for it has arrived.
  With an `input_delay` of at least the round trip in frames it never
  waits; local input lags by `input_delay` frames.
- **Rollback** runs frames immediately on predicted remote inputs (each
  player's last input). When a real input arrives that differs, the session
  restores the snapshot before that frame and resimulates up to the present.
  `max_prediction` caps how far it may run ahead of the confirmed inputs.
  `Simulation::snapshot` and `restore` must be cheap.

`Session::current_tick` is the latest simulated frame (possibly predicted);
`Session::confirmed_tick` is the latest frame simulated with every real
input.

## Reliability and desyncs

Datagrams carry every input the receiver has not acknowledged, so loss,
duplication and reordering need no separate reliability layer. Each packet
also carries the state hashes of recent confirmed frames; each frame that
differs raises one `NetEvent::Desync`, the first one first. `Session::journal`
returns the confirmed frames (inputs plus hashes) as a `quasar_sim::Journal`
for replay and divergence reports. It keeps all of them: for a session that
runs for days, set `SessionConfig::keep_journal` to `false`.

A datagram that can't be sent, because the network is down for a moment, counts
as lost. A peer silent for `SessionConfig::timeout` is reported once as
`Disconnected`, and as `Reconnected` when it is heard again. No threads are
created: all I/O happens inside `advance` and `poll` (call `poll` while
paused to keep peers informed).

## Transports

- `UdpTransport`: non-blocking UDP; datagrams stay under `MAX_DATAGRAM`
  (1200 bytes).
- `MemoryNetwork`: in-process endpoints with seeded latency, jitter, loss
  and duplication. Tests use it to prove that peers agree over bad links.

Implement `Transport` for other carriers (relays, platform sockets). An error from
its `send` means that this datagram is lost, nothing more.

## Client and server (quasar-replicate)

`quasar-replicate` is the authoritative client/server counterpart to the
peer-to-peer sessions above. The components of [Playing together](multiplayer.md) are
built from these parts, and a game without entities uses the same ones:

- **Endpoints.** `Server` and `Client` run a connection handshake
  (connect, a cookie that proves the address, accept or deny), per-connection
  timeouts and a small link layer:
  sequence numbers with ack bitfields, reliable ordered channels with
  fragmentation for messages over `FRAGMENT` bytes, unreliable channels, resend by
  measured round-trip time, optional [compression and
  encryption](#compression-and-encryption), and `LinkStats` per connection. Connection stages (for example loading, then
  playing) travel on a control channel; only the server changes them. A
  client that crashed and comes back from the same address gets a new
  connection, and a network that is down for less than `timeout_ms` ends
  none. Call `update(now_ms)` each frame; it
  returns `Event`s. No threads are created.
- **[Things that move](#things-that-move)**, [one's own
  player](#ones-own-player) and [hits](#hits-where-the-shooter-saw-them).

Transports: the quasar-net `MemoryNetwork` (seeded loss and latency),
`UdpTransport`, and `TcpServerTransport`/`TcpClientTransport` with
length-prefixed framing for games that want a stream socket. The tests in
`crates/quasar-replicate/tests` cover a lossy simulated network, determinism,
deny and timeout paths, UDP and TCP, prediction and rewound hits, large
messages over full and lossy lines, damaged packets and hostile peers.

### Things that move

At the host, each player has a `Known`: what they know of. Once a tick, `look`
compares it with what there is, by how far away each thing is and up to where one gets
it. It gives what the player is to forget, and what is new, the nearest first. Tell of as much
as the line takes and `add` that; the rest comes again next time.

Where things moved to goes into `Moves`: the host's tick, the last input it used of this
player, and a `Moved` for each thing with its number and place. `write` makes packets
of a size that fits, `read` reads one; what has a place that is no number is left out.
Send them unreliably. `Moves::is_due` says what
to put in: what moved within the last ticks, and everything else now and then.

At the player, one `HostClock` hears the tick of every packet, and a `Following` for each
thing hears where it was:

```rust
clock.hear(moves.tick);
for from in &moves.from {
    for moved in &from.moved {
        let place = from.origin + moved.at.translation.as_dvec3();
        ways.entry(moved.id).or_default().hear(moves.tick, place, moved);
    }
}
// Once a tick:
if let Some(now) = clock.tick() {
    for way in ways.values_mut() {
        let at = way.at(now); // place, rotation, scale, and whether it jumped
    }
}
```

The clock shows the others a little in the past, just enough for the line's delay to
vary and for a packet to get lost, so they move smoothly. A thing with another number in
`jumps` than before is there at once.

### Large messages

A reliable message can be as large as `EndpointConfig::max_message` (16 MB). It
leaves in parts, no faster than the line takes them: a connection has at most
`LinkStats::send_window` bytes on their way at once. That begins at 32 kB,
grows while everything arrives, and halves when more than a tenth is lost,
which is how a full line shows. `EndpointConfig::send_window` (1 MB) is where
it stops growing; raise it (4 MB at most) for a fast line to far away.

One message of 5 MB, on the simulated network with an update every 10 ms
(`cargo test --release -p quasar-replicate --test large_messages -- --ignored
--nocapture`):

| Line | Takes | Sent for it |
|---|---|---|
| Same computer | 0.08 s | 5.1 MB |
| 50 ms each way | 0.85 s | 5.1 MB |
| 50 ms each way, 1% lost | 1.0 s | 5.2 MB |
| 50 ms each way, 5% lost | 9.3 s | 5.5 MB |
| 20 ms each way, 100 Mbit/s | 0.8 s | 5.5 MB |
| 50 ms each way, 20 Mbit/s | 2.4 s | 5.9 MB |
| 50 ms each way, 5 Mbit/s | 8.4 s | 5.4 MB |

- Reliable messages arrive in order, so what is sent after a large message
  waits for it. Send a world in pieces, nearest first, and wait with more while
  `Server::backlog` is high. Unreliable messages never wait.
- A message over `max_message`, sent or received, ends the connection with the
  reason "message too large". Set it on both sides. It also limits what one
  peer can make the other keep in memory: one unfinished message and 4 MB of
  parts that came early.
- Reliable messages that wait for a peer may take `EndpointConfig::max_backlog`
  (64 MB) of memory. More ends the connection with "doesn't keep up".
- An unreliable message over `FRAGMENT` (1000 bytes) is not sent, and counted in
  `LinkStats::refused`.
- A packet that can't be read counts as lost.

### Compression and encryption

Give both sides the same `Compression` with `set_compression` before they
connect. A packet that doesn't get shorter is sent as it is.
`decompress` is told how long a packet may become and has to stop there, as
a few hostile bytes could otherwise fill the memory.

**Quasar has no cipher.** What `Server` and `Client` send can be read and
changed on its way until the game brings a cipher from a library made for that,
through the trait `Encryption`: `seal` and `open` of an authenticated cipher
(AEAD) such as ChaCha20-Poly1305, with a number for the nonce that is different
for every packet. The tag may have `MAX_TAG` (32) bytes. Agreeing on keys, and
proving who the other one is, is up to the game too.

A connection has a key for each direction, never used anywhere else. `seal_with`
encrypts all that a side sends from then on, goodbyes and packets sent again
included. After `open_with` it takes only packets that its key opens: one that is
readable, altered or a copy counts as lost. To switch it on:

1. The client sends its part of the key exchange.
2. The server calls `open_with` and sends its part, still readable.
3. The client calls `open_with` and `seal_with`, and sends that it is ready.
4. The server gets that and calls `seal_with`.

Neither sends anything else in between. From when a side has called
`open_with`, it ends the connection at an `Event::Message` whose `encrypted` is
`false`: that came before the call, so anybody on the line may have written it.
Somebody who can change packets on their way can still end the connection.

### Byte streams: a game's own protocol

This needs the feature `streams` of `quasar` or `quasar-replicate`, and so does the TCP
transport. The rest of the networking works without it.

`Server` and `Client` speak Quasar's own wire format. A game that must speak
an existing protocol byte for byte (its own established format, a
third-party server, a ported game) uses the stream layer instead. The engine
keeps the plumbing: non-blocking IO, read and write buffering, backpressure,
accept and connect, idle timeouts, buffer and connection limits
(`StreamConfig`), per-connection `StreamStats`, and packets delivered one at
a time in arrival order. The game supplies what defines its protocol:

- `Framing`: how the byte stream splits into packets. `LengthPrefixed` has
  `u32_le` and VarInt (`varint`) length prefixes with the game's size cap.
  `StreamConfig::max_read_buffer` has to be larger than that cap: a packet that
  doesn't fit is an error.
- `StreamCipher`s, one per direction, over the whole byte stream (length
  prefixes included), switched on mid-connection (`set_ciphers`). Bytes
  already read but not yet decoded are deciphered with the new cipher, so a
  switch applies from exactly the next byte.
- `PacketTransform`: a per-packet transform with the game's own header, for
  example compression above a size threshold.
- Stages: any `Copy` type the game defines (handshake, login, play, ...), set
  per connection with `StreamServer::set_stage`. The engine puts nothing on
  the wire itself: no handshake, no keepalive.

`StreamConnection` wraps one stream (`TcpStream` or the in-memory
`memory_stream_pair`), `StreamListener` accepts them (`TcpListener`,
`MemoryListener`) and `StreamServer` runs many connections: call
`update(now_ms)`, then `receive()` one packet at a time and
`take_events()` for connects and disconnects. No threads are created, except
by [`StreamDriver`](#a-connection-on-its-own-thread). The
TCP transport of `Server`/`Client` is itself a `StreamConnection` with
`u32` framing.

A game that runs its own connection loop gets more control per connection:

- `send` returns a sequence number, and `written()` is the highest one whose
  bytes the stream has fully taken, so a game can close right after its
  goodbye packet is out or signal flow control. `last_frame_sent` and
  `last_frame_received` give each packet's wire size (prefix and
  compression included).
- Write vs write-and-flush: `send_buffered` encodes a packet now (with the
  transform and cipher in force now, so a later packet that switches them
  doesn't change it) but keeps it behind a flush barrier. `flush` (and
  `update`) write only up to the last `mark_flush`, and `send` marks after
  its own packet, so `written()` reaches a buffered packet only after the
  game flushed it, as in netty-style stacks. `buffered()` counts the packets
  behind the barrier; `StreamServer::send_buffered` / `mark_flush` and
  `PacketLink` have the same calls.
- `try_next_packet` returns a typed `StreamError` (`kind` is `Framing` or
  `Transform`, `error` the `io::Error`) and leaves the connection open, so
  the game can send a disconnect packet with a reason before it closes.
  `next_packet` still closes by itself. `StreamServer::receive_checked` is
  the server version.
- `peek_raw` and `take_raw(n)` read undecoded bytes before any framing (to
  sniff a legacy ping or proxy header), `send_raw` writes bytes unframed,
  and `set_unframed` runs the connection raw for good (an admin console):
  each read becomes one packet and sends go as they are.
- `fill` and `flush` read and write until the stream says `WouldBlock`, so
  they are safe with an edge-triggered poller registered on `stream_mut()`.
  `fill` returns `true` when it stopped at the read-buffer limit instead:
  call it again after taking packets.

#### A connection on its own thread

Polling once per frame makes a packet wait for the frame, both ways.
`StreamDriver` moves a connection to a named thread that sleeps while there is
nothing to do, reads and decodes as soon as bytes arrive, and writes as soon as
the game sends (well under a millisecond on one machine):

```rust
let driver = StreamDriver::spawn(connection, DriverConfig::default())?;
driver.send(packet)?;
while let Some((stage, packet)) = driver.next_packet() {
    // ...
}
if let Some(reason) = driver.closed() {
    // Every packet from before the close has come out by now.
}
```

- No call waits for the network. `send`, `send_buffered`, `mark_flush`,
  `set_stage` and `run` take effect on the thread in the order they were
  called, so `run(|connection| connection.set_packet_transform(...))` changes
  the form of what is sent after it, and of nothing before it.
- A received packet that changes how the next one is read (encryption or
  compression starts) must be handled before the next one is decoded. Give
  `spawn_with` a function for that: it runs on the thread for each packet, may
  change the connection, answer or close it, and returns what the game should
  get. It is also the place for heavy decoding, since it can return any type.
- `max_waiting` limits the packets that wait for the game. Past it the thread
  stops decoding and then reading, so the other end is slowed down. Such a
  pause never counts as an idle timeout.
- `close(reason)` first writes what was flushed, for at most `close_timeout`;
  `close_and_join` also waits for that. Dropping the driver closes it.
- It runs a `PacketLink` too, so a game can treat its own listen server like a
  remote one. Both are a `Connection`: a packet function that is generic over
  it (`fn handle<C: Connection>(connection: &mut C, ...)`) works for either,
  while `run` and `spawn_with` still give the concrete type, for ciphers and
  the like.
- `written()`, `stats()` and `try_next_packet()` work as on the connection.
  `wait(timeout)` lets another thread of the game sleep until there is a
  packet.

A game with its own loop can sleep too. `StreamConnection::wait(&config,
timeout)` returns when there is something to read, a blocked write fits again,
the connection closed, a `waker()` was used from another thread, or the time is
over. After each wait, call `update` and take every packet. `PacketLink` has
the same `wait` and `waker`, with its simulated latency included. The two ends
of a link normally share the clock given to `update`; an end on its own thread
calls `use_real_time` once instead, which a `StreamDriver` does for it. A game's own
`ByteStream` gets all this by implementing `WaitStream`, with `Waiter::tcp` for
the socket underneath or `Waiter::told` when there is none.

Bursts are cheap to take apart: `fill` can read thousands of small packets at
once, and taking them one by one costs the same per packet however many wait
(25,000 packets in one read take about 0.4 ms).

`packet_link_pair(stage, PacketLinkConfig)` joins two in-process ends with
the same `send` / `next_packet` / stage / `written` / close interface but no
bytes at all: whole packets, no framing, transform or cipher. That suits a
listen server and its local client. `latency_ms` and `jitter_ms` delay
delivery on the receiver's clock (`update(now)`), in order.
`set_latency(config)` changes them on a live end for the packets it sends from
then on (packets already on their way keep their due time), and
`send_delayed(packet, extra_ms)` / `send_buffered_delayed` use the game's own
extra delay in place of the drawn jitter, for its own range and random source.

### One's own player

It moves at once, and is put right when the host saw it otherwise. There are two ways:

- `Prediction<M>` is exact. It runs a game's `PredictionModel` (state, input, `step`):
  `predict(tick, input)` applies input at once and keeps it until the server confirms it;
  `reconcile(tick, server_state)` either confirms the prediction or rewinds to the server
  state and replays the unconfirmed inputs, returning the state shown before so games can
  smooth the snap. The rules have to be a function of the state and the input.
- `SmoothPrediction` works with any rules, also with physics that others take part in. The
  game moves the player as always and notes where it got to (`note`). `correct` compares
  that with the host and says how far to move it, a part of the mistake each
  time, or to put it there at once if it is far off. The components use this one.

What the player did goes to the host as `Inputs`: the last few ticks in every packet, so that a
lost one costs nothing. `InputLine` at the host takes them in, leaves out what it
had already, and gives one a tick with `take`. When more wait than are needed, it drops those
that repeat the one before, so a delay doesn't stay and no press of a button is missed.
With `Prediction`, give it more room (`InputLine::new(64)`), because there each input
that is left out is a correction.

### Hits where the shooter saw them

Others are seen a little in the past, so a shot that hits on the screen would miss at the server.
`HitboxHistory<K>` keeps a few ticks of hitboxes there.
`raycast(seen, ...)` checks a shot against the boxes at the fractional tick the shooter was
looking at, interpolated between recorded ticks and clamped to the window. A time or
an origin that is no number hits nothing.
`InputLine::seen` is that tick for the input in use. With the components it is
[`Multiplayer::seen_by`](multiplayer.md#shots).

`tests/prediction.rs` runs both over the lossy simulated network: server-only
wind and knockback force rewinds that end with the client exactly where the
server is, and shots aimed at the interpolated target hit after rewind and
miss without it.

### Listen mode

`ListenLink::new(name, config, step_ms)` returns an in-memory link, a
server endpoint and a client endpoint that is already connecting;
`pump(&mut server, &mut [&mut client])` updates both and delivers packets.
The game code is the one it uses for a dedicated server and remote clients,
and the server app sets `Role::Listen`.

For a server on its own thread (`quasar_runtime::ListenServer`), `ListenLink::threaded(name, config)` returns
a server and client endpoint on a perfect in-memory link with no shared
pump: each side updates its own endpoint from its own loop and clock, and
datagrams arrive as they are sent. `cargo test -p voxel-blocks --test
server_loop` runs the voxel server that way at 20 Hz next to a client
rendering at 4 fps, and checks that the client hears every tick.

### Shooter fixture: 64 bots at 60 Hz

`examples/nightwatch/src/net.rs` plays a 60 Hz deathmatch between 64 bot
clients and an authoritative server over the simulated network (about
50 ms each way, jitter, 2% loss, 1% duplication). Commands go out
unreliably with the last four repeated; clients predict their movement and
reconcile with the server's echo of their last processed command; the server
sends everyone `Moves` and checks shots against `HitboxHistory`
at the tick the shooter saw. `cargo test -p nightwatch --no-default-features
--test net` (and `nightwatch --net-bots 64 --ticks 600`) checks that every
bot connects and converges on the server's state, that shots hit after
rewind, far fewer would hit the same player without it, the server tick
fits in 16.7 ms, and the same seed replays the same match.

## Example and tests

`cargo run -p quasar-net --example net_duel` runs a two-player rollback duel
over localhost UDP (or between machines with `--local`, `--bind`,
`--peer`). The crate tests cover lockstep and rollback over a 20%-loss,
reordering, duplicating link, prediction limits, desync reporting, timeouts,
malformed packets and real UDP sockets.
