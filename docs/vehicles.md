# Vehicles

Cars, rovers and trucks with springs, engines and brakes; seats to get into;
and a camera that keeps up. Turn on the feature `vehicles` of `quasar`, which brings 3D
physics with it, and add `PhysicsPlugin::three_d()`. They drive on bodies,
[landscapes](outdoor-worlds.md) and [blocks](block-worlds.md) alike.

To try one, press G beside the rover in
[Terra Nova](https://github.com/HungLo2020/Quasar/tree/main/examples/terra-nova):

```sh
cargo run --release -p terra-nova
```

## A rover in a scene

A `Vehicle` is a body with a collider, and its wheels are nodes below it.
Forward is -Z.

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
{ "id": "eye", "parent": "rover", "components": { "ChaseCamera": {}, "Camera": {} } }
```

Add the other three wheels the same way. Put each wheel where it is when the
vehicle just stands there: the springs are set so that it does, whatever it
weighs. A wheel's own `Mesh`, or one below it, turns and steers along. It needs
no collider.

## Driving

The game says what the driver does, and the rest follows:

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

They stay as they are until changed, so an enemy or a script drives the same
way. Leave `brake` at 1 when nobody is in it, or it rolls down the hill.

| To make it | Change |
|---|---|
| faster, or quicker to get there | `top_speed`, `acceleration` of the `Vehicle` |
| stop sooner | `braking` |
| slide, or stick to the road | `grip` of each `Wheel`: 0.3 is ice, 1 a road, 2 a race car |
| softer or harder | `spring`, `damping` and `travel` of each `Wheel` |
| front-, rear- or all-wheel drive | `drives` of each `Wheel` |
| turn more sharply | `steers`, in degrees; negative at the back turns it in less room |
| roll over as in life | `tipping`: 1. The default, 0.4, keeps it up in bends and rights it when it has tipped over |

At speed it steers less far than asked, no further than the wheels can hold.

`VehicleState` tells its `speed` and how many wheels are `on_ground`.
`WheelState` tells what a wheel stands on, where, how fast it turns and how much
it slides (`slip`), which is what sounds, dust and tracks need.

## Tracks

With `"tracks": true` a `Vehicle` runs on tracks, like a tank or a digger. Put a
row of wheels along each side; all wheels of a side turn together. `throttle`
and `steer` work as before: it steers by turning one side faster than the other,
and turns on the spot without throttle. `drives`, `steers` and `brakes` of its
wheels do nothing then.

Tracks slide sideways to turn. If it turns too slowly, lower
`track_side_grip` or raise `acceleration`. A short, wide vehicle turns more easily
than a long, narrow one.

## Getting in and out

Insert `Sitting(seat)` on a character to get in, and remove it to get out:

```rust
commands.entity(player).insert(Sitting(seat));
commands.entity(player).remove::<Sitting>();
```

Who sits is carried along, doesn't walk and is in nobody's way. They get out at
the seat's `exit`, on the other side when something is in the way there, or on
top. A `Seat` works on anything: a boat, a chair, a turret.

## The camera

A `Camera` with a `ChaseCamera` below a vehicle, or anything else that moves,
stays behind it, looks at it and keeps out of walls and the ground. `distance`,
`height`, `look_up` and `speed` say how. For a view from inside, put a plain
`Camera` below the vehicle. Set `active` of the cameras to switch.

## Many of them

Parked vehicles fall asleep and cost next to nothing; one that drives costs
about a hundredth of a millisecond in a tick.

## In a physics world of your own

A game that keeps its own bodies, rather than entities, uses the same code
directly. `quasar_physics::vehicle3` (feature `dim3`) needs a rapier world, a
body and a list of wheels:

```rust,ignore
use quasar_physics::vehicle3::{Controls, Setup, Vehicle, Wheel};

let mut truck = Vehicle::new(Setup::default(), vec![
    Wheel { at: Vector::new(-1.0, -0.4, -1.4), steers: 30.0, ..Wheel::default() },
    // ...
]);

// Before each step of the world:
let controls = Controls::wheels(throttle, steer, brake);
truck.drive(&mut world, body, controls, QueryFilter::default(), dt);
world.step_fixed();
```

- `Controls::tracks(left, right, brake)` drives each side on its own, from -1 to
  1.
- `Vehicle::track_controls` makes those of a throttle and a steer, as the component
  does with `"tracks": true`.
- `Wheel::turn` is how a wheel is mounted: its spring goes along +Y and it rolls
  to -Z.
- `Wheel::state` tells which collider it stands on, where, how far its spring is
  pressed in, how fast it turns, how far it is steered and how much it slides.
  `Wheel::pose` is where to draw it.
- The filter says what wheels can stand on. They never stand on the body itself;
  give a predicate to pass over other parts of the vehicle.
- Things that a wheel stands on are pushed back, so a car can drive on a raft.
- `Vehicle` holds everything that carries over from step to step. Clone it, or
  save its `state` and those of its wheels, along with the body.

## Good to know

- In [games with friends](multiplayer.md) the host moves vehicles. Send it
  how a friend steers with `add_player_input`, and set the `Vehicle` from that.
- Saves keep where a vehicle with `Persistent` is. Who sat in it stands there
  after loading.
- There are no gears or aircraft. Boats are bodies that
  [float](outdoor-worlds.md#water), and can have seats and a `ChaseCamera`.
