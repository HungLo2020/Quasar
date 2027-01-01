# Block worlds

The `VoxelWorld` component makes a world out of blocks. Quasar generates and
loads chunks around the player, lights and draws them, collides with them, and
keeps track of what was built. You supply the blocks, the terrain and the rules.
The same component makes [ships and other moving grids](moving-grids.md).

To write your own terrain or load chunks yourself, see [Custom voxel
worlds](custom-voxel-worlds.md). To use the crates under the component without an
ECS, see the [voxel library](voxel.md).

## Setup

Turn on the `voxel-world` feature of `quasar`, together with `render`,
`physics-3d`, `input` and `scene`, and add the plugins:

```rust
app.add_plugins((
    ComponentsPlugin,
    StandardRenderPlugin::default(),
    PhysicsPlugin::three_d(),
    VoxelPlugin,
));
```

List your blocks in a TOML file in the asset folder. This one is
`assets/blocks.toml`:

```toml
[[block]]
name = "grass"
top = "blocks/grass_top.png"
side = "blocks/grass_side.png"
bottom = "blocks/dirt.png"

[[block]]
name = "dirt"
texture = "blocks/dirt.png"
```

Then put a world in a [scene](scenes.md) that also has an active `Camera`. Chunks load
around the camera, so without one nothing appears.

```json
{
  "id": "land",
  "components": {
    "Transform": {},
    "VoxelWorld": { "blocks": "blocks.toml", "terrain": "hills", "seed": 7, "distance": 10 }
  }
}
```

