# Block worlds

The `VoxelWorld` component makes a world out of blocks. Quasar generates and
loads chunks around the player, lights and draws them, collides with them, and
keeps track of what was built. You supply the blocks, the terrain and the rules.
The same component makes ships, vehicles and other moving objects out of blocks.

The first half of this page, up to [Loading](#loading), is what most block games
need. After that come [ships](#ships-and-other-moving-grids),
[your own terrain](#your-own-terrain), and worlds whose
[chunks](#loading-chunks-yourself) or [collision](#colliding-with-blocks-you-store-yourself)
you manage yourself. To use the crates under the component without an ECS, see the
[voxel library](voxel.md).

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
generate anything else, [write a terrain](#your-own-terrain).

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
| `whole`, `splits` | off | For [ships](#ships-and-other-moving-grids) |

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
| `density` | Weight per volume in a [moving grid](#ships-and-other-moving-grids), default 1 |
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
[`VoxelGrids`](#finding-the-block-under-the-crosshair). The last argument decides
which blocks the ray stops at, by number; return `false` for water, for example.

| | |
|---|---|
| `block`, `name`, `orientation`, `light` | What is in a cell |
| `raycast`, `is_blocked`, `solid_boxes` | Collision queries. `is_blocked` treats unloaded cells as solid |
| `set`, `set_block` | Replace a cell, by block name or number. `"air"` clears it |
| `place`, `remove` | Put a turned block, or one larger than a cell, into empty cells, and take a whole block out |
| `fill` | Fill a box |
| `sculpt` | Add, remove, paint or smooth with a round or square `Brush` along a stroke |
| `copy`, `stamp` | Copy a box as a `Structure`, and put a structure into the world. `Structure::turned` rotates it |
| `restore` | Put the generated terrain back |
| `edit` | Apply an `EditBatch`, also to [your own channels](#more-data-per-block) |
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
wait at the edge of what is loaded. For a loading screen,
`Voxels::loaded_around` returns how many of the columns near a cell are
ready. To load everything around the viewers at once, for example before the first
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

## Ships and other moving grids

A ship, a lift or a falling wall is a `VoxelWorld` with `whole` set. All of
its blocks are always loaded, it has no height limit, and it has no terrain.
Block files, `Voxels`, lighting and saving work as for a world. `VoxelWorld::grid`
makes one that also comes apart when it is cut:

```rust
use quasar::math::IVec3;

#[derive(Component)]
struct Unbuilt;

fn launch(mut commands: Commands) {
    commands.spawn((
        VoxelWorld::grid("blocks.toml"),
        Body::default(),
        Transform::from_xyz(0.0, 80.0, 0.0),
        Unbuilt,
    ));
}

// The plugin adds `Voxels` at the end of the tick in which the ship was spawned.
fn build(mut ships: Query<(Entity, &mut Voxels), With<Unbuilt>>, mut commands: Commands) {
    for (ship, mut voxels) in &mut ships {
        let _ = voxels.fill(IVec3::ZERO, IVec3::new(9, 2, 4), "steel");
        commands.entity(ship).remove::<Unbuilt>();
    }
}
```

In a scene, load its blocks from a changes file:

```json
{
  "id": "ship",
  "components": {
    "Transform": { "translation": [0, 80, 0] },
    "VoxelWorld": { "blocks": "blocks.toml", "terrain": "", "changes": "ship.json", "whole": true, "splits": true },
    "Body": {}
  }
}
```

With a `Body` it falls, flies and collides like any other [body](physics.md), and
`Velocity`, `Force` and joints apply to it. It can also be a child of the entity
that has the body. Without a body it stays where its `Transform` puts it and is
still solid. Its mass and center of mass come from the volume and `density` of its
blocks, unless you set `Body::mass`.

Characters can walk around on a moving ship. They stay upright, so a tilted deck is
a slope. To make the camera turn with the ship, add `CharacterState::turned` to
its heading.

A door, crane or rotor is another grid below the ship in the scene, with its own
`Body` and a `Joint`. Joints handle a heavy load at the end of a light arm badly:
make the arm denser, use fewer parts, or raise `Body::joint_steps`.

A grid at rest costs almost nothing until something touches it or its blocks
change. An edit rebuilds only the chunks it touched. Grids that use the same
block file are drawn together and share their pictures on the GPU.

### Breaking apart

With `splits` on, parts that lose their connection to the rest become entities of
their own at the end of the tick. They keep their position, blocks and velocity.
The largest part stays the old entity. Observe `VoxelSplit` to move over what your
game attached to the blocks:

<!-- sample: #[derive(Component)] struct Wreck { of: Entity } -->
```rust
use quasar::systems::voxel::VoxelSplit;

app.add_observer(|split: On<VoxelSplit>, mut commands: Commands| {
    commands.entity(split.piece).insert(Wreck { of: split.from });
});
```

`split_off(world, entity, &cells)` breaks off cells of your choice.

Neighboring blocks are connected by default. For blocks that connect only on some
sides, build the block set in code and use `BlockDef::with_mounts`.

### Finding the block under the crosshair

The `VoxelGrids` resource casts a ray against the world and every ship at once, in
world coordinates:

```rust
use quasar::systems::voxel::VoxelGrids;

fn dig(
    grids: Res<VoxelGrids>,
    eyes: Query<&GlobalTransform, With<Camera>>,
    mut voxels: Query<(&mut Voxels, &GlobalTransform)>,
) {
    let Ok(eyes) = eyes.single() else { return };
    let find = |e| voxels.get(e).ok();
    let hit = grids.pick(InLevel::MAIN, eyes.translation(), eyes.forward(), 5.0, find, |_, _| true);
    if let Some(hit) = hit
        && let Ok((mut voxels, _)) = voxels.get_mut(hit.entity)
    {
        voxels.remove(hit.cell);
    }
}
```

The hit also has the `block`, the `face` and the `point`.

### Light

Ships are lit by the world around them and by each other: a ship is dark in a
cave, its lamps light the ground, and a closed hull is dark inside. This also works
while they move and turn. They must be in the same level and use the same
block file. Lamps shine through the walls of *other* grids; sky light never does.
Set the `VoxelLighting` resource's `on` to `false` to turn it off.

`Voxels::light` returns the light of one grid alone. For the light at a point with
everything around it, such as whether a monster can spawn there, use `light_at`.
Its sky light is the same day and night. If you lower `sky_brightness` at night,
scale it by that too:

```rust
use quasar::systems::voxel::{VoxelLight, light_at};

fn is_dark(
    point: Vec3,
    sky_brightness: f32,
    grids: &Query<(&Voxels, &GlobalTransform, Option<&VoxelLight>)>,
) -> bool {
    let [red, green, blue, sky] = light_at(point, grids); // 0 to 15
    let sky = f32::from(sky) * sky_brightness;
    red.max(green).max(blue) < 4 && sky < 4.0
}
```

### Saving, sharing and changing levels

- A `Persistent` ship is [saved](whole-games.md) with its blocks, velocity and
  everything below it in the scene. In a world that loads around the player, it
  sleeps while no ground is loaded below it.
- In [multiplayer](multiplayer.md), a `Shared` ship sends its blocks to players who
  come near, then only what changes. `reach` is measured from the ship's origin,
  so give long ships a longer one.
- `move_to_level` takes a ship to another [level](whole-games.md) with its velocity
  and everything below it. Passengers aren't below it, so move them too, in the
  same tick. Do the same with ships that touch or are joined.

## Your own terrain

Implement `VoxelSource` to fill chunks of 16³ blocks, and register it under a name
that scenes and the editor can use:

```rust
use quasar::math::IVec3;
use quasar::voxel::{ChannelId, Chunk, Cube16, Schema, VoxelSource};

struct Dunes {
    block: ChannelId<u16>,
    sand: u16,
}

impl VoxelSource<Cube16> for Dunes {
    // `at` is the chunk. It covers 16 blocks along each axis from `at * 16`.
    fn generate(&self, _: &Schema, at: IVec3, _lod: u32, chunk: &mut Chunk<Cube16>) {
        if at.y < 0 {
            chunk.fill(self.block, self.sand);
        }
    }
}

app.world_mut().resource_mut::<VoxelTerrains>().add("dunes", |_world, setup| {
    let sand = setup.blocks.find("sand").ok_or("dunes need a block called sand")?;
    let block = setup.channels.block;
    Ok(setup.with_source(Dunes { block, sand }))
});
```

`generate` runs on several threads and must give the same result every time. Read
the seed from the closure's first argument, which is the `VoxelWorld`. For chunks
with mixed blocks, `chunk.write_all` writes all 4096 at once.

`VoxelSetup` has the other parts of a world too, and you can replace any of them:

| Part | |
|---|---|
| `blocks` | A `BlockSet` made in code, for models and blocks larger than one cell |
| `schema` | The data stored for each cell |
| `light` | A `VoxelLight`: what each block costs light and emits |
| `mesher` | A `VoxelMesher`: how chunks become geometry, for example flowing water |
| `far` | A `FarGround`: terrain beyond the load distance, for `VoxelWorld::far` |

`VoxelTerrains::always` changes a part for every terrain. When you replace a part
and need the game to stay the same, see [replacing engine parts](exact-games.md).

### More data per block

Cells can hold more than a block. Add a channel to the schema; it is then
saved and shared with the blocks:

```rust
use quasar::math::IVec3;
use quasar::voxel::{EditBatch, StorageKind};

app.world_mut().resource_mut::<VoxelTerrains>().always(|_world, mut setup| {
    setup.schema.channel("water", StorageKind::Paletted, 0u8);
    Ok(setup)
});

// In a system:
fn wet(voxels: &mut Voxels, cell: IVec3) {
    let Some(water) = voxels.channel::<u8>("water") else { return };
    if voxels.volume().get(water, cell) == 0 {
        let mut batch = EditBatch::new();
        batch.set(water, cell, 8);
        voxels.edit(&batch);
    }
}
```

For liquids that flow and keep their volume, see [liquids](voxel.md#liquids).

## Loading chunks yourself

If your game has its own generation, saving or networking, you can fill a
`Voxels` by hand and still use Quasar's lighting, geometry, queries and edits:

<!-- sample: let blocks = ""; let numbers = [0u16; 4096]; -->
```rust
use quasar::voxel::Chunk;
use quasar::voxel_world::live::{BlockSet, VoxelSetup, Voxels, VoxelsConfig};

let config = VoxelsConfig { by_hand: true, bottom: -64, height: 384, ..VoxelsConfig::default() };
let mut world = Voxels::new(VoxelSetup::new(BlockSet::from_toml(&blocks)?), config);

// This can run on any thread.
let schema = world.volume().schema().clone();
let mut chunk = Chunk::new(&schema);
chunk.write_all(&schema, world.channels().block, &numbers);

// Layer 0 is the 16 blocks from height 0 up. With `bottom: -64` the lowest is -4.
world.insert_column(3, -2, [(0, chunk)])?;
let chunks = world.remove_column(3, -2);   // to save or drop them
```

- Insert a column with all its chunks at once, because light depends on what is
  above. Missing layers are empty.
- Blocks that aren't loaded can't be changed. `set_block` returns `None` there.
- `Chunk::is_edited` tells which chunks changed since you inserted them.
- With `own_light` set, Quasar computes no light. Leave it at that on a server, or
  write your own with `write_light`.

To draw and collide with it, spawn an entity with a `VoxelWorld::default()` and hand
it over in the same exclusive system:
`quasar::systems::voxel::lend(world, entity, Ok(voxels))`. From then on it is the
entity's `Voxels` component, and you insert and remove columns through a query.

## Colliding with blocks you store yourself

If your blocks must stay in your own data structure, `SolidBlocks` makes them solid
for bodies, characters, ships and rays. Implement `BlockSource`:

<!-- sample:
use std::sync::Arc;
struct MyChunks;
impl MyChunks {
    fn has(&self, _: IVec3) -> bool { true }
    fn is_solid(&self, _: IVec3) -> bool { true }
}
use quasar::math::IVec3;
let my_chunks = Arc::new(MyChunks); -->
```rust
use quasar::systems::physics::{BlockSource, Cell, Solid, SolidBlocks};
use std::ops::Range;

impl BlockSource for MyChunks {
    fn layers(&self) -> Range<i32> {
        -4..20 // chunks, from the lowest to the highest
    }
    fn is_loaded(&self, chunk: IVec3) -> bool {
        self.has(chunk)
    }
    fn chunk(&self, chunk: IVec3) -> Solid {
        // Return Solid::OPEN or Solid::FULL if you know that all cells are alike.
        Solid::of(|at| self.cell(chunk * 16 + at))
    }
    fn cell(&self, cell: IVec3) -> Cell {
        if self.is_solid(cell) { Cell::Full } else { Cell::Open }
    }
}

let ground = commands.spawn(SolidBlocks::new(my_chunks)).id();
```

- Physics always asks in chunks of 16³ cells, whatever size yours have.
- Call `SolidBlocks::changed` for each chunk that was edited, loaded or unloaded.
- `Cell::Part` is a box within the cell and `Cell::Parts` several. A box can be up
  to 2 high; return `true` from `has_tall_cells` if any is higher than 1.
- The source is shared by an `Arc`. If it changes, it needs a lock, which is best held
  for a whole `chunk` call.

This is for collision only. Quasar doesn't draw, light, save or share these blocks.
To use one `Voxels` as the ground of several levels, implement the trait with
`solid_chunk` and `solid_cell`.

## Drawing

The [standard renderer](render-graph.md) draws block worlds together with everything
else in the scene, so depth, shadows, fog and transparency work between blocks and
models. Chunks hidden behind solid ground are skipped. In a shader pack, blocks
write their normals to a target called `normal`.

`VoxelDrawing::of(world).stats()` returns chunk, draw and memory counts for the last
frame.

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
