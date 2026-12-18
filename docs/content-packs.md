# Content registries, data packs and resource packs

Large games define blocks, items and entity types as data and let packs
change them. Quasar builds this from `quasar-config` content tables
(validated records with cross-table references, reload-safe registries).

## Data packs (`quasar_config::packs`)

A pack is a directory or an in-memory file set:

```text
pack.toml                     name = "...", description = "..."
data/<table>.toml|json        records, as in a content table file;
                              `remove = ["id", ...]` deletes lower records
tags/<table>/<tag>.toml|json  values = ["id", "#other_tag"], replace = false
```

`PackStack` lists packs from lowest to highest priority (the game's base
content first). `load(&registry)` merges each table: a record a higher pack
also defines is replaced whole, in place; new records are appended in pack
order; removed records disappear. The merged tables are loaded through
`ContentRegistry::load_all`, so record validation and references apply to
the result, and a broken pack changes nothing (every problem is reported
at once).

The result (`PackLoad`) carries:

- `ids`: numeric IDs per table, in merged order. Base content keeps its
  numbers when packs only add or override.
- `tags`: resolved tags; nested `#tag` entries are expanded with cycle
  detection, and unknown records are errors. A higher pack's tag file
  appends unless it sets `replace = true`.
- `origin`: which pack each record came from.

Reloading is loading again; directory packs are re-read each time.

## Resource packs (`quasar_assets::LayeredSource`)

`LayeredSource` stacks asset sources under one mount; each file comes from
the highest layer that has it, so a resource pack overrides single
textures or sounds. `provider(path)` tells which layer serves a file.

## Voxel fixture

`examples/voxel-blocks/content/base` is the game's base pack (block
definitions plus the `hotbar` and `sculpted` tags), embedded in the binary.
`Content::with_packs` and `voxel-blocks --pack DIR` layer data packs on top.
The registry-built content is identical to the former hand-written block
list, so every earlier gate is unchanged. `cargo test -p voxel-blocks --test
packs` loads `tests/packs/brighter`, which makes glass glow and adds a
marble block to the hotbar, and checks that bad packs are rejected.
