# Host-driven

A game that keeps its own loop and storage and uses parts of Quasar.

The game keeps its own loop (`run`) and its own storage: a 64-slot
`Gentities` array reused lowest-free-slot first (Black Ops'
`G_Spawn`), and a `ChunkTable` loaded around the player by the game's
old streaming code. Each loop iteration runs the legacy frame and then
one runtime frame (`App::frame`).

`quasar-world` streams the same chunks around a `StreamingSource` that
follows the player, and `streaming_matches` compares the two. That is a safe
way to move a game over: run both, compare, then drop the old code.

```sh
cargo run -p host-driven
```

All examples: [docs/examples.md](../../docs/examples.md).
