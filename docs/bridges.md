# Transitional bridges (`quasar-bridge`)

MattMC and Black Ops move onto the engine layer one subsystem at a time.
While they do, two bridges keep the old code working with the new tools.
Both are removed once the migrations finish.

## Host-driven stepping

A game keeps its own loop and calls `App::frame(elapsed)` once per
iteration; the runtime runs `Input`, any due ticks, `Frame`, `Extract` and
`Render` and returns. Old code runs before or after the call, reading and
writing its storage directly. Migrated systems run inside the runtime.

## Legacy stores

Put the old storage in a resource, implement `LegacyStore` (a name, keys
in the game's order, records as JSON, optional field edits through
`set_by_path`, optional resident streaming cells) and call
`app.add_legacy_store::<R>()`. The remote-control API then answers:

| Query | Arguments | Answer |
| --- | --- | --- |
| `legacy.stores` | | names and record counts |
| `legacy.keys` | `store`, `offset`, `limit` | keys in game order and total |
| `legacy.get` | `store`, `key` | the record |
| `legacy.set` | `store`, `key`, `path`, `value` | the edited record |
| `legacy.cells` | `store` | resident cells |
| `legacy.audit` | `store`, `level` | `matches`, `missing`, `extra` against `quasar-world` streaming |

`legacy.audit` is verify mode for streaming: run `quasar-world` alongside
the old chunk loader with a `StreamingSource` mirroring the player, and the
audit lists any cell one side has and the other lacks.

## Example

`examples/host-driven` is a legacy-style game with a 64-slot gentity array
(lowest free slot reuse, slot-order frames) and a chunk table. Its loop runs
the legacy frame then one runtime frame; streaming runs in verify mode and
both stores are exposed to tools.

```sh
cargo run -p host-driven -- --frames 20 --remote 127.0.0.1:7798 --wait 30 &
cargo run -p quasar-tools --example remote -- 127.0.0.1:7798 \
  '{"cmd":"query","name":"legacy.get","args":{"store":"gentities","key":0}}'
```
