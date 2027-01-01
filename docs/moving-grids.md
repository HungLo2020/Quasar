# Moving voxel grids

A ship, a lift or a falling wall is a `VoxelWorld` with `whole` set. All of
its blocks are always loaded, it has no height limit, and it has no terrain.
The [block world](block-worlds.md) page covers the setup. Block files, `Voxels`, lighting and saving work as for a world. `VoxelWorld::grid`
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
blocks, unless you set `Body::mass`. Give signs, torches and other blocks that nothing
collides with a [`mass`](block-worlds.md#the-block-file) if they should count too.

Characters can walk around on a moving ship. They stay upright, so a tilted deck is
a slope. To make the camera turn with the ship, add `CharacterState::turned` to
its heading. A [`Seat`](physics.md#seats) as a child of the ship holds a pilot in
place.

A door, crane or rotor is another grid below the ship in the scene, with its own
`Body` and a `Joint`. Joints handle a heavy load at the end of a light arm badly:
make the arm denser, use fewer parts, or raise `Body::joint_steps`. Two ships that each fly
on their own dock with a [`Tie`](physics.md#tying-bodies-that-arent-in-one-hierarchy).

A grid at rest costs almost nothing until something touches it or its blocks
change. An edit rebuilds only the chunks it touched. Grids that use the same
block file are drawn together and share their pictures on the GPU.

A moving grid costs about as much as the edges and corners that it touches something
with, not as its number of blocks. Five hollow ships of 200 x 50 x 50 blocks that slide
over flat ground take under 1 ms in each physics step. The first step with a new grid
makes its colliders, on all processors: about 25 ms with four for one such ship. If many large ships
arrive together, spawn them a few ticks apart.

## Breaking apart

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

## Finding the block under the crosshair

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

## Light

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

## Saving, sharing and changing levels

- A `Persistent` ship is [saved](whole-games.md) with its blocks, velocity and
  everything below it in the scene. In a world that loads around the player, it
  sleeps while no ground is loaded below it.
- In [multiplayer](multiplayer.md), a `Shared` ship sends its blocks to players who
  come near, then only what changes. `reach` is measured from the ship's origin,
  so give long ships a longer one.
- `move_to_level` takes a ship to another [level](whole-games.md) with its velocity
  and everything below it. Passengers aren't below it, so move them too, in the
  same tick. Do the same with ships that touch or are joined.
