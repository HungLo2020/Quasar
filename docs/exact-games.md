# Swap a part, keep the game exact

Every large part of Quasar can be replaced alone. You keep the rest: the loop, loading,
drawing, saved games, multiplayer. This matters most when you bring over a game
that exists. Its worlds, its saves and its light have to stay as they are.

And you can prove that nothing changed. Quasar compares two versions of a game
after every tick and names the first thing that is different, down to one block.

## Your own part

| Part | How |
|---|---|
| The ground | `VoxelTerrains::add` with your `VoxelSource` ([terrain](block-worlds.md#a-games-own-terrain)) |
| How light spreads | `VoxelSetup::with_light` with your `VoxelLight` |
| The shape of blocks on the screen | `VoxelSetup::with_mesher` with your `VoxelMesher` |
| The ground far away | `VoxelSetup::with_far` |
| Files of a saved game | `SavesPlugin::with_format` with your `SaveFormat` |
| What goes over the network | `MultiplayerPlugin::format` with your `NetFormat` |
| How long a tick is, and when they happen | `App::set_clock`, or a `FramePlanner` for a rule of your own |
| The order in which objects act | `add_behaviour` and `Behaviours::set_order` ([behaviours](behaviours.md)) |
| Objects and blocks | files ([content](content.md)) |
| How things look | a [shader pack](render-graph.md) |

Light, geometry and far ground are the same for all block worlds of a game if you say it
once with `always`:

```rust
let mut terrains = app.world_mut().resource_mut::<VoxelTerrains>();
terrains.always(|_, setup| Ok(setup.with_light(OldLight)));

struct OldLight;
impl VoxelLight for OldLight {
    /// How much light loses on its way into a block. `None` stops it.
    fn cost(&self, block: u16, light: LightKind, fall: Fall) -> Option<u8> { … }
    fn emission(&self, block: u16, channel: usize) -> u8 { … }
}
```

A third method, `blocks_face(block, face)`, says which sides of a block no light gets
through, such as the bottom of a slab. Leave it out if there are none.

The light rules are asked once for each block when the world is made, so your own cost
nothing while the game runs.

### A save format

Implement only what is different. This one changes the blocks and leaves the rest readable:

```rust
struct OldFiles;

impl SaveFormat for OldFiles {
    fn write_blocks(&self, part: &SavePart, blocks: &VoxelChanges) -> Result<Vec<u8>, String> {
        for (from, to, name) in blocks.blocks() { … }
    }
    fn read_blocks(&self, part: &SavePart, bytes: Vec<u8>) -> Result<VoxelChanges, String> { … }
}

SavesPlugin::new("saves").with_format(OldFiles)
```

`file` and `part` give the files other names. The other two, `write` and `read`, get
everything else as text. The game also chooses the
[folder](whole-games.md#where-saves-go). Older copies, `save.json` and the picture stay Quasar's: they are
what makes sure that a half-written save never replaces a good one.

### A network format

A `NetFormat` writes four kinds of messages: what the host says, what players say, where things
moved to, and input. Quasar still does the sending, joining, and repeating of what got lost.
So the *messages* are yours, but the packets around them are not: programs
that weren't made with Quasar can't join. For that, use the parts in
[Networking](networking.md).

Put `Checked(…)` around a new format, for files (`saves::Checked`) and for messages
(`multiplayer::wire::Checked`). It reads everything back at once and complains if something is lost.

## Is it still the same?

It needs the feature `check` of the `quasar` crate; the names are in
`quasar::test::check`.

**Both versions in one test:**

```rust
let mut both = SideBySide::new(old_game(), new_game(), Compared::new());
if let Err(wrong) = both.run(2000) {
    panic!("{wrong}");
}
```

```text
tick 1: block of the cell (3, 1, -2) of land is stone, should be dirt
```

`run_with` presses the same keys in both.

**Against a recording**, when the old version isn't there any more:

```rust
app.add_plugins(CheckPlugin::record("fox.jsonl", Compared::new()));   // before the change
app.add_plugins(CheckPlugin::against("fox.jsonl", Compared::new()));  // after it
```

The first difference is printed, and `Check::result()` has it for a test. A recording is
readable text: a line for each tick with what changed in it.

**What is compared** is every registered component of every entity, and each block and light
level of the block worlds, to the last digit. Tell `Compared` what else counts
(`resource`), or what doesn't (`without`, `only`, `without_light`). When the two versions call their
things differently, `named` gives them names. Give what is random a fixed seed in both,
and let nothing go by the real clock.

**An old game that has nothing of Quasar** can take part too. Tell with `with` what its
things are like in the words of the new one. The
[test game](https://github.com/HungLo2020/Quasar/tree/main/crates/quasar-systems/tests/parts)
does it: `old.rs` is a game in one struct that works out its light by hand, and the new one has
the same rules on Quasar's plugins. They are the same in every block, light level and step for 60
ticks, after which one wrong block is put in and found.

## Checking one part while you play

You have a faster terrain generator and want to be sure of it:

```rust
let found = Mismatches::default();
terrains.always(move |_, setup| Ok(setup.check_source(OldGround, &found)));
```

Both now make every chunk. The world gets yours, and `found` gets the first cell of each chunk where
they don't agree. `check_light` and `check_mesher` do the same for the
others. It takes twice the time, so leave it out of the finished game.

## What it costs

Comparing is for tests: it looks at everything, every tick. A chunk that didn't change is not
looked at again. Without the plugin there is no cost at all, and your own format or light rules are
one call away from the engine's.
