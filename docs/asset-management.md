# Assets

A game's pictures, models, sounds, scenes and other files are its assets. While you work
on the game they are a folder. A released game can read the same files from a zip file,
with resource packs and mods on top. Nothing else in the game changes. The code is in the
`quasar-assets` crate, and most of it works without components.

Asset loading and asset cooking are separate operations. This page covers
how a running game finds, reads, replaces and caches files. For preparing
models, textures and shaders before shipping, see [Cooking assets](cooking.md).

| Need | Read |
| --- | --- |
| An ordinary asset folder or one packed file | [Where the files are](#where-the-files-are), [Shipping one packed file](#shipping-one-packed-file) |
| Override assets with a resource pack | [Resource packs and mods](#resource-packs-and-mods) |
| Load custom data or keep assets cached | [Reading your own files](#reading-your-own-files), [Loaders and handles](#loaders-and-handles) |
| Handle very large asset sets | [Bundles](#bundles), [Streaming](#streaming) |

## Where the files are

The `AssetRoot` resource says where all parts of Quasar read files. Without it, that is
the folder `assets` in the working directory:

```rust
app.insert_resource(AssetRoot::folder("my-game/assets"));
```

Paths in scenes and components are relative to this folder and use `/` on every system,
such as `textures/moss.png`. They can't leave the folder with `..` or a link.

Materials, tile maps, sprite sheets and other text files are checked about once a
second and read again when a change is detected. For disk files the stamp uses
modification time and length (or an editor draft's version), not a content hash.
Replacing a file while retaining both metadata fields can go undetected; reset
the source or clear the affected cache when that matters. Pictures are read once,
until the source changes or the game restarts.

## Shipping one packed file

`ZipSource` (feature `zip`) reads a zip file without unpacking it:

```rust
use quasar::assets::{AssetFiles, ZipSource};
use std::sync::Arc;

let packed = ZipSource::open("game.zip")?;
app.insert_resource(AssetRoot(AssetFiles::new(Arc::new(packed))));
```

It leaves out links, encrypted files and files with unsafe names, and lists them in
`skipped()`. [Bundles](#bundles) are an alternative for very large files.
`AssetFiles::open("game.zip")` takes a folder, a zip file or a bundle, whichever is there.

To make the files load faster too, [cook them](cooking.md) first.

## Resource packs and mods

A `LayeredSource` is a stack of sources. Each file comes from the highest layer that has
it, so a pack can replace a single texture or sound:

```rust
use quasar::assets::{AssetFiles, FileSource, Layer, LayeredSource, ZipSource};
use std::sync::Arc;

let mut stack = LayeredSource::new("game");
stack.push("base", Arc::new(FileSource::new("assets")?));
stack.push_layer(
    Layer::new("winter", Arc::new(ZipSource::open("packs/winter.zip")?))
        .hide("textures/leaves_*")?,
);
app.insert_resource(AssetRoot(AssetFiles::new(Arc::new(stack))));
```

`hide` removes files of the layers below, as if they weren't there. In the pattern, `*` is
any part of a name, `?` one character and `**` any number of folders.
`stack.provider(&path)` says which layer a file comes from.

To turn packs on or off while the game runs, build a new stack and set it. Everything made
from the old files is made again:

<!-- sample: use quasar::assets::LayeredSource; use std::sync::Arc; -->
```rust
fn use_packs(root: &AssetRoot, stack: LayeredSource) {
    root.set(Arc::new(stack));
}
```

`root.add_folder("packs/mine", source)` puts files from elsewhere on the disk into a
folder of the game. Packs that add blocks, items or creatures are described in
[content in files](content.md).

## Reading your own files

`AssetRoot` has `read`, `read_text`, `exists` and `list`. For files you use all the time,
keep the result in an `AssetCache`. You can call `get` every frame: it reads the file the
first time and after a change, and `is_new` is true when it did.

```rust
use quasar::assets::AssetCache;

struct Quest {
    lines: Vec<String>,
}

#[derive(Resource, Default)]
struct Quests(AssetCache<Quest>);

fn show_quest(root: Res<AssetRoot>, mut quests: ResMut<Quests>) {
    let quest = quests.0.get(&root, "quests/intro.txt", |files, path| {
        let text = files.read_text(path).map_err(|error| error.to_string())?;
        Ok(Quest { lines: text.lines().map(str::to_string).collect() })
    });
    match quest.content {
        Ok(intro) if quest.is_new => println!("{}", intro.lines.join("\n")),
        Err(error) if quest.is_new => eprintln!("intro: {error}"),
        _ => {}
    }
}
```

If the closure reads other files through `files`, the cache checks their stamps too.
The normal check happens at most once a second, rather than on every frame.
For many large files, `AssetCache::lasting()` stops checking successful loads until
the asset source or draft generation changes. This cache is owned by the caller;
use `retain` or `clear` when paths are no longer needed. It has no automatic size budget.

Files that take long to load can be read on another thread while
[a scene loads](scenes.md). Register a function for their endings in the `Preloads`
resource, and keep what it makes in a `ReadAhead`, from which your cache then takes it.

## Loaders and handles

`AssetServer` is a separate, more complete asset system for programs that manage their own
loading. It has typed loaders, reference-counted handles, dependencies and a memory
budget. Components don't use it.

```rust
use quasar_assets::{Asset, AssetError, AssetLoader, AssetServer, CacheBudget, LoadContext};

struct Dialogue(Vec<String>);
impl Asset for Dialogue {}

struct DialogueLoader;
impl AssetLoader for DialogueLoader {
    type Asset = Dialogue;
    fn load(&self, context: &LoadContext<'_>) -> Result<Dialogue, AssetError> {
        let text = String::from_utf8_lossy(context.bytes());
        Ok(Dialogue(text.lines().map(str::to_string).collect()))
    }
}

fn load_dialogue() -> Result<(), AssetError> {
    let mut server = AssetServer::new();
    server.register(DialogueLoader);
    server.mount_file("", "assets")?;
    server.set_budget(CacheBudget::new(64 << 20, 1000)); // 64 MiB, 1000 assets
    let intro = server.load::<DialogueLoader>("dialogue/intro.txt")?;
    println!("{}", intro.0[0]);
    Ok(())
}
```

- `mount` puts a source at a path prefix. The longest matching prefix wins. Cached assets
  whose source resolution changes are dropped, including assets hidden by a more
  specific mount. The next `load` uses the new source or reports a missing file.
- A `Handle` keeps its value alive, also after the cache has dropped it. The cache drops
  the assets that weren't used for longest, and never one with a live handle, so it can
  exceed the budget. There is no limit until you set one.
- A loader reads files next to its own with `read_relative`. They become dependencies of
  the asset, and `invalidate(path, true)` then also drops everything that depends on a
  file. That includes files a loader looked for and didn't find, so an optional file
  counts as soon as it is there.
- `LoadContext::copies` and `AssetServer::read_all` return the visible layers' copies
  of a file, lowest first, for data that packs add to instead of replacing, such
  as translations. A hidden copy is left out. An empty successful result means
  there were no visible copies; a failed read returns an error for the entire
  operation, not a partial list. The limited form bounds each copy, not their total.
  Do not treat a read error as equivalent to an empty stack.
- `LoadContext::each_copy` and `AssetServer::read_each` go on when a copy can't be read.
  They return the same copies in the same order, each with its layer, its source and
  either its bytes or the error, so one broken pack doesn't take the translations of the
  others with it. Report the errors, since nothing else does. A loader for such files
  returns true from `reads_copies`. Otherwise the server reads the highest copy first, and
  the load fails if that one is broken.
- `register_named` and `load_named` keep several configurations of one loader apart.
- To change a loader's settings, register it again. What it had loaded is dropped from the
  cache, with everything that depends on it, and the next `load` uses the new settings.
  Register a loader once otherwise, not before every load.
- `remount(prefix, source)` swaps a stack of packs. It drops only the cached assets that
  now come from other files, and returns their paths so that you can load them again.
  Change a clone of the old stack (`server.layers(prefix)`): sources count as unchanged if
  they are the same `Arc`.
- `BytesLoader` loads raw bytes and `GltfLoader` (feature `gltf`) loads
  [3D models](render-3d-library.md).

### Loading on another thread

With the `async` feature of `quasar-assets`, `AsyncAssetServer` moves a server to a worker
thread:

<!-- sample: skip, needs the async feature of quasar-assets -->
```rust
use quasar_assets::{AsyncAssetServer, AsyncConfig};

let assets = AsyncAssetServer::new(server, AsyncConfig::default())?;
let mut request = assets.load::<DialogueLoader>("dialogue/intro.txt")?;

// Each frame, until it is there:
if let Some(result) = request.try_take() {
    let dialogue = result?.handle;
}
```

Loads run one after another. The queue holds 64 requests, and `load` fails with
`QueueFull` when there is no room, so try again in a later frame. Dropping a request
cancels it if it hasn't started. `assets.run(|server| ...)` runs any other work on the
server's thread, for example a `remount`.

To see whether an asset you got has been dropped since, ask `loaded.is_stale(assets.revision())`.
What a request changed is in `revision()` as soon as the request has its answer.

### Reloading changed files

The `hot-reload` feature adds `AssetWatcher`, which reports files and folders that changed.
Hand them to the server, and load what you use again:

<!-- sample: skip, needs the hot-reload feature of quasar-assets -->
```rust
let watcher = AssetWatcher::new("assets", "")?;

// Each frame:
let batch = watcher.poll();
let dropped = if batch.rescan {
    assets.invalidate_under([""])? // the watcher's prefix: any file may have changed
} else {
    assets.invalidate_under(&batch.paths)?
};
```

`invalidate_under` drops the cached assets that were made from these files, or from any
file in these folders, with everything that depends on them. On an
`AsyncAssetServer` it queues a task; poll the task with `try_take` to obtain the
invalidation report. The report lists affected paths. If the request queue is
full, retain the affected paths (or the rescan request) and retry them next frame;
the watcher batch has already been consumed. Loading an asset that wasn't
dropped returns the same value at once, so you can also simply load everything
you use again. Handles from before keep the old value, so replace them.

- If a folder is renamed, deleted or moved in, often only the folder is reported. So don't
  look only for the names of your files in `paths`.
- `rescan` means that changes were missed, because there were too many at once or the system
  reported an error. Never ignore it: drop everything under the watcher's prefix, list
  folders again if you keep such lists, and try again what failed to load.
- On Linux the watcher then also watches all folders again. If that fails, `errors` says so
  once, and the watcher tries again every second while you poll it.
- If the watched folder itself was moved or deleted, `rescan` is set too. On Linux the
  watcher goes on when the folder is back, and sets `rescan` again. On other systems make a
  new watcher.
- On Windows the system library doesn't report when it had too many changes at once. After
  replacing very many files there, call `invalidate_under` yourself.

If you know the loader of a file, `assets.reload::<DialogueLoader>(path, true)` drops and
loads it in one request.
`watchers_for_server` watches every folder that a server has mounted, including those of
packs.

## Bundles

A bundle (feature `bundle` of `quasar-assets`) packs many files into one. Unlike a zip
file, it can read a part of a large file without the rest, and it checks what it reads
against checksums. The command-line tool makes and inspects them:

```sh
cargo run -p quasar-assets --features bundle-lz4 --bin quasar-bundle -- pack assets game.qbundle --lz4
cargo run -p quasar-assets --features bundle-lz4 --bin quasar-bundle -- list game.qbundle
```

`verify` checks a bundle and `extract` unpacks it. `manifest` writes a list of the bundles
in a folder with their sizes and checksums, and `check-manifest` compares a folder with
it, for a launcher or an update check.

In the game, `BundleSource::new(Bundle::open("game.qbundle")?)` is a source like
`ZipSource`. [`quasar-cook`](cooking.md) makes bundles of prepared files.
`Bundle::read_range` reads part of a file.

## Streaming

`stream::Streamer` keeps the most important files in memory within a budget, for worlds
that are larger than memory. Each frame, tell it what is wanted and how much:

```rust
use quasar_assets::{AssetPath, FileSource, AssetSource, stream::{StreamBudget, Streamer}};

let source = FileSource::new("assets")?;
let mut streamer = Streamer::new(StreamBudget::default());

// Each frame:
let region = AssetPath::parse("world/region_3_4.bin")?;
streamer.request(region.clone(), 1.0);
let report = streamer.update(|path| source.read(path));
if let Some(bytes) = streamer.get(&region) {
    println!("{} bytes, {} loaded now", bytes.len(), report.loaded.len());
}
```

By default it keeps 256 MiB and reads up to 8 MiB and 16 files per update. When memory is
full, higher priorities replace lower ones. `pin` keeps a file in memory, and `release`
says that it is no longer wanted. `set_size` tells it a file's size beforehand, so that it
can plan reads. A file that can't be read is tried again after all others.
`release_stale(60)` releases files that nobody asked for in the last 60 updates. `update` reads on the thread that calls it.
