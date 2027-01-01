# Physics

Quasar uses [Rapier](https://rapier.rs) for collision and rigid bodies, in 2D
and 3D. Most games use it through components. The same code is available
without the ECS in the `quasar-physics` crate, described in the
[second half](#without-components) of this page.

## Setup

Turn on `physics-3d` or `physics-2d` in `quasar` and add the plugin:

```rust
app.add_plugins((ComponentsPlugin, PhysicsPlugin::three_d()));
```

2D games use `PhysicsPlugin::two_d()`. Bodies then move in X and Y and rotate
around Z; everything else on this page works the same way. Gravity is 9.81
units/s² downwards by default. A top-down game turns it off:

```rust
app.add_plugins(PhysicsPlugin::two_d().with_gravity(quasar::math::Vec3::ZERO));
```

Physics runs in `PostTick`, after your `FixedTick` systems.

## Bodies and colliders

A `Collider` is a shape that other things hit. A `Body` makes its entity move.
A collider without a body is static, so a level is usually just colliders:

```rust
// The floor.
commands.spawn((Collider::cuboid(20.0, 1.0, 20.0), Transform::from_xyz(0.0, -0.5, 0.0)));
// A ball that bounces on it.
commands.spawn((
    Body::default(),
    Collider { bounce: 0.6, ..Collider::sphere(0.5) },
    Transform::from_xyz(0.0, 5.0, 0.0),
));
```

The same ball in a scene file:

```json
{
  "id": "ball",
  "components": {
    "Transform": { "translation": [0, 5, 0] },
    "Mesh": { "shape": "sphere" },
    "Body": {},
    "Collider": { "bounce": 0.6 }
  }
}
```

Without a `shape`, a collider takes the shape of the entity's `Mesh` or
`Sprite`. The other shapes are `box`, `sphere`, `capsule` and `cylinder`.
Colliders on child entities become part of the parent's body.

`Body::kind` decides what moves it:

| Kind | Moved by |
|---|---|
| `dynamic` (default) | Gravity, forces and collisions |
| `kinematic` | Your code, through `Velocity` or `Transform`. Pushes dynamic bodies and is never pushed. Use it for lifts and doors |
| `static` | Nothing |

To push a dynamic body once, change its `Velocity`. To push it continuously,
add a `Force`; it applies every tick until you remove it. A body that stays still
under a steady force falls asleep and costs nothing until the force changes. Another
gravity or a change of the liquid around it wakes it too. Set `fast` on bullets and other small, quick bodies so they don't tunnel through walls.

`Body` and `Collider` have more fields (mass, drag, friction, locked axes); see
[`physics.rs`](https://github.com/HungLo2020/Quasar/blob/main/crates/quasar-components/src/physics.rs).

## Characters

Give players and enemies a `Character` and a capsule `Collider`, with no
`Body`. A character slides along walls, climbs steps and slopes, rides moving
platforms and pushes dynamic bodies.

```rust
fn control(input: Res<Input>, mut players: Query<(&mut Character, &CharacterState)>) {
    let axis = |a, b| f32::from(input.0.held(a)) - f32::from(input.0.held(b));
    for (mut character, state) in &mut players {
        character.walk = 5.0 * Vec3::new(axis(Key::KeyD, Key::KeyA), 0.0, axis(Key::KeyS, Key::KeyW));
        if input.0.pressed(Key::Space) && state.on_ground {
            character.jump = 6.0;
        }
    }
}
```

`walk` is a velocity and stays set until you change it. `jump` is the take-off
speed and resets itself. By default a character climbs 45° slopes and steps of
0.3 units.

`CharacterState` reports the result of the last tick: `on_ground`, the actual
`velocity`, and `carried`, the velocity of whatever it is standing on.
Characters can also [climb ladders and drop through
platforms](tile-worlds.md#platforms-and-ladders), and swim if they have
`Floats`.

## Seats

A `Seat` holds a character in place: a chair, a cushion, the cockpit of a ship.
It works in 2D and 3D, on things that stand still and on things that move. Insert
`Sitting(seat)` on a character to sit it down, and remove it to let it get up:

<!-- sample: let (player, seat) = (Entity::PLACEHOLDER, Entity::PLACEHOLDER); -->
```rust
commands.entity(player).insert(Sitting(seat));
commands.entity(player).remove::<Sitting>();
```

A seated character moves and turns with the seat, also to another
[level](whole-games.md), doesn't walk and doesn't collide. To let a player look
around while seated, turn the camera and not the character. Your game decides
who may sit where, which key does it and what the controls do meanwhile.

The middle of the character goes where the seat is. For someone 1.8 high on a
cushion of half a block, whose legs you don't draw, that is about 0.9 above the
floor. To put a seat on something that moves, make it a child of it.

A character gets out at the seat's `exit`, a position relative to the seat. If
there is no room it tries the other side, behind and in front, then closer to
the seat, then on top of it. It never ends up behind a wall, and on a moving
ship it keeps the ship's speed. A body can be left through its own colliders,
like a car through its doors, unless it is made of [blocks](moving-grids.md).

If the seat is despawned, whoever sat there gets out the same way. So blocks that
you can sit on need no seat until someone does: spawn it at the block when a
player uses it, and despawn it when they get up or the block breaks.

## Detecting contact

Set `trigger` on a collider that should detect things without blocking them.
It notices bodies and characters, but not other colliders that never move.
There are two ways to find out what it touches. `Touching` lists what is
touching an entity now; `Touch` messages report when contact starts and stops:

<!-- sample: #[derive(Component)] struct Coin; -->
```rust
fn collect(mut touches: MessageReader<Touch>, coins: Query<&Coin>, mut commands: Commands) {
    for touch in touches.read().filter(|t| t.started) {
        for entity in touch.entities {
            if coins.contains(entity) {
                commands.entity(entity).despawn();
            }
        }
    }
}
```

To stop groups of colliders from interacting, put them in a `layer` and list
the layers each one `ignores`:

```rust
let bullet = Collider::sphere(0.1).in_layer("bullet").ignoring("player");
```

## Rays and overlaps

The `Physics` resource answers questions about the world as of the last tick.
Triggers are never part of the answer.

```rust
fn shoot(physics: Res<Physics>, guns: Query<(Entity, &GlobalTransform), With<Character>>) {
    for (shooter, gun) in &guns {
        let hit = physics.cast_ray_where(gun.translation(), gun.forward(), 100.0, |e| e != shooter);
        if let Some(hit) = hit {
            println!("hit {} at {}", hit.entity, hit.point);
        }
    }
}
```

`within` and `within_box` return every entity in a sphere or a box.

## Joints

A `Joint` ties a body to its closest parent that has a body or a collider, or
to a fixed point in the world if there is none. The kinds are `fixed`, `hinge`,
`slider`, `ball`, `rope` and `spring`. Hinges and sliders can have limits and a
motor. This door swings 90° either way around its left edge:

```json
[
  { "id": "frame", "components": {
      "Transform": { "translation": [0, 1, 0] },
      "Collider": { "shape": { "kind": "box", "size": [0.1, 2, 0.1] } } } },
  { "id": "door", "parent": "frame", "components": {
      "Transform": { "translation": [0.6, 0, 0] },
      "Body": { "mass": 20 },
      "Collider": { "shape": { "kind": "box", "size": [1, 2, 0.1] } },
      "Joint": {
        "joint": { "kind": "hinge", "axis": [0, 1, 0], "limits": [-90, 90] },
        "anchor": [-0.5, 0, 0]
      } } }
]
```

`anchor` is the point on the body where the joint is, measured from its centre.

A motor turns a hinge at `motor_speed` degrees a second, or moves a slider that
many units a second. `motor_force` is the most force it has for that, or torque
for a hinge. Up to there it keeps its speed under any load; a heavier load
pushes it away. A motor with speed 0 holds the joint still.

Set `motor_target` to send it somewhere: an angle in degrees, or a distance,
from where the joint started. It goes there at `motor_speed` and holds. With
limits it stays between them, without limits a hinge takes the shorter way. This
opens and closes a door, crane or piston:

```rust
fn turn(door: &mut Joint, open: bool) {
    door.motor_speed = 90.0;
    door.motor_force = 500.0;
    door.motor_target = Some(if open { 90.0 } else { 0.0 });
}
```

A `ball` turns any way. `swing` limits by how many degrees its `axis` leans, and
`twist` how far it turns around it, as in a shoulder.

Angles count from how the body is turned when the joint is made. If something
starts bent, such as a door that is half open, set `rest` to the rotation, seen
from the other body, that it has at 0. For figures that fall over there are
[ragdolls](animation.md#falling-over-ragdolls).

Long chains of heavy bodies sag. Raise `Body::joint_steps` on one of them; 8 to
32 is enough for a crane arm. A lift that jumps under a load much heavier than
itself needs the same. For cars, use [vehicles](vehicles.md) instead of
building one from joints.

The two sides of a joint don't bump into each other, unless `collide` is on.
Then a crane's arm stops at a wall of its own ship. A door as thick as its frame
jams, though: the edges next to its hinge meet as soon as it turns. Set
`collide_beyond` to let the two touch only where they are further than that from
the line the hinge turns around. 0.75 does for doors and ramps one unit thick:

```rust
let ramp = Joint {
    joint: JointKind::Hinge { axis: [0.0, 0.0, 1.0], limits: [-90.0, 90.0] },
    collide: true,
    collide_beyond: 0.75,
    ..Joint::default()
};
```

For a slider the line is the one it moves along. For other joints it is the
point where they are tied.

Parts that fit a gap exactly jam too, such as a piston 3 wide in a shaft 3 wide.
Set `collide_slack` to how deep the two sides may get into each other before they
push each other apart; 0.1 is enough for most. A wall still stops the part, only
that much later.

Without components, call `PhysicsWorld::collide_beyond` and `collide_slack`.

### Tying bodies that aren't in one hierarchy

A `Tie` joins any two bodies while the game runs: ships that dock, a trailer, a crate on
a magnet. Neither becomes the other's child. Insert it on one of them, and remove it to
let go:

```rust
fn dock(commands: &mut Commands, ship: Entity, station: Entity) {
    commands.entity(ship).insert(Tie::new(station));
}

fn hitch(commands: &mut Commands, trailer: Entity, truck: Entity) {
    let hitch = Joint {
        joint: JointKind::BALL,
        anchor: [0.0, 0.0, -2.5],
        ..Joint::default()
    };
    commands.entity(trailer).insert(Tie::with(truck, hitch));
}

fn undock(commands: &mut Commands, ship: Entity) {
    commands.entity(ship).remove::<Tie>();
}
```

`Tie::new` holds the two fast. They are tied as they are at that moment, so bring them
together first. While the other one is gone, has no body or is in another
[level](whole-games.md#levels), a tie holds nothing.

A body can have a `Tie` besides its `Joint`. For several ties, put each on a child entity,
such as a hook or a docking port: the joint then sits where the child is and ties the body
above it. `to` can be such a child too.

Scene files and saved games don't contain ties, because an `Entity` is another one in the
next run. Store which two belong together and insert the tie again after loading. In
multiplayer, only the host needs it.

## Common problems

- **Things pass through each other.** Set `fast` on the quick one. That works for grids of
  blocks too, and two fast ones stop at each other. If it is a
  `Character`, check that you move it with `walk`, not by writing its
  `Transform`.
- **A character can't jump.** `on_ground` is only true if something solid is
  under it. Its collider must reach down to its feet.
- **A collider has no effect.** Look at the output of the game: errors such as a
  collider whose model can't be loaded are printed once and kept in
  `Physics::problems`.

## Without components

`quasar-physics` is the library under the components. It adds fixed stepping,
raycasts, characters, vehicles and voxel colliders to Rapier, and hides none of
it: both world types dereference to Rapier's own `PhysicsWorld`, and
`rapier2d` and `rapier3d` are re-exported.

```rust
use quasar_physics::dim3::PhysicsWorld;
use quasar_physics::rapier3d::prelude::*;

let mut world = PhysicsWorld::default();
world.insert_collider(ColliderBuilder::cuboid(10.0, 0.5, 10.0), None);
let ball = world.insert_body(RigidBodyBuilder::dynamic().translation(Vector::new(0.0, 5.0, 0.0)));
world.insert_collider(ColliderBuilder::ball(0.5), Some(ball));

for _ in 0..60 {
    world.step_fixed();
}
println!("{}", world.bodies[ball].translation());
```

From a game that uses components, `Physics::dim3_mut` (or `dim2_mut`) gives you
the same world, for the Rapier features that have no component.

| Feature | Default | |
|---|---|---|
| `dim2`, `dim3` | `dim2` | Which dimensions to compile. Turn `dim2` off in a 3D game to save build time |
| `dynamics` | yes | `PhysicsWorld`. Without it there is only `CollisionWorld` |
| `events` | yes | Collision and contact-force events |
| `vehicles` | no | [Vehicles](vehicles.md#in-a-physics-world-of-your-own) |
| `voxel` | no | Colliders for blocks and smooth voxel ground |
| `model-assets` | no | Fit shapes to loaded glTF models |
| `spatial` | no | Export colliders to a [`SpatialGrid`](spatial.md) |
| `enhanced-determinism` | no | Rapier's feature of that name |

### Stepping

Call `step_fixed` once per tick of your own fixed loop. If you don't have one,
`advance(frame_time)` runs as many steps as are due. It gives up time when a
frame is so slow that it would need more than `max_substeps`, and says so in
`StepReport::saturated`.

Rapier gives the same result for the same steps on the same build and platform.
For identical results across platforms, turn on `enhanced-determinism`. Replays
need `step_fixed`, since `advance` depends on frame times.

### Characters

`PhysicsWorld::walk` is what the `Character` component calls. The character is
a capsule on a kinematic body:

<!-- sample:
use quasar_physics::dim3::{PhysicsWorld, WalkState, Walker};
use quasar_physics::rapier3d::prelude::*;
let mut world = PhysicsWorld::default(); -->
```rust
let body = world.insert_body(RigidBodyBuilder::kinematic_position_based());
let player = world.insert_collider(ColliderBuilder::capsule_y(0.5, 0.4), Some(body));
let mut walker = Walker::default();
let mut state = WalkState::default();

// Each tick:
walker.walk = Vector::new(3.0, 0.0, 0.0);
if state.on_ground {
    state.jump = 5.0;
}
world.walk(player, &walker, &mut state, |_| false); // which sensors are ladders
world.step_fixed();
```

### Joint motors

Rapier's own motors give way to a load. `JointDrive` keeps one at its speed, or
takes it to a target, with no more force than you allow. Keep one for each joint
and call it before each step. Here angles are in radians:

```rust
use quasar_physics::dim3::{JointDrive, JointMotor, PhysicsWorld};
use quasar_physics::rapier3d::prelude::*;

fn step(world: &mut PhysicsWorld, crane: ImpulseJointHandle, drive: &mut JointDrive) {
    let motor = JointMotor { speed: 0.5, force: 2000.0, target: Some(1.2) };
    drive.step(world, crane, JointAxis::AngX, motor);
    world.step_fixed();
}
```

### Seats

`quasar_physics::seat::Leaving` finds the place where someone can stand who gets
out of a seat. It asks your world three questions, through the trait
`Surroundings`: how far a way is clear, where the ground is and whether a box
fits. So it also works with collision of your own. Sitting itself needs no
function: copy the seat's position and rotation each tick.

### Collision without simulation

`CollisionWorld` holds colliders and answers queries, with no bodies or
stepping. Call `update` after changing colliders. In 3D, `CapsuleController3`
moves a capsule through one; you handle gravity and jumping. `Shape3` and
`PlacedShape3` describe boxes, cylinders, capsules and compounds of them, with
validation.

### Voxels

With the `voxel` feature, `voxel3::VoxelGrid` makes colliders for a world or a
ship made of blocks. It only builds colliders near moving bodies, so the world
can be any size.

- Fill it with `set_chunk`, or implement `BlockSource` to read from storage you
  already have.
- `Solid::with_friction` makes some cells slippery. `build` passes that to your
  colliders, whose combine rule decides how it mixes with the friction of a
  body. With `Min` ice is slippery for everything.
- `VoxelGrid::in_world` is terrain. Call `follow` and `build` each step.
- `VoxelGrid::on_body` is a ship. Call `set_weight` after `build` to give the
  body the mass of its blocks, and `settle` after each step.
- In a Rapier world of your own, set `narrow_phase` to `voxel3::narrow_phase()`,
  or large grids that touch each other cost several times as much. Step it with
  `voxel3::step`, or fast grids (`enable_ccd`) go through things. The worlds of
  `quasar-physics` do both already.

`move_bodies` transfers bodies to another `PhysicsWorld` with their velocity,
colliders and joints, for games that keep a physics world per level.
