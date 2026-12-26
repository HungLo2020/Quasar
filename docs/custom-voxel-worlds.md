# Custom voxel worlds

A [`VoxelWorld`](block-worlds.md) generates its ground, loads chunks around the
player and collides with them. This page shows how to replace each of these: write
your own terrain, load chunks yourself, or give physics blocks that you store in
your own format.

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
- Characters and small things stop at the edge of chunks that aren't loaded. A body that
  reaches into one, such as a large ship, is held until the chunk is there, and
  then moves on as before. So load the ground under all of a ship. For chunks
  that never come, such as those past the end of your world, return `true` from
  `is_loaded` and `Solid::OPEN` or `Solid::FULL` from `chunk`.
- `Cell::Part` is a box within the cell and `Cell::Parts` several. A box can be up
  to 2 high; return `true` from `has_tall_cells` if any is higher than 1.
- For ice, mud and the like, return `Solid::of(…).with_friction(|at| …)` from `chunk`.
  It says `Some` friction for cells of their own kind and `None` for the rest, which
  have 0.5. Wheels, tracks and sliding bodies feel it; characters walk as they are
  told. Leave it out for chunks without such cells, and use only a few different
  values, because each one makes a collider of its own.
- The source is shared by an `Arc`. If it changes, it needs a lock, which is best held
  for a whole `chunk` call.

This is for collision only. Quasar doesn't draw, light, save or share these blocks.
To use one `Voxels` as the ground of several levels, implement the trait with
`solid_chunk` and `solid_cell`.
