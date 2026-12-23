# Replacing engine parts

Several parts of the engine can be replaced with your own while the rest stays
in place: how light spreads through blocks, the format of save files, the
messages sent over the network and more. This is mostly useful when you port an
existing game whose worlds, saves or rules must not change. The `check` feature
compares two versions of a game tick by tick, so you can test that they behave
the same.

## What you can replace

| Part | How |
|---|---|
| Block world generation | `VoxelTerrains::add` with a [`VoxelSource`](block-worlds.md) |
| Block light | `VoxelSetup::with_light` with a `VoxelLight` |
| Block meshes | `VoxelSetup::with_mesher` with a `VoxelMesher` |
| Distant ground in block worlds | `VoxelSetup::with_far` |
| Save files | `SavesPlugin::with_format` with a [`SaveFormat`](#a-save-format) |
| Network messages | `MultiplayerPlugin::format` with a [`NetFormat`](#a-network-format) |
| Tick length and timing | `App::set_clock` or a [`FramePlanner`](runtime.md#the-clock) |
| The order in which entities act | [Behaviours](behaviours.md#order) |
| Rendering | A [custom pass or shader pack](render-graph.md) |

### Block light

`VoxelTerrains::always` changes the setup of every block world in the game. This
example makes light lose two levels per block instead of one:

```rust
use quasar::voxel_world::light::LightKind;
use quasar::voxel_world::live::{Fall, VoxelLight};

struct ShortLight;

impl VoxelLight for ShortLight {
    /// Levels lost on the way into a block. `None` stops the light.
    fn cost(&self, block: u16, _light: LightKind, _fall: Fall) -> Option<u8> {
        if block == 0 { Some(2) } else { None }
    }

    /// The light a block gives off, for channel 0 (red), 1 (green) or 2 (blue).
    fn emission(&self, block: u16, _channel: usize) -> u8 {
        if block == 7 { 14 } else { 0 }
    }
}

app.world_mut()
    .resource_mut::<VoxelTerrains>()
    .always(|_, setup| Ok(setup.with_light(ShortLight)));
```

The rules are read once per block type when the world is created, so they don't
slow down the light updates. A third method, `blocks_face`, stops light at
single sides of a block, such as the bottom of a slab.

### A save format

A `SaveFormat` decides the name and contents of each file in a save. Every
method has a default, so implement only what differs. This one keeps the file
names and stores the text as UTF-16:

```rust
use quasar::systems::saves::{SaveFormat, SavePart};

struct Utf16;

impl SaveFormat for Utf16 {
    fn write(&self, _part: &SavePart, text: String) -> Result<Vec<u8>, String> {
        Ok(text.encode_utf16().flat_map(u16::to_le_bytes).collect())
    }

    fn read(&self, _part: &SavePart, bytes: Vec<u8>) -> Result<String, String> {
        let units: Vec<u16> =
            bytes.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
        String::from_utf16(&units).map_err(|e| e.to_string())
    }
}

app.add_plugins(SavesPlugin::new("saves").with_format(Utf16));
```

| Methods | Handle |
|---|---|
| `write`, `read` | The text of a file: JSON, with one entity per line for entities |
| `write_blocks`, `read_blocks` | Changed blocks, as `VoxelChanges` |
| `file`, `part` | File names, in both directions |

`save.json`, the screenshot and the handling of [older
copies](whole-games.md#files-on-disk) stay the same, because they are what
protects a save from being half written.

### A network format

A `NetFormat` converts the four kinds of multiplayer message to bytes and back:
events from the host, events from players, movement, and input. Quasar still
handles connections and resends lost messages. This changes only what is inside
the packets, so programs that don't use Quasar still can't join. To implement
another protocol, use the [networking crates](networking.md) directly.

```rust
use quasar::systems::multiplayer::wire::{Checked, NetFormat};

#[derive(Debug)]
struct OurMessages;

impl NetFormat for OurMessages {
    // Override write_from_host and read_from_host, for example.
}

app.add_plugins(MultiplayerPlugin {
    version: 2, // raise it so that older versions of the game can't join
    format: std::sync::Arc::new(Checked(OurMessages)),
    ..Default::default()
});
```

`Checked` reads back everything it writes and fails if something was lost. Use
it in tests and while you develop a format. There is one for save formats too,
in `quasar::systems::saves`.

## Comparing two versions

The `check` feature compares two versions of a game after every tick. It looks
at every registered component of every entity and at every block and light
level, and reports the first difference:

```text
tick 5: Transform.translation[0] of ball is 10.5, should be 10.0
```

### Both versions in one test

<!-- sample: fn old_game() -> App { App::new() } fn new_game() -> App { App::new() } -->
```rust
use quasar::test::check::{Compared, SideBySide};

let mut both = SideBySide::new(old_game(), new_game(), Compared::new());
if let Err(difference) = both.run(2000) {
    panic!("{difference}");
}
```

`run_with` also lets you feed the same input to both.

### Against a recording

If you can't run both versions in one program, record the old one and compare
the new one with the file:

<!-- sample: let recording = true; -->
```rust
use quasar::test::check::{CheckPlugin, Compared};

if recording {
    app.add_plugins(CheckPlugin::record("run.jsonl", Compared::new()));
} else {
    app.add_plugins(CheckPlugin::against("run.jsonl", Compared::new()));
}
```

The first difference is printed, and `Check::result()` returns it for a test. A
recording is a text file with the changes of each tick on one line.

### What is compared

Both versions need the same random seed and must not depend on real time. Adjust
the comparison with `Compared`:

| Method | Effect |
|---|---|
| `only`, `without` | Compares only these components, or leaves some out |
| `resource` | Also compares a resource |
| `without_blocks`, `without_light` | Leaves out block worlds, or just their light |
| `named` | Gives entities the same name in both versions, if Quasar can't match them itself |
| `with` | Describes the state of a game that doesn't use Quasar's components |

With `with`, even a game that was written without Quasar can be compared with
its port. The [test
game](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-test/tests/parts)
does this.

### Checking one part

To test a new terrain generator, light rule or mesher on its own, run the old
one next to it. `check_source` makes every chunk with both and records where
they differ:

<!-- sample: skip, OldGround and NewGround stand for two VoxelSource types -->
```rust
let found = Mismatches::default();
let report = found.clone();
terrains.always(move |_, setup| {
    Ok(setup.with_source(NewGround).check_source(OldGround, &report))
});
```

The world uses the new one. `found.all()` lists the mismatches, up to 100.
`check_light` and `check_mesher` work the same way. Everything is computed
twice, so remove the check from the finished game.
