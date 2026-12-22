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
also carries the state hashes of recent confirmed frames; a mismatch raises
`NetEvent::Desync` with the first differing tick. `Session::journal`
returns the confirmed frames (inputs plus hashes) as a `quasar_sim::Journal`
for replay and divergence reports.

A peer silent for `SessionConfig::timeout` is reported once as
`Disconnected`, and as `Reconnected` when it is heard again. No threads are
created: all I/O happens inside `advance` and `poll` (call `poll` while
paused to keep peers informed).

## Transports

- `UdpTransport`: non-blocking UDP; datagrams stay under `MAX_DATAGRAM`
  (1200 bytes).
- `MemoryNetwork`: in-process endpoints with seeded latency, jitter, loss
  and duplication. Tests use it to prove that peers agree over bad links.

Implement `Transport` for other carriers (relays, platform sockets).

## Client/server replication (quasar-replicate)

`quasar-replicate` is the authoritative client/server counterpart to the
peer-to-peer sessions above. It has two layers:

- **Endpoints.** `Server` and `Client` run a connection handshake
  (connect, accept or deny), per-connection timeouts and a small link layer:
  sequence numbers with ack bitfields, reliable ordered channels with
  fragmentation for messages over `FRAGMENT` bytes, unreliable channels, resend by
  measured round-trip time, optional compression and encryption hooks, and
  `LinkStats` per connection. Connection stages (for example loading, then
  playing) travel on a control channel. Call `update(now_ms)` each frame; it
  returns `Event`s. No threads are created.
- **ECS replication.** Mark entities with `Replicate` (and optionally
  `ReplicationPriority`); they are keyed by their `NetworkId`. Register
  component kinds with `Registry::register::<C>()` (postcard encoding), or
  supply your own `Codec` (`QuasarCodec` writes varint-packed changes).
  `ReplicationServer::update(world, interest)` computes, for each client, the
  spawns, component deltas and despawns that its `Interest` filter allows,
  within a byte budget filled in priority order; anything left over goes out
  next update. `ReplicationClient::apply` mirrors the changes into a client
  world. Late joiners receive a full snapshot of what is in their interest.

Transports: the quasar-net `MemoryNetwork` (seeded loss and latency),
`UdpTransport`, and `TcpServerTransport`/`TcpClientTransport` with
length-prefixed framing for games that want a stream socket. The tests in
`crates/quasar-replicate/tests` cover a lossy simulated network, determinism,
deny and timeout paths, UDP and TCP, late joins, interest changes and budget
priority, large messages over full and lossy lines, and damaged packets.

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
- A packet that can't be read counts as lost.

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

### Prediction and lag compensation

`Prediction<M>` runs a game's `PredictionModel` (state, input, `step`) on
the client: `predict(tick, input)` applies input at once and keeps it until
the server confirms it; `reconcile(tick, server_state)` either confirms the
prediction or rewinds to the server state and replays the unconfirmed
inputs, returning the state shown before so games can smooth the snap.
Clients send the newest few `unconfirmed()` inputs in every unreliable
packet; the server's `InputQueue` drops duplicates and late arrivals and
hands out one input per tick, repeating the last one when an input is lost.

`HitboxHistory<K>` keeps a few ticks of hitboxes on the server.
`raycast(view_time, ...)` checks a shot against the boxes at the fractional
tick the shooter was looking at (interpolated between recorded ticks and
clamped to the window), so a hit on screen is a hit on the server.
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
broadcasts unreliable snapshots and checks shots against `HitboxHistory`
at the shooter's view time. `cargo test -p nightwatch --no-default-features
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
