# quasar-replicate

Client/server networking, for games with and without the ECS. The components for
playing together (`quasar_systems::multiplayer`) are built from it.

A server and its clients over UDP, TCP or a simulated network; moving things and
inputs in few bytes; smooth following, prediction of one's own player and lag
compensation; and, with the feature `streams`, connections that speak a game's
own byte protocol. The crate's documentation (`src/lib.rs`) lists the parts.

## Using it

```toml
[dependencies]
quasar-replicate = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `replicate` feature (`quasar::replicate`),
and `streams` for the byte streams and TCP.

Guide: [Networking](../../docs/networking.md). All crates: [docs/crates.md](../../docs/crates.md).