The terrains that come with Quasar are `hills` and `flat`. They put three layers
of the first block in the file on top and fill the rest with the second. The
surface of `flat` is at height 0. An empty `terrain` generates nothing. To
generate anything else, [write a terrain](custom-voxel-worlds.md#your-own-terrain).

The world's `Transform` places it, and its scale is the size of a block. The
other fields:

| Field | Default | |
|---|---|---|
| `terrain`, `seed` | `flat`, 0 | What generates the ground, and a number that varies it |
| `bottom`, `height` | -64, 192 | The lowest block and the number of blocks above it, rounded to whole chunks of 16. `height` is at most 4096 |
| `distance` | 8 | Load distance around the camera, in chunks |
| `far` | 0 | Draws simplified terrain out to 32 × 2^`far` blocks, at most `far` 8. It has to reach beyond `distance` × 16 to show: at the default distance, use 3 (256 blocks) or more |
| `changes` | none | A file with [what was built](#saving-what-was-built) |
| `sky`, `sky_brightness` | on, 1 | Light from the sky and its strength. Lower the strength at night; nothing is relit |
| `darkness` | 0.06 | Brightness where no light reaches |
| `corner_shade` | 0.45 | How much the corners between blocks darken, 0 to 1 |
| `shadows`, `solid` | on | Whether it casts and receives shadows, and whether things collide with it |
| `whole`, `splits` | off | For [ships](moving-grids.md) |

`VoxelWorld::reach` returns how far the world is visible, in blocks. Use it for the
camera's far plane and for the distance at which fog should hide the edge.

## The block file

Each `[[block]]` needs a `name` and either pictures or a `color`. Pictures are
square and all the same size.

```toml
[[block]]
name = "lamp"
color = "#ffd890"
light = 14                        # emitted light, 0 to 15, or [red, green, blue]
glow = [0.6, 0.5, 0.3]            # the block itself looks bright

[[block]]
name = "glass"
texture = "blocks/glass.png"
draw = "blend"

[[block]]
name = "slab"
texture = "blocks/stone.png"
height = 0.5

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
shape = "cross"
```

| Key | |
|---|---|
| `texture`, or `top`, `side`, `bottom` | Pictures in the asset folder |
| `color` | `#rrggbb` or `#rrggbbaa`, instead of pictures |
| `draw` | `solid` (default), `cutout` for leaves, `blend` for glass. A `cross` defaults to `cutout` |
| `shape` | `cube` (default) or `cross`, two crossed pictures |
| `height`, `box` or `boxes` | The part of the cell it fills, from 0 to 1. Boxes are `[[min], [max]]` |
| `solid_boxes` | Collision boxes, if they differ from the visible shape. They can be up to 2 high |
| `solid` | Whether things collide with it. Off by default for a `cross` |
| `light` | Light it emits, 0 to 15 |
| `dims` | Light lost by passing through it, 0 to 15 or `[red, green, blue]`. Use it for leaves, water and tinted glass |
| `glow`, `glow_mask` | Emissive color, and a picture that limits it to parts of the block |
| `density` | Weight per volume in a [moving grid](moving-grids.md), default 1 |
| `mass` | What it weighs in each cell there instead, whatever its shape, and also if nothing collides with it. Without it, a block that isn't `solid` weighs nothing |
| `friction` | How well things hold on to it. Without it 0.5, like other ground; ice is about 0.03. Not for characters, which walk as they are told |
| `own` | Anything. The engine ignores it, so your game can read its own data from the same file |

Block and picture files reload while the game runs. Worlds are saved by block
name, so you can add and reorder blocks freely. A mistake in the file is
printed, and the world's entity gets a `VoxelProblem` with the reason.

Blocks can also come from [content files](content.md), which players' packs can
change. Leave `VoxelWorld::blocks` empty to use those.

## Reading and changing blocks

The plugin adds a `Voxels` component to the entity. Systems read and change
blocks through it, and lighting, geometry and collision follow. This one lets the
player dig and build:

```rust
fn dig_and_build(
    input: Res<Input>,
    mut worlds: Query<&mut Voxels>,
    eyes: Query<&GlobalTransform, With<Camera>>,
) {
    let (Ok(mut world), Ok(eyes)) = (worlds.single_mut(), eyes.single()) else { return };
    let Some(hit) = world.raycast(eyes.translation(), eyes.forward(), 5.0, |_| true) else { return };
    if input.0.mouse_pressed(MouseButton::Left) {
        world.remove(hit.voxel);
    } else if input.0.mouse_pressed(MouseButton::Right) {
        let _ = world.set(hit.adjacent(), "dirt");
    }
}
```

`raycast` works in the world's own coordinates, so this is right for a world at the
origin with blocks of size 1. For any other, or for several, use
[`VoxelGrids`](moving-grids.md#finding-the-block-under-the-crosshair). The last argument decides
which blocks the ray stops at, by number; return `false` for water, for example.

| | |
|---|---|
| `block`, `name`, `orientation`, `light` | What is in a cell |
| `raycast`, `is_blocked`, `solid_boxes` | Collision queries. `is_blocked` treats unloaded cells as solid |
| `keep_tops`, `top` | The highest block at `x`, `z` that fits a rule, such as "stops rain", without searching for it |
| `set`, `set_block` | Replace a cell, by block name or number. `"air"` clears it |
| `place`, `remove` | Put a turned block, or one larger than a cell, into empty cells, and take a whole block out |
| `fill` | Fill a box |
| `sculpt` | Add, remove, paint or smooth with a round or square `Brush` along a stroke |
| `copy`, `stamp` | Copy a box as a `Structure`, and put a structure into the world. `Structure::turned` rotates it |
| `restore` | Put the generated terrain back |
| `edit` | Apply an `EditBatch`, also to [your own channels](custom-voxel-worlds.md#more-data-per-block) |
| `record` | Run any of these and also return what undoes it, for `apply_changes` |

`set`, `fill`, `sculpt`, `stamp` and `restore` also work where nothing is loaded:
they generate the terrain there first, on the calling thread. `place` and `remove`
don't, so use them only near a viewer. `set` returns an error for a cell above or
below the world and for a name that isn't in the block file.

A `Structure` reads and writes JSON files (`from_json`, `to_json`), so you can
build houses in the [editor](#in-the-editor) and stamp them into generated
worlds.

To read many neighboring blocks, use a cursor. It remembers the last chunk, which
is about twice as fast as `block`:

<!-- sample: use quasar::voxel::Cursor; let (world, stone): (Voxels, u16) = todo!(); let cells: Vec<quasar::math::IVec3> = vec![]; -->
```rust
let (volume, block) = (world.volume(), world.channels().block);
let mut cursor = Cursor::default();
let stones = cells.iter().filter(|c| volume.get_with(&mut cursor, block, **c) == stone).count();
```

If you derive something from the blocks, such as a map, keep the number returned
by `version` and ask `changed_since` which chunks to look at again.

A `VoxelOutline` on the world's entity, or on a child of it, draws a wireframe
around a range of blocks. `VoxelOutline::around(cell)` fits one block.

To let players sit on a block, such as a cushion, spawn a [`Seat`](physics.md#seats) at it when one is used.

## Saving what was built

A world that is `Persistent` is saved with the rest of the game: see [scenes,
levels and saves](whole-games.md). Only the difference from the generated terrain
is stored.

You can also handle that difference yourself. `Voxels::changes` returns it, and
`apply_changes` puts it back into a world with the same terrain:

<!-- sample: let mut world: Voxels = todo!(); use quasar::voxel_world::live::VoxelChanges; -->
```rust
let text = world.changes().to_json();
world.apply_changes(&VoxelChanges::from_json(&text)?)?;
```

The file is readable JSON, with one box of blocks on each line: two corners, then
an index into the palette. This one has a stone floor from (0, 5, 0) to
(15, 5, 3) with a hole in it:

```json
{
  "format": 1,
  "palette": ["air", "stone"],
  "channels": {
    "block": [
      [0, 5, 0, 15, 5, 3, 1],
      [4, 5, 2, 4, 5, 2, 0]
    ]
  }
}
```

If `VoxelWorld::changes` names such a file in the asset folder, the world starts
with it. The editor saves what you build there.

## Loading

Chunks load around the active camera. If any entity has a `VoxelViewer`, they load
around those instead; a server gives one to each player. Changed chunks stay in
memory after everybody has left.

In a window, terrain is generated in the background, and characters and bodies
wait at the edge of what is loaded. A large body, such as a ship, waits until the
ground under all of it is loaded, and what is tied to it by joints waits with
it. What flies there faster than 2 units a second keeps its speed while it waits.

For a loading screen, `Voxels::loaded_around` returns how many of the columns near a
cell are ready. To load everything around the viewers at once, for example before the first
frame, call `load_now` from an exclusive system:

```rust
use quasar::systems::voxel::load_now;

fn enter(world: &mut World) {
    load_now(world);
}
```

A headless run with a fixed number of ticks waits for terrain by itself, so
that every run gives the same result. The `VoxelLoading` resource overrides
this.

## Drawing

The [standard renderer](render-graph.md) draws block worlds together with everything
else in the scene, so depth, shadows, fog and transparency work between blocks and
models. Chunks hidden behind solid ground are skipped. In a shader pack, blocks
write their normals to a target called `normal`.

`VoxelDrawing::of(world).stats()` returns chunk, draw and memory counts for the last
frame. `geometry_bytes` is what the geometry takes, and `held_bytes` the memory reserved for it,
which shrinks again when players leave a dense place.

## In the editor

The [editor](editor.md) runs your game's own terrains and renderer. Select the world
and press **Edit its blocks**. The **Voxels** panel lists the blocks and tool
settings:

| Tool | |
|---|---|
| Voxel | Click places a block, Shift+click removes one, drag fills a box, Ctrl+drag clears one |
| Sculpt | Drag a brush over the ground to add, remove, paint or smooth. Shift removes, Ctrl smooths |
| Copy | Drag over an area to copy it |
| Stamp | Click to put the copy down, turned as set in the panel |

Each action is one undo step. Saving the scene writes the world's `changes` file; a
world without one gets a file in `worlds/`.

The same actions are available to [scripts](editor-automation.md):

```json
{"action": "voxel.open"}
{"action": "voxel.fill", "args": {"from": [0, 64, 0], "to": [9, 64, 9], "block": "planks"}}
{"action": "voxel.sculpt", "args": {"centers": [[20, 64, 0], [28, 66, 4]], "radius": 5, "block": "stone"}}
{"action": "voxel.copy", "args": {"from": [0, 64, 0], "to": [9, 72, 9], "path": "parts/hut.structure.json"}}
{"action": "voxel.stamp", "args": {"path": "parts/hut.structure.json", "at": [40, 64, 0], "turn": 1}}
{"action": "doc.save"}
```

`voxel.inspect {"cell": [3, 64, 3]}` reports the block, its light and the state of its
chunk. It also works on a running game through [remote control](tools.md).

## A complete game

[Voxel Blocks](https://github.com/HungLo2020/Quasar/tree/main/examples/voxel-blocks)
is a block game with a menu, saved worlds, a second dimension, creatures, flowing
water, content packs and multiplayer:

```sh
cargo run --release -p voxel-blocks
```

Places to look when you build something similar:

| File | |
|---|---|
| [`src/game.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/game.rs) | The game as one plugin, which the window, the server, the tests and the editor all use |
| [`scenes/main.scene.json`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/scenes/main.scene.json) | Both dimensions, the player, camera, sun and fog |
| [`src/world.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/world.rs) | Its own light rules and mesher, digging and water |
| [`src/terrain.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/terrain.rs) | Terrain generation, with distant ground |
| [`src/creatures.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/creatures.rs) | Creatures made of [behaviours](behaviours.md) |
| [`src/menu.rs`](https://github.com/HungLo2020/Quasar/blob/main/examples/voxel-blocks/src/menu.rs) | Menu, loading and pause screens |
