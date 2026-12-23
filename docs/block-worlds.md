# Block worlds

A block world is one component. Put a `VoxelWorld` in a scene and Quasar
loads the blocks around the player, lights them, turns them into geometry,
draws them together with everything else in the scene, lets things collide
with them and remembers what was built. The game brings its blocks, its
terrain and its rules.

This page starts with a small one, and then shows how a large game is put
together, with [Voxel Blocks](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks)
as the example. The crates underneath, for games that want to do it all
themselves, are in [Voxels](voxel.md).

## A first world

Ask for the feature `voxel-world` and add the plugins:

```toml
quasar = { ..., features = ["render", "physics-3d", "input", "voxel-world"] }
```

```rust
app.add_plugins((
    ComponentsPlugin,
    StandardRenderPlugin::default(),
    PhysicsPlugin::three_d(),
    VoxelPlugin,
));
```

List the blocks in a text file in the asset folder:

```toml
# assets/blocks.toml
[[block]]
name = "grass"
top = "blocks/grass_top.png"      # pictures, all of one size
side = "blocks/grass_side.png"
bottom = "blocks/dirt.png"

[[block]]
name = "lamp"
color = "#ffd890"                 # or just a color
light = 14                        # 0 to 15, or [red, green, blue]
glow = [0.6, 0.5, 0.3]            # looks bright itself

[[block]]
name = "glass"
texture = "blocks/glass.png"      # the same on every side
draw = "blend"                    # see-through; "cutout" for leaves

[[block]]
name = "slab"
texture = "blocks/stone.png"
height = 0.5                      # or box = [[0, 0, 0], [1, 0.5, 1]]

[[block]]
name = "stair"
color = "#808080"
boxes = [[[0, 0, 0], [1, 0.5, 1]], [[0.5, 0.5, 0], [1, 1, 1]]]

[[block]]
name = "fence"
color = "#806040"
box = [[0, 0, 0.4], [1, 1, 0.6]]
solid_boxes = [[[0, 0, 0.4], [1, 1.5, 0.6]]]   # too high to jump over

[[block]]
name = "flower"
texture = "blocks/flower.png"
shape = "cross"                   # two crossed pictures
```

`dims` is how much light a block takes from what passes through, and
`solid = false` lets things walk through it. And the scene:

```json
{ "id": "land", "components": {
    "Transform": {},
    "VoxelWorld": { "blocks": "blocks.toml", "terrain": "hills", "seed": 7, "distance": 10 } } }
```

That is a world without end to walk in. A changed block file or picture shows
within a second while the game runs.

