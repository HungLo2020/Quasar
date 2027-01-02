# Aiming

Turrets, searchlights, cranes and cameras on a wall all turn on two axes to
look at something, with a limited speed and limited angles. `AimMount` does
that, and can aim ahead of a target that moves so that a shot hits it. What is
a target, and what a shot does, is up to your game.

## Setup

The standard renderer and the 3D and 2D physics add `AimPlugin`. A game with
none of them, such as a small server, adds it itself.

## A turret

A turret has a part that turns left and right, with `AimMount`, and below it one
or more barrels that go up and down, with `AimBarrel`. Both look along their -Z.

<!-- sample:
let mut world = World::new(); let ship = Entity::PLACEHOLDER; let plane = Entity::PLACEHOLDER;
let mut commands = world.commands(); -->
```rust
let turret = commands
    .spawn((
        AimMount(quasar::math::AimMount {
            yaw_speed: 1.0,
            pitch_speed: 0.6,
            pitch_limits: [-0.1, 1.2],
            ..Default::default()
        }),
        Transform::from_xyz(0.0, 2.0, 0.0),
        ChildOf(ship),
    ))
    .id();
commands.spawn((AimBarrel, Transform::from_xyz(0.0, 0.5, -0.4), ChildOf(turret)));

commands.entity(turret).insert(AimAt::entity(plane));
```

`AimAt` also takes a `point` or a `direction` in the world. Insert it again for
another target, and remove it to stop. Without it the turret stays as it is.

A turret turns on what it is in, here the ship, and stays on its target while
the ship turns and rolls. To put it on a wall or under a wing, put it in an
empty entity that is turned that way.

Without an `AimBarrel`, the `AimMount` turns both ways itself. That is all a
searchlight or a camera needs.

| Setting of `AimMount` | Meaning |
|---|---|
| `yaw`, `pitch` | How it is turned now, to the left and up, in radians |
| `yaw_limits` | The lowest and highest `yaw`. Without them it turns all the way round |
| `pitch_limits` | The lowest and highest `pitch`, at most straight down and up |
| `yaw_speed`, `pitch_speed` | How fast it turns, in radians a second |
| `tolerance` | How far off it may be and still count as on target |

With `yaw_limits` it never turns through the part that is blocked, and goes the
long way round instead. A target outside the limits is followed as near as they
allow.

## Firing

After every tick, `Aimed` on the turret says how it is doing:

<!-- sample: -->
```rust
fn fire(turrets: Query<(Entity, &Aimed)>) {
    for (turret, aimed) in &turrets {
        if aimed.on_target {
            // Spawn a shot at the barrel, along its `GlobalTransform::forward`.
        }
    }
}
```

`reachable` is false for a target that it can never look at. Whether something
is in the way is a question for a [ray](physics.md#rays-and-overlaps).

## Leading a target

A shot needs time to arrive. Say how it flies, and the turret looks where the
target will be by then:

<!-- sample:
let mut world = World::new(); let turret = Entity::PLACEHOLDER; let plane = Entity::PLACEHOLDER;
let mut commands = world.commands(); use quasar::math::Shot; -->
```rust
let shot = Shot {
    speed: 90.0,
    gravity: Vec3::new(0.0, -9.81, 0.0),
    barrel: 2.0,
    ..Shot::default()
};
commands.entity(turret).insert(AimAt::entity(plane).leading(shot));
```

| Setting of `Shot` | Meaning |
|---|---|
| `speed` | How fast it starts, in units a second |
| `gravity` | What pulls at it. The turret takes the flatter of the two arcs |
| `drag` | How much the air slows it, as the `drag` of a `Body` |
| `lasts` | How long it flies at most, in seconds |
| `barrel` | How far in front of the barrel's own position it starts |

`Aimed::time` is how long the shot will fly. It is `None` for a target that the
shot can't hit: one that is too far away, or faster than the shot. The turret
then looks straight at it, and `on_target` and `reachable` are false.

This takes the target to go on as it does now. It also takes shots to start with
the speed of the ship that they are fired from, so add that to theirs.

## Multiplayer

Turrets turn where `AimAt` is, so insert it on the host. Players see the turret
turn if it is [`Shared`](multiplayer.md).

## Without components

`quasar-math` has the same without entities. `AimMount::step` turns a mount for
some time, and `lead` finds where to shoot:

<!-- sample: -->
```rust
use quasar::math::{lead, AimMount, Quat, Shot, Vec3};

let mut mount = AimMount { yaw_limits: Some([-2.0, 2.0]), ..AimMount::default() };
// Both as seen from the muzzle.
let (target, velocity) = (Vec3::new(20.0, 10.0, -60.0), Vec3::new(-15.0, 0.0, 0.0));
let shot = Shot { speed: 90.0, ..Shot::default() };
if let Some(lead) = lead(target, velocity, &shot) {
    let ship = Quat::from_rotation_z(0.2);
    let aim = mount.step(ship, lead.direction, 1.0 / 20.0);
    println!("{} {} {}", aim.yaw, aim.pitch, aim.on_target);
}
```

If your shots don't add the speed of what fires them, leave that speed out of
`velocity`.

`lead` takes shots to fly smoothly. A game that moves them in steps, each with
its own order of moving, slowing and falling, gives its formula to `lead_by` and
hits exactly.
