# Cooking assets

A game can ship its asset folder as it is. `quasar-cook` prepares the files first, so
that the finished game loads faster and needs less memory:

- **Textures** are packed in a way that graphics cards read directly, with their
  smaller copies made. They take a quarter of the graphics memory.
- **Models** are read without working anything out: vertices are joined and in a good
  order, and the [simpler versions for far away](rendering-3d.md#detailed-models-far-away)
  are made.
- **Shaders and materials** are checked, so that a mistake stops you and not a player.

Each file keeps its path. The game reads `figures/hero.glb` and looks into it to see
which kind it is, so nothing in the code or the scenes changes, and you work with the
raw files all the time.

These are times on one core of a small server:

| | Raw | Cooked |
|---|---|---|
| Load a rock with 220,000 triangles | 909 ms | 21 ms |
| Load a figure with 42,000 triangles and its clips | 88 ms | 4.5 ms |
| Load a texture, 2048 by 2048 | 377 ms | 0.4 ms |
| Graphics memory of that texture | 22.4 MB | 5.6 MB |

## Cook a project

```sh
cargo install --git https://github.com/HungLo2020/Quasar quasar-cook
quasar-cook --project my-game
```

The cooker needs Rust 1.98 or newer, unlike the game's normal asset-loading
libraries. It is a development tool; using cooked files in a game does not
require linking the cooker. See [Platforms and toolchains](getting-started.md#platforms-and-toolchains).
The files go from `assets` to `cooked`, which you keep out of git.
The second time only what changed is made again; the results of before are in
`.quasar/cook`, which you can delete at any time.

| Command | What it does |
|---|---|
| `quasar-cook` | make the output |
| `quasar-cook --validate` | only look for mistakes |
| `quasar-cook --check` | fail unless the output is up to date and undamaged, and change nothing |
| `quasar-cook --verify` | also find and repair output files that something else changed |
| `quasar-cook --rebuild` | make everything again, and repair the output |
| `quasar-cook --dry-run` | say what would be made, written and removed |
| `quasar-cook why figures/hero.glb` | say what is done with a file, and which rule says so |
| `quasar-cook clean` | delete the results of before |

To stay quick, cooking again only looks at which files of the output are there and how
long they are. `--check`, `--verify` and `--rebuild` read them all, so they also find
a file with other content of the same length.

If a file has a mistake, the output stays as it was and the exit code is 1.
`--lenient` ships such files as they are instead. `quasar-cook --help` lists the rest.

The finished game reads the output like any other asset folder:

```rust
use quasar::assets::AssetFiles;
use quasar::prelude::*;

# fn cooked(app: &mut App) -> Result<(), String> {
// A folder, or a bundle with the feature `bundle`.
let files = AssetFiles::open("game.qbundle").map_err(|e| e.to_string())?;
app.insert_resource(AssetRoot(files));
# Ok(())
# }
```

[Packs and mods](asset-management.md#resource-packs-and-mods) go on top of it as
before. Their files can be raw.

## In the editor

Turn on the feature `cook` of `quasar` for the project's editor. The **Cooking** panel
then has buttons to cook and to look for mistakes. It lists every asset with its size
before and after; click one to see how it was made. Mistakes also stand in the
Problems list of the code editor, with their line.

![The Cooking panel with the sizes of all assets](assets/cooking.jpg)

In a project with a `cook.toml`, **Build finished game** and `cargo editor build` cook
the assets too. **Write cook.toml** makes one to start from.

## Settings

`cook.toml` stands beside `Cargo.toml`. Everything in it can be left out:

```toml
assets = "assets"
output = "cooked"          # or "game.qbundle" for one file
scenes = ["scenes"]        # what else says how pictures are used
target = "desktop"         # or "any"
lz4 = true                 # for bundles

[[rule]]
files = ["**/*.blend", "notes/**"]
leave_out = true

[[rule]]
files = "sprites/*.png"
texture = { use = "color", packing = "bc7" }

[[rule]]
files = "sprites/font.png"
keep = true                # ship it as it is
```

In `files`, `*` is any part of a name, `?` one character and `**` any number of folders.
If several rules set the same thing for a file, the last one wins.

### Textures

Pictures that materials and models use are packed. The cooker finds out what each one
is for from the `.material.json` files, the models and the scenes. All others, such as
sprites, tiles and icons, stay as they are, because packed pixels aren't exact. To pack
one of those, say what it is with `use`. Sprites and other things in 2D read packed
pictures with the feature `pictures`.

| `texture` | Values | Usually |
|---|---|---|
| `use` | `color`, `bumps`, `numbers` | what the materials say |
| `packing` | `bc7`, `bc5`, `bc4`, `bc1`, `none` | `bc5` for bumps, `bc7` for the rest |
| `effort` | `fast`, `balanced`, `best` | `balanced` |
| `smaller_copies` | `true`, `false` | `true` |
| `largest_side` | halve larger pictures until they fit | no limit |

`bc7` looks like the original. `bc1` takes half of its space and shows steps in soft
gradients. `none` still makes the smaller copies.

- Only pictures whose sides are multiples of 4 can be packed. The cooker says which
  ones aren't, and stores them unpacked.
- If a material has its openness, roughness and metal in several pictures, the engine
  joins them when it loads. Put them into one, in red, green and blue, and name it three
  times: then it is packed as well.
- Graphics cards of phones and some small computers can't read these formats. Quasar
  notices and unpacks the pictures while loading, so they look the same and need the
  memory of raw ones. With `target = "any"` nothing is packed.

The files are KTX2, which other tools open too, under their old names.

### Models

| `model` | Meaning | Usually |
|---|---|---|
| `levels` | make simpler versions for far away | `true` |
| `most_levels`, `least_triangles`, `most_error` | how many, from which size, and how far off | 6, 256, 0.1 |
| `position_error` | how far a corner may move to save space | 0 |
| `clips_only` | keep only the clips, for files whose shapes nobody needs | `false` |
| `packing`, `effort` | for the model's own pictures, as above | |

A `.glb` or `.gltf` becomes one file with its pictures and buffers in it. One that has
clips and no mesh keeps its clips. With `--notes`, the cooker also lists what a model has and
[Quasar doesn't read](render-3d-library.md#extensions-of-gltf). There is no
setting for size and direction: the model has to be the same raw and cooked, so
set those in the program that exports it. A cooked file only works with the version
of Quasar that made it, or one that still reads its format. Otherwise the game says so
when it loads; cook again after an update.

### Shaders

`.wgsl` files, [material graphs](material-graphs.md) and materials are checked as the
game would do it, with the line or the block of a mistake. Graphs are stored as the WGSL
they stand for, unless `shader = { compile_graphs = false }`. The driver still compiles
shaders on the player's computer, because only it knows the graphics card.

## Your own kinds of files

A `Processor` turns a file of one kind into what the game loads:

```rust
use quasar_cook::{Cooker, Job, Processor};
use quasar_assets::AssetPath;

/// Dialogue without the comments of its writers.
struct Dialogue;

#[derive(Default, serde::Serialize, serde::Deserialize)]
#[serde(default, deny_unknown_fields)]
struct DialogueSettings {
    comments: bool,
}

impl Processor for Dialogue {
    type Settings = DialogueSettings;
    const NAME: &'static str = "dialogue";
    const VERSION: u32 = 1;

    fn takes(&self, path: &AssetPath) -> bool {
        path.as_str().ends_with(".dialogue")
    }

    fn process(&self, job: &mut Job<'_>, settings: &DialogueSettings) -> Result<(), String> {
        let text = job.text()?;
        let keep = |line: &&str| settings.comments || !line.starts_with('#');
        let lines: Vec<_> = text.lines().filter(keep).collect();
        job.put(lines.join("\n"));
        Ok(())
    }
}

fn main() -> std::process::ExitCode {
    let cooker = Cooker::new().with(Dialogue);
    quasar_cook::cli(&cooker, std::env::args().skip(1))
}
```

This program is the game's own `quasar-cook`, with the same commands. Its settings go
into rules as `dialogue = { comments = true }`.

- Files that `job.files()` reads are remembered. When one of them changes, this one is
  made again.
- `job.put_at` makes another file. `job.note` tells the author something, and `Err`
  stops the cooker.
- Raise `VERSION` when the same file becomes something else than before.
- A processor for files that Quasar has one for too comes first, if it was added with
  `with`.

For the editor to use it, give it the same cooker:

<!-- sample: skip, the game is made up -->
```rust
fn main() -> std::process::ExitCode {
    let mut context = quasar::editor::game_context(my_game::Game).unwrap();
    context.cooker = Some(std::sync::Arc::new(Cooker::new().with(Dialogue)));
    context.main()
}
```

From code, `Cooker::cook` returns a `CookReport` with every file, its sizes, notes and
mistakes. `CookOptions` has the options of the command line, a callback for progress
and a flag to stop.

## In continuous integration

```sh
quasar-cook --validate     # for each change: no broken shaders, models or materials
quasar-cook                # for a release
```

The output is the same on every computer, whatever was made before. Keep `.quasar/cook`
between runs to save time. A damaged or old cache is noticed and made again, and an
interrupted run leaves an output that the next one completes.
`cooked.json` in the output lists each file with its size, its checksum and the
processor that made it.
