# quasar-assets

Reads a game's files from a folder, a zip file or a bundle, with resource packs and mods
on top.

```rust
use quasar_assets::{AssetFiles, FileSource, LayeredSource, MemorySource};
use std::sync::Arc;

let mut pack = MemorySource::new("pack");
pack.insert("greeting.txt", "Ahoy!")?;

let mut stack = LayeredSource::new("game");
stack.push("base", Arc::new(FileSource::new("assets")?));
stack.push("pack", Arc::new(pack));

let files = AssetFiles::new(Arc::new(stack));
assert_eq!(files.read_text("greeting.txt")?, "Ahoy!");
```

```toml
quasar-assets = { git = "https://github.com/HungLo2020/Quasar" }
```

`AssetCache` keeps what you make of files and notices changes. `AssetServer` adds typed
loaders, handles, dependencies and a memory budget. No features are on by default:

| Feature | |
|---|---|
| `zip` | Zip files as a source |
| `bundle`, `bundle-lz4` | Packed files with checksums, and the `quasar-bundle` tool |
| `async` | Loading on another thread |
| `hot-reload` | Notices changed files. Includes `async`. |
| `model`, `gltf` | 3D model data and a glTF loader |
| `levels` | Simpler versions of models for far away |
| `packed-models` | Models as files that load faster than glTF. Part of `gltf`. |
| `voxel` | Loaders for block catalogs and chunks |
| `storage` | Finds the files of an installed game |
| `serde`, `diagnostics` | Serializable paths, logging |

Guides: [Assets](../../docs/asset-management.md), [Cooking assets](../../docs/cooking.md),
[3D models](../../docs/render-3d-library.md)
