# quasar-replicate

Client/server networking for [Quasar](../../README.md): connections with reliable
and unreliable messages, interpolation, client-side prediction and lag
compensation. It works without the rest of the engine, and is what the
multiplayer components are built on.

```rust
use quasar_replicate::{Channel, EndpointConfig, Event, Server, UdpTransport};

let mut server = Server::new(UdpTransport::bind("0.0.0.0:7600")?, EndpointConfig::default());

// Each tick, with a clock in milliseconds:
server.update(0)?;
for event in server.take_events() {
    if let Event::Connected(player) = event {
        server.send(player, Channel::Reliable, b"welcome");
    }
}
```

```toml
quasar-replicate = { git = "https://github.com/HungLo2020/Quasar" }
```

- `Server`, `Client`: connections over UDP, TCP or a simulated network
- `Moves`, `Following`, `HostClock`, `Known`: compact positions and smooth playback
- `Prediction`, `SmoothPrediction`, `InputLine`: move the local player without delay
- `HitboxHistory`: test shots against what the shooter saw
- `ListenLink`: server and client in one process

The feature `streams` (off by default) adds the TCP transport and
`StreamConnection`, for speaking your own or an existing TCP protocol, also on a
separate thread. `tls` encrypts such streams, and `websocket` adds a server for browsers and
other WebSocket clients. Building `tls` needs the same as
[`quasar-tls`](../quasar-tls/README.md).

In the `quasar` crate, the features with these names are this library, and
`multiplayer` adds the components.

Guide: [Networking](../../docs/networking.md)
