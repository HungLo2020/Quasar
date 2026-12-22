# Save and share moving grids

A moving grid is anything built of blocks that has a place of its own: a ship,
a vehicle, a drawbridge, a piece that broke off. `quasar_voxel_world::grids`
saves them, finds them again and shows them to other players. It takes chunks
of [`quasar-voxel`](voxel.md) and doesn't mind what else your game keeps a grid
in.

**Is your ship an entity with a `VoxelWorld`?** Then you need none of this:
give it `Persistent` and `Shared`, as in
[Ships and other things made of blocks](block-worlds.md#ships-and-other-things-made-of-blocks).
This page is for games that keep their world themselves.

```toml
quasar = { ..., features = ["voxel-world"] }
```

## Saving

All grids of a game live in one folder, whichever scene they are in:

```text
grids/
  records/7.json     where grid 7 is, in which scene, its bodies and joints
  chunks/7/...       its blocks, in region files
  index.jsonl        all grids by scene and place; made again if it is lost
```

```rust
let saver = GridSaver::new(GridStore::open_regions(folder.join("grids"))?)?;

let mut commit = GridCommit::new();
commit.put(record);                          // where it is, what it does
for (at, chunk) in changed_chunks {          // only those that changed
    let codec = codec.clone();
    commit.chunk_with(id, at, move || codec.write(&chunk, &data));
}
saver.commit(commit)?;                       // doesn't wait for the disk
```

A commit is saved whole or not at all, however many grids are in it. If the
game crashes or the power fails, each grid is as it was before or after the
save, never a mix. So put what belongs together in one commit: both halves of a
ship that broke, say. A record that didn't change is not written again.

`saver.load(id)` gives a grid as it was last committed, written yet or not.
`load_with` also turns it into your own type on the background thread. A grid
whose file is damaged gives an error and is listed in
`GridStore::problems`; all others still load.

When the disk is full, `take_errors` says so and the save is tried again with
the next one. `flush` waits until everything is on the disk.

### The record

| Field | |
|---|---|
| `scene` | the scene it is in now |
| `transform`, `velocity` | its place in 64 bits, and how it moves |
| `kind`, `cell_size` | whether it moves at all, and how large a block is |
| `bounds` | the first and last cell, to find it by place |
| `bodies` | its physics bodies: none, one or several |
| `joints` | what holds its bodies together, or to those of other grids |
| `data` | anything else, by name |

### The game's own data

`GridChunkCodec` writes a chunk together with its `ChunkData`: named bytes for
single cells, such as what is in a chest, and for the chunk as a whole.
`with_names` also writes the blocks' names, so that saves still fit when your
list of blocks changes. To use a format of your own, hand over other bytes, or
open the `GridStore` with any `CellStore`.

### Loading with the world

`GridAreas` says which grids have to come and go. A grid belongs to the area,
such as a chunk column, that its middle is in:

```rust
areas.set_areas("sea", loaded_columns);      // every tick
areas.is_at(id, GridPlace::from(&record));   // for each grid that moved
let plan = saver.index(|index| areas.plan(index));
// load `plan.load`; commit `plan.unload` and take them out
```

Grids that are joined come and go together.

### To another scene

To move a grid that is in the game, commit its record with another `scene`. For
one that is only on the disk, use `saver.transfer(id, "moon", place)`, which
takes along everything that is joined to it. Either way no block is written
again, and after a crash the grid is in exactly one of the two scenes.
`carried` tells where someone who stood on it ends up.

## Sharing with other players

The host knows all grids and says in every tick what has to be sent to whom:

```rust
host.set(GridState::from(&record));          // for each grid, or your own state
host.edited(id, GridEdit::from_changes(&result.changes));
for packet in host.tick(tick, &viewers, &source, &CompactWire) {
    let channel = if packet.is_reliable { Channel::Reliable } else { Channel::Unreliable };
    server.send(packet.to, channel, &packet.bytes);
}
```

- **Coming into view.** A player gets a grid when its edge is within their
  `range`: first the state, then the chunks, a limited number of bytes in each
  tick and the nearest grid first.
- **Blocks.** After that only the cells that changed are sent. If much of a chunk
  changed at once, that chunk is sent whole.
- **Moving.** Its place is sent every other tick while it moves, and once more
  when it stops. A parked grid costs nothing.
- **Scenes.** Players who go to another scene together with a grid keep it; they
  are only told that it is elsewhere now.

`viewers` are the players with their scene, eye and range. `source` is your
`GridSource`, which gives a chunk's bytes when somebody needs them.
`GridHostConfig` has the limits. It sends nothing itself, so any network code
will do; [`quasar-replicate`](networking.md) is Quasar's own.

The player's end reads the packets and says what to do:

```rust
match follower.receive(&bytes, &CompactWire)? {
    Some(GridNews::Appeared { grid, .. }) => { /* make an empty grid */ }
    Some(GridNews::Chunk { grid, chunk, bytes }) => { /* codec.read(&bytes) */ }
    Some(GridNews::Edited { grid, edit }) => { edit.apply(volume(grid))?; }
    Some(GridNews::Gone { grid }) => { /* take it out */ }
    _ => {}
}
let place = follower.transform_at(grid, host_tick - 3.0);
```

Draw grids a few ticks in the past, as here, and they move smoothly though only
some of the poses arrive. Raise `GridState::jumps` when you put a grid somewhere
else at once, so that nobody sees it fly there.

`GridEdit::data` carries the game's own data for cells that change. Blocks can
go by name here too (`GridHost::with_names`, `GridEdit::renumber`). For a wire
format of your own, implement `GridWire`, which turns each `GridMessage` into
bytes and back.

## See also

[Block worlds](block-worlds.md) · [Voxels](voxel.md) ·
[World model](world.md) · [Networking](networking.md)
