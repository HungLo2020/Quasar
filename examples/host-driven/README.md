# Host-driven

A legacy-style game migrating onto Quasar one subsystem at a time.

The game keeps its own loop (`run`) and its own storage: a 64-slot
`Gentities` array reused lowest-free-slot first (Black Ops'
`G_Spawn`), and a `ChunkTable` loaded around the player by the game's
old streaming code. Each loop iteration runs the legacy frame and then
one runtime frame (`App::frame`).

What has migrated: `quasar-world` streaming runs alongside in verify
mode (a `StreamingSource` mirrors the player), and the remote-control
API exposes both legacy stores (`legacy.*` queries) so the inspector,
scripts and agents can read and edit them; `legacy.audit` checks the
engine's streaming against the chunk table.

```sh
cargo run -p host-driven
```

Guide: [Bridges](../../docs/bridges.md). All examples: [docs/examples.md](../../docs/examples.md).