| Field | |
|---|---|
| `terrain`, `seed` | the ground: `flat`, `hills`, a kind [of the game's own](#a-games-own-terrain), or empty for nothing at all |
| `changes` | the file with what was built, by the editor or the game |
| `bottom`, `height` | the lowest blocks and how many there are above each other |
| `distance` | how far around the camera it is loaded, in chunks of 16 blocks |
| `far` | how much ground is seen beyond that, without trees and buildings; each step doubles it |
| `sky`, `sky_brightness`, `darkness`, `corner_shade` | the light |
| `shadows`, `solid` | whether it casts and gets shadows, and whether things collide with it |
| `whole`, `splits` | for [things that move](#ships-and-other-things-made-of-blocks): all of it is always there, and it can come apart |

The entity's `Transform` places the world and its scale is the size of a
block. There can be several worlds, also ones that turn and move: see
[Ships and other things made of blocks](#ships-and-other-things-made-of-blocks).

Blocks load around the active camera, or around entities with a
`VoxelViewer` once there are any. A server gives one to each player.

## Blocks in the game's rules

The plugin adds `Voxels` to the entity: the blocks as they are now. Systems
read and change them, and light, geometry and collision follow:

```rust
fn dig(input: Res<Input>, mut worlds: Query<&mut Voxels>, eyes: Query<&GlobalTransform, With<Camera>>) {
    let (Ok(mut world), Ok(eyes)) = (worlds.single_mut(), eyes.single()) else { return };
    if input.0.mouse_pressed(MouseButton::Left)
        && let Some(hit) = world.raycast(eyes.translation(), eyes.forward(), 5.0, |_| true)
    {
        world.remove(hit.voxel);
    }
}
```

This looks from the camera into a world at the origin; the last argument can
let some blocks through, such as water. For a world that is
elsewhere, bring the ray into it with its `GlobalTransform` first.

| | |
|---|---|
| `block`, `name`, `orientation`, `light` | what is in a cell |
| `raycast`, `is_blocked`, `solid_boxes` | what is in the way |
| `set`, `set_block`, `place`, `remove`, `fill` | change blocks; `set_block` takes a block's number instead of its name; `place` can turn them and puts down ones larger than a cell |
| `sculpt` | a ball or box that adds, removes, paints or smooths, along a stroke |
| `copy`, `stamp` | take a part out as a `Structure` and put it elsewhere, turned if you like |
| `restore` | the ground as it was before anyone built there; a block larger than a cell goes as a whole |
| `edit` | any batch of changes, also of a game's own values |
| `record` | does any of these and returns how to undo it |
| `changes`, `apply_changes` | what differs from the terrain, to save and load |

What is not loaded can be changed all the same: it loads for that.

To read many blocks that are near each other, keep a cursor. It is about twice
as fast as `block`:

```rust
let (volume, blocks) = (world.volume(), world.channels().block);
let mut cursor = Cursor::default();
let stones = cells.filter(|cell| volume.get_with(&mut cursor, blocks, *cell) == stone).count();
```

`changes()` gives a file that people can read, one box of blocks to a line:

```json
{
  "format": 1,
  "palette": ["air", "stone"],
  "channels": {
    "block": [
      [0, 5, 0, 15, 5, 3, 1],
      [4, 6, 2, 4, 6, 2, 0]
    ]
  }
}
```

Stone from (0, 5, 0) to (15, 5, 3), and air at (4, 6, 2). Name such a file in
`VoxelWorld::changes` and it is there when the world starts. Blocks are
stored by name, so the block file can grow and be sorted freely.

A `VoxelOutline` beside or below a world draws lines around blocks, for the
one the player looks at.

A tick never waits for terrain in a window: it comes in the background. Behind
a loading screen or in a test, `load_now(app.world_mut())` loads everything
around the viewers at once. A game that is stepped (tests, `--ticks`) waits by
itself, so that every run gives the same result. When a world can't start, its
entity has a `VoxelProblem` that says why.

## Ships and other things made of blocks

A ship, a vehicle, a lift or a wall that falls over is the same component,
with `whole` on: all of its blocks are always there, whoever is near, and it
may reach any height. Everything above works on it too: the same block file,
light, `Voxels` with its edits, structures and changes.

```rust
let ship = commands
    .spawn((
        VoxelWorld::grid("blocks.toml"),     // whole, and it can come apart
        Transform::from_xyz(0.0, 80.0, 0.0),
        Body::default(),
        Velocity::default(),
    ))
    .id();
// Once it runs (a tick later), build in it.
voxels.get_mut(ship)?.fill(IVec3::ZERO, IVec3::new(9, 2, 4), "steel")?;
```

In a scene file:

```json
{ "id": "ship", "components": {
    "Transform": { "translation": [0, 80, 0] },
    "VoxelWorld": { "blocks": "blocks.toml", "terrain": "", "changes": "ship.json",
                    "whole": true, "splits": true },
    "Body": {} } }
```

**Bodies are up to you.** With a `Body` it falls, flies, collides and rests
like anything else that has one, and `Velocity`, forces and joints work on it.
It can also be a child of the entity with the body, and several of them can
share one. Without a body it is where its `Transform` says, solid all the
same. `solid: false` makes it a picture only.

**Weight.** Each block weighs its volume times its `density` (1 unless the
block file says so), so a body turns around the middle of what it is made of,
and a heavy engine at one end pulls that end down. `Body::mass` sets the
weight of the whole instead.

```toml
[[block]]
name = "engine"
texture = "engine.png"
density = 8.0
```

**Coming apart.** When blocks are taken out and a part has no hold on the rest
any more, that part becomes an entity of its own at the end of the tick: in the
same place, with its own body, weight and light, and moving on as it did as
part of the whole. The largest part stays the old entity. An observer hears of
it and moves along what the game keeps beside the blocks:

```rust
app.add_observer(|split: On<VoxelSplit>, mut commands: Commands| {
    commands.entity(split.piece).insert(Wreck { of: split.from });
});
```

Blocks hold on to each other where they have
[mounts](voxel.md#blocks-and-grids) on both sides, as all do by default.
`split_off(world, entity, &cells)` breaks off a part of the game's choice, and
`splits: false` leaves everything in one piece. For such a grid outside of any
scene, `Voxels::split` and `Voxels::split_off` return the pieces.

**The block one looks at** may be in the world, or in any ship. `VoxelGrids`
finds it, and looks only at the ones along the way:

```rust
fn dig(grids: Res<VoxelGrids>, mut voxels: Query<(&mut Voxels, &GlobalTransform)>) {
    let find = |e| voxels.get(e).ok();
    let hit = grids.pick(InLevel::MAIN, eye, ahead, 5.0, find, |_, _| true);
    if let Some(hit) = hit && let Ok((mut voxels, _)) = voxels.get_mut(hit.entity) {
        voxels.remove(hit.cell);
    }
}
```

**What it costs.** One that lies still sleeps: no physics, no colliders, no
geometry, until something touches it, its blocks change, or the ground under it
does. An edit builds the colliders and pictures of the chunks it changed again,
and of no others. All worlds and grids with the same block file are drawn
together, and moving one sends the graphics card one matrix.

**Doors, cranes and rotors.** A grid under another one in the scene, with a
`Body` and a [`Joint`](components.md#physics) of its own, is tied to it, and a
grid without one above it is tied to the spot where it is. Heavy things at the
end of light ones are what joints are worst at: make the arm heavy enough
(`density`), use few long parts, and set `joint_steps` on one of the bodies.
Eight equal parts of six blocks sag by 1.6 blocks at the end, and by 0.2 with 8
steps.

**Walking on it.** A `Character` rides a ship as it does any other body, however
fast that flies or turns. It stays upright: a tilted deck is a slope to it. The
ship turns under it, so a camera that should turn along adds
`CharacterState::turned` to where it looks.

**Far away.** Give it a `WorldPosition` and the game a `MovingOrigin`
([guide](whole-games.md#very-far-away)), and it is as steady there as at home.

**Saving.** A ship that is `Persistent` is [saved](whole-games.md#saved-games) with
its blocks, place, speed and everything below it: joined parts, chests, a cat.
Give the game's own numbers for single blocks a channel of the block world's
[schema](voxel.md), and they are saved with the blocks. It keeps its `GameUuid`
for good, and so does each piece that breaks off.

```rust
commands.spawn((VoxelWorld::grid("blocks.toml"), Body::default(), Persistent));
```

* Its blocks have files of their own in the save, and only parts that changed
  are written.
* In a level with ground that loads around the player, it goes to
  [sleep](whole-games.md#things-that-sleep) when there is no ground left below
  any part of it, and wakes when some of that comes back. Its body never is
  without its blocks.
* If its blocks can't be read, it sleeps on and stays in the save, and
  `Sleepers::problems` says why. All others are there.

To save ships apart from the whole game, whenever you want, use
[`ThingSaves`](whole-games.md#saving-some-things-on-their-own).

**Friends** see a ship that is `Shared`: its blocks when they come near, then
only what changes, and its place while it moves, smoothly. What breaks off is
shared as well. A `reach` counts from the ship's own zero, so give a long ship
a long one.

**To another level** it goes with
[`move_to_level`](whole-games.md#several-places-at-once), with everything below
it, as fast as before. Whoever only stands on it is not below it: the game
decides who comes along, and moves them too. Move all that belong together in
one tick, such as ships that touch or are joined, and who rides on them: they go
on as if nothing had happened. Nothing is built again, so five hollow ships of
200x50x50 blocks take about 20 ms, which is what it takes to find out what they
touch there. One that slept looks for half a second whether it still rests on
something, and sleeps again.

**Light.** A ship is lit by the place where it is, as it moves and turns: dark
in a cave, and dark in a closed hull until someone opens the door. Its lamps
light the ground and the other ships around it, and it takes their sky light
like a roof does, however high it flies. This needs no code, makes no geometry
again and costs the same whether it flies or rests
([numbers](voxel-world.md#light-on-ships-and-other-moving-grids)).

For the light on a spot, with all that is around it, ask `light_at`:

```rust
use quasar_systems::voxel::{VoxelLight, Voxels, light_at};

fn dark_places(grids: Query<(&Voxels, &GlobalTransform, Option<&VoxelLight>)>) {
    let [red, green, blue, sky] = light_at(player, &grids); // 0 to 15
}
```

`Voxels::light` is that of the world alone, without the ships. Worlds and ships
light each other when they are in one level and made of the same block file. A
ship's lamp shines through thin walls of other ships and of the world; sky
light doesn't. The resource `VoxelLighting` turns all of it off.

## A game's own terrain

Give it a name, and scenes and the editor can use it:

```rust
struct Dunes { block: ChannelId<u16>, sand: u16 }

impl VoxelSource<Cube16> for Dunes {
    fn generate(&self, _: &Schema, at: IVec3, _lod: u32, chunk: &mut Chunk<Cube16>) {
        // `at` is the chunk; it covers 16 blocks from at * 16 on.
        if at.y < 0 {
            chunk.fill(self.block, self.sand);
        }
    }
}

app.world_mut().resource_mut::<VoxelTerrains>().add("dunes", |world, setup| {
    let sand = setup.blocks.find("sand").ok_or("dunes need a block 'sand'")?;
    let block = setup.channels.block;
    Ok(setup.with_source(Dunes { block, sand }))
});
```

`world` is the component, with its `seed`. The `VoxelSetup` holds everything
a world is made of, and each part can be the game's own:

| Part | Swap it for |
|---|---|
| `source` | what the ground is made of |
| `blocks` | blocks made in code: other shapes, connected ones, ones of several cells |
| `schema` | more values for each cell, such as a water level or a biome |
| `light` | other rules for how light spreads |
| `mesher` | other geometry, such as flowing water |
| `far` | the ground as seen from afar, for `VoxelWorld::far` |

What is left alone works as usual. `VoxelTerrains::always` changes a part for every
terrain at once. To check your own part against another one, see
[Swap a part, keep the game exact](exact-games.md).

## Ground that the game keeps itself

A game with a block store of its own doesn't have to move it into a `VoxelWorld`
for things to collide with it. Ships, bodies and characters land on it with
`SolidBlocks`:

```rust
use quasar::systems::physics::{BlockSource, Cell, Solid, SolidBlocks};

impl BlockSource for MyChunks {
    fn layers(&self) -> Range<i32> {
        -4..20 // chunks, from the lowest to the highest
    }
    fn is_loaded(&self, chunk: IVec3) -> bool { /* … */ }
    fn chunk(&self, chunk: IVec3) -> Solid {
        // Solid::OPEN and Solid::FULL are quick answers for air and rock.
        Solid::of(|at| self.shape_of(chunk, at))
    }
    fn cell(&self, cell: IVec3) -> Cell { /* … */ }
}

let ground = commands.spawn(SolidBlocks::new(my_chunks.clone())).id();
```

- Your store stays the only copy. Physics asks about chunks near something that
  moves, and keeps what it made of them until nothing has been near for a while.
- Chunks are 16 blocks along each side here, whatever yours are.
- Call `SolidBlocks::changed` with each chunk in which blocks changed, and with
  those that were loaded or are gone. It costs nothing where nothing is near.
  What rested on the blocks wakes up.
- `Cell::Full` is a whole block, `Cell::Part` a box in it, and `Cell::Parts`
  several, such as a stair or a fence. A box may reach up into the cell above, to
  a height of 2. Then return `true` from `has_tall_cells`, so that rays look
  there too.
- Things wait where `is_loaded` says no, as they do in a `VoxelWorld`.
- The entity's transform places the ground, its scale is the size of a block, and
  it is in the level that the entity is in.
- `source` is behind an `Arc`, so a store that changes needs a lock inside. Hold
  it for a whole `chunk`, not for each cell.

One store can be the ground of several levels, each with a `SolidBlocks` over the
same `Arc`. If the store is a `Voxels`, `solid_chunk` and `solid_cell` answer for
it.

This is only for physics: Quasar doesn't draw, light, save or share these blocks.
Without components it is `VoxelGrid::over`, see
[Voxel world](physics.md#voxel-world).

## A world that the game loads itself

A game may have its own way to load, generate and save, and still leave the rest
to Quasar. Give it a `Voxels` that is loaded by hand, as a component or as a
plain value:

```rust
use quasar::voxel::Chunk;
use quasar::voxel_world::live::{BlockSet, VoxelSetup, Voxels, VoxelsConfig};

let by_hand = VoxelsConfig { by_hand: true, bottom: -64, height: 384, ..VoxelsConfig::default() };
let mut world = Voxels::new(VoxelSetup::new(BlockSet::from_toml(&blocks)?), by_hand);

// On any thread: a chunk of 16³ blocks, by their numbers.
let schema = world.volume().schema().clone();
let mut chunk = Chunk::new(&schema);
chunk.write_all(&schema, world.channels().block, &numbers);

world.insert_column(3, -2, [(0, chunk)])?;   // with the layer of each chunk
let chunks = world.remove_column(3, -2);     // to save them, or to throw them away
```

- Nothing loads by itself. What is not loaded can't be changed: `set_block`
  returns the block that was there, or `None` in such a place.
- Things that move wait at its edge, as they do in a `VoxelWorld`.
- `Chunk::is_edited` tells which chunks changed since they were put in.
- With `own_light` as well, Quasar works out no light. A server needs none. A
  client writes its own with `write_light`, a chunk at a time.
- A whole column goes in at once, since light and what is seen depend on what is
  above. Without Quasar's light that takes a few millionths of a second.

## How it is drawn

Block worlds are a part of the [standard renderer](render-graph.md#standard-renderer),
named `voxels`. It draws in the same steps as models and sprites do, so a
creature behind a wall is hidden, each casts a shadow on the other, `Look`'s
fog covers both, and glass sorts with see-through models. Chunks behind solid
ground are left out. Worlds and ships made of the same block file share their
pictures and geometry pages on the graphics card.

A game can add drawing of its own, or take the place of any part: see
[A game's own drawing](render-graph.md#a-games-own-drawing). `ShaderPack`
draws the finished picture through [a pack's shaders](render-graph.md#shader-packs-data-defined-pipelines),
and `VoxelDrawing::of(world).stats()` tells what drawing cost.

A pack can have `normal` as a target. Blocks write their direction there;
models don't yet. Packs that draw the geometry itself with their own programs
need a renderer of the game's own.

## In the editor

The [editor](editor.md) shows the world with the game's own terrain and
renderer, and loads more as you fly around. A world whose terrain or pictures
are the game's own needs nothing special: a project's editor has them.

Select the world and press **Edit its blocks**, or run `voxel.open`. The
**Voxels** panel has the blocks, and the toolbar the tools. Lines show where a
click will land.

| Tool | |
|---|---|
| Voxel | click puts a block, Shift+click removes one, a drag fills a box, Ctrl+drag empties one |
| Sculpt | drag a ball or box over the ground: add, remove, paint, smooth |
| Copy | drag over an area; the panel sets how high it reaches |
| Stamp | click to put the copy down, turned as the panel says |

Each is one step to undo. Saving writes `changes`, so what you build is in the
game when it runs without the editor. Play has it before it is saved. A world
without a `changes` file gets one in `worlds/`.

Everything is an action too, for scripts and AI agents:

```json
{"action": "voxel.open"}
{"action": "voxel.fill", "args": {"from": [0, 64, 0], "to": [9, 64, 9], "block": "planks"}}
{"action": "voxel.sculpt", "args": {"centers": [[20, 64, 0], [28, 66, 4]], "radius": 5, "block": "stone"}}
{"action": "voxel.copy", "args": {"from": [0, 64, 0], "to": [9, 72, 9], "path": "parts/hut.structure.json"}}
{"action": "voxel.stamp", "args": {"path": "parts/hut.structure.json", "at": [40, 64, 0], "turn": 1}}
{"action": "doc.save"}
```

The same script gives the same file every time. `voxel.inspect {"cell": [3, 64,
3]}` tells which block is there, its light and the state of its chunk; it
also works on the game while it plays, and as a remote query `voxel.inspect`
on any running game with [remote control](tools.md).

One block takes well under a millisecond in a world 384 blocks high, and a
brush stroke a few. A test holds the editor to that at every release.

## Putting a large game together

[Voxel Blocks](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks)
is a block game with a menu, saved worlds, a second dimension, creatures, a world 384 blocks high, colored
light, flowing water, plants, data packs, a server and multiplayer. It has no loop, chunk loading, meshing or drawing
code. What is in it is a good map for a game of any kind:

1. **One plugin is the game.** `VoxelBlocks` in
   [`game.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/game.rs)
   adds Quasar's plugins, the game's resources and its systems. The window, the
   server, the tests and the editor all run that same plugin.
2. **The world is a scene.**
   [`main.scene.json`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/scenes/main.scene.json)
   has the block world, the player with a camera on it, the sun and the fog.
   Change it in the editor or by hand.
3. **What is special is given to the engine.** The game registers its terrains
   `classic` and `mountains`, with its own blocks, light rules and water
   geometry ([`world.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/world.rs),
   [`showcase.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/showcase.rs)).
4. **Rules are small systems.** `play` moves the player and digs in
   `FixedTick`, `garden_and_water` lets water flow after loading, `night_falls`
   changes the components of the light. State is in components and resources,
   where the editor and tests see it.
5. **Blocks and creatures are files.** They are lists and pictures in
   [`assets/content/base`](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks/assets/content/base),
   and what creatures do is eight small behaviours
   ([`creatures.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/creatures.rs)).
   A player's pack adds a fox without any code.
6. **Screens are states and scenes.** The menu, the loading bar and the pause
   are a scene file each, shown by a line of code
   ([`menu.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/menu.rs)).
7. **The engine keeps the worlds.** What is `Persistent` is saved, and creatures
   sleep with the ground below them. The second dimension is a `Level` in the
   scene, with a block world of its own.
8. **Friends build along.** The player has an `EachPlayer` and the block worlds a
   `Shared`. Who joins makes the land itself and gets only what was built. What
   a player does in a tick is one component, `Steering`.
9. **An editor of its own.** Three lines in
   [`editor/src/main.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/editor/src/main.rs)
   and a `quasar.toml`. The game never contains it.
10. **Limits that are checked.** `budgets.json` has the time and memory the
   game may use, and golden pictures how it must look.

[Menus, scenes, levels and saves](whole-games.md) explains 6 and 7,
[Playing together](multiplayer.md) 8, [Content in files](content.md)
and [Behaviours](behaviours.md) 5. To replace a part of the engine and prove that the
game stayed the same, see [Swap a part, keep the game exact](exact-games.md).
