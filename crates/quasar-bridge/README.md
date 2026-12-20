# quasar-bridge

Transitional bridges: let a game move onto the engine layer one
subsystem at a time.

A game that migrates keeps its old storage (MattMC's chunk table and
`Ent` records, Black Ops' `gentity` array) for a while. Put that storage
in a resource, implement `LegacyStore` for it and register it with
`BridgeExt::add_legacy_store`; engine tools then see it through the
remote-control API:

* `legacy.stores`: every store with its record count;
* `legacy.keys` `{"store", "offset"?, "limit"?}`: record keys in the
  game's own order (slot order for entity pools);
* `legacy.get` `{"store", "key"}`: one record as JSON;
* `legacy.set` `{"store", "key", "path", "value"}`: change a field;
* `legacy.cells` `{"store"}`: the streaming cells a store has resident;
* `legacy.audit` `{"store", "level"}`: compares those cells with what
  `quasar-world` streaming has resident in a level (verify mode while
  streaming migrates).

Host-driven games keep their own loop and call `App::frame` once per
iteration (see `examples/host-driven`). This crate is removed when the
migrations finish.

## Using it

```toml
[dependencies]
quasar-bridge = { git = "https://github.com/HungLo2020/Quasar" }
```

Add `tag = "vX.Y.Z"` to pin a release. Through the `quasar` umbrella crate it is the `bridge` feature (`quasar::bridge`).

Guide: [Bridges](../../docs/bridges.md). All crates: [docs/crates.md](../../docs/crates.md).
