# Vehicles

Vehicles have wheels with springs, an engine, brakes and steering, or run on
tracks. They drive on colliders, [terrain](outdoor-worlds.md) and
[blocks](block-worlds.md). This page also covers seats to get in and out of, and
a camera that follows a vehicle.

Turn on the feature `vehicles` in `quasar`, which includes 3D physics, and add
`PhysicsPlugin::three_d()`. To try a finished rover, run
[Terra Nova](https://github.com/HungLo2020/Quasar/tree/main/examples/terra-nova)
and press G next to it:

```sh
cargo run --release -p terra-nova
```

## Building one

A `Vehicle` is an entity with a dynamic body and a collider. Its wheels are
child entities. Forward is -Z.

```json
{ "id": "rover", "components": {
    "Transform": { "translation": [0, 1, 0] },
    "Vehicle": { "acceleration": 7, "top_speed": 24 },
    "Body": { "mass": 1400 },
    "Collider": { "shape": { "kind": "box", "size": [1.7, 0.7, 3.8] } } } },
{ "id": "front_left", "parent": "rover", "components": {
    "Transform": { "translation": [-1.05, -0.35, -1.45] },
    "Wheel": { "radius": 0.5, "travel": 0.35, "steers": 30 } } },
{ "id": "driver", "parent": "rover", "components": {
    "Transform": { "translation": [0, 0.6, 0] }, "Seat": { "exit": [-2, 0, 0] } } },
{ "id": "view", "parent": "rover", "components": { "ChaseCamera": {}, "Camera": {} } }
```

Add the other three wheels the same way. Place each wheel where it should be
when the vehicle stands still; the springs adjust to its weight. A `Mesh` on the
wheel entity, or on a child of it, turns and steers with the wheel. Don't give
wheels a collider.

## Driving

Set `throttle` and `steer` (-1 to 1) and `brake` (0 to 1) on the `Vehicle`:

```rust
fn drive(input: Res<Input>, mut rovers: Query<&mut Vehicle>) {
    let held = |key| f32::from(input.0.held(key));
    for mut rover in &mut rovers {
        rover.throttle = held(Key::KeyW) - held(Key::KeyS);
        rover.steer = held(Key::KeyD) - held(Key::KeyA);
        rover.brake = held(Key::Space);
    }
}
```

The values stay until you change them. Set `brake` to 1 when the driver gets
out, or the vehicle rolls downhill. Throttle against the direction of travel
brakes first. At high speed the wheels steer less than you ask, so that they
keep their grip.

## Tuning

| Goal | Change |
|---|---|
| Faster | `Vehicle::top_speed`, `acceleration` and `reverse_speed` |
| Shorter stopping distance | `Vehicle::braking` |
| More or less sliding | `Wheel::grip`: 0.3 is ice, 1 a road, 2 a race car (default 1.2) |
| Softer suspension | Lower `Wheel::spring` and `damping`, raise `travel` |
| Front-, rear- or all-wheel drive | `Wheel::drives` |
| Tighter turns | `Wheel::steers` in degrees. Negative values on the rear wheels steer them the other way |
| Realistic rollovers | `Vehicle::tipping` = 1. The default, 0.4, leans less in turns and helps the vehicle back on its wheels |

`VehicleState` has the `speed` and the number of wheels `on_ground`. For engine
sounds, dust and skid marks, `WheelState` has the entity the wheel stands on, the
contact point, how fast it turns and how much it slips.

## Tracks

With `"tracks": true` the vehicle steers like a tank: all wheels on one side
turn together, and it can turn on the spot. Place a row of wheels along each
side. `throttle` and `steer` work as before; `drives`, `steers` and `brakes` of
the wheels have no effect.

If it turns too slowly, lower `track_side_grip`, raise `acceleration`, or make
the vehicle shorter and wider.

## Seats

Insert `Sitting(seat)` on a character to put it in a seat, and remove it to get
out:

<!-- sample: let (player, seat) = (Entity::PLACEHOLDER, Entity::PLACEHOLDER); -->
```rust
commands.entity(player).insert(Sitting(seat));
commands.entity(player).remove::<Sitting>();
```

A seated character moves with the seat, doesn't walk and doesn't collide. It
gets out at the seat's `exit`, or on the other side or on top if that place is
blocked. `Seat` works on anything, such as a boat, a chair or a turret.

## Chase camera

A `Camera` with a `ChaseCamera` stays behind its parent vehicle, looks at it and
keeps out of walls and the ground. `distance`, `height`, `look_up` and `speed`
adjust it. To let the player turn the view, see [third-person
cameras](rendering-3d.md#third-person-camera). For a view from the driver's seat, make a plain `Camera` a child of
the vehicle. Switch between cameras with `Camera::active`.

## In a physics world of your own

Without components, `quasar_physics::vehicle3` (feature `vehicles`) drives a
Rapier body in your own `PhysicsWorld`:

```rust
use quasar_physics::dim3::PhysicsWorld;
use quasar_physics::rapier3d::prelude::*;
use quasar_physics::vehicle3::{Controls, Setup, Vehicle, Wheel};

let mut world = PhysicsWorld::default();
world.insert_collider(ColliderBuilder::cuboid(100.0, 0.5, 100.0), None);
let truck = world.insert_body(RigidBodyBuilder::dynamic().translation(Vector::new(0.0, 1.5, 0.0)));
world.insert_collider(ColliderBuilder::cuboid(0.9, 0.35, 1.9).mass(1400.0), Some(truck));

let wheels = [(-1.0, -1.4), (1.0, -1.4), (-1.0, 1.4), (1.0, 1.4)].map(|(x, z)| Wheel {
    at: Vector::new(x, -0.4, z),
    steers: if z < 0.0 { 30.0 } else { 0.0 },
    ..Wheel::default()
});
let mut vehicle = Vehicle::new(Setup::default(), wheels.to_vec());

// Each tick, before stepping the world:
let controls = Controls::wheels(1.0, 0.0, 0.0); // throttle, steer, brake
let dt = world.config().step.fixed_dt;
vehicle.drive(&mut world, truck, controls, QueryFilter::default(), dt);
world.step_fixed();
```

- `Controls::tracks(left, right, brake)` drives each side separately.
- `Wheel::pose` returns where to draw a wheel, and `Wheel::state` its contact,
  speed and slip.
- The `QueryFilter` limits what wheels can stand on. They never stand on their
  own body.
- To save a vehicle, save the body, `Vehicle::state` and the state of each wheel.

## Multiplayer and saves

In [multiplayer](multiplayer.md) the host simulates vehicles. Send a player's
controls to it with `add_player_input` and set the `Vehicle` from them.

[Saves](whole-games.md) keep vehicles that have `Persistent`. A character that
was seated stands next to the vehicle after loading.

There are no gears and no aircraft. For a boat, use a body that
[floats](outdoor-worlds.md#water); it can have seats and a chase camera.
