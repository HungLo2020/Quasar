# quasar-replicate

Client/server networking, for games with and without the ECS. The components for
playing together (`quasar_systems::multiplayer`) are built from it.

* Endpoints (`Server`, `Client`) over any `quasar_net::Transport`:
  UDP, TCP (`TcpServerTransport`, `TcpClientTransport`, feature `streams`) or the
  in-memory network with simulated latency, jitter, loss and duplication
  (`quasar_net::MemoryNetwork`). A handshake checks the protocol version;
  connections move through `Stage`s (login, configuration, play) in
  order with their messages; channels are reliable-ordered (sent in
  parts, no faster than the line takes them, and resent) or unreliable. Compression and encryption hooks
  wrap packet bodies; `LinkStats` reports round trip, resends and
  bandwidth.

* Things that move (`Moves`, `HostClock`, `Following`, `Known`): the host tells
  each player where the things near them moved to, in few bytes, and there
  they follow smoothly, however late or lost the news are.

* One's own player: moves at once, and is put right if the host saw it
  otherwise, exactly by running its inputs again (`Prediction`) or in small
  steps (`SmoothPrediction`). The host takes one input a tick out of an
  `InputLine`.

* Lag compensation (`HitboxHistory`): hit checks against hitboxes as
  they were at the shooter's view time.

* Listen mode (`ListenLink`): server and local client in one process
  over an in-memory link, with the same code as a dedicated server.

* Byte-stream connections (`stream`, feature `streams`): the plumbing under a game's own
  wire protocol (game-defined framing, stages, stream ciphers and packet
  transforms, with no engine handshake or keepalive), for speaking an
  existing protocol byte for byte. Sends are numbered with write
  completion, buffered sends wait behind a flush barrier, decode errors come back typed without closing, raw bytes can
  be read before framing, and `packet_link_pair` joins in-process ends
  without bytes, with simulated latency settable on a live link and per-packet delays the game picks.

With `streams`, `StreamDriver` runs a byte-stream connection or a packet link on a thread of its own, which
sleeps until there is something to read or send. `StreamConnection::wait` and
its `waker` do the sleeping for a game's own loop. Nothing else creates
threads: call `update(now_ms)` each tick.

## Using it

```toml
[dependencies]
quasar-replicate = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `replicate` feature (`quasar::replicate`),
and `streams` for the byte streams and TCP.

Guide: [Networking](../../docs/networking.md). All crates: [docs/crates.md](../../docs/crates.md).
