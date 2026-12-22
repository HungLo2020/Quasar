# Content registries, data packs and resource packs

Large games define blocks, items and entity types as data and let packs
change them. For blocks and creatures of a game made of components, begin with
[Blocks and creatures in files](content.md). This page is about what is below that:
`quasar-config` and `quasar-assets` alone. It is built from `quasar-config` content tables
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

```rust
let mut stack = LayeredSource::new("game");
stack.push("base", Arc::new(FileSource::new("assets")?));
stack.push_layer(
    Layer::new("winter", Arc::new(ZipSource::open("packs/winter.zip")?))
        .hide("textures/block/leaves_*")?,
);
server.mount("", Arc::new(stack))?;
```

- **Hiding.** `Layer::hide(pattern)` hides matching files of the layers below,
  as if they were not there; the layer's own files stay. `*` stands for any
  part of a name, `?` for one character and `**` for any number of folders.
  `hide_if` takes a function instead.
- **Merging.** Some files should add up across packs instead of replacing each
  other: language tables, sound lists. `AssetServer::read_all(path)` returns
  every layer's copy, lowest first. A loader gets them with
  `LoadContext::copies` (its own file) and `copies_relative` (one next to it).
- **Finding files.** `AssetServer::list(folder, recursive)` names every file
  that can be read under a folder, across all mounts and layers, for example
  for a texture atlas. `FileSource`, `MemorySource`, `BundleSource` and
  `ZipSource` can list. A game's own `AssetSource` can by implementing
  `list`; until then listing it is an `Unsupported` error.
- **Zip files.** `ZipSource` (feature `zip`) reads a pack without unpacking it.
  Files with unsafe names, links and encrypted files are left out and named in
  `skipped()`. Unpacked size is limited, whatever the archive claims.
- **Watching.** With `hot-reload`, `watchers_for_server` watches the folders of
  all layers.

### Changing packs while the game runs

`AssetServer::remount(prefix, source)` swaps the whole stack in one call and
drops only those cached assets that now come from another source. Its report
names them, so the game loads just these again:

```rust
let mut stack = server.layers("").expect("a stack").clone(); // shares the sources
stack.remove("winter");
for path in server.remount("", Arc::new(stack))?.paths {
    // load `path` again and give the renderer the new texture
}
```

Use `layers_mut` to put packs in another order. A file counts as unchanged
while it comes from the same `Arc`, so clone the stack or keep the sources, and
open a pack again to reload it from disk. An asset also counts as changed if a
file it was made from did, if an optional file its loader looked for has
appeared, or if any copy it merged changed. The report knows only cached
assets: list a folder again to find files that a new pack adds.

With `AsyncAssetServer`, do the same on the worker:
`assets.run(move |server| server.remount("", Arc::new(stack)))`.

## Voxel fixture

`examples/voxel-blocks/assets/content/base` is the game's base pack: blocks, their
pictures, creatures, and tags such as `hotbar`.
`Content::with_packs` and `voxel-blocks --pack DIR` layer data packs on top.
`cargo test -p voxel-blocks --test packs` loads two packs: `brighter` makes glass glow
and adds a marble block to the hotbar, and `foxes` adds a creature with files alone. It also
checks that bad packs are rejected.
